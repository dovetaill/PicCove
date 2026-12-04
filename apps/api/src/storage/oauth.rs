use super::*;
use axum::response::{Html, Redirect};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{Client, RequestBuilder, Response as HttpResponse, Url};
use std::sync::Mutex as StdMutex;
use std::time::Instant;

const TTL: Duration = Duration::from_secs(600);
const SETTINGS: &str = "/app/admin/settings";
const CALLBACK_PATH: &str = "/api/v1/storage-oauth/callback";
const GOOGLE_SCOPE: &str = "https://www.googleapis.com/auth/drive";
const GRAPH_SCOPE: &str = "offline_access Files.ReadWrite.All User.Read";

pub(super) struct Endpoints {
    google_authorize: String,
    google_token: String,
    google_api: String,
    microsoft_login: String,
    graph: String,
}
impl Default for Endpoints {
    fn default() -> Self {
        Self {
            google_authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            google_token: "https://oauth2.googleapis.com/token".into(),
            google_api: "https://www.googleapis.com".into(),
            microsoft_login: "https://login.microsoftonline.com".into(),
            graph: "https://graph.microsoft.com".into(),
        }
    }
}
impl Endpoints {
    fn microsoft(&self, tenant: &str, action: &str) -> String {
        format!("{}/{tenant}/oauth2/v2.0/{action}", self.microsoft_login)
    }
    fn token(&self, kind: StorageKind, tenant: &str) -> String {
        if kind == StorageKind::Gdrive {
            self.google_token.clone()
        } else {
            self.microsoft(tenant, "token")
        }
    }
    fn api(&self, http: &Client, kind: StorageKind, method: Method, path: &str) -> RequestBuilder {
        if kind == StorageKind::Gdrive {
            http.request(method, format!("{}{path}", self.google_api))
                .query(&[("supportsAllDrives", "true")])
        } else {
            http.request(method, format!("{}{path}", self.graph))
        }
    }
}

fn tenant(value: &str) -> Result<&str, StorageError> {
    if value.is_empty()
        || matches!(value, "." | "..")
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    {
        return Err(StorageError::BadConfig("Microsoft tenant 无效".into()));
    }
    Ok(value)
}
pub(super) fn validate(
    kind: StorageKind,
    config: &Value,
    credentials: &Value,
) -> Result<(), StorageError> {
    for key in ["client_id", "client_secret", "refresh_token"] {
        required(credentials, key)?;
    }
    if kind == StorageKind::Onedrive {
        tenant(
            config_or::<Option<&str>>(config, "tenant", None)?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("common"),
        )?;
        remote_root(config_or::<Option<&str>>(config, "root_path", None)?.unwrap_or("/"))?;
        config_or::<Option<&str>>(config, "drive_id", None)?;
    } else {
        config_or::<Option<&str>>(config, "drive_id", None)?;
        config_or::<Option<&str>>(config, "root_folder_id", None)?;
    }
    Ok(())
}

// Keep signed URLs and OAuth response bodies out of errors, including transport errors.
pub(super) async fn send(request: RequestBuilder) -> Result<HttpResponse, StorageError> {
    request
        .send()
        .await
        .map_err(|e| remote_error(e.without_url()))
}
pub(super) fn status_error(status: StatusCode) -> StorageError {
    match status {
        StatusCode::NOT_FOUND => StorageError::NotFound,
        StatusCode::CONFLICT => StorageError::Conflict,
        StatusCode::INSUFFICIENT_STORAGE => StorageError::QuotaExceeded,
        _ => remote_error(format!("云盘请求失败 HTTP {status}")),
    }
}
pub(super) fn success(response: HttpResponse) -> Result<HttpResponse, StorageError> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(status_error(response.status()))
    }
}
pub(super) async fn json_body<T: serde::de::DeserializeOwned>(
    response: HttpResponse,
) -> Result<T, StorageError> {
    serde_json::from_slice(&control_bytes(success(response)?).await?)
        .map_err(|_| remote_error("云盘响应缺少必需字段或 JSON 格式无效"))
}
#[derive(Deserialize)]
pub(super) struct ItemId {
    pub id: String,
}
pub(super) async fn uploaded(response: HttpResponse) -> Result<StoredObject, StorageError> {
    match response.status() {
        StatusCode::OK | StatusCode::CREATED => Ok(StoredObject {
            remote_id: Some(json_body::<ItemId>(response).await?.id),
        }),
        s => Err(status_error(s)),
    }
}
pub(super) fn with_range(request: RequestBuilder, range: Option<ByteRange>) -> RequestBuilder {
    match range {
        Some(r) => request.header(
            header::RANGE,
            format!("bytes={}-{}", r.start, r.end_inclusive),
        ),
        None => request,
    }
}
pub(super) fn location(response: &HttpResponse) -> Result<Url, StorageError> {
    let raw = response
        .headers()
        .get(header::LOCATION)
        .and_then(|s| s.to_str().ok())
        .ok_or_else(|| remote_error("云盘响应缺少 Location"))?;
    Url::parse(raw).map_err(|_| remote_error("云盘返回的 Location 无效"))
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}
struct CachedAccessToken {
    value: Arc<str>,
    expires: Instant,
    // Keep the authenticated replacement if the short DB write fails or is cancelled.
    pending_cipher: Option<Vec<u8>>,
}
impl CachedAccessToken {
    fn fresh(&self) -> Option<Arc<str>> {
        (self.pending_cipher.is_none()
            && self.expires.saturating_duration_since(Instant::now()) > Duration::from_secs(60))
        .then(|| self.value.clone())
    }
    async fn persist(&mut self, pool: &PgPool, id: Uuid) -> Result<(), StorageError> {
        if let Some(cipher) = &self.pending_cipher {
            let result = sqlx::query(
                "UPDATE storage_locations SET credentials_cipher=$2,health_status='ok' WHERE id=$1",
            )
            .bind(id)
            .bind(cipher)
            .execute(pool)
            .await
            .map_err(remote_error)?;
            if result.rows_affected() == 0 {
                return Err(StorageError::NotFound);
            }
            self.pending_cipher = None;
        }
        Ok(())
    }
}
type Slot = Arc<Mutex<Option<CachedAccessToken>>>;

struct Entry<T> {
    owner: Uuid,
    expires: Instant,
    data: T,
}
struct Tickets<T>(StdMutex<HashMap<String, Entry<T>>>);
impl<T> Default for Tickets<T> {
    fn default() -> Self {
        Self(StdMutex::default())
    }
}
impl<T> Tickets<T> {
    fn insert(&self, owner: Uuid, data: T) -> ApiResult<String> {
        let key = random_hex::<32>()?;
        let now = Instant::now();
        let mut entries = self.0.lock().expect("OAuth ticket pool");
        entries.retain(|_, entry| entry.expires > now);
        entries.insert(
            key.clone(),
            Entry {
                owner,
                expires: now + TTL,
                data,
            },
        );
        Ok(key)
    }
    fn access<R>(
        &self,
        key: &str,
        owner: Uuid,
        f: impl FnOnce(std::collections::hash_map::OccupiedEntry<'_, String, Entry<T>>) -> R,
    ) -> ApiResult<R> {
        let mut entries = self.0.lock().expect("OAuth ticket pool");
        if let std::collections::hash_map::Entry::Occupied(entry) = entries.entry(key.to_owned()) {
            if entry.get().expires <= Instant::now() {
                entry.remove();
            } else if entry.get().owner == owner {
                return Ok(f(entry));
            }
        }
        Err(bad("OAuth 票据无效或已过期"))
    }
}

#[derive(Default)]
pub(super) struct Manager {
    endpoints: Arc<Endpoints>,
    // The clean client never follows redirects or installs default credentials.
    http: std::sync::OnceLock<Result<Client, StorageError>>,
    slots: StdMutex<HashMap<Uuid, Slot>>,
    states: Tickets<Pending>,
    grants: Tickets<Grant>,
}
impl Manager {
    fn http(&self) -> Result<Client, StorageError> {
        self.http
            .get_or_init(|| drive_http().build().map_err(remote_error))
            .clone()
    }
    fn slot(&self, id: Uuid) -> Slot {
        self.slots
            .lock()
            .expect("OAuth token slots")
            .entry(id)
            .or_default()
            .clone()
    }
    pub(super) fn remove(&self, id: Uuid) {
        self.slots.lock().expect("OAuth token slots").remove(&id);
    }
    pub(super) async fn edit(&self, id: Uuid) -> TokenEdit {
        TokenEdit(self.slot(id).lock_owned().await)
    }
}
fn drive_http() -> reqwest::ClientBuilder {
    Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(RESPONSE_IDLE)
}
pub(super) struct TokenEdit(tokio::sync::OwnedMutexGuard<Option<CachedAccessToken>>);
impl TokenEdit {
    pub(super) fn invalidate(&mut self) {
        *self.0 = None;
    }
    pub(super) async fn credentials(&self, pool: &PgPool, id: Uuid) -> ApiResult<Option<Vec<u8>>> {
        if let Some(cipher) = self.0.as_ref().and_then(|t| t.pending_cipher.as_ref()) {
            return Ok(Some(cipher.clone()));
        }
        sqlx::query_scalar("SELECT credentials_cipher FROM storage_locations WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .map_err(internal)
    }
}

pub(super) struct DriveClient {
    id: Uuid,
    kind: StorageKind,
    slot: Slot,
    pool: PgPool,
    key: Arc<MasterKey>,
    endpoints: Arc<Endpoints>,
    pub http: Client,
}
impl DriveClient {
    pub(super) fn new(state: &AppState, location: &StorageLocation) -> Result<Self, StorageError> {
        let manager = &state.storage.oauth;
        Ok(Self {
            id: location.id,
            kind: location.kind,
            slot: manager.slot(location.id),
            pool: state.pool.clone(),
            key: state.master_key.clone(),
            endpoints: manager.endpoints.clone(),
            http: manager.http()?,
        })
    }
    async fn access_token(&self) -> Result<Arc<str>, StorageError> {
        if let Ok(cache) = self.slot.try_lock() {
            if let Some(value) = cache.as_ref().and_then(CachedAccessToken::fresh) {
                return Ok(value);
            }
        }
        let mut cache = self.slot.lock().await;
        if let Some(current) = cache.as_mut() {
            current.persist(&self.pool, self.id).await?;
            if let Some(value) = current.fresh() {
                return Ok(value);
            }
        }
        // Read the latest rotated/edited credentials only after winning the flight.
        // Each DB operation releases its connection before the HTTP exchange.
        let (cipher, tenant_id, status): (Option<Vec<u8>>, Option<String>, String) =
            sqlx::query_as("SELECT credentials_cipher,config->>'tenant',health_status FROM storage_locations WHERE id=$1 AND kind=$2")
                .bind(self.id).bind(self.kind).fetch_optional(&self.pool).await.map_err(remote_error)?
                .ok_or(StorageError::NotFound)?;
        if status == "auth_expired" {
            return Err(StorageError::AuthExpired);
        }
        let cipher = cipher.ok_or_else(|| StorageError::BadConfig("缺少 OAuth 凭据".into()))?;
        let mut credentials = self
            .key
            .decrypt(self.id, self.kind, &cipher)
            .map_err(|e| StorageError::BadConfig(e.1))?;
        let refresh = required(&credentials, "refresh_token")?;
        let url = self
            .endpoints
            .token(self.kind, tenant(tenant_id.as_deref().unwrap_or("common"))?);
        let response = send(self.http.post(url).form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", required(&credentials, "client_id")?),
            ("client_secret", required(&credentials, "client_secret")?),
        ]))
        .await?;
        let tokens = match token_response(response).await {
            Err(StorageError::AuthExpired) => {
                sqlx::query(
                    "UPDATE storage_locations SET health_status='auth_expired' WHERE id=$1",
                )
                .bind(self.id)
                .execute(&self.pool)
                .await
                .map_err(remote_error)?;
                *cache = None;
                return Err(StorageError::AuthExpired);
            }
            result => result?,
        };
        let pending_cipher = if let Some(rotated) = tokens
            .refresh_token
            .filter(|t| !t.is_empty() && t != refresh)
        {
            credentials["refresh_token"] = json!(rotated);
            Some(
                self.key
                    .encrypt(self.id, self.kind, &credentials)
                    .map_err(|e| remote_error(e.1))?,
            )
        } else {
            None
        };
        let value: Arc<str> = tokens.access_token.into();
        cache
            .insert(CachedAccessToken {
                value: value.clone(),
                expires: expiry(tokens.expires_in)?,
                pending_cipher,
            })
            .persist(&self.pool, self.id)
            .await?;
        Ok(value)
    }
    pub(super) async fn api(
        &self,
        method: Method,
        path: &str,
    ) -> Result<RequestBuilder, StorageError> {
        Ok(self
            .endpoints
            .api(&self.http, self.kind, method, path)
            .bearer_auth(self.access_token().await?))
    }
}
fn expiry(seconds: u64) -> Result<Instant, StorageError> {
    Instant::now()
        .checked_add(Duration::from_secs(seconds))
        .ok_or_else(|| remote_error("OAuth 令牌有效期无效"))
}
async fn token_response(response: HttpResponse) -> Result<Tokens, StorageError> {
    let status = response.status();
    if matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED) {
        let bytes = control_bytes(response).await?;
        if serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v["error"] == "invalid_grant") {
            return Err(StorageError::AuthExpired);
        }
        return Err(status_error(status));
    }
    let tokens: Tokens = json_body(response).await?;
    if tokens.access_token.is_empty() {
        return Err(remote_error("OAuth 响应缺少 access_token"));
    }
    Ok(tokens)
}

#[derive(Deserialize)]
pub struct Start {
    kind: StorageKind,
    storage_id: Option<Uuid>,
    client_id: String,
    client_secret: String,
    tenant: Option<String>,
}
struct Pending {
    input: Start,
    tenant: String,
    redirect: String,
    verifier: String,
}
pub(super) fn redirect_uri(state: &AppState) -> String {
    format!(
        "{}{CALLBACK_PATH}",
        state.public_base_url.trim_end_matches('/')
    )
}
pub async fn start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Start>,
) -> ApiResult<Json<Value>> {
    let owner = administrator(&headers, &state).await?.id;
    if !input.kind.is_cloud() || input.client_id.trim().is_empty() || input.client_secret.is_empty()
    {
        return Err(bad("OAuth 类型或客户端凭据无效"));
    }
    let loc = match input.storage_id {
        Some(id) => {
            let loc = by_id(&state, id).await?;
            if loc.kind != input.kind {
                return Err(bad("OAuth 类型与实例不符"));
            }
            Some(loc)
        }
        None => None,
    };
    let tenant = tenant(
        input
            .tenant
            .as_deref()
            .or_else(|| loc.as_ref()?.config["tenant"].as_str())
            .unwrap_or("common"),
    )?
    .to_owned();
    let manager = &state.storage.oauth;
    let google = input.kind == StorageKind::Gdrive;
    let endpoint = if google {
        manager.endpoints.google_authorize.clone()
    } else {
        manager.endpoints.microsoft(&tenant, "authorize")
    };
    let mut url = Url::parse(&endpoint).map_err(internal)?;
    let verifier = random_hex::<32>()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let redirect = redirect_uri(&state);
    url.query_pairs_mut().extend_pairs([
        ("client_id", input.client_id.as_str()),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        ("scope", if google { GOOGLE_SCOPE } else { GRAPH_SCOPE }),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    if google {
        url.query_pairs_mut()
            .extend_pairs([("access_type", "offline"), ("prompt", "consent")]);
    }
    let key = manager.states.insert(
        owner,
        Pending {
            input,
            tenant,
            redirect: redirect.clone(),
            verifier,
        },
    )?;
    url.query_pairs_mut().append_pair("state", &key);
    Ok(Json(
        json!({"authorize_url":url.as_str(),"redirect_uri":redirect}),
    ))
}

#[derive(Deserialize)]
pub struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    denied: Option<String>,
    resume: Option<String>,
}
fn wants_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| h.contains("text/html"))
}
fn redirect(target: &str) -> Response {
    (
        [(header::REFERRER_POLICY, "no-referrer")],
        Redirect::to(target),
    )
        .into_response()
}
enum CallbackError {
    StateExpired,
    AccessDenied,
    TokenExchangeFailed,
    MissingRefreshToken,
    DriveApiFailed,
    AccountMismatch,
}
impl CallbackError {
    fn redirect(self, input: Option<&Start>) -> Response {
        let code = match self {
            Self::StateExpired => "state_expired",
            Self::AccessDenied => "access_denied",
            Self::TokenExchangeFailed => "token_exchange_failed",
            Self::MissingRefreshToken => "missing_refresh_token",
            Self::DriveApiFailed => "drive_api_failed",
            Self::AccountMismatch => "account_mismatch",
        };
        let mut target = format!("{SETTINGS}?oauth_error={code}");
        if let Some(input) = input {
            target.push_str("&kind=");
            target.push_str(input.kind.as_str());
            if let Some(id) = input.storage_id {
                target.push_str(&format!("&storage_id={id}"));
            }
        }
        target.push_str("#settings-storage");
        redirect(&target)
    }
}
pub async fn callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> ApiResult<Response> {
    let html = wants_html(&headers);
    let key = query.state.as_deref().unwrap_or_default();
    // A committed same-origin document can navigate with the existing SameSite=Strict
    // login cookie. No ticket or authorization code is consumed on the landing page.
    if html && query.resume.is_none() && session_token(&headers).is_err() {
        if key.is_empty() {
            return Ok(CallbackError::StateExpired.redirect(None));
        }
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        params.append_pair("resume", "1").append_pair("state", key);
        if let Some(code) = &query.code {
            params.append_pair("code", code);
        }
        if query.error.is_some() {
            params.append_pair("denied", "1");
        }
        let target = format!("{CALLBACK_PATH}?{}", params.finish().replace('&', "&amp;"));
        let page = format!(
            r#"<!doctype html><meta charset="utf-8"><meta http-equiv="refresh" content="0;url={target}"><title>PicCove 授权</title><a href="{target}">继续授权</a>"#
        );
        return Ok(([(header::REFERRER_POLICY, "no-referrer")], Html(page)).into_response());
    }
    let owner = match administrator(&headers, &state).await {
        Err(e) if html && e.0 == StatusCode::UNAUTHORIZED => return Ok(redirect("/login")),
        result => result?.id,
    };
    let manager = &state.storage.oauth;
    let pending = match manager.states.access(key, owner, |e| e.remove().data) {
        Err(_) if html => return Ok(CallbackError::StateExpired.redirect(None)),
        result => result?,
    };
    let input = &pending.input;
    let fail = |reason: CallbackError, error: ApiError| {
        if html {
            Ok(reason.redirect(Some(input)))
        } else {
            Err(error)
        }
    };
    let code = match query.code.as_deref() {
        Some(code) if !code.is_empty() && query.error.is_none() && query.denied.is_none() => code,
        _ => return fail(CallbackError::AccessDenied, bad("云盘授权未完成")),
    };
    let exchange = async {
        let http = manager.http()?;
        let response = send(
            http.post(manager.endpoints.token(input.kind, &pending.tenant))
                .form(&[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("client_id", &input.client_id),
                    ("client_secret", &input.client_secret),
                    ("redirect_uri", &pending.redirect),
                    ("code_verifier", &pending.verifier),
                ]),
        )
        .await?;
        let tokens = token_response(response).await?;
        let expires = expiry(tokens.expires_in)?;
        Ok::<_, StorageError>((http, tokens, expires))
    };
    let (http, tokens, expires) = match exchange.await {
        Ok(result) => result,
        Err(e) => return fail(CallbackError::TokenExchangeFailed, e.into()),
    };
    let Some(refresh) = tokens.refresh_token.filter(|s| !s.is_empty()) else {
        return fail(
            CallbackError::MissingRefreshToken,
            bad("云盘未签发 refresh_token，请重新授权离线访问"),
        );
    };
    let credentials = json!({"client_id":input.client_id,"client_secret":input.client_secret,"refresh_token":refresh});
    let info = match account(
        manager,
        &http,
        input.kind,
        &pending.tenant,
        &tokens.access_token,
    )
    .await
    {
        Ok(info) => info,
        Err(e) => return fail(CallbackError::DriveApiFailed, e.into()),
    };
    let destination = if let Some(id) = input.storage_id {
        let _topology = state.storage.topology.write().await;
        let mut edit = manager.edit(id).await;
        let (kind, mut config): (StorageKind, Value) =
            sqlx::query_as("SELECT kind,config FROM storage_locations WHERE id=$1")
                .bind(id)
                .fetch_optional(&state.pool)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
        if kind != input.kind {
            return Err(missing());
        }
        let backfilled = match reauthorize_account(kind, &mut config, &info) {
            Ok(backfilled) => backfilled,
            Err(e) => return fail(CallbackError::AccountMismatch, e),
        };
        let identity = backfilled
            .then(|| remote_identity(kind, kind.provider(), &config))
            .transpose()?;
        let cipher = state.master_key.encrypt(id, input.kind, &credentials)?;
        sqlx::query("UPDATE storage_locations SET credentials_cipher=$2,config=$3,identity=COALESCE($4,identity),health_status='ok',last_error=NULL WHERE id=$1")
            .bind(id).bind(cipher).bind(config).bind(identity).execute(&state.pool).await.map_err(location_error)?;
        *edit.0 = Some(CachedAccessToken {
            value: tokens.access_token.into(),
            expires,
            pending_cipher: None,
        });
        state.storage.google_folders.remove(id);
        format!("{SETTINGS}?oauth_reauthorized={id}#settings-storage")
    } else {
        let id = Uuid::new_v4();
        let cipher = state.master_key.encrypt(
            id,
            input.kind,
            &json!({"credentials":credentials,"access_token":tokens.access_token}),
        )?;
        let ticket = manager.grants.insert(
            owner,
            Grant {
                id,
                kind: input.kind,
                info,
                cipher,
                expires,
            },
        )?;
        format!("{SETTINGS}?oauth_ticket={ticket}#settings-storage")
    };
    Ok(redirect(&destination))
}

// A learned account/drive ID also changes the unique remote identity persisted beside config.
fn reauthorize_account(kind: StorageKind, config: &mut Value, info: &Value) -> ApiResult<bool> {
    let google = kind == StorageKind::Gdrive;
    let field = if google { "account_id" } else { "drive_id" };
    let existing = config[field]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let backfill = existing.is_none();
    if let Some(previous) = existing {
        let id = info[field]
            .as_str()
            .expect("validated cloud account identifier");
        let matches = if google {
            previous.eq_ignore_ascii_case(id)
        } else {
            previous == id
        };
        if !matches {
            return Err(bad("重新授权的云盘账号与当前实例不一致"));
        }
    } else {
        config[field] = info[field].clone();
    }
    if !google {
        config["tenant"] = info["tenant"].clone();
        if backfill
            || config["account_label"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            config["account_label"] = info["account_label"].clone();
        }
    }
    Ok(backfill)
}

async fn account(
    manager: &Manager,
    http: &Client,
    kind: StorageKind,
    tenant: &str,
    token: &str,
) -> Result<Value, StorageError> {
    let get = |path, field, fields| {
        manager
            .endpoints
            .api(http, kind, Method::GET, path)
            .bearer_auth(token)
            .query(&[(field, fields)])
    };
    if kind == StorageKind::Gdrive {
        let about: Value =
            json_body(send(get("/drive/v3/about", "fields", "user,storageQuota")).await?).await?;
        let email = required(&about["user"], "emailAddress")?;
        let root: ItemId =
            json_body(send(get("/drive/v3/files/root", "fields", "id")).await?).await?;
        Ok(json!({"account_id":email,"email":email,"root_folder_id":root.id}))
    } else {
        let drive: Value =
            json_body(send(get("/v1.0/me/drive", "$select", "id,owner,quota")).await?).await?;
        let user = &drive["owner"]["user"];
        let label = ["email", "displayName", "id"]
            .iter()
            .find_map(|k| user[k].as_str())
            .ok_or_else(|| remote_error("OneDrive 未返回账号标识"))?;
        Ok(
            json!({"drive_id":required(&drive,"id")?,"account_label":label,"email":user["email"],"tenant":tenant}),
        )
    }
}
struct Grant {
    id: Uuid,
    kind: StorageKind,
    info: Value,
    cipher: Vec<u8>,
    expires: Instant,
}
pub async fn session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(ticket): Path<String>,
) -> ApiResult<Json<Value>> {
    let owner = administrator(&headers, &state).await?.id;
    state.storage.oauth.grants.access(&ticket, owner, |e| {
        let mut info = e.get().data.info.clone();
        info["kind"] = json!(e.get().data.kind);
        Json(info)
    })
}

// add() holds the topology write lock through INSERT and consumption. Failed validation
// or INSERT leaves the ticket usable; reading its display metadata never consumes it.
pub(super) fn prepare_create(
    state: &AppState,
    owner: Uuid,
    ticket: &str,
    input: &mut StorageInput,
) -> ApiResult<(Uuid, String, Instant)> {
    state.storage.oauth.grants.access(ticket, owner, |e| {
        let grant = &e.get().data;
        if input.kind.is_some_and(|k| k != grant.kind) || input.credentials.is_some() {
            return Err(bad("OAuth 票据与实例类型或凭据不符"));
        }
        input.kind = Some(grant.kind);
        let config = input
            .config
            .get_or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| bad("连接配置须为 JSON 对象"))?;
        if grant.kind == StorageKind::Gdrive {
            config.insert("account_id".into(), grant.info["account_id"].clone());
            let has_nonempty = |m: &serde_json::Map<String, Value>, k: &str| {
                m.get(k)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            };
            if !has_nonempty(config, "root_folder_id") && !has_nonempty(config, "drive_id") {
                config.insert(
                    "root_folder_id".into(),
                    grant.info["root_folder_id"].clone(),
                );
            }
        } else {
            for k in ["drive_id", "account_label", "tenant"] {
                config.insert(k.into(), grant.info[k].clone());
            }
            config
                .entry("root_path")
                .or_insert_with(|| json!("/PicCove"));
        }
        let mut sealed = state
            .master_key
            .decrypt(grant.id, grant.kind, &grant.cipher)?;
        input.credentials = Some(Some(sealed["credentials"].take()));
        Ok((
            grant.id,
            required(&sealed, "access_token")?.to_owned(),
            grant.expires,
        ))
    })?
}
pub(super) async fn finish_create(
    state: &AppState,
    ticket: &str,
    id: Uuid,
    value: String,
    expires: Instant,
) {
    state
        .storage
        .oauth
        .grants
        .0
        .lock()
        .expect("OAuth ticket pool")
        .remove(ticket);
    *state.storage.oauth.slot(id).lock().await = Some(CachedAccessToken {
        value: value.into(),
        expires,
        pending_cipher: None,
    });
}

#[cfg(test)]
#[path = "tests/oauth.rs"]
mod tests;
