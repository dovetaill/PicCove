use super::*;
use oauth::{json_body, location, send, status_error, success, uploaded, with_range, DriveClient};

const SIMPLE_LIMIT: u64 = 4 * MIB;
const BLOCK: u64 = 10 * MIB;

pub struct OneDriveBackend {
    client: DriveClient,
    drive: String,
    root: String,
}
impl OneDriveBackend {
    pub(super) fn new(state: &AppState, loc: &StorageLocation) -> Result<Self, StorageError> {
        let drive = match config_or::<Option<String>>(&loc.config, "drive_id", None)?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            Some(id) => format!("/v1.0/drives/{}", uri_encode(&id)),
            None => "/v1.0/me/drive".into(),
        };
        Ok(Self {
            client: DriveClient::new(state, loc)?,
            drive,
            root: remote_root(
                config_or::<Option<&str>>(&loc.config, "root_path", None)?.unwrap_or("/"),
            )?,
        })
    }
    fn path_item(&self, full: &str) -> String {
        let path = full
            .split('/')
            .map(uri_encode)
            .collect::<Vec<_>>()
            .join("/");
        format!("{}/items/root:{path}:", self.drive)
    }
    fn item(&self, key: &str, remote: Option<&str>) -> Result<String, StorageError> {
        match remote {
            Some(id) => Ok(format!("{}/items/{}", self.drive, uri_encode(id))),
            None => Ok(self.path_item(&join_remote_path(&self.root, key)?)),
        }
    }
    // Most uploads reuse an existing date directory and need only their PUT/POST.
    // Create missing ancestors on the first itemNotFound, including the configured root.
    async fn create_parents(&self, full: &str) -> Result<(), StorageError> {
        let mut parent = format!("{}/items/root", self.drive);
        for path in parents(full) {
            let item = self.path_item(path);
            let lookup = || async {
                send(
                    self.client
                        .api(Method::GET, &item)
                        .await?
                        .query(&[("$select", "id,folder")]),
                )
                .await
            };
            let mut response = lookup().await?;
            if response.status() == StatusCode::NOT_FOUND {
                let name = path.rsplit('/').next().expect("directory name");
                let request = self.client.api(Method::POST,&format!("{parent}/children")).await?
                    .json(&json!({"name":name,"folder":{},"@microsoft.graph.conflictBehavior":"fail"}));
                response = send(request).await?;
                if response.status() == StatusCode::CONFLICT {
                    response = lookup().await?;
                }
            }
            let directory: Value = json_body(response).await?;
            if !directory["folder"].is_object() {
                return Err(StorageError::Conflict);
            }
            parent = format!(
                "{}/items/{}",
                self.drive,
                uri_encode(required(&directory, "id")?)
            );
        }
        Ok(())
    }
    pub(super) async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
        mime: &str,
    ) -> Result<StoredObject, StorageError> {
        let full = join_remote_path(&self.root, key)?;
        let item = self.path_item(&full);
        let simple = source.len() <= SIMPLE_LIMIT;
        let initiate = || async {
            let request = if simple {
                self.client
                    .api(Method::PUT, &format!("{item}/content"))
                    .await?
                    .query(&[("@microsoft.graph.conflictBehavior", "fail")])
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::CONTENT_LENGTH, source.len())
                    .body(source.reqwest_body().await?)
            } else {
                self.client
                    .api(Method::POST, &format!("{item}/createUploadSession"))
                    .await?
                    .json(&json!({"item":{"@microsoft.graph.conflictBehavior":"fail"}}))
            };
            send(request).await
        };
        let mut response = initiate().await?;
        if response.status() == StatusCode::NOT_FOUND && parents(&full).next().is_some() {
            self.create_parents(&full).await?;
            response = initiate().await?;
        }
        if simple {
            return uploaded(response).await;
        }
        #[derive(Deserialize)]
        struct Session {
            #[serde(rename = "uploadUrl")]
            url: String,
        }
        let url = json_body::<Session>(response).await?.url;
        let result = self.upload(&url, source).await;
        if result.is_err() {
            let cancel = send(self.client.http.delete(&url))
                .await
                .and_then(|r| match r.status() {
                    StatusCode::NOT_FOUND | StatusCode::NO_CONTENT => Ok(()),
                    status => Err(status_error(status)),
                });
            if let Err(error) = cancel {
                tracing::warn!(?error, "OneDrive upload session cancellation failed");
            }
        }
        result
    }
    async fn upload(
        &self,
        url: &str,
        source: &PayloadSource,
    ) -> Result<StoredObject, StorageError> {
        let total = source.len();
        let mut reader = source.open_reader().await?;
        let mut start = 0;
        loop {
            let bytes = read_block(&mut reader, BLOCK.min(total - start)).await?;
            let next = start + bytes.len() as u64;
            // uploadUrl authorizes the request. Graph credentials belong only on Graph API calls.
            let request = self
                .client
                .http
                .put(url)
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{}/{total}", next - 1),
                )
                .body(bytes);
            let response = send(request).await?;
            if next == total {
                return uploaded(response).await;
            }
            if response.status() != StatusCode::ACCEPTED {
                return Err(status_error(response.status()));
            }
            #[derive(Deserialize)]
            struct Progress {
                #[serde(rename = "nextExpectedRanges")]
                ranges: Vec<String>,
            }
            let progress: Progress = json_body(response).await?;
            let expected = progress
                .ranges
                .first()
                .and_then(|s| s.split_once('-'))
                .and_then(|(n, _)| n.parse::<u64>().ok());
            if expected != Some(next) {
                return Err(remote_error("OneDrive 上传确认区间与当前分块不符"));
            }
            start = next;
        }
    }
    async fn metadata(&self, item: &str) -> Result<Option<ObjectStat>, StorageError> {
        let request = self
            .client
            .api(Method::GET, item)
            .await?
            .query(&[("$select", "id,size,eTag,deleted")]);
        let response = send(request).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let file: Value = json_body(response).await?;
        if !file["deleted"].is_null() {
            return Ok(None);
        }
        Ok(Some(ObjectStat {
            size: file["size"]
                .as_u64()
                .ok_or_else(|| remote_error("OneDrive 响应缺少文件大小"))?,
            version: file["eTag"].as_str().map(str::to_owned),
        }))
    }
    pub(super) async fn stat(
        &self,
        key: &str,
        remote: Option<&str>,
    ) -> Result<Option<ObjectStat>, StorageError> {
        self.metadata(&self.item(key, remote)?).await
    }
    pub(super) async fn get_stream(
        &self,
        key: &str,
        remote: Option<&str>,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let item = self.item(key, remote)?;
        let request = self
            .client
            .api(Method::GET, &format!("{item}/content"))
            .await?;
        let mut response = send(with_range(request, range)).await?;
        if matches!(
            response.status(),
            StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
        ) {
            // Construct a fresh request containing only the requested byte range.
            let url = location(&response)?;
            response = send(with_range(self.client.http.get(url), range)).await?;
        }
        let response = success(response)?;
        let size = if response.status() == StatusCode::OK && length(&response).is_none() {
            Some(
                self.metadata(&item)
                    .await?
                    .ok_or(StorageError::NotFound)?
                    .size,
            )
        } else {
            None
        };
        http_object_stream("OneDrive", response, size, range, max)
    }
    pub(super) async fn delete(&self, key: &str, remote: Option<&str>) -> Result<(), StorageError> {
        let request = self
            .client
            .api(Method::DELETE, &self.item(key, remote)?)
            .await?;
        match send(request).await?.status() {
            StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            status => Err(status_error(status)),
        }
    }
    pub(super) async fn capacity(&self) -> Result<ProbeStats, StorageError> {
        #[derive(Deserialize)]
        struct Drive {
            quota: Option<Quota>,
        }
        #[derive(Deserialize)]
        struct Quota {
            remaining: Option<u64>,
            total: Option<u64>,
        }
        let request = self
            .client
            .api(Method::GET, &self.drive)
            .await?
            .query(&[("$select", "quota")]);
        let quota = json_body::<Drive>(send(request).await?).await?.quota;
        Ok(ProbeStats {
            available_bytes: quota.as_ref().and_then(|q| q.remaining),
            total_bytes: quota.as_ref().and_then(|q| q.total),
        })
    }
}
