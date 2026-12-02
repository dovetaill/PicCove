use super::*;
use crate::storage::test_support::*;
use axum::response::Response as HttpResponse;
use std::{
    collections::HashSet,
    io::Write,
    sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::SeqCst},
};
struct File {
    size: u64,
    sample: Bytes,
    hash: String,
}
struct OpenList {
    base: String,
    cdn: String,
    files: Mutex<HashMap<String, File>>,
    directories: Mutex<HashSet<String>>,
    mkdirs: AtomicUsize,
    logins: AtomicUsize,
    expire: AtomicBool,
    concurrent_401: tokio::sync::Barrier,
    puts: Mutex<Vec<(u64, String, usize)>>,
    reject_put_once: AtomicBool,
    mode: AtomicU8,
    downloads: AtomicUsize,
}
impl OpenList {
    async fn start() -> (Arc<Self>, TestServer, TestServer, reqwest::Certificate) {
        let api = listener().await;
        let tcp = listener().await;
        let state = Arc::new(Self {
            base: format!("http://{}/instance", api.local_addr().unwrap()),
            cdn: format!("https://{}", tcp.local_addr().unwrap()),
            files: Mutex::default(),
            directories: Mutex::default(),
            mkdirs: 0.into(),
            logins: 0.into(),
            expire: false.into(),
            concurrent_401: tokio::sync::Barrier::new(2),
            puts: Mutex::default(),
            reject_put_once: false.into(),
            mode: 0.into(),
            downloads: 0.into(),
        });
        let (tcp, trust) = tls(tcp);
        let cdn = TestServer::start(
            tcp,
            Router::new().fallback(download).with_state(state.clone()),
        );
        let api = TestServer::start(
            api,
            Router::new()
                .route("/instance/raw", get(redirect))
                .fallback(api_request)
                .with_state(state.clone()),
        );
        (state, api, cdn, trust)
    }
    fn config(&self) -> Value {
        json!({"base_url":self.base,"mount_path":"/baidu/piccove","username":"admin"})
    }
}
fn reply(code: i64, message: &str, data: Value) -> HttpResponse {
    Json(json!({"code":code,"message":message,"data":data})).into_response()
}
async fn api_request(State(s): State<Arc<OpenList>>, req: Request) -> HttpResponse {
    let (parts, body) = req.into_parts();
    let route = parts.uri.path().strip_prefix("/instance/api/").unwrap();
    let h = &parts.headers;
    if route == "auth/login" {
        assert_eq!(parts.method, Method::POST);
        assert!(!h.contains_key(header::AUTHORIZATION));
        let data: Value =
            serde_json::from_slice(&axum::body::to_bytes(body, 1024).await.unwrap()).unwrap();
        if data != json!({"username":"admin","password":"pw-value"}) {
            return reply(500, "login refused", Value::Null);
        }
        let n = s.logins.fetch_add(1, SeqCst) + 1;
        return reply(200, "success", json!({"token":format!("session-{n}")}));
    }
    let token = h[header::AUTHORIZATION].to_str().unwrap();
    if token == "session-1" && s.expire.load(SeqCst) {
        s.concurrent_401.wait().await;
        return reply(401, "login expired", Value::Null);
    }
    if token != "openlist-test-token" && token != format!("session-{}", s.logins.load(SeqCst)) {
        return reply(401, "invalid token", Value::Null);
    }
    if route == "fs/put" {
        assert_eq!(parts.method, Method::PUT);
        let encoded = h["file-path"].to_str().unwrap();
        assert!(encoded.starts_with("%2Fbaidu%2Fpiccove%2F"));
        let path = percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .unwrap();
        if path.contains('#') {
            assert!(encoded.ends_with("%E5%B9%B4%2F100%25%20%23%3F.mp4"));
        }
        assert!(s
            .directories
            .lock()
            .await
            .contains(path.rsplit_once('/').unwrap().0));
        assert_eq!(h["as-task"], "false");
        assert_eq!(
            h[header::CONTENT_TYPE],
            if path.contains(".piccove-probe-") {
                "application/octet-stream"
            } else {
                "video/mp4"
            }
        );
        assert!(!h.contains_key(header::TRANSFER_ENCODING));
        let expected = h[header::CONTENT_LENGTH]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        let mut chunks = body.into_data_stream();
        let (mut n, mut count, mut sample, mut digest) = (0, 0, Vec::new(), Sha256::new());
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.unwrap();
            n += chunk.len() as u64;
            count += 1;
            digest.update(&chunk);
            sample.extend_from_slice(&chunk[..chunk.len().min(4096 - sample.len())]);
        }
        assert_eq!(n, expected);
        let hash = hex::encode(digest.finalize());
        s.puts.lock().await.push((n, hash.clone(), count));
        if s.reject_put_once.swap(false, SeqCst) {
            return reply(401, "upload token expired", Value::Null);
        }
        if path.ends_with("full.mp4") {
            return reply(
                507,
                &format!("quota exhausted {token} https://up.example/?sign=hide-me"),
                Value::Null,
            );
        }
        s.files.lock().await.insert(
            path.into_owned(),
            File {
                size: n,
                sample: sample.into(),
                hash,
            },
        );
        return reply(200, "success", Value::Null);
    }
    assert_eq!(parts.method, Method::POST);
    let data: Value =
        serde_json::from_slice(&axum::body::to_bytes(body, 4096).await.unwrap()).unwrap();
    let path = data["path"].as_str().unwrap_or("");
    match route {
        "fs/get" => {
            assert_eq!(data["password"], "");
            if path.ends_with("/forbidden") {
                return reply(403, "forbidden", Value::Null);
            }
            if path.ends_with("/broken") {
                return reply(500, "storage not found", Value::Null);
            }
            if path.ends_with("/offline") {
                return reply(404, "provider offline", Value::Null);
            }
            if path.ends_with("/always401") {
                return reply(401, "expired", Value::Null);
            }
            let files = s.files.lock().await;
            let Some(file) = files.get(path) else {
                return reply(500, "failed get file: object not found", Value::Null);
            };
            let mut raw = Url::parse(&format!("{}/raw", s.base)).unwrap();
            raw.query_pairs_mut().append_pair("path", path);
            reply(
                200,
                "success",
                json!({"size":file.size,"is_dir":false,"modified":"2026-01-02T03:04:05Z",
                "raw_url":raw.as_str(),"header":{"User-Agent":["pan.baidu.com"],"Referer":"https://pan.baidu.com/",
                "X-Provider":["one","two"],"Cookie":"pcs=provider","Authorization":token}}),
            )
        }
        "fs/mkdir" => {
            s.mkdirs.fetch_add(1, SeqCst);
            if path.ends_with("read-only") {
                return reply(500, "read-only mount", Value::Null);
            }
            s.directories.lock().await.insert(path.to_owned());
            reply(200, "success", Value::Null)
        }
        "fs/remove" => {
            let names = data["names"].as_array().unwrap();
            assert_eq!(names.len(), 1);
            let name = names[0].as_str().unwrap();
            if name == "locked" {
                return reply(500, "file locked", Value::Null);
            }
            let path = format!("{}/{name}", data["dir"].as_str().unwrap());
            if s.files.lock().await.remove(&path).is_some() {
                reply(200, "success", Value::Null)
            } else {
                reply(404, "file does not exist", Value::Null)
            }
        }
        _ => panic!("unexpected OpenList API {route}"),
    }
}

fn download_headers(h: &HeaderMap) {
    assert_eq!(h[header::USER_AGENT], "pan.baidu.com");
    assert_eq!(h[header::REFERER], "https://pan.baidu.com/");
    assert_eq!(
        h.get_all("x-provider")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    assert!(!h.contains_key(header::AUTHORIZATION));
}
async fn redirect(
    State(s): State<Arc<OpenList>>,
    h: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> HttpResponse {
    download_headers(&h);
    assert_eq!(h[header::COOKIE], "pcs=provider");
    let mut next = Url::parse(&format!("{}/blob", s.cdn)).unwrap();
    next.query_pairs_mut().append_pair("path", &params["path"]);
    if s.mode.load(SeqCst) == 3 {
        next.set_scheme("http").unwrap();
    }
    HttpResponse::builder()
        .status(302)
        .header(header::LOCATION, next.as_str())
        .body(Body::empty())
        .unwrap()
}
async fn download(
    State(s): State<Arc<OpenList>>,
    h: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> HttpResponse {
    download_headers(&h);
    assert!(!h.contains_key(header::COOKIE));
    s.downloads.fetch_add(1, SeqCst);
    if s.mode.load(SeqCst) == 4 {
        return HttpResponse::builder()
            .status(302)
            .header(header::LOCATION, "/blob?path=loop")
            .body(Body::empty())
            .unwrap();
    }
    let files = s.files.lock().await;
    let f = &files[&params["path"]];
    let response = HttpResponse::builder();
    if params["path"].ends_with("/huge.mp4") {
        assert_eq!(
            h[header::RANGE].to_str().unwrap(),
            format!("bytes={}-{}", f.size - 5, f.size - 1)
        );
        return response
            .status(206)
            .header(
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{}", f.size - 5, f.size - 1, f.size),
            )
            .body(Body::from("tail!"))
            .unwrap();
    }
    if params["path"].ends_with(".mp4") {
        assert_eq!(h[header::RANGE], "bytes=3-7");
        if s.mode.load(SeqCst) != 1 {
            let start = if s.mode.load(SeqCst) == 2 { 0 } else { 3 };
            return response
                .status(206)
                .header(header::CONTENT_RANGE, format!("bytes {start}-7/{}", f.size))
                .body(Body::from(f.sample.slice(3..8)))
                .unwrap();
        }
    }
    response.body(Body::from(f.sample.clone())).unwrap()
}

#[tokio::test]
async fn native_upload_probe_and_cross_origin_https_range() {
    let (s, api, cdn, trust) = OpenList::start().await;
    let credentials = json!({"token":"openlist-test-token"});
    let mut driver = OpenlistBackend::new(Config::new(&s.config(), &credentials).unwrap()).unwrap();
    driver.download = download_client()
        .add_root_certificate(trust)
        .build()
        .unwrap();
    let b = StorageBackend::Openlist(Arc::new(driver), permit().await);
    let key = "年/100% #?.mp4";
    let data = memory(b"abcdefghijklmnopqrstuvwxyz");
    b.put_new(key, &data, "video/mp4").await.unwrap();
    assert!(matches!(
        b.put_new(key, &data, "video/mp4").await,
        Err(StorageError::Conflict)
    ));
    b.put_new("年/other.mp4", &data, "video/mp4").await.unwrap();
    assert_eq!(s.mkdirs.load(SeqCst), 1);
    let stat = b.stat(key, None).await.unwrap().unwrap();
    assert_eq!(
        (stat.size, stat.version.as_deref()),
        (26, Some("2026-01-02T03:04:05Z"))
    );
    let r = ByteRange {
        start: 3,
        end_inclusive: 7,
    };
    for mode in [0, 1] {
        s.mode.store(mode, SeqCst);
        let stream = b.get_stream(key, None, Some(r)).await.unwrap();
        assert_eq!(
            (stream.total_size, stream.content_length, stream.range),
            (26, 5, Some(r))
        );
        assert_eq!(read(stream).await, b"defgh");
    }
    s.mode.store(2, SeqCst);
    assert!(b.get_stream(key, None, Some(r)).await.is_err());
    let downloads = s.downloads.load(SeqCst);
    assert!(b.get_bounded(key, None, 25).await.is_err());
    s.mode.store(3, SeqCst);
    assert!(b.get_stream(key, None, Some(r)).await.is_err());
    assert_eq!(s.downloads.load(SeqCst), downloads);
    s.mode.store(4, SeqCst);
    assert!(b.get_stream(key, None, Some(r)).await.is_err());
    assert_eq!(s.downloads.load(SeqCst) - downloads, 5);
    s.mode.store(0, SeqCst);
    let stats = b.probe().await.unwrap();
    assert_eq!((stats.available_bytes, stats.total_bytes), (None, None));
    let size = (8_u64 << 30) + 5;
    s.files.lock().await.insert(
        "/baidu/piccove/huge.mp4".to_owned(),
        File {
            size,
            sample: Bytes::new(),
            hash: String::new(),
        },
    );
    let tail = ByteRange {
        start: size - 5,
        end_inclusive: size - 1,
    };
    let stream = b.get_stream("huge.mp4", None, Some(tail)).await.unwrap();
    assert_eq!((stream.total_size, stream.content_length), (size, 5));
    assert_eq!(read(stream).await, b"tail!");
    b.delete("huge.mp4", None).await.unwrap();
    b.delete(key, None).await.unwrap();
    b.delete(key, None).await.unwrap();
    b.delete("年/other.mp4", None).await.unwrap();
    assert!(s.files.lock().await.is_empty());
    assert!(matches!(
        b.stat("forbidden", None).await,
        Err(StorageError::AuthExpired)
    ));
    for (key, message) in [
        ("offline", "provider offline"),
        ("broken", "storage not found"),
    ] {
        assert!(
            matches!(b.stat(key,None).await, Err(StorageError::Unavailable(s)) if s.contains(message))
        );
    }
    assert!(
        matches!(b.put_new("read-only/a",&data,"video/mp4").await,Err(StorageError::Unavailable(s)) if s.contains("read-only mount"))
    );
    assert!(
        matches!(b.put_new("full.mp4",&data,"video/mp4").await,Err(StorageError::Unavailable(s)) if s.contains("507") && s.contains("quota exhausted") && !s.contains("openlist-test-token") && !s.contains("hide-me"))
    );
    assert!(
        matches!(b.delete("locked",None).await,Err(StorageError::Unavailable(s)) if s.contains("file locked"))
    );
    let expired =
        OpenlistBackend::new(Config::new(&s.config(), &json!({"token":"expired"})).unwrap())
            .unwrap();
    assert!(matches!(
        expired.stat(key).await,
        Err(StorageError::AuthExpired)
    ));
    assert_eq!(s.logins.load(SeqCst), 0);
    api.stop().await;
    cdn.stop().await;
}

#[tokio::test]
async fn per_location_single_flight_login_and_replayable_staged_upload() {
    let (s, api, cdn, _) = OpenList::start().await;
    let cache = Cache::default();
    let id = Uuid::new_v4();
    let config = s.config();
    let credentials = json!({"password":"pw-value"});
    let a = cache.get(id, &config, &credentials).unwrap();
    let b = cache.get(id, &config, &credentials).unwrap();
    assert!(a.stat("initial").await.unwrap().is_none());
    assert_eq!(s.logins.load(SeqCst), 1);
    s.expire.store(true, SeqCst);
    let (x, y) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(a.stat("a"), b.stat("b"))
    })
    .await
    .unwrap();
    assert!(x.unwrap().is_none() && y.unwrap().is_none());
    assert_eq!(s.logins.load(SeqCst), 2);
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let block = vec![42; TRANSFER_CHUNK];
    let mut digest = Sha256::new();
    for _ in 0..17 {
        file.write_all(&block).unwrap();
        digest.update(&block);
    }
    let source = PayloadSource::StagedFile {
        path: file.path().into(),
        len: 17 * TRANSFER_CHUNK as u64,
        sha256: hex::encode(digest.finalize()),
    };
    s.reject_put_once.store(true, SeqCst);
    a.put_new("large.mp4", &source, "video/mp4").await.unwrap();
    assert_eq!(s.logins.load(SeqCst), 3);
    let puts = s.puts.lock().await;
    assert_eq!(puts.len(), 2);
    assert!(puts.iter().all(|(len, digest, chunks)| *len == source.len()
        && digest == source.hash()
        && *chunks > 1));
    drop(puts);
    assert_eq!(
        s.files.lock().await["/baidu/piccove/large.mp4"].hash,
        source.hash()
    );
    assert!(matches!(
        a.stat("always401").await,
        Err(StorageError::AuthExpired)
    ));
    assert_eq!(s.logins.load(SeqCst), 4);
    let other = cache.get(Uuid::new_v4(), &config, &credentials).unwrap();
    assert!(other.stat("new").await.unwrap().is_none());
    assert_eq!(s.logins.load(SeqCst), 5);
    let changed = cache
        .get(id, &config, &json!({"password":"wrong"}))
        .unwrap();
    assert!(
        matches!(changed.stat("new").await,Err(StorageError::Unavailable(s)) if s.contains("login refused"))
    );
    api.stop().await;
    cdn.stop().await;
}
