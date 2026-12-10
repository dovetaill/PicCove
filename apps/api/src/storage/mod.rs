use super::*;
use axum::body::Body;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{io, path::Path as FsPath, sync::Weak};
use tokio::sync::OwnedSemaphorePermit;

pub mod crypto;
mod ftp;
mod gdrive;
mod local;
pub mod oauth;
mod onedrive;
mod openlist;
mod s3;
mod sftp;
#[cfg(test)]
#[path = "tests/support.rs"]
mod test_support;
mod webdav;
pub use crypto::MasterKey;
pub use local::{hash, signature, Candidate, Directory, Location};
pub use sftp::sftp_host_key;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum StorageKind {
    #[default]
    Local,
    Sftp,
    Openlist,
    Webdav,
    Ftp,
    S3,
    Gdrive,
    Onedrive,
}
impl StorageKind {
    fn is_cloud(self) -> bool {
        matches!(self, Self::Gdrive | Self::Onedrive)
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Sftp => "sftp",
            Self::Openlist => "openlist",
            Self::Webdav => "webdav",
            Self::Ftp => "ftp",
            Self::S3 => "s3",
            Self::Gdrive => "gdrive",
            Self::Onedrive => "onedrive",
        }
    }
    fn category(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Sftp | Self::Openlist | Self::Webdav | Self::Ftp => "remote_server",
            Self::S3 => "object_storage",
            Self::Gdrive | Self::Onedrive => "cloud_drive",
        }
    }
    fn provider(self) -> &'static str {
        match self {
            Self::Local => "local_fs",
            Self::Sftp => "openssh_sftp",
            Self::Webdav => "webdav_generic",
            Self::Openlist => "openlist_v3",
            Self::Ftp => "ftp_plain",
            Self::S3 => "custom_s3",
            Self::Gdrive => "google_drive",
            Self::Onedrive => "microsoft_onedrive",
        }
    }
}

#[derive(Clone)]
pub enum PayloadSource {
    Memory {
        bytes: Bytes,
        sha256: String,
    },
    StagedFile {
        path: PathBuf,
        len: u64,
        sha256: String,
    },
}
impl PayloadSource {
    pub fn len(&self) -> u64 {
        match self {
            Self::Memory { bytes, .. } => bytes.len() as u64,
            Self::StagedFile { len, .. } => *len,
        }
    }
    async fn chunks(
        &self,
    ) -> Result<
        impl futures_util::Stream<Item = io::Result<Bytes>> + Unpin + Send + 'static,
        StorageError,
    > {
        use futures_util::future::Either;
        Ok(match self {
            Self::Memory { bytes, .. } => {
                let mut bytes = bytes.clone();
                Either::Left(futures_util::stream::iter(std::iter::from_fn(move || {
                    (!bytes.is_empty()).then(|| Ok(bytes.split_to(bytes.len().min(TRANSFER_CHUNK))))
                })))
            }
            Self::StagedFile { .. } => Either::Right(tokio_util::io::ReaderStream::with_capacity(
                self.open_reader().await?,
                TRANSFER_CHUNK,
            )),
        })
    }
    async fn open_reader(
        &self,
    ) -> Result<
        impl tokio::io::AsyncRead + tokio::io::AsyncSeek + Unpin + Send + 'static,
        StorageError,
    > {
        use tokio_util::either::Either;
        Ok(match self {
            Self::Memory { bytes, .. } => Either::Left(Cursor::new(bytes.clone())),
            Self::StagedFile { path, len, .. } => {
                let file = tokio::fs::File::open(path).await?;
                if file.metadata().await?.len() != *len {
                    return Err(remote_error("上传期间数据源大小已变化"));
                }
                Either::Right(file)
            }
        })
    }
    async fn reqwest_body(&self) -> Result<reqwest::Body, StorageError> {
        Ok(reqwest::Body::wrap_stream(self.chunks().await?))
    }
    async fn write_to(
        &self,
        writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> Result<(), StorageError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut reader = self.open_reader().await?;
        let mut buf = vec![0; TRANSFER_CHUNK];
        let mut written = 0;
        loop {
            let n = reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n]).await?;
            written += n as u64;
        }
        if written != self.len() {
            return Err(StorageError::Unavailable("上传期间数据源大小已变化".into()));
        }
        Ok(())
    }
    pub fn hash(&self) -> &str {
        match self {
            Self::Memory { sha256, .. } | Self::StagedFile { sha256, .. } => sha256,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end_inclusive: u64,
}
pub fn parse_range(header: &str, total: u64) -> Option<ByteRange> {
    let (unit, spec) = header.trim().split_once('=')?;
    if total == 0 || !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (from, to) = spec.split_once('-')?;
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| {
            s.bytes().fold(0u64, |n, b| {
                n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
            })
        })
    };
    let (start, end_inclusive) = if from.is_empty() {
        let suffix = number(to)?;
        if suffix == 0 {
            return None;
        }
        (total.saturating_sub(suffix), total - 1)
    } else {
        let start = number(from)?;
        let end = if to.is_empty() {
            total - 1
        } else {
            number(to)?.min(total - 1)
        };
        if start > end {
            return None;
        }
        (start, end)
    };
    Some(ByteRange {
        start,
        end_inclusive,
    })
}
pub struct ObjectStream {
    pub total_size: u64,
    pub content_length: u64,
    pub range: Option<ByteRange>,
    pub body: Body,
}
pub struct ObjectStat {
    pub size: u64,
    pub version: Option<String>,
}
pub struct StoredObject {
    pub remote_id: Option<String>,
}
pub struct ProbeStats {
    pub available_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}
#[derive(Debug, Clone)]
pub enum StorageError {
    NotFound,
    Conflict,
    AuthExpired,
    QuotaExceeded,
    BadConfig(String),
    Unavailable(String),
}
impl From<io::Error> for StorageError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::AlreadyExists => Self::Conflict,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::QuotaExceeded,
            _ => Self::Unavailable(crypto::redact_secrets(&e.to_string())),
        }
    }
}
impl From<tokio::task::JoinError> for StorageError {
    fn from(e: tokio::task::JoinError) -> Self {
        tracing::error!(error=%e, "storage worker failed");
        Self::Unavailable("存储工作线程异常".into())
    }
}
impl From<StorageError> for ApiError {
    fn from(e: StorageError) -> Self {
        match e {
            StorageError::NotFound => missing(),
            StorageError::Conflict => conflict("目标文件已存在或已变化"),
            StorageError::AuthExpired => bad("存储授权已过期，请重新授权"),
            StorageError::QuotaExceeded => quota_exceeded("存储空间或配额不足"),
            StorageError::BadConfig(s) => bad(&s),
            StorageError::Unavailable(s) => {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, format!("存储不可用：{s}"))
            }
        }
    }
}
fn mount_error(e: io::Error) -> StorageError {
    tracing::warn!(error=%e, "local storage operation failed");
    StorageError::BadConfig("存储不可用、文件已变化或访问被拒绝，请检查挂载及目录权限".into())
}
pub fn io_error(e: io::Error) -> ApiError {
    mount_error(e).into()
}

type ObjectWriters = Arc<std::sync::Mutex<HashMap<(Uuid, Uuid), Weak<Mutex<()>>>>>;

pub struct RemoteAccess {
    location: Uuid,
    permit: Arc<OwnedSemaphorePermit>,
    writers: ObjectWriters,
}
impl RemoteAccess {
    // A deterministic staging name must only have one writer, even across two backend handles.
    async fn lock_object(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut writers = self.writers.lock().expect("remote object writer mutex");
            writers.retain(|_, w| w.strong_count() > 0);
            let entry = writers
                .entry((self.location, object_part_id(key)))
                .or_default();
            entry.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(Mutex::new(()));
                *entry = Arc::downgrade(&lock);
                lock
            })
        };
        lock.lock_owned().await
    }
}

pub struct StorageCoordinator {
    s3_client: reqwest::Client,
    webdav_client: reqwest::Client,
    pub topology: RwLock<()>,
    oauth: oauth::Manager,
    google_folders: gdrive::Folders,
    openlist: openlist::Cache,
    object_writers: ObjectWriters,
    slots: Mutex<HashMap<Uuid, Weak<Semaphore>>>,
    // A live upload holds its own lease across publication, including slow disk writes.
    uploads: std::sync::Mutex<HashMap<Uuid, Weak<()>>>,
}
impl Default for StorageCoordinator {
    fn default() -> Self {
        let client = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
        };
        Self {
            s3_client: client()
                .read_timeout(RESPONSE_IDLE)
                .build()
                .expect("S3 HTTP client"),
            webdav_client: client().build().expect("WebDAV HTTP client"),
            topology: Default::default(),
            oauth: Default::default(),
            google_folders: Default::default(),
            openlist: Default::default(),
            object_writers: Default::default(),
            slots: Default::default(),
            uploads: Default::default(),
        }
    }
}
impl StorageCoordinator {
    pub fn upload_lease(&self, id: Uuid) -> Arc<()> {
        let mut uploads = self.uploads.lock().expect("upload lease mutex");
        uploads.retain(|_, v| v.strong_count() > 0);
        let lease = Arc::new(());
        uploads.insert(id, Arc::downgrade(&lease));
        lease
    }
    pub fn uploading(&self, id: Uuid) -> bool {
        self.uploads
            .lock()
            .expect("upload lease mutex")
            .get(&id)
            .is_some_and(|v| v.strong_count() > 0)
    }
    async fn permit(
        &self,
        id: Uuid,
        kind: StorageKind,
    ) -> Result<Arc<OwnedSemaphorePermit>, StorageError> {
        let semaphore = {
            let mut slots = self.slots.lock().await;
            slots.retain(|_, v| v.strong_count() > 0);
            if let Some(sem) = slots.get(&id).and_then(Weak::upgrade) {
                sem
            } else {
                let limit = match kind {
                    StorageKind::Local => 8,
                    StorageKind::Sftp | StorageKind::Ftp => 3,
                    StorageKind::Gdrive | StorageKind::Onedrive => 2,
                    _ => 4,
                };
                let sem = Arc::new(Semaphore::new(limit));
                slots.insert(id, Arc::downgrade(&sem));
                sem
            }
        };
        Ok(Arc::new(semaphore.acquire_owned().await.map_err(|_| {
            StorageError::Unavailable("存储已停止接受请求".into())
        })?))
    }
}
#[derive(Clone, FromRow)]
pub struct StorageLocation {
    pub id: Uuid,
    pub kind: StorageKind,
    provider: String,
    config: Value,
    credentials_cipher: Option<Vec<u8>>,
    pub path: Option<String>,
    pub identity: String,
    pub enabled: bool,
    pub max_bytes: Option<i64>,
    pub allow_user_select: bool,
    health_status: String,
    delivery_mode: String,
    public_base_url: Option<String>,
}
impl StorageLocation {
    fn local(&self) -> Result<Location, StorageError> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| StorageError::BadConfig("存储位置缺少本机目录".into()))?;
        Ok(Location {
            path,
            identity: self.identity.clone(),
        })
    }
    pub async fn backend(&self, state: &AppState) -> Result<StorageBackend, StorageError> {
        let permit = state.storage.permit(self.id, self.kind).await?;
        if self.kind == StorageKind::Local {
            let loc = self.local()?;
            let dir = tokio::task::spawn_blocking(move || loc.open()).await??;
            return Ok(StorageBackend::Local {
                dir: Arc::new(dir),
                permit,
            });
        }
        let access = RemoteAccess {
            location: self.id,
            permit,
            writers: state.storage.object_writers.clone(),
        };
        let credentials = || {
            self.credentials_cipher
                .as_deref()
                .map(|data| state.master_key.decrypt(self.id, self.kind, data))
                .transpose()
                .map_err(|e| StorageError::BadConfig(e.1))
                .map(|v| v.unwrap_or(Value::Null))
        };
        match self.kind {
            StorageKind::Gdrive | StorageKind::Onedrive if self.health_status == "auth_expired" => {
                Err(StorageError::AuthExpired)
            }
            StorageKind::Gdrive => Ok(StorageBackend::Gdrive(
                gdrive::GDriveBackend::new(state, self)?,
                access,
            )),
            StorageKind::Onedrive => Ok(StorageBackend::Onedrive(
                onedrive::OneDriveBackend::new(state, self)?,
                access,
            )),
            StorageKind::S3 => Ok(StorageBackend::S3(
                s3::S3Backend::new(
                    state.storage.s3_client.clone(),
                    &self.provider,
                    &self.config,
                    &credentials()?,
                )?,
                access,
            )),
            StorageKind::Openlist => Ok(StorageBackend::Openlist(
                state
                    .storage
                    .openlist
                    .get(self.id, &self.config, &credentials()?)?,
                access,
            )),
            StorageKind::Sftp => Ok(StorageBackend::Sftp(
                sftp::SftpBackend::new(&self.config, &credentials()?)?,
                access,
            )),
            StorageKind::Webdav => Ok(StorageBackend::Webdav(
                webdav::WebdavBackend::new(
                    state.storage.webdav_client.clone(),
                    &self.config,
                    &credentials()?,
                )?,
                access,
            )),
            StorageKind::Ftp => Ok(StorageBackend::Ftp(
                ftp::FtpBackend::new(&self.provider, &self.config, &credentials()?)?,
                access,
            )),
            StorageKind::Local => unreachable!(),
        }
    }
    pub async fn check_quota(&self, conn: &mut PgConnection, additional: i64) -> ApiResult<()> {
        if let Some(max) = self.max_bytes {
            let used:i64=sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes),0)::bigint FROM images WHERE storage_id=$1 AND (deleted_at IS NULL OR upload_state='uploading')")
                .bind(self.id).fetch_one(conn).await.map_err(internal)?;
            if additional > max.saturating_sub(used) {
                return Err(StorageError::QuotaExceeded.into());
            }
        }
        Ok(())
    }
}

pub enum StorageBackend {
    Gdrive(gdrive::GDriveBackend, RemoteAccess),
    Onedrive(onedrive::OneDriveBackend, RemoteAccess),
    S3(s3::S3Backend, RemoteAccess),
    Openlist(Arc<openlist::OpenlistBackend>, RemoteAccess),
    Sftp(sftp::SftpBackend, RemoteAccess),
    Webdav(webdav::WebdavBackend, RemoteAccess),
    Ftp(ftp::FtpBackend, RemoteAccess),
    Local {
        dir: Arc<Directory>,
        permit: Arc<OwnedSemaphorePermit>,
    },
}
// A restarted upload or migration can find its partial copy again using the physical key.
fn object_part_id(key: &str) -> Uuid {
    Uuid::from_bytes(
        Sha256::digest(key.as_bytes())[..16]
            .try_into()
            .expect("SHA-256 prefix"),
    )
}
const TRANSFER_CHUNK: usize = 256 * 1024;
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn read_block(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    size: u64,
) -> Result<Bytes, StorageError> {
    use tokio::io::AsyncReadExt;
    let mut bytes = vec![0; size as usize];
    reader.read_exact(&mut bytes).await?;
    Ok(bytes.into())
}

fn remote_error(e: impl std::fmt::Display) -> StorageError {
    StorageError::Unavailable(crypto::redact_secrets(&e.to_string()))
}

fn required<'a>(value: &'a Value, field: &str) -> Result<&'a str, StorageError> {
    value[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| StorageError::BadConfig(format!("存储配置或凭据缺少 {field}")))
}

fn config_or<'a, T: Deserialize<'a>>(
    config: &'a Value,
    field: &str,
    default: T,
) -> Result<T, StorageError> {
    match config.get(field) {
        Some(value) => T::deserialize(value)
            .map_err(|_| StorageError::BadConfig(format!("存储配置 {field} 格式无效"))),
        None => Ok(default),
    }
}

fn remote_root(root: &str) -> Result<String, StorageError> {
    if root.contains('\\') || root.chars().any(char::is_control) {
        return Err(StorageError::BadConfig("远端目录包含非法字符".into()));
    }
    remote_path(root).map_err(|e| StorageError::BadConfig(e.1))
}

fn join_remote_path(root: &str, key: &str) -> Result<String, StorageError> {
    if key.split('/').any(|p| matches!(p, "" | "." | ".."))
        || key.contains('\\')
        || key.chars().any(char::is_control)
    {
        return Err(StorageError::BadConfig("远端对象路径包含非法路径段".into()));
    }
    Ok(format!(
        "{}/{}",
        remote_root(root)?.trim_end_matches('/'),
        key
    ))
}

fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .filter(|(i, _)| *i > 0)
        .map(|(i, _)| &path[..i])
}

fn part_path(path: &str, key: &str) -> String {
    let (parent, _) = path.rsplit_once('/').expect("absolute remote path");
    format!("{parent}/.piccove-{}.part", object_part_id(key))
}

struct RemoteEndpoint {
    host: String,
    port: u16,
    username: String,
    root: String,
}
impl RemoteEndpoint {
    fn new(config: &Value, default_port: u16) -> Result<Self, StorageError> {
        let port = config_or(config, "port", default_port)?;
        if port == 0 {
            return Err(StorageError::BadConfig("远端端口无效".into()));
        }
        Ok(Self {
            host: required(config, "host")?.to_owned(),
            port,
            username: required(config, "username")?.to_owned(),
            root: remote_root(config_or(config, "root_path", "/")?)?,
        })
    }
}

fn check_read_limit(size: u64, max: Option<u64>) -> Result<(), StorageError> {
    if max.is_some_and(|limit| size > limit) {
        return Err(StorageError::BadConfig("文件超过读取上限".into()));
    }
    Ok(())
}

const RESPONSE_IDLE: Duration = Duration::from_secs(120);

pub(super) fn uri_encode(s: &str) -> String {
    use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
    const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(s, ENCODE).to_string()
}

async fn control_bytes(response: reqwest::Response) -> Result<Bytes, StorageError> {
    let mut bytes = bytes::BytesMut::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = tokio::time::timeout(RESPONSE_IDLE, chunks.next())
        .await
        .map_err(remote_error)?
    {
        let chunk = chunk.map_err(|e| remote_error(e.without_url()))?;
        if chunk.len() > TRANSFER_CHUNK - bytes.len() {
            return Err(remote_error("远端控制响应超过读取上限"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes.freeze())
}

fn length(r: &reqwest::Response) -> Option<u64> {
    r.headers()
        .get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}
fn content_range(r: &reqwest::Response) -> Option<(ByteRange, u64)> {
    let value = r.headers().get(header::CONTENT_RANGE)?.to_str().ok()?;
    let (interval, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = interval.split_once('-')?;
    Some((
        ByteRange {
            start: start.parse().ok()?,
            end_inclusive: end.parse().ok()?,
        },
        total.parse().ok()?,
    ))
}

fn http_object_stream(
    protocol: &str,
    response: reqwest::Response,
    known_size: Option<u64>,
    range: Option<ByteRange>,
    max: Option<u64>,
) -> Result<ObjectStream, StorageError> {
    use futures_util::TryStreamExt;
    let (total, skip) = match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            let (received, total) = content_range(&response)
                .ok_or_else(|| remote_error(format!("{protocol} Content-Range 无效")))?;
            let wanted = range_length(total, range)?;
            if range != Some(received) || length(&response).is_some_and(|n| n != wanted) {
                return Err(remote_error(format!("{protocol} 返回的字节区间与请求不符")));
            }
            (total, 0)
        }
        StatusCode::OK => (
            length(&response)
                .or(known_size)
                .ok_or_else(|| remote_error("远端未返回文件长度"))?,
            range.map_or(0, |r| r.start),
        ),
        s => return Err(remote_error(format!("下载失败 HTTP {s}"))),
    };
    if known_size.is_some_and(|size| size != total) {
        return Err(StorageError::Conflict);
    }
    check_read_limit(total, max)?;
    let reader = tokio_util::io::StreamReader::new(
        response
            .bytes_stream()
            .map_err(|e| io::Error::other(e.without_url())),
    );
    reader_stream(reader, total, range, skip, |_| async { Ok(()) })
}

fn range_length(total: u64, range: Option<ByteRange>) -> Result<u64, StorageError> {
    match range {
        Some(r) if r.start <= r.end_inclusive && r.end_inclusive < total => {
            Ok(r.end_inclusive - r.start + 1)
        }
        Some(_) => Err(StorageError::Conflict),
        None => Ok(total),
    }
}

// Closing the HTTP body also cancels a blocked upstream read and drops its protocol session.
fn reader_stream<R, F, Fut>(
    mut reader: R,
    total_size: u64,
    range: Option<ByteRange>,
    skip: u64,
    finish: F,
) -> Result<ObjectStream, StorageError>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = io::Result<()>> + Send,
{
    use tokio::io::AsyncReadExt;
    let content_length = range_length(total_size, range)?;
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::spawn(async move {
        let transfer = async {
            if skip > 0
                && tokio::io::copy(&mut (&mut reader).take(skip), &mut tokio::io::sink()).await?
                    != skip
            {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "远端响应提前结束",
                ));
            }
            let mut remaining = content_length;
            let mut last = None;
            while remaining > 0 {
                let mut buf = vec![0; remaining.min(TRANSFER_CHUNK as u64) as usize];
                reader.read_exact(&mut buf).await?;
                remaining -= buf.len() as u64;
                let bytes = Bytes::from(buf);
                if remaining == 0 {
                    last = Some(bytes);
                } else if tx.send(Ok(bytes)).await.is_err() {
                    return Ok(());
                }
            }
            finish(reader).await?;
            if let Some(bytes) = last {
                let _ = tx.send(Ok(bytes)).await;
            }
            Ok(())
        };
        tokio::select! {
            _ = tx.closed() => (),
            result = transfer => if let Err(e) = result { let _ = tx.send(Err(e)).await; }
        }
    });
    Ok(ObjectStream {
        total_size,
        content_length,
        range,
        body: Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)),
    })
}
impl StorageBackend {
    async fn lock_remote_object(&self, key: &str) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        match self {
            Self::Sftp(_, access)
            | Self::Ftp(_, access)
            | Self::Webdav(_, access)
            | Self::S3(_, access)
            | Self::Gdrive(_, access)
            | Self::Onedrive(_, access)
            | Self::Openlist(_, access) => Some(access.lock_object(key).await),
            Self::Local { .. } => None,
        }
    }
    pub async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
        content_type: &str,
    ) -> Result<StoredObject, StorageError> {
        let _writer = self.lock_remote_object(key).await;
        let dir = match self {
            Self::Gdrive(b, _) => return b.put_new(key, source, content_type).await,
            Self::Onedrive(b, _) => return b.put_new(key, source, content_type).await,
            Self::S3(b, _) => return b.put_new(key, source, content_type).await,
            Self::Openlist(b, _) => return b.put_new(key, source, content_type).await,
            Self::Sftp(b, _) => return b.put_new(key, source).await,
            Self::Webdav(b, _) => return b.put_new(key, source, content_type).await,
            Self::Ftp(b, _) => return b.put_new(key, source).await,
            Self::Local { dir, .. } => dir,
        };
        let (dir, key, source) = (dir.clone(), key.to_owned(), source.clone());
        tokio::task::spawn_blocking(move || -> Result<_, StorageError> {
            if dir.available()? < DISK_RESERVE + source.len() {
                return Err(StorageError::QuotaExceeded);
            }
            let item = object_part_id(&key);
            let digest = match &source {
                PayloadSource::Memory { bytes, .. } => {
                    dir.install_verified(&key, &bytes[..], item, false)
                }
                PayloadSource::StagedFile { path, .. } => {
                    dir.write_from_path_verified(&key, path, item, false)
                }
            }?;
            if digest != source.hash() {
                dir.remove(&key)?;
                return Err(StorageError::Conflict);
            }
            Ok(StoredObject { remote_id: None })
        })
        .await?
    }
    pub async fn get_stream(
        &self,
        key: &str,
        remote_id: Option<&str>,
        range: Option<ByteRange>,
    ) -> Result<ObjectStream, StorageError> {
        self.open_stream(key, remote_id, range, None).await
    }
    async fn open_stream(
        &self,
        key: &str,
        remote_id: Option<&str>,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let (mut stream, permit) = match self {
            Self::Gdrive(b, access) => (
                b.get_stream(key, remote_id, range, max).await?,
                &access.permit,
            ),
            Self::Onedrive(b, access) => (
                b.get_stream(key, remote_id, range, max).await?,
                &access.permit,
            ),
            Self::S3(b, access) => (b.get_stream(key, range, max).await?, &access.permit),
            Self::Openlist(b, access) => (b.get_stream(key, range, max).await?, &access.permit),
            Self::Sftp(b, access) => (b.get_stream(key, range, max).await?, &access.permit),
            Self::Webdav(b, access) => (b.get_stream(key, range, max).await?, &access.permit),
            Self::Ftp(b, access) => (b.get_stream(key, range, max).await?, &access.permit),
            Self::Local { dir, permit } => {
                let (dir, key) = (dir.clone(), key.to_owned());
                (
                    tokio::task::spawn_blocking(move || dir.open_range_stream(&key, range))
                        .await??,
                    permit,
                )
            }
        };
        stream.body = Body::from_stream(futures_util::stream::try_unfold(
            (stream.body.into_data_stream(), permit.clone()),
            |(mut chunks, permit)| async move {
                match chunks.next().await {
                    Some(Ok(bytes)) => Ok(Some((bytes, (chunks, permit)))),
                    Some(Err(e)) => Err(e),
                    None => Ok(None),
                }
            },
        ));
        Ok(stream)
    }
    pub async fn get_bounded(
        &self,
        key: &str,
        remote_id: Option<&str>,
        max: u64,
    ) -> Result<Vec<u8>, StorageError> {
        let Self::Local { dir, .. } = self else {
            let stream = self.open_stream(key, remote_id, None, Some(max)).await?;
            let mut bytes = Vec::with_capacity(stream.content_length as usize);
            let mut chunks = stream.body.into_data_stream();
            while let Some(chunk) = chunks.next().await {
                bytes.extend_from_slice(&chunk.map_err(remote_error)?);
            }
            if bytes.len() as u64 != stream.content_length {
                return Err(remote_error("远端响应提前结束"));
            }
            return Ok(bytes);
        };
        let (dir, key) = (dir.clone(), key.to_owned());
        Ok(
            tokio::task::spawn_blocking(move || dir.get_bounded(&key, max))
                .await??
                .0,
        )
    }
    pub async fn stat(
        &self,
        key: &str,
        remote_id: Option<&str>,
    ) -> Result<Option<ObjectStat>, StorageError> {
        let dir = match self {
            Self::Gdrive(b, _) => return b.stat(key, remote_id).await,
            Self::Onedrive(b, _) => return b.stat(key, remote_id).await,
            Self::S3(b, _) => return b.stat(key).await,
            Self::Openlist(b, _) => return b.stat(key).await,
            Self::Sftp(b, _) => return b.stat(key).await,
            Self::Webdav(b, _) => return b.stat(key).await,
            Self::Ftp(b, _) => return b.stat(key).await,
            Self::Local { dir, .. } => dir,
        };
        let (dir, key) = (dir.clone(), key.to_owned());
        match tokio::task::spawn_blocking(move || dir.stat(&key)).await? {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    pub async fn delete(&self, key: &str, remote_id: Option<&str>) -> Result<(), StorageError> {
        let _writer = self.lock_remote_object(key).await;
        let dir = match self {
            Self::Gdrive(b, _) => return b.delete(key, remote_id).await,
            Self::Onedrive(b, _) => return b.delete(key, remote_id).await,
            Self::S3(b, _) => return b.delete(key).await,
            Self::Openlist(b, _) => return b.delete(key).await,
            Self::Sftp(b, _) => return b.delete(key).await,
            Self::Webdav(b, _) => return b.delete(key).await,
            Self::Ftp(b, _) => return b.delete(key).await,
            Self::Local { dir, .. } => dir,
        };
        let (dir, key) = (dir.clone(), key.to_owned());
        Ok(tokio::task::spawn_blocking(move || {
            dir.remove(&key)?;
            let part =
                FsPath::new(&key).with_file_name(format!(".piccove-{}.part", object_part_id(&key)));
            dir.remove(part.to_str().expect("UTF-8 object key"))
        })
        .await??)
    }
    pub async fn probe(&self) -> Result<ProbeStats, StorageError> {
        let Self::Local { dir, .. } = self else {
            let key = format!(".piccove-probe-{}", Uuid::new_v4());
            let bytes = Bytes::from_static(b"piccove probe");
            let source = PayloadSource::Memory {
                sha256: hash(&bytes),
                bytes: bytes.clone(),
            };
            let stored = self
                .put_new(&key, &source, "application/octet-stream")
                .await?;
            let result = self
                .get_bounded(&key, stored.remote_id.as_deref(), source.len())
                .await
                .and_then(|read| {
                    if read == bytes {
                        Ok(())
                    } else {
                        Err(StorageError::Unavailable("探针回读内容不匹配".into()))
                    }
                });
            let cleanup = self.delete(&key, stored.remote_id.as_deref()).await;
            if let Err(e) = &cleanup {
                tracing::warn!(error=?e, "remote probe cleanup failed");
            }
            result.and(cleanup)?;
            return match self {
                Self::Gdrive(b, _) => b.capacity().await,
                Self::Onedrive(b, _) => b.capacity().await,
                Self::Sftp(b, _) => b.capacity().await,
                Self::Webdav(b, _) => b.capacity().await,
                Self::Ftp(..) | Self::S3(..) | Self::Openlist(..) => Ok(ProbeStats {
                    available_bytes: None,
                    total_bytes: None,
                }),
                Self::Local { .. } => unreachable!(),
            };
        };
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || {
            dir.probe()?;
            Ok(ProbeStats {
                available_bytes: Some(dir.available()?),
                total_bytes: Some(fs2::total_space(dir.fd_path())?),
            })
        })
        .await?
    }
}
pub async fn by_id(state: &AppState, id: Uuid) -> ApiResult<StorageLocation> {
    sqlx::query_as("SELECT * FROM storage_locations WHERE id=$1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
pub async fn stat_image(state: &AppState, row: &ImageRow) -> ApiResult<Option<ObjectStat>> {
    by_id(state, row.storage_id)
        .await?
        .backend(state)
        .await?
        .stat(&row.object_key, row.remote_id.as_deref())
        .await
        .map_err(Into::into)
}
pub async fn stream_image(
    state: &AppState,
    row: &ImageRow,
    range: Option<ByteRange>,
) -> ApiResult<ObjectStream> {
    by_id(state, row.storage_id)
        .await?
        .backend(state)
        .await?
        .get_stream(&row.object_key, row.remote_id.as_deref(), range)
        .await
        .map_err(Into::into)
}
pub async fn read_image_bounded(state: &AppState, row: &ImageRow) -> ApiResult<Vec<u8>> {
    if row.media_kind != "image" {
        return Err(bad("该操作仅支持图片"));
    }
    by_id(state, row.storage_id)
        .await?
        .backend(state)
        .await?
        .get_bounded(
            &row.object_key,
            row.remote_id.as_deref(),
            (row.size_bytes as u64).min(MAX_IMAGE_BYTES),
        )
        .await
        .map_err(Into::into)
}
pub async fn redirect_image(state: &AppState, row: &ImageRow) -> ApiResult<Option<String>> {
    let record=sqlx::query("SELECT kind,provider,config,credentials_cipher,public_base_url,delivery_mode FROM storage_locations WHERE id=$1")
        .bind(row.storage_id).fetch_one(&state.pool).await.map_err(internal)?;
    match record.get::<&str, _>("delivery_mode") {
        "proxy" => Ok(None),
        "public_cdn_redirect" => {
            let base = record
                .get::<Option<&str>, _>("public_base_url")
                .ok_or_else(|| bad("缺少公开访问地址"))?;
            let mut url = public_url(base)?;
            let kind: StorageKind = record.get("kind");
            let config: Value = record.get("config");
            let prefix = if kind == StorageKind::S3 {
                remote_path(config["prefix"].as_str().unwrap_or(""))?
            } else {
                String::new()
            };
            let trimmed_base = url.path().trim_matches('/').to_owned();
            let trimmed_prefix = prefix.trim_matches('/');
            let mut segments = url.path_segments_mut().expect("HTTP URL has a path");
            segments.pop_if_empty();
            if !trimmed_prefix.is_empty()
                && !(trimmed_base == trimmed_prefix
                    || trimmed_base.ends_with(&format!("/{trimmed_prefix}")))
            {
                segments.extend(trimmed_prefix.split('/'));
            }
            segments.extend(row.object_key.split('/'));
            drop(segments);
            Ok(Some(url.into()))
        }
        "presigned_redirect" => {
            let kind: StorageKind = record.get("kind");
            if kind != StorageKind::S3 {
                return Err(bad("预签名仅支持 S3 存储"));
            }
            let cipher = record
                .get::<Option<&[u8]>, _>("credentials_cipher")
                .ok_or_else(|| bad("预签名缺少存储凭据"))?;
            let keys = state.master_key.decrypt(row.storage_id, kind, cipher)?;
            s3::S3Config::new(record.get("provider"), &record.get("config"), &keys)?
                .presign_get(&row.object_key, Utc::now(), 300)
                .map(Some)
                .map_err(Into::into)
        }
        _ => Err(bad("存储分发方式无效")),
    }
}

fn local_name(path: &str) -> String {
    if path == "/data/uploads" {
        "本机默认存储 (/data/uploads)".into()
    } else {
        format!("本机挂载目录 ({path})")
    }
}
pub async fn initialize(state: &AppState) -> anyhow::Result<()> {
    let root = state
        .upload_dir
        .to_str()
        .context("UPLOAD_DIR 路径须为 UTF-8")?;
    let mut tx = state.pool.begin().await?;
    let paths:Vec<String>=sqlx::query_scalar("SELECT storage_root FROM images WHERE storage_root IS NOT NULL UNION SELECT upload_dir FROM settings WHERE upload_dir IS NOT NULL UNION SELECT $1::text")
        .bind(root).fetch_all(&mut *tx).await?;
    for path in paths {
        if state
            .import_dir
            .as_ref()
            .is_some_and(|r| overlaps(FsPath::new(&path), FsPath::new(&r.path)))
        {
            bail!("导入目录与存储目录重叠：{path}");
        }
        let registered: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM storage_locations WHERE kind='local' AND path=$1)",
        )
        .bind(&path)
        .fetch_one(&mut *tx)
        .await?;
        if !registered {
            let identity = Directory::open(FsPath::new(&path))
                .and_then(|d| d.identity())
                .with_context(|| format!("请挂载历史存储目录：{path}"))?;
            sqlx::query("INSERT INTO storage_locations(id,path,identity,name) VALUES($1,$2,$3,$4)")
                .bind(Uuid::new_v4())
                .bind(&path)
                .bind(identity)
                .bind(local_name(&path))
                .execute(&mut *tx)
                .await?;
        }
    }
    sqlx::query("UPDATE images i SET storage_id=s.id,storage_root=s.path FROM storage_locations s WHERE i.storage_id IS NULL AND s.kind='local' AND s.path=COALESCE(i.storage_root,$1)").bind(root).execute(&mut *tx).await?;
    sqlx::query("UPDATE settings t SET default_storage_id=s.id FROM storage_locations s WHERE t.default_storage_id IS NULL AND s.kind='local' AND s.path=COALESCE(t.upload_dir,$1)").bind(root).execute(&mut *tx).await?;
    tx.commit().await?;
    for entry in std::fs::read_dir(state.staging_dir.fd_path())? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".upload-") && name.ends_with(".part") && entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
pub fn staged_file(state: &AppState) -> ApiResult<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".upload-")
        .suffix(".part")
        .tempfile_in(state.staging_dir.fd_path())
        .map_err(io_error)
}
fn overlaps(a: &FsPath, b: &FsPath) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
const SELECTABLE: &str = "l.enabled AND ($1 OR l.allow_user_select OR l.id=s.default_storage_id)";
pub async fn upload_location(
    conn: &mut PgConnection,
    user: &User,
    preferred: Option<Uuid>,
) -> ApiResult<StorageLocation> {
    sqlx::query_as(&format!("SELECT l.* FROM storage_locations l CROSS JOIN settings s WHERE l.id=COALESCE($2,s.default_storage_id) AND {SELECTABLE} FOR UPDATE OF l"))
        .bind(user.is_admin).bind(preferred).fetch_optional(conn).await.map_err(internal)?.ok_or_else(||bad("存储位置不存在、已停用或无权选择"))
}
pub async fn check_binding(
    conn: &mut PgConnection,
    user: &User,
    id: Option<Uuid>,
) -> ApiResult<()> {
    if let Some(id) = id {
        let allowed:bool=sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM storage_locations l CROSS JOIN settings s WHERE l.id=$2 AND {SELECTABLE})"))
            .bind(user.is_admin).bind(id).fetch_one(conn).await.map_err(internal)?;
        if !allowed {
            return Err(bad("存储位置不存在、已停用或无权选择"));
        }
    }
    Ok(())
}
pub async fn selectable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let rows=sqlx::query(&format!("SELECT l.id,l.kind,l.name,l.provider,l.id=s.default_storage_id AS def FROM storage_locations l CROSS JOIN settings s WHERE {SELECTABLE} ORDER BY l.created_at,l.id"))
        .bind(user.is_admin).fetch_all(&state.pool).await.map_err(internal)?;
    let items:Vec<_>=rows.iter().map(|r| {
        let kind:StorageKind=r.get("kind");json!({"id":r.get::<Uuid,_>("id"),"kind":kind,"category":kind.category(),"name":r.get::<String,_>("name"),"provider":r.get::<String,_>("provider"),"default":r.get::<bool,_>("def")})
    }).collect();
    Ok(Json(json!({"items":items})))
}
pub async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    administrator(&headers, &state).await?;
    let rows=sqlx::query("SELECT l.*,COALESCE(l.id=s.default_storage_id,FALSE) AS def, COALESCE(u.n,0) AS count, COALESCE(u.used,0) AS used_bytes
        FROM storage_locations l CROSS JOIN settings s LEFT JOIN (SELECT storage_id,COUNT(*) n,SUM(size_bytes)::bigint used FROM images WHERE deleted_at IS NULL GROUP BY storage_id) u ON u.storage_id=l.id ORDER BY l.created_at,l.id")
        .fetch_all(&state.pool).await.map_err(internal)?;
    let mut items = Vec::new();
    for r in &rows {
        let loc = StorageLocation::from_row(r).map_err(internal)?;
        let (available, error) = if loc.kind == StorageKind::Local {
            let p = loc.local()?;
            match tokio::task::spawn_blocking(move || p.open()?.available().map_err(io_error))
                .await
                .map_err(internal)?
            {
                Ok(n) => (Some(n as i64), None),
                Err(e) => (None, Some(e.1)),
            }
        } else {
            (
                r.get("cached_available_bytes"),
                r.get::<Option<String>, _>("last_error")
                    .map(|e| crypto::redact_secrets(&e)),
            )
        };
        let auth_mode = match (loc.kind, loc.credentials_cipher.as_deref()) {
            (StorageKind::Sftp | StorageKind::Webdav | StorageKind::Openlist, Some(data)) => {
                credential_auth_mode(loc.kind, &state.master_key.decrypt(loc.id, loc.kind, data)?)
            }
            _ => None,
        };
        let mut item = json!({"id":loc.id,"path":loc.path,"default":r.get::<bool,_>("def"),"count":r.get::<i64,_>("count"),"used_bytes":r.get::<i64,_>("used_bytes"),
            "available_bytes":available,"error":error,"name":r.get::<String,_>("name"),"category":loc.kind.category(),"kind":loc.kind,"provider":r.get::<String,_>("provider"),"config":r.get::<Value,_>("config"),
            "has_credentials":loc.credentials_cipher.is_some(),"auth_mode":auth_mode,"delivery_mode":loc.delivery_mode,"public_base_url":loc.public_base_url,"max_bytes":loc.max_bytes,"allow_user_select":loc.allow_user_select,"enabled":loc.enabled,
            "total_bytes":r.get::<Option<i64>,_>("cached_total_bytes"),"health_status":loc.health_status,"last_latency_ms":r.get::<Option<i32>,_>("last_latency_ms"),"checked_at":r.get::<Option<DateTime<Utc>>,_>("checked_at")});
        if loc.kind == StorageKind::Local && loc.path.as_deref() == Some("/data/uploads") {
            let host = state.host_data_dir.as_deref();
            item["host_path"] =
                json!(host.map(|dir| format!("{}/uploads", dir.trim_end_matches('/'))));
            item["backing_kind"] = json!(if host.is_some() {
                "host_bind"
            } else {
                "docker_volume"
            });
        }
        items.push(item);
    }
    Ok(Json(
        json!({"items":items,"allowed_roots":state.storage_roots,"oauth_redirect_uri":oauth::redirect_uri(&state)}),
    ))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct StorageInput {
    oauth_ticket: Option<String>,
    path: Option<String>,
    name: Option<String>,
    kind: Option<StorageKind>,
    provider: Option<String>,
    config: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    credentials: Option<Option<Value>>,
    delivery_mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    public_base_url: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    max_bytes: Option<Option<i64>>,
    allow_user_select: Option<bool>,
    enabled: Option<bool>,
}
fn public_url(s: &str) -> ApiResult<url::Url> {
    let url = url::Url::parse(s).map_err(|_| bad("公开访问地址无效"))?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad("公开访问地址须为不含凭据与查询串的 HTTP(S) 地址"));
    }
    Ok(url)
}
fn validate_config(value: &Value) -> ApiResult<()> {
    fn plain(v: &Value) -> bool {
        match v {
            Value::Object(map) => map
                .iter()
                .all(|(k, v)| !crypto::sensitive_name(k) && plain(v)),
            Value::Array(a) => a.iter().all(plain),
            Value::String(s) if s.contains("://") => crypto::redact_secrets(s) == *s,
            _ => true,
        }
    }
    if !value.is_object() || !plain(value) {
        return Err(bad(
            "连接配置须为 JSON 对象，敏感字段请使用 credentials 保存",
        ));
    }
    Ok(())
}
fn remote_path(s: &str) -> ApiResult<String> {
    let mut parts = Vec::new();
    for part in s.split('/') {
        match part {
            "" | "." => (),
            ".." => return Err(bad("远端目录不能包含上级路径")),
            p => parts.push(p),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

// Build identities from the connection endpoint and root only. Account secrets and display names may change.
fn remote_identity(kind: StorageKind, provider: &str, config: &Value) -> ApiResult<String> {
    let field = |k: &str| {
        config[k]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| bad(&format!("连接配置缺少 {k}")))
    };
    let key = match kind {
        StorageKind::Local => return Err(bad("本机存储需要目录身份")),
        StorageKind::Sftp | StorageKind::Ftp => {
            let default = if kind == StorageKind::Sftp {
                22
            } else {
                ftp::default_port(provider)?
            };
            let endpoint = RemoteEndpoint::new(config, default)?;
            let address = format!(
                "{}:{}:{}",
                endpoint.host.to_ascii_lowercase(),
                endpoint.port,
                endpoint.root
            );
            if kind == StorageKind::Ftp {
                format!("{provider}:{address}")
            } else {
                address
            }
        }
        StorageKind::Webdav | StorageKind::Openlist => {
            let u = public_url(field("base_url")?)?;
            let root = remote_path(&format!(
                "{}/{}",
                u.path(),
                config["mount_path"].as_str().unwrap_or("")
            ))?;
            format!("{}{root}", u.origin().ascii_serialization())
        }
        StorageKind::S3 => {
            let u = public_url(field("endpoint")?)?;
            format!(
                "{}:{}:{}",
                u.origin().ascii_serialization(),
                field("bucket")?,
                remote_path(config["prefix"].as_str().unwrap_or(""))?
            )
        }
        StorageKind::Gdrive => {
            let drive_id = config["drive_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let root = config["root_folder_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(drive_id)
                .unwrap_or("root");
            let owner = config["account_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(drive_id)
                .unwrap_or("default");
            format!("{owner}:{root}")
        }
        StorageKind::Onedrive => {
            let drive = config["drive_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    config["account_label"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or("me");
            format!(
                "{drive}:{}",
                remote_path(config["root_path"].as_str().unwrap_or("/"))?
            )
        }
    };
    Ok(format!("{}:{key}", kind.as_str()))
}
fn validate_options(
    name: &str,
    kind: StorageKind,
    mode: &str,
    base: Option<&str>,
    max: Option<i64>,
) -> ApiResult<()> {
    if name.trim().is_empty() {
        return Err(bad("存储名称不能为空"));
    }
    if max.is_some_and(|n| n <= 0) {
        return Err(bad("存储软上限须大于零"));
    }
    if let Some(s) = base {
        public_url(s)?;
    }
    match mode {
        "proxy" => Ok(()),
        "public_cdn_redirect" if base.is_some() => Ok(()),
        "presigned_redirect" if kind == StorageKind::S3 => Ok(()),
        _ => Err(bad("分发方式与存储类型或公开地址不匹配")),
    }
}
fn validate_driver(
    storage: &StorageCoordinator,
    kind: StorageKind,
    provider: &str,
    config: &Value,
    credentials: Option<&Value>,
) -> ApiResult<()> {
    let credentials = credentials.unwrap_or(&Value::Null);
    match kind {
        StorageKind::S3 => s3::S3Config::new(provider, config, credentials).map(drop)?,
        StorageKind::Openlist => openlist::Config::new(config, credentials).map(drop)?,
        StorageKind::Sftp => sftp::SftpBackend::new(config, credentials).map(drop)?,
        StorageKind::Webdav => {
            webdav::WebdavBackend::new(storage.webdav_client.clone(), config, credentials)
                .map(drop)?
        }
        StorageKind::Ftp => ftp::FtpBackend::new(provider, config, credentials).map(drop)?,
        StorageKind::Gdrive | StorageKind::Onedrive => oauth::validate(kind, config, credentials)?,
        StorageKind::Local => (),
    }
    Ok(())
}
fn encrypt_credentials(
    state: &AppState,
    id: Uuid,
    kind: StorageKind,
    value: Option<&Value>,
) -> ApiResult<Option<Vec<u8>>> {
    value
        .map(|v| {
            if !v.is_object() {
                return Err(bad("存储凭据须为 JSON 对象"));
            }
            state.master_key.encrypt(id, kind, v)
        })
        .transpose()
}
fn credential_auth_mode(kind: StorageKind, credentials: &Value) -> Option<&'static str> {
    let has = |key: &str| credentials[key].as_str().is_some_and(|s| !s.is_empty());
    match kind {
        StorageKind::Sftp if has("private_key") => Some("private_key"),
        StorageKind::Sftp if has("password") => Some("password"),
        StorageKind::Webdav if has("bearer_token") => Some("bearer_token"),
        StorageKind::Webdav if has("password") => Some("password"),
        StorageKind::Openlist if has("token") => Some("token"),
        StorageKind::Openlist if has("password") => Some("password"),
        _ => None,
    }
}
fn merge_credentials(
    kind: StorageKind,
    credentials: &mut serde_json::Map<String, Value>,
    mut updates: serde_json::Map<String, Value>,
) -> bool {
    updates.retain(|_, v| v.as_str().is_none_or(|s| !s.is_empty()));
    if updates.is_empty() {
        return false;
    }
    let alternate = match kind {
        StorageKind::Sftp => "private_key",
        StorageKind::Webdav => "bearer_token",
        StorageKind::Openlist => "token",
        _ => {
            credentials.extend(updates);
            return true;
        }
    };
    let supplied = |key: &str| {
        updates
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    let password = supplied("password");
    let alternate_supplied = supplied(alternate);
    let clear_passphrase =
        kind == StorageKind::Sftp && (password || (alternate_supplied && !supplied("passphrase")));
    credentials.extend(updates);
    if password {
        credentials.remove(alternate);
    }
    if alternate_supplied {
        credentials.remove("password");
    }
    if clear_passphrase {
        credentials.remove("passphrase");
    }
    true
}
fn location_error(e: sqlx::Error) -> ApiError {
    if e.as_database_error()
        .is_some_and(|e| e.is_unique_violation())
    {
        conflict("该存储目录或远端根路径已登记")
    } else {
        internal(e)
    }
}
pub async fn add(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut input): Json<StorageInput>,
) -> ApiResult<StatusCode> {
    let owner = administrator(&headers, &state).await?.id;
    let _guard = state.storage.topology.write().await;
    let ticket = input.oauth_ticket.take();
    let grant = ticket
        .as_deref()
        .map(|s| oauth::prepare_create(&state, owner, s, &mut input))
        .transpose()?;
    let kind = input.kind.unwrap_or_default();
    let provider = input.provider.as_deref().unwrap_or(kind.provider());
    let config = input.config.unwrap_or_else(|| json!({}));
    validate_config(&config)?;
    let (path, identity) = if kind == StorageKind::Local {
        let path: PathBuf = PathBuf::from(
            input
                .path
                .as_deref()
                .ok_or_else(|| bad("缺少本机目录"))?
                .trim(),
        )
        .components()
        .collect();
        if !state.storage_roots.iter().any(|r| path.starts_with(r)) {
            return Err(bad("目录不在允许的存储根目录内"));
        }
        let roots: Vec<String> =
            sqlx::query_scalar("SELECT path FROM storage_locations WHERE kind='local'")
                .fetch_all(&state.pool)
                .await
                .map_err(internal)?;
        if roots.iter().any(|r| overlaps(&path, FsPath::new(r)))
            || state
                .import_dir
                .as_ref()
                .is_some_and(|r| overlaps(&path, FsPath::new(&r.path)))
        {
            return Err(bad("目录已登记或与现有存储或导入目录重叠"));
        }
        tokio::task::spawn_blocking(move || {
            let dir = Directory::open(&path).map_err(io_error)?;
            dir.probe().map_err(io_error)?;
            Ok::<_, ApiError>((
                Some(
                    path.to_str()
                        .ok_or_else(|| bad("路径必须为 UTF-8"))?
                        .to_owned(),
                ),
                dir.identity().map_err(io_error)?,
            ))
        })
        .await
        .map_err(internal)??
    } else {
        if input.path.is_some() {
            return Err(bad("远端实例请在 config 中设置目录"));
        }
        (None, remote_identity(kind, provider, &config)?)
    };
    let name = input.name.unwrap_or_else(|| {
        path.as_deref()
            .map(local_name)
            .unwrap_or_else(|| provider.into())
    });
    let mode = input.delivery_mode.as_deref().unwrap_or("proxy");
    let base = input.public_base_url.flatten();
    let max = input.max_bytes.flatten();
    validate_options(&name, kind, mode, base.as_deref(), max)?;
    let id = grant.as_ref().map_or_else(Uuid::new_v4, |g| g.0);
    let credentials = input.credentials.flatten();
    validate_driver(
        &state.storage,
        kind,
        provider,
        &config,
        credentials.as_ref(),
    )?;
    let cipher = encrypt_credentials(&state, id, kind, credentials.as_ref())?;
    sqlx::query("INSERT INTO storage_locations(id,path,identity,name,kind,provider,config,credentials_cipher,delivery_mode,public_base_url,max_bytes,allow_user_select,enabled,health_status)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)").bind(id).bind(path).bind(identity).bind(name.trim()).bind(kind).bind(provider).bind(config).bind(cipher)
        .bind(mode).bind(base).bind(max).bind(input.allow_user_select.unwrap_or(false)).bind(input.enabled.unwrap_or(true)).bind(if kind==StorageKind::Local{"ok"}else{"untested"}).execute(&state.pool).await.map_err(location_error)?;
    if let (Some(ticket), Some((_, access, expires))) = (ticket, grant) {
        oauth::finish_create(&state, &ticket, id, access, expires).await;
    }
    Ok(StatusCode::CREATED)
}
pub async fn update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<StorageInput>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    if input.oauth_ticket.is_some() {
        return Err(bad("已有实例请通过绑定 storage_id 的 OAuth 回调重新授权"));
    }
    let _guard = state.storage.topology.write().await;
    let r=sqlx::query("SELECT l.*,l.id=s.default_storage_id AS def FROM storage_locations l CROSS JOIN settings s WHERE l.id=$1").bind(id).fetch_optional(&state.pool).await.map_err(internal)?.ok_or_else(missing)?;
    let loc = StorageLocation::from_row(&r).map_err(internal)?;
    if input.kind.is_some_and(|k| k != loc.kind)
        || input
            .path
            .as_ref()
            .is_some_and(|p| Some(p) != loc.path.as_ref())
    {
        return Err(bad("不能更改已登记实例的类型或本机目录"));
    }
    if input.enabled == Some(false) && r.get::<bool, _>("def") {
        return Err(bad("请先切换默认存储再停用此实例"));
    }
    let name = input.name.unwrap_or_else(|| r.get("name"));
    let mode = input.delivery_mode.unwrap_or(loc.delivery_mode);
    let base = input.public_base_url.unwrap_or(loc.public_base_url);
    let max = input.max_bytes.unwrap_or(loc.max_bytes);
    validate_options(&name, loc.kind, &mode, base.as_deref(), max)?;
    let config = input.config.unwrap_or_else(|| r.get("config"));
    validate_config(&config)?;
    let provider = input.provider.unwrap_or_else(|| r.get("provider"));
    let identity = if loc.kind == StorageKind::Local {
        loc.identity
    } else {
        remote_identity(loc.kind, &provider, &config)?
    };
    let mut token_edit = if loc.kind.is_cloud() {
        Some(state.storage.oauth.edit(id).await)
    } else {
        None
    };
    // A refresh may have rotated the secret between the initial settings read and this lock.
    let old = if let Some(guard) = &token_edit {
        guard.credentials(&state.pool, id).await?
    } else {
        loc.credentials_cipher
    };
    let (cipher, credentials_changed) = match input.credentials {
        None => {
            if loc.kind != StorageKind::Local {
                let credentials = old
                    .as_deref()
                    .map(|data| state.master_key.decrypt(id, loc.kind, data))
                    .transpose()?;
                validate_driver(
                    &state.storage,
                    loc.kind,
                    &provider,
                    &config,
                    credentials.as_ref(),
                )?;
            }
            (old, false)
        }
        Some(None) => {
            let changed = old.is_some();
            validate_driver(&state.storage, loc.kind, &provider, &config, None)?;
            (None, changed)
        }
        Some(Some(Value::Object(updates))) => {
            let mut credentials = match &old {
                Some(v) => state.master_key.decrypt(id, loc.kind, v)?,
                None => json!({}),
            };
            let fields = credentials
                .as_object_mut()
                .ok_or_else(|| bad("存储凭据内容无效"))?;
            let changed = merge_credentials(loc.kind, fields, updates);
            validate_driver(
                &state.storage,
                loc.kind,
                &provider,
                &config,
                Some(&credentials),
            )?;
            let cipher = if changed {
                encrypt_credentials(&state, id, loc.kind, Some(&credentials))?
            } else {
                old
            };
            (cipher, changed)
        }
        Some(Some(_)) => return Err(bad("存储凭据须为 JSON 对象")),
    };
    let cloud_changed = (token_edit.is_some() && credentials_changed) || config != loc.config;
    sqlx::query("UPDATE storage_locations SET name=$2,provider=$3,config=$4,credentials_cipher=$5,delivery_mode=$6,public_base_url=$7,max_bytes=$8,allow_user_select=COALESCE($9,allow_user_select),enabled=COALESCE($10,enabled),identity=$11,last_error=CASE WHEN $12 AND health_status='auth_expired' THEN NULL ELSE last_error END,health_status=CASE WHEN $12 AND health_status='auth_expired' THEN 'untested' ELSE health_status END WHERE id=$1")
        .bind(id).bind(name.trim()).bind(provider).bind(config).bind(cipher).bind(mode).bind(base).bind(max).bind(input.allow_user_select).bind(input.enabled).bind(identity).bind(credentials_changed).execute(&state.pool).await.map_err(location_error)?;
    if let Some(guard) = token_edit.as_mut().filter(|_| cloud_changed) {
        guard.invalidate();
        state.storage.google_folders.remove(id);
    }
    Ok(StatusCode::NO_CONTENT)
}
pub async fn probe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    administrator(&headers, &state).await?;
    let _guard = state.storage.topology.read().await;
    let loc = by_id(&state, id).await?;
    let start = std::time::Instant::now();
    let result = async {
        let s = loc.backend(&state).await?.probe().await?;
        let database_bytes =
            |n: Option<u64>| n.map(i64::try_from).transpose().map_err(remote_error);
        Ok((
            database_bytes(s.available_bytes)?,
            database_bytes(s.total_bytes)?,
        ))
    }
    .await;
    let latency = start.elapsed().as_millis().min(i32::MAX as u128) as i32;
    let (status, avail, total, error) = match &result {
        Ok((available, total)) => ("ok", *available, *total, None),
        Err(e) => (
            if matches!(e, StorageError::AuthExpired) {
                "auth_expired"
            } else {
                "error"
            },
            None,
            None,
            Some(crypto::redact_secrets(&ApiError::from(e.clone()).1)),
        ),
    };
    // A probe that began before a concurrent revocation must not clear that revocation.
    let checked:DateTime<Utc>=sqlx::query_scalar("UPDATE storage_locations SET health_status=$2,cached_available_bytes=$3,cached_total_bytes=$4,last_latency_ms=$5,last_error=$6,checked_at=NOW() WHERE id=$1 AND NOT ($7 AND health_status='auth_expired' AND $2<>'auth_expired') RETURNING checked_at")
        .bind(id).bind(status).bind(avail).bind(total).bind(latency).bind(&error).bind(loc.kind.is_cloud())
        .fetch_optional(&state.pool).await.map_err(internal)?.ok_or(StorageError::AuthExpired)?;
    result?;
    Ok(Json(
        json!({"health_status":status,"available_bytes":avail,"total_bytes":total,"last_latency_ms":latency,"error":error,"checked_at":checked}),
    ))
}
pub async fn select(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    let _guard = state.storage.topology.write().await;
    let loc = by_id(&state, id).await?;
    if !loc.enabled {
        return Err(bad("存储位置已停用"));
    }
    if loc.kind == StorageKind::Local {
        loc.backend(&state).await?.probe().await?;
    }
    sqlx::query("UPDATE settings SET default_storage_id=$1,upload_dir=$2")
        .bind(id)
        .bind(loc.path)
        .execute(&state.pool)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
pub async fn remove(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    let _guard = state.storage.topology.write().await;
    let (default,images,jobs,copies):(bool,bool,bool,bool)=sqlx::query_as("SELECT default_storage_id=$1,
        EXISTS(SELECT 1 FROM images WHERE storage_id=$1),EXISTS(SELECT 1 FROM file_jobs WHERE $1 IN(source_id,target_id) AND status IN('queued','running')),
        EXISTS(SELECT 1 FROM file_jobs j JOIN file_job_items i ON i.job_id=j.id WHERE $1 IN(j.source_id,j.target_id) AND j.kind='migration' AND i.sha256 IS NOT NULL AND NOT i.source_cleaned) FROM settings")
        .bind(id).fetch_one(&state.pool).await.map_err(internal)?;
    if default {
        return Err(bad("不能移除当前默认存储位置"));
    }
    if images {
        return Err(conflict("存储位置仍有托管文件"));
    }
    if jobs {
        return Err(conflict("存储位置仍有正在执行的任务"));
    }
    if copies {
        return Err(conflict("存储位置仍有未清理的迁移副本"));
    }
    if sqlx::query("DELETE FROM storage_locations WHERE id=$1")
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(internal)?
        .rows_affected()
        == 0
    {
        return Err(missing());
    }
    state.storage.openlist.remove(id);
    state.storage.oauth.remove(id);
    state.storage.google_folders.remove(id);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sftp_key_credentials() -> (Value, Value) {
        use russh::keys::{self, ssh_key::private::Ed25519Keypair};
        let key: keys::PrivateKey = Ed25519Keypair::from_seed(&[2; 32]).into();
        let mut encrypted = Vec::new();
        keys::encode_pkcs8_pem_encrypted(&key, b"key-passphrase", 10, &mut encrypted).unwrap();
        let mut plain = Vec::new();
        keys::encode_pkcs8_pem(&key, &mut plain).unwrap();
        (
            json!({"private_key":String::from_utf8(encrypted).unwrap(),"passphrase":"key-passphrase"}),
            json!({"private_key":String::from_utf8(plain).unwrap()}),
        )
    }
    const TEST_HOST_KEY: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    #[test]
    fn storage_update_only_nonempty_credentials_switch_authentication() {
        for (kind, alternate) in [
            (StorageKind::Sftp, "private_key"),
            (StorageKind::Webdav, "bearer_token"),
            (StorageKind::Openlist, "token"),
        ] {
            for (old_key, empty_key) in [("password", alternate), (alternate, "password")] {
                let mut old = json!({old_key:"keep","extra":true});
                if kind == StorageKind::Sftp && old_key == "private_key" {
                    old["passphrase"] = json!("old-passphrase");
                }
                let updates = serde_json::Map::from_iter([
                    (old_key.to_owned(), json!("")),
                    (empty_key.to_owned(), json!("")),
                ]);
                assert!(!merge_credentials(
                    kind,
                    old.as_object_mut().unwrap(),
                    updates
                ));
                assert_eq!(old[old_key], "keep");
                let switch = json!({old_key:"",empty_key:"replacement"});
                assert!(merge_credentials(
                    kind,
                    old.as_object_mut().unwrap(),
                    switch.as_object().unwrap().clone(),
                ));
                assert_eq!(old, json!({empty_key:"replacement","extra":true}));
            }
        }
        let (mut old, plain) = sftp_key_credentials();
        let config = json!({"host":"localhost","username":"owner","host_key":TEST_HOST_KEY});
        sftp::SftpBackend::new(&config, &old).unwrap();
        let mut updates = plain.clone();
        updates["passphrase"] = json!("");
        merge_credentials(
            StorageKind::Sftp,
            old.as_object_mut().unwrap(),
            updates.as_object().unwrap().clone(),
        );
        assert_eq!(old, plain);
        sftp::SftpBackend::new(&config, &old).unwrap();
    }

    #[sqlx::test]
    async fn admin_list_describes_only_the_base_upload_mount(pool: PgPool) {
        let admin = Uuid::new_v4();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO users(id,username,password_hash,is_admin) VALUES($1,'admin','fixture',TRUE)")
            .bind(admin).execute(&mut *tx).await.unwrap();
        let cookie = format!(
            "piccove_session={}",
            issue_session(&mut tx, admin).await.unwrap()
        );
        for (name, path, kind) in [
            ("原片", Some("/data/uploads"), "local"),
            ("外接盘", Some("/other-pictures"), "local"),
            ("云", None, "s3"),
        ] {
            sqlx::query(
                "INSERT INTO storage_locations(id,name,path,kind,identity) VALUES($1,$2,$3,$4,$5)",
            )
            .bind(Uuid::new_v4())
            .bind(name)
            .bind(path)
            .bind(kind)
            .bind(name)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        for host in [None, Some("/mnt/photos/")] {
            let mut state = crate::tests::test_state();
            state.pool = pool.clone();
            state.host_data_dir = host.map(str::to_owned);
            let Json(response) = list(State(Arc::new(state)), headers.clone()).await.unwrap();
            let items = response["items"].as_array().unwrap();
            assert_eq!(items.len(), 3);
            let base = items.iter().find(|item| item["name"] == "原片").unwrap();
            assert_eq!(
                base["host_path"],
                json!(host.map(|_| "/mnt/photos/uploads"))
            );
            assert_eq!(
                base["backing_kind"],
                if host.is_some() {
                    "host_bind"
                } else {
                    "docker_volume"
                }
            );
            for other in items.iter().filter(|item| item["path"] != "/data/uploads") {
                assert!(other.get("host_path").is_none() && other.get("backing_kind").is_none());
            }
        }
    }

    #[sqlx::test]
    async fn storage_update_switches_mutually_exclusive_credentials_through_patch(pool: PgPool) {
        use axum::{handler::Handler, routing::any_service};

        let mut state = crate::tests::test_state();
        state.pool = pool.clone();
        state.origin = "https://photos.example".into();
        let state = Arc::new(state);
        let admin = Uuid::new_v4();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO users(id,username,password_hash,is_admin) VALUES($1,'admin','fixture',TRUE)")
            .bind(admin).execute(&mut *tx).await.unwrap();
        let cookie = format!(
            "piccove_session={}",
            issue_session(&mut tx, admin).await.unwrap()
        );
        tx.commit().await.unwrap();
        let api = any_service(crate::router(state.clone()));
        let request = |method, path: &str, body: Value| {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::ORIGIN, &state.origin)
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            api.clone().call(req, ())
        };
        let (ssh_key, plain) = sftp_key_credentials();
        let sftp = json!({"host":"localhost","username":"owner","host_key":TEST_HOST_KEY});
        let dav = json!({"base_url":"https://example.test/dav","username":"owner"});
        let locations = "/api/v1/storage-locations";
        for (kind, config, alternate) in [
            (StorageKind::Sftp, sftp, ssh_key),
            (
                StorageKind::Webdav,
                dav.clone(),
                json!({"bearer_token":"bearer"}),
            ),
            (StorageKind::Openlist, dav, json!({"token":"token"})),
        ] {
            let mut initial = alternate.clone();
            initial["extra"] = json!("preserved");
            let res = request(
                Method::POST,
                locations,
                json!({"kind":kind,"config":config,"credentials":initial}),
            )
            .await;
            assert_eq!(res.status(), StatusCode::CREATED);
            let loc: StorageLocation =
                sqlx::query_as("SELECT * FROM storage_locations WHERE kind=$1")
                    .bind(kind)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            let path = format!("{locations}/{}", loc.id);
            sqlx::query("UPDATE storage_locations SET health_status='auth_expired',last_error='401 unauthorized' WHERE id=$1")
                .bind(loc.id)
                .execute(&pool)
                .await
                .unwrap();
            let invalid = if kind == StorageKind::Sftp {
                json!({"credentials":{"passphrase":"wrong"}})
            } else {
                json!({"config":{"base_url":"https://example.test/dav"},"credentials":{"password":"needs-username"}})
            };
            for (patch, status) in [
                (json!({"name":"renamed"}), StatusCode::NO_CONTENT),
                (json!({"credentials":{}}), StatusCode::NO_CONTENT),
                (
                    json!({"credentials":{"password":""}}),
                    StatusCode::NO_CONTENT,
                ),
                (invalid, StatusCode::BAD_REQUEST),
            ] {
                assert_eq!(request(Method::PATCH, &path, patch).await.status(), status);
                let unchanged = by_id(&state, loc.id).await.unwrap();
                assert_eq!(unchanged.credentials_cipher, loc.credentials_cipher);
                assert_eq!(unchanged.health_status, "auth_expired");
                let err: Option<String> =
                    sqlx::query_scalar("SELECT last_error FROM storage_locations WHERE id=$1")
                        .bind(loc.id)
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                assert_eq!(err.as_deref(), Some("401 unauthorized"));
            }
            let mut changes = vec![json!({"password":"new-password"}), alternate];
            if kind == StorageKind::Sftp {
                changes.push(plain.clone());
            }
            for mut credentials in changes {
                let res = request(Method::PATCH, &path, json!({"credentials":credentials})).await;
                assert_eq!(res.status(), StatusCode::NO_CONTENT);
                let after = by_id(&state, loc.id).await.unwrap();
                assert_eq!(after.health_status, "untested");
                let err: Option<String> =
                    sqlx::query_scalar("SELECT last_error FROM storage_locations WHERE id=$1")
                        .bind(loc.id)
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                assert_eq!(err, None);
                let saved = state
                    .master_key
                    .decrypt(loc.id, kind, after.credentials_cipher.as_ref().unwrap())
                    .unwrap();
                let expected_mode = credential_auth_mode(kind, &credentials);
                let listed = request(Method::GET, locations, json!({})).await;
                let body = axum::body::to_bytes(listed.into_body(), 64 * 1024)
                    .await
                    .unwrap();
                let listed_json: Value = serde_json::from_slice(&body).unwrap();
                let entry = listed_json["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|item| item["id"] == loc.id.to_string())
                    .unwrap();
                assert_eq!(entry["auth_mode"].as_str(), expected_mode);
                credentials["extra"] = json!("preserved");
                assert_eq!(saved, credentials);
                after.backend(&state).await.unwrap();
            }
        }
    }

    #[test]
    fn presigned_get_matches_the_aws_s3_reference_signature() {
        let config = json!({"endpoint":"https://s3.amazonaws.com","bucket":"examplebucket","region":"us-east-1","path_style":false});
        let keys = json!({"access_key_id":"AKIAIOSFODNN7EXAMPLE","secret_access_key":"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"});
        let url = s3::S3Config::new("aws_s3", &config, &keys)
            .unwrap()
            .presign_get("test.txt", "2013-05-24T00:00:00Z".parse().unwrap(), 86400)
            .unwrap();
        assert!(url.starts_with("https://examplebucket.s3.amazonaws.com/test.txt?"));
        assert!(url.ends_with(
            "X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        ));
    }
    #[test]
    fn single_byte_ranges_cover_open_suffix_overflow_and_empty_object() {
        for (header, start, end) in [
            ("bytes=0-0", 0, 0),
            ("bytes=4-", 4, 9),
            ("bytes=-3", 7, 9),
            ("Bytes=-50", 0, 9),
            ("bytes=6-184467440737095516190", 6, 9),
        ] {
            assert_eq!(
                parse_range(header, 10),
                Some(ByteRange {
                    start,
                    end_inclusive: end
                })
            );
        }
        for bad in [
            "bytes=",
            "bytes=-",
            "bytes=-0",
            "bytes=10-",
            "bytes=9-8",
            "items=1-2",
            "bytes=0-1,4-5",
            "bytes=+0-1",
            "bytes=0 -1",
            "bytes=18446744073709551619-",
        ] {
            assert_eq!(parse_range(bad, 10), None);
        }
        assert_eq!(parse_range("bytes=0-", 0), None);
    }
    #[tokio::test]
    async fn retry_and_delete_recover_only_the_objects_own_partial_copy() {
        let folder = tempfile::tempdir().unwrap();
        let dir = Arc::new(Directory::open(folder.path()).unwrap());
        let key = "2026/12/file.mov";
        let id = object_part_id(key);
        let partial = format!("2026/12/.piccove-{id}.part");
        let other = "2026/12/.piccove-other.part";
        dir.write_new(&partial, b"interrupted").unwrap();
        dir.write_new(other, b"unrelated").unwrap();
        dir.install_verified(key, &b"complete"[..], id, false)
            .unwrap();
        assert!(!folder.path().join(&partial).exists());

        let backend = StorageBackend::Local {
            dir: dir.clone(),
            permit: Arc::new(Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap()),
        };
        backend.delete(key, None).await.unwrap();
        dir.write_new(&partial, b"interrupted before rename")
            .unwrap();
        backend.delete(key, None).await.unwrap();
        assert!(!folder.path().join(key).exists());
        assert!(!folder.path().join(partial).exists());
        assert_eq!(dir.get_bounded(other, 9).unwrap().0, b"unrelated");
    }
    #[tokio::test]
    async fn large_objects_are_streamed_from_the_requested_offset() {
        use std::io::{Seek, SeekFrom, Write};
        let folder = tempfile::tempdir().unwrap();
        let dir = Directory::open(folder.path()).unwrap();
        let mut f = std::fs::File::create(folder.path().join("large")).unwrap();
        f.seek(SeekFrom::Start(3 << 30)).unwrap();
        f.write_all(b"abcd").unwrap();
        assert!(dir.get_bounded("large", 32).is_err());
        let stat = dir.stat("large").unwrap();
        let stream = dir
            .open_range_stream("large", parse_range("bytes=-3", stat.size))
            .unwrap();
        assert_eq!(stream.content_length, 3);
        assert_eq!(
            &axum::body::to_bytes(stream.body, 3).await.unwrap()[..],
            b"bcd"
        );
        assert!(dir
            .open_range_stream(
                "large",
                Some(ByteRange {
                    start: 0,
                    end_inclusive: stat.size
                })
            )
            .is_err());
    }
}
