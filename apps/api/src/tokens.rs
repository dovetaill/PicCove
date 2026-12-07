use super::*;
use account::{MAX_API_TOKENS, TOKEN_PREFIX, TOKEN_SCOPES, TOKEN_UPLOAD_RATE};

#[derive(Serialize, Deserialize, FromRow)]
pub(super) struct Token {
    id: Uuid,
    name: String,
    token_prefix: Option<String>,
    scopes: Vec<String>,
    pub(super) default_album_id: Option<Uuid>,
    #[sqlx(default)]
    default_album_name: Option<String>,
    pub(super) default_storage_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    default_storage_name: Option<String>,
    pub(super) default_public: bool,
    pub(super) default_scene: String,
    expires_at: Option<DateTime<Utc>>,
    rate_limit_per_min: Option<i32>,
    last_used_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}
impl Token {
    pub(super) fn upload_rate(&self) -> i32 {
        self.rate_limit_per_min.unwrap_or(TOKEN_UPLOAD_RATE)
    }
    fn authorize(&self, scopes: &[&str]) -> ApiResult<()> {
        if self.expires_at.is_some_and(|time| time <= Utc::now()) {
            return Err(
                ApiError::new(StatusCode::UNAUTHORIZED, "API 令牌已过期".into())
                    .with_code("token_expired"),
            );
        }
        for &scope in scopes {
            if !self.scopes.iter().any(|s| s == scope) {
                return Err(insufficient_scope(format!(
                    "当前 API 令牌缺少所需权限 ({scope})"
                )));
            }
        }
        Ok(())
    }
}

fn default_scopes() -> Vec<String> {
    vec![IMAGES_UPLOAD.to_owned()]
}

fn checked_scopes(input: Vec<String>) -> ApiResult<Vec<String>> {
    if input.is_empty() || input.iter().any(|s| !TOKEN_SCOPES.contains(&s.as_str())) {
        return Err(bad("令牌权限范围无效"));
    }
    let mut scopes = Vec::new();
    for scope in input {
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    Ok(scopes)
}

pub(super) async fn for_user(pool: &PgPool, user: Uuid) -> ApiResult<Vec<Token>> {
    sqlx::query_as("SELECT t.*, a.name AS default_album_name, s.name AS default_storage_name
        FROM api_tokens t LEFT JOIN albums a ON a.id=t.default_album_id AND a.user_id=t.user_id
        LEFT JOIN storage_locations s ON s.id=t.default_storage_id WHERE t.user_id=$1 ORDER BY t.created_at DESC")
        .bind(user)
        .fetch_all(pool)
        .await
        .map_err(internal)
}

pub(super) async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<Token>>> {
    let user = authenticate(&headers, &state).await?;
    Ok(Json(for_user(&state.pool, user.id).await?))
}

#[derive(Deserialize)]
pub(super) struct NewToken {
    name: String,
    #[serde(default = "default_scopes")]
    scopes: Vec<String>,
    expires_in_days: Option<i32>,
    expires_at: Option<DateTime<Utc>>,
    rate_limit_per_min: Option<i32>,
    default_album_id: Option<Uuid>,
    default_storage_id: Option<Uuid>,
    default_public: Option<bool>,
    default_scene: Option<String>,
    #[serde(flatten)]
    proof: security::Proof,
}

pub(super) async fn create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<NewToken>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let user = security::reauthenticate(&state, &headers, &input.proof).await?;
    let name = account::token_name(&input.name).map_err(bad)?;
    let scene = check_scene(input.default_scene.as_deref().unwrap_or("hosting"))?;
    let scopes = checked_scopes(input.scopes)?;
    let now = Utc::now();
    let expires_at = match (input.expires_in_days, input.expires_at) {
        (Some(_), Some(_)) => return Err(bad("有效天数和过期时间只能指定一项")),
        (Some(days), None) => Some(
            now + chrono::Duration::days(account::token_expiry_days(days).map_err(bad)?.into()),
        ),
        (None, Some(time)) if time <= now => return Err(bad("过期时间须晚于当前时间")),
        (None, time) => time,
    };
    if input
        .rate_limit_per_min
        .is_some_and(|r| !(10..=3600).contains(&r))
    {
        return Err(bad("每分钟上传速率须为 10–3600 次"));
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    security::lock_current(&mut tx, &user, &headers).await?;
    security::verify_totp(&mut tx, user.id, &input.proof.code).await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_tokens WHERE user_id=$1")
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if count >= MAX_API_TOKENS {
        return Err(bad(&format!(
            "每个账号最多创建 {MAX_API_TOKENS} 个 API 令牌"
        )));
    }
    check_albums(&mut tx, user.id, input.default_album_id.as_slice()).await?;
    storage::check_binding(&mut tx, &user, input.default_storage_id).await?;
    let (token, prefix, hash) = account::generate_api_token().map_err(internal)?;
    let row: Token = sqlx::query_as(
        "INSERT INTO api_tokens (id,user_id,name,token_hash,default_album_id,default_public,default_scene,default_storage_id,
         token_prefix,scopes,expires_at,rate_limit_per_min) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(user.id)
    .bind(name)
    .bind(hash)
    .bind(input.default_album_id)
    .bind(input.default_public.unwrap_or(true))
    .bind(scene).bind(input.default_storage_id)
    .bind(prefix).bind(scopes).bind(expires_at).bind(input.rate_limit_per_min)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let mut result = serde_json::to_value(row).map_err(internal)?;
    result["token"] = token.into();
    Ok((StatusCode::CREATED, Json(result)))
}

pub(super) async fn remove(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let result = sqlx::query("DELETE FROM api_tokens WHERE id=$1 AND user_id=$2")
        .bind(id)
        .bind(user.id)
        .execute(&state.pool)
        .await
        .map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn revoke_all<'a>(db: impl sqlx::PgExecutor<'a>, user: Uuid) -> ApiResult<()> {
    sqlx::query("DELETE FROM api_tokens WHERE user_id=$1")
        .bind(user)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

pub(super) async fn remove_all(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    revoke_all(&state.pool, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn bearer(headers: &HeaderMap) -> Option<&str> {
    authorization_bearer(headers).filter(|token| token.starts_with(TOKEN_PREFIX))
}

pub(super) fn allows_write_route(method: &Method, path: &str) -> bool {
    *method == Method::POST
        && (matches!(
            path,
            "/api/v1/images" | "/api/v1/albums" | "/api/v1/images/batch"
        ) || path
            .strip_prefix("/api/v1/images/")
            .and_then(|p| p.strip_suffix("/trash"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/')))
}

fn invalid() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "API 令牌无效或已吊销".into())
        .with_code("token_invalid")
}

pub(super) fn insufficient_scope(message: String) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, message).with_code("insufficient_scope")
}

#[derive(FromRow)]
struct AuthenticatedToken {
    #[sqlx(flatten)]
    user: User,
    #[sqlx(json)]
    token: Token,
}

async fn authenticate_token(
    headers: &HeaderMap,
    state: &AppState,
    scopes: &[&str],
    touch: bool,
) -> ApiResult<AuthenticatedToken> {
    let token = bearer(headers)
        .filter(|token| lower_hex(&token[TOKEN_PREFIX.len()..], 64))
        .ok_or_else(invalid)?;
    let touch_cte = if touch {
        ", touched AS (
            UPDATE api_tokens t SET last_used_at=NOW() FROM authenticated a
            WHERE t.id=a.token_id AND (t.expires_at IS NULL OR t.expires_at>NOW())
              AND (t.last_used_at IS NULL OR t.last_used_at<NOW()-INTERVAL '5 minutes')
        )"
    } else {
        ""
    };
    let row: AuthenticatedToken = sqlx::query_as(&format!(
        "WITH authenticated AS (
            SELECT u.*, t.id AS token_id, (to_jsonb(t) - 'token_hash') || jsonb_build_object('default_album_name',a.name) AS token
            FROM api_tokens t JOIN users u ON u.id=t.user_id
            LEFT JOIN albums a ON a.id=t.default_album_id AND a.user_id=u.id
            WHERE t.token_hash=$1 AND NOT u.disabled
        ){touch_cte} SELECT * FROM authenticated"
    ))
    .bind(digest(token))
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?
    .ok_or_else(invalid)?;
    row.token.authorize(scopes)?;
    Ok(row)
}

pub(super) struct Caller {
    pub(super) user: User,
    pub(super) token: Option<Token>,
}
pub(super) async fn authenticate_with_scope(
    headers: &HeaderMap,
    state: &AppState,
    scopes: &[&str],
) -> ApiResult<Caller> {
    if !headers.contains_key(header::AUTHORIZATION) || device_bearer(headers).is_some() {
        return Ok(Caller {
            user: authenticate(headers, state).await?,
            token: None,
        });
    }
    let AuthenticatedToken { user, token } =
        authenticate_token(headers, state, scopes, true).await?;
    Ok(Caller {
        user,
        token: Some(token),
    })
}

pub(super) async fn me(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    let AuthenticatedToken { user, mut token } =
        authenticate_token(&headers, &state, &[], false).await?;
    let used: i64 = sqlx::query_scalar(USER_USAGE)
        .bind(user.id)
        .fetch_one(&state.pool)
        .await
        .map_err(internal)?;
    let limits = UploadLimits::load(&state).await?;
    let ai = ai::config(&state.pool).await?;
    token.rate_limit_per_min = Some(token.upload_rate());
    Ok(Json(serde_json::json!({
        "token": token,
        "account": { "id": user.id, "username": user.username, "used_bytes": used, "quota_bytes": user.quota_bytes,
            "moderation_exempt": user.moderation_exempt, "content_ban": user.content_ban },
        "site": { "public_base_url": state.public_base_url, "max_image_bytes": limits.max_image_bytes,
            "max_video_bytes": limits.max_video_bytes, "video_upload_enabled": limits.video_upload_enabled,
            "moderation_before_publish_active": ai.before_publish_active(&user) }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_token_self_check_and_combined_scope_requirements_respect_expiration() {
        let mut token: Token = serde_json::from_value(serde_json::json!({
            "id": Uuid::nil(), "name":"旧令牌", "scopes":[IMAGES_UPLOAD],
            "default_scene":"hosting", "default_public":true, "created_at":Utc::now()
        }))
        .unwrap();
        assert!(token.authorize(&[]).is_ok());
        assert_eq!(token.upload_rate(), 300);
        let required = [IMAGES_UPLOAD, ALBUMS_READ];
        for allowed in [IMAGES_UPLOAD, ALBUMS_READ] {
            token.scopes = vec![allowed.into()];
            let error = token.authorize(&required).unwrap_err();
            assert_eq!(
                (error.0, error.2),
                (StatusCode::FORBIDDEN, Some("insufficient_scope"))
            );
        }
        token.scopes = required.map(str::to_owned).into();
        assert!(token.authorize(&required).is_ok());
        token.expires_at = Some(Utc::now());
        let error = token.authorize(&[]).unwrap_err();
        assert_eq!(
            (error.0, error.2),
            (StatusCode::UNAUTHORIZED, Some("token_expired"))
        );
    }

    #[test]
    fn scopes_default_only_when_omitted_and_preserve_first_occurrence() {
        let legacy: NewToken =
            serde_json::from_value(serde_json::json!({"name":"上传","current_password":"test"}))
                .unwrap();
        assert_eq!(legacy.scopes, [IMAGES_UPLOAD]);
        assert_eq!(
            checked_scopes(vec![
                ALBUMS_READ.into(),
                IMAGES_UPLOAD.into(),
                ALBUMS_READ.into()
            ])
            .unwrap(),
            [ALBUMS_READ, IMAGES_UPLOAD]
        );
        for invalid in [vec![], vec![IMAGES_UPLOAD.into(), "images:delete".into()]] {
            let error = checked_scopes(invalid).unwrap_err();
            assert_eq!(
                (error.0, error.1.as_str()),
                (StatusCode::BAD_REQUEST, "令牌权限范围无效")
            );
        }
    }
}
