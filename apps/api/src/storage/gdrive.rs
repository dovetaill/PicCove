use super::*;
use oauth::{
    json_body, location, send, status_error, success, uploaded, with_range, DriveClient, ItemId,
};

const BLOCK: u64 = 8 * MIB;
const FOLDER: &str = "application/vnd.google-apps.folder";
enum Child {
    Folder,
    File,
    Any,
}
type FolderMap = Arc<Mutex<HashMap<String, String>>>;

#[derive(Default)]
pub(super) struct Folders(std::sync::Mutex<HashMap<Uuid, FolderMap>>);
impl Folders {
    fn get(&self, id: Uuid) -> FolderMap {
        self.0
            .lock()
            .expect("Drive folders")
            .entry(id)
            .or_default()
            .clone()
    }
    pub(super) fn remove(&self, id: Uuid) {
        self.0.lock().expect("Drive folders").remove(&id);
    }
}
pub struct GDriveBackend {
    client: DriveClient,
    root: String,
    drive_id: Option<String>,
    folders: FolderMap,
}
impl GDriveBackend {
    pub(super) fn new(state: &AppState, loc: &StorageLocation) -> Result<Self, StorageError> {
        let drive_id = config_or::<Option<String>>(&loc.config, "drive_id", None)?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let root = config_or::<Option<String>>(&loc.config, "root_folder_id", None)?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| drive_id.clone())
            .unwrap_or_else(|| "root".into());
        Ok(Self {
            client: DriveClient::new(state, loc)?,
            root,
            drive_id,
            folders: state.storage.google_folders.get(loc.id),
        })
    }
    async fn find(
        &self,
        parent: &str,
        name: &str,
        child: Child,
    ) -> Result<Option<String>, StorageError> {
        let escape = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
        let mut q = format!(
            "'{}' in parents and name = '{}' and trashed = false",
            escape(parent),
            escape(name)
        );
        match child {
            Child::Folder => q.push_str(&format!(" and mimeType = '{FOLDER}'")),
            Child::File => q.push_str(&format!(" and mimeType != '{FOLDER}'")),
            Child::Any => (),
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            files: Vec<ItemId>,
            next_page_token: Option<String>,
        }
        let mut token = None;
        loop {
            let mut request = self
                .client
                .api(Method::GET, "/drive/v3/files")
                .await?
                .query(&[
                    ("q", q.as_str()),
                    ("includeItemsFromAllDrives", "true"),
                    ("fields", "nextPageToken,files(id)"),
                    ("pageSize", "1"),
                ]);
            if let Some(drive) = &self.drive_id {
                request = request.query(&[("corpora", "drive"), ("driveId", drive)]);
            }
            if let Some(t) = &token {
                request = request.query(&[("pageToken", t)]);
            }
            let page: Page = json_body(send(request).await?).await?;
            if let Some(item) = page.files.into_iter().next() {
                return Ok(Some(item.id));
            }
            token = page.next_page_token;
            if token.is_none() {
                return Ok(None);
            }
        }
    }
    async fn parent(&self, path: &str, create: bool) -> Result<String, StorageError> {
        if path.is_empty() {
            return Ok(self.root.clone());
        }
        let mut cache = self.folders.lock().await;
        let mut id = self.root.clone();
        let mut prefix = String::new();
        for name in path.trim_start_matches('/').split('/') {
            prefix.push('/');
            prefix.push_str(name);
            if let Some(cached) = cache.get(&prefix) {
                id.clone_from(cached);
                continue;
            }
            id = match self.find(&id, name, Child::Folder).await? {
                Some(id) => id,
                None if create => {
                    let request = self
                        .client
                        .api(Method::POST, "/drive/v3/files")
                        .await?
                        .json(&json!({"name":name,"parents":[id],"mimeType":FOLDER}));
                    let item: ItemId = json_body(send(request).await?).await?;
                    item.id
                }
                None => return Err(StorageError::NotFound),
            };
            cache.insert(prefix.clone(), id.clone());
        }
        Ok(id)
    }
    async fn resolve(&self, key: &str, remote: Option<&str>) -> Result<String, StorageError> {
        if let Some(id) = remote {
            return Ok(id.into());
        }
        let path = join_remote_path("/", key)?;
        let (folder, name) = path.rsplit_once('/').expect("absolute object key");
        self.find(&self.parent(folder, false).await?, name, Child::File)
            .await?
            .ok_or(StorageError::NotFound)
    }
    pub(super) async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
        mime: &str,
    ) -> Result<StoredObject, StorageError> {
        let path = join_remote_path("/", key)?;
        let (folder, name) = path.rsplit_once('/').expect("absolute object key");
        let result = async {
            let parent = self.parent(folder, true).await?;
            if self.find(&parent, name, Child::Any).await?.is_some() {
                return Err(StorageError::Conflict);
            }
            let request = self
                .client
                .api(Method::POST, "/upload/drive/v3/files")
                .await?
                .query(&[("uploadType", "resumable")])
                .header("X-Upload-Content-Type", mime)
                .header("X-Upload-Content-Length", source.len())
                .json(&json!({"name":name,"parents":[parent]}));
            location(&success(send(request).await?)?)
        }
        .await;
        if matches!(result, Err(StorageError::NotFound)) {
            self.folders.lock().await.clear();
        }
        self.upload(result?, source, mime).await
    }
    async fn upload(
        &self,
        url: reqwest::Url,
        source: &PayloadSource,
        mime: &str,
    ) -> Result<StoredObject, StorageError> {
        use tokio::io::AsyncSeekExt;
        let total = source.len();
        let mut reader = source.open_reader().await?;
        let mut offset = 0;
        let mut reconciled_at = None;
        loop {
            let bytes = read_block(&mut reader, BLOCK.min(total - offset)).await?;
            let next = offset + bytes.len() as u64;
            let range = if total == 0 {
                "bytes */0".into()
            } else {
                format!("bytes {offset}-{}/{total}", next - 1)
            };
            let request = self
                .client
                .http
                .put(url.clone())
                .header(header::CONTENT_TYPE, mime)
                .header(header::CONTENT_RANGE, range)
                .body(bytes);
            let (response, status_query) = match send(request).await {
                Ok(r) if !r.status().is_server_error() || reconciled_at == Some(offset) => {
                    (r, false)
                }
                Err(e) if reconciled_at == Some(offset) => return Err(e),
                _ => {
                    // A lost reply may already have committed the bytes or the final item.
                    reconciled_at = Some(offset);
                    let query = self
                        .client
                        .http
                        .put(url.clone())
                        .header(header::CONTENT_LENGTH, 0)
                        .header(header::CONTENT_RANGE, format!("bytes */{total}"));
                    (send(query).await?, true)
                }
            };
            if response.status() != StatusCode::PERMANENT_REDIRECT {
                if next < total && response.status().is_success() {
                    return Err(remote_error("Drive 提前结束了上传会话"));
                }
                return uploaded(response).await;
            }
            let received = match response.headers().get(header::RANGE) {
                None => 0,
                Some(value) => value
                    .to_str()
                    .ok()
                    .and_then(|v| v.strip_prefix("bytes=0-"))
                    .and_then(|v| v.parse::<u64>().ok())
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| remote_error("Drive 上传确认区间无效"))?,
            };
            if received < offset
                || received > next
                || received == total
                || (received == offset && !status_query)
            {
                return Err(remote_error("Drive 上传进度与当前分块不符"));
            }
            if received != next {
                // Refill one full aligned block from the confirmed position.
                reader.seek(io::SeekFrom::Start(received)).await?;
            }
            offset = received;
        }
    }
    async fn metadata(&self, id: &str) -> Result<Option<ObjectStat>, StorageError> {
        let request = self
            .client
            .api(Method::GET, &format!("/drive/v3/files/{}", uri_encode(id)))
            .await?
            .query(&[("fields", "id,size,md5Checksum,trashed")]);
        let response = send(request).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let file: Value = json_body(response).await?;
        if file["trashed"] == true {
            return Ok(None);
        }
        Ok(Some(ObjectStat {
            size: required(&file, "size")?.parse().map_err(remote_error)?,
            version: file["md5Checksum"].as_str().map(str::to_owned),
        }))
    }
    pub(super) async fn stat(
        &self,
        key: &str,
        remote: Option<&str>,
    ) -> Result<Option<ObjectStat>, StorageError> {
        match self.resolve(key, remote).await {
            Ok(id) => self.metadata(&id).await,
            Err(StorageError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub(super) async fn get_stream(
        &self,
        key: &str,
        remote: Option<&str>,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let id = self.resolve(key, remote).await?;
        let request = self
            .client
            .api(Method::GET, &format!("/drive/v3/files/{}", uri_encode(&id)))
            .await?
            .query(&[("alt", "media")]);
        let response = success(send(with_range(request, range)).await?)?;
        let size = if response.status() == StatusCode::OK && length(&response).is_none() {
            Some(
                self.metadata(&id)
                    .await?
                    .ok_or(StorageError::NotFound)?
                    .size,
            )
        } else {
            None
        };
        http_object_stream("Google Drive", response, size, range, max)
    }
    pub(super) async fn delete(&self, key: &str, remote: Option<&str>) -> Result<(), StorageError> {
        let id = match self.resolve(key, remote).await {
            Err(StorageError::NotFound) => return Ok(()),
            result => result?,
        };
        let request = self
            .client
            .api(
                Method::DELETE,
                &format!("/drive/v3/files/{}", uri_encode(&id)),
            )
            .await?;
        let status = send(request).await?.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(status_error(status))
        }
    }
    pub(super) async fn capacity(&self) -> Result<ProbeStats, StorageError> {
        let request = self
            .client
            .api(Method::GET, "/drive/v3/about")
            .await?
            .query(&[("fields", "storageQuota")]);
        #[derive(Deserialize)]
        struct Quota {
            limit: Option<String>,
            usage: Option<String>,
        }
        #[derive(Deserialize)]
        struct About {
            #[serde(rename = "storageQuota")]
            quota: Quota,
        }
        let quota = json_body::<About>(send(request).await?).await?.quota;
        let total = quota
            .limit
            .map(|s| s.parse::<u64>())
            .transpose()
            .map_err(remote_error)?;
        let available = match total {
            Some(limit) => {
                let usage = quota
                    .usage
                    .ok_or_else(|| remote_error("Drive 配额响应缺少 usage"))?;
                Some(limit.saturating_sub(usage.parse().map_err(remote_error)?))
            }
            None => None,
        };
        Ok(ProbeStats {
            total_bytes: total,
            available_bytes: available,
        })
    }
}
