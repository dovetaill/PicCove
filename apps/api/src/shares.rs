use super::*;
use serde_json::{json, Value};

const ACTIVE: &str = "s.revoked_at IS NULL AND (s.expires_at IS NULL OR s.expires_at > NOW())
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
    fn options(&self) -> ApiResult<(Option<i64>, &str)> {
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
struct SharedImage {
    #[sqlx(flatten)]
    image: ImageRow,
    read_mode: String,
    expires_at: Option<DateTime<Utc>>,
    remaining: Option<i32>,
}

async fn lookup(state: &AppState, token: &str) -> ApiResult<SharedImage> {
    if !lower_hex(token, 32) {
        return Err(missing());
    }
    let link: SharedImage = sqlx::query_as(&format!(
        "SELECT i.*,s.read_mode,s.expires_at,s.max_views-s.view_count AS remaining
         FROM image_shares s JOIN images i ON i.id=s.image_id JOIN users u ON u.id=i.user_id
         WHERE s.token=$1 AND {IMAGE_AVAILABLE} AND {ACTIVE}"
    ))
    .bind(token)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    allow_link(&link.image)?;
    Ok(link)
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
        return Ok(axum::response::Html(format!(r#"<!doctype html>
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
<p id="actions" hidden><a id="save" class="btn" download="shared-image">保存原图到本地</a></p>
</main><script>const view=document.getElementById('view'),statusText=document.getElementById('status');
view.onclick=async()=>{{
  view.disabled=true; statusText.textContent='';
  try {{
    const response=await fetch(window.location.pathname + '/consume', {{method:'POST',headers:{{'Origin':window.location.origin}}}});
    if(!response.ok) throw new Error('图片未能打开，该分享可能已被查看销毁或已过期。');
    const url=URL.createObjectURL(await response.blob());
    const photo=document.getElementById('photo'),save=document.getElementById('save');
    photo.src=url; save.href=url; photo.hidden=document.getElementById('actions').hidden=false;
    view.hidden=document.getElementById('info').hidden=document.getElementById('hint').hidden=true;
  }} catch(error) {{statusText.textContent=error.message; view.disabled=false;}}
}};</script></body></html>"#)).into_response());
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

#[cfg(test)]
mod tests {
    use super::*;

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
