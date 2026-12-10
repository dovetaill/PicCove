use super::*;
use futures_util::StreamExt;
use storage::{Candidate, StorageBackend};
use tokio::io::AsyncWriteExt;

#[derive(Clone, sqlx::FromRow)]
struct Job {
    id: Uuid,
    kind: String,
    status: String,
    source_id: Option<Uuid>,
    target_id: Option<Uuid>,
    user_id: Option<Uuid>,
    album_id: Option<Uuid>,
    is_public: bool,
    legacy_prefix: Option<String>,
}
#[derive(Clone, Serialize, sqlx::FromRow)]
pub struct Item {
    id: Uuid,
    job_id: Uuid,
    source_key: String,
    source_remote_id: Option<String>,
    target_key: Option<String>,
    target_remote_id: Option<String>,
    image_id: Uuid,
    sha256: Option<String>,
    source_signature: Option<String>,
    status: String,
    error: Option<String>,
}
async fn job(state: &AppState, id: Uuid) -> ApiResult<Job> {
    sqlx::query_as("SELECT * FROM file_jobs WHERE id=$1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
pub async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<serde_json::Value>>> {
    administrator(&headers, &state).await?;
    let rows = sqlx::query_scalar("SELECT to_jsonb(j) || jsonb_build_object('total',(SELECT count(*) FROM file_job_items WHERE job_id=j.id),'completed',(SELECT count(*) FROM file_job_items WHERE job_id=j.id AND status='completed'),'failed',(SELECT count(*) FROM file_job_items WHERE job_id=j.id AND status='failed')) FROM file_jobs j ORDER BY created_at DESC LIMIT 30").fetch_all(&state.pool).await.map_err(internal)?;
    Ok(Json(rows))
}
pub async fn details(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<super::Page>,
) -> ApiResult<Json<Vec<Item>>> {
    administrator(&headers, &state).await?;
    Ok(Json(sqlx::query_as("SELECT * FROM file_job_items WHERE job_id=$1 ORDER BY (status='failed') DESC,source_key LIMIT 48 OFFSET $2").bind(id).bind(offset(page.page)?).fetch_all(&state.pool).await.map_err(internal)?))
}
#[derive(Deserialize)]
pub struct Migration {
    source_id: Uuid,
    target_id: Uuid,
}
async fn check_job_conflict<'a>(
    db: impl sqlx::PgExecutor<'a>,
    kind: &str,
    source: Uuid,
    target: Uuid,
) -> ApiResult<()> {
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM file_jobs WHERE status IN ('queued','running') AND
            (($3='migration' AND kind IN ('migration','cleanup') AND
              (source_id IN ($1,$2) OR target_id IN ($1,$2)))
             OR (kind='cleanup' AND source_id=$1 AND target_id=$2)))",
    )
    .bind(source)
    .bind(target)
    .bind(kind)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    if active {
        return Err(conflict("所选存储目录已有正在执行的迁移或清理任务"));
    }
    Ok(())
}
pub async fn migrate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Migration>,
) -> ApiResult<Json<serde_json::Value>> {
    administrator(&headers, &state).await?;
    let _guard = state.storage.topology.write().await;
    let source = storage::by_id(&state, input.source_id).await?;
    let target = storage::by_id(&state, input.target_id).await?;
    if source.id == target.id {
        return Err(bad("源目录与目标目录不能相同"));
    }
    if !target.enabled {
        return Err(bad("目标存储已停用"));
    }
    check_job_conflict(&state.pool, "migration", source.id, target.id).await?;
    let needed:i64=sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes),0)::bigint FROM images WHERE storage_id=$1 AND deleted_at IS NULL").bind(source.id).fetch_one(&state.pool).await.map_err(internal)?;
    source.backend(&state).await?;
    let available = target.backend(&state).await?.probe().await?.available_bytes;
    if available.is_some_and(|bytes| bytes < DISK_RESERVE + needed as u64) {
        return Err(bad("目标空间不足以完成迁移并保留安全余量"));
    }
    let id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(internal)?;
    target.check_quota(&mut tx, needed).await?;
    sqlx::query("INSERT INTO file_jobs(id,kind,source_id,target_id) VALUES($1,'migration',$2,$3)")
        .bind(id)
        .bind(source.id)
        .bind(target.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("INSERT INTO file_job_items(id,job_id,source_key,source_remote_id,target_key,image_id) SELECT gen_random_uuid(),$1,object_key,remote_id,object_key,id FROM images WHERE storage_id=$2 AND deleted_at IS NULL")
        .bind(id).bind(source.id).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query(
        "UPDATE settings SET upload_dir=$1,default_storage_id=$3 WHERE default_storage_id=$2",
    )
    .bind(&target.path)
    .bind(source.id)
    .bind(target.id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(serde_json::json!({"id":id})))
}
pub async fn retry(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    let _write = state.storage.topology.write().await;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let original: Job =
        sqlx::query_as("SELECT * FROM file_jobs WHERE id=$1 AND status='failed' FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(|| bad("只有失败任务可以重试"))?;
    if original.kind != "import" {
        let source = original
            .source_id
            .ok_or_else(|| bad("任务的源存储已移除"))?;
        let target = original
            .target_id
            .ok_or_else(|| bad("任务的目标存储已移除"))?;
        check_job_conflict(&mut *tx, &original.kind, source, target).await?;
    }
    sqlx::query("UPDATE file_jobs SET status='queued' WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query(
        "UPDATE file_job_items SET status='queued',error=NULL WHERE job_id=$1 AND status='failed'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
pub async fn cleanup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(parent): Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    administrator(&headers, &state).await?;
    let _write = state.storage.topology.write().await;
    let original = job(&state, parent).await?;
    if original.status != "completed" || original.kind != "migration" {
        return Err(bad("仅可清理已完成迁移的旧副本"));
    }
    let id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(internal)?;
    if let (Some(source), Some(target)) = (original.source_id, original.target_id) {
        check_job_conflict(&mut *tx, "cleanup", source, target).await?;
    }
    sqlx::query("INSERT INTO file_jobs(id,kind,source_id,target_id) VALUES($1,'cleanup',$2,$3)")
        .bind(id)
        .bind(original.source_id)
        .bind(original.target_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let items = sqlx::query("INSERT INTO file_job_items(id,job_id,source_key,image_id,sha256,source_signature,source_remote_id,target_key,target_remote_id)
                    SELECT gen_random_uuid(),$1,source_key,image_id,sha256,source_signature,source_remote_id,target_key,target_remote_id FROM file_job_items
                    WHERE job_id=$2 AND status='completed' AND sha256 IS NOT NULL AND NOT source_cleaned")
        .bind(id).bind(parent).execute(&mut *tx).await.map_err(internal)?;
    if items.rows_affected() == 0 {
        return Err(bad("该迁移任务的旧副本已清理完毕"));
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(serde_json::json!({"id":id})))
}
#[derive(Deserialize, Default)]
pub struct CandidatePage {
    page: Option<usize>,
    per_page: Option<usize>,
    q: Option<String>,
}
impl CandidatePage {
    fn response(&self, enabled: bool, mut files: Vec<Candidate>) -> serde_json::Value {
        if let Some(q) = self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            let q = q.to_lowercase();
            files.retain(|f| f.key.to_lowercase().contains(&q));
        }
        let total = files.len();
        let total_bytes: u64 = files.iter().map(|f| f.size).sum();
        let page = self.page.unwrap_or(1).max(1);
        let per_page = self.per_page.unwrap_or(200).clamp(1, 1000);
        let start = (page - 1).saturating_mul(per_page).min(total);
        serde_json::json!({"enabled":enabled,"total":total,"total_bytes":total_bytes,
            "page":page,"per_page":per_page,"items":&files[start..(start + per_page).min(total)]})
    }
}
pub async fn candidates(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(page): Query<CandidatePage>,
) -> ApiResult<Json<serde_json::Value>> {
    administrator(&headers, &state).await?;
    let Some(root) = state.import_dir.clone() else {
        return Ok(Json(page.response(false, Vec::new())));
    };
    let max = UploadLimits::load(&state).await?.max_image_bytes as u64;
    let items =
        tokio::task::spawn_blocking(move || root.open()?.scan(max).map_err(storage::io_error))
            .await
            .map_err(internal)??;
    Ok(Json(page.response(true, items)))
}
pub async fn albums(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Album>>> {
    administrator(&headers, &state).await?;
    Ok(Json(
        sqlx::query_as(
            "SELECT id,name,description,parent_id,default_storage_id,cover_image_id FROM albums WHERE user_id=$1 ORDER BY name,id",
        )
        .bind(id)
        .fetch_all(&state.pool)
        .await
        .map_err(internal)?,
    ))
}
#[derive(Deserialize)]
pub struct Import {
    user_id: Uuid,
    album_id: Option<Uuid>,
    #[serde(default)]
    is_public: bool,
    #[serde(default)]
    files: Vec<Candidate>,
    import_all: Option<bool>,
    legacy_prefix: Option<String>,
}
pub async fn import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Import>,
) -> ApiResult<Json<serde_json::Value>> {
    administrator(&headers, &state).await?;
    let root = state
        .import_dir
        .clone()
        .ok_or_else(|| bad("未配置待导入目录"))?;
    let all = input.import_all.unwrap_or(false);
    if !all && (input.files.is_empty() || input.files.len() > 1000) {
        return Err(bad("每批选择 1–1000 张图片"));
    }
    let prefix = input
        .legacy_prefix
        .as_deref()
        .map(account::normalize_legacy_prefix)
        .transpose()
        .map_err(bad)?;
    let max = UploadLimits::load(&state).await?.max_image_bytes as u64;
    let candidates =
        tokio::task::spawn_blocking(move || root.open()?.scan(max).map_err(storage::io_error))
            .await
            .map_err(internal)??;
    let files = if all {
        if candidates.is_empty() {
            return Err(bad("待导入目录中没有候选文件"));
        }
        candidates
    } else {
        let mut known: HashMap<_, _> = candidates
            .into_iter()
            .map(|f| (f.key, f.signature))
            .collect();
        for file in &input.files {
            if known.remove(&file.key).as_ref() != Some(&file.signature) {
                return Err(bad("文件已变化、重复或不在待导入目录，请重新扫描"));
            }
        }
        input.files
    };
    if let Some(prefix) = &prefix {
        for file in &files {
            account::validate_legacy_key(&format!("{prefix}/{}", file.key))
                .map_err(|msg| bad(&format!("{}：{msg}", file.key)))?;
        }
    }
    let id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND NOT disabled) AND ($2::uuid IS NULL OR EXISTS(SELECT 1 FROM albums WHERE id=$2 AND user_id=$1))").bind(input.user_id).bind(input.album_id).fetch_one(&mut *tx).await.map_err(internal)?;
    if !valid {
        return Err(bad("用户已禁用、不存在或相册归属错误"));
    }
    sqlx::query(
        "INSERT INTO file_jobs(id,kind,user_id,album_id,is_public,legacy_prefix,import_all) VALUES($1,'import',$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(input.user_id)
    .bind(input.album_id)
    .bind(input.is_public)
    .bind(prefix)
    .bind(input.import_all)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    for batch in files.chunks(2000) {
        let (keys, signatures): (Vec<_>, Vec<_>) = batch
            .iter()
            .map(|f| (f.key.as_str(), f.signature.as_str()))
            .unzip();
        sqlx::query("INSERT INTO file_job_items(id,job_id,source_key,image_id,source_signature)
            SELECT gen_random_uuid(),$1,key,gen_random_uuid(),signature FROM unnest($2::text[],$3::text[]) AS f(key,signature)")
            .bind(id).bind(keys).bind(signatures).execute(&mut *tx).await.map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(serde_json::json!({"id":id})))
}
async fn process(state: &AppState, j: &Job, item: &Item) -> ApiResult<()> {
    let current =
        sqlx::query_as::<_, ImageRow>("SELECT * FROM images WHERE id=$1").bind(item.image_id);
    if j.kind == "import" {
        if let Some(row) = current
            .fetch_optional(&state.pool)
            .await
            .map_err(internal)?
        {
            if row.deleted_at.is_none() {
                return Ok(());
            }
            remove_file_record(state, &row).await?;
        }
        let root = state
            .import_dir
            .clone()
            .ok_or_else(|| bad("未配置待导入目录"))?;
        let max = UploadLimits::load(state).await?.max_image_bytes as u64;
        let root_path = root.path.clone();
        let source_key = item.source_key.clone();
        let (bytes, signature) = tokio::task::spawn_blocking(move || {
            root.open()?
                .get_bounded(&source_key, max)
                .map_err(storage::io_error)
        })
        .await
        .map_err(internal)??;
        if item.source_signature.as_deref() != Some(&signature) {
            return Err(bad("源文件已变化，请重新扫描后创建导入任务"));
        }
        let user = j.user_id.ok_or_else(|| bad("任务缺少用户"))?;
        let hash = storage::hash(&bytes);
        let input = AdminImportQuery {
            user_id: user,
            album_id: j.album_id,
            is_public: Some(j.is_public),
            original_name: std::path::Path::new(&item.source_key)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            legacy_key: j
                .legacy_prefix
                .as_ref()
                .map(|prefix| format!("{prefix}/{}", item.source_key)),
            import_key: j.legacy_prefix.is_none().then(|| {
                storage::hash(
                    format!("{}\0{}\0{}\0{}", root_path, item.source_key, user, hash).as_bytes(),
                )
            }),
            defer_thumbnail: Some(true),
        };
        let (_, row) = input
            .import(state, item.image_id, bytes.into(), hash)
            .await?;
        sqlx::query("UPDATE file_job_items SET image_id=$1 WHERE id=$2")
            .bind(row.id)
            .bind(item.id)
            .execute(&state.pool)
            .await
            .map_err(internal)?;
        return Ok(());
    }
    let _topology = state.storage.topology.read().await;
    let current = current
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?;
    let source = storage::by_id(state, j.source_id.ok_or_else(|| bad("任务缺少源存储"))?).await?;
    let target = storage::by_id(state, j.target_id.ok_or_else(|| bad("任务缺少目标存储"))?).await?;
    let src = source.backend(state).await?;
    let dst = target.backend(state).await?;
    let key = item
        .target_key
        .as_deref()
        .ok_or_else(|| bad("迁移任务缺少目标对象键"))?;
    if j.kind == "cleanup" {
        let originals: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT m.id,m.source_cleaned FROM file_job_items m JOIN file_jobs j ON j.id=m.job_id
             WHERE j.kind='migration' AND j.source_id=$1 AND j.target_id=$2 AND m.image_id=$3
               AND m.source_key=$4 AND m.sha256=$5 AND m.source_signature IS NOT DISTINCT FROM $6 AND m.target_key=$7 AND m.source_remote_id IS NOT DISTINCT FROM $8 AND m.target_remote_id IS NOT DISTINCT FROM $9",
        )
        .bind(source.id)
        .bind(target.id)
        .bind(item.image_id)
        .bind(&item.source_key)
        .bind(&item.sha256)
        .bind(&item.source_signature).bind(key).bind(&item.source_remote_id).bind(&item.target_remote_id)
        .fetch_all(&state.pool)
        .await
        .map_err(internal)?;
        if originals.is_empty() {
            return Err(bad("找不到清理任务对应的迁移条目"));
        }
        let outstanding: Vec<Uuid> = originals
            .into_iter()
            .filter_map(|(id, cleaned)| (!cleaned).then_some(id))
            .collect();
        if outstanding.is_empty() {
            return Ok(());
        }
        let expected = item.sha256.clone().ok_or_else(|| bad("缺少校验值"))?;
        if let Some(row) = &current {
            if row.storage_id == source.id && row.object_key == item.source_key {
                return Err(bad("文件仍在源位置，拒绝清理"));
            }
            let actual = if row.storage_id == target.id {
                object_hash(&dst, &row.object_key, row.remote_id.as_deref(), None).await?
            } else {
                let backend = storage::by_id(state, row.storage_id)
                    .await?
                    .backend(state)
                    .await?;
                object_hash(&backend, &row.object_key, row.remote_id.as_deref(), None).await?
            };
            if actual != row.content_hash.as_deref().unwrap_or(&expected) {
                return Err(bad("当前存储校验失败，保留旧副本"));
            }
        }
        delete_copy(
            &src,
            &item.source_key,
            item.source_remote_id.as_deref(),
            &expected,
            item.source_signature.as_deref(),
        )
        .await?;
        sqlx::query("UPDATE file_job_items SET source_cleaned=TRUE WHERE id=ANY($1)")
            .bind(outstanding)
            .execute(&state.pool)
            .await
            .map_err(internal)?;
        return Ok(());
    }
    let Some(row) = current.filter(|r| r.deleted_at.is_none()) else {
        return Ok(());
    };
    if row.storage_id == target.id {
        if row.object_key == key
            && row.remote_id == item.target_remote_id
            && item.sha256.as_deref()
                == Some(&object_hash(&dst, key, row.remote_id.as_deref(), None).await?)
        {
            return Ok(());
        }
        return Err(bad("已切换文件的对象或校验值不匹配"));
    }
    if row.storage_id != source.id
        || row.object_key != item.source_key
        || row.remote_id != item.source_remote_id
    {
        return Err(bad("文件位置已改变，请重新创建迁移任务"));
    }
    if !target.enabled {
        return Err(bad("目标存储已停用"));
    }
    let stat = src
        .stat(&item.source_key, item.source_remote_id.as_deref())
        .await?
        .ok_or_else(missing)?;
    if stat.size != row.size_bytes as u64 {
        return Err(bad("源文件大小已变化"));
    }
    if state.staging_dir.available().map_err(storage::io_error)? < DISK_RESERVE + stat.size {
        return Err(bad("暂存空间不足"));
    }
    let temp = storage::staged_file(state)?;
    let (file, path) = temp.into_parts();
    let mut output = tokio::fs::File::from_std(file);
    let hash = object_hash(
        &src,
        &item.source_key,
        item.source_remote_id.as_deref(),
        Some(&mut output),
    )
    .await?;
    output.flush().await.map_err(storage::io_error)?;
    drop(output);
    if row.content_hash.as_ref().is_some_and(|v| *v != hash)
        || item.sha256.as_ref().is_some_and(|v| *v != hash)
    {
        return Err(bad("源文件校验失败或自上次尝试后发生变化"));
    }
    sqlx::query("UPDATE file_job_items SET sha256=$1,source_signature=$2 WHERE id=$3")
        .bind(&hash)
        .bind(stat.version)
        .bind(item.id)
        .execute(&state.pool)
        .await
        .map_err(internal)?;
    let remote = if dst
        .stat(key, item.target_remote_id.as_deref())
        .await?
        .is_some()
    {
        if object_hash(&dst, key, item.target_remote_id.as_deref(), None).await? != hash {
            return Err(conflict("目标已有不同内容的文件"));
        }
        item.target_remote_id.clone()
    } else {
        dst.put_new(
            key,
            &PayloadSource::StagedFile {
                path: path.to_path_buf(),
                len: stat.size,
                sha256: hash,
            },
            &row.content_type,
        )
        .await?
        .remote_id
    };
    let mut tx = state.pool.begin().await.map_err(internal)?;
    sqlx::query("SELECT id FROM storage_locations WHERE id=$1 FOR UPDATE")
        .bind(target.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    target.check_quota(&mut tx, row.size_bytes).await?;
    let switched=sqlx::query("UPDATE images SET storage_id=$1,storage_root=$2,object_key=$3,remote_id=$4 WHERE id=$5 AND storage_id=$6 AND deleted_at IS NULL AND content_hash IS NOT DISTINCT FROM $7")
        .bind(target.id).bind(&target.path).bind(key).bind(&remote).bind(row.id).bind(source.id).bind(&row.content_hash).execute(&mut *tx).await.map_err(internal)?;
    if switched.rows_affected() != 1 {
        return Err(conflict("迁移期间文件已变化，未切换存储位置"));
    }
    sqlx::query("UPDATE file_job_items SET target_remote_id=$1 WHERE id=$2")
        .bind(remote)
        .bind(item.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}
async fn object_hash(
    backend: &StorageBackend,
    key: &str,
    remote: Option<&str>,
    mut output: Option<&mut tokio::fs::File>,
) -> ApiResult<String> {
    let stream = backend.get_stream(key, remote, None).await?;
    let size = stream.total_size;
    let mut chunks = stream.body.into_data_stream();
    let mut sha = Sha256::new();
    let mut len = 0;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(internal)?;
        if let Some(out) = output.as_mut() {
            out.write_all(&chunk).await.map_err(storage::io_error)?;
        }
        sha.update(&chunk);
        len += chunk.len() as u64;
    }
    if len != size {
        return Err(bad("读取期间文件大小已变化"));
    }
    Ok(hex::encode(sha.finalize()))
}
async fn delete_copy(
    backend: &StorageBackend,
    key: &str,
    remote: Option<&str>,
    expected: &str,
    version: Option<&str>,
) -> ApiResult<()> {
    if let Some(stat) = backend.stat(key, remote).await? {
        if version.is_some_and(|v| stat.version.as_deref() != Some(v))
            || object_hash(backend, key, remote, None).await? != expected
        {
            return Err(bad("迁移副本已变化，拒绝删除"));
        }
        backend.delete(key, remote).await?;
    }
    Ok(())
}
pub async fn worker(
    state: Arc<AppState>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<()> {
    sqlx::query("UPDATE file_job_items SET status='queued' WHERE status='running'")
        .execute(&state.pool)
        .await?;
    sqlx::query("UPDATE file_jobs SET status='queued' WHERE status='running'")
        .execute(&state.pool)
        .await?;
    loop {
        if *stop.borrow() {
            break;
        }
        let result = step(&state).await;
        match result {
            Ok(true) => {
                tokio::task::yield_now().await;
                continue;
            }
            Err(error) => tracing::error!(?error, "file job worker failed"),
            _ => (),
        }
        tokio::select! {_=stop.changed()=>(),_=tokio::time::sleep(std::time::Duration::from_secs(1))=>()}
    }
    Ok(())
}
async fn step(state: &AppState) -> ApiResult<bool> {
    let j:Option<Job>=sqlx::query_as("SELECT * FROM file_jobs WHERE status IN ('queued','running') ORDER BY created_at,id LIMIT 1").fetch_optional(&state.pool).await.map_err(internal)?;
    let Some(j) = j else { return Ok(false) };
    sqlx::query("UPDATE file_jobs SET status='running' WHERE id=$1")
        .bind(j.id)
        .execute(&state.pool)
        .await
        .map_err(internal)?;
    let item:Option<Item>=sqlx::query_as("SELECT * FROM file_job_items WHERE job_id=$1 AND status IN ('queued','running') ORDER BY source_key LIMIT 1").bind(j.id).fetch_optional(&state.pool).await.map_err(internal)?;
    if let Some(item) = item {
        sqlx::query("UPDATE file_job_items SET status='running' WHERE id=$1")
            .bind(item.id)
            .execute(&state.pool)
            .await
            .map_err(internal)?;
        let error = process(state, &j, &item).await.err();
        let stop = j.kind == "import"
            && error.as_ref().is_some_and(|e| {
                e.0.is_server_error()
                    || matches!(
                        e.0,
                        StatusCode::UNAUTHORIZED
                            | StatusCode::FORBIDDEN
                            | StatusCode::PAYLOAD_TOO_LARGE
                    )
            });
        sqlx::query("WITH finished AS (UPDATE file_job_items SET status=$1,error=$2 WHERE id=$3 RETURNING job_id)
            UPDATE file_jobs SET status='failed' FROM finished WHERE file_jobs.id=finished.job_id AND $4")
            .bind(if error.is_some() {
                "failed"
            } else {
                "completed"
            })
            .bind(error.map(|e| e.1))
            .bind(item.id)
            .bind(stop)
            .execute(&state.pool)
            .await
            .map_err(internal)?;
    } else {
        sqlx::query("UPDATE file_jobs SET status=CASE WHEN EXISTS(SELECT 1 FROM file_job_items WHERE job_id=$1 AND status='failed') THEN 'failed' ELSE 'completed' END WHERE id=$1").bind(j.id).execute(&state.pool).await.map_err(internal)?;
    }
    Ok(true)
}
pub async fn remove_copies(state: &AppState, row: &ImageRow) -> ApiResult<()> {
    let copies:Vec<(Uuid,String,Option<String>,String)>=sqlx::query_as("SELECT DISTINCT obj.id,obj.key,obj.remote,i.sha256 FROM file_job_items i JOIN file_jobs j ON j.id=i.job_id
        CROSS JOIN LATERAL (VALUES(j.source_id,i.source_key,i.source_remote_id),(j.target_id,i.target_key,i.target_remote_id)) obj(id,key,remote)
        WHERE j.kind='migration' AND i.image_id=$1 AND i.sha256 IS NOT NULL AND NOT i.source_cleaned AND obj.id IS NOT NULL")
        .bind(row.id).fetch_all(&state.pool).await.map_err(internal)?;
    for (id, key, remote, hash) in copies {
        if row.storage_id == id && row.object_key == key && row.remote_id == remote {
            continue;
        }
        let backend = storage::by_id(state, id).await?.backend(state).await?;
        delete_copy(&backend, &key, remote.as_deref(), &hash, None).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase2_candidate_page_counts_before_slicing() {
        let files = || {
            (0..5102)
                .map(|i| Candidate {
                    key: format!("{}-{i:05}.jpg", if i % 2 == 0 { "Photo" } else { "Cover" }),
                    size: 20,
                    signature: i.to_string(),
                })
                .collect()
        };
        let first = CandidatePage::default().response(true, files());
        assert_eq!(first["total"], 5102);
        assert_eq!(first["items"].as_array().unwrap().len(), 200);
        let page = CandidatePage {
            page: Some(3),
            per_page: Some(1500),
            q: Some("PHOTO".into()),
        };
        let last = page.response(true, files());
        assert_eq!(last["per_page"], 1000);
        assert_eq!(last["total"], 2551);
        assert_eq!(last["total_bytes"], 51020);
        assert_eq!(last["items"].as_array().unwrap().len(), 551);
        assert_eq!(last["items"][0]["key"], "Photo-04000.jpg");
    }
}
