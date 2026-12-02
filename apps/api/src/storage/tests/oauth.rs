use super::*;
use crate::storage::test_support::{listener, memory, read, tls, TestServer, TlsListener};
use axum::{extract::Form, routing::any};
use std::sync::atomic::{AtomicUsize, Ordering};

#[path = "gdrive.rs"]
mod gdrive;
#[path = "onedrive.rs"]
mod onedrive;

async fn https_listener() -> (String, TlsListener, reqwest::Certificate) {
    let socket = listener().await;
    let address = format!("https://{}", socket.local_addr().unwrap());
    let (listener, certificate) = tls(socket);
    (address, listener, certificate)
}
fn trusted(roots: &[reqwest::Certificate]) -> Client {
    roots
        .iter()
        .cloned()
        .fold(drive_http(), |b, c| b.add_root_certificate(c))
        .build()
        .unwrap()
}
fn test_endpoints(base: &str) -> Arc<Endpoints> {
    Arc::new(Endpoints {
        google_authorize: format!("{base}/google/authorize"),
        google_token: format!("{base}/google/token"),
        google_api: base.into(),
        microsoft_login: base.into(),
        graph: base.into(),
    })
}
fn params(query: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}
fn staged(size: u64, block: u64) -> (tempfile::NamedTempFile, PayloadSource) {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut hash = Sha256::new();
    let mut offset = 0;
    while offset < size {
        let n = TRANSFER_CHUNK.min((size - offset) as usize);
        let bytes = vec![b'A' + (offset / block) as u8; n];
        file.write_all(&bytes).unwrap();
        hash.update(bytes);
        offset += n as u64;
    }
    let source = PayloadSource::StagedFile {
        path: file.path().into(),
        len: size,
        sha256: hex::encode(hash.finalize()),
    };
    (file, source)
}
fn location_fixture(kind: StorageKind, config: Value) -> StorageLocation {
    StorageLocation {
        id: Uuid::new_v4(),
        kind,
        provider: kind.provider().into(),
        config,
        credentials_cipher: None,
        path: None,
        identity: String::new(),
        enabled: true,
        max_bytes: None,
        allow_user_select: false,
        health_status: "ok".into(),
        delivery_mode: "proxy".into(),
        public_base_url: None,
    }
}
async fn drive_fixture(
    base: &str,
    http: Client,
    kind: StorageKind,
    config: Value,
) -> (AppState, StorageLocation) {
    let mut state = crate::tests::test_state();
    state.storage.oauth.endpoints = test_endpoints(base);
    state.storage.oauth.http.set(Ok(http)).unwrap();
    let loc = location_fixture(kind, config);
    *state.storage.oauth.slot(loc.id).lock().await = Some(CachedAccessToken {
        value: "api-access".into(),
        expires: Instant::now() + TTL,
        pending_cipher: None,
    });
    (state, loc)
}
fn assert_bearer(headers: &HeaderMap, expected: &str) {
    assert_eq!(
        headers.get(header::AUTHORIZATION).unwrap(),
        format!("Bearer {expected}").as_str()
    );
}
async fn check_block(request: Request, start: u64, next: u64, total: u64, block: u64) {
    assert_eq!(
        request.headers()[header::CONTENT_LENGTH],
        (next - start).to_string()
    );
    assert_eq!(
        request.headers()[header::CONTENT_RANGE],
        format!("bytes {start}-{}/{total}", next - 1)
    );
    let mut stream = request.into_body().into_data_stream();
    let mut position = start;
    while let Some(chunk) = stream.next().await {
        let mut chunk = chunk.unwrap();
        while !chunk.is_empty() {
            let n = chunk.len().min((block - position % block) as usize);
            let expected = b'A' + (position / block) as u8;
            assert!(chunk.split_to(n).iter().all(|b| *b == expected));
            position += n as u64;
        }
    }
    assert_eq!(position, next);
}
fn byte_response(data: &[u8], headers: &HeaderMap) -> Response {
    let total = data.len();
    if let Some(header) = headers.get(header::RANGE) {
        let range = parse_range(header.to_str().unwrap(), total as u64).unwrap();
        let (start, end) = (range.start as usize, range.end_inclusive as usize);
        (
            StatusCode::PARTIAL_CONTENT,
            [(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total}"),
            )],
            data[start..=end].to_vec(),
        )
            .into_response()
    } else {
        data.to_vec().into_response()
    }
}

struct App {
    state: Arc<AppState>,
    server: TestServer,
    browser: Client,
    admin: String,
    other: String,
    ordinary: String,
}
impl App {
    async fn start(pool: PgPool, base: &str, root: reqwest::Certificate) -> Self {
        let listener = listener().await;
        let mut state = crate::tests::test_state();
        state.public_base_url = format!("http://{}", listener.local_addr().unwrap());
        state.origin = state.public_base_url.clone();
        state.pool = pool;
        state.storage.oauth.endpoints = test_endpoints(base);
        state
            .storage
            .oauth
            .http
            .set(Ok(trusted(std::slice::from_ref(&root))))
            .unwrap();
        let mut cookies = Vec::new();
        let mut tx = state.pool.begin().await.unwrap();
        for (name, is_admin) in [("owner", true), ("second", true), ("member", false)] {
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO users(id,username,password_hash,is_admin) VALUES($1,$2,'fixture',$3)",
            )
            .bind(id)
            .bind(name)
            .bind(is_admin)
            .execute(&mut *tx)
            .await
            .unwrap();
            cookies.push(format!(
                "piccove_session={}",
                issue_session(&mut tx, id).await.unwrap()
            ));
        }
        tx.commit().await.unwrap();
        let [admin, other, ordinary] = cookies.try_into().unwrap();
        let state = Arc::new(state);
        Self {
            server: TestServer::start(listener, crate::router(state.clone())),
            state,
            browser: Client::builder()
                .add_root_certificate(root)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            admin,
            other,
            ordinary,
        }
    }
    fn request(&self, method: Method, path: &str, cookie: &str) -> RequestBuilder {
        self.browser
            .request(method, format!("{}{path}", self.state.public_base_url))
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, &self.state.origin)
    }
    async fn location(&self, kind: StorageKind) -> StorageLocation {
        sqlx::query_as("SELECT * FROM storage_locations WHERE kind=$1")
            .bind(kind)
            .fetch_one(&self.state.pool)
            .await
            .unwrap()
    }
}
const START: &str = "/api/v1/storage-oauth/start";
const CALLBACK: &str = "/api/v1/storage-oauth/callback";
const LOCATIONS: &str = "/api/v1/storage-locations";

#[derive(Default)]
struct IdentityProvider {
    codes: StdMutex<HashMap<String, (String, String)>>,
    exchanges: AtomicUsize,
}
async fn authorize(
    State(idp): State<Arc<IdentityProvider>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "client");
    assert!(!q.contains_key("client_secret"));
    let code = Uuid::new_v4().to_string();
    idp.codes.lock().unwrap().insert(
        code.clone(),
        (q["code_challenge"].clone(), q["redirect_uri"].clone()),
    );
    let mut redirect = Url::parse(&q["redirect_uri"]).unwrap();
    redirect
        .query_pairs_mut()
        .append_pair("state", &q["state"])
        .append_pair("code", &code);
    Redirect::to(redirect.as_str()).into_response()
}
async fn exchange(
    State(idp): State<Arc<IdentityProvider>>,
    Form(q): Form<HashMap<String, String>>,
) -> Json<Value> {
    assert_eq!(q["grant_type"], "authorization_code");
    assert_eq!(q["client_secret"], "client-secret-fixture");
    let (challenge, redirect) = idp.codes.lock().unwrap().remove(&q["code"]).unwrap();
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(&q["code_verifier"])),
        challenge
    );
    assert_eq!(q["redirect_uri"], redirect);
    idp.exchanges.fetch_add(1, Ordering::SeqCst);
    Json(
        json!({"access_token":"access-fixture","refresh_token":"refresh-fixture","expires_in":3600}),
    )
}
#[test]
fn tickets_expire_without_being_consumed_by_another_admin() {
    let pool = Tickets::default();
    let owner = Uuid::new_v4();
    let before = Instant::now();
    let key = pool.insert(owner, 42).unwrap();
    assert!(pool
        .access(&key, Uuid::new_v4(), |entry| entry.remove())
        .is_err());
    let mut entries = pool.0.lock().unwrap();
    let entry = entries.get_mut(&key).unwrap();
    assert!(entry.expires >= before + Duration::from_secs(600));
    assert!(entry.expires <= Instant::now() + Duration::from_secs(600));
    entry.expires = before;
    drop(entries);
    assert!(pool.access(&key, owner, |entry| entry.remove()).is_err());
    assert!(pool.0.lock().unwrap().is_empty());
}

async fn google_account(h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    assert_bearer(&h, "access-fixture");
    assert_eq!(q["fields"], "user,storageQuota");
    assert_eq!(q["supportsAllDrives"], "true");
    Json(json!({"user":{"emailAddress":"owner@example.test"},"storageQuota":{}}))
}
async fn microsoft_account(h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    assert_bearer(&h, "access-fixture");
    assert_eq!(q["$select"], "id,owner,quota");
    Json(json!({"id":"drive-id","owner":{"user":{"email":"owner@example.test"}},"quota":{}}))
}
#[sqlx::test]
async fn pkce_browser_authorization_creates_and_reconnects_both_drive_types(pool: PgPool) {
    let (base, upstream, root) = https_listener().await;
    let idp = Arc::new(IdentityProvider::default());
    let routes = Router::new()
        .route("/google/authorize", get(authorize))
        .route("/google/token", post(exchange))
        .route("/organizations/oauth2/v2.0/authorize", get(authorize))
        .route("/organizations/oauth2/v2.0/token", post(exchange))
        .route("/drive/v3/about", get(google_account))
        .route(
            "/drive/v3/files/root",
            get(|h: HeaderMap| async move {
                assert_bearer(&h, "access-fixture");
                Json(json!({"id":"root-id"}))
            }),
        )
        .route("/v1.0/me/drive", get(microsoft_account));
    let server = TestServer::start(upstream, routes.with_state(idp.clone()));
    let app = App::start(pool, &base, root).await;
    for kind in [StorageKind::Gdrive, StorageKind::Onedrive] {
        let mut input = json!({"kind":kind,"client_id":"client","client_secret":"client-secret-fixture","tenant":"organizations"});
        assert_eq!(
            app.request(Method::POST, START, &app.ordinary)
                .json(&input)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.browser
                .post(format!("{}{START}", app.state.origin))
                .header(header::COOKIE, &app.admin)
                .json(&input)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        for reconnect in [false, true] {
            if reconnect {
                let loc = app.location(kind).await;
                sqlx::query(
                    "UPDATE storage_locations SET health_status='auth_expired' WHERE id=$1",
                )
                .bind(loc.id)
                .execute(&app.state.pool)
                .await
                .unwrap();
                input["storage_id"] = json!(loc.id);
            }
            let res = app
                .request(Method::POST, START, &app.admin)
                .json(&input)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
            let start: Value = res.json().await.unwrap();
            assert_eq!(
                start["redirect_uri"],
                format!("{}{CALLBACK}", app.state.origin)
            );
            let url = Url::parse(start["authorize_url"].as_str().unwrap()).unwrap();
            let params = params(url.query().unwrap());
            assert_eq!(
                params["scope"],
                if kind == StorageKind::Gdrive {
                    GOOGLE_SCOPE
                } else {
                    GRAPH_SCOPE
                }
            );
            if kind == StorageKind::Gdrive {
                assert_eq!(params["access_type"], "offline");
                assert_eq!(params["prompt"], "consent");
            }
            let auth = app.browser.get(url).send().await.unwrap();
            let redirect = auth.headers()[header::LOCATION].to_str().unwrap();
            let landing = app
                .browser
                .get(redirect)
                .header(header::ACCEPT, "text/html")
                .send()
                .await
                .unwrap();
            assert_eq!(landing.headers()[header::REFERRER_POLICY], "no-referrer");
            assert_eq!(landing.status(), StatusCode::OK);
            let page = landing.text().await.unwrap();
            let target = page
                .split_once("0;url=")
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap()
                .replace("&amp;", "&");
            assert!(target.starts_with(CALLBACK));
            assert_eq!(
                app.browser.get(redirect).send().await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                app.browser
                    .get(redirect)
                    .header(header::COOKIE, &app.other)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            let callback = app
                .browser
                .get(format!("{}{target}", app.state.origin))
                .header(header::COOKIE, &app.admin)
                .send()
                .await
                .unwrap();
            assert_eq!(callback.status(), StatusCode::SEE_OTHER);
            assert_eq!(
                app.browser
                    .get(redirect)
                    .header(header::COOKIE, &app.admin)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            let dest = callback.headers()[header::LOCATION].to_str().unwrap();
            if reconnect {
                assert_eq!(dest, format!("{SETTINGS}#settings-storage"));
                assert_eq!(app.location(kind).await.health_status, "ok");
                continue;
            }
            let ticket = dest
                .strip_prefix(&format!("{SETTINGS}?oauth_ticket="))
                .unwrap()
                .strip_suffix("#settings-storage")
                .unwrap();
            let session = format!("/api/v1/storage-oauth/session/{ticket}");
            assert_eq!(
                app.request(Method::GET, &session, &app.other)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            let info: Value = app
                .request(Method::GET, &session, &app.admin)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(info["kind"], json!(kind));
            assert_eq!(info["email"], "owner@example.test");
            for secret in ["access-fixture", "refresh-fixture", "client-secret-fixture"] {
                assert!(!info.to_string().contains(secret));
            }
            let mut create = json!({"kind":kind,"oauth_ticket":ticket,"name":""});
            assert_eq!(
                app.request(Method::POST, LOCATIONS, &app.admin)
                    .json(&create)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            create["name"] = json!("photos");
            assert_eq!(
                app.request(Method::POST, LOCATIONS, &app.other)
                    .json(&create)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            assert_eq!(
                app.request(Method::POST, LOCATIONS, &app.admin)
                    .json(&create)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::CREATED
            );
            assert_eq!(
                app.request(Method::POST, LOCATIONS, &app.admin)
                    .json(&create)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            assert_eq!(
                app.request(Method::GET, &session, &app.admin)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
            let loc = app.location(kind).await;
            let cipher = loc.credentials_cipher.as_deref().unwrap();
            assert!(!String::from_utf8_lossy(cipher).contains("refresh-fixture"));
            assert_eq!(
                app.state.master_key.decrypt(loc.id, kind, cipher).unwrap()["refresh_token"],
                "refresh-fixture"
            );
            if kind == StorageKind::Gdrive {
                assert_eq!(loc.config["root_folder_id"], "root-id");
            } else {
                assert_eq!(loc.config["drive_id"], "drive-id");
                assert_eq!(loc.config["tenant"], "organizations");
            }
        }
    }
    assert_eq!(idp.exchanges.load(Ordering::SeqCst), 4);
    app.server.stop().await;
    server.stop().await;
}

async fn refresh(
    State(calls): State<Arc<AtomicUsize>>,
    Form(q): Form<HashMap<String, String>>,
) -> Response {
    calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(q["grant_type"], "refresh_token");
    assert_eq!(q["client_id"], "client");
    assert_eq!(q["client_secret"], "secret-fixture");
    match q["refresh_token"].as_str() {
        "old" => {
            tokio::time::sleep(Duration::from_millis(40)).await;
            Json(json!({"access_token":"renewed","expires_in":3600,"refresh_token":"rotated-fixture"})).into_response()
        }
        "rotated-fixture" => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_grant","error_description":"secret-fixture"})),
        )
            .into_response(),
        "replacement" => {
            Json(json!({"access_token":"recovered","expires_in":3600})).into_response()
        }
        "one-use" => {
            Json(json!({"access_token":"persisted","expires_in":3600,"refresh_token":"latest"}))
                .into_response()
        }
        _ => StatusCode::UNAUTHORIZED.into_response(),
    }
}
#[sqlx::test]
async fn concurrent_expiry_refreshes_once_persists_rotation_and_recovers_from_revocation(
    pool: PgPool,
) {
    let (base, upstream, root) = https_listener().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let routes = Router::new()
        .route("/common/oauth2/v2.0/token", post(refresh))
        .route(
            "/v1.0/drives/test/items/file",
            get(|h: HeaderMap| async move {
                assert_bearer(&h, "renewed");
                Json(json!({"id":"file","size":42}))
            }),
        );
    let server = TestServer::start(upstream, routes.with_state(calls.clone()));
    let app = App::start(pool, &base, root).await;
    let create = json!({"kind":"onedrive","config":{"drive_id":"test"},"credentials":{"client_id":"client","client_secret":"secret-fixture","refresh_token":"old","extra":"preserved"}});
    assert_eq!(
        app.request(Method::POST, LOCATIONS, &app.admin)
            .json(&create)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    let loc = app.location(StorageKind::Onedrive).await;
    let slot = app.state.storage.oauth.slot(loc.id);
    *slot.lock().await = Some(CachedAccessToken {
        value: "expired".into(),
        expires: Instant::now(),
        pending_cipher: None,
    });
    let backend = Arc::new(loc.backend(&app.state).await.unwrap());
    let barrier = Arc::new(tokio::sync::Barrier::new(5));
    let mut requests = tokio::task::JoinSet::new();
    for _ in 0..5 {
        let (backend, barrier) = (backend.clone(), barrier.clone());
        requests.spawn(async move {
            barrier.wait().await;
            assert_eq!(
                backend
                    .stat("unused", Some("file"))
                    .await
                    .unwrap()
                    .unwrap()
                    .size,
                42
            );
        });
    }
    while let Some(r) = requests.join_next().await {
        r.unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let rotated = app.location(loc.kind).await;
    let cipher = rotated.credentials_cipher.as_ref().unwrap();
    assert_ne!(loc.credentials_cipher.as_ref().unwrap(), cipher);
    assert!(!String::from_utf8_lossy(cipher).contains("rotated-fixture"));
    let credentials = app
        .state
        .master_key
        .decrypt(loc.id, loc.kind, cipher)
        .unwrap();
    assert_eq!(credentials["refresh_token"], "rotated-fixture");
    assert_eq!(credentials["extra"], "preserved");
    assert_eq!(rotated.health_status, "ok");
    slot.lock().await.as_mut().unwrap().expires = Instant::now() + Duration::from_secs(30);
    for _ in 0..2 {
        assert!(matches!(
            backend.stat("unused", Some("file")).await,
            Err(StorageError::AuthExpired)
        ));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let revoked = app.location(loc.kind).await;
    assert_eq!(revoked.health_status, "auth_expired");
    assert_eq!(revoked.credentials_cipher, rotated.credentials_cipher);
    assert_eq!(
        app.request(
            Method::PATCH,
            &format!("{LOCATIONS}/{}", loc.id),
            &app.admin
        )
        .json(&json!({"credentials":{"refresh_token":"replacement"}}))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::NO_CONTENT
    );
    let client = DriveClient::new(&app.state, &loc).unwrap();
    assert_eq!(client.access_token().await.unwrap().as_ref(), "recovered");
    assert_eq!(
        app.state
            .master_key
            .decrypt(
                loc.id,
                loc.kind,
                app.location(loc.kind)
                    .await
                    .credentials_cipher
                    .as_ref()
                    .unwrap()
            )
            .unwrap()["refresh_token"],
        "replacement"
    );
    let update = app
        .request(
            Method::PATCH,
            &format!("{LOCATIONS}/{}", loc.id),
            &app.admin,
        )
        .json(&json!({"credentials":{"refresh_token":"one-use"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(update.status(), StatusCode::NO_CONTENT);
    // Only this SQLx test database has this temporary failure. Retrying persistence
    // must use the already issued rotation, without presenting a spent refresh token.
    sqlx::query("ALTER TABLE storage_locations ADD CONSTRAINT block_rotation CHECK (health_status <> 'ok') NOT VALID")
        .execute(&app.state.pool).await.unwrap();
    assert!(matches!(
        client.access_token().await,
        Err(StorageError::Unavailable(_))
    ));
    let requests = calls.load(Ordering::SeqCst);
    sqlx::query("ALTER TABLE storage_locations DROP CONSTRAINT block_rotation")
        .execute(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(client.access_token().await.unwrap().as_ref(), "persisted");
    assert_eq!(calls.load(Ordering::SeqCst), requests);
    let latest = app.location(loc.kind).await;
    assert_eq!(
        app.state
            .master_key
            .decrypt(
                loc.id,
                loc.kind,
                latest.credentials_cipher.as_ref().unwrap()
            )
            .unwrap()["refresh_token"],
        "latest"
    );
    app.server.stop().await;
    server.stop().await;
}
