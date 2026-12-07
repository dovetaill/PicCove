use super::*;
use serde_json::{json, Value};

pub(super) const ACTIVE: &str =
    "s.revoked_at IS NULL AND (s.expires_at IS NULL OR s.expires_at > NOW())
    AND (s.max_views IS NULL OR s.view_count < s.max_views)";
const IMAGE_AVAILABLE: &str = "i.deleted_at IS NULL AND i.trashed_at IS NULL AND NOT u.disabled";

#[derive(FromRow)]
struct Share {
    password_hash: Option<String>,
    allow_download: bool,
    id: Uuid,
    token: String,
    expires_at: Option<DateTime<Utc>>,
    max_views: Option<i32>,
    view_count: i32,
    read_mode: String,
    created_at: DateTime<Utc>,
}
impl Share {
    fn dto(self, state: &AppState) -> Value {
        json!({"id":self.id,"has_password":self.password_hash.is_some(),"allow_download":self.allow_download,"expires_at":self.expires_at,"created_at":self.created_at,
            "max_views":self.max_views,"view_count":self.view_count,"read_mode":self.read_mode,
            "url":format!("{}/s/{}",state.public_base_url.trim_end_matches('/'), self.token)})
    }
}

fn allow_link(row: &ImageRow) -> ApiResult<()> {
    if ai::access(
        &row.moderation_status,
        row.moderation_hold,
        true,
        false,
        false,
    ) {
        Ok(())
    } else {
        Err(missing())
    }
}

#[derive(Deserialize)]
pub(super) struct Lifetime {
    password: Option<String>,
    allow_download: Option<bool>,
    ttl_hours: Option<i64>,
    ttl_seconds: Option<i64>,
    forever: Option<bool>,
    max_views: Option<i32>,
    read_mode: Option<String>,
}

impl Lifetime {
    async fn protection(&self, state: &AppState) -> ApiResult<(Option<String>, bool)> {
        let hash = match self.password.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => {
                if p.trim().is_empty() || !valid_share_password(p) {
                    return Err(bad("提取密码须为 4–32 个字符且不能全为空白"));
                }
                Some(argon2_hash_raw(p.to_owned(), state).await?)
            }
            None => None,
        };
        Ok((hash, self.allow_download.unwrap_or(true)))
    }
    fn seconds(&self) -> ApiResult<Option<i64>> {
        let seconds = match (self.ttl_seconds, self.ttl_hours) {
            (Some(s @ 60..=315_360_000), _) => Some(s),
            (Some(_), _) => return Err(bad("分享有效期须为 60–315360000 秒")),
            (None, Some(h @ 1..=720)) => Some(h * 3600),
            (None, Some(_)) => return Err(bad("分享有效期须为 1–720 小时")),
            (None, None) if self.forever == Some(true) => None,
            _ => return Err(bad("请指定分享有效期")),
        };
        if self
            .max_views
            .is_some_and(|n| !(1..=1_000_000).contains(&n))
        {
            return Err(bad("查看次数须为 1–1000000"));
        }
        Ok(seconds)
    }
    fn options(&self) -> ApiResult<(Option<i64>, &str)> {
        let seconds = self.seconds()?;
        match self.read_mode.as_deref().unwrap_or("direct") {
            mode @ ("direct" | "confirm") => Ok((seconds, mode)),
            _ => Err(bad("分享读取模式无效")),
        }
    }
}

pub(super) async fn create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Lifetime>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let user = authenticate(&headers, &state).await?;
    ai::can_create(&user)?;
    let (seconds, mode) = input.options()?;
    let (password_hash, allow_download) = input.protection(&state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let row: ImageRow = sqlx::query_as(
        "SELECT * FROM images WHERE id=$1 AND user_id=$2 AND deleted_at IS NULL AND trashed_at IS NULL FOR UPDATE",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    allow_link(&row)?;
    let count: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM image_shares s WHERE s.image_id=$1 AND {ACTIVE}"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if count >= 20 {
        return Err(bad("每张图片最多保留 20 个有效分享"));
    }
    let share: Share = sqlx::query_as(
        "INSERT INTO image_shares(id,image_id,user_id,token,expires_at,max_views,read_mode,password_hash,allow_download)
        VALUES ($1,$2,$3,$4,NOW()+make_interval(secs => $5),$6,$7,$8,$9) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(user.id)
    .bind(random_hex::<16>()?)
    .bind(seconds.map(|s| s as f64))
    .bind(input.max_views)
    .bind(mode)
    .bind(password_hash)
    .bind(allow_download)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(share.dto(&state))))
}

pub(super) async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Value>>> {
    let user = authenticate(&headers, &state).await?;
    sqlx::query("SELECT id FROM images WHERE id=$1 AND deleted_at IS NULL AND trashed_at IS NULL AND (user_id=$2 OR $3)")
        .bind(id)
        .bind(user.id)
        .bind(user.is_admin)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    let shares: Vec<Share> = sqlx::query_as(&format!("SELECT s.* FROM image_shares s WHERE s.image_id=$1 AND {ACTIVE} ORDER BY s.created_at DESC"))
        .bind(id).fetch_all(&state.pool).await.map_err(internal)?;
    Ok(Json(
        shares.into_iter().map(|share| share.dto(&state)).collect(),
    ))
}

pub(super) async fn revoke(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((image, share)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let result = sqlx::query("UPDATE image_shares s SET revoked_at=NOW() FROM images i
        WHERE s.id=$1 AND s.image_id=$2 AND i.id=s.image_id AND (i.user_id=$3 OR $4) AND s.revoked_at IS NULL")
        .bind(share).bind(image).bind(user.id).bind(user.is_admin).execute(&state.pool).await.map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(FromRow)]
struct AlbumShare {
    password_hash: Option<String>,
    allow_download: bool,
    id: Uuid,
    album_id: Uuid,
    album_name: String,
    token: String,
    expires_at: Option<DateTime<Utc>>,
    max_views: Option<i32>,
    view_count: i32,
    created_at: DateTime<Utc>,
}
impl AlbumShare {
    fn dto(self, state: &AppState) -> Value {
        json!({"id":self.id,"has_password":self.password_hash.is_some(),"allow_download":self.allow_download,"album_id":self.album_id,"album_name":self.album_name,
            "url":format!("{}/s/a/{}", state.public_base_url.trim_end_matches('/'), self.token),
            "expires_at":self.expires_at,"max_views":self.max_views,"view_count":self.view_count,
            "created_at":self.created_at})
    }
}
async fn album_shares(
    state: &AppState,
    owner: Option<Uuid>,
    album: Option<Uuid>,
) -> ApiResult<Vec<Value>> {
    let shares: Vec<AlbumShare> = sqlx::query_as(&format!(
        "SELECT s.*,a.name AS album_name FROM album_shares s JOIN albums a ON a.id=s.album_id
         WHERE ($1::uuid IS NULL OR s.user_id=$1) AND ($2::uuid IS NULL OR s.album_id=$2)
           AND {ACTIVE} ORDER BY s.created_at DESC,s.id DESC"
    ))
    .bind(owner)
    .bind(album)
    .fetch_all(&state.pool)
    .await
    .map_err(internal)?;
    Ok(shares.into_iter().map(|s| s.dto(state)).collect())
}
pub(super) async fn mine(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let rows = sqlx::query(&format!(
        "SELECT s.*,i.original_name FROM image_shares s JOIN images i ON i.id=s.image_id
         WHERE s.user_id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND {ACTIVE} ORDER BY s.created_at DESC,s.id DESC"))
        .bind(user.id).fetch_all(&state.pool).await.map_err(internal)?;
    let mut images = Vec::with_capacity(rows.len());
    for row in rows {
        let mut value = Share::from_row(&row).map_err(internal)?.dto(&state);
        let id: Uuid = row.try_get("image_id").map_err(internal)?;
        value["image_id"] = json!(id);
        value["original_name"] = row
            .try_get::<String, _>("original_name")
            .map_err(internal)?
            .into();
        value["thumbnail_url"] = thumbnail_url(&state, id).into();
        images.push(value);
    }
    let albums = album_shares(&state, Some(user.id), None).await?;
    Ok(Json(json!({"image_shares":images,"album_shares":albums})))
}
pub(super) async fn revoke_all(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let revoked: i64 = sqlx::query_scalar(
        "WITH images AS (UPDATE image_shares SET revoked_at=NOW() WHERE user_id=$1 AND revoked_at IS NULL RETURNING 1),
         albums AS (UPDATE album_shares SET revoked_at=NOW() WHERE user_id=$1 AND revoked_at IS NULL RETURNING 1)
         SELECT (SELECT COUNT(*) FROM images) + (SELECT COUNT(*) FROM albums)"
    ).bind(user.id).fetch_one(&state.pool).await.map_err(internal)?;
    Ok(Json(json!({"revoked":revoked})))
}
pub(super) async fn album_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Value>>> {
    let user = authenticate(&headers, &state).await?;
    sqlx::query("SELECT id FROM albums WHERE id=$1 AND (user_id=$2 OR $3)")
        .bind(id)
        .bind(user.id)
        .bind(user.is_admin)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok(Json(album_shares(&state, None, Some(id)).await?))
}
pub(super) async fn album_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Lifetime>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let user = authenticate(&headers, &state).await?;
    ai::can_create(&user)?;
    let seconds = input.seconds()?;
    let (password_hash, allow_download) = input.protection(&state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let name: String =
        sqlx::query_scalar("SELECT name FROM albums WHERE id=$1 AND user_id=$2 FOR UPDATE")
            .bind(id)
            .bind(user.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
    let count: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM album_shares s WHERE s.album_id=$1 AND {ACTIVE}"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if count >= 20 {
        return Err(bad("每本相册最多保留 20 个有效分享"));
    }
    let share: AlbumShare = sqlx::query_as(
        "INSERT INTO album_shares(id,album_id,user_id,token,expires_at,max_views,password_hash,allow_download)
         VALUES($1,$2,$3,$4,NOW()+make_interval(secs => $5),$6,$8,$9) RETURNING *, $7::text AS album_name")
        .bind(Uuid::new_v4()).bind(id).bind(user.id).bind(random_hex::<16>()?)
        .bind(seconds.map(|s| s as f64)).bind(input.max_views).bind(name).bind(password_hash).bind(allow_download)
        .fetch_one(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(share.dto(&state))))
}
pub(super) async fn album_revoke(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((album, share)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let result = sqlx::query("UPDATE album_shares s SET revoked_at=NOW() FROM albums a
        WHERE s.id=$1 AND s.album_id=$2 AND a.id=s.album_id AND (a.user_id=$3 OR $4) AND s.revoked_at IS NULL")
        .bind(share).bind(album).bind(user.id).bind(user.is_admin).execute(&state.pool).await.map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(FromRow)]
struct SharedImage {
    #[sqlx(flatten)]
    access: ShareAccess,
    #[sqlx(flatten)]
    image: ImageRow,
    read_mode: String,
    expires_at: Option<DateTime<Utc>>,
    remaining: Option<i32>,
}

async fn lookup(state: &AppState, token: &str, playback: bool) -> ApiResult<SharedImage> {
    let link: SharedImage = sqlx::query_as(&format!(
        "SELECT i.*,s.id AS share_id,s.password_hash,s.allow_download,s.read_mode,s.expires_at,s.max_views-s.view_count AS remaining
         FROM image_shares s JOIN images i ON i.id=s.image_id JOIN users u ON u.id=i.user_id
         WHERE s.token=$1 AND {IMAGE_AVAILABLE} AND s.revoked_at IS NULL AND (s.expires_at IS NULL OR s.expires_at>NOW())
         AND (s.max_views IS NULL OR s.view_count<s.max_views OR ($2 AND i.media_kind='video'))"
    ))
    .bind(token).bind(playback)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    allow_link(&link.image)?;
    Ok(link)
}
fn checked_token(token: &str) -> ApiResult<&str> {
    lower_hex(token, 32).then_some(token).ok_or_else(missing)
}

fn valid_share_password(password: &str) -> bool {
    (4..=32).contains(&password.chars().take(33).count())
}

fn hmac_sha256(secret: &[u8; 32], payload: &[u8]) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(payload);
    hex::encode(mac.finalize().into_bytes())
}
#[derive(FromRow)]
struct ShareAccess {
    share_id: Uuid,
    password_hash: Option<String>,
    allow_download: bool,
}
impl ShareAccess {
    fn cookie_at(
        &self,
        state: &AppState,
        kind: &str,
        token: &str,
        hash: &str,
        expires_at: i64,
    ) -> (String, String) {
        let name = format!("piccove_share_{}", &token[..16]);
        let payload = format!("{kind}:{}:{token}:{expires_at}:{hash}", self.share_id);
        let mac = hmac_sha256(&state.share_secret, payload.as_bytes());
        (name, format!("{expires_at}.{mac}"))
    }
    fn cookie(&self, state: &AppState, kind: &str, token: &str, hash: &str) -> (String, String) {
        self.cookie_at(state, kind, token, hash, Utc::now().timestamp() + 86_400)
    }
    fn unlocked(&self, state: &AppState, headers: &HeaderMap, kind: &str, token: &str) -> bool {
        let Some(hash) = &self.password_hash else {
            return true;
        };
        let name = format!("piccove_share_{}", &token[..16]);
        let now = Utc::now().timestamp();
        headers.get_all(header::COOKIE).iter().any(|v| {
            v.to_str().is_ok_and(|line| {
                line.split(';')
                    .filter_map(|part| part.trim().split_once('='))
                    .any(|(k, v)| {
                        if k != name {
                            return false;
                        }
                        let Some((exp_str, sig)) = v.split_once('.') else {
                            return false;
                        };
                        let Ok(exp) = exp_str.parse::<i64>() else {
                            return false;
                        };
                        if exp <= now {
                            return false;
                        }
                        let (_, expected) = self.cookie_at(state, kind, token, hash, exp);
                        let Some((_, expected_sig)) = expected.split_once('.') else {
                            return false;
                        };
                        sig.len() == expected_sig.len()
                            && openssl::memcmp::eq(sig.as_bytes(), expected_sig.as_bytes())
                    })
            })
        })
    }
    fn require(
        &self,
        state: &AppState,
        headers: &HeaderMap,
        kind: &str,
        token: &str,
    ) -> ApiResult<()> {
        if self.unlocked(state, headers, kind, token) {
            Ok(())
        } else {
            Err(forbidden())
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Password {
    password: String,
}
async fn unlock(
    state: &AppState,
    headers: &HeaderMap,
    peer: SocketAddr,
    kind: &str,
    token: &str,
    input: Password,
) -> ApiResult<Response> {
    checked_token(token)?;
    let ip = client_ip(headers, peer, state);
    rate(state, format!("share-unlock:{ip}:{token}"), 8, 300).await?;
    let access = if kind == "album" {
        let mut conn = state.pool.acquire().await.map_err(internal)?;
        lookup_album(&mut conn, token, ACTIVE).await?.access
    } else {
        lookup(state, token, false).await?.access
    };
    let hash = access.password_hash.as_deref().ok_or_else(missing)?;
    let incorrect = || ApiError::new(StatusCode::FORBIDDEN, "提取密码错误".into());
    if !valid_share_password(&input.password) {
        return Err(incorrect());
    }
    argon2_verify_raw(input.password, hash.to_owned(), state)
        .await
        .map_err(|e| match e {
            ApiError(StatusCode::UNAUTHORIZED, _, ..) => incorrect(),
            e => e,
        })?;
    let (name, sig) = access.cookie(state, kind, token, hash);
    let secure = if state.public_base_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!("{name}={sig}; HttpOnly; SameSite=Lax; Path=/s; Max-Age=86400{secure}");
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}
pub(super) async fn unlock_image(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Password>,
) -> ApiResult<Response> {
    unlock(&state, &headers, peer, "image", &token, input).await
}
pub(super) async fn unlock_album(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Password>,
) -> ApiResult<Response> {
    unlock(&state, &headers, peer, "album", &token, input).await
}
fn password_page() -> Response {
    ([(header::CONTENT_SECURITY_POLICY,ALBUM_CSP)],axum::response::Html(r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>解锁分享 · PicCove</title>
<style>:root{color-scheme:light dark}*{box-sizing:border-box}body{min-height:100dvh;margin:0;display:grid;place-items:center;font:1rem/1.6 system-ui;background:#172e34;color:#20383c}main{background:#faf9f4;border-radius:1rem;padding:clamp(1.5rem,5vw,3rem);width:min(90vw,26rem)}h1{font-size:1.65rem;margin:0 0 1rem}label,input,button{display:block;width:100%}input,button{font:inherit;border-radius:.45rem;padding:.65rem}input{background:white;color:#172e34;border:1px solid #879d9d;margin:.4rem 0 1rem}button{background:#245e61;color:white;border:0;cursor:pointer}p{min-height:1.5em;color:#94412f}@media (prefers-color-scheme:dark){body{background:#0d1b1e;color:#e6f0f0}main{background:#15282c;color:#e6f0f0}input{background:#0f1f22;color:#f2f7f7;border-color:#3a595d}p{color:#ff9b85}}</style></head>
<body><main><h1>解锁分享</h1><form><label for="password">提取密码</label><input type="password" id="password" autocomplete="current-password" required autofocus><button>查看分享</button><p role="status"></p></form></main>
<script>const form=document.querySelector('form'),button=form.querySelector('button'),statusText=form.querySelector('p');
form.onsubmit=async event=>{event.preventDefault();button.disabled=true;statusText.textContent='';
try{const response=await fetch(location.pathname.replace(/\/+$/,'')+'/unlock',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({password:form.querySelector('input').value})});
if(!response.ok)throw new Error((await response.json()).error);location.reload()}catch(error){statusText.textContent=error.message;button.disabled=false}};</script></body></html>"#)).into_response()
}
pub(super) async fn link_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

#[derive(Deserialize)]
pub(super) struct Playback {
    play: Option<u8>,
}
fn playback_grant(state: &AppState, headers: &HeaderMap, token: &str) -> bool {
    let name = format!("pcv_play_{}", &token[..16]);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter(|(k, _)| *k == name)
        .any(|(_, v)| {
            let Some((time, sig)) = v.split_once('.') else {
                return false;
            };
            time.parse::<i64>()
                .is_ok_and(|t| t > Utc::now().timestamp())
                && sig.len() == 64
                && openssl::memcmp::eq(
                    sig.as_bytes(),
                    hmac_sha256(
                        &state.share_secret,
                        format!("play:{token}:{time}").as_bytes(),
                    )
                    .as_bytes(),
                )
        })
}
pub(super) async fn head(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    checked_token(&token)?;
    let grant = playback_grant(&state, &headers, &token);
    let link = lookup(&state, &token, grant).await?;
    if !link.access.unlocked(&state, &headers, "image", &token)
        || !grant && (link.read_mode == "confirm" || !link.access.allow_download)
    {
        return Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], ()).into_response());
    }
    media_response(
        &state,
        &link.image,
        &headers,
        image_etag("img", &link.image),
        true,
        false,
    )
    .await
}
pub(super) async fn serve(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Playback>,
) -> ApiResult<Response> {
    checked_token(&token)?;
    let grant = (query.play == Some(1) || headers.contains_key(header::RANGE))
        && playback_grant(&state, &headers, &token);
    let link = lookup(&state, &token, grant).await?;
    if !link.access.unlocked(&state, &headers, "image", &token) {
        return Ok(password_page());
    }
    if grant && link.image.media_kind == "video" {
        return media_response(
            &state,
            &link.image,
            &headers,
            image_etag("img", &link.image),
            false,
            false,
        )
        .await;
    }
    if link.read_mode == "confirm" || !link.access.allow_download {
        let remaining = link
            .remaining
            .map_or_else(|| "不限查看次数".into(), |n| format!("剩余可查看 {n} 次"));
        let expiry = link.expires_at.map_or_else(
            || "永久有效".into(),
            |t| format!("{} 到期", t.format("%Y-%m-%d %H:%M UTC")),
        );
        let ext = media_extension(&link.image.content_type)?;
        let is_video = link.image.media_kind == "video";
        let media = if is_video { "视频" } else { "图片" };
        let original = if is_video { "原视频" } else { "原图" };
        let file_type = if is_video { "video" } else { "image" };
        let element = if is_video {
            r#"<video id="photo" controls playsinline preload="metadata" hidden></video>"#
        } else {
            r#"<img id="photo" alt="分享图片" hidden>"#
        };
        let actions = if link.access.allow_download {
            format!(
                r#"<p id="actions" hidden><a id="save" class="btn" download="shared-{file_type}.{ext}">保存{original}到本地</a></p>"#
            )
        } else {
            String::new()
        };
        return Ok(([(header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src blob:; media-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'")],
            axum::response::Html(format!(r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>受保护的私密{media}分享</title><style>
:root{{color-scheme:light dark;--bg:#f8fafc;--card:#ffffff;--border:#e2e8f0;--text:#0f172a;--muted:#64748b;--primary:#2563eb;--primary-fg:#ffffff}}
@media (prefers-color-scheme:dark){{:root{{--bg:#09090b;--card:#18181b;--border:#27272a;--text:#fafafa;--muted:#a1a1aa;--primary:#3b82f6;--primary-fg:#ffffff}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100dvh;display:grid;place-items:center;padding:1.25rem;background:var(--bg);color:var(--text);font:15px/1.6 system-ui,-apple-system,sans-serif}}
main{{width:100%;max-width:42rem;background:var(--card);border:1px solid var(--border);border-radius:1rem;padding:1.75rem;box-shadow:0 12px 32px -12px rgb(0 0 0/.12);text-align:center}}
h1{{margin:0 0 .5rem;font-size:1.25rem}}p{{margin:.4rem 0;color:var(--muted);font-size:.9rem}}
.meta{{display:inline-block;margin:.75rem 0 1.25rem;padding:.35rem .85rem;border-radius:999px;border:1px solid var(--border);font-size:.82rem;color:var(--text)}}
button,a.btn{{display:inline-flex;align-items:center;justify-content:center;font:inherit;font-weight:600;padding:.65rem 1.35rem;border-radius:.65rem;border:0;background:var(--primary);color:var(--primary-fg);text-decoration:none;cursor:pointer}}
button:disabled{{opacity:.55;cursor:not-allowed}}img,video{{display:block;max-width:100%;max-height:74dvh;margin:0 auto 1rem;border-radius:.75rem;border:1px solid var(--border)}}
[hidden]{{display:none!important}}#status{{color:#dc2626}}
</style></head><body><main><h1>受保护的私密{media}分享</h1>
<p id="hint">为防止聊天软件预览机器人误消耗次数，点击下方按钮后才会读取{original}并计入 1 次查看。</p>
<div id="info" class="meta">{remaining} · {expiry}</div>
<div><button id="view" type="button">立即查看{media}</button></div>
<p id="status" role="status"></p>
{element}
{actions}
</main><script>const view=document.getElementById('view'),statusText=document.getElementById('status');
view.onclick=async()=>{{
  view.disabled=true; statusText.textContent='';
  try {{
    const response=await fetch(window.location.pathname.replace(/\/+$/, '') + ({is_video} ? '/consume?play=1' : '/consume'), {{method:'POST'}});
    if(!response.ok) throw new Error('{media}未能打开，该分享可能已被查看销毁或已过期。');
    const url={is_video} ? location.pathname+'?play=1' : URL.createObjectURL(await response.blob());
    const photo=document.getElementById('photo'),save=document.getElementById('save');
    photo.src=url; photo.hidden=false;
    if (save) {{ save.href=url; document.getElementById('actions').hidden=false; }}
    else {{ photo.oncontextmenu=event=>event.preventDefault(); }}
    view.hidden=document.getElementById('info').hidden=document.getElementById('hint').hidden=true;
  }} catch(error) {{statusText.textContent=error.message; view.disabled=false;}}
}};</script></body></html>"#))).into_response());
    }
    deliver(&state, &token, link, &headers, false).await
}

pub(super) async fn consume(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Playback>,
) -> ApiResult<Response> {
    checked_token(&token)?;
    let link = lookup(&state, &token, false).await?;
    link.access.require(&state, &headers, "image", &token)?;
    if link.read_mode != "confirm" && link.access.allow_download {
        return Err(missing());
    }
    deliver(&state, &token, link, &headers, query.play == Some(1)).await
}

async fn deliver(
    state: &AppState,
    token: &str,
    link: SharedImage,
    headers: &HeaderMap,
    grant_only: bool,
) -> ApiResult<Response> {
    let video = link.image.media_kind == "video";
    let mut response = media_response(
        state,
        &link.image,
        headers,
        image_etag("img", &link.image),
        video && grant_only,
        false,
    )
    .await?;
    if !response.status().is_success() {
        return Ok(response);
    }
    if video && grant_only {
        response = StatusCode::NO_CONTENT.into_response();
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let updated: ImageRow = sqlx::query_as(&format!(
        "UPDATE image_shares s SET view_count=s.view_count+1
         FROM images i JOIN users u ON u.id=i.user_id
         WHERE s.token=$1 AND s.read_mode=$2 AND i.id=s.image_id AND {IMAGE_AVAILABLE} AND {ACTIVE} RETURNING i.*"
    ))
    .bind(token)
    .bind(link.read_mode)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    allow_link(&updated)?;
    tx.commit().await.map_err(internal)?;
    if video {
        let time = Utc::now().timestamp() + 3600;
        let sig = hmac_sha256(
            &state.share_secret,
            format!("play:{token}:{time}").as_bytes(),
        );
        let secure = if state.share_origin.starts_with("https://") {
            "; Secure"
        } else {
            ""
        };
        let cookie=format!("pcv_play_{}={time}.{sig}; HttpOnly; SameSite=Lax; Path=/s/{token}; Max-Age=3600{secure}",&token[..16]);
        response.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_str(&cookie).map_err(internal)?,
        );
    }
    Ok(response)
}

const ALBUM_CSP: &str = "default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";

const MEDIA_WINDOW: &str = "s.revoked_at IS NULL AND (s.expires_at IS NULL OR s.expires_at>NOW())
    AND (s.max_views IS NULL OR s.view_count<s.max_views
        OR (s.view_count=s.max_views AND s.last_viewed_at>NOW()-interval '15 minutes'))";

#[derive(FromRow)]
struct SharedAlbum {
    id: Uuid,
    name: String,
    description: Option<String>,
    expires_at: Option<DateTime<Utc>>,
    remaining: Option<i32>,
    opened: bool,
    #[sqlx(flatten)]
    access: ShareAccess,
}
async fn lookup_album(
    conn: &mut PgConnection,
    token: &str,
    validity: &str,
) -> ApiResult<SharedAlbum> {
    sqlx::query_as(&format!(
        "SELECT a.id,a.name,a.description,s.expires_at,s.max_views-s.view_count AS remaining,
        s.id AS share_id,s.password_hash,s.allow_download,s.view_count>0 AS opened
        FROM album_shares s JOIN albums a ON a.id=s.album_id JOIN users u ON u.id=a.user_id
        WHERE s.token=$1 AND NOT u.disabled AND {validity}"
    ))
    .bind(token)
    .fetch_optional(conn)
    .await
    .map_err(internal)?
    .ok_or_else(missing)
}
async fn media_album(
    conn: &mut PgConnection,
    state: &AppState,
    headers: &HeaderMap,
    token: &str,
    require_open: bool,
) -> ApiResult<SharedAlbum> {
    let album = lookup_album(conn, token, MEDIA_WINDOW).await?;
    album.access.require(state, headers, "album", token)?;
    if require_open && !album.opened {
        return Err(missing());
    }
    Ok(album)
}

pub(super) async fn album_head(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    checked_token(&token)?;
    let mut conn = state.pool.acquire().await.map_err(internal)?;
    lookup_album(&mut conn, &token, ACTIVE).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, ALBUM_CSP),
        ],
        (),
    )
        .into_response())
}
const PAGE_SIZE: usize = 120;
#[derive(FromRow)]
pub(super) struct AlbumItem {
    #[sqlx(flatten)]
    pub(super) image: ImageRow,
    added_at: DateTime<Utc>,
}
type CursorKey = (DateTime<Utc>, Uuid);
pub(super) async fn album_images(
    conn: &mut PgConnection,
    album: Uuid,
    mut before: Option<CursorKey>,
    limit: usize,
    owner: bool,
    admin: bool,
) -> ApiResult<Vec<AlbumItem>> {
    let mut items = Vec::new();
    loop {
        let (ts, id) = before.unzip();
        let rows: Vec<AlbumItem> = sqlx::query_as("SELECT i.*,ai.added_at FROM images i
            JOIN album_items ai ON ai.album_id=$1 AND ai.image_id=i.id AND ai.user_id=i.user_id
            WHERE i.deleted_at IS NULL AND i.trashed_at IS NULL AND ($2::timestamptz IS NULL OR (ai.added_at,i.id)<($2,$3))
            ORDER BY ai.added_at DESC,i.id DESC LIMIT $4")
            .bind(album).bind(ts).bind(id).bind(limit as i64).fetch_all(&mut *conn).await.map_err(internal)?;
        let exhausted = rows.len() < limit;
        for item in rows {
            let row = &item.image;
            before = Some((item.added_at, row.id));
            if ai::access(
                &row.moderation_status,
                row.moderation_hold,
                true,
                owner,
                admin,
            ) {
                items.push(item);
                if items.len() == limit {
                    return Ok(items);
                }
            }
        }
        if exhausted {
            return Ok(items);
        }
    }
}
async fn page(
    conn: &mut PgConnection,
    id: Uuid,
    before: Option<CursorKey>,
) -> ApiResult<(Vec<AlbumItem>, Option<CursorKey>)> {
    let mut items = album_images(conn, id, before, PAGE_SIZE + 1, false, false).await?;
    let next = if items.len() > PAGE_SIZE {
        items.pop();
        items.last().map(|i| (i.added_at, i.image.id))
    } else {
        None
    };
    Ok((items, next))
}

pub(super) async fn album_serve(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    checked_token(&token)?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let mut album = lookup_album(&mut tx, &token, ACTIVE).await?;
    if !album.access.unlocked(&state, &headers, "album", &token) {
        return Ok(password_page());
    }
    album.remaining = sqlx::query_scalar(&format!("UPDATE album_shares s SET view_count=view_count+1,last_viewed_at=NOW()
        FROM users u WHERE s.id=$1 AND u.id=s.user_id AND NOT u.disabled AND {ACTIVE} RETURNING s.max_views-s.view_count"))
        .bind(album.access.share_id).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
    let (items, next) = page(&mut tx, album.id, None).await?;
    tx.commit().await.map_err(internal)?;
    let items = items
        .into_iter()
        .map(|i| {
            (
                i.image.id,
                i.image.original_name,
                i.image.media_kind == "video",
                i.image.duration_ms,
            )
        })
        .collect::<Vec<_>>();
    Ok((
        [(header::CONTENT_SECURITY_POLICY, ALBUM_CSP)],
        axum::response::Html(gallery(&token, &album, &items, next)),
    )
        .into_response())
}
#[derive(Deserialize)]
pub(super) struct AlbumCursor {
    before_ts: Option<DateTime<Utc>>,
    before_id: Option<Uuid>,
}
pub(super) async fn album_items(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    Query(query): Query<AlbumCursor>,
) -> ApiResult<Json<Value>> {
    checked_token(&token)?;
    let mut conn = state.pool.acquire().await.map_err(internal)?;
    let album = media_album(&mut conn, &state, &headers, &token, true).await?;
    let before = match (query.before_ts, query.before_id) {
        (Some(ts), Some(id)) => Some((ts, id)),
        (None, None) => None,
        _ => return Err(bad("分页游标不完整")),
    };
    let (items, next) = page(&mut conn, album.id, before).await?;
    let items: Vec<_> = items.into_iter().map(|i| json!({"id":i.image.id,"name":i.image.original_name,"width":i.image.width,"height":i.image.height,"media_kind":i.image.media_kind,"duration_ms":i.image.duration_ms})).collect();
    let (ts, id) = next.unzip();
    Ok(Json(
        json!({"items":items,"has_more":next.is_some(),"next_before_ts":ts,"next_before_id":id}),
    ))
}
pub(super) async fn album_zip(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    checked_token(&token)?;
    let ip = client_ip(&headers, peer, &state);
    rate(&state, format!("share-zip:{ip}:{token}"), 10, 600).await?;
    let mut conn = state.pool.acquire().await.map_err(internal)?;
    let album = media_album(&mut conn, &state, &headers, &token, false).await?;
    if !album.access.allow_download {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "分享者已关闭下载权限".into(),
        ));
    }
    archive::album_download(state, &mut conn, album.id, &album.name, false, false).await
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn gallery(
    token: &str,
    album: &SharedAlbum,
    images: &[(Uuid, String, bool, Option<i64>)],
    next: Option<CursorKey>,
) -> String {
    use std::fmt::Write;
    let title = escape_html(&album.name);
    let description = escape_html(album.description.as_deref().unwrap_or(""));
    let mut page = format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>{title}</title><style>
:root{{color-scheme:light dark;--paper:#faf9f5;--ink:#252822;--line:#d8dbd1;--muted:#53604f}}
@media(prefers-color-scheme:dark){{:root{{--paper:#171a17;--ink:#edf1e8;--line:#394038;--muted:#b3bcad}}}}
*{{box-sizing:border-box}}body{{background:var(--paper);color:var(--ink);margin:0;font:16px/1.55 system-ui,sans-serif}}
main{{max-width:76rem;margin:auto;padding:clamp(1rem,5vw,4rem)}}header{{border-bottom:1px solid var(--line);margin-bottom:2rem}}
h1{{font:600 clamp(2rem,5vw,3.5rem)/1.12 Georgia,serif;margin:.5em 0}}h1,p,figcaption{{overflow-wrap:anywhere}}
header p{{white-space:pre-line}}small,figcaption{{color:var(--muted)}}section{{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(100%,14rem),1fr));gap:1.5rem}}
figure{{margin:0}}figure>a{{position:relative;display:block}}.duration{{position:absolute;right:.4rem;bottom:.4rem;padding:.1rem .45rem;border-radius:.3rem;color:white;background:#000b;font:600 .8rem/1.6 system-ui;font-variant-numeric:tabular-nums}}img{{width:100%;aspect-ratio:4/3;object-fit:contain;background:var(--line);border-radius:.4rem;display:block}}
figcaption{{padding:.5rem 0}}a{{color:inherit}}a:focus-visible{{outline:3px solid currentColor}}
dialog{{max-width:95vw;max-height:96dvh;border:1px solid var(--line);border-radius:.6rem;background:var(--paper);color:var(--ink)}}
dialog::backdrop{{background:#111d}}dialog :is(img,video){{width:min(85vw,75rem);height:72dvh;background:transparent}}
nav{{display:flex;align-items:center;gap:.8rem;flex-wrap:wrap}}button{{font:inherit;cursor:pointer}}[hidden]{{display:none!important}}#more{{margin-top:1.5rem}}</style></head>
<body><main><header><h1>{title}</h1><p>{description}</p>"#
    );
    if let Some(expires) = album.expires_at {
        write!(
            page,
            "<p><small>{} 到期</small></p>",
            expires.format("%Y-%m-%d %H:%M UTC")
        )
        .expect("String write");
    }
    if let Some(remaining) = album.remaining {
        write!(page, "<p><small>剩余可查看 {remaining} 次</small></p>").expect("String write");
    }
    if album.access.allow_download && !images.is_empty() {
        write!(
            page,
            r#"<p><a href="/s/a/{token}/download-zip">打包下载全部 (ZIP)</a></p>"#
        )
        .expect("String write");
    }
    page.push_str("</header><section>");
    if images.is_empty() {
        page.push_str("<p>相册内暂无可展示的图片。</p>");
    }
    for (id, name, video, duration_ms) in images {
        let name = escape_html(name);
        write!(page,r#"<figure><a href="/s/a/{token}/file/{id}" data-video="{video}"><img loading="lazy" src="/s/a/{token}/thumb/{id}" alt="{name}">"#).expect("String write");
        if *video {
            let ms = duration_ms.map(|n| n.to_string()).unwrap_or_default();
            write!(
                page,
                r#"<span class="duration" data-ms="{ms}">▶ 视频</span>"#
            )
            .expect("String write");
        }
        write!(page, "</a><figcaption>{name}").expect("String write");
        let original = if *video { "原视频" } else { "原图" };
        if album.access.allow_download {
            write!(
                page,
                r#" · <a href="/s/a/{token}/file/{id}" download="{name}">下载{original}</a>"#
            )
            .expect("String write");
        }
        page.push_str("</figcaption></figure>");
    }
    page.push_str("</section>");
    if let Some((ts, id)) = next {
        write!(page,r#"<button id="more" data-ts="{}" data-id="{id}">加载更多</button><p id="status" role="status"></p>"#, ts.to_rfc3339()).expect("String write");
    }
    page.push_str(r#"</main><dialog aria-labelledby="caption"><img id="preview" alt=""><video id="movie" controls playsinline hidden></video><p id="caption"></p><nav><button id="prev">上一张</button><button id="next">下一张</button>"#);
    if album.access.allow_download {
        page.push_str(r#"<a id="save" download>下载原图</a>"#);
    }
    page.push_str(r#"<button id="close">关闭</button></nav></dialog><script type="module">"#);
    page.push_str(include_str!("../../../admin/src/lib/duration.ts"));
    page.push_str(r#"
function badgeText(ms){return '▶ '+(formatDuration(ms) || '视频')}
for(const badge of document.querySelectorAll('.duration'))badge.textContent=badgeText(badge.dataset.ms===''?undefined:Number(badge.dataset.ms));
const grid=document.querySelector('section'),dialog=document.querySelector('dialog'),preview=document.querySelector('#preview'),movie=document.querySelector('#movie'),caption=document.querySelector('#caption'),save=document.querySelector('#save'),more=document.querySelector('#more');
const base=location.pathname.replace(/\/+$/,'');let index=0;
function show(n){const links=grid.querySelectorAll('figure>a');index=(n+links.length)%links.length;const link=links[index],name=link.querySelector('img').alt;
const video=link.dataset.video==='true';movie.pause();movie.removeAttribute('src');preview.removeAttribute('src');preview.hidden=video;movie.hidden=!video;(video?movie:preview).src=link.href;preview.alt=caption.textContent=name;if(save){save.href=link.href;save.download=name;save.textContent=video?'下载原视频':'下载原图'}if(!dialog.open)dialog.showModal()}
grid.onclick=e=>{const link=e.target.closest('figure>a');if(link){e.preventDefault();show(Array.from(grid.querySelectorAll('figure>a')).indexOf(link))}};
document.querySelector('#prev').onclick=()=>show(index-1);document.querySelector('#next').onclick=()=>show(index+1);document.querySelector('#close').onclick=()=>dialog.close();
dialog.onkeydown=e=>{if(e.target===movie)return;if(e.key==='Escape'){e.preventDefault();dialog.close()}else if(e.key==='ArrowLeft')show(index-1);else if(e.key==='ArrowRight')show(index+1)};
dialog.onclose=()=>{preview.removeAttribute('src');movie.pause();movie.removeAttribute('src');movie.load()};if(!save)document.addEventListener('contextmenu',e=>{if(e.target.tagName==='IMG')e.preventDefault()});
if(more)more.onclick=async()=>{more.disabled=true;const status=document.querySelector('#status');status.textContent='';
try{const params=new URLSearchParams({before_ts:more.dataset.ts,before_id:more.dataset.id});const r=await fetch(base+'/items?'+params);if(!r.ok)throw new Error((await r.json()).error);const page=await r.json();
for(const item of page.items){const f=document.createElement('figure'),link=document.createElement('a'),img=document.createElement('img'),label=document.createElement('figcaption');
link.href=base+'/file/'+item.id;link.dataset.video=String(item.media_kind==='video');img.src=base+'/thumb/'+item.id;img.alt=label.textContent=item.name;img.loading='lazy';link.append(img);f.append(link,label);
if(item.media_kind==='video'){const badge=document.createElement('span');badge.className='duration';badge.textContent=badgeText(item.duration_ms);link.append(badge)}
if(save){const a=document.createElement('a');a.href=link.href;a.download=item.name;a.textContent=item.media_kind==='video'?'下载原视频':'下载原图';label.append(' · ',a)}grid.append(f)}
if(page.has_more){more.dataset.ts=page.next_before_ts;more.dataset.id=page.next_before_id}else more.hidden=true
}catch(error){status.textContent=error.message}finally{more.disabled=false}};
</script></body></html>"#);
    page
}
async fn album_image(
    state: &AppState,
    headers: &HeaderMap,
    token: &str,
    id: Uuid,
) -> ApiResult<ImageRow> {
    checked_token(token)?;
    let mut conn = state.pool.acquire().await.map_err(internal)?;
    let album = media_album(&mut conn, state, headers, token, true).await?;
    let image: ImageRow = sqlx::query_as("SELECT i.* FROM images i JOIN album_items ai ON ai.album_id=$1 AND ai.image_id=i.id AND ai.user_id=i.user_id
        WHERE i.id=$2 AND i.deleted_at IS NULL AND i.trashed_at IS NULL")
        .bind(album.id).bind(id).fetch_optional(&mut *conn).await.map_err(internal)?.ok_or_else(missing)?;
    allow_link(&image)?;
    Ok(image)
}
pub(super) async fn album_thumb(
    State(state): State<Arc<AppState>>,
    Path((token, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let row = album_image(&state, &headers, &token, id).await?;
    let bytes = thumbnails::load(&state, row).await?;
    Ok(([(header::CONTENT_TYPE, thumbnails::mime_of(&bytes))], bytes).into_response())
}
pub(super) async fn album_file(
    State(state): State<Arc<AppState>>,
    Path((token, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    method: Method,
) -> ApiResult<Response> {
    let row = album_image(&state, &headers, &token, id).await?;
    media_response(
        &state,
        &row,
        &headers,
        image_etag("img", &row),
        method == Method::HEAD,
        false,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_lifetime_ignores_read_mode_and_gallery_escapes_text_and_attributes() {
        let input: Lifetime =
            serde_json::from_value(json!({"ttl_hours":1,"read_mode":"unused"})).unwrap();
        assert_eq!(input.seconds().unwrap(), Some(3600));
        assert!(input.options().is_err());
        let mut album = SharedAlbum {
            id: Uuid::new_v4(),
            name: "<山>&海".into(),
            description: Some("\"雨'<晴>".into()),
            expires_at: None,
            remaining: Some(0),
            opened: true,
            access: ShareAccess {
                share_id: Uuid::new_v4(),
                password_hash: None,
                allow_download: true,
            },
        };
        let id = Uuid::new_v4();
        let token = "1234567890abcdef1234567890abcdef";
        let html = gallery(
            token,
            &album,
            &[(id, String::from("鸟\"&<'鱼>"), false, None)],
            None,
        );
        assert!(html.contains("<h1>&lt;山&gt;&amp;海</h1>"));
        assert!(html.contains("<p>&quot;雨&#39;&lt;晴&gt;</p>"));
        assert!(html.contains("download=\"鸟&quot;&amp;&lt;&#39;鱼&gt;\""));
        assert!(html.contains(&format!("src=\"/s/a/{token}/thumb/{id}\"")));
        assert!(html.contains(&format!("href=\"/s/a/{token}/file/{id}\"")));
        assert!(html.contains("打包下载全部 (ZIP)"));
        album.access.allow_download = false;
        let protected = gallery(
            token,
            &album,
            &[(id, "A".into(), true, Some(84_000))],
            Some((Utc::now(), id)),
        );
        assert!(ALBUM_CSP.contains("media-src 'self'"));
        assert!(protected.contains(r#"<video id="movie" controls playsinline"#));
        assert!(protected.contains(r#"class="duration" data-ms="84000""#));
        assert!(protected.contains("加载更多") && protected.contains("<dialog"));
        assert!(!protected.contains("download-zip") && !protected.contains("download=\"A\""));
        assert!(html.contains("剩余可查看 0 次"));
    }

    #[sqlx::test]
    async fn storage_filtered_gallery_trash_and_video_confirmation(pool: PgPool) {
        let mut state = crate::tests::test_state();
        state.pool = pool.clone();
        let state = Arc::new(state);
        let owner = Uuid::new_v4();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO users(id,username,password_hash) VALUES($1,'owner','fixture')")
            .bind(owner)
            .execute(&mut *tx)
            .await
            .unwrap();
        let session = issue_session(&mut tx, owner).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("piccove_session={session}").parse().unwrap(),
        );
        let disk = Uuid::new_v4();
        let video = Uuid::new_v4();
        let root = tempfile::tempdir().unwrap();
        let bytes: Vec<u8> = (0..32).collect();
        for (id, storage, path) in [
            (video, disk, "/first"),
            (Uuid::new_v4(), Uuid::new_v4(), "/second"),
        ] {
            let dir = root.path().join(path.trim_start_matches('/'));
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join(id.to_string()), &bytes).unwrap();
            sqlx::query("INSERT INTO storage_locations(id,name,path,identity) VALUES($1,$2,$3,$4)")
                .bind(storage)
                .bind(path)
                .bind(dir.to_str().unwrap())
                .bind(storage::Directory::open(&dir).unwrap().identity().unwrap())
                .execute(&mut *tx)
                .await
                .unwrap();
            sqlx::query("INSERT INTO images(id,user_id,storage_id,storage_key,object_key,original_name,media_kind,content_type,size_bytes,width,height,duration_ms)
                VALUES($1,$2,$3,$4,$4,'film.mp4','video','video/mp4',32,1280,720,84000)")
                .bind(id).bind(owner).bind(storage).bind(id.to_string()).execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        let query = serde_json::from_value(json!({"storage_id":disk})).unwrap();
        let list = list_images(State(state.clone()), headers.clone(), Query(query))
            .await
            .unwrap();
        assert_eq!(list["total"], 1);
        assert_eq!(list["items"][0]["id"], json!(video));
        assert_eq!(list["items"][0]["storage_name"], "/first");
        assert_eq!(list["items"][0]["storage_kind"], "local");

        let input =
            serde_json::from_value(json!({"read_mode":"confirm","ttl_hours":1,"max_views":1}))
                .unwrap();
        let (_, Json(created)) = create(
            State(state.clone()),
            headers.clone(),
            Path(video),
            Json(input),
        )
        .await
        .unwrap();
        let token = created["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned();
        let response = serve(
            State(state.clone()),
            Path(token.clone()),
            HeaderMap::new(),
            Query(Playback { play: None }),
        )
        .await
        .unwrap();
        assert!(response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("media-src 'self'"));
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let html = std::str::from_utf8(&body).unwrap();
        assert!(html.contains(r#"<video id="photo" controls playsinline"#));
        assert!(html.contains("立即查看视频") && html.contains("保存原视频到本地"));

        let grant = consume(
            State(state.clone()),
            Path(token.clone()),
            HeaderMap::new(),
            Query(Playback { play: Some(1) }),
        )
        .await
        .unwrap();
        assert_eq!(grant.status(), StatusCode::NO_CONTENT);
        let cookie = grant.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let mut playback = HeaderMap::new();
        playback.insert(header::COOKIE, cookie.parse().unwrap());
        playback.insert(header::RANGE, HeaderValue::from_static("bytes=11-16"));
        let seek = serve(
            State(state.clone()),
            Path(token.clone()),
            playback,
            Query(Playback { play: Some(1) }),
        )
        .await
        .unwrap();
        assert_eq!(seek.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(seek.headers()[header::CONTENT_RANGE], "bytes 11-16/32");
        assert_eq!(
            axum::body::to_bytes(seek.into_body(), 32)
                .await
                .unwrap()
                .as_ref(),
            &bytes[11..17]
        );
        let views: i32 = sqlx::query_scalar("SELECT view_count FROM image_shares WHERE token=$1")
            .bind(token)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(views, 1);

        let album = Uuid::new_v4();
        let album_token = Uuid::new_v4().simple().to_string();
        sqlx::query("INSERT INTO albums(id,user_id,name) VALUES ($1,$2,'录像')")
            .bind(album)
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO album_shares(id,album_id,user_id,token) VALUES ($1,$2,$3,$4)")
            .bind(Uuid::new_v4())
            .bind(album)
            .bind(owner)
            .bind(&album_token)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO album_items(album_id,user_id,image_id,added_at) SELECT $1,user_id,id,NOW() FROM images WHERE user_id=$2")
            .bind(album).bind(owner).execute(&pool).await.unwrap();
        let page = album_serve(
            State(state.clone()),
            Path(album_token.clone()),
            HeaderMap::new(),
        )
        .await
        .unwrap();
        assert_eq!(page.headers()[header::CONTENT_SECURITY_POLICY], ALBUM_CSP);
        let html = axum::body::to_bytes(page.into_body(), 64 * 1024)
            .await
            .unwrap();
        assert_eq!(
            std::str::from_utf8(&html)
                .unwrap()
                .matches(r#"data-ms="84000""#)
                .count(),
            2
        );
        let (before_ts, before_id): CursorKey = sqlx::query_as("SELECT added_at,image_id FROM album_items WHERE album_id=$1 ORDER BY added_at DESC,image_id DESC LIMIT 1")
            .bind(album).fetch_one(&pool).await.unwrap();
        let next = album_items(
            State(state.clone()),
            Path(album_token),
            HeaderMap::new(),
            Query(AlbumCursor {
                before_ts: Some(before_ts),
                before_id: Some(before_id),
            }),
        )
        .await
        .unwrap();
        assert_eq!(next["items"].as_array().unwrap().len(), 1);
        assert_eq!(next["items"][0]["duration_ms"], 84000);
        assert_eq!(next["items"][0]["media_kind"], "video");

        sqlx::query("UPDATE images SET trashed_at=NOW() WHERE id=$1")
            .bind(video)
            .execute(&pool)
            .await
            .unwrap();
        let trash = trash::list(
            State(state),
            headers,
            Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(trash["items"][0]["storage_name"], "/first");
        assert_eq!(trash["items"][0]["storage_kind"], "local");
    }

    #[tokio::test]
    async fn share_cookie_is_bound_to_secret_kind_id_token_and_hash() {
        let mut state = crate::tests::test_state();
        let mut access = ShareAccess {
            share_id: Uuid::new_v4(),
            password_hash: Some("hash".into()),
            allow_download: true,
        };
        let token = "1234567890abcdef1234567890abcdef";
        let mut headers = HeaderMap::new();
        assert!(!access.unlocked(&state, &headers, "image", token));
        let (name, sig) = access.cookie(&state, "image", token, "hash");
        headers.insert(
            header::COOKIE,
            format!("other=x; {name}={sig}").parse().unwrap(),
        );
        assert!(access.unlocked(&state, &headers, "image", token));
        assert!(!access.unlocked(&state, &headers, "album", token));
        assert!(!access.unlocked(
            &state,
            &headers,
            "image",
            "1234567890abcdef0000000000000000"
        ));
        state.share_secret[0] ^= 1;
        assert!(!access.unlocked(&state, &headers, "image", token));
        state.share_secret[0] ^= 1;
        access.password_hash = Some("changed".into());
        assert!(!access.unlocked(&state, &headers, "image", token));
        access.password_hash = Some("hash".into());
        access.share_id = Uuid::new_v4();
        assert!(!access.unlocked(&state, &headers, "image", token));
        let (exp_name, exp_sig) =
            access.cookie_at(&state, "image", token, "hash", Utc::now().timestamp() - 1);
        headers.insert(
            header::COOKIE,
            format!("{exp_name}={exp_sig}").parse().unwrap(),
        );
        assert!(!access.unlocked(&state, &headers, "image", token));
        // RFC 4231 case 1 (the 20-byte key zero-padded to 32 bytes).
        let mut key = [0; 32];
        key[..20].fill(0x0b);
        assert_eq!(
            hmac_sha256(&key, b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }
    #[tokio::test]
    async fn short_share_passwords_use_argon2_and_leave_account_policy_intact() {
        let state = crate::tests::test_state();
        let input: Lifetime =
            serde_json::from_value(json!({"password":"四个汉字","allow_download":false})).unwrap();
        let (hash, download) = input.protection(&state).await.unwrap();
        let hash = hash.unwrap();
        assert!(!download);
        argon2_verify_raw("四个汉字".into(), hash.clone(), &state)
            .await
            .unwrap();
        assert_eq!(
            argon2_verify_raw("错误密码".into(), hash, &state)
                .await
                .unwrap_err()
                .0,
            StatusCode::UNAUTHORIZED
        );
        assert!(hash_password("1234".into(), &state).await.is_err());
        for value in ["abc".into(), "    ".into(), "密".repeat(33)] {
            let input: Lifetime = serde_json::from_value(json!({"password":value})).unwrap();
            assert!(input.protection(&state).await.is_err());
        }
        let empty: Lifetime = serde_json::from_value(json!({"password":""})).unwrap();
        assert_eq!(empty.protection(&state).await.unwrap(), (None, true));
    }

    #[test]
    fn validates_lifetimes_modes_and_view_limits() {
        for (body, seconds, mode) in [
            (json!({"ttl_hours":720}), Some(2_592_000), "direct"),
            (
                json!({"ttl_seconds":60,"ttl_hours":-1,"forever":true}),
                Some(60),
                "direct",
            ),
            (
                json!({"ttl_seconds":315_360_000,"max_views":1_000_000}),
                Some(315_360_000),
                "direct",
            ),
            (
                json!({"forever":true,"max_views":1,"read_mode":"confirm"}),
                None,
                "confirm",
            ),
        ] {
            let input: Lifetime = serde_json::from_value(body).unwrap();
            assert_eq!(input.options().unwrap(), (seconds, mode));
        }
        for body in [
            json!({}),
            json!({"forever":false}),
            json!({"ttl_hours":721}),
            json!({"ttl_hours":0}),
            json!({"ttl_seconds":59,"ttl_hours":1}),
            json!({"ttl_seconds":315_360_001}),
            json!({"forever":true,"read_mode":"invalid"}),
            json!({"forever":true,"max_views":0}),
            json!({"forever":true,"max_views":1_000_001}),
        ] {
            let input: Lifetime = serde_json::from_value(body).unwrap();
            assert_eq!(input.options().unwrap_err().0, StatusCode::BAD_REQUEST);
        }
    }
}
