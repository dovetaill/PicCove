use super::*;
use serde_json::{json, Value};

pub(super) const ACTIVE: &str =
    "s.revoked_at IS NULL AND (s.expires_at IS NULL OR s.expires_at > NOW())
    AND (s.max_views IS NULL OR s.view_count < s.max_views)";
const IMAGE_AVAILABLE: &str = "i.deleted_at IS NULL AND NOT u.disabled";

#[derive(FromRow)]
struct Share {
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
        json!({"id":self.id,"expires_at":self.expires_at,"created_at":self.created_at,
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
    ttl_hours: Option<i64>,
    ttl_seconds: Option<i64>,
    forever: Option<bool>,
    max_views: Option<i32>,
    read_mode: Option<String>,
}

impl Lifetime {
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
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let row: ImageRow = sqlx::query_as(
        "SELECT * FROM images WHERE id=$1 AND user_id=$2 AND deleted_at IS NULL FOR UPDATE",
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
        "INSERT INTO image_shares(id,image_id,user_id,token,expires_at,max_views,read_mode)
        VALUES ($1,$2,$3,$4,NOW()+make_interval(secs => $5),$6,$7) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(user.id)
    .bind(random_hex::<16>()?)
    .bind(seconds.map(|s| s as f64))
    .bind(input.max_views)
    .bind(mode)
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
    sqlx::query("SELECT id FROM images WHERE id=$1 AND (user_id=$2 OR $3)")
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
        json!({"id":self.id,"album_id":self.album_id,"album_name":self.album_name,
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
         WHERE s.user_id=$1 AND i.deleted_at IS NULL AND {ACTIVE} ORDER BY s.created_at DESC,s.id DESC"))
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
        "INSERT INTO album_shares(id,album_id,user_id,token,expires_at,max_views)
         VALUES($1,$2,$3,$4,NOW()+make_interval(secs => $5),$6) RETURNING *, $7::text AS album_name")
        .bind(Uuid::new_v4()).bind(id).bind(user.id).bind(random_hex::<16>()?)
        .bind(seconds.map(|s| s as f64)).bind(input.max_views).bind(name)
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
    image: ImageRow,
    read_mode: String,
    expires_at: Option<DateTime<Utc>>,
    remaining: Option<i32>,
}

async fn lookup(state: &AppState, token: &str) -> ApiResult<SharedImage> {
    let link: SharedImage = sqlx::query_as(&format!(
        "SELECT i.*,s.read_mode,s.expires_at,s.max_views-s.view_count AS remaining
         FROM image_shares s JOIN images i ON i.id=s.image_id JOIN users u ON u.id=i.user_id
         WHERE s.token=$1 AND {IMAGE_AVAILABLE} AND {ACTIVE}"
    ))
    .bind(checked_token(token)?)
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

pub(super) async fn head(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let link = lookup(&state, &token).await?;
    let mime = if link.read_mode == "confirm" {
        "text/html; charset=utf-8"
    } else {
        &link.image.content_type
    };
    Ok(([(header::CONTENT_TYPE, mime)], ()).into_response())
}

pub(super) async fn serve(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let link = lookup(&state, &token).await?;
    if link.read_mode == "confirm" {
        let remaining = link
            .remaining
            .map_or_else(|| "不限查看次数".into(), |n| format!("剩余可查看 {n} 次"));
        let expiry = link.expires_at.map_or_else(
            || "永久有效".into(),
            |t| format!("{} 到期", t.format("%Y-%m-%d %H:%M UTC")),
        );
        let ext = ImageFormat::from_mime_type(&link.image.content_type)
            .and_then(image_extension)
            .ok_or_else(|| internal("unknown stored image type"))?;
        return Ok(([(header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'")],
            axum::response::Html(format!(r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>受保护的私密图片分享</title><style>
:root{{color-scheme:light dark;--bg:#f8fafc;--card:#ffffff;--border:#e2e8f0;--text:#0f172a;--muted:#64748b;--primary:#2563eb;--primary-fg:#ffffff}}
@media (prefers-color-scheme:dark){{:root{{--bg:#09090b;--card:#18181b;--border:#27272a;--text:#fafafa;--muted:#a1a1aa;--primary:#3b82f6;--primary-fg:#ffffff}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100dvh;display:grid;place-items:center;padding:1.25rem;background:var(--bg);color:var(--text);font:15px/1.6 system-ui,-apple-system,sans-serif}}
main{{width:100%;max-width:42rem;background:var(--card);border:1px solid var(--border);border-radius:1rem;padding:1.75rem;box-shadow:0 12px 32px -12px rgb(0 0 0/.12);text-align:center}}
h1{{margin:0 0 .5rem;font-size:1.25rem}}p{{margin:.4rem 0;color:var(--muted);font-size:.9rem}}
.meta{{display:inline-block;margin:.75rem 0 1.25rem;padding:.35rem .85rem;border-radius:999px;border:1px solid var(--border);font-size:.82rem;color:var(--text)}}
button,a.btn{{display:inline-flex;align-items:center;justify-content:center;font:inherit;font-weight:600;padding:.65rem 1.35rem;border-radius:.65rem;border:0;background:var(--primary);color:var(--primary-fg);text-decoration:none;cursor:pointer}}
button:disabled{{opacity:.55;cursor:not-allowed}}img{{display:block;max-width:100%;max-height:74dvh;margin:0 auto 1rem;border-radius:.75rem;border:1px solid var(--border)}}
[hidden]{{display:none!important}}#status{{color:#dc2626}}
</style></head><body><main><h1>受保护的私密图片分享</h1>
<p id="hint">为防止聊天软件预览机器人误消耗次数，点击下方按钮后才会读取原图并计入 1 次查看。</p>
<div id="info" class="meta">{remaining} · {expiry}</div>
<div><button id="view" type="button">立即查看图片</button></div>
<p id="status" role="status"></p>
<img id="photo" alt="分享图片" hidden>
<p id="actions" hidden><a id="save" class="btn" download="shared-image.{ext}">保存原图到本地</a></p>
</main><script>const view=document.getElementById('view'),statusText=document.getElementById('status');
view.onclick=async()=>{{
  view.disabled=true; statusText.textContent='';
  try {{
    const response=await fetch(window.location.pathname.replace(/\/+$/, '') + '/consume', {{method:'POST'}});
    if(!response.ok) throw new Error('图片未能打开，该分享可能已被查看销毁或已过期。');
    const url=URL.createObjectURL(await response.blob());
    const photo=document.getElementById('photo'),save=document.getElementById('save');
    photo.src=url; save.href=url; photo.hidden=document.getElementById('actions').hidden=false;
    view.hidden=document.getElementById('info').hidden=document.getElementById('hint').hidden=true;
  }} catch(error) {{statusText.textContent=error.message; view.disabled=false;}}
}};</script></body></html>"#))).into_response());
    }
    deliver(&state, &token, link).await
}

pub(super) async fn consume(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let link = lookup(&state, &token).await?;
    if link.read_mode != "confirm" {
        return Err(missing());
    }
    deliver(&state, &token, link).await
}

async fn deliver(state: &AppState, token: &str, link: SharedImage) -> ApiResult<Response> {
    let bytes = storage::read_image(state, &link.image).await?;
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
    Ok(([(header::CONTENT_TYPE, updated.content_type)], bytes).into_response())
}

const ALBUM_CSP: &str =
    "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'";
pub(super) async fn album_head(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    sqlx::query(&format!(
        "SELECT 1 FROM album_shares s JOIN albums a ON a.id=s.album_id JOIN users u ON u.id=a.user_id
         WHERE s.token=$1 AND NOT u.disabled AND {ACTIVE}"))
        .bind(checked_token(&token)?).fetch_optional(&state.pool).await.map_err(internal)?.ok_or_else(missing)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, ALBUM_CSP),
        ],
        (),
    )
        .into_response())
}
#[derive(FromRow)]
struct SharedAlbum {
    id: Uuid,
    name: String,
    description: Option<String>,
    expires_at: Option<DateTime<Utc>>,
    remaining: Option<i32>,
}
pub(super) async fn album_serve(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let token = checked_token(&token)?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let album: SharedAlbum = sqlx::query_as(&format!(
        "UPDATE album_shares s SET view_count=s.view_count+1, last_viewed_at=NOW()
         FROM albums a JOIN users u ON u.id=a.user_id
         WHERE s.token=$1 AND a.id=s.album_id AND NOT u.disabled AND {ACTIVE}
         RETURNING a.id,a.name,a.description,s.expires_at,s.max_views-s.view_count AS remaining"
    ))
    .bind(token)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let mut images = Vec::new();
    let mut before = None;
    let mut before_id = None;
    const LIMIT: usize = 200;
    loop {
        let page: Vec<ImageRow> = sqlx::query_as(
            "SELECT * FROM images WHERE album_id=$1 AND deleted_at IS NULL
               AND ($2::timestamptz IS NULL OR (created_at,id)<($2,$3))
             ORDER BY created_at DESC,id DESC LIMIT $4",
        )
        .bind(album.id)
        .bind(before)
        .bind(before_id)
        .bind(LIMIT as i64)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let last_page = page.len() < LIMIT;
        for row in page {
            before = Some(row.created_at);
            before_id = Some(row.id);
            if ai::access(
                &row.moderation_status,
                row.moderation_hold,
                true,
                false,
                false,
            ) {
                images.push((row.id, row.original_name));
                if images.len() == LIMIT {
                    break;
                }
            }
        }
        if last_page || images.len() == LIMIT {
            break;
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok((
        [(header::CONTENT_SECURITY_POLICY, ALBUM_CSP)],
        axum::response::Html(gallery(token, &album, &images)),
    )
        .into_response())
}
fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn gallery(token: &str, album: &SharedAlbum, images: &[(Uuid, String)]) -> String {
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
figure{{margin:0}}img{{width:100%;aspect-ratio:4/3;object-fit:contain;background:var(--line);border-radius:.4rem;display:block}}
figcaption{{padding:.5rem 0}}a{{color:inherit}}a:focus-visible{{outline:3px solid currentColor}}</style></head>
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
    page.push_str("</header><section>");
    if images.is_empty() {
        page.push_str("<p>相册内暂无可展示的图片。</p>");
    }
    for (id, name) in images {
        let name = escape_html(name);
        write!(page, r#"<figure><a href="/s/a/{token}/file/{id}"><img loading="lazy" src="/s/a/{token}/thumb/{id}" alt="{name}"></a><figcaption>{name} · <a href="/s/a/{token}/file/{id}" download="{name}">下载原图</a></figcaption></figure>"#).expect("String write");
    }
    page.push_str("</section></main></body></html>");
    page
}
async fn album_image(state: &AppState, token: &str, id: Uuid) -> ApiResult<ImageRow> {
    let image: ImageRow = sqlx::query_as(&format!(
        "SELECT i.* FROM album_shares s JOIN images i ON i.album_id=s.album_id JOIN users u ON u.id=i.user_id
         WHERE s.token=$1 AND i.id=$2 AND {IMAGE_AVAILABLE} AND s.revoked_at IS NULL
           AND (s.expires_at IS NULL OR s.expires_at>NOW()) AND s.view_count>=1
           AND (s.max_views IS NULL OR s.view_count<s.max_views
                OR (s.view_count=s.max_views AND s.last_viewed_at>NOW()-interval '15 minutes'))"))
        .bind(checked_token(token)?).bind(id).fetch_optional(&state.pool).await.map_err(internal)?.ok_or_else(missing)?;
    allow_link(&image)?;
    Ok(image)
}
pub(super) async fn album_thumb(
    State(state): State<Arc<AppState>>,
    Path((token, id)): Path<(String, Uuid)>,
) -> ApiResult<Response> {
    let row = album_image(&state, &token, id).await?;
    let bytes = thumbnails::load(&state, row).await?;
    Ok(([(header::CONTENT_TYPE, "image/png")], bytes).into_response())
}
pub(super) async fn album_file(
    State(state): State<Arc<AppState>>,
    Path((token, id)): Path<(String, Uuid)>,
) -> ApiResult<Response> {
    let row = album_image(&state, &token, id).await?;
    let bytes = storage::read_image(&state, &row).await?;
    Ok(([(header::CONTENT_TYPE, row.content_type)], bytes).into_response())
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
        let album = SharedAlbum {
            id: Uuid::new_v4(),
            name: "<山>&海".into(),
            description: Some("\"雨'<晴>".into()),
            expires_at: None,
            remaining: Some(0),
        };
        let id = Uuid::new_v4();
        let token = "1234567890abcdef1234567890abcdef";
        let html = gallery(token, &album, &[(id, String::from("鸟\"&<'鱼>"))]);
        assert!(html.contains("<h1>&lt;山&gt;&amp;海</h1>"));
        assert!(html.contains("<p>&quot;雨&#39;&lt;晴&gt;</p>"));
        assert!(html.contains("download=\"鸟&quot;&amp;&lt;&#39;鱼&gt;\""));
        assert!(html.contains(&format!("src=\"/s/a/{token}/thumb/{id}\"")));
        assert!(html.contains(&format!("href=\"/s/a/{token}/file/{id}\"")));
        assert!(html.contains("剩余可查看 0 次"));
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
