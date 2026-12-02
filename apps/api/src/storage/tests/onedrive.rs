use super::*;

const CHUNK: u64 = 10 * MIB;
const VIDEO: u64 = 12 * MIB;
#[derive(Clone)]
struct File {
    id: String,
    path: String,
    bytes: Vec<u8>,
    size: u64,
}
#[derive(Default)]
struct Graph {
    cdn: String,
    files: Mutex<Vec<File>>,
    sessions: Mutex<HashMap<String, String>>,
    blocks: Mutex<Vec<String>>,
    downloads: AtomicUsize,
    cancels: AtomicUsize,
    folder_exists: std::sync::atomic::AtomicBool,
}
async fn graph(State(g): State<Arc<Graph>>, req: Request) -> Response {
    assert_bearer(req.headers(), "api-access");
    let path = percent_encoding::percent_decode_str(req.uri().path())
        .decode_utf8()
        .unwrap()
        .into_owned();
    let q = params(req.uri().query().unwrap_or(""));
    if path == "/v1.0/drives/drive" {
        assert_eq!(q["$select"], "quota");
        return Json(json!({"quota":{"remaining":70,"total":100}})).into_response();
    }
    let item = path.strip_prefix("/v1.0/drives/drive/items/").unwrap();
    let method = req.method().clone();
    if method == Method::POST && item == "parent-id/children" {
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(req.into_body(), 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            body,
            json!({"name":"day","folder":{},"@microsoft.graph.conflictBehavior":"fail"})
        );
        g.folder_exists.store(true, Ordering::SeqCst);
        return (
            StatusCode::CREATED,
            Json(json!({"id":"day-id","folder":{}})),
        )
            .into_response();
    }
    if method == Method::GET && q.get("$select").is_some_and(|s| s == "id,folder") {
        return match item {
            "root:/PicCove:" => Json(json!({"id":"parent-id","folder":{}})).into_response(),
            "root:/PicCove/day:" => StatusCode::NOT_FOUND.into_response(),
            _ => panic!("unexpected folder {item}"),
        };
    }
    if let Some(full) = item
        .strip_prefix("root:")
        .and_then(|p| p.strip_suffix(":/createUploadSession"))
    {
        assert_eq!(method, Method::POST);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(req.into_body(), 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            body,
            json!({"item":{"@microsoft.graph.conflictBehavior":"fail"}})
        );
        let id = Uuid::new_v4().to_string();
        g.sessions.lock().await.insert(id.clone(), full.to_owned());
        return Json(json!({"uploadUrl":format!("{}/upload/{id}?sig=fixture",g.cdn)}))
            .into_response();
    }
    if method == Method::PUT {
        let full = item
            .strip_prefix("root:")
            .unwrap()
            .strip_suffix(":/content")
            .unwrap();
        assert_eq!(q["@microsoft.graph.conflictBehavior"], "fail");
        if full.starts_with("/PicCove/day/") && !g.folder_exists.load(Ordering::SeqCst) {
            return StatusCode::NOT_FOUND.into_response();
        }
        if g.files.lock().await.iter().any(|f| f.path == full) {
            return StatusCode::CONFLICT.into_response();
        }
        let size = req.headers()[header::CONTENT_LENGTH]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        assert!(size <= 4 * MIB);
        let bytes = if size == 4 * MIB {
            let mut count = 0;
            let mut stream = req.into_body().into_data_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.unwrap();
                assert!(chunk.iter().all(|b| *b == b'A'));
                count += chunk.len();
            }
            assert_eq!(count as u64, size);
            vec![]
        } else {
            axum::body::to_bytes(req.into_body(), 1024)
                .await
                .unwrap()
                .to_vec()
        };
        let id = Uuid::new_v4().to_string();
        g.files.lock().await.push(File {
            id: id.clone(),
            path: full.into(),
            bytes,
            size,
        });
        return (StatusCode::CREATED, Json(json!({"id":id}))).into_response();
    }
    let (address, content) = item
        .strip_suffix("/content")
        .map_or((item, false), |p| (p, true));
    let full = address
        .strip_prefix("root:")
        .and_then(|p| p.strip_suffix(':'));
    if address == "deleted-file" {
        return Json(json!({"deleted":{}})).into_response();
    }
    let mut files = g.files.lock().await;
    let Some(index) = files
        .iter()
        .position(|f| f.id == address || Some(f.path.as_str()) == full)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let f = &files[index];
    if method == Method::DELETE {
        files.remove(index);
        return StatusCode::NO_CONTENT.into_response();
    }
    assert_eq!(method, Method::GET);
    if content {
        if f.size == VIDEO {
            return (
                StatusCode::FOUND,
                [(
                    header::LOCATION,
                    format!("{}/cdn/{}?sig=fixture", g.cdn, f.id),
                )],
            )
                .into_response();
        }
        return byte_response(&f.bytes, req.headers());
    }
    assert_eq!(q["$select"], "id,size,eTag,deleted");
    Json(json!({"id":f.id,"size":f.size,"eTag":"version"})).into_response()
}
async fn signed_origin(State(g): State<Arc<Graph>>, req: Request) -> Response {
    assert!(!req.headers().contains_key(header::AUTHORIZATION));
    assert!(!req.headers().contains_key(header::COOKIE));
    assert_eq!(req.uri().query(), Some("sig=fixture"));
    let path = req.uri().path().to_owned();
    if let Some(id) = path.strip_prefix("/upload/") {
        let full = g.sessions.lock().await[id].clone();
        if req.method() == Method::DELETE {
            assert!(g.sessions.lock().await.remove(id).is_some());
            g.cancels.fetch_add(1, Ordering::SeqCst);
            return StatusCode::NO_CONTENT.into_response();
        }
        assert_eq!(req.method(), Method::PUT);
        let range = req.headers()[header::CONTENT_RANGE]
            .to_str()
            .unwrap()
            .to_string();
        let first = range.starts_with("bytes 0-");
        g.blocks.lock().await.push(range);
        if first {
            check_block(req, 0, CHUNK, VIDEO, CHUNK).await;
            return (
                StatusCode::ACCEPTED,
                Json(json!({"nextExpectedRanges":[format!("{CHUNK}-")]})),
            )
                .into_response();
        }
        check_block(req, CHUNK, VIDEO, VIDEO, CHUNK).await;
        if full.ends_with("/bad.mp4") {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        g.sessions.lock().await.remove(id);
        g.files.lock().await.push(File {
            id: id.into(),
            path: full,
            bytes: vec![],
            size: VIDEO,
        });
        return (StatusCode::CREATED, Json(json!({"id":id}))).into_response();
    }
    let id = path.strip_prefix("/cdn/").unwrap();
    assert!(g.files.lock().await.iter().any(|f| f.id == id));
    assert_eq!(
        req.headers()[header::RANGE],
        format!("bytes={}-{}", CHUNK - 1, CHUNK + 2)
    );
    g.downloads.fetch_add(1, Ordering::SeqCst);
    (
        StatusCode::PARTIAL_CONTENT,
        [(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{VIDEO}", CHUNK - 1, CHUNK + 2),
        )],
        b"ABBB".as_slice(),
    )
        .into_response()
}

#[tokio::test]
async fn graph_direct_and_session_uploads_stream_ranges_to_a_separate_unsigned_origin() {
    let (base, api, graph_root) = https_listener().await;
    let (cdn_url, cdn, cdn_root) = https_listener().await;
    let g = Arc::new(Graph {
        cdn: cdn_url,
        ..Default::default()
    });
    let cdn = TestServer::start(
        cdn,
        Router::new()
            .fallback(any(signed_origin))
            .with_state(g.clone()),
    );
    let graph = TestServer::start(
        api,
        Router::new().fallback(any(graph)).with_state(g.clone()),
    );
    let (mut state, loc) = drive_fixture(
        &base,
        trusted(std::slice::from_ref(&graph_root)),
        StorageKind::Onedrive,
        json!({"drive_id":"drive","root_path":"/PicCove","tenant":"common"}),
    )
    .await;
    let graph_trust_only = loc.backend(&state).await.unwrap();
    state.storage.oauth.http = std::sync::OnceLock::from(Ok(trusted(&[graph_root, cdn_root])));
    let backend = loc.backend(&state).await.unwrap();
    let name = "day/图 #?.jpg";
    let small = memory(b"image");
    let photo = backend
        .put_new(name, &small, "image/jpeg")
        .await
        .unwrap()
        .remote_id
        .unwrap();
    assert!(g.folder_exists.load(Ordering::SeqCst));
    assert!(matches!(
        backend.put_new(name, &small, "image/jpeg").await,
        Err(StorageError::Conflict)
    ));
    let r = ByteRange {
        start: 1,
        end_inclusive: 3,
    };
    assert_eq!(
        read(backend.get_stream(name, None, Some(r)).await.unwrap()).await,
        b"mag"
    );
    assert_eq!(
        backend.get_bounded("", Some(&photo), 5).await.unwrap(),
        b"image"
    );
    let (boundary, b) = staged(4 * MIB, CHUNK);
    let id = backend
        .put_new("threshold", &b, "application/octet-stream")
        .await
        .unwrap()
        .remote_id
        .unwrap();
    assert!(g.blocks.lock().await.is_empty());
    backend.delete("", Some(&id)).await.unwrap();
    boundary.close().unwrap();
    let (temp, video) = staged(VIDEO, CHUNK);
    let movie = backend
        .put_new("video.mp4", &video, "video/mp4")
        .await
        .unwrap()
        .remote_id
        .unwrap();
    assert_eq!(
        *g.blocks.lock().await,
        [
            format!("bytes 0-{}/{VIDEO}", CHUNK - 1),
            format!("bytes {CHUNK}-{}/{VIDEO}", VIDEO - 1)
        ]
    );
    let stat = backend.stat("", Some(&movie)).await.unwrap().unwrap();
    assert_eq!(stat.size, VIDEO);
    assert_eq!(stat.version.as_deref(), Some("version"));
    assert!(backend
        .stat("", Some("deleted-file"))
        .await
        .unwrap()
        .is_none());
    let r = ByteRange {
        start: CHUNK - 1,
        end_inclusive: CHUNK + 2,
    };
    assert!(matches!(
        graph_trust_only.get_stream("", Some(&movie), Some(r)).await,
        Err(StorageError::Unavailable(_))
    ));
    assert_eq!(g.downloads.load(Ordering::SeqCst), 0);
    let stream = backend
        .get_stream("obsolete/path", Some(&movie), Some(r))
        .await
        .unwrap();
    assert_eq!(stream.total_size, VIDEO);
    assert_eq!(stream.range, Some(r));
    assert_eq!(read(stream).await, b"ABBB");
    assert_eq!(g.downloads.load(Ordering::SeqCst), 1);
    assert!(backend
        .put_new("bad.mp4", &video, "video/mp4")
        .await
        .is_err());
    assert!(g.sessions.lock().await.is_empty());
    assert_eq!(g.cancels.load(Ordering::SeqCst), 1);
    backend.delete("", Some(&movie)).await.unwrap();
    backend.delete("", Some(&movie)).await.unwrap();
    assert!(backend.stat("", Some(&movie)).await.unwrap().is_none());
    backend.delete(name, None).await.unwrap();
    let stats = backend.probe().await.unwrap();
    assert_eq!(
        (stats.available_bytes, stats.total_bytes),
        (Some(70), Some(100))
    );
    assert!(g.files.lock().await.is_empty());
    temp.close().unwrap();
    graph.stop().await;
    cdn.stop().await;
}
