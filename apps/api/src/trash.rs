use super::*;
use serde_json::{json, Value};

pub(super) enum Purge {
    Any,
    Trashed,
    Expired,
}
impl Purge {
    pub(super) fn condition(&self) -> &'static str {
        match self {
            Self::Any => "TRUE",
            Self::Trashed => "deleted_at IS NULL AND trashed_at IS NOT NULL",
            Self::Expired => "deleted_at IS NULL AND trashed_at IS NOT NULL AND trashed_at < NOW() - make_interval(days => (SELECT trash_retention_days FROM settings))",
        }
    }
}

#[derive(Deserialize)]
pub(super) struct TrashQuery {
    page: Option<i64>,
    q: Option<String>,
}
pub(super) async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TrashQuery>,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let start = offset(query.page)?;
    let pattern = search_pattern(query.q.as_deref(), Some(200))?;
    let rows = sqlx::query(&format!(
        "WITH trash AS NOT MATERIALIZED (SELECT * FROM images WHERE user_id=$1 AND {}),
         filtered AS NOT MATERIALIZED (SELECT * FROM trash WHERE $2::text IS NULL OR original_name ILIKE $2)
         SELECT p.*, sl.name AS storage_name, sl.kind AS storage_kind, {ALBUM_IDS} AS album_ids, c.total, s.trash_retention_days,
           p.trashed_at + make_interval(days => s.trash_retention_days) AS purge_at,
           (SELECT COALESCE(SUM(size_bytes),0)::bigint FROM trash) AS trash_bytes
         FROM settings s CROSS JOIN (SELECT COUNT(*) AS total FROM filtered) c
         LEFT JOIN (SELECT * FROM filtered ORDER BY trashed_at DESC,id DESC LIMIT 48 OFFSET $3) p ON TRUE
         LEFT JOIN storage_locations sl ON sl.id = p.storage_id
         ORDER BY p.trashed_at DESC,p.id DESC", Purge::Trashed.condition()))
        .bind(user.id).bind(pattern).bind(start).fetch_all(&state.pool).await.map_err(internal)?;
    let mut response = list_response(&rows, start, |r| {
        let mut dto = image_dto(ImageRow::from_row(r)?, &state);
        dto["purge_at"] = json!(r.try_get::<DateTime<Utc>, _>("purge_at")?);
        Ok(dto)
    })?;
    response["retention_days"] = json!(rows[0]
        .try_get::<i32, _>("trash_retention_days")
        .map_err(internal)?);
    response["trash_bytes"] = json!(rows[0].try_get::<i64, _>("trash_bytes").map_err(internal)?);
    Ok(response)
}

pub(super) async fn set_trashed(
    state: &AppState,
    owner: Uuid,
    id: Uuid,
    trash: bool,
) -> ApiResult<bool> {
    let mut tx = state.pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, owner).await?;
    let updated = sqlx::query(
        "UPDATE images SET trashed_at=CASE WHEN $3 THEN NOW() END
        WHERE id=(SELECT id FROM images WHERE user_id=$1 AND id=$2
            AND deleted_at IS NULL AND (trashed_at IS NULL)=$3 FOR UPDATE)",
    )
    .bind(owner)
    .bind(id)
    .bind(trash)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    if trash {
        // Workers skip trash. Leave interrupted claims eligible after restoration.
        sqlx::query("UPDATE face_scans SET status='pending' WHERE user_id=$1 AND image_id=$2 AND status='running'")
            .bind(owner).bind(id).execute(&mut *tx).await.map_err(internal)?;
        sqlx::query("UPDATE image_places SET status='pending' WHERE user_id=$1 AND image_id=$2 AND status='running'")
            .bind(owner).bind(id).execute(&mut *tx).await.map_err(internal)?;
    }
    faces::sync_image(&mut tx, owner, id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(true)
}

pub(super) async fn one(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let user = tokens::authenticate_with_scope(&headers, &state, &[account::IMAGES_TRASH])
        .await?
        .user;
    if !set_trashed(&state, user.id, id, true).await? {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct Selection {
    ids: Vec<Uuid>,
}
impl Selection {
    fn checked(mut self) -> ApiResult<Vec<Uuid>> {
        if !(1..=100).contains(&self.ids.len()) {
            return Err(bad("每次请选择 1–100 张图片"));
        }
        self.ids.sort_unstable();
        self.ids.dedup();
        Ok(self.ids)
    }
}
pub(super) async fn restore(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Selection>,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let ids = input.checked()?;
    let mut processed = 0;
    for &id in &ids {
        processed += usize::from(set_trashed(&state, user.id, id, false).await?);
    }
    Ok(Json(
        json!({"processed":processed,"skipped":ids.len()-processed}),
    ))
}
pub(super) async fn purge(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Selection>,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let ids = input.checked()?;
    let mut processed = 0;
    for &id in &ids {
        processed +=
            usize::from(delete_owned_image(&state, user.id, false, id, Purge::Trashed).await?);
    }
    Ok(Json(
        json!({"processed":processed,"skipped":ids.len()-processed}),
    ))
}
pub(super) async fn empty(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let mut deleted = 0u64;
    loop {
        let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
            "SELECT id FROM images WHERE user_id=$1 AND {} ORDER BY id LIMIT 48",
            Purge::Trashed.condition()
        ))
        .bind(user.id)
        .fetch_all(&state.pool)
        .await
        .map_err(internal)?;
        if ids.is_empty() {
            break;
        }
        for id in ids {
            deleted +=
                u64::from(delete_owned_image(&state, user.id, false, id, Purge::Trashed).await?);
        }
    }
    Ok(Json(json!({"deleted":deleted})))
}
pub(super) async fn expire(state: &AppState) -> ApiResult<()> {
    let expired: Vec<(Uuid, Uuid)> = sqlx::query_as(&format!(
        "SELECT user_id,id FROM images WHERE {} ORDER BY trashed_at,id LIMIT 32",
        Purge::Expired.condition()
    ))
    .fetch_all(&state.pool)
    .await
    .map_err(internal)?;
    for (owner, id) in expired {
        if let Err(e) = delete_owned_image(state, owner, false, id, Purge::Expired).await {
            tracing::warn!(image_id=%id, error=%e.1, "expired image cleanup deferred");
        }
    }
    Ok(())
}
