use super::*;

const CHUNK: u64 = 8 * MIB;
const ROOT: &str = "root-folder";
#[derive(Clone, Default)]
struct File {
    name: String,
    parent: String,
    size: u64,
    offset: u64,
    complete: bool,
    small: Vec<u8>,
}
struct Google {
    base: String,
    creates: AtomicUsize,
    lists: AtomicUsize,
    files: Mutex<HashMap<String, File>>,
    blocks: Mutex<Vec<String>>,
    status_queries: AtomicUsize,
    unlimited: std::sync::atomic::AtomicBool,
}
async fn handle(State(g): State<Arc<Google>>, req: Request) -> Response {
    let path = req.uri().path().to_owned();
    let q = params(req.uri().query().unwrap_or(""));
    let method = req.method().clone();
    if let Some(id) = path.strip_prefix("/session/") {
        assert_eq!(method, Method::PUT);
        let file = g.files.lock().await[id].clone();
        let next = file.size.min(file.offset + CHUNK);
        let range = req.headers()[header::CONTENT_RANGE]
            .to_str()
            .unwrap()
            .to_owned();
        if range == format!("bytes */{}", file.size) && file.size != 0 {
            assert_eq!(file.name, "resumed.mp4");
            g.status_queries.fetch_add(1, Ordering::SeqCst);
            return (
                StatusCode::PERMANENT_REDIRECT,
                [(header::RANGE, format!("bytes=0-{}", file.offset - 1))],
            )
                .into_response();
        }
        let small = if file.size > CHUNK {
            g.blocks.lock().await.push(range);
            check_block(req, file.offset, next, file.size, CHUNK).await;
            vec![]
        } else {
            if file.size == 0 {
                assert_eq!(range, "bytes */0");
            }
            let bytes = axum::body::to_bytes(req.into_body(), 1024).await.unwrap();
            assert_eq!(bytes.len() as u64, file.size);
            bytes.to_vec()
        };
        let mut files = g.files.lock().await;
        let file = files.get_mut(id).unwrap();
        if file.name == "resumed.mp4" && file.offset == 0 {
            // The server stored only a prefix before the first response was lost.
            file.offset = CHUNK / 2 + 17;
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        file.offset = next;
        if next == file.size {
            file.complete = true;
            file.small = small;
            return (StatusCode::CREATED, Json(json!({"id":id}))).into_response();
        }
        return (
            StatusCode::PERMANENT_REDIRECT,
            [(header::RANGE, format!("bytes=0-{}", next - 1))],
        )
            .into_response();
    }
    assert_bearer(req.headers(), "api-access");
    assert_eq!(q["supportsAllDrives"], "true");
    match (method, path.as_str()) {
        (Method::GET, "/drive/v3/files") => {
            g.lists.fetch_add(1, Ordering::SeqCst);
            assert_eq!(q["includeItemsFromAllDrives"], "true");
            assert_eq!(q["corpora"], "drive");
            assert_eq!(q["driveId"], "shared-drive");
            let query = &q["q"];
            assert!(query.contains("trashed = false"));
            let id = if query.contains("mimeType = 'application/vnd.google-apps.folder'") {
                assert!(query.contains("'root-folder' in parents"));
                if query.contains("name = '2026\\'s'") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    (g.creates.load(Ordering::SeqCst) > 0).then(|| "date-id".to_owned())
                } else {
                    None
                }
            } else {
                g.files
                    .lock()
                    .await
                    .iter()
                    .find(|(_, f)| {
                        f.complete
                            && query.contains(&format!("'{}' in parents", f.parent))
                            && query.contains(&format!("name = '{}'", f.name))
                    })
                    .map(|(id, _)| id.clone())
            };
            Json(json!({"files":id.into_iter().map(|id|json!({"id":id})).collect::<Vec<_>>()}))
                .into_response()
        }
        (Method::POST, "/drive/v3/files") => {
            let meta: Value =
                serde_json::from_slice(&axum::body::to_bytes(req.into_body(), 1024).await.unwrap())
                    .unwrap();
            assert_eq!(
                meta,
                json!({"name":"2026's","parents":[ROOT],"mimeType":"application/vnd.google-apps.folder"})
            );
            g.creates.fetch_add(1, Ordering::SeqCst);
            Json(json!({"id":"date-id"})).into_response()
        }
        (Method::POST, "/upload/drive/v3/files") => {
            assert_eq!(q["uploadType"], "resumable");
            let size = req.headers()["x-upload-content-length"]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let mime = req.headers()["x-upload-content-type"]
                .to_str()
                .unwrap()
                .to_owned();
            let meta: Value =
                serde_json::from_slice(&axum::body::to_bytes(req.into_body(), 1024).await.unwrap())
                    .unwrap();
            let name = meta["name"].as_str().unwrap();
            if name == "video.mp4" {
                assert_eq!(mime, "video/mp4");
            }
            let id = Uuid::new_v4().to_string();
            g.files.lock().await.insert(
                id.clone(),
                File {
                    name: name.into(),
                    parent: meta["parents"][0].as_str().unwrap().into(),
                    size,
                    ..Default::default()
                },
            );
            (
                StatusCode::OK,
                [(header::LOCATION, format!("{}/session/{id}", g.base))],
            )
                .into_response()
        }
        (Method::GET, "/drive/v3/about") => {
            assert_eq!(q["fields"], "storageQuota");
            let limit = if g.unlimited.load(Ordering::SeqCst) {
                json!({})
            } else {
                json!({"usage":"25","limit":"100"})
            };
            Json(json!({"storageQuota":limit})).into_response()
        }
        (method, p) if p.starts_with("/drive/v3/files/") => {
            let id = p.strip_prefix("/drive/v3/files/").unwrap();
            let mut files = g.files.lock().await;
            if method == Method::DELETE {
                return if files.remove(id).is_some() {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::NOT_FOUND
                }
                .into_response();
            }
            assert_eq!(method, Method::GET);
            if id == "trashed" {
                return Json(json!({"id":id,"trashed":true})).into_response();
            }
            let Some(f) = files.get(id) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if q.get("alt").is_some_and(|s| s == "media") {
                if f.size <= CHUNK {
                    return byte_response(&f.small, req.headers());
                }
                let range =
                    parse_range(req.headers()[header::RANGE].to_str().unwrap(), f.size).unwrap();
                let bytes: Vec<_> = (range.start..=range.end_inclusive)
                    .map(|i| b'A' + (i / CHUNK) as u8)
                    .collect();
                return (
                    StatusCode::PARTIAL_CONTENT,
                    [(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", range.start, range.end_inclusive, f.size),
                    )],
                    bytes,
                )
                    .into_response();
            }
            assert_eq!(q["fields"], "id,size,md5Checksum,trashed");
            Json(json!({"id":id,"size":f.size.to_string(),"md5Checksum":"md5","trashed":false}))
                .into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::test]
async fn same_directory_concurrent_uploads_resumable_ranges_and_quota_probe() {
    let (base, sock, root) = https_listener().await;
    let g = Arc::new(Google {
        base,
        creates: 0.into(),
        lists: 0.into(),
        files: Default::default(),
        blocks: Default::default(),
        status_queries: 0.into(),
        unlimited: false.into(),
    });
    let server = TestServer::start(
        sock,
        Router::new().fallback(any(handle)).with_state(g.clone()),
    );
    let (state, loc) = drive_fixture(
        &g.base,
        trusted(&[root]),
        StorageKind::Gdrive,
        json!({"account_id":"owner","root_folder_id":ROOT,"drive_id":"shared-drive"}),
    )
    .await;
    let (a, b) = (
        loc.backend(&state).await.unwrap(),
        loc.backend(&state).await.unwrap(),
    );
    let (temp, video) = staged(CHUNK + 13, CHUNK);
    let small = memory(b"photo");
    let (movie, photo) = tokio::join!(
        a.put_new("2026's/video.mp4", &video, "video/mp4"),
        b.put_new("2026's/a.jpg", &small, "image/jpeg")
    );
    let movie = movie.unwrap().remote_id.unwrap();
    let photo = photo.unwrap().remote_id.unwrap();
    assert_ne!(movie, photo);
    assert_eq!(g.creates.load(Ordering::SeqCst), 1);
    assert_eq!(
        *g.blocks.lock().await,
        [
            format!("bytes 0-{}/{}", CHUNK - 1, video.len()),
            format!("bytes {CHUNK}-{}/{}", video.len() - 1, video.len())
        ]
    );
    assert!(matches!(
        a.put_new("2026's/video.mp4", &video, "video/mp4").await,
        Err(StorageError::Conflict)
    ));
    assert_eq!(
        a.stat("2026's/video.mp4", None)
            .await
            .unwrap()
            .unwrap()
            .size,
        video.len()
    );
    assert!(a.stat("missing/file", None).await.unwrap().is_none());
    assert!(a.stat("", Some("trashed")).await.unwrap().is_none());
    assert_eq!(g.creates.load(Ordering::SeqCst), 1);
    let lists = g.lists.load(Ordering::SeqCst);
    assert_eq!(
        a.stat("", Some(&movie))
            .await
            .unwrap()
            .unwrap()
            .version
            .as_deref(),
        Some("md5")
    );
    let range = ByteRange {
        start: CHUNK - 1,
        end_inclusive: CHUNK + 2,
    };
    let stream = a
        .get_stream("moved/key", Some(&movie), Some(range))
        .await
        .unwrap();
    assert_eq!(stream.range, Some(range));
    assert_eq!(stream.total_size, video.len());
    assert_eq!(read(stream).await, b"ABBB");
    assert_eq!(b.get_bounded("", Some(&photo), 5).await.unwrap(), b"photo");
    a.delete("", Some(&movie)).await.unwrap();
    a.delete("", Some(&movie)).await.unwrap();
    assert!(a.stat("", Some(&movie)).await.unwrap().is_none());
    assert_eq!(g.lists.load(Ordering::SeqCst), lists);
    b.delete("2026's/a.jpg", None).await.unwrap();
    let resumed = a
        .put_new("2026's/resumed.mp4", &video, "video/mp4")
        .await
        .unwrap();
    assert_eq!(g.status_queries.load(Ordering::SeqCst), 1);
    assert_eq!(
        g.blocks.lock().await.last().unwrap(),
        &format!(
            "bytes {}-{}/{}",
            CHUNK / 2 + 17,
            video.len() - 1,
            video.len()
        )
    );
    a.delete("", resumed.remote_id.as_deref()).await.unwrap();
    let empty = a
        .put_new("empty", &memory(b""), "application/octet-stream")
        .await
        .unwrap();
    a.delete("", empty.remote_id.as_deref()).await.unwrap();
    let stats = a.probe().await.unwrap();
    assert_eq!(
        (stats.available_bytes, stats.total_bytes),
        (Some(75), Some(100))
    );
    g.unlimited.store(true, Ordering::SeqCst);
    let stats = a.probe().await.unwrap();
    assert_eq!((stats.available_bytes, stats.total_bytes), (None, None));
    assert!(g.files.lock().await.is_empty());
    temp.close().unwrap();
    server.stop().await;
}
