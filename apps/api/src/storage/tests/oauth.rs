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
        state.origin = format!("http://{}", listener.local_addr().unwrap());
        state.public_base_url = format!("{}/", state.origin);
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
            .request(method, format!("{}{path}", self.state.origin))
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
    async fn oauth_state(&self, kind: StorageKind, storage_id: Option<Uuid>) -> String {
        let start: Value = self.request(Method::POST, START, &self.admin)
            .json(&json!({"kind":kind,"storage_id":storage_id,"client_id":"client","client_secret":"client-secret-fixture","tenant":"organizations"}))
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        let url = Url::parse(start["authorize_url"].as_str().unwrap()).unwrap();
        params(url.query().unwrap()).remove("state").unwrap()
    }
}
const START: &str = "/api/v1/storage-oauth/start";
const CALLBACK: &str = "/api/v1/storage-oauth/callback";
const LOCATIONS: &str = "/api/v1/storage-locations";

fn assert_redirect(status: StatusCode, headers: &HeaderMap, target: &str) {
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(headers[header::LOCATION], target);
}

#[tokio::test]
async fn html_callback_lands_on_site_without_reflecting_provider_errors() {
    use axum::{handler::Handler, routing::any_service};
    let app = any_service(crate::router(Arc::new(crate::tests::test_state())));
    let callback = |query: &str| {
        let req = Request::builder()
            .uri(format!("{CALLBACK}{query}"))
            .header(header::ACCEPT, "text/html")
            .body(Body::empty())
            .unwrap();
        app.clone().call(req, ())
    };
    for query in ["", "?state="] {
        let response = callback(query).await;
        assert_redirect(
            response.status(),
            response.headers(),
            "/app/admin/settings?oauth_error=state_expired#settings-storage",
        );
    }
    let response = callback("?state=ticket&code=a%26b&error=private-provider-error&error_description=private-description").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let page = std::str::from_utf8(&body).unwrap();
    assert!(page.contains(&format!(
        r#"0;url={CALLBACK}?resume=1&amp;state=ticket&amp;code=a%26b&amp;denied=1""#
    )));
    assert!(!page.contains("private-provider-error"));
    assert!(!page.contains("private-description"));
    let response = callback("?resume=1&state=ticket&denied=1").await;
    assert_redirect(response.status(), response.headers(), "/login");
}

#[test]
fn reauthorization_compares_stable_ids_and_keeps_custom_roots() {
    for (kind, field, info, mut config, same_id) in [
        (
            StorageKind::Gdrive,
            "account_id",
            json!({"account_id":"owner@example.test","root_folder_id":"provider-root"}),
            json!({"root_folder_id":"custom-folder","account_id":"other@example.test"}),
            " OWNER@example.test ",
        ),
        (
            StorageKind::Onedrive,
            "drive_id",
            json!({"drive_id":"drive-id","account_label":"new name","tenant":"organizations"}),
            json!({"root_path":"/Photos","drive_id":"DRIVE-ID","account_label":"old name","tenant":"common"}),
            " drive-id ",
        ),
    ] {
        let original = config.clone();
        let err = reauthorize_account(kind, &mut config, &info).unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert_eq!(config, original);

        config[field] = json!(same_id);
        assert!(!reauthorize_account(kind, &mut config, &info).unwrap());
        assert_eq!(config[field], same_id);
        if kind == StorageKind::Onedrive {
            assert_eq!(config["tenant"], "organizations");
            assert_eq!(config["account_label"], "old name");
            config["account_label"] = json!(" ");
            assert!(!reauthorize_account(kind, &mut config, &info).unwrap());
            assert_eq!(config["account_label"], "new name");
        }

        config.as_object_mut().unwrap().remove(field);
        assert!(reauthorize_account(kind, &mut config, &info).unwrap());
        assert_eq!(config[field], info[field]);
        let root = if kind == StorageKind::Gdrive {
            "root_folder_id"
        } else {
            "root_path"
        };
        assert_eq!(config[root], original[root]);
    }
}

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
    let list: Value = app
        .request(Method::GET, LOCATIONS, &app.admin)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        list["oauth_redirect_uri"],
        format!("{}{CALLBACK}", app.state.origin)
    );
    let selectable: Value = app
        .request(
            Method::GET,
            &format!("{LOCATIONS}/selectable"),
            &app.ordinary,
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(selectable.get("items").is_some());
    assert!(selectable.get("oauth_redirect_uri").is_none());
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
                let profile = if kind == StorageKind::Gdrive {
                    json!({"account_id":" OWNER@EXAMPLE.TEST "})
                } else {
                    json!({"account_label":"previous display name"})
                };
                sqlx::query("UPDATE storage_locations SET health_status='auth_expired',config=config || $2 WHERE id=$1")
                .bind(loc.id)
                .bind(profile)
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
                let loc = app.location(kind).await;
                assert_eq!(
                    dest,
                    format!("{SETTINGS}?oauth_reauthorized={}#settings-storage", loc.id)
                );
                assert_eq!(loc.health_status, "ok");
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

async fn callback_tokens(Form(q): Form<HashMap<String, String>>) -> Response {
    match q["code"].as_str() {
        "exchange-fails" => (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid_grant","error_description":"private-token-detail"}))).into_response(),
        "no-refresh" => Json(json!({"access_token":"access-fixture","expires_in":3600})).into_response(),
        "granted" => Json(json!({"access_token":"access-fixture","refresh_token":"refresh-fixture","expires_in":3600})).into_response(),
        code => panic!("unexpected authorization code {code}"),
    }
}

#[sqlx::test]
async fn callback_reports_controlled_browser_errors_and_preserves_api_errors(pool: PgPool) {
    let (base, upstream, root) = https_listener().await;
    let routes = Router::new()
        .route("/google/token", post(callback_tokens))
        .route(
            "/drive/v3/about",
            get(|| async { (StatusCode::FORBIDDEN, "private-drive-detail") }),
        );
    let server = TestServer::start(upstream, routes);
    let app = App::start(pool, &base, root).await;

    let state = app.oauth_state(StorageKind::Gdrive, None).await;
    let path = format!("{CALLBACK}?state={state}");
    let html = |path: &str, cookie: &str| {
        app.request(Method::GET, path, cookie)
            .header(header::ACCEPT, "text/html")
    };
    assert_eq!(
        html(&path, &app.ordinary).send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for (path, cookie) in [(CALLBACK, &app.admin), (path.as_str(), &app.other)] {
        let res = html(path, cookie).send().await.unwrap();
        assert_redirect(
            res.status(),
            res.headers(),
            "/app/admin/settings?oauth_error=state_expired#settings-storage",
        );
    }
    app.state
        .storage
        .oauth
        .states
        .0
        .lock()
        .unwrap()
        .get_mut(&state)
        .unwrap()
        .expires = Instant::now();
    let res = html(&path, &app.admin).send().await.unwrap();
    assert_redirect(
        res.status(),
        res.headers(),
        "/app/admin/settings?oauth_error=state_expired#settings-storage",
    );
    let res = app
        .request(Method::GET, CALLBACK, &app.admin)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"],
        "OAuth 票据无效或已过期"
    );

    for (query, short, status, message) in [
        (
            "error=access_denied&error_description=private-detail&code=unused",
            "access_denied",
            StatusCode::BAD_REQUEST,
            "云盘授权未完成",
        ),
        (
            "resume=1&denied=1&code=unused",
            "access_denied",
            StatusCode::BAD_REQUEST,
            "云盘授权未完成",
        ),
        (
            "code=",
            "access_denied",
            StatusCode::BAD_REQUEST,
            "云盘授权未完成",
        ),
        (
            "code=exchange-fails",
            "token_exchange_failed",
            StatusCode::BAD_REQUEST,
            "存储授权已过期，请重新授权",
        ),
        (
            "code=no-refresh",
            "missing_refresh_token",
            StatusCode::BAD_REQUEST,
            "云盘未签发 refresh_token，请重新授权离线访问",
        ),
        (
            "code=granted",
            "drive_api_failed",
            StatusCode::SERVICE_UNAVAILABLE,
            "存储不可用：云盘请求失败 HTTP 403 Forbidden",
        ),
    ] {
        for accept in ["text/html", "application/json"] {
            let key = app.oauth_state(StorageKind::Gdrive, None).await;
            let res = app
                .request(
                    Method::GET,
                    &format!("{CALLBACK}?state={key}&{query}"),
                    &app.admin,
                )
                .header(header::ACCEPT, accept)
                .send()
                .await
                .unwrap();
            if accept == "text/html" {
                assert_redirect(
                    res.status(),
                    res.headers(),
                    &format!("{SETTINGS}?oauth_error={short}&kind=gdrive#settings-storage"),
                );
            } else {
                assert_eq!(res.status(), status);
                assert_eq!(res.json::<Value>().await.unwrap()["error"], message);
            }
        }
    }
    sqlx::query("UPDATE sessions SET expires_at=NOW() WHERE token_hash=$1")
        .bind(digest(app.other.strip_prefix("piccove_session=").unwrap()))
        .execute(&app.state.pool)
        .await
        .unwrap();
    let res = html(&path, &app.other).send().await.unwrap();
    assert_redirect(res.status(), res.headers(), "/login");
    app.server.stop().await;
    server.stop().await;
}

#[sqlx::test]
async fn reauthorization_rejects_wrong_accounts_and_backfills_legacy_bindings(pool: PgPool) {
    let (base, upstream, root) = https_listener().await;
    let routes = Router::new()
        .route("/google/token", post(callback_tokens))
        .route("/organizations/oauth2/v2.0/token", post(callback_tokens))
        .route("/drive/v3/about", get(google_account))
        .route(
            "/drive/v3/files/root",
            get(|| async { Json(json!({"id":"root-id"})) }),
        )
        .route("/v1.0/me/drive", get(microsoft_account));
    let server = TestServer::start(upstream, routes);
    let app = App::start(pool, &base, root).await;
    for (kind, mut config, field, new_id) in [
        (
            StorageKind::Gdrive,
            json!({"root_folder_id":"custom-folder","account_id":"another@example.test"}),
            "account_id",
            "owner@example.test",
        ),
        (
            StorageKind::Onedrive,
            json!({"root_path":"/Custom","drive_id":"DRIVE-ID","account_label":"old display name","tenant":"common"}),
            "drive_id",
            "drive-id",
        ),
    ] {
        let create = json!({"kind":kind,"config":config,"credentials":{"client_id":"old","client_secret":"old-secret","refresh_token":"old-refresh"}});
        assert_eq!(
            app.request(Method::POST, LOCATIONS, &app.admin)
                .json(&create)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED
        );
        let original = app.location(kind).await;
        let id = original.id;
        let callback = |key: String, accept| {
            app.request(
                Method::GET,
                &format!("{CALLBACK}?state={key}&code=granted"),
                &app.admin,
            )
            .header(header::ACCEPT, accept)
            .send()
        };
        for accept in ["text/html", "application/json"] {
            let res = callback(app.oauth_state(kind, Some(id)).await, accept)
                .await
                .unwrap();
            if accept == "text/html" {
                assert_redirect(res.status(), res.headers(), &format!("{SETTINGS}?oauth_error=account_mismatch&kind={}&storage_id={id}#settings-storage", kind.as_str()));
            } else {
                assert_eq!(res.status(), StatusCode::BAD_REQUEST);
                assert_eq!(
                    res.json::<Value>().await.unwrap()["error"],
                    "重新授权的云盘账号与当前实例不一致"
                );
            }
            let after = app.location(kind).await;
            assert_eq!(after.config, original.config);
            assert_eq!(after.credentials_cipher, original.credentials_cipher);
            assert_eq!(after.health_status, original.health_status);
        }
        if kind == StorageKind::Gdrive {
            config.as_object_mut().unwrap().remove(field);
        } else {
            config[field] = json!("  ");
        }
        let res = app
            .request(Method::PATCH, &format!("{LOCATIONS}/{id}"), &app.admin)
            .json(&json!({"config":config}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        let res = callback(app.oauth_state(kind, Some(id)).await, "text/html")
            .await
            .unwrap();
        assert_redirect(
            res.status(),
            res.headers(),
            &format!("{SETTINGS}?oauth_reauthorized={id}#settings-storage"),
        );
        let after = app.location(kind).await;
        config[field] = json!(new_id);
        if kind == StorageKind::Onedrive {
            config["tenant"] = json!("organizations");
            config["account_label"] = json!("owner@example.test");
        }
        assert_eq!(after.config, config);
        assert_eq!(
            after.identity,
            remote_identity(kind, kind.provider(), &config).unwrap()
        );
        assert_eq!(
            app.state
                .master_key
                .decrypt(id, kind, after.credentials_cipher.as_ref().unwrap())
                .unwrap()["refresh_token"],
            "refresh-fixture"
        );
    }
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

#[tokio::test]
async fn shared_drive_grant_does_not_force_personal_root() {
    let state = crate::tests::test_state();
    let owner = Uuid::new_v4();
    let id = Uuid::new_v4();
    let cipher = state
        .master_key
        .encrypt(
            id,
            StorageKind::Gdrive,
            &json!({"credentials":{"client_id":"c","client_secret":"s","refresh_token":"r"},"access_token":"tok"}),
        )
        .unwrap();
    let ticket = state
        .storage
        .oauth
        .grants
        .insert(
            owner,
            Grant {
                id,
                kind: StorageKind::Gdrive,
                info: json!({"account_id":"owner@example.test","root_folder_id":"personal-root"}),
                cipher,
                expires: Instant::now() + Duration::from_secs(60),
            },
        )
        .unwrap();
    let mut shared = StorageInput {
        config: Some(json!({"drive_id":"shared-drive-1"})),
        ..Default::default()
    };
    prepare_create(&state, owner, &ticket, &mut shared).unwrap();
    let cfg = shared.config.unwrap();
    assert_eq!(cfg["drive_id"], "shared-drive-1");
    assert!(cfg.get("root_folder_id").is_none());
}
