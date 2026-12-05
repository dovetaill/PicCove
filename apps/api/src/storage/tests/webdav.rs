use super::*;
use crate::storage::test_support::*;
use axum::{extract::Request, response::Response as HttpResponse};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU8, Ordering::SeqCst},
};
use tokio::sync::oneshot;

#[derive(Default)]
struct Dav {
    files: Mutex<HashMap<String, Bytes>>,
    dirs: Mutex<HashSet<String>>,
    calls: Mutex<Vec<(String, String)>>,
    range_mode: AtomicU8,
    quota_mode: AtomicU8,
}
async fn dav(State(dav): State<Arc<Dav>>, req: Request) -> HttpResponse {
    let (parts, body) = req.into_parts();
    let url = parts.uri.path().to_owned();
    let h = parts.headers;
    let response = HttpResponse::builder();
    if !matches!(
        h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
        Some("Bearer secret" | "Basic YWxpY2U6cHc=")
    ) {
        return response.status(401).body(Body::empty()).unwrap();
    }
    let method = parts.method.as_str();
    dav.calls.lock().await.push((method.into(), url.clone()));
    let mut files = dav.files.lock().await;
    let status = match method {
        "MKCOL" => {
            assert!(url.ends_with('/'));
            let clean = url.trim_end_matches('/');
            let parent = clean.rsplit_once('/').unwrap().0;
            let mut dirs = dav.dirs.lock().await;
            if parent != "/base%20dir" && !dirs.contains(parent) {
                409
            } else if dirs.insert(clean.to_owned()) {
                201
            } else {
                405
            }
        }
        "PUT" => {
            if !url.ends_with(".part") {
                assert_eq!(h[header::IF_NONE_MATCH], "*");
            }
            let n: usize = h
                .get(header::CONTENT_LENGTH)
                .unwrap()
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let bytes = axum::body::to_bytes(body, n).await.unwrap();
            assert_eq!(bytes.len(), n);
            if h.contains_key(header::IF_NONE_MATCH) && files.contains_key(&url) {
                412
            } else {
                files.insert(url, bytes);
                201
            }
        }
        "MOVE" => {
            assert_eq!(h["Overwrite"], "F");
            let dest = Url::parse(h["Destination"].to_str().unwrap())
                .unwrap()
                .path()
                .to_owned();
            if files.contains_key(&dest) {
                412
            } else {
                let bytes = files.remove(&url).unwrap();
                files.insert(dest, bytes);
                201
            }
        }
        "GET" | "HEAD" => {
            if let Some(bytes) = files.get(&url) {
                let response = response.header(header::ETAG, "\"v1\"");
                if method == "GET" {
                    if let Some(r) = h
                        .get(header::RANGE)
                        .filter(|_| dav.range_mode.load(SeqCst) != 1)
                    {
                        let r = parse_range(r.to_str().unwrap(), bytes.len() as u64).unwrap();
                        let advertised = if dav.range_mode.load(SeqCst) == 2 {
                            0
                        } else {
                            r.start
                        };
                        return response
                            .status(206)
                            .header(
                                header::CONTENT_RANGE,
                                format!("bytes {advertised}-{}/{}", r.end_inclusive, bytes.len()),
                            )
                            .body(Body::from(
                                bytes.slice(r.start as usize..=r.end_inclusive as usize),
                            ))
                            .unwrap();
                    }
                }
                return response
                    .status(200)
                    .header(header::CONTENT_LENGTH, bytes.len())
                    .body(if method == "HEAD" {
                        Body::empty()
                    } else {
                        Body::from(bytes.clone())
                    })
                    .unwrap();
            } else {
                404
            }
        }
        "DELETE" => {
            if files.remove(&url).is_some() {
                204
            } else {
                404
            }
        }
        "PROPFIND" => {
            assert_eq!(h["Depth"], "0");
            let b = axum::body::to_bytes(body, 1024).await.unwrap();
            assert!(std::str::from_utf8(&b)
                .unwrap()
                .contains("quota-available-bytes"));
            let s = if dav.quota_mode.load(SeqCst) == 0 {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let xml = format!(
                r#"<d:multistatus xmlns:d="DAV:"><d:response><d:propstat><d:prop><d:quota-available-bytes>700</d:quota-available-bytes><d:quota-used-bytes>300</d:quota-used-bytes></d:prop><d:status>HTTP/1.1 {s}</d:status></d:propstat></d:response></d:multistatus>"#
            );
            return response.status(207).body(xml.into()).unwrap();
        }
        _ => 405,
    };
    response.status(status).body(Body::empty()).unwrap()
}
#[tokio::test]
async fn webdav_encoded_paths_preconditions_quota_and_range_responses() {
    let listen = listener().await;
    let dav_state = Arc::new(Dav::default());
    let mut config = json!({"base_url":format!("http://{}/base%20dir/",listen.local_addr().unwrap()),"mount_path":"/nas space","username":"alice"});
    let app = Router::new().fallback(dav).with_state(dav_state.clone());
    let (stop, rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listen, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await
            .unwrap()
    });
    let client = StorageCoordinator::default().webdav_client;
    let b = StorageBackend::Webdav(
        WebdavBackend::new(client.clone(), &config, &json!({"bearer_token":"secret"})).unwrap(),
        permit().await,
    );
    let key = "年/100% #?.mov";
    let url = "/base%20dir/nas%20space/%E5%B9%B4/100%25%20%23%3F.mov";
    let data = memory(b"abcdefghijklmnopqrstuvwxyz");
    b.put_new(key, &data, "video/quicktime").await.unwrap();
    assert!(dav_state.files.lock().await.contains_key(url));
    assert_eq!(
        b.stat(key, None).await.unwrap().unwrap().version.as_deref(),
        Some("\"v1\"")
    );
    assert!(matches!(
        b.put_new(key, &memory(b"collision"), "video/quicktime")
            .await,
        Err(StorageError::Conflict)
    ));
    assert_eq!(dav_state.files.lock().await.len(), 1);
    let r = ByteRange {
        start: 6,
        end_inclusive: 8,
    };
    for mode in [0, 1] {
        dav_state.range_mode.store(mode, SeqCst);
        let stream = b.get_stream(key, None, Some(r)).await.unwrap();
        assert_eq!(
            (stream.range, stream.total_size, stream.content_length),
            (Some(r), 26, 3)
        );
        assert_eq!(read(stream).await, b"ghi");
    }
    dav_state.range_mode.store(2, SeqCst);
    assert!(b.get_stream(key, None, Some(r)).await.is_err());
    assert!(b.get_bounded(key, None, 25).await.is_err());
    assert_eq!(
        b.get_bounded(key, None, 26).await.unwrap(),
        b"abcdefghijklmnopqrstuvwxyz"
    );
    let stats = b.probe().await.unwrap();
    assert_eq!(
        (stats.available_bytes, stats.total_bytes),
        (Some(700), Some(1000))
    );
    dav_state.quota_mode.store(1, SeqCst);
    let unknown = b.probe().await.unwrap();
    assert_eq!((unknown.available_bytes, unknown.total_bytes), (None, None));
    b.delete(key, None).await.unwrap();
    b.delete(key, None).await.unwrap();
    assert!(b.stat(key, None).await.unwrap().is_none());
    config["direct_put"] = json!(true);
    let direct = StorageBackend::Webdav(
        WebdavBackend::new(client.clone(), &config, &json!({"password":"pw"})).unwrap(),
        permit().await,
    );
    dav_state.calls.lock().await.clear();
    direct.put_new(key, &data, "text/plain").await.unwrap();
    assert!(matches!(
        direct.put_new(key, &data, "text/plain").await,
        Err(StorageError::Conflict)
    ));
    let calls = dav_state.calls.lock().await;
    let ops: Vec<_> = calls
        .iter()
        .filter(|(_, p)| p == url)
        .map(|(m, _)| m.as_str())
        .collect();
    assert_eq!(ops, ["HEAD", "PUT", "HEAD"]);
    assert!(!calls.iter().any(|(m, _)| m == "MOVE"));
    drop(calls);
    let denied = WebdavBackend::new(client, &config, &json!({"password":"wrong"})).unwrap();
    assert!(matches!(
        denied.stat(key).await,
        Err(StorageError::AuthExpired)
    ));
    direct.delete(key, None).await.unwrap();
    assert!(dav_state.files.lock().await.is_empty());
    stop.send(()).unwrap();
    server.await.unwrap();
}

#[test]
fn propfind_metadata_uses_the_successful_dav_properties() {
    let xml=br#"<d:multistatus xmlns:d="DAV:"><d:response><d:propstat><d:prop><d:getetag>&quot;real&quot;</d:getetag><d:getcontentlength>5</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:getetag>wrong</d:getetag></d:prop><d:status>HTTP/1.1 403 Forbidden</d:status></d:propstat></d:response></d:multistatus>"#;
    let p = parse_properties(xml).unwrap();
    assert_eq!((p.size, p.etag.as_deref()), (Some(5), Some("\"real\"")));
}
