mod ai;
mod archive;
mod faces;
mod file_jobs;
#[cfg(test)]
mod import_tests;
mod management;
mod metadata;
mod places;
mod security;
mod shares;
mod storage;
mod thumbnails;
mod tokens;
mod trash;
mod video;
use security::device_bearer;
use storage::PayloadSource;

use anyhow::{bail, Context};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use image::{ImageFormat, ImageReader};
use piccove_api::account::{self, valid_username};
use piccove_api::account::{
    token_hash as digest, ALBUMS_CREATE, ALBUMS_READ, IMAGES_READ, IMAGES_UPLOAD,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{
    postgres::{PgPoolOptions, PgRow},
    FromRow, PgConnection, PgPool, Row,
};
use std::{
    collections::HashMap,
    env,
    io::Cursor,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, RwLock, Semaphore};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use uuid::Uuid;

const MIB: u64 = 1 << 20;
const MAX_IMAGE_BYTES: u64 = 200 * MIB;
const DISK_RESERVE: u64 = 1024 * 1024 * 1024;
const DEVICE_SESSION_DAYS: i32 = 90;
type ApiResult<T> = Result<T, ApiError>;

struct UserUploadGate {
    inflight: Arc<RwLock<()>>,
    commit: Arc<Mutex<()>>,
}

struct AppState {
    pool: PgPool,
    upload_dir: PathBuf,
    upload_directory: Arc<storage::Directory>,
    storage_roots: Vec<PathBuf>,
    host_data_dir: Option<String>,
    staging_dir: storage::Directory,
    master_key: Arc<storage::MasterKey>,
    storage: storage::StorageCoordinator,
    import_dir: Option<storage::Location>,
    thumbnails: Arc<Semaphore>,
    thumbnail_loads: [Mutex<()>; 32],
    import_writes: [Mutex<()>; 32],
    face_models: faces::ModelStore,
    public_base_url: String,
    share_secret: [u8; 32],
    share_origin: String,
    origin: String,
    contact_url: Option<String>,
    storage_write: Mutex<()>,
    user_uploads: Mutex<HashMap<Uuid, Arc<UserUploadGate>>>,
    trust_proxy: bool,
    http: reqwest::Client,
    passwords: Arc<Semaphore>,
    security: security::Security,
    device_pairs: std::sync::Mutex<HashMap<String, security::DevicePairTicket>>,
}
impl AppState {
    async fn user_upload(&self, user_id: Uuid) -> Arc<UserUploadGate> {
        let mut users = self.user_uploads.lock().await;
        users.retain(|_, gate| Arc::strong_count(gate) > 1);
        users
            .entry(user_id)
            .or_insert_with(|| {
                Arc::new(UserUploadGate {
                    inflight: Arc::new(RwLock::with_max_readers((), 3)),
                    commit: Arc::new(Mutex::new(())),
                })
            })
            .clone()
    }
}
#[derive(Debug)]
struct ApiError(
    StatusCode,
    String,
    Option<&'static str>,
    Vec<(header::HeaderName, HeaderValue)>,
);
impl ApiError {
    fn new(status: StatusCode, message: String) -> Self {
        Self(status, message, None, Vec::new())
    }
    fn with_code(mut self, code: &'static str) -> Self {
        self.2 = Some(code);
        self
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = serde_json::json!({"error":self.1});
        if let Some(code) = self.2 {
            body["code"] = code.into();
        }
        let mut response = (self.0, Json(body)).into_response();
        response.headers_mut().extend(self.3);
        response
    }
}
fn bad(message: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, message.into())
}
fn unauthorized() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "请重新登录".into())
}
fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "没有操作权限".into())
}
fn quota_exceeded(message: &str) -> ApiError {
    bad(message).with_code("quota_exceeded")
}
fn missing() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "记录不存在".into())
}
fn conflict(message: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, message.into())
}
fn internal(error: impl std::fmt::Debug) -> ApiError {
    tracing::error!(?error, "request failed");
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "操作失败，请稍后重试".into(),
    )
}
fn db_error(error: sqlx::Error) -> ApiError {
    if error
        .as_database_error()
        .is_some_and(|e| e.is_unique_violation())
    {
        return bad("用户名已存在");
    }
    internal(error)
}
#[derive(Clone, Serialize, sqlx::FromRow)]
struct User {
    id: Uuid,
    username: String,
    is_admin: bool,
    disabled: bool,
    quota_bytes: i64,
    moderation_exempt: bool,
    violation_count: i32,
    content_ban: Option<String>,
    #[serde(skip_serializing)]
    password_hash: String,
    created_at: DateTime<Utc>,
    #[serde(skip_serializing)]
    security_version: i64,
    #[serde(rename = "totp_enabled", serialize_with = "serialize_present")]
    totp_secret: Option<String>,
    #[serde(skip)]
    totp_recovery_hashes: sqlx::types::Json<Vec<String>>,
}
fn serialize_present<S: serde::Serializer>(
    secret: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(secret.is_some())
}
#[derive(Serialize, sqlx::FromRow)]
struct ImageRow {
    id: Uuid,
    user_id: Uuid,
    album_id: Option<Uuid>,
    original_name: String,
    legacy_key: Option<String>,
    #[serde(skip_serializing)]
    storage_key: String,
    #[serde(skip_serializing)]
    object_key: String,
    #[serde(skip_serializing)]
    remote_id: Option<String>,
    storage_id: Uuid,
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    storage_name: Option<String>,
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    storage_kind: Option<String>,
    media_kind: String,
    duration_ms: Option<i64>,
    content_type: String,
    size_bytes: i64,
    width: i32,
    height: i32,
    created_at: DateTime<Utc>,
    taken_at: Option<DateTime<Utc>>,
    location_name: Option<String>,
    deleted_at: Option<DateTime<Utc>>,
    trashed_at: Option<DateTime<Utc>>,
    scene: String,
    exif_meta: Option<sqlx::types::Json<metadata::ExifMeta>>,
    #[sqlx(default)]
    album_ids: Vec<Uuid>,
    is_public: bool,
    is_favorite: bool,
    #[serde(skip_serializing)]
    content_hash: Option<String>,
    #[serde(skip_serializing)]
    source_hash: Option<String>,
    moderation_status: String,
    moderation_reason: String,
    moderation_hold: bool,
}
fn image_dto(row: ImageRow, state: &AppState) -> serde_json::Value {
    let thumbnail = thumbnail_url(state, row.id);
    let url = format!(
        "{}/i/{}",
        state.public_base_url.trim_end_matches('/'),
        if row.storage_key.contains('/') {
            row.storage_key.clone()
        } else {
            row.id.to_string()
        }
    );
    let legacy_url = row
        .legacy_key
        .as_ref()
        .map(|k| format!("{}/{k}", state.public_base_url.trim_end_matches('/')));
    let mut result = serde_json::to_value(row).expect("serializable image");
    result["legacy_url"] = legacy_url.into();
    if result["exif_meta"]
        .as_object()
        .is_some_and(|meta| meta.is_empty())
    {
        result["exif_meta"] = serde_json::Value::Null;
    }
    result["thumbnail_url"] = thumbnail.into();
    result["url"] = url.into();
    result
}
fn thumbnail_url(state: &AppState, id: Uuid) -> String {
    format!(
        "{}/api/v1/images/{id}/thumbnail",
        state.public_base_url.trim_end_matches('/')
    )
}
fn authorization_bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = values.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
    values.next().is_none().then_some(token)
}
fn session_credential(headers: &HeaderMap) -> ApiResult<(&str, &'static str)> {
    if headers.contains_key(header::AUTHORIZATION) {
        return device_bearer(headers)
            .map(|token| (token, "device"))
            .ok_or_else(unauthorized);
    }
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|cookies| {
            cookies
                .split(';')
                .find_map(|part| part.trim().strip_prefix("piccove_session="))
        })
        .filter(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|token| (token, "web"))
        .ok_or_else(unauthorized)
}
fn session_token(headers: &HeaderMap) -> ApiResult<String> {
    Ok(session_credential(headers)?.0.to_owned())
}
fn random_hex<const N: usize>() -> ApiResult<String> {
    account::random_hex::<N>().map_err(internal)
}
const LOGIN_USER: &str = "SELECT * FROM users WHERE LOWER(username) = LOWER($1) AND NOT disabled";
pub(crate) async fn issue_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> ApiResult<String> {
    Ok(issue_session_with(tx, user_id, "web", "Web 浏览器", 7)
        .await?
        .0)
}
async fn issue_session_with(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    kind: &str,
    device_name: &str,
    ttl_days: i32,
) -> ApiResult<(String, DateTime<Utc>)> {
    let token = random_hex::<32>()?;
    sqlx::query("DELETE FROM sessions WHERE expires_at < NOW()")
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    let expires_at = sqlx::query_scalar(
        "INSERT INTO sessions(id,token_hash,user_id,kind,device_name,expires_at)
         VALUES($1,$2,$3,$4,$5,NOW()+make_interval(days => $6)) RETURNING expires_at",
    )
    .bind(Uuid::new_v4())
    .bind(digest(&token))
    .bind(user_id)
    .bind(kind)
    .bind(device_name)
    .bind(ttl_days)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok((token, expires_at))
}
fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
async fn authenticate(headers: &HeaderMap, state: &AppState) -> ApiResult<User> {
    Ok(authenticated_session(headers, state).await?.0)
}
async fn authenticated_session(headers: &HeaderMap, state: &AppState) -> ApiResult<(User, String)> {
    let (token, kind) = session_credential(headers)?;
    let hash = digest(token);
    let user = sqlx::query_as(
        "WITH authenticated AS (
        SELECT u.*,s.last_used_at FROM users u JOIN sessions s ON s.user_id=u.id
        WHERE s.token_hash=$1 AND s.kind=$2 AND s.expires_at>NOW() AND NOT u.disabled
    ), touched AS (
        UPDATE sessions s SET last_used_at=NOW(),expires_at=CASE WHEN s.kind='device'
            THEN GREATEST(s.expires_at,NOW()+make_interval(days => $3)) ELSE s.expires_at END
        FROM authenticated a WHERE s.token_hash=$1 AND s.last_used_at=a.last_used_at
        AND a.last_used_at<NOW()-interval '5 minutes'
    ) SELECT * FROM authenticated",
    )
    .bind(&hash)
    .bind(kind)
    .bind(DEVICE_SESSION_DAYS)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?
    .ok_or_else(unauthorized)?;
    Ok((user, hash))
}
async fn administrator(headers: &HeaderMap, state: &AppState) -> ApiResult<User> {
    let user = authenticate(headers, state).await?;
    if !user.is_admin {
        return Err(forbidden());
    }
    Ok(user)
}
async fn protect_origin(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let token_write = tokens::allows_write_route(request.method(), request.uri().path())
        && tokens::bearer(request.headers()).is_some();
    if !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        let origin = request.headers().get(header::ORIGIN);
        let path = request.uri().path();
        let allowed = if matches!(
            path,
            "/api/v1/auth/device-login" | "/api/v1/auth/device-pair/consume"
        ) {
            origin.is_none_or(|v| v == state.origin.as_str())
        } else {
            token_write
                || device_bearer(request.headers()).is_some()
                || origin.is_some_and(|v| {
                    v == state.origin.as_str()
                        || (path.starts_with("/s/") && v == state.share_origin.as_str())
                })
        };
        if !allowed {
            return forbidden().into_response();
        }
    }
    next.run(request).await
}
fn client_ip(headers: &HeaderMap, peer: SocketAddr, state: &AppState) -> IpAddr {
    let ip = peer.ip();
    let private = match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    };
    if state.trust_proxy && (ip.is_loopback() || private) {
        if let Some(real) = headers
            .get("x-real-ip")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse().ok())
        {
            return real;
        }
    }
    ip
}
fn rate_limited(seconds: i64, message: &str) -> ApiError {
    ApiError(
        StatusCode::TOO_MANY_REQUESTS,
        message.into(),
        Some("rate_limited"),
        vec![(header::RETRY_AFTER, seconds.into())],
    )
}
const RATE_UPSERT: &str = "INSERT INTO rate_limits(key, hits, expires_at)
    VALUES ($1, 1, NOW() + make_interval(secs => $2))
    ON CONFLICT (key) DO UPDATE
    SET hits = CASE WHEN rate_limits.expires_at <= NOW() THEN 1 ELSE rate_limits.hits + 1 END,
        expires_at = CASE WHEN rate_limits.expires_at <= NOW() THEN NOW() + make_interval(secs => $2) ELSE rate_limits.expires_at END
    RETURNING hits, GREATEST(1, CEIL(EXTRACT(EPOCH FROM (expires_at - NOW()))))::bigint";
async fn rate(state: &AppState, key: String, limit: i32, seconds: i32) -> ApiResult<()> {
    let (hits, remaining): (i32, i64) = sqlx::query_as(RATE_UPSERT)
        .bind(key)
        .bind(seconds as f64)
        .fetch_one(&state.pool)
        .await
        .map_err(internal)?;
    if hits == 1 {
        // A concurrent hit can renew a selected window before DELETE obtains its row lock.
        sqlx::query("DELETE FROM rate_limits WHERE key IN (SELECT key FROM rate_limits WHERE expires_at < NOW() LIMIT 64) AND expires_at < NOW()")
            .execute(&state.pool).await.map_err(internal)?;
    }
    if hits > limit {
        return Err(rate_limited(remaining, "操作过于频繁，请稍后再试"));
    }
    Ok(())
}
fn validate_credentials(username: &str, password: &str) -> ApiResult<()> {
    if !valid_username(username) {
        return Err(bad("用户名须为 3–32 位字母、数字、下划线或连字符"));
    }
    validate_password(password)
}
fn validate_password(password: &str) -> ApiResult<()> {
    if !account::valid_password(password) {
        return Err(bad("密码须为 12–128 字节"));
    }
    Ok(())
}
async fn hash_password(password: String, state: &AppState) -> ApiResult<String> {
    validate_password(&password)?;
    argon2_hash_raw(password, state).await
}
async fn argon2_hash_raw(password: String, state: &AppState) -> ApiResult<String> {
    let permit = state
        .passwords
        .clone()
        .try_acquire_owned()
        .map_err(|_| rate_limited(1, "请稍后重试"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        account::hash_password_raw(&password).map_err(internal)
    })
    .await
    .map_err(internal)?
}
async fn verify_password(password: String, hash: String, state: &AppState) -> ApiResult<()> {
    validate_password(&password)?;
    argon2_verify_raw(password, hash, state).await
}
async fn argon2_verify_raw(password: String, hash: String, state: &AppState) -> ApiResult<()> {
    let permit = state
        .passwords
        .clone()
        .try_acquire_owned()
        .map_err(|_| rate_limited(1, "请稍后重试"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if account::verify_password_raw(&password, &hash).map_err(internal)? {
            Ok(())
        } else {
            Err(unauthorized())
        }
    })
    .await
    .map_err(internal)?
}
#[derive(Deserialize)]
struct Credentials {
    username: String,
    password: String,
    #[serde(default)]
    code: String,
}
fn cookie(token: &str, state: &AppState, max_age: u32) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "piccove_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{}",
        if state.origin.starts_with("https://") {
            "; Secure"
        } else {
            ""
        }
    ))
    .expect("safe cookie")
}
async fn login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Credentials>,
) -> ApiResult<Response> {
    let (mut tx, current) = verify_login(&state, client_ip(&headers, peer, &state), input).await?;
    let token = issue_session(&mut tx, current.id).await?;
    tx.commit().await.map_err(internal)?;
    Ok((
        [(header::SET_COOKIE, cookie(&token, &state, 604800))],
        Json(current),
    )
        .into_response())
}
async fn verify_login(
    state: &AppState,
    ip: IpAddr,
    input: Credentials,
) -> ApiResult<(sqlx::Transaction<'static, sqlx::Postgres>, User)> {
    validate_credentials(&input.username, &input.password)?;
    rate(state, format!("login:ip:{ip}"), 20, 60).await?;
    rate(state, "login:global".into(), 120, 60).await?;
    let failure_key = format!("login:fail:{}", input.username.to_ascii_lowercase());
    let remaining: Option<i64> = sqlx::query_scalar(
        "SELECT CEIL(EXTRACT(EPOCH FROM (expires_at - NOW())))::bigint
         FROM rate_limits WHERE key=$1 AND expires_at>NOW() AND hits>=10",
    )
    .bind(&failure_key)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?;
    if let Some(seconds) = remaining {
        return Err(rate_limited(seconds, "操作过于频繁，请稍后再试"));
    }
    let failed = async |error| match rate(state, failure_key.clone(), 10, 300).await {
        Ok(()) | Err(ApiError(StatusCode::TOO_MANY_REQUESTS, _, ..)) => error,
        Err(db) => db,
    };
    let Some(user) = sqlx::query_as::<_, User>(LOGIN_USER)
        .bind(&input.username)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
    else {
        return Err(failed(unauthorized()).await);
    };
    match argon2_verify_raw(input.password, user.password_hash.clone(), state).await {
        Err(e @ ApiError(StatusCode::UNAUTHORIZED, _, ..)) => return Err(failed(e).await),
        result => result?,
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let current: User = sqlx::query_as("SELECT * FROM users WHERE id=$1 FOR UPDATE")
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(unauthorized)?;
    if current.disabled {
        drop(tx);
        return Err(failed(unauthorized()).await);
    }
    if current.password_hash != user.password_hash
        || current.security_version != user.security_version
    {
        return Err(unauthorized());
    }
    match security::verify_totp(&mut tx, user.id, &input.code).await {
        Err(e @ ApiError(StatusCode::BAD_REQUEST, _, ..)) => {
            drop(tx);
            return Err(failed(e).await);
        }
        result => result?,
    }
    Ok((tx, current))
}
async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> ApiResult<Response> {
    if let Ok((token, kind)) = session_credential(&headers) {
        sqlx::query("DELETE FROM sessions WHERE token_hash=$1 AND kind=$2")
            .bind(digest(token))
            .bind(kind)
            .execute(&state.pool)
            .await
            .map_err(internal)?;
    }
    Ok((
        [(header::SET_COOKIE, cookie("", &state, 0))],
        StatusCode::NO_CONTENT,
    )
        .into_response())
}
async fn register(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Credentials>,
) -> ApiResult<StatusCode> {
    validate_credentials(&input.username, &input.password)?;
    let ip = client_ip(&headers, peer, &state);
    rate(&state, format!("register:{ip}"), 5, 3600).await?;
    rate(&state, "register:global".into(), 20, 3600).await?;
    let open: bool = sqlx::query_scalar("SELECT registration_open FROM settings")
        .fetch_one(&state.pool)
        .await
        .map_err(internal)?;
    if !open {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "注册暂未开放，请联系管理员".into(),
        ));
    }
    let hash = argon2_hash_raw(input.password, &state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let open: bool = sqlx::query_scalar("SELECT registration_open FROM settings FOR SHARE")
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if !open {
        return Err(forbidden());
    }
    sqlx::query("INSERT INTO users(id,username,password_hash) VALUES($1,$2,$3)")
        .bind(Uuid::new_v4())
        .bind(input.username)
        .bind(hash)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::CREATED)
}
async fn settings(State(state): State<Arc<AppState>>) -> ApiResult<Json<serde_json::Value>> {
    let row=sqlx::query("SELECT registration_open,contact_url,trash_retention_days,video_upload_enabled,max_image_bytes,max_video_bytes FROM settings")
        .fetch_one(&state.pool).await.map_err(internal)?;
    let db_contact_url: Option<String> = row.get("contact_url");
    let contact_url = db_contact_url.or_else(|| state.contact_url.clone());
    Ok(Json(
        serde_json::json!({"registration_open":row.get::<bool,_>("registration_open"),"contact_url":contact_url,"private_images":true,"trash_retention_days":row.get::<i32,_>("trash_retention_days"),"video_upload_enabled":row.get::<bool,_>("video_upload_enabled"),"max_image_bytes":row.get::<i64,_>("max_image_bytes"),"max_video_bytes":row.get::<i64,_>("max_video_bytes")}),
    ))
}
#[derive(Deserialize)]
struct SettingsInput {
    video_upload_enabled: Option<bool>,
    max_image_bytes: Option<i64>,
    max_video_bytes: Option<i64>,
    trash_retention_days: Option<i32>,
    registration_open: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    contact_url: Option<Option<String>>,
}
fn contact_scheme(value: &str) -> bool {
    value.starts_with("https://") || value.starts_with("mailto:")
}
async fn update_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<SettingsInput>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    if input
        .trash_retention_days
        .is_some_and(|n| !(1..=365).contains(&n))
    {
        return Err(bad("回收站保留天数须为 1–365 天"));
    }
    if input
        .max_image_bytes
        .is_some_and(|n| !(MIB as i64..=MAX_IMAGE_BYTES as i64).contains(&n))
    {
        return Err(bad("图片限制须为 1–200 MiB"));
    }
    if input
        .max_video_bytes
        .is_some_and(|n| !((10 * MIB) as i64..=(20 * 1024 * MIB) as i64).contains(&n))
    {
        return Err(bad("视频限制须为 10 MiB–20 GiB"));
    }
    if input.video_upload_enabled.is_none()
        && input.max_image_bytes.is_none()
        && input.max_video_bytes.is_none()
        && input.registration_open.is_none()
        && input.contact_url.is_none()
        && input.trash_retention_days.is_none()
    {
        return Err(bad("缺少修改内容"));
    }
    let contact_url = input
        .contact_url
        .as_ref()
        .and_then(|v| v.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if contact_url.is_some_and(|url| url.chars().count() > 500 || !contact_scheme(url)) {
        return Err(bad("联系地址须以 https:// 或 mailto: 开头"));
    }
    sqlx::query(
        "UPDATE settings SET registration_open=COALESCE($1,registration_open),
                 contact_url=CASE WHEN $2 THEN $3 ELSE contact_url END,
                 trash_retention_days=COALESCE($4,trash_retention_days),video_upload_enabled=COALESCE($5,video_upload_enabled),max_image_bytes=COALESCE($6,max_image_bytes),max_video_bytes=COALESCE($7,max_video_bytes)",
    )
    .bind(input.registration_open)
    .bind(input.contact_url.is_some())
    .bind(contact_url)
    .bind(input.trash_retention_days).bind(input.video_upload_enabled).bind(input.max_image_bytes).bind(input.max_video_bytes)
    .execute(&state.pool)
    .await
    .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
const USER_USAGE: &str = "SELECT COALESCE(SUM(size_bytes),0)::bigint FROM images WHERE user_id=$1 AND (deleted_at IS NULL OR upload_state='uploading')";
async fn me(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    let user = authenticate(&headers, &state).await?;
    let used: i64 = sqlx::query_scalar(USER_USAGE)
        .bind(user.id)
        .fetch_one(&state.pool)
        .await
        .map_err(internal)?;
    Ok(Json(serde_json::json!({"user":user,"used_bytes":used})))
}
#[derive(Deserialize)]
struct PasswordInput {
    current_password: String,
    password: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    revoke_tokens: bool,
}
async fn change_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<PasswordInput>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    rate(&state, format!("password:{}", user.id), 5, 60).await?;
    verify_password(input.current_password, user.password_hash.clone(), &state).await?;
    let hash = hash_password(input.password, &state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    security::lock_current(&mut tx, &user, &headers).await?;
    security::verify_totp(&mut tx, user.id, &input.code).await?;
    let result = sqlx::query(
        "UPDATE users SET password_hash=$1,security_version=security_version+1 WHERE id=$2 AND password_hash=$3 AND NOT disabled",
    )
    .bind(hash)
    .bind(user.id)
    .bind(user.password_hash)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(unauthorized());
    }
    sqlx::query("DELETE FROM sessions WHERE user_id=$1")
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if input.revoke_tokens {
        tokens::revoke_all(&mut *tx, user.id).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Page {
    page: Option<i64>,
}
#[derive(Deserialize)]
struct ImageListQuery {
    tz_offset_minutes: Option<i32>,
    media_kind: Option<String>,
    storage_id: Option<Uuid>,
    scene: Option<String>,
    page: Option<i64>,
    album_id: Option<Uuid>,
    all: Option<bool>,
    content_hash: Option<String>,
    stripped: Option<bool>,
    favorite: Option<bool>,
    ids: Option<String>,
    expected_user_id: Option<Uuid>,
    q: Option<String>,
    is_public: Option<bool>,
    moderation_status: Option<String>,
    user_id: Option<Uuid>,
    sort: Option<String>,
    date_from: Option<DateTime<Utc>>,
    date_to: Option<DateTime<Utc>>,
    ai_category: Option<String>,
    location: Option<String>,
    place_path: Option<String>,
    person_id: Option<Uuid>,
}
// Both views use the same joins, search semantics and parameter order.
fn gallery_source() -> String {
    format!(
        r"FROM images p LEFT JOIN image_classifications ic ON ic.user_id=p.user_id AND ic.content_hash=p.content_hash
              WHERE ($1::uuid IS NULL OR p.user_id = $1)
                AND p.trashed_at IS NULL
                AND ($12::uuid IS NULL OR p.storage_id = $12)
                AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM album_items ai WHERE ai.user_id=p.user_id AND ai.album_id=$3 AND ai.image_id=p.id))
                AND ($11::text IS NULL OR p.scene=$11 OR p.scene='both')
                AND ($4::text IS NULL OR p.original_name ILIKE $4 ESCAPE E'\\'
                     OR EXISTS (SELECT 1 FROM image_faces f JOIN people k ON k.id=f.person_id AND k.user_id=f.user_id
                         WHERE f.user_id=p.user_id AND f.image_id=p.id AND k.name ILIKE $4 ESCAPE E'\\')
                     OR EXISTS (SELECT 1 FROM image_places ip WHERE ip.user_id=p.user_id AND ip.image_id=p.id
                         AND (ip.province ILIKE $4 ESCAPE E'\\' OR ip.city ILIKE $4 ESCAPE E'\\'
                           OR ip.district ILIKE $4 ESCAPE E'\\' OR ip.street ILIKE $4 ESCAPE E'\\'))
                     OR ({classified} AND (ic.summary ILIKE $4 ESCAPE E'\\'
                         OR EXISTS (SELECT 1 FROM jsonb_array_elements_text(ic.tags) t WHERE t ILIKE $4 ESCAPE E'\\'))))
                AND ($5::boolean IS NULL OR p.is_public = $5)
                AND ($6::text IS NULL OR ({classified} AND ic.category=$6))
                AND ($7::boolean IS NULL OR p.is_favorite=$7)
                AND ($8::text IS NULL OR EXISTS (SELECT 1 FROM image_places ip
                     WHERE ip.user_id=p.user_id AND ip.image_id=p.id
                       AND (ip.place_path=$8 OR ip.place_path LIKE $9 ESCAPE E'\\')))
                AND ($10::uuid IS NULL OR EXISTS (SELECT 1 FROM image_faces f
                     WHERE f.user_id=p.user_id AND f.image_id=p.id AND f.person_id=$10))
                AND ($13::text IS NULL OR p.media_kind=$13)",
        classified = ai::CLASSIFIED
    )
}
impl ImageListQuery {
    fn gallery_owner(
        &self,
        user: Uuid,
        admin: bool,
        api_token: bool,
    ) -> ApiResult<(Option<Uuid>, bool)> {
        match (api_token, self.all == Some(true), self.user_id) {
            (true, all, owner) if all || owner.is_some_and(|id| id != user) => Err(forbidden()),
            _ if self.expected_user_id.is_some_and(|id| id != user) => {
                Err(conflict("账号已切换，请重新打开工作台"))
            }
            (true, false, _) => Ok((Some(user), false)),
            (false, true, owner) if admin => Ok((owner, true)),
            (false, false, None) => Ok((Some(user), false)),
            _ => Err(forbidden()),
        }
    }
    fn bind_gallery<'q>(
        &'q self,
        sql: &'q str,
        owner: Option<Uuid>,
        admin_view: bool,
    ) -> ApiResult<sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>> {
        let scene = self.scene.as_deref().map(check_scene).transpose()?;
        if let Some(kind) = self.media_kind.as_deref() {
            if !matches!(kind, "image" | "video") {
                return Err(bad("媒体类型筛选无效"));
            }
        }
        if let Some(category) = &self.ai_category {
            ai::check_category(category)?;
        }
        let q = search_pattern(self.q.as_deref(), Some(200))?;
        Ok(sqlx::query(sql)
            .bind(owner)
            .bind(admin_view)
            .bind(self.album_id)
            .bind(q)
            .bind(self.is_public)
            .bind(&self.ai_category)
            .bind(self.favorite)
            .bind(&self.place_path)
            .bind(
                self.place_path
                    .as_deref()
                    .map(|path| format!("{}/%", escape_like(path))),
            )
            .bind(self.person_id)
            .bind(scene)
            .bind(self.storage_id)
            .bind(&self.media_kind))
    }
    fn hash_condition(&self) -> ApiResult<&'static str> {
        if self
            .content_hash
            .as_ref()
            .is_some_and(|hash| hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(bad("图片摘要无效"));
        }
        Ok(match self.stripped {
            Some(true) => "p.source_hash = LOWER($14) AND p.content_hash <> LOWER($14)",
            Some(false) => "p.content_hash = LOWER($14)",
            None => "p.content_hash = LOWER($14) OR p.source_hash = LOWER($14)",
        })
    }
}
#[derive(Deserialize)]
struct AdminListQuery {
    page: Option<i64>,
    q: Option<String>,
    status: Option<String>,
}
fn offset(page: Option<i64>) -> ApiResult<i64> {
    let page = page.unwrap_or(1);
    if !(1..=1_000_000).contains(&page) {
        return Err(bad("页码无效"));
    }
    Ok((page - 1) * 48)
}
fn search_pattern(q: Option<&str>, max_chars: Option<usize>) -> ApiResult<Option<String>> {
    let Some(term) = q.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if max_chars.is_some_and(|max| term.chars().count() > max) {
        return Err(bad("搜索词过长"));
    }
    Ok(Some(format!("%{}%", escape_like(term))))
}
fn escape_like(term: &str) -> String {
    term.replace('\\', r"\\")
        .replace('%', r"\%")
        .replace('_', r"\_")
}
fn moderation_filter(status: Option<&str>, include_image_states: bool) -> ApiResult<Option<&str>> {
    match status.map(str::trim) {
        None | Some("") => Ok(None),
        value @ Some(
            "pending" | "running" | "passed" | "blocked" | "review" | "failed" | "exempt",
        ) => Ok(value),
        value @ Some("unreviewed") if include_image_states => Ok(value),
        _ => Err(bad("审核状态筛选无效")),
    }
}
fn list_response(
    rows: &[PgRow],
    start: i64,
    item: impl Fn(&PgRow) -> Result<serde_json::Value, sqlx::Error>,
) -> ApiResult<Json<serde_json::Value>> {
    // The count is LEFT JOINed to the page, so even an empty page returns one row.
    let total: i64 = rows[0].try_get("total").map_err(internal)?;
    let items = if start < total {
        rows.iter()
            .map(item)
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?
    } else {
        Vec::new()
    };
    Ok(Json(
        serde_json::json!({"items":items,"has_more":start + 48 < total,"total":total}),
    ))
}
async fn list_images(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ImageListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let caller = tokens::authenticate_with_scope(&headers, &state, &[IMAGES_READ]).await?;
    let user = caller.user;
    let (owner, admin_view) =
        query.gallery_owner(user.id, user.is_admin, caller.token.is_some())?;
    let hash_condition = query.hash_condition()?;
    let ids = query
        .ids
        .as_ref()
        .map(|ids| {
            if ids.len() > 48 * 37 || ids.split(',').count() > 48 {
                return Err(bad("一次最多查询 48 张图片"));
            }
            ids.split(',')
                .map(|id| Uuid::parse_str(id).map_err(|_| bad("图片 ID 无效")))
                .collect::<ApiResult<Vec<_>>>()
        })
        .transpose()?;
    let status = moderation_filter(query.moderation_status.as_deref(), true)?;
    let order = match query.sort.as_deref() {
        None | Some("created") => "p.created_at",
        Some("timeline") => "COALESCE(p.taken_at, p.created_at)",
        Some("size") => "p.size_bytes",
        _ => return Err(bad("排序方式无效")),
    };
    let start = offset(query.page)?;
    let sql = format!(
        r"WITH filtered AS NOT MATERIALIZED (
              SELECT p.*, ic.status AS ai_status, CASE WHEN {classified} THEN ic.category END AS ai_category,
                     COALESCE(ic.tags, '[]'::jsonb) AS ai_tags
              {gallery}
                AND ($14::text IS NULL OR (({hash_condition}) AND p.deleted_at IS NULL))
                AND ($15::uuid[] IS NULL OR p.id = ANY($15))
                AND ($15::uuid[] IS NOT NULL OR p.deleted_at IS NULL)
                AND ($16::text IS NULL OR p.moderation_status = $16)
                AND ($17::timestamptz IS NULL OR COALESCE(p.taken_at,p.created_at) >= $17)
                AND ($18::timestamptz IS NULL OR COALESCE(p.taken_at,p.created_at) < $18)
                AND ($19::text IS NULL OR p.location_name=$19)
          )
          SELECT p.*, sl.name AS storage_name, sl.kind AS storage_kind, u.username, c.total, {ALBUM_IDS} AS album_ids,
                 (SELECT COUNT(*) FROM image_shares s WHERE s.image_id=p.id AND {active}) AS active_shares
          FROM (SELECT COUNT(*) AS total FROM filtered) c
          LEFT JOIN (SELECT * FROM filtered p ORDER BY {order} DESC, p.id DESC LIMIT 48 OFFSET $20) p ON TRUE
          LEFT JOIN users u ON u.id = p.user_id AND $2
          LEFT JOIN storage_locations sl ON sl.id = p.storage_id
          ORDER BY {order} DESC, p.id DESC",
        classified = ai::CLASSIFIED,
        active = shares::ACTIVE,
        gallery = gallery_source()
    );
    let filtered = query
        .bind_gallery(&sql, owner, admin_view)?
        .bind(&query.content_hash)
        .bind(ids)
        .bind(status)
        .bind(query.date_from)
        .bind(query.date_to)
        .bind(&query.location)
        .bind(start);
    // Keep the gate registered through the query, including while waiting for partial uploads.
    let _upload = if query.content_hash.is_some() {
        let gate = state.user_upload(owner.unwrap_or(user.id)).await;
        let guard =
            tokio::time::timeout(Duration::from_secs(10), gate.inflight.clone().write_owned())
                .await
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "上次上传仍在处理，请稍后重试".into(),
                    )
                })?;
        Some((gate, guard))
    } else {
        None
    };
    let rows = filtered.fetch_all(&state.pool).await.map_err(internal)?;
    list_response(&rows, start, |row| {
        let mut image = image_dto(ImageRow::from_row(row)?, &state);
        image["active_shares"] = row.try_get::<i64, _>("active_shares")?.into();
        image["ai_category"] = row.try_get::<Option<String>, _>("ai_category")?.into();
        image["ai_status"] = row.try_get::<Option<String>, _>("ai_status")?.into();
        image["ai_tags"] = row
            .try_get::<sqlx::types::Json<Vec<String>>, _>("ai_tags")?
            .0
            .into();
        if admin_view {
            image["username"] = row.try_get::<String, _>("username")?.into();
        }
        Ok(image)
    })
}
struct CheckedImage {
    ext: &'static str,
    mime: &'static str,
    width: u32,
    height: u32,
    hash: String,
    source_hash: String,
    media_kind: &'static str,
    duration_ms: Option<i64>,
    taken_at: Option<DateTime<Utc>>,
    poster: Vec<u8>,
    // None means this upload explicitly requested stripping, even on an EXIF-free file.
    metadata: Option<metadata::ExtractedMeta>,
}
fn image_extension(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif => {
            Some(format.extensions_str()[0])
        }
        _ => None,
    }
}
fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16000);
    limits.max_image_height = Some(16000);
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits
}
fn decode_image(bytes: &[u8], format: ImageFormat) -> image::ImageResult<image::DynamicImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits());
    reader.decode()
}
async fn validate_image(raw: Bytes, strip_metadata: bool) -> ApiResult<(Bytes, CheckedImage)> {
    let source_hash = storage::hash(&raw);
    validate_image_hashed(raw, strip_metadata, source_hash, false).await
}
async fn validate_image_hashed(
    raw: Bytes,
    strip_metadata: bool,
    source_hash: String,
    defer_thumbnail: bool,
) -> ApiResult<(Bytes, CheckedImage)> {
    tokio::task::spawn_blocking(move || {
        let invalid = |message: &str| {
            bad(if strip_metadata {
                metadata::STRIP_ERROR
            } else {
                message
            })
        };
        if raw.is_empty() {
            return Err(invalid("图片内容为空"));
        }
        if video::looks_like_heif_or_avif(&raw) {
            return Err(bad(
                "暂不支持直接解码 HEIC/AVIF 原片，请使用网页或客户端自动转换后上传",
            ));
        }
        let format = image::guess_format(&raw).map_err(|_| invalid("无效图片"))?;
        let ext = image_extension(format).ok_or_else(|| invalid("仅支持 JPEG、PNG、WebP、GIF"))?;
        let (mut bytes, orientation, retained, metadata) = if strip_metadata {
            let orientation = metadata::orientation(&raw);
            let (clean, retained) = metadata::strip(&raw, format, orientation)
                .ok_or_else(|| bad(metadata::STRIP_ERROR))?;
            (Bytes::from(clean), orientation, retained, None)
        } else {
            let meta = metadata::extract(&raw);
            (raw, meta.orientation, meta.orientation, Some(meta))
        };
        let mut image = decode_image(&bytes, format).map_err(|e| {
            if defer_thumbnail {
                bad(&format!("{format:?} 图片解码失败：{e}"))
            } else {
                invalid("图片损坏或解码内存超出限制")
            }
        })?;
        if orientation != retained {
            image.apply_orientation(
                image::metadata::Orientation::from_exif(orientation)
                    .ok_or_else(|| bad(metadata::STRIP_ERROR))?,
            );
            let mut output = Cursor::new(Vec::new());
            image
                .write_to(&mut output, format)
                .map_err(|_| bad(metadata::STRIP_ERROR))?;
            bytes = Bytes::from(output.into_inner());
        }
        let (width, height) = if retained >= 5 {
            (image.height(), image.width())
        } else {
            (image.width(), image.height())
        };
        let poster = if defer_thumbnail {
            Vec::new()
        } else {
            if let Some(o) = image::metadata::Orientation::from_exif(retained) {
                image.apply_orientation(o);
            }
            thumbnails::render_decoded(&image, None)?
        };
        let checked = CheckedImage {
            media_kind: "image",
            duration_ms: None,
            poster,
            taken_at: metadata.as_ref().and_then(|m| m.taken_at),
            ext,
            mime: format.to_mime_type(),
            width,
            height,
            hash: if strip_metadata {
                storage::hash(&bytes)
            } else {
                source_hash.clone()
            },
            source_hash,
            metadata,
        };
        Ok((bytes, checked))
    })
    .await
    .map_err(internal)?
}
#[derive(Deserialize)]
struct UploadOptions {
    storage_id: Option<Uuid>,
    scene: Option<String>,
    private: Option<bool>,
    #[serde(default)]
    strip_metadata: bool,
    album_id: Option<Uuid>,
    expected_user_id: Option<Uuid>,
}
#[derive(FromRow)]
struct UploadLimits {
    video_upload_enabled: bool,
    max_image_bytes: i64,
    max_video_bytes: i64,
}
impl UploadLimits {
    async fn load(state: &AppState) -> ApiResult<Self> {
        sqlx::query_as("SELECT video_upload_enabled,max_image_bytes,max_video_bytes FROM settings")
            .fetch_one(&state.pool)
            .await
            .map_err(internal)
    }
    fn check(&self, video: bool, len: u64) -> ApiResult<()> {
        if video && !self.video_upload_enabled {
            return Err(bad("视频上传已关闭"));
        }
        let (kind, max) = if video {
            ("视频", self.max_video_bytes)
        } else {
            ("图片", self.max_image_bytes)
        };
        if len > max as u64 {
            return Err(bad(&format!(
                "{kind}大小超过上限（当前限制 {} MiB）",
                max as f64 / MIB as f64
            )));
        }
        Ok(())
    }
}
async fn multipart_read<T>(
    read: impl std::future::Future<Output = Result<T, axum::extract::multipart::MultipartError>>,
) -> ApiResult<T> {
    tokio::time::timeout(Duration::from_secs(60), read)
        .await
        .map_err(|_| bad("上传超时，请重试"))?
        .map_err(|_| bad("上传内容无效"))
}
struct ReceivedFile {
    name: String,
    source: PayloadSource,
    checked: CheckedImage,
    // Own the staging name through publication, including cancelled multipart requests.
    staging: Option<tempfile::TempPath>,
}
async fn receive_file(
    state: &AppState,
    mut field: axum::extract::multipart::Field<'_>,
    limits: &UploadLimits,
    strip: bool,
) -> ApiResult<ReceivedFile> {
    use tokio::io::AsyncWriteExt;
    let name = field
        .file_name()
        .unwrap_or("image")
        .chars()
        .take(200)
        .collect();
    let mut head = Vec::new();
    let mut tail = None;
    // A multipart chunk can split the magic, or even individual bytes of the major brand.
    while let Some(chunk) = multipart_read(field.chunk()).await? {
        let n = (65536 - head.len()).min(chunk.len());
        head.extend_from_slice(&chunk[..n]);
        if video::looks_like_video(&head)
            || head.len() >= 16 && (head.get(4..8) != Some(b"ftyp"))
            || head.len() == 65536
        {
            tail = Some(chunk.slice(n..));
            break;
        }
    }
    let video = video::looks_like_video(&head);
    let mut len = head.len() as u64;
    limits.check(video, len)?;
    let mut digest = Sha256::new();
    digest.update(&head);
    let mut staged = if video {
        let temp = storage::staged_file(state)?;
        let (file, path) = temp.into_parts();
        let mut output = tokio::fs::File::from_std(file);
        if state.staging_dir.available().map_err(storage::io_error)? < DISK_RESERVE + len {
            return Err(bad("暂存空间不足"));
        }
        output.write_all(&head).await.map_err(storage::io_error)?;
        Some((output, path))
    } else {
        None
    };
    let mut next_space_check = len;
    loop {
        let chunk = match tail.take() {
            Some(c) => c,
            None => match multipart_read(field.chunk()).await? {
                Some(c) => c,
                None => break,
            },
        };
        len += chunk.len() as u64;
        limits.check(video, len)?;
        digest.update(&chunk);
        if let Some((file, _)) = &mut staged {
            if len >= next_space_check {
                if state.staging_dir.available().map_err(storage::io_error)?
                    < DISK_RESERVE + chunk.len() as u64
                {
                    return Err(bad("暂存空间不足"));
                }
                next_space_check = len + MIB;
            }
            file.write_all(&chunk).await.map_err(storage::io_error)?;
        } else {
            head.extend_from_slice(&chunk);
        }
    }
    let source_hash = hex::encode(digest.finalize());
    if let Some((mut file, path)) = staged {
        file.flush().await.map_err(storage::io_error)?;
        drop(file);
        let src = path.to_path_buf();
        let (meta, poster) = tokio::task::spawn_blocking(move || {
            let meta = video::inspect_video_file(&src, strip)?;
            let poster = video::default_poster(meta.width, meta.height)?;
            Ok::<_, ApiError>((meta, poster))
        })
        .await
        .map_err(internal)??;
        Ok(ReceivedFile {
            name,
            source: PayloadSource::StagedFile {
                path: path.to_path_buf(),
                len,
                sha256: source_hash.clone(),
            },
            staging: Some(path),
            checked: CheckedImage {
                ext: meta.ext,
                mime: meta.mime,
                width: meta.width,
                height: meta.height,
                duration_ms: meta.duration_ms,
                taken_at: meta.taken_at,
                hash: source_hash.clone(),
                source_hash,
                metadata: None,
                media_kind: "video",
                poster,
            },
        })
    } else {
        let (bytes, checked) =
            validate_image_hashed(Bytes::from(head), strip, source_hash, false).await?;
        limits.check(false, bytes.len() as u64)?;
        Ok(ReceivedFile {
            name,
            source: PayloadSource::Memory {
                bytes,
                sha256: checked.hash.clone(),
            },
            staging: None,
            checked,
        })
    }
}
async fn upload_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(options): Query<UploadOptions>,
    mut multipart: Multipart,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let caller = tokens::authenticate_with_scope(&headers, &state, &[IMAGES_UPLOAD]).await?;
    let user = caller.user;
    let token = caller.token.as_ref();
    let scene = options
        .scene
        .as_deref()
        .map(check_scene)
        .transpose()?
        .unwrap_or_else(|| token.map_or("both", |t| t.default_scene.as_str()))
        .to_owned();
    let default_album = token.and_then(|t| t.default_album_id);
    let token_storage = token.and_then(|t| t.default_storage_id);
    let default_public = token.is_none_or(|t| t.default_public);
    if options.expected_user_id.is_some_and(|id| id != user.id) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "账号已切换，请重新打开工作台".into(),
        ));
    }
    ai::can_create(&user)?;
    rate(
        &state,
        format!("upload:{}", user.id),
        token.map_or(60, tokens::Token::upload_rate),
        60,
    )
    .await?;
    let gate = state.user_upload(user.id).await;
    let inflight_guard = gate.inflight.clone().read_owned().await;
    let limits = UploadLimits::load(&state).await?;
    let (mut file, mut poster) = (None, None);
    while let Some(mut field) = multipart_read(multipart.next_field()).await? {
        match field.name() {
            Some("file") => {
                if file.is_some() {
                    return Err(bad("每次请求只接受一个文件"));
                }
                file = Some(receive_file(&state, field, &limits, options.strip_metadata).await?);
            }
            Some("poster") => {
                if poster.is_some() {
                    return Err(bad("每次请求只接受一张海报"));
                }
                let mut data = Vec::new();
                while let Some(chunk) = multipart_read(field.chunk()).await? {
                    if data.len() + chunk.len() > 2 * MIB as usize {
                        return Err(bad("海报大小不能超过 2 MiB"));
                    }
                    data.extend_from_slice(&chunk);
                }
                poster = Some(
                    tokio::task::spawn_blocking(move || thumbnails::render(&data, None))
                        .await
                        .map_err(internal)??,
                );
            }
            _ => while multipart_read(field.chunk()).await?.is_some() {},
        }
    }
    let ReceivedFile {
        name: original_name,
        source,
        mut checked,
        staging,
    } = file.ok_or_else(|| bad("缺少上传文件"))?;
    if checked.media_kind == "video" {
        if let Some(poster) = poster {
            checked.poster = poster;
        }
    }
    let commit_guard = gate.commit.clone().lock_owned().await;
    // Older images acquire their digest lazily; duplicate uploads retain the original visibility and album.
    let candidates: Vec<ImageRow> = sqlx::query_as(
        "SELECT * FROM images WHERE user_id=$1 AND size_bytes=$2 AND deleted_at IS NULL AND trashed_at IS NULL AND (content_hash=$3 OR (content_hash IS NULL AND media_kind='image')) ORDER BY created_at,id",
    )
    .bind(user.id)
    .bind(source.len() as i64)
    .bind(&checked.hash)
    .fetch_all(&state.pool)
    .await
    .map_err(internal)?;
    for existing in candidates {
        if storage::stat_image(&state, &existing)
            .await?
            .is_some_and(|s| s.size == source.len())
        {
            let existing_hash = match &existing.content_hash {
                Some(h) => h.clone(),
                None => storage::hash(&storage::read_image_bounded(&state, &existing).await?),
            };
            // A content match can carry one distinct original hash while both remain searchable.
            let source_alias = (existing_hash == checked.hash
                && checked.source_hash != checked.hash)
                .then_some(&checked.source_hash);
            let current: Option<ImageRow> = sqlx::query_as(
                "UPDATE images SET content_hash=$1,source_hash=COALESCE($3,source_hash,$1)
                 WHERE id=$2 AND deleted_at IS NULL AND trashed_at IS NULL AND content_hash IS NOT DISTINCT FROM $4
                   AND ($3::text IS NULL OR source_hash IS NULL OR source_hash IN ($1,$3)) RETURNING *",
            )
            .bind(&existing_hash)
            .bind(existing.id)
            .bind(source_alias)
            .bind(&existing.content_hash)
            .fetch_optional(&state.pool)
            .await
            .map_err(internal)?;
            if let Some(mut existing) = current.filter(|_| existing_hash == checked.hash) {
                existing.album_ids = load_album_ids(&state.pool, user.id, existing.id).await?;
                let mut result = image_dto(existing, &state);
                result["duplicate"] = serde_json::json!(true);
                return Ok((StatusCode::OK, Json(result)));
            }
        }
    }
    // Finish the accepted write and hold its reconciliation lock even if the HTTP client disconnects.
    tokio::spawn(async move {
        let _upload = (gate, inflight_guard, commit_guard, staging);
        let row = store_image(
            &state,
            user.id,
            original_name,
            source,
            checked,
            options.private.map_or(default_public, |private| !private),
            options.album_id.or(default_album),
            options.storage_id.or(token_storage),
            &scene,
            Uuid::new_v4(),
            None,
            None,
            None,
        )
        .await?;
        Ok((StatusCode::CREATED, Json(image_dto(row, &state))))
    })
    .await
    .map_err(internal)?
}
async fn upload_user(db: &mut PgConnection, user_id: Uuid) -> ApiResult<User> {
    let current: User =
        sqlx::query_as("SELECT * FROM users WHERE id=$1 AND NOT disabled FOR UPDATE")
            .bind(user_id)
            .fetch_optional(db)
            .await
            .map_err(internal)?
            .ok_or_else(unauthorized)?;
    ai::can_create(&current)?;
    Ok(current)
}

#[derive(Deserialize)]
struct AdminImportQuery {
    user_id: Uuid,
    album_id: Option<Uuid>,
    is_public: Option<bool>,
    original_name: String,
    legacy_key: Option<String>,
    import_key: Option<String>,
    defer_thumbnail: Option<bool>,
}

fn import_constraint_error(error: sqlx::Error) -> ApiError {
    match error.as_database_error().and_then(|e| e.constraint()) {
        Some("images_legacy_key_active_idx" | "images_import_key_key") => {
            conflict("导入路径或导入键已被占用")
        }
        _ => internal(error),
    }
}

impl AdminImportQuery {
    async fn existing(&self, state: &AppState, hash: &str) -> ApiResult<Option<ImageRow>> {
        let query = if let Some(key) = &self.legacy_key {
            sqlx::query_as::<_, ImageRow>(
                "SELECT * FROM images WHERE legacy_key=$1 AND deleted_at IS NULL",
            )
            .bind(key)
        } else if let Some(key) = &self.import_key {
            sqlx::query_as("SELECT * FROM images WHERE import_key=$1").bind(key)
        } else {
            return Ok(None);
        };
        let Some(mut row) = query.fetch_optional(&state.pool).await.map_err(internal)? else {
            return Ok(None);
        };
        if row.deleted_at.is_some() {
            if row.user_id != self.user_id {
                return Err(conflict("导入键已属于其他用户"));
            }
            if state.storage.uploading(row.id) {
                return Err(conflict("该导入键正在写入"));
            }
            remove_file_record(state, &row).await?;
            return Ok(None);
        }
        let legacy_import =
            self.legacy_key.is_none() && row.source_hash.is_none() && row.content_hash.is_none();
        if row.user_id != self.user_id
            || !(legacy_import
                || row.source_hash.as_deref() == Some(hash)
                || row.content_hash.as_deref() == Some(hash))
        {
            return Err(conflict("导入路径或导入键已属于其他用户或不同内容"));
        }
        row.album_ids = load_album_ids(&state.pool, row.user_id, row.id).await?;
        Ok(Some(row))
    }

    async fn import(
        &self,
        state: &AppState,
        id: Uuid,
        body: Bytes,
        hash: String,
    ) -> ApiResult<(StatusCode, ImageRow)> {
        // Matching keys share a lock until publication activates the partial unique index.
        let _key_guard = if let Some(key) = self.legacy_key.as_ref().or(self.import_key.as_ref()) {
            let slot = Sha256::digest(key.as_bytes())[0] as usize % state.import_writes.len();
            Some(state.import_writes[slot].lock().await)
        } else {
            None
        };
        if let Some(row) = self.existing(state, &hash).await? {
            return Ok((StatusCode::OK, row));
        }
        let (bytes, checked) = validate_image_hashed(
            body,
            false,
            hash.clone(),
            self.defer_thumbnail.unwrap_or(true),
        )
        .await?;
        let result = store_image(
            state,
            self.user_id,
            self.original_name.chars().take(200).collect(),
            PayloadSource::Memory {
                bytes,
                sha256: checked.hash.clone(),
            },
            checked,
            self.is_public.unwrap_or(false),
            self.album_id,
            None,
            "both",
            id,
            self.import_key.clone(),
            self.legacy_key.clone(),
            None,
        )
        .await;
        match result {
            Ok(row) => Ok((StatusCode::CREATED, row)),
            Err(error) if error.0 == StatusCode::CONFLICT => self
                .existing(state, &hash)
                .await?
                .map(|row| (StatusCode::OK, row))
                .ok_or(error),
            Err(mut error) if error.2 == Some("quota_exceeded") => {
                error.0 = StatusCode::PAYLOAD_TOO_LARGE;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }
}

async fn admin_import_image(
    State(state): State<Arc<AppState>>,
    Query(input): Query<AdminImportQuery>,
    mut request: Request,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    use axum::extract::FromRequest;
    administrator(request.headers(), &state).await?;
    if let Some(key) = &input.legacy_key {
        account::validate_legacy_key(key).map_err(bad)?;
    }
    let active: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND NOT disabled)")
            .bind(input.user_id)
            .fetch_one(&state.pool)
            .await
            .map_err(internal)?;
    if !active {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "目标用户不存在或已禁用".into(),
        ));
    }
    let gate = state.user_upload(input.user_id).await;
    let inflight = gate.inflight.clone().read_owned().await;
    let max = UploadLimits::load(&state).await?.max_image_bytes as usize;
    DefaultBodyLimit::max(max).apply(&mut request);
    let body = Bytes::from_request(request, &()).await.map_err(|e| {
        ApiError::new(
            e.status(),
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                format!("图片超过站点单文件上限 {max} 字节")
            } else {
                e.body_text()
            },
        )
    })?;
    let hash = storage::hash(&body);
    tokio::spawn(async move {
        let _upload = (gate, inflight);
        let (status, row) = input.import(&state, Uuid::new_v4(), body, hash.clone()).await?;
        let duplicate = status == StatusCode::OK;
        Ok((status, Json(serde_json::json!({
            "status": if duplicate { "skipped_existing" } else { "imported" }, "duplicate": duplicate,
            "image": image_dto(row, &state), "sha256": hash
        }))))
    }).await.map_err(internal)?
}
async fn store_image(
    state: &AppState,
    user_id: Uuid,
    original_name: String,
    source: PayloadSource,
    checked: CheckedImage,
    is_public: bool,
    album_id: Option<Uuid>,
    storage_id: Option<Uuid>,
    scene: &str,
    id: Uuid,
    import_key: Option<String>,
    legacy_key: Option<String>,
    generation: Option<(Uuid, &str, &str)>,
) -> ApiResult<ImageRow> {
    let _topology = state.storage.topology.read().await;
    let _lease = state.storage.upload_lease(id);
    let CheckedImage {
        ext,
        mime,
        width,
        height,
        hash,
        source_hash,
        metadata,
        taken_at,
        duration_ms,
        media_kind,
        poster,
    } = checked;
    let len = source.len() as i64;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let current = upload_user(&mut tx, user_id).await?;
    let used: i64 = sqlx::query_scalar(USER_USAGE)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if len > current.quota_bytes.saturating_sub(used) {
        return Err(quota_exceeded("存储配额不足，请联系管理员"));
    }
    let storage_key = format!("{}/{id}.{ext}", Utc::now().format("%Y/%m/%d"));
    let album_storage = if let Some(album) = album_id {
        sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT default_storage_id FROM albums WHERE id=$1 AND user_id=$2 FOR KEY SHARE",
        )
        .bind(album)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(|| bad("相册不属于所选用户"))?
    } else {
        None
    };
    let location =
        storage::upload_location(&mut tx, &current, storage_id.or(album_storage)).await?;
    let target = location.id;
    location.check_quota(&mut tx, len).await?;
    let row: ImageRow = sqlx::query_as(
        "INSERT INTO images(id,user_id,original_name,storage_key,object_key,content_type,size_bytes,
            width,height,deleted_at,upload_state,is_public,storage_root,storage_id,import_key,content_hash,
            source_hash,taken_at,scene,exif_meta,media_kind,duration_ms,legacy_key)
         VALUES($1,$2,$3,$4,$4,$5,$6,$7,$8,NOW(),'uploading',$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)
         RETURNING *",
    )
    .bind(id)
    .bind(user_id)
    .bind(original_name)
    .bind(storage_key)
    .bind(mime)
    .bind(len)
    .bind(width as i32)
    .bind(height as i32)
    .bind(is_public)
    .bind(&location.path)
    .bind(target)
    .bind(import_key)
    .bind(&hash)
    .bind(source_hash)
    .bind(taken_at)
    .bind(scene)
    .bind(metadata.as_ref().and_then(|m| m.exif.as_ref()).map(sqlx::types::Json))
    .bind(media_kind)
    .bind(duration_ms)
    .bind(legacy_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(import_constraint_error)?;
    tx.commit().await.map_err(internal)?;

    let mut written = None;
    let result = async {
        let backend = location.backend(state).await?;
        let object = backend.put_new(&row.object_key, &source, mime).await?;
        let (_, object) = written.insert((backend, object));
        if !poster.is_empty() {
            thumbnails::warm_cache(state, id, poster).await?;
        }

        let mut tx = state.pool.begin().await.map_err(internal)?;
        // A long transfer can outlive an account suspension or a moderation exemption.
        let current = upload_user(&mut tx, user_id).await?;
        let config = ai::config(&mut *tx).await?;
        ai::enqueue_review(&mut tx, &current, &row, &hash, &config).await?;
        let city = if media_kind == "image" {
            let geocode = metadata.as_ref().is_some_and(|m| m.gps.is_some())
                && places::geocoder(&mut *tx).await?.enabled;
            places::write_extracted(&mut tx, user_id, id, metadata.as_ref(), geocode).await?
        } else {
            None
        };
        if let Some(album) = album_id {
            sync_image_albums(&mut tx, user_id, id, &[album]).await?;
        }
        let mut active: ImageRow = sqlx::query_as(
            "UPDATE images SET deleted_at=NULL,upload_state='ready',remote_id=$3,location_name=$2 WHERE id=$1 AND upload_state='uploading' RETURNING *",
        )
        .bind(id)
        .bind(city)
        .bind(&object.remote_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(import_constraint_error)?;
        active.album_ids = load_album_ids(&mut *tx, user_id, id).await?;
        if media_kind == "image" {
            faces::enqueue(&mut tx, user_id, id).await?;
        }
        if media_kind == "image" && config.classification_enabled {
            ai::enqueue_classifications(&mut *tx, user_id, Some(&hash)).await?;
        }
        if let Some((message, response_id, text)) = generation {
            ai::complete_generation(&mut tx, message, response_id, text, Some(id)).await?;
        }
        tx.commit().await.map_err(internal)?;
        Ok(active)
    }
    .await;
    if result.is_err() {
        // A lost COMMIT reply can mean activation succeeded. Roll back the pending row deletion
        // if disk or metadata cleanup fails so that the worker can finish it, without masking `result`.
        let cleanup: ApiResult<()> = async {
            let pending: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM images WHERE id=$1 AND upload_state='uploading')",
            )
            .bind(id)
            .fetch_one(&state.pool)
            .await
            .map_err(internal)?;
            if pending {
                if let Some((backend, object)) = written {
                    backend
                        .delete(&row.object_key, object.remote_id.as_deref())
                        .await?;
                }
                let dir = state.upload_directory.clone();
                tokio::task::spawn_blocking(move || thumbnails::remove(&dir, id))
                    .await
                    .map_err(internal)??;
                let mut tx = state.pool.begin().await.map_err(internal)?;
                sqlx::query("DELETE FROM images WHERE id=$1 AND upload_state='uploading'")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                cleanup_orphan_ai_metadata(&mut *tx, user_id, &hash).await?;
                tx.commit().await.map_err(internal)?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = cleanup {
            tracing::warn!(image_id=%id, error=%e.1, "pending image cleanup deferred");
        }
    }
    result
}
#[derive(Deserialize)]
struct ImageUpdate {
    album_ids: Option<Vec<Uuid>>,
    scene: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    taken_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    location_name: Option<Option<String>>,
    original_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    album_id: Option<Option<Uuid>>,
    is_favorite: Option<bool>,
}
fn deserialize_nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}
async fn update_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<ImageUpdate>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let name = input.original_name.as_deref().map(str::trim);
    let scene = input.scene.as_deref().map(check_scene).transpose()?;
    let location = input
        .location_name
        .as_ref()
        .and_then(|v| v.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let legacy_album = input.album_ids.is_none() && input.album_id.is_some();
    let albums = input
        .album_ids
        .or_else(|| input.album_id.map(|album| album.into_iter().collect()));
    if name.is_none()
        && albums.is_none()
        && input.is_favorite.is_none()
        && scene.is_none()
        && input.taken_at.is_none()
        && input.location_name.is_none()
    {
        return Err(bad("缺少修改内容"));
    }
    if name.is_some_and(|name| name.is_empty() || name.chars().count() > 200) {
        return Err(bad("图片名称须为 1–200 字符"));
    }
    if location.is_some_and(|s| s.chars().count() > 120) {
        return Err(bad("地点名称不能超过 120 字符"));
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, user.id).await?;
    let updated = sqlx::query(
        "UPDATE images SET original_name=COALESCE($3,original_name),
        is_favorite=COALESCE($4,is_favorite),scene=COALESCE($5,scene),
        taken_at=CASE WHEN $6 THEN $7 ELSE taken_at END,
        location_name=CASE WHEN $8 THEN $9 ELSE location_name END,
        location_manual=CASE WHEN $8 THEN ($9 IS NOT NULL) ELSE location_manual END
        WHERE id=$1 AND user_id=$2 AND deleted_at IS NULL AND trashed_at IS NULL",
    )
    .bind(id)
    .bind(user.id)
    .bind(name)
    .bind(input.is_favorite)
    .bind(scene)
    .bind(input.taken_at.is_some())
    .bind(input.taken_at.flatten())
    .bind(input.location_name.is_some())
    .bind(location)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if updated.rows_affected() == 0 {
        return Err(missing());
    }
    if let Some(ids) = albums {
        sync_image_albums(&mut tx, user.id, id, &ids)
            .await
            .map_err(|e| match e {
                ApiError(StatusCode::BAD_REQUEST, _, ..) if legacy_album => missing(),
                e => e,
            })?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Rotation {
    direction: String,
}
fn rotate_bytes(
    raw: &[u8],
    format: ImageFormat,
    clockwise: bool,
) -> ApiResult<(Vec<u8>, i32, i32)> {
    use image::{AnimationDecoder, ImageDecoder};
    let invalid = |_| bad("图片损坏或解码内存超出限制");
    let source = if format == ImageFormat::Gif {
        let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(raw)).map_err(invalid)?;
        decoder.set_limits(image_limits()).map_err(invalid)?;
        let mut frames = decoder.into_frames();
        let first = frames
            .next()
            .transpose()
            .map_err(invalid)?
            .ok_or_else(|| bad("动图缺少图像帧"))?;
        if frames.next().transpose().map_err(invalid)?.is_some() {
            return Err(bad("暂不支持旋转多帧动图"));
        }
        image::DynamicImage::ImageRgba8(first.into_buffer())
    } else {
        let animated = match format {
            ImageFormat::WebP => image::codecs::webp::WebPDecoder::new(Cursor::new(raw))
                .map_err(invalid)?
                .has_animation(),
            ImageFormat::Png => image::codecs::png::PngDecoder::new(Cursor::new(raw))
                .map_err(invalid)?
                .is_apng()
                .map_err(invalid)?,
            _ => false,
        };
        if animated {
            return Err(bad("暂不支持旋转多帧动图"));
        }
        let mut source = decode_image(raw, format).map_err(invalid)?;
        if let Some(orientation) =
            image::metadata::Orientation::from_exif(metadata::orientation(raw))
        {
            source.apply_orientation(orientation);
        }
        source
    };
    let rotated = if clockwise {
        source.rotate90()
    } else {
        source.rotate270()
    };
    let mut output = Cursor::new(Vec::new());
    rotated.write_to(&mut output, format).map_err(internal)?;
    let bytes = output.into_inner();
    Ok((bytes, rotated.width() as i32, rotated.height() as i32))
}

async fn rotate_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Rotation>,
) -> ApiResult<Json<serde_json::Value>> {
    let user = authenticate(&headers, &state).await?;
    let clockwise = match input.direction.as_str() {
        "cw" => true,
        "ccw" => false,
        _ => return Err(bad("旋转方向须为 cw 或 ccw")),
    };
    let image: ImageRow = sqlx::query_as("SELECT * FROM images WHERE user_id=$1 AND id=$2 AND deleted_at IS NULL AND trashed_at IS NULL")
        .bind(user.id).bind(id).fetch_optional(&state.pool).await.map_err(internal)?.ok_or_else(missing)?;
    if image.media_kind != "image" {
        return Err(bad("视频文件不支持旋转"));
    }
    let raw = storage::read_image_bounded(&state, &image).await?;
    let format =
        ImageFormat::from_mime_type(&image.content_type).ok_or_else(|| bad("原图格式无效"))?;
    let (bytes, width, height) =
        tokio::task::spawn_blocking(move || rotate_bytes(&raw, format, clockwise))
            .await
            .map_err(internal)??;
    UploadLimits::load(&state)
        .await?
        .check(false, bytes.len() as u64)?;
    let hash = storage::hash(&bytes);
    let len = bytes.len() as i64;
    tokio::spawn(async move {
        let _topology = state.storage.topology.read().await;
        let location = storage::by_id(&state, image.storage_id).await?;
        let backend = location.backend(&state).await?;
        let ext = image_extension(format).ok_or_else(|| bad("原图格式无效"))?;
        let folder = image.storage_key.rsplit_once('/').map_or("", |(dir, _)| dir);
        let filename = format!("{id}-r{}-{}.{ext}", &hash[..12], Uuid::new_v4().simple());
        let key = if folder.is_empty() { filename } else { format!("{folder}/{filename}") };
        let source = PayloadSource::Memory { bytes: bytes.into(), sha256: hash.clone() };
        let object = backend.put_new(&key, &source, &image.content_type).await?;

        let prepared: ApiResult<_> = async {
            let mut tx = state.pool.begin().await.map_err(internal)?;
            let quota: i64 = sqlx::query_scalar("SELECT quota_bytes FROM users WHERE id=$1 AND NOT disabled FOR UPDATE")
                .bind(user.id)
                .fetch_optional(&mut *tx)
                .await.map_err(internal)?
                .ok_or_else(unauthorized)?;
            let current: ImageRow = sqlx::query_as("SELECT * FROM images WHERE user_id=$1 AND id=$2 AND deleted_at IS NULL AND trashed_at IS NULL FOR UPDATE")
                .bind(user.id)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await.map_err(internal)?
                .ok_or_else(missing)?;
            if current.content_hash != image.content_hash || current.storage_id != image.storage_id || current.object_key != image.object_key {
                return Err(conflict("图片已更改，请刷新后重试"));
            }
            let delta = len - current.size_bytes;
            if delta > 0 {
                let used: i64 = sqlx::query_scalar(USER_USAGE)
                    .bind(user.id).fetch_one(&mut *tx).await.map_err(internal)?;
                if delta > quota.saturating_sub(used) {
                    return Err(quota_exceeded("存储配额不足，请联系管理员"));
                }
                sqlx::query("SELECT id FROM storage_locations WHERE id=$1 FOR UPDATE")
                    .bind(location.id).execute(&mut *tx).await.map_err(internal)?;
                location.check_quota(&mut tx, delta).await?;
            }
            if let Some(old) = current.content_hash.as_ref().filter(|old| **old != hash) {
                // An in-flight worker still owns the old hash. Queue its new copy for a worker.
                sqlx::query("INSERT INTO image_classifications(user_id,content_hash,category,tags,summary,status,attempts,next_attempt,error,updated_at)
                    SELECT user_id,$3,category,tags,summary,CASE WHEN status='running' THEN 'pending' ELSE status END,attempts,next_attempt,error,updated_at
                    FROM image_classifications WHERE user_id=$1 AND content_hash=$2 ON CONFLICT (user_id,content_hash) DO NOTHING")
                    .bind(user.id).bind(old).bind(&hash).execute(&mut *tx).await.map_err(internal)?;
                // The original review retains ownership of any recorded account violation.
                sqlx::query("INSERT INTO image_reviews(id,user_id,content_hash,status,reason,categories,hold_public,attempts,next_attempt,created_at)
                    SELECT gen_random_uuid(),user_id,$3,CASE WHEN status='running' THEN 'pending' ELSE status END,reason,categories,hold_public,attempts,next_attempt,created_at
                    FROM image_reviews WHERE user_id=$1 AND content_hash=$2 ON CONFLICT (user_id,content_hash) DO NOTHING")
                    .bind(user.id).bind(old).bind(&hash).execute(&mut *tx).await.map_err(internal)?;
                sqlx::query("UPDATE images i SET moderation_status=r.status,moderation_reason=r.reason,moderation_hold=r.hold_public
                    FROM image_reviews r WHERE i.id=$1 AND r.user_id=i.user_id AND r.content_hash=$2")
                    .bind(id).bind(&hash).execute(&mut *tx).await.map_err(internal)?;
            }
            let face_ids = thumbnails::face_ids(&mut *tx, &current).await?;
            faces::rotate_image(&mut tx, user.id, id, clockwise).await?;
            let mut updated: ImageRow = sqlx::query_as(
                "UPDATE images SET object_key=$2,remote_id=$3,width=$4,height=$5,size_bytes=$6,content_hash=$7 WHERE id=$1 RETURNING *",
            )
            .bind(id)
            .bind(&key)
            .bind(&object.remote_id)
            .bind(width)
            .bind(height)
            .bind(len)
            .bind(&hash)
            .fetch_one(&mut *tx)
            .await.map_err(internal)?;
            updated.album_ids = load_album_ids(&mut *tx, user.id, id).await?;
            Ok((tx, updated, face_ids))
        }.await;
        let (tx, updated, face_ids) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                backend.delete(&key, object.remote_id.as_deref()).await?;
                return Err(error);
            }
        };
        if let Err(error) = tx.commit().await {
            // A lost commit reply requires reconciliation before deleting either object.
            let actual: Option<String> = sqlx::query_scalar("SELECT object_key FROM images WHERE id=$1 FOR SHARE")
                .bind(id).fetch_optional(&state.pool).await.map_err(internal)?;
            if actual.as_deref() != Some(key.as_str()) {
                backend.delete(&key, object.remote_id.as_deref()).await?;
                return Err(internal(error));
            }
        }
        let _cache_guard = state.storage_write.lock().await;
        let dir = state.upload_directory.clone();
        match tokio::task::spawn_blocking(move || thumbnails::remove(&dir, id)).await {
            Ok(Ok(())) => (),
            Ok(Err(e)) => tracing::warn!(image_id=%id,error=%e.1,"rotated thumbnail cleanup failed"),
            Err(e) => tracing::warn!(image_id=%id,error=%e,"rotated thumbnail cleanup interrupted"),
        }
        if let Err(e) = thumbnails::remove_faces(&state.upload_directory, face_ids).await {
            tracing::warn!(image_id=%id,error=%e.1,"rotated face crop cleanup failed");
        }
        drop(_cache_guard);
        if let Err(e) = backend.delete(&image.object_key, image.remote_id.as_deref()).await {
            tracing::warn!(image_id=%id,error=?e,"previous rotated object cleanup failed");
        }
        Ok(Json(image_dto(updated, &state)))
    }).await.map_err(internal)?
}

#[derive(Deserialize)]
struct VisibilityInput {
    is_public: bool,
}
async fn update_visibility(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<VisibilityInput>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let current: User = sqlx::query_as("SELECT * FROM users WHERE id=$1 FOR UPDATE")
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if current.disabled {
        return Err(unauthorized());
    }
    if input.is_public {
        ai::can_create(&current)?;
    }
    let row: ImageRow =
        sqlx::query_as("SELECT * FROM images WHERE id=$1 AND user_id=$2 AND deleted_at IS NULL AND trashed_at IS NULL")
            .bind(id)
            .bind(user.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
    if input.is_public && ai::restricted(&row.moderation_status) {
        return Err(bad("图片被审核限制，不能公开"));
    }
    let result = sqlx::query(
        "UPDATE images SET is_public=$1 WHERE id=$2 AND user_id=$3 AND deleted_at IS NULL AND trashed_at IS NULL",
    )
    .bind(input.is_public)
    .bind(id)
    .bind(user.id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
const CLEANUP_ORPHAN_AI: &str = "WITH orphan AS (
    SELECT $1::uuid AS user_id, $2::text AS hash WHERE NOT EXISTS (
        SELECT 1 FROM images i WHERE i.user_id=$1 AND i.content_hash=$2 AND i.deleted_at IS NULL
    )
), classifications AS (
    DELETE FROM image_classifications c USING orphan o WHERE c.user_id=o.user_id AND c.content_hash=o.hash
        AND c.status IN ('pending','failed') AND (NOT $3 OR c.status='pending')
)
DELETE FROM image_reviews r USING orphan o WHERE r.user_id=o.user_id AND r.content_hash=o.hash
    AND NOT r.counted AND r.status IN ('pending','failed','review') AND (NOT $3 OR r.status='pending')";

async fn cleanup_orphan_ai_metadata<'a>(
    db: impl sqlx::PgExecutor<'a>,
    user_id: Uuid,
    hash: &str,
) -> ApiResult<()> {
    sqlx::query(CLEANUP_ORPHAN_AI)
        .bind(user_id)
        .bind(hash)
        .bind(false)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}
async fn remove_file_record(state: &AppState, row: &ImageRow) -> ApiResult<()> {
    file_jobs::remove_copies(state, row).await?;
    let backend = storage::by_id(state, row.storage_id)
        .await?
        .backend(state)
        .await?;
    backend
        .delete(&row.object_key, row.remote_id.as_deref())
        .await?;
    let _cache_guard = state.storage_write.lock().await;
    let faces = thumbnails::face_ids(&state.pool, row).await?;
    thumbnails::remove_faces(&state.upload_directory, faces).await?;
    let dir = state.upload_directory.clone();
    let id = row.id;
    tokio::task::spawn_blocking(move || thumbnails::remove(&dir, id))
        .await
        .map_err(internal)??;
    drop(_cache_guard);
    let mut tx = state.pool.begin().await.map_err(internal)?;
    sqlx::query("UPDATE file_job_items i SET source_cleaned=TRUE FROM file_jobs j
                 WHERE j.id=i.job_id AND j.kind='migration' AND i.image_id=$1 AND NOT i.source_cleaned")
        .bind(id).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query("DELETE FROM images WHERE id=$1 AND deleted_at IS NOT NULL")
        .bind(row.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if let Some(hash) = &row.content_hash {
        cleanup_orphan_ai_metadata(&mut *tx, row.user_id, hash).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(())
}
async fn delete_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    if !delete_owned_image(&state, user.id, user.is_admin, id, trash::Purge::Any).await? {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn delete_owned_image(
    state: &AppState,
    requester: Uuid,
    admin: bool,
    id: Uuid,
    scope: trash::Purge,
) -> ApiResult<bool> {
    let _topology = state.storage.topology.read().await;
    if state.storage.uploading(id) {
        return Err(conflict("文件正在上传，请稍后重试"));
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let owner: Option<Uuid> = sqlx::query_scalar(
        "SELECT u.id FROM users u JOIN images i ON i.user_id=u.id WHERE i.id=$1 AND (u.id=$2 OR $3) FOR UPDATE OF u",
    )
    .bind(id)
    .bind(requester)
    .bind(admin)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(owner) = owner else { return Ok(false) };
    let row: Option<ImageRow> = sqlx::query_as(&format!(
        "SELECT * FROM images WHERE id=$1 AND ({}) FOR UPDATE",
        scope.condition()
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(row) = row else { return Ok(false) };
    if row.deleted_at.is_none() {
        sqlx::query("UPDATE images SET deleted_at=NOW(),upload_state='deleting' WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        faces::sync_image(&mut tx, owner, id).await?;
    }
    tx.commit().await.map_err(internal)?;
    remove_file_record(state, &row).await?;
    Ok(true)
}
pub(crate) fn check_scene(scene: &str) -> ApiResult<&str> {
    match scene {
        "album" | "hosting" | "both" => Ok(scene),
        _ => Err(bad("场景类型无效")),
    }
}

const ALBUM_IDS: &str = "ARRAY(SELECT ai.album_id FROM album_items ai WHERE ai.user_id=p.user_id
    AND ai.image_id=p.id ORDER BY ai.added_at,ai.album_id)";

async fn load_album_ids<'a>(
    db: impl sqlx::PgExecutor<'a>,
    user_id: Uuid,
    image_id: Uuid,
) -> ApiResult<Vec<Uuid>> {
    sqlx::query_scalar("SELECT album_id FROM album_items WHERE user_id=$1 AND image_id=$2 ORDER BY added_at,album_id")
        .bind(user_id).bind(image_id).fetch_all(db).await.map_err(internal)
}
async fn check_albums(conn: &mut PgConnection, user: Uuid, ids: &[Uuid]) -> ApiResult<()> {
    if !ids.is_empty() {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM
            (SELECT id FROM albums WHERE user_id=$1 AND id=ANY($2) ORDER BY id FOR KEY SHARE) owned")
            .bind(user).bind(ids).fetch_one(conn).await.map_err(internal)?;
        if count != ids.len() as i64 {
            return Err(bad("相册不属于所选用户"));
        }
    }
    Ok(())
}
async fn sync_image_albums(
    conn: &mut PgConnection,
    user_id: Uuid,
    image_id: Uuid,
    album_ids: &[Uuid],
) -> ApiResult<Option<Uuid>> {
    let mut ids = Vec::new();
    for &id in album_ids {
        if !ids.contains(&id) {
            ids.push(id);
            if ids.len() > 50 {
                return Err(bad("单张图片最多归属 50 个相册"));
            }
        }
    }
    check_albums(conn, user_id, &ids).await?;
    sqlx::query(
        "DELETE FROM album_items WHERE user_id=$1 AND image_id=$2 AND NOT(album_id=ANY($3))",
    )
    .bind(user_id)
    .bind(image_id)
    .bind(&ids)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query(
        "INSERT INTO album_items(album_id,user_id,image_id,added_by,added_at)
        SELECT aid,$1,$2,$1,statement_timestamp()+pos*interval '1 microsecond'
        FROM unnest($3::uuid[]) WITH ORDINALITY AS wanted(aid,pos)
        ON CONFLICT (album_id,image_id) DO NOTHING",
    )
    .bind(user_id)
    .bind(image_id)
    .bind(&ids)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    let primary = ids.first().copied();
    sqlx::query("UPDATE images SET album_id=$3 WHERE id=$2 AND user_id=$1")
        .bind(user_id)
        .bind(image_id)
        .bind(primary)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(primary)
}
#[derive(Deserialize)]
struct BatchImages {
    taken_at: Option<DateTime<Utc>>,
    #[serde(default)]
    clear_taken_at: bool,
    shift_minutes: Option<i64>,
    prefix: Option<String>,
    scene: Option<String>,
    ids: Vec<Uuid>,
    action: String,
    album_id: Option<Uuid>,
    is_public: Option<bool>,
    is_favorite: Option<bool>,
}
async fn batch_images(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut input): Json<BatchImages>,
) -> ApiResult<Json<serde_json::Value>> {
    let caller =
        tokens::authenticate_with_scope(&headers, &state, &[IMAGES_UPLOAD, ALBUMS_READ]).await?;
    if caller.token.is_some() && input.action != "add_album" {
        return Err(tokens::insufficient_scope(
            "API 令牌仅支持 add_album 批量操作".into(),
        ));
    }
    let user = caller.user;
    input.ids.sort_unstable();
    input.ids.dedup();
    if !(1..=48).contains(&input.ids.len()) {
        return Err(bad("每次请选择 1–48 张图片"));
    }
    let processed = match input.action.as_str() {
        "taken_at" => {
            let (taken_at, shift) =
                match (input.clear_taken_at, input.taken_at, input.shift_minutes) {
                    (true, None, None) => (None, None),
                    (false, Some(time), None) => (Some(time), None),
                    (false, None, Some(minutes @ -525_600..=525_600)) => {
                        (None, Some(minutes as i32))
                    }
                    (false, None, Some(_)) => return Err(bad("时间偏移须在 ±525600 分钟内")),
                    _ => return Err(bad("请在设置时间、清除时间和偏移分钟中选择一项")),
                };
            sqlx::query(
                "UPDATE images SET taken_at=CASE WHEN $2::int IS NULL THEN $1::timestamptz
                ELSE COALESCE(taken_at,created_at)+make_interval(mins => $2) END
                WHERE user_id=$3 AND id=ANY($4) AND deleted_at IS NULL AND trashed_at IS NULL",
            )
            .bind(taken_at)
            .bind(shift)
            .bind(user.id)
            .bind(&input.ids)
            .execute(&state.pool)
            .await
            .map_err(internal)?
            .rows_affected()
        }
        "rename" => {
            let prefix = input.prefix.as_deref().unwrap_or_default().trim();
            if !(1..=120).contains(&prefix.chars().count())
                || prefix.contains(['/', '\\'])
                || prefix.chars().any(char::is_control)
            {
                return Err(bad("名称前缀须为 1–120 字符，且不能含路径分隔符或控制字符"));
            }
            let mut tx = state.pool.begin().await.map_err(internal)?;
            let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
                "SELECT id,original_name,content_type FROM images
                WHERE user_id=$1 AND id=ANY($2) AND deleted_at IS NULL AND trashed_at IS NULL
                ORDER BY COALESCE(taken_at,created_at),id FOR UPDATE",
            )
            .bind(user.id)
            .bind(&input.ids)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
            let mut ids = Vec::with_capacity(rows.len());
            let mut names = Vec::with_capacity(rows.len());
            for (index, (id, original, mime)) in rows.iter().enumerate() {
                let ext = match std::path::Path::new(original)
                    .extension()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                {
                    Some(ext) => ext,
                    None => media_extension(mime)?,
                };
                ids.push(*id);
                names.push(format!("{prefix}-{:02}.{ext}", index + 1));
            }
            let count = sqlx::query("UPDATE images i SET original_name=n.name FROM unnest($1::uuid[],$2::text[]) n(id,name) WHERE i.id=n.id")
                .bind(ids).bind(names).execute(&mut *tx).await.map_err(internal)?.rows_affected();
            tx.commit().await.map_err(internal)?;
            count
        }
        "favorite" => {
            let favorite = input.is_favorite.ok_or_else(|| bad("缺少 is_favorite"))?;
            sqlx::query("UPDATE images SET is_favorite=$1 WHERE user_id=$2 AND id=ANY($3) AND deleted_at IS NULL AND trashed_at IS NULL")
                .bind(favorite).bind(user.id).bind(&input.ids).execute(&state.pool).await.map_err(internal)?.rows_affected()
        }
        action @ ("move" | "add_album" | "remove_album") => {
            let album = input.album_id;
            if action != "move" && album.is_none() {
                return Err(bad("缺少 album_id"));
            }
            let mut tx = state.pool.begin().await.map_err(internal)?;
            lock_user(&mut tx, user.id).await?;
            let rows: Vec<(Uuid,Option<Uuid>,Vec<Uuid>)> = sqlx::query_as(&format!(
                "SELECT p.id,p.album_id,{ALBUM_IDS} FROM images p WHERE p.user_id=$1 AND p.id=ANY($2)
                 AND p.deleted_at IS NULL AND p.trashed_at IS NULL ORDER BY p.id FOR UPDATE OF p"))
                .bind(user.id).bind(&input.ids).fetch_all(&mut *tx).await.map_err(internal)?;
            if rows.is_empty() || action == "remove_album" {
                check_albums(&mut tx, user.id, album.as_slice()).await?;
            }
            let count = rows.len() as u64;
            for (id, primary, members) in rows {
                let mut ids = Vec::new();
                if action != "move" {
                    ids.extend(primary);
                    ids.extend(members.into_iter().filter(|id| Some(*id) != primary));
                }
                if action == "remove_album" {
                    ids.retain(|id| Some(*id) != album);
                } else {
                    ids.extend(album);
                }
                sync_image_albums(&mut tx, user.id, id, &ids).await?;
            }
            tx.commit().await.map_err(internal)?;
            count
        }
        "scene" => {
            let scene = check_scene(input.scene.as_deref().ok_or_else(|| bad("缺少 scene"))?)?;
            sqlx::query("UPDATE images SET scene=$1 WHERE user_id=$2 AND id=ANY($3) AND deleted_at IS NULL AND trashed_at IS NULL")
                .bind(scene).bind(user.id).bind(&input.ids).execute(&state.pool).await.map_err(internal)?.rows_affected()
        }
        "trash" => {
            let mut count = 0;
            for &id in &input.ids {
                count += u64::from(trash::set_trashed(&state, user.id, id, true).await?);
            }
            count
        }
        "visibility" => {
            let public = input.is_public.ok_or_else(|| bad("缺少 is_public"))?;
            if public {
                ai::can_create(&user)?;
            }
            sqlx::query("UPDATE images SET is_public=$1 WHERE user_id=$2 AND id=ANY($3) AND deleted_at IS NULL AND trashed_at IS NULL
                         AND (NOT $1 OR moderation_status NOT IN ('blocked','review'))")
                .bind(public).bind(user.id).bind(&input.ids).execute(&state.pool).await.map_err(internal)?.rows_affected()
        }
        "delete" => {
            let mut deleted = 0;
            for &id in &input.ids {
                deleted += u64::from(
                    delete_owned_image(&state, user.id, user.is_admin, id, trash::Purge::Any)
                        .await?,
                );
            }
            deleted
        }
        _ => return Err(bad("不支持的批量操作")),
    };
    Ok(Json(
        serde_json::json!({"processed":processed,"skipped":input.ids.len() as u64 - processed}),
    ))
}
#[derive(Serialize, sqlx::FromRow)]
struct Album {
    #[serde(skip_serializing_if = "Option::is_none")]
    cover_image_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_storage_id: Option<Uuid>,
    id: Uuid,
    name: String,
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    parent_id: Option<Uuid>,
}
#[derive(Deserialize)]
struct AlbumInput {
    #[serde(default, deserialize_with = "deserialize_nullable")]
    cover_image_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    default_storage_id: Option<Option<Uuid>>,
    name: String,
    description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    parent_id: Option<Option<Uuid>>,
}
#[derive(Serialize, sqlx::FromRow)]
struct AlbumSummary {
    #[sqlx(flatten)]
    #[serde(flatten)]
    album: Album,
    image_count: i64,
    cover_id: Option<Uuid>,
}
const COVER_VISIBLE: &str = "$2 OR i.moderation_status NOT IN ('blocked','review')";

async fn timeline_buckets(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ImageListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let user = authenticate(&headers, &state).await?;
    let offset = query.tz_offset_minutes.unwrap_or(0);
    if !(-840..=840).contains(&offset) {
        return Err(bad("时区偏移须为 -840 至 840 分钟"));
    }
    let sql = format!("SELECT jsonb_build_object('date', day, 'count', COUNT(*), 'cover_id',
                (ARRAY_AGG(i.id ORDER BY i.stamp DESC,i.id DESC) FILTER (WHERE {COVER_VISIBLE}))[1]) AS bucket
         FROM (SELECT p.id,p.moderation_status,COALESCE(p.taken_at,p.created_at) AS stamp
               {gallery} AND p.deleted_at IS NULL) i
         CROSS JOIN LATERAL (SELECT ((i.stamp AT TIME ZONE 'UTC') + make_interval(mins => $14))::date AS day) d
         GROUP BY day ORDER BY day DESC", gallery=gallery_source());
    let days = query
        .bind_gallery(&sql, Some(user.id), user.is_admin)?
        .bind(offset)
        .try_map(|row: PgRow| row.try_get::<serde_json::Value, _>("bucket"))
        .fetch_all(&state.pool)
        .await
        .map_err(internal)?;
    Ok(Json(serde_json::json!({ "days": days })))
}

async fn albums(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<AlbumSummary>>> {
    let user = tokens::authenticate_with_scope(&headers, &state, &[ALBUMS_READ])
        .await?
        .user;
    Ok(Json(
        sqlx::query_as(&format!("SELECT a.id,a.name,a.description,a.parent_id,a.default_storage_id,a.cover_image_id,COUNT(i.id) AS image_count,
            (ARRAY_AGG(i.id ORDER BY (i.id = a.cover_image_id) IS TRUE DESC,i.created_at DESC,i.id DESC) FILTER (WHERE i.id IS NOT NULL AND ({COVER_VISIBLE})))[1] AS cover_id
            FROM albums a LEFT JOIN album_items ai ON ai.album_id=a.id AND ai.user_id=a.user_id
            LEFT JOIN images i ON i.id=ai.image_id AND i.user_id=a.user_id AND i.deleted_at IS NULL AND i.trashed_at IS NULL
            WHERE a.user_id=$1 GROUP BY a.id ORDER BY a.name,a.id"))
            .bind(user.id)
            .bind(user.is_admin)
            .fetch_all(&state.pool)
            .await
            .map_err(internal)?,
    ))
}
async fn create_album(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<AlbumInput>,
) -> ApiResult<(StatusCode, Json<Album>)> {
    let user = tokens::authenticate_with_scope(&headers, &state, &[ALBUMS_CREATE])
        .await?
        .user;
    let (name, description) = album_fields(&input)?;
    let id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(internal)?;
    check_album_parent(&mut tx, user.id, id, input.parent_id).await?;
    check_album_cover(&mut tx, user.id, None, input.cover_image_id.flatten()).await?;
    storage::check_binding(&mut tx, &user, input.default_storage_id.flatten()).await?;
    let row = sqlx::query_as(
        "INSERT INTO albums(id,user_id,name,description,parent_id,default_storage_id,cover_image_id) VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING *",
    )
    .bind(id)
    .bind(user.id)
    .bind(name)
    .bind(description)
    .bind(input.parent_id.flatten()).bind(input.default_storage_id.flatten())
    .bind(input.cover_image_id.flatten())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(row)))
}
async fn update_album(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<AlbumInput>,
) -> ApiResult<Json<Album>> {
    let user = authenticate(&headers, &state).await?;
    let (name, description) = album_fields(&input)?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    check_album_parent(&mut tx, user.id, id, input.parent_id).await?;
    check_album_cover(&mut tx, user.id, Some(id), input.cover_image_id.flatten()).await?;
    storage::check_binding(&mut tx, &user, input.default_storage_id.flatten()).await?;
    let row = sqlx::query_as(
        "UPDATE albums SET name=$3,description=$4,parent_id=CASE WHEN $5 THEN $6 ELSE parent_id END,default_storage_id=CASE WHEN $7 THEN $8 ELSE default_storage_id END,
         cover_image_id=CASE WHEN $9 THEN $10 ELSE cover_image_id END
         WHERE id=$1 AND user_id=$2 RETURNING *",
    )
    .bind(id)
    .bind(user.id)
    .bind(name)
    .bind(description)
    .bind(input.parent_id.is_some())
    .bind(input.parent_id.flatten()).bind(input.default_storage_id.is_some()).bind(input.default_storage_id.flatten())
    .bind(input.cover_image_id.is_some()).bind(input.cover_image_id.flatten())
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row))
}
async fn check_album_cover(
    conn: &mut PgConnection,
    owner: Uuid,
    album: Option<Uuid>,
    cover: Option<Uuid>,
) -> ApiResult<()> {
    let Some(cover) = cover else {
        return Ok(());
    };
    sqlx::query("SELECT i.id FROM images i WHERE i.user_id=$1 AND i.id=$2 AND i.deleted_at IS NULL AND i.trashed_at IS NULL
        AND ($3::uuid IS NULL OR EXISTS(SELECT 1 FROM album_items WHERE user_id=$1 AND album_id=$3 AND image_id=$2)) FOR SHARE OF i")
        .bind(owner).bind(cover).bind(album).fetch_optional(conn).await.map_err(internal)?
        .ok_or_else(|| bad("封面图片必须属于当前相册"))?;
    Ok(())
}
async fn lock_user(conn: &mut sqlx::PgConnection, user: Uuid) -> ApiResult<()> {
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(user)
        .fetch_one(conn)
        .await
        .map_err(internal)?;
    Ok(())
}
async fn check_album_parent(
    conn: &mut sqlx::PgConnection,
    user: Uuid,
    album: Uuid,
    change: Option<Option<Uuid>>,
) -> ApiResult<()> {
    let Some(parent) = change else { return Ok(()) };
    lock_user(conn, user).await?;
    let Some(parent) = parent else { return Ok(()) };
    if parent == album {
        return Err(bad("不能将相册设为自身的子相册"));
    }
    let (ancestors, cycle, height): (i64, bool, i32) = sqlx::query_as(
        "WITH RECURSIVE chain AS (
             SELECT id,parent_id FROM albums WHERE id=$2 AND user_id=$1
             UNION ALL SELECT a.id,a.parent_id FROM albums a JOIN chain c ON a.id=c.parent_id WHERE a.user_id=$1
         ), subtree(id,depth) AS (
             SELECT $3::uuid,1
             UNION ALL SELECT a.id,s.depth+1 FROM albums a JOIN subtree s ON a.parent_id=s.id WHERE a.user_id=$1
         )
         SELECT COUNT(*),COALESCE(BOOL_OR(id=$3),FALSE),(SELECT MAX(depth) FROM subtree) FROM chain"
    ).bind(user).bind(parent).bind(album).fetch_one(conn).await.map_err(internal)?;
    if ancestors == 0 {
        return Err(bad("父相册不存在"));
    }
    if cycle {
        return Err(bad("不能将相册移入其子相册中"));
    }
    if ancestors + i64::from(height) > 5 {
        return Err(bad("相册嵌套最多支持 5 层"));
    }
    Ok(())
}
fn album_fields(input: &AlbumInput) -> ApiResult<(&str, Option<&str>)> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(bad("相册名称须为 1–100 字符"));
    }
    let description = input
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if description.is_some_and(|value| value.chars().count() > 500) {
        return Err(bad("相册描述不能超过 500 字符"));
    }
    Ok((name, description))
}
async fn delete_album(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, user.id).await?;
    let parent: Option<Uuid> =
        sqlx::query_scalar("SELECT parent_id FROM albums WHERE id=$1 AND user_id=$2 FOR UPDATE")
            .bind(id)
            .bind(user.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
    sqlx::query("UPDATE albums SET parent_id=$3 WHERE parent_id=$1 AND user_id=$2")
        .bind(id)
        .bind(user.id)
        .bind(parent)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("UPDATE images i SET album_id=(SELECT ai.album_id FROM album_items ai WHERE ai.user_id=i.user_id AND ai.image_id=i.id AND ai.album_id<>$1 ORDER BY ai.added_at,ai.album_id LIMIT 1) WHERE i.album_id=$1 AND i.user_id=$2")
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM albums WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
async fn admin_overview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    administrator(&headers, &state).await?;
    let overview = sqlx::query_scalar(
        "SELECT to_jsonb(overview) FROM (
             SELECT u.*, i.*, s.registration_open,
                    (SELECT COUNT(*) FROM image_reviews WHERE status = 'review') AS reviews_pending,
                    (SELECT COUNT(*) FROM file_jobs WHERE status IN ('queued','running')) AS jobs_active
             FROM (SELECT COUNT(*) AS users_total,
                          COUNT(*) FILTER (WHERE disabled) AS users_disabled,
                          COUNT(*) FILTER (WHERE content_ban IS NOT NULL) AS users_banned
                   FROM users) u
             CROSS JOIN (SELECT COUNT(*) FILTER (WHERE deleted_at IS NULL) AS images_total,
                                COUNT(*) FILTER (WHERE deleted_at IS NULL AND is_public) AS images_public,
                                COALESCE(SUM(size_bytes) FILTER (WHERE deleted_at IS NULL), 0)::bigint AS used_bytes
                         FROM images) i
             CROSS JOIN settings s
         ) overview",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(internal)?;
    Ok(Json(overview))
}
fn user_status_condition(status: Option<&str>) -> ApiResult<&'static str> {
    match status.map(str::trim) {
        None | Some("") => Ok("TRUE"),
        Some("active") => Ok("NOT disabled AND content_ban IS NULL"),
        Some("disabled") => Ok("disabled"),
        Some("banned") => Ok("content_ban IS NOT NULL"),
        _ => Err(bad("用户状态筛选无效")),
    }
}
async fn users(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<AdminListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    administrator(&headers, &state).await?;
    let start = offset(query.page)?;
    let q = search_pattern(query.q.as_deref(), Some(100))?;
    let status = user_status_condition(query.status.as_deref())?;
    let rows = sqlx::query(&format!(
        r"WITH filtered AS NOT MATERIALIZED (
              SELECT * FROM users WHERE ({status}) AND ($1::text IS NULL OR username ILIKE $1 ESCAPE E'\\')
          ), page AS (
              SELECT * FROM filtered ORDER BY created_at DESC, id DESC LIMIT 48 OFFSET $2
          ), usage AS (
              SELECT i.user_id, SUM(i.size_bytes)::bigint AS used_bytes
              FROM images i JOIN page p ON p.id = i.user_id WHERE i.deleted_at IS NULL GROUP BY i.user_id
          )
          SELECT p.*, c.total, COALESCE(usage.used_bytes, 0) AS used_bytes, COALESCE(tok.cnt, 0) AS api_tokens_count
          FROM (SELECT COUNT(*) AS total FROM filtered) c
          LEFT JOIN page p ON TRUE
          LEFT JOIN usage ON usage.user_id = p.id
          LEFT JOIN LATERAL (SELECT COUNT(*) AS cnt FROM api_tokens t WHERE t.user_id=p.id
                             AND (t.expires_at IS NULL OR t.expires_at>NOW())) tok ON TRUE
          ORDER BY p.created_at DESC, p.id DESC",
    ))
    .bind(q)
    .bind(start)
    .fetch_all(&state.pool)
    .await
    .map_err(internal)?;
    list_response(&rows, start, |row| {
        let user = User::from_row(row)?;
        let used: i64 = row.try_get("used_bytes")?;
        let count: i64 = row.try_get("api_tokens_count")?;
        Ok(serde_json::json!({"user":user,"used_bytes":used,"api_tokens_count":count}))
    })
}
async fn revoke_user_tokens(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    tokens::revoke_all(&state.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn create_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Credentials>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    validate_credentials(&input.username, &input.password)?;
    let hash = argon2_hash_raw(input.password, &state).await?;
    sqlx::query("INSERT INTO users(id,username,password_hash) VALUES($1,$2,$3)")
        .bind(Uuid::new_v4())
        .bind(input.username)
        .bind(hash)
        .execute(&state.pool)
        .await
        .map_err(db_error)?;
    Ok(StatusCode::CREATED)
}
#[derive(Deserialize)]
struct UserUpdate {
    quota_bytes: i64,
    disabled: bool,
    password: Option<String>,
    #[serde(default)]
    revoke_tokens: bool,
}
async fn update_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<UserUpdate>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    if !(0..=9_000_000_000_000_000).contains(&input.quota_bytes) {
        return Err(bad("配额超出允许范围"));
    }
    let hash = match input.password {
        Some(password) => Some(hash_password(password, &state).await?),
        None => None,
    };
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let user: User = sqlx::query_as("SELECT * FROM users WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    if user.is_admin && input.disabled {
        return Err(bad("不能禁用管理员账号"));
    }
    let changed = input.disabled != user.disabled || hash.is_some();
    sqlx::query("UPDATE users SET quota_bytes=$1,disabled=$2,password_hash=COALESCE($3,password_hash),security_version=security_version+$5 WHERE id=$4").bind(input.quota_bytes).bind(input.disabled).bind(&hash).bind(id).bind(i64::from(changed)).execute(&mut *tx).await.map_err(internal)?;
    if input.disabled || hash.is_some() {
        sqlx::query("DELETE FROM sessions WHERE user_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    if input.disabled || input.revoke_tokens {
        tokens::revoke_all(&mut *tx, id).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct DeleteUserQuery {
    #[serde(default)]
    purge_images: bool,
}
async fn delete_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(query): Query<DeleteUserQuery>,
) -> ApiResult<StatusCode> {
    let admin = administrator(&headers, &state).await?;
    loop {
        let mut tx = state.pool.begin().await.map_err(internal)?;
        let is_admin: bool =
            sqlx::query_scalar("SELECT is_admin FROM users WHERE id=$1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
        if is_admin {
            return Err(bad("不能删除管理员账号"));
        }
        if query.purge_images {
            let images: Vec<Uuid> =
                sqlx::query_scalar("SELECT id FROM images WHERE user_id=$1 ORDER BY id LIMIT 32")
                    .bind(id)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(internal)?;
            if !images.is_empty() {
                // Uploads acquire storage_write before locking the user. Release the user before disk I/O.
                tx.commit().await.map_err(internal)?;
                for image in images {
                    delete_owned_image(&state, admin.id, admin.is_admin, image, trash::Purge::Any)
                        .await?;
                }
                continue;
            }
        } else if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM images WHERE user_id=$1)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?
        {
            return Err(conflict(
                "该用户仍有托管图片，请先清理图片或选择连同图片一并删除",
            ));
        }
        for statement in [
            "DELETE FROM file_job_items WHERE job_id IN (SELECT id FROM file_jobs WHERE user_id=$1)",
            "DELETE FROM file_jobs WHERE user_id=$1",
            "DELETE FROM image_reviews WHERE user_id=$1",
            "DELETE FROM ai_conversations WHERE user_id=$1",
            "UPDATE albums SET parent_id=NULL WHERE user_id=$1",
            "DELETE FROM albums WHERE user_id=$1",
        ] {
            sqlx::query(statement).bind(id).execute(&mut *tx).await.map_err(internal)?;
        }
        let deleted = sqlx::query("DELETE FROM users WHERE id=$1 AND NOT is_admin")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        if deleted.rows_affected() != 1 {
            return Err(missing());
        }
        tx.commit().await.map_err(internal)?;
        return Ok(StatusCode::NO_CONTENT);
    }
}
fn image_id(key: &str) -> Option<Uuid> {
    if !key.contains('/') {
        return key.parse().ok();
    }
    let parts: Vec<_> = key.split('/').collect();
    if parts.len() != 4
        || parts[..3]
            .iter()
            .zip([4, 2, 2])
            .any(|(p, len)| p.len() != len || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let (id, ext) = parts[3].rsplit_once('.')?;
    if !matches!(ext, "mp4" | "mov" | "webm")
        && ImageFormat::from_extension(ext).and_then(image_extension) != Some(ext)
    {
        return None;
    }
    id.parse().ok()
}
fn image_etag(prefix: &str, row: &ImageRow) -> String {
    match &row.content_hash {
        Some(hash) => format!("\"{prefix}-{}-{:.12}\"", row.id, hash),
        None => format!("\"{prefix}-{}\"", row.id),
    }
}
async fn linked_image(
    state: &AppState,
    headers: &HeaderMap,
    key: &str,
) -> ApiResult<(ImageRow, String)> {
    let standard = if let Some(id) = image_id(key) {
        sqlx::query_as::<_, ImageRow>(
            "SELECT * FROM images WHERE id=$1 AND deleted_at IS NULL AND trashed_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
        .filter(|row| !key.contains('/') || row.storage_key == key)
    } else {
        None
    };
    let row = match standard {
        Some(row) => row,
        None if account::validate_legacy_key(key).is_ok() => {
            sqlx::query_as("SELECT * FROM images WHERE legacy_key=$1 AND deleted_at IS NULL AND trashed_at IS NULL")
                .bind(key).fetch_optional(&state.pool).await.map_err(internal)?.ok_or_else(missing)?
        }
        None => return Err(missing()),
    };
    ai::authorize_image(state, headers, &row).await?;
    let etag = image_etag("img", &row);
    Ok((row, etag))
}
fn media_extension(mime: &str) -> ApiResult<&'static str> {
    match mime {
        "video/mp4" => Ok("mp4"),
        "video/quicktime" => Ok("mov"),
        "video/webm" => Ok("webm"),
        _ => ImageFormat::from_mime_type(mime)
            .and_then(image_extension)
            .ok_or_else(|| bad("未知媒体类型")),
    }
}
async fn serve_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<Response> {
    let (row, etag) = linked_image(&state, &headers, &key).await?;
    let external = key.contains('/')
        && !headers.contains_key(header::AUTHORIZATION)
        && !headers.contains_key(header::COOKIE)
        && headers
            .get(header::ORIGIN)
            .is_none_or(|v| v.as_bytes() != state.origin.as_bytes())
        && row.media_kind == "image"
        && ai::access(
            &row.moderation_status,
            row.moderation_hold,
            row.is_public && row.trashed_at.is_none(),
            false,
            false,
        );
    media_response(&state, &row, &headers, etag, false, external).await
}
async fn head_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<Response> {
    let (row, etag) = linked_image(&state, &headers, &key).await?;
    media_response(&state, &row, &headers, etag, true, false).await
}
async fn media_response(
    state: &AppState,
    row: &ImageRow,
    headers: &HeaderMap,
    etag: String,
    head: bool,
    external: bool,
) -> ApiResult<Response> {
    use axum::body::Body;
    let mut response = Response::builder()
        .header(header::ETAG, &etag)
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::ACCEPT_RANGES, "bytes");
    let mut ranges = headers.get_all(header::RANGE).iter();
    let requested = ranges.next();
    if (requested.is_none() || head) && etag_matches(headers, &etag) {
        return response
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .map_err(internal);
    }
    if external && requested.is_none() {
        if let Some(url) = storage::redirect_image(state, row).await? {
            return response
                .status(StatusCode::FOUND)
                .header(header::LOCATION, url)
                .body(Body::empty())
                .map_err(internal);
        }
    }
    response = response
        .header(header::CONTENT_TYPE, &row.content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    let mut range = None;
    if head || requested.is_some() {
        let size = storage::stat_image(state, row)
            .await?
            .ok_or_else(missing)?
            .size;
        if head {
            return response
                .header(header::CONTENT_LENGTH, size)
                .body(Body::empty())
                .map_err(internal);
        }
        range = requested
            .and_then(|v| v.to_str().ok())
            .and_then(|s| storage::parse_range(s, size));
        if range.is_none() || ranges.next().is_some() {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .map_err(internal);
        }
    }
    let stream = storage::stream_image(state, row, range).await?;
    if let Some(r) = stream.range {
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!(
                "bytes {}-{}/{}",
                r.start, r.end_inclusive, stream.total_size
            ),
        );
    }
    response
        .header(header::CONTENT_LENGTH, stream.content_length)
        .body(stream.body)
        .map_err(internal)
}
fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}
async fn cached_image(
    request: &HeaderMap,
    etag: String,
    load: impl std::future::Future<Output = ApiResult<Vec<u8>>>,
) -> ApiResult<Response> {
    let cache = [
        (header::ETAG, etag.as_str()),
        (header::CACHE_CONTROL, "private, no-cache"),
    ];
    if etag_matches(request, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, cache).into_response());
    }
    let bytes = load.await?;
    Ok((
        cache,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(thumbnails::mime_of(&bytes)),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        bytes,
    )
        .into_response())
}
fn router(state: Arc<AppState>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(
            state
                .origin
                .parse::<HeaderValue>()
                .expect("validated origin"),
        )
        .allow_credentials(true)
        .allow_methods([Method::GET, Method::POST, Method::PATCH, Method::DELETE])
        .allow_headers([header::CONTENT_TYPE]);
    let origin = middleware::from_fn_with_state(state.clone(), protect_origin);
    let sensitive = Router::new()
        .route("/api/v1/tokens/me", get(tokens::me))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/device-login", post(security::device_login))
        .route(
            "/api/v1/auth/device-pair/consume",
            post(security::consume_pair),
        )
        .route("/api/v1/me/sessions", get(security::list_sessions))
        .route("/api/v1/me/sessions/{id}", delete(security::revoke_session))
        .route(
            "/api/v1/me/sessions/revoke-others",
            post(security::revoke_others),
        )
        .route("/api/v1/me/device-pair", post(security::create_pair))
        .route("/api/v1/storage-oauth/start", post(storage::oauth::start))
        .route(
            "/api/v1/storage-oauth/callback",
            get(storage::oauth::callback),
        )
        .route(
            "/api/v1/storage-oauth/session/{ticket}",
            get(storage::oauth::session),
        )
        .route("/api/v1/me/totp/start", post(security::totp_start))
        .route("/api/v1/me/totp/confirm", post(security::totp_confirm))
        .route("/api/v1/me/totp/recovery", post(security::totp_recovery))
        .route(
            "/api/v1/me/tokens",
            post(tokens::create).delete(tokens::remove_all),
        )
        .route("/api/v1/me/shares", get(shares::mine))
        .route("/api/v1/me/shares/revoke-all", post(shares::revoke_all))
        .route(
            "/api/v1/albums/{id}/shares",
            get(shares::album_list).post(shares::album_create),
        )
        .route(
            "/api/v1/albums/{id}/shares/{share_id}",
            delete(shares::album_revoke),
        )
        .route(
            "/api/v1/images/{id}/shares",
            get(shares::list).post(shares::create),
        )
        .route_layer(origin.clone())
        .route_layer(middleware::map_response(no_store));
    Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .route("/api/v1/settings", get(settings).patch(update_settings))
        .merge(security::routes())
        .merge(ai::routes())
        .merge(places::routes())
        .merge(faces::routes())
        .route("/api/v1/me/tokens", get(tokens::list))
        .route("/api/v1/me/tokens/{id}", delete(tokens::remove))
        .route(
            "/api/v1/images/{id}/shares/{share_id}",
            delete(shares::revoke),
        )
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/me", get(me))
        .route("/api/v1/me/password", post(change_password))
        .route(
            "/api/v1/images",
            get(list_images).merge(post(upload_image).layer(DefaultBodyLimit::disable())),
        )
        .route("/api/v1/images/timeline-buckets", get(timeline_buckets))
        .route("/api/v1/images/batch", post(batch_images))
        .route("/api/v1/images/{id}/rotate", post(rotate_image))
        .route("/api/v1/images/{id}/trash", post(trash::one))
        .route("/api/v1/trash", get(trash::list).delete(trash::empty))
        .route("/api/v1/trash/restore", post(trash::restore))
        .route("/api/v1/trash/purge", post(trash::purge))
        .route("/api/v1/images/download-zip", post(archive::selected))
        .route("/api/v1/albums/{id}/download-zip", get(archive::album))
        .route(
            "/api/v1/images/{id}",
            patch(update_image).delete(delete_image),
        )
        .route("/api/v1/albums", get(albums).post(create_album))
        .route("/api/v1/images/{id}/visibility", patch(update_visibility))
        .route(
            "/api/v1/albums/{id}",
            patch(update_album).delete(delete_album),
        )
        .route("/api/v1/admin/overview", get(admin_overview))
        .route("/api/v1/admin/users", get(users).post(create_user))
        .route("/api/v1/admin/users/{id}/tokens", delete(revoke_user_tokens))
        .route(
            "/api/v1/admin/users/{id}",
            patch(update_user).delete(delete_user),
        )
        .route("/i/{*key}", get(serve_image).head(head_image))
        .route(
            "/api/v1/storage-locations",
            get(storage::list).post(storage::add),
        )
        .route(
            "/api/v1/storage-locations/{id}/default",
            post(storage::select),
        )
        .route(
            "/api/v1/storage-locations/selectable",
            get(storage::selectable),
        )
        .route(
            "/api/v1/storage-locations/sftp-host-key",
            post(storage::sftp_host_key),
        )
        .route("/api/v1/storage-locations/{id}/probe", post(storage::probe))
        .route(
            "/api/v1/storage-locations/{id}",
            patch(storage::update).delete(storage::remove),
        )
        .route("/api/v1/file-jobs", get(file_jobs::list))
        .route("/api/v1/file-jobs/migrate", post(file_jobs::migrate))
        .route("/api/v1/file-jobs/{id}/retry", post(file_jobs::retry))
        .route("/api/v1/file-jobs/{id}/cleanup", post(file_jobs::cleanup))
        .route("/api/v1/file-jobs/{id}", get(file_jobs::details))
        .route("/api/v1/import-candidates", get(file_jobs::candidates))
        .route("/api/v1/import-albums/{id}", get(file_jobs::albums))
        .route("/api/v1/file-jobs/import", post(file_jobs::import))
        .route("/api/v1/admin/import-image", post(admin_import_image).layer(DefaultBodyLimit::max(210 * 1024 * 1024)))
        .route("/api/v1/images/{id}/thumbnail", get(thumbnails::serve))
        .route("/api/v1/admin/system", get(management::system))
        .route("/api/v1/admin/system/check", post(management::check))
        .route("/api/v1/admin/system/{action}", post(management::action))
        .layer(origin.clone())
        .merge(
            Router::new()
                .route("/s/{token}", get(shares::serve).head(shares::head))
                .route("/s/{token}/consume", post(shares::consume))
                .route("/s/{token}/unlock", post(shares::unlock_image))
                .route("/s/a/{token}/unlock", post(shares::unlock_album))
                .route("/s/a/{token}/items", get(shares::album_items))
                .route("/s/a/{token}/download-zip", get(shares::album_zip))
                .route(
                    "/s/a/{token}",
                    get(shares::album_serve).head(shares::album_head),
                )
                .route("/s/a/{token}/thumb/{image_id}", get(shares::album_thumb))
                .route("/s/a/{token}/file/{image_id}", get(shares::album_file))
                .route_layer(origin)
                .route_layer(middleware::map_response(shares::link_headers)),
        )
        .merge(sensitive)
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .layer(cors)
        .layer(TraceLayer::new_for_http().make_span_with(|request: &Request| {
            use tower_http::trace::{DefaultMakeSpan, MakeSpan};
            let logged = match request.uri().path() {
                "/api/v1/storage-oauth/callback" => "/api/v1/storage-oauth/callback",
                "/api/v1/auth/device-pair/consume" => "/api/v1/auth/device-pair/consume",
                p if p.starts_with("/api/v1/storage-oauth/session/") => "/api/v1/storage-oauth/session/[REDACTED]",
                _ => return DefaultMakeSpan::new().make_span(request),
            };
            tracing::debug_span!(target: "tower_http::trace::make_span", "request", method = %request.method(), uri = %logged, version = ?request.version())
        }))
        .with_state(state)
}
async fn bootstrap(state: &AppState) -> anyhow::Result<()> {
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(74190325)")
        .execute(&mut *tx)
        .await?;
    let admin: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE is_admin ORDER BY created_at LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;
    let admin = if let Some(id) = admin {
        id
    } else {
        let username = env::var("PICCOVE_ADMIN_USERNAME")
            .context("PICCOVE_ADMIN_USERNAME is required on first startup")?;
        let password = env::var("PICCOVE_ADMIN_PASSWORD")
            .context("PICCOVE_ADMIN_PASSWORD is required on first startup")?;
        validate_credentials(&username, &password).map_err(|e| anyhow::anyhow!(e.1))?;
        let hash = argon2_hash_raw(password, state)
            .await
            .map_err(|e| anyhow::anyhow!(e.1))?;
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO users(id,username,password_hash,is_admin) VALUES($1,$2,$3,TRUE)")
            .bind(id)
            .bind(username)
            .bind(hash)
            .execute(&mut *tx)
            .await?;
        id
    };
    sqlx::query("UPDATE images SET user_id=$1 WHERE user_id IS NULL")
        .bind(admin)
        .execute(&mut *tx)
        .await?;
    sqlx::query("ALTER TABLE images ALTER COLUMN user_id SET NOT NULL")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE images SET upload_state='deleting',
        deleted_at=LEAST(deleted_at, NOW() - interval '3 minutes')
        WHERE deleted_at IS NOT NULL AND upload_state IN ('uploading','deleting')",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
async fn cleanup_worker(state: Arc<AppState>, mut stopped: tokio::sync::watch::Receiver<bool>) {
    let mut after = None::<Uuid>;
    let mut first = true;
    loop {
        tokio::select! {
            _ = stopped.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(if first { 5 } else { 60 })) => {}
        }
        first = false;
        let _topology = state.storage.topology.read().await;
        let pending = sqlx::query_as::<_, ImageRow>(
            "SELECT * FROM images WHERE ((upload_state='deleting' AND deleted_at < NOW() - interval '2 minutes') OR (upload_state='uploading' AND deleted_at < NOW() - interval '30 minutes'))
             AND ($1::uuid IS NULL OR id > $1) ORDER BY id LIMIT 32"
        ).bind(after).fetch_all(&state.pool).await;
        match pending {
            Ok(rows) => {
                // Rotate through failed disks as well, so they cannot starve later records.
                after = if rows.len() == 32 {
                    rows.last().map(|r| r.id)
                } else {
                    None
                };
                for row in rows {
                    if *stopped.borrow() {
                        return;
                    }
                    if state.storage.uploading(row.id) {
                        continue;
                    }
                    let claim=sqlx::query("UPDATE images SET upload_state='deleting' WHERE id=$1 AND deleted_at IS NOT NULL AND upload_state IN ('deleting','uploading')")
                        .bind(row.id).execute(&state.pool).await;
                    match claim {
                        Ok(r) if r.rows_affected() == 0 => continue,
                        Err(e) => {
                            tracing::warn!(image_id=%row.id,error=%e,"failed to claim expired cleanup");
                            continue;
                        }
                        Ok(_) => (),
                    }
                    if let Err(e) = remove_file_record(&state, &row).await {
                        tracing::warn!(image_id=%row.id, error=%e.1, "pending image cleanup deferred");
                    }
                }
            }
            Err(e) => tracing::warn!(error=%e, "pending image query failed"),
        }
        drop(_topology);
        if let Err(e) = trash::expire(&state).await {
            tracing::warn!(error=%e.1, "expired trash query failed");
        }
    }
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "piccove_api=info,tower_http=info".into()),
        )
        .init();
    let database_url = env::var("DATABASE_URL").context("DATABASE_URL is required")?;
    let public_base_url =
        env::var("PUBLIC_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:3001".into());
    let origin = env::var("CORS_ORIGIN").unwrap_or_else(|_| "http://127.0.0.1:5173".into());
    if ![&public_base_url, &origin]
        .iter()
        .all(|v| v.starts_with("https://") || v.starts_with("http://"))
    {
        bail!("URLs must use http or https");
    }
    origin.parse::<HeaderValue>()?;
    let contact_url = env::var("CONTACT_URL").ok().filter(|s| !s.is_empty());
    if contact_url.as_ref().is_some_and(|v| !contact_scheme(v)) {
        bail!("CONTACT_URL must use https:// or mailto:");
    }
    let mut upload_dir = PathBuf::from(env::var("UPLOAD_DIR").context("UPLOAD_DIR is required")?);
    if !upload_dir.is_absolute() {
        upload_dir = env::current_dir()?.join(upload_dir);
    }
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    let registered: Option<String> =
        sqlx::query_scalar("SELECT identity FROM storage_locations WHERE path=$1")
            .bind(upload_dir.to_str().context("UTF-8 UPLOAD_DIR required")?)
            .fetch_optional(&pool)
            .await?;
    if registered.is_none() {
        tokio::fs::create_dir_all(&upload_dir).await?;
    }
    let upload_directory = storage::Directory::open(&upload_dir)?;
    let identity = upload_directory.identity()?;
    if registered
        .as_ref()
        .is_some_and(|expected| expected != &identity)
    {
        bail!("UPLOAD_DIR identity changed; restore the original mount before starting");
    }
    let storage_roots = env::var("PICCOVE_STORAGE_ROOTS")
        .map(|s| env::split_paths(&s).collect::<Vec<_>>())
        .unwrap_or_else(|_| vec![upload_dir.clone()]);
    if storage_roots.iter().any(|p| {
        !p.is_absolute()
            || p.parent().is_none()
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
    }) {
        bail!("storage roots must be bounded absolute directories");
    }
    let import_dir = env::var("PICCOVE_IMPORT_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|path| -> anyhow::Result<storage::Location> {
            let dir = storage::Directory::open(std::path::Path::new(&path))?;
            Ok(storage::Location {
                path,
                identity: dir.identity()?,
            })
        })
        .transpose()?;
    // One API process owns local storage; this also prevents startup cleanup racing an active upload.
    let lock = upload_directory
        .lock()
        .context("another PicCove process owns UPLOAD_DIR or lock is invalid")?;
    let encrypted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM storage_locations WHERE credentials_cipher IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await?;
    let master_key = storage::MasterKey::load_or_init(&upload_dir, encrypted)?;
    let staging_dir = upload_directory.staging()?;
    let security = security::Security::new(&origin)?;
    let share_secret = master_key.derive_subkey(b"piccove-share-cookie-v1");
    let state = Arc::new(AppState {
        share_secret,
        master_key: Arc::new(master_key),
        staging_dir,
        storage: storage::StorageCoordinator::default(),
        share_origin: reqwest::Url::parse(&public_base_url)?
            .origin()
            .ascii_serialization(),
        pool,
        face_models: faces::ModelStore::new(&upload_dir),
        upload_dir,
        upload_directory: Arc::new(upload_directory),
        storage_roots,
        host_data_dir: env::var_os("PICCOVE_HOST_DATA_DIR")
            .map(|s| {
                s.into_string()
                    .map_err(|_| anyhow::anyhow!("宿主机图片目录不是 UTF-8"))
            })
            .transpose()?
            .filter(|dir| !dir.is_empty()),
        import_dir,
        thumbnails: Arc::new(Semaphore::new(2)),
        thumbnail_loads: Default::default(),
        import_writes: Default::default(),
        public_base_url,
        origin,
        contact_url,
        storage_write: Mutex::new(()),
        user_uploads: Mutex::default(),
        trust_proxy: env::var("PICCOVE_TRUST_PROXY")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .user_agent("PicCove")
            .build()?,
        passwords: Arc::new(Semaphore::new(4)),
        security,
        device_pairs: Default::default(),
    });
    storage::initialize(&state).await?;
    bootstrap(&state).await?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let (stop_jobs, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(file_jobs::worker(state.clone(), stopped.clone()));
    let cleanup = tokio::spawn(cleanup_worker(state.clone(), stopped.clone()));
    ai::recover(&state).await?;
    let review_worker = tokio::spawn(ai::review_worker(state.clone(), stopped.clone()));
    let classification_worker =
        tokio::spawn(ai::classification_worker(state.clone(), stopped.clone()));
    let places_worker = tokio::spawn(places::places_worker(state.clone(), stopped.clone()));
    let faces_worker = tokio::spawn(faces::faces_worker(state.clone(), stopped.clone()));
    let generation_worker = tokio::spawn(ai::generation_worker(state.clone(), stopped));
    let listener = tokio::net::TcpListener::bind(
        env::var("LISTEN_ADDR").unwrap_or_else(|_| "127.0.0.1:3001".into()),
    )
    .await?;
    tracing::info!(address=%listener.local_addr()?,"PicCove API listening");
    let served = axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if let Err(e) = result { tracing::error!(error=%e, "SIGINT listener failed"); }
            }
            _ = terminate.recv() => {}
        }
    })
    .await;
    stop_jobs.send_replace(true);
    let (files, cleanup, reviews, classifications, places, faces, generations) = tokio::join!(
        worker,
        cleanup,
        review_worker,
        classification_worker,
        places_worker,
        faces_worker,
        generation_worker
    );
    served?;
    files??;
    cleanup?;
    reviews?;
    classifications?;
    places?;
    faces?;
    generations?;
    drop(lock);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn test_state() -> AppState {
        AppState {
            share_secret: [7; 32],
            master_key: Arc::new(storage::MasterKey::from_hex(&"01".repeat(32)).unwrap()),
            staging_dir: storage::Directory::open(&env::temp_dir()).unwrap(),
            storage: storage::StorageCoordinator::default(),
            share_origin: "https://media.example".into(),
            pool: PgPoolOptions::new()
                .connect_lazy("postgres://localhost/test")
                .unwrap(),
            upload_dir: PathBuf::new(),
            upload_directory: Arc::new(storage::Directory::open(&env::temp_dir()).unwrap()),
            face_models: faces::ModelStore::new(std::path::Path::new("uploads")),
            storage_roots: Vec::new(),
            host_data_dir: None,
            import_dir: None,
            thumbnails: Arc::new(Semaphore::new(2)),
            thumbnail_loads: Default::default(),
            import_writes: Default::default(),
            public_base_url: String::new(),
            origin: String::new(),
            contact_url: None,
            storage_write: Mutex::default(),
            user_uploads: Mutex::default(),
            trust_proxy: false,
            http: reqwest::Client::new(),
            passwords: Arc::new(Semaphore::new(4)),
            security: security::Security::new("http://127.0.0.1").unwrap(),
            device_pairs: Default::default(),
        }
    }
    #[tokio::test]
    async fn client_ip_requires_an_enabled_private_proxy_and_a_single_valid_ip() {
        let mut state = test_state();
        let mut headers = HeaderMap::new();
        let real: IpAddr = "2001:db8::5".parse().unwrap();
        headers.insert("x-real-ip", "2001:db8::5".parse().unwrap());
        for (addr, trusted) in [
            ("127.0.0.2", true),
            ("10.0.0.1", true),
            ("172.31.255.255", true),
            ("192.168.0.2", true),
            ("::1", true),
            ("fc00::1", true),
            ("fdff::1", true),
            ("172.32.0.1", false),
            ("203.0.113.7", false),
            ("fe80::1", false),
            ("2001:db8::1", false),
        ] {
            let peer = SocketAddr::new(addr.parse().unwrap(), 1234);
            for enabled in [false, true] {
                state.trust_proxy = enabled;
                assert_eq!(
                    client_ip(&headers, peer, &state),
                    if enabled && trusted { real } else { peer.ip() }
                );
            }
        }
        let peer = "127.0.0.1:1234".parse::<SocketAddr>().unwrap();
        headers.insert("x-real-ip", "192.0.2.1, 10.0.0.1".parse().unwrap());
        assert_eq!(client_ip(&headers, peer, &state), peer.ip());
        assert_eq!(client_ip(&HeaderMap::new(), peer, &state), peer.ip());
    }
    #[tokio::test]
    async fn reconciliation_waits_only_for_its_owner_and_releases_idle_keys() {
        let state = test_state();
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let gate = state.user_upload(owner).await;
        let readers: Vec<_> = (0..3).map(|_| gate.inflight.try_read().unwrap()).collect();
        let same = state.user_upload(owner).await;
        assert!(Arc::ptr_eq(&gate, &same));
        assert!(same.inflight.try_read().is_err());
        let mut waiting = Box::pin(same.inflight.clone().write_owned());
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        let committing = gate.commit.try_lock().unwrap();
        assert!(same.commit.try_lock().is_err());
        let independent = state.user_upload(other).await;
        assert!(independent.inflight.try_write().is_ok());
        drop(independent);
        drop(committing);
        assert!(same.commit.try_lock().is_ok());
        drop(readers);
        let reconcile = tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .unwrap();
        assert!(gate.inflight.try_read().is_err());
        drop(reconcile);
        drop((same, gate));
        let next = state.user_upload(other).await;
        assert!(next.inflight.try_read().is_ok());
        assert_eq!(state.user_uploads.lock().await.len(), 1);
    }
    #[test]
    fn root_album_contract_and_parent_changes() {
        use serde_json::json;
        let id = Uuid::new_v4();
        for (body, change) in [
            (json!({"name":"a"}), None),
            (json!({"name":"a","parent_id":null}), Some(None)),
            (json!({"name":"a","parent_id":id}), Some(Some(id))),
        ] {
            assert_eq!(
                serde_json::from_value::<AlbumInput>(body)
                    .unwrap()
                    .parent_id,
                change
            );
        }
        let mut summary = AlbumSummary {
            album: Album {
                cover_image_id: None,
                default_storage_id: None,
                id,
                name: "a".into(),
                description: None,
                parent_id: None,
            },
            image_count: 0,
            cover_id: None,
        };
        assert_eq!(
            serde_json::to_value(&summary).unwrap(),
            json!({
                "id":id,"name":"a","description":null,"image_count":0,"cover_id":null
            })
        );
        let parent = Uuid::new_v4();
        summary.album.parent_id = Some(parent);
        assert_eq!(
            serde_json::to_value(summary).unwrap()["parent_id"],
            json!(parent)
        );
    }
    #[test]
    fn search_escapes_literals_and_counts_trimmed_characters() {
        assert_eq!(search_pattern(None, Some(100)).unwrap(), None);
        assert_eq!(search_pattern(Some(" \t "), None).unwrap(), None);
        assert_eq!(
            search_pattern(Some(r"  A\B%_图  "), None)
                .unwrap()
                .as_deref(),
            Some(r"%A\\B\%\_图%")
        );
        for max in [100, 200] {
            let term = "图".repeat(max);
            assert!(search_pattern(Some(&format!(" {term} ")), Some(max)).is_ok());
            let longer = format!("{term}图");
            assert_eq!(
                search_pattern(Some(&longer), Some(max)).unwrap_err().1,
                "搜索词过长"
            );
            assert!(search_pattern(Some(&longer), None).is_ok());
        }
    }
    #[test]
    fn image_patch_distinguishes_omitted_null_and_uuid() {
        use serde_json::{from_value, json};
        let id = Uuid::new_v4();
        let empty: ImageUpdate = from_value(json!({})).unwrap();
        assert_eq!((empty.original_name, empty.album_id), (None, None));
        let rename: ImageUpdate = from_value(json!({"original_name":"new"})).unwrap();
        assert_eq!(
            (rename.original_name.as_deref(), rename.album_id),
            (Some("new"), None)
        );
        let clear: ImageUpdate = from_value(json!({"album_id":null})).unwrap();
        assert_eq!((clear.original_name, clear.album_id), (None, Some(None)));
        let move_only: ImageUpdate = from_value(json!({"album_id":id})).unwrap();
        assert_eq!(
            (move_only.original_name, move_only.album_id),
            (None, Some(Some(id)))
        );
        let both: ImageUpdate = from_value(json!({"original_name":"new","album_id":id})).unwrap();
        assert_eq!(
            (both.original_name.as_deref(), both.album_id),
            (Some("new"), Some(Some(id)))
        );
        let absent: ImageUpdate = from_value(json!({})).unwrap();
        assert!(
            absent.album_ids.is_none()
                && absent.taken_at.is_none()
                && absent.location_name.is_none()
        );
        let reset: ImageUpdate =
            from_value(json!({"album_ids":[],"taken_at":null,"location_name":null})).unwrap();
        assert_eq!(reset.album_ids, Some(vec![]));
        assert_eq!(
            (reset.taken_at, reset.location_name),
            (Some(None), Some(None))
        );
        let edit: ImageUpdate = from_value(json!({"album_ids":[id],"scene":"album","taken_at":"2020-01-01T00:00:00Z","location_name":"杭州"})).unwrap();
        assert_eq!(edit.album_ids, Some(vec![id]));
        assert_eq!(
            edit.scene.as_deref().map(check_scene).unwrap().unwrap(),
            "album"
        );
        assert_eq!(
            edit.taken_at,
            Some(Some("2020-01-01T00:00:00Z".parse().unwrap()))
        );
        assert_eq!(edit.location_name, Some(Some("杭州".into())));
        assert_eq!(check_scene("unknown").unwrap_err().1, "场景类型无效");
        assert!(from_value::<ImageUpdate>(json!({"album_id":"invalid"})).is_err());
    }
    #[test]
    fn rotations_preserve_format_and_reject_multiframe_gifs() {
        let img = image::RgbImage::from_fn(3, 2, |x, y| image::Rgb([(x + 3 * y) as u8 * 30, 0, 0]));
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
        ] {
            let mut src = Cursor::new(Vec::new());
            img.write_to(&mut src, format).unwrap();
            for clockwise in [true, false] {
                let (bytes, w, h) = rotate_bytes(src.get_ref(), format, clockwise).unwrap();
                assert_eq!((w, h), (2, 3));
                assert_eq!(image::guess_format(&bytes).unwrap(), format);
                if format == ImageFormat::Png {
                    let corner = image::load_from_memory(&bytes)
                        .unwrap()
                        .to_rgb8()
                        .get_pixel(0, 0)[0];
                    assert_eq!(corner, if clockwise { 90 } else { 60 });
                }
            }
        }
        let mut data = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut data);
        for _ in 0..2 {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::new(3, 2)))
                .unwrap();
        }
        drop(encoder);
        assert_eq!(
            rotate_bytes(&data, ImageFormat::Gif, true).unwrap_err().1,
            "暂不支持旋转多帧动图"
        );
    }
    #[test]
    fn rotations_reject_animated_webp_and_apng() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        // Two 1x1 frames, red then blue, in each container.
        for (format, fixture) in [
            (ImageFormat::WebP, "UklGRoQAAABXRUJQVlA4WAoAAAACAAAAAAAAAAAAQU5JTQYAAAAAAAAAAABBTk1GKAAAAAAAAAAAAAAAAAAAAGQAAAJWUDhMDwAAAC8AAAAABxD9j/4HIqL/AQBBTk1GKAAAAAAAAAAAAAAAAAAAAGQAAABWUDhMDwAAAC8AAAAABxDR//4HIqL/AQA="),
            (ImageFormat::Png, "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACGFjVEwAAAACAAAAAPONk3AAAAAaZmNUTAAAAAAAAAABAAAAAQAAAAAAAAAAAAEACgAAWn8w0AAAAA1JREFUeJxj+M/A8B8ABQAB/4mZPR0AAAAaZmNUTAAAAAEAAAABAAAAAQAAAAAAAAAAAAEACgAAwQzaBAAAABFmZEFUAAAAAnicY2Bg+P8fAAMCAf/1e6XXAAAAAElFTkSuQmCC"),
        ] {
            let bytes = STANDARD.decode(fixture).unwrap();
            assert_eq!(rotate_bytes(&bytes, format, true).unwrap_err().1, "暂不支持旋转多帧动图");
        }
    }

    #[test]
    fn stripped_reconciliation_requires_a_changed_source_hash() {
        use serde_json::json;
        for stripped in [None, Some(false), Some(true)] {
            let query: ImageListQuery = serde_json::from_value(json!({
                "content_hash": "AB".repeat(32), "stripped":stripped, "favorite":false, "sort":"size"
            })).unwrap();
            let condition = query.hash_condition().unwrap();
            match stripped {
                Some(true) => assert_eq!(
                    condition,
                    "p.source_hash = LOWER($14) AND p.content_hash <> LOWER($14)"
                ),
                Some(false) => assert_eq!(condition, "p.content_hash = LOWER($14)"),
                None => assert_eq!(
                    condition,
                    "p.content_hash = LOWER($14) OR p.source_hash = LOWER($14)"
                ),
            }
            assert_eq!(query.favorite, Some(false));
        }
        let invalid: ImageListQuery =
            serde_json::from_value(json!({"stripped":true,"content_hash":"abc"})).unwrap();
        assert!(invalid.hash_condition().is_err());
    }
    #[test]
    fn user_status_filters() {
        assert_eq!(
            user_status_condition(Some(" ")).unwrap(),
            user_status_condition(None).unwrap()
        );
        for status in ["active", "disabled", "banned"] {
            assert!(user_status_condition(Some(&format!(" {status} "))).is_ok());
        }
        assert_eq!(
            user_status_condition(Some("unknown")).unwrap_err().1,
            "用户状态筛选无效"
        );
    }
    #[test]
    fn dated_image_links_and_legacy_ids() {
        let id = Uuid::new_v4();
        assert_eq!(image_id(&id.to_string()), Some(id));
        assert_eq!(image_id(&format!("2026/10/23/{id}.png")), Some(id));
        for key in [
            format!("../10/23/{id}.png"),
            format!("2026/10/{id}.png"),
            format!("2026/10/23/{id}.html"),
            format!("2026/10/23/{id}.png/extra"),
        ] {
            assert!(image_id(&key).is_none());
        }
    }
    #[test]
    fn credentials_and_limits() {
        assert!(validate_credentials("alice", "long-password-123").is_ok());
        for name in ["ab", "a/b", " auser", "用户"] {
            assert!(validate_credentials(name, "long-password-123").is_err());
        }
        assert!(validate_password("short").is_err());
        assert!(validate_password(&"x".repeat(129)).is_err());
        assert!(offset(Some(0)).is_err());
        assert_eq!(offset(Some(2)).unwrap(), 48);
    }
    #[tokio::test]
    async fn image_decode_and_corruption() {
        assert!(validate_image(Bytes::from_static(b"not an image"), false)
            .await
            .is_err());
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 3)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let bytes = Bytes::from(bytes.into_inner());
        let (_, image) = validate_image(bytes.clone(), false).await.unwrap();
        assert_eq!(
            (image.ext, image.mime, image.width, image.height),
            ("png", "image/png", 2, 3)
        );
        assert_eq!(image.hash, storage::hash(&bytes));
        assert!(validate_image(bytes.slice(..40), false).await.is_err());
    }
    #[tokio::test]
    async fn phase2_deferred_thumbnail_checks_and_hashes_original_pixels() {
        let mut jpeg = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4, 7)
            .write_to(&mut jpeg, ImageFormat::Jpeg)
            .unwrap();
        let bytes = Bytes::from(jpeg.into_inner());
        let (_, warm) = validate_image(bytes.clone(), false).await.unwrap();
        let (original, deferred) =
            validate_image_hashed(bytes.clone(), false, warm.hash.clone(), true)
                .await
                .unwrap();
        assert_eq!(original, bytes);
        assert_eq!(
            (deferred.width, deferred.height, &deferred.hash),
            (4, 7, &warm.hash)
        );
        assert!(deferred.poster.is_empty() && !warm.poster.is_empty());
        let truncated = bytes.slice(..38);
        let err = validate_image_hashed(truncated.clone(), false, storage::hash(&truncated), true)
            .await
            .err()
            .unwrap();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("Jpeg 图片解码失败"), "{}", err.1);
    }
    #[test]
    fn cookie_parsing_and_hashing() {
        let token = "a".repeat(64);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("other=1; piccove_session={token}").parse().unwrap(),
        );
        assert_eq!(session_token(&headers).unwrap(), token);
        assert_eq!(session_credential(&headers).unwrap().1, "web");
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer psess_{token}").parse().unwrap(),
        );
        assert_eq!(
            session_credential(&headers).unwrap(),
            (token.as_str(), "device")
        );
        headers.append(header::AUTHORIZATION, "Bearer duplicate".parse().unwrap());
        assert!(session_credential(&headers).is_err());
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer psess_{}", token.to_uppercase())
                .parse()
                .unwrap(),
        );
        assert!(session_credential(&headers).is_err());
        headers.remove(header::AUTHORIZATION);
        assert_ne!(digest(&token), token);
        headers.insert(header::COOKIE, "piccove_session=bad".parse().unwrap());
        assert!(session_token(&headers).is_err());
    }
    #[tokio::test]
    async fn conditional_images_match_lists_weak_and_wildcard_without_loading() {
        let etag = "\"img-test\"";
        let mut headers = HeaderMap::new();
        for (value, matches) in [
            ("\"img-test\"", true),
            ("\"other\",  W/\"img-test\" ", true),
            ("*", true),
            ("\"thumb-test\"", false),
            ("img-test", false),
            ("W/*", false),
        ] {
            headers.insert(header::IF_NONE_MATCH, value.parse().unwrap());
            assert_eq!(etag_matches(&headers, etag), matches);
        }
        headers.append(header::IF_NONE_MATCH, "W/\"img-test\"".parse().unwrap());
        let hit = cached_image(&headers, etag.into(), async {
            panic!("unexpected file read")
        })
        .await
        .unwrap();
        assert_eq!(hit.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(hit.headers()[header::ETAG], etag);
        assert_eq!(hit.headers()[header::CACHE_CONTROL], "private, no-cache");
        let fresh = cached_image(&HeaderMap::new(), etag.into(), async { Ok(vec![1]) })
            .await
            .unwrap();
        assert_eq!(fresh.status(), StatusCode::OK);
        assert_eq!(fresh.headers()[header::ETAG], etag);
        assert_eq!(fresh.headers()[header::CACHE_CONTROL], "private, no-cache");
        assert_eq!(fresh.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(fresh.headers()[header::CONTENT_TYPE], "image/webp");
        let legacy = cached_image(&HeaderMap::new(), etag.into(), async {
            Ok(b"\x89PNG\r\n\x1a\n".to_vec())
        })
        .await
        .unwrap();
        assert_eq!(legacy.headers()[header::CONTENT_TYPE], "image/png");
    }
    #[tokio::test]
    async fn malformed_upload_bearer_cannot_use_a_session_cookie() {
        let state = test_state();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("piccove_session={}", "a".repeat(64))
                .parse()
                .unwrap(),
        );
        for value in [
            "Bearer pcv_invalid",
            "Basic abc",
            "Bearer invalid",
            "Bearer pcv_",
        ] {
            headers.insert(header::AUTHORIZATION, value.parse().unwrap());
            assert_eq!(
                tokens::bearer(&headers).is_some(),
                value.starts_with("Bearer pcv_")
            );
            let error = tokens::authenticate_with_scope(&headers, &state, &[IMAGES_UPLOAD])
                .await
                .err()
                .unwrap();
            assert_eq!(error.0, StatusCode::UNAUTHORIZED);
            assert_eq!(error.2, Some("token_invalid"));
        }
    }
    #[test]
    fn api_token_origin_exception_only_covers_supported_writes() {
        for path in [
            "/api/v1/images",
            "/api/v1/albums",
            "/api/v1/images/batch",
            "/api/v1/images/id/trash",
        ] {
            assert!(tokens::allows_write_route(&Method::POST, path));
            assert!(!tokens::allows_write_route(&Method::DELETE, path));
        }
        for path in [
            "/api/v1/me/tokens",
            "/api/v1/images/trash",
            "/api/v1/images//trash",
            "/api/v1/images/a/b/trash",
            "/api/v1/images/id/trash/",
            "/api/v1/images/id",
        ] {
            assert!(!tokens::allows_write_route(&Method::POST, path));
        }
    }
    #[test]
    fn admin_token_gallery_is_scoped_to_its_owner() {
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut query: ImageListQuery = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(
            query.gallery_owner(owner, true, true).unwrap(),
            (Some(owner), false)
        );
        query.user_id = Some(owner);
        assert_eq!(
            query.gallery_owner(owner, true, true).unwrap(),
            (Some(owner), false)
        );
        query.user_id = Some(other);
        assert_eq!(
            query.gallery_owner(owner, true, true).unwrap_err().0,
            StatusCode::FORBIDDEN
        );
        query.all = Some(true);
        query.user_id = None;
        assert_eq!(
            query.gallery_owner(owner, true, true).unwrap_err().0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            query.gallery_owner(owner, true, false).unwrap(),
            (None, true)
        );
        query.expected_user_id = Some(other);
        assert_eq!(
            query.gallery_owner(owner, true, true).unwrap_err().0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            query.gallery_owner(owner, false, false).unwrap_err().0,
            StatusCode::CONFLICT
        );
    }
    #[tokio::test]
    async fn api_errors_preserve_message_and_serialize_optional_code_and_retry() {
        for (error, body, retry) in [
            (
                bad("原有错误"),
                serde_json::json!({"error":"原有错误"}),
                None,
            ),
            (
                quota_exceeded("配额不足"),
                serde_json::json!({"error":"配额不足","code":"quota_exceeded"}),
                None,
            ),
            (
                rate_limited(17, "请稍后重试"),
                serde_json::json!({"error":"请稍后重试","code":"rate_limited"}),
                Some("17"),
            ),
        ] {
            let response = error.into_response();
            assert_eq!(
                response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .map(|v| v.to_str().unwrap()),
                retry
            );
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                body
            );
        }
    }

    #[sqlx::test]
    async fn token_self_check_expiration_touch_window_and_admin_scope(pool: PgPool) {
        use serde_json::json;
        let mut state = test_state();
        state.pool = pool.clone();
        let state = Arc::new(state);
        let owner = Uuid::new_v4();
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO users(id,username,password_hash,is_admin) VALUES($1,'owner','fixture',true)")
            .bind(owner).execute(&pool).await.unwrap();
        let (raw, _, hash) = account::generate_api_token().unwrap();
        sqlx::query("INSERT INTO api_tokens(id,user_id,name,token_hash) VALUES($1,$2,'旧令牌',$3)")
            .bind(id)
            .bind(owner)
            .bind(hash)
            .execute(&pool)
            .await
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {raw}").parse().unwrap(),
        );
        let inspect = || tokens::me(State(state.clone()), headers.clone());
        let Json(first) = inspect().await.unwrap();
        let token = &first["token"];
        assert_eq!(
            token,
            &json!({
                "id":id, "name":"旧令牌", "token_prefix":null, "scopes":[IMAGES_UPLOAD],
                "default_album_id":null, "default_album_name":null, "default_storage_id":null,
                "default_public":true, "default_scene":"hosting", "rate_limit_per_min":300,
                "expires_at":null, "last_used_at":null, "created_at":token["created_at"]
            })
        );
        assert!(token["created_at"].is_string());
        assert!(inspect().await.unwrap().0["token"]["last_used_at"].is_null());
        assert_eq!(first["account"]["id"], json!(owner));
        assert_eq!(first["site"]["moderation_before_publish_active"], false);

        let list = |query| {
            list_images(
                State(state.clone()),
                headers.clone(),
                Query(serde_json::from_value(query).unwrap()),
            )
        };
        let denied = list(json!({})).await.unwrap_err();
        assert_eq!(
            (denied.0, denied.2),
            (StatusCode::FORBIDDEN, Some("insufficient_scope"))
        );
        sqlx::query("UPDATE api_tokens SET scopes=$2,rate_limit_per_min=12 WHERE id=$1")
            .bind(id)
            .bind(&account::TOKEN_SCOPES[..])
            .execute(&pool)
            .await
            .unwrap();
        for q in [json!({}), json!({"user_id":owner})] {
            assert_eq!(list(q).await.unwrap().0["items"], json!([]));
        }
        let Json(reused) = inspect().await.unwrap();
        assert!(reused["token"]["last_used_at"].is_string());
        assert_eq!(reused["token"]["rate_limit_per_min"], 12);
        for q in [json!({"all":true}), json!({"user_id":Uuid::new_v4()})] {
            assert_eq!(list(q).await.unwrap_err().0, StatusCode::FORBIDDEN);
        }
        assert_eq!(
            inspect().await.unwrap().0["token"]["last_used_at"],
            reused["token"]["last_used_at"]
        );
        sqlx::query("UPDATE api_tokens SET expires_at=NOW(),last_used_at=NULL WHERE id=$1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(inspect().await.unwrap_err().2, Some("token_expired"));
        assert_eq!(list(json!({})).await.unwrap_err().2, Some("token_expired"));
        assert!(sqlx::query_scalar::<_, bool>(
            "SELECT last_used_at IS NULL FROM api_tokens WHERE id=$1"
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap());
        tokens::revoke_all(&pool, owner).await.unwrap();
        assert_eq!(inspect().await.unwrap_err().2, Some("token_invalid"));
    }
    #[tokio::test]
    async fn origin_and_sensitive_response_headers_apply_at_the_http_routes() {
        use axum::{body::Body, handler::Handler, routing::any_service};
        let mut state = test_state();
        state.origin = "https://photos.example".into();
        let api = any_service(router(Arc::new(state)));
        let image = "/api/v1/images/00000000-0000-0000-0000-000000000001/shares";
        for (method, path, expected) in [
            (Method::POST, "/api/v1/me/totp/start", StatusCode::FORBIDDEN),
            (
                Method::POST,
                "/api/v1/me/totp/confirm",
                StatusCode::FORBIDDEN,
            ),
            (
                Method::POST,
                "/api/v1/me/totp/recovery",
                StatusCode::FORBIDDEN,
            ),
            (Method::POST, "/api/v1/me/tokens", StatusCode::FORBIDDEN),
            (Method::POST, image, StatusCode::FORBIDDEN),
            (Method::GET, image, StatusCode::UNAUTHORIZED),
            (Method::GET, "/api/v1/tokens/me", StatusCode::UNAUTHORIZED),
            (Method::GET, "/api/v1/me/shares", StatusCode::UNAUTHORIZED),
            (Method::GET, "/api/v1/me/sessions", StatusCode::UNAUTHORIZED),
            (
                Method::DELETE,
                "/api/v1/me/sessions/00000000-0000-0000-0000-000000000001",
                StatusCode::FORBIDDEN,
            ),
            (
                Method::POST,
                "/api/v1/me/sessions/revoke-others",
                StatusCode::FORBIDDEN,
            ),
            (
                Method::POST,
                "/api/v1/me/device-pair",
                StatusCode::FORBIDDEN,
            ),
            (
                Method::POST,
                "/api/v1/me/shares/revoke-all",
                StatusCode::FORBIDDEN,
            ),
            (
                Method::GET,
                "/api/v1/albums/00000000-0000-0000-0000-000000000001/shares",
                StatusCode::UNAUTHORIZED,
            ),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::AUTHORIZATION, "Bearer pcv_invalid")
                .body(Body::empty())
                .unwrap();
            let response = api.clone().call(req, ()).await;
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        for (method, path, status) in [
            (Method::POST, "/s/invalid/consume", StatusCode::FORBIDDEN),
            (Method::HEAD, "/s/invalid", StatusCode::NOT_FOUND),
            (Method::GET, "/s/invalid", StatusCode::NOT_FOUND),
            (Method::GET, "/s/a/invalid", StatusCode::NOT_FOUND),
            (Method::HEAD, "/s/a/invalid", StatusCode::NOT_FOUND),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let response = api.clone().call(req, ()).await;
            assert_eq!(response.status(), status);
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-store"
            );
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
            assert_eq!(response.headers()["x-robots-tag"], "noindex");
            assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
        }
        for path in [
            "/api/v1/auth/device-login",
            "/api/v1/auth/device-pair/consume",
        ] {
            for (origin, status) in [
                (None, StatusCode::UNPROCESSABLE_ENTITY),
                (
                    Some("https://photos.example"),
                    StatusCode::UNPROCESSABLE_ENTITY,
                ),
                (Some("https://other.example"), StatusCode::FORBIDDEN),
            ] {
                let mut req = Request::post(path)
                    .extension(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(
                        header::AUTHORIZATION,
                        format!("Bearer psess_{}", "a".repeat(64)),
                    );
                if let Some(origin) = origin {
                    req = req.header(header::ORIGIN, origin);
                }
                let response = api
                    .clone()
                    .call(req.body(Body::from("{}")).unwrap(), ())
                    .await;
                assert_eq!(response.status(), status);
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            }
        }
        for (key, value) in [
            (
                header::COOKIE,
                format!("piccove_session={}", "a".repeat(64)),
            ),
            (
                header::AUTHORIZATION,
                format!("Bearer psess_{}", "a".repeat(64)),
            ),
        ] {
            let req = Request::get("/api/v1/tokens/me")
                .header(key, value)
                .body(Body::empty())
                .unwrap();
            let response = api.clone().call(req, ()).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["code"],
                "token_invalid"
            );
        }
        let deletion = Request::delete("/api/v1/images/00000000-0000-0000-0000-000000000001")
            .header(header::AUTHORIZATION, "Bearer pcv_invalid")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            api.clone().call(deletion, ()).await.status(),
            StatusCode::FORBIDDEN
        );
        // A password form can run on the public image host even when the app uses another origin.
        for (path, status) in [
            ("/s/invalid/consume", StatusCode::NOT_FOUND),
            ("/api/v1/me/totp/start", StatusCode::FORBIDDEN),
        ] {
            let req = Request::post(path)
                .header(header::ORIGIN, "https://media.example")
                .body(Body::empty())
                .unwrap();
            assert_eq!(api.clone().call(req, ()).await.status(), status);
        }
        let upload = Request::post("/api/v1/images")
            .header(header::AUTHORIZATION, "Bearer pcv_invalid")
            .header(
                header::COOKIE,
                format!("piccove_session={}", "a".repeat(64)),
            )
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=test")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            api.call(upload, ()).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
}
