use super::*;
use quick_xml::{events::Event, name::ResolveResult, NsReader};
use reqwest::{header, Method, RequestBuilder, StatusCode, Url};

enum Auth {
    Basic(String, String),
    Bearer(String),
}
pub struct WebdavBackend {
    client: reqwest::Client,
    base: Url,
    mount: String,
    auth: Auth,
    direct_put: bool,
}
fn status_error(status: StatusCode) -> StorageError {
    match status.as_u16() {
        401 | 403 => StorageError::AuthExpired,
        404 => StorageError::NotFound,
        412 => StorageError::Conflict,
        507 => StorageError::QuotaExceeded,
        _ => remote_error(format!("WebDAV HTTP {status}")),
    }
}
fn method(name: &'static [u8]) -> Method {
    Method::from_bytes(name).expect("WebDAV method")
}

#[derive(Default)]
struct Properties {
    available: Option<u64>,
    used: Option<u64>,
    size: Option<u64>,
    etag: Option<String>,
}
fn parse_properties(xml: &[u8]) -> Result<Properties, StorageError> {
    let mut reader = NsReader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut result = Properties::default();
    let mut block = Properties::default();
    let mut in_propstat = false;
    let mut success = false;
    loop {
        let (ns, event) = reader.read_resolved_event().map_err(remote_error)?;
        let dav = matches!(ns, ResolveResult::Bound(ns) if ns.as_ref() == b"DAV:");
        match event {
            Event::Start(e) if dav && e.local_name().as_ref() == b"propstat" => {
                in_propstat = true;
                block = Properties::default();
                success = false;
            }
            Event::Start(e) if dav && in_propstat => {
                let field = e.local_name();
                if matches!(
                    field.as_ref(),
                    b"status"
                        | b"quota-available-bytes"
                        | b"quota-used-bytes"
                        | b"getcontentlength"
                        | b"getetag"
                ) {
                    let raw = reader.read_text(e.name()).map_err(remote_error)?;
                    let raw = raw.decode().map_err(remote_error)?;
                    let value = quick_xml::escape::unescape(raw.trim()).map_err(remote_error)?;
                    match field.as_ref() {
                        b"status" => success = value.split_whitespace().nth(1) == Some("200"),
                        b"quota-available-bytes" => block.available = value.parse().ok(),
                        b"quota-used-bytes" => block.used = value.parse().ok(),
                        b"getcontentlength" => block.size = value.parse().ok(),
                        _ => block.etag = Some(value.into_owned()),
                    }
                }
            }
            Event::End(e) if dav && e.local_name().as_ref() == b"propstat" => {
                if success {
                    result.available = block.available.or(result.available);
                    result.used = block.used.or(result.used);
                    result.size = block.size.or(result.size);
                    result.etag = block.etag.take().or(result.etag);
                }
                in_propstat = false;
            }
            Event::Eof if in_propstat => return Err(remote_error("WebDAV 属性响应不完整")),
            Event::Eof => return Ok(result),
            _ => (),
        }
    }
}

impl WebdavBackend {
    pub(super) fn new(config: &Value, credentials: &Value) -> Result<Self, StorageError> {
        let base =
            public_url(required(config, "base_url")?).map_err(|e| StorageError::BadConfig(e.1))?;
        let mount = remote_root(config_or(config, "mount_path", "/")?)?;
        let auth = match credentials["bearer_token"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            Some(token) => Auth::Bearer(token.into()),
            None => Auth::Basic(
                required(config, "username")?.into(),
                required(credentials, "password")?.into(),
            ),
        };
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(remote_error)?;
        Ok(Self {
            client,
            base,
            mount,
            auth,
            direct_put: config_or(config, "direct_put", false)?,
        })
    }
    fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("validated HTTP URL")
            .pop_if_empty()
            .extend(path.split('/').filter(|s| !s.is_empty()));
        url
    }
    fn collection_url(&self, path: &str) -> Url {
        let mut url = self.url(path);
        url.path_segments_mut()
            .expect("validated HTTP URL")
            .pop_if_empty()
            .push("");
        url
    }
    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let req = self
            .client
            .request(method, url)
            .header(header::ACCEPT_ENCODING, "identity");
        match &self.auth {
            Auth::Basic(user, password) => req.basic_auth(user, Some(password)),
            Auth::Bearer(token) => req.bearer_auth(token),
        }
    }
    async fn propfind(&self, url: Url, props: &str) -> Result<Properties, StorageError> {
        let r = self
            .request(method(b"PROPFIND"), url)
            .header("Depth", "0")
            .header(header::CONTENT_TYPE, "application/xml")
            .body(format!(
                r#"<D:propfind xmlns:D="DAV:"><D:prop>{props}</D:prop></D:propfind>"#
            ))
            .send()
            .await
            .map_err(remote_error)?;
        match r.status() {
            StatusCode::MULTI_STATUS => {
                let xml = axum::body::to_bytes(Body::from_stream(r.bytes_stream()), TRANSFER_CHUNK)
                    .await
                    .map_err(remote_error)?;
                parse_properties(&xml)
            }
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
                Ok(Properties::default())
            }
            s => Err(status_error(s)),
        }
    }
    pub(super) async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
        mime: &str,
    ) -> Result<StoredObject, StorageError> {
        let path = join_remote_path(&self.mount, key)?;
        for p in parents(&path) {
            let status = self
                .request(method(b"MKCOL"), self.collection_url(p))
                .send()
                .await
                .map_err(remote_error)?
                .status();
            if !matches!(
                status,
                StatusCode::CREATED
                    | StatusCode::OK
                    | StatusCode::NO_CONTENT
                    | StatusCode::METHOD_NOT_ALLOWED
            ) {
                return Err(status_error(status));
            }
        }
        let dest = self.url(&path);
        let upload = if self.direct_put {
            let status = self
                .request(Method::HEAD, dest.clone())
                .send()
                .await
                .map_err(remote_error)?
                .status();
            if status.is_success() {
                return Err(StorageError::Conflict);
            }
            if status != StatusCode::NOT_FOUND {
                return Err(status_error(status));
            }
            dest.clone()
        } else {
            self.url(&part_path(&path, key))
        };
        let put = self
            .request(Method::PUT, upload.clone())
            .header(header::CONTENT_TYPE, mime)
            .header(header::CONTENT_LENGTH, source.len())
            .body(source.reqwest_body().await?);
        let put = if self.direct_put {
            put.header(header::IF_NONE_MATCH, "*")
        } else {
            put
        };
        let response = put.send().await;
        if matches!(&response, Ok(r) if r.status() == StatusCode::PRECONDITION_FAILED) {
            return Err(StorageError::Conflict);
        }
        let result = async {
            let status = response.map_err(remote_error)?.status();
            if !matches!(
                status,
                StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT
            ) {
                return Err(status_error(status));
            }
            if !self.direct_put {
                let status = self
                    .request(method(b"MOVE"), upload.clone())
                    .header("Destination", dest.as_str())
                    .header("Overwrite", "F")
                    .send()
                    .await
                    .map_err(remote_error)?
                    .status();
                if !matches!(status, StatusCode::CREATED | StatusCode::NO_CONTENT) {
                    return Err(status_error(status));
                }
            }
            Ok(StoredObject { remote_id: None })
        }
        .await;
        if result.is_err() && !self.direct_put {
            if let Err(e) = self.remove(upload).await {
                tracing::warn!(error=?e, "WebDAV partial upload cleanup failed");
            }
        }
        result
    }
    async fn stat_url(&self, url: Url) -> Result<Option<ObjectStat>, StorageError> {
        let r = self
            .request(Method::HEAD, url.clone())
            .send()
            .await
            .map_err(remote_error)?;
        match r.status() {
            StatusCode::OK => {
                if let Some(size) = length(&r) {
                    return Ok(Some(ObjectStat {
                        size,
                        version: r
                            .headers()
                            .get(header::ETAG)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned),
                    }));
                }
            }
            StatusCode::NOT_FOUND => return Ok(None),
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => (),
            s => return Err(status_error(s)),
        }
        match self
            .propfind(url, "<D:getcontentlength/><D:getetag/>")
            .await
        {
            Ok(p) => Ok(Some(ObjectStat {
                size: p
                    .size
                    .ok_or_else(|| remote_error("WebDAV 未返回文件长度"))?,
                version: p.etag,
            })),
            Err(StorageError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub(super) async fn stat(&self, key: &str) -> Result<Option<ObjectStat>, StorageError> {
        self.stat_url(self.url(&join_remote_path(&self.mount, key)?))
            .await
    }
    pub(super) async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let url = self.url(&join_remote_path(&self.mount, key)?);
        let mut req = self.request(Method::GET, url.clone());
        if let Some(r) = range {
            req = req.header(
                header::RANGE,
                format!("bytes={}-{}", r.start, r.end_inclusive),
            );
        }
        let response = req.send().await.map_err(remote_error)?;
        let fallback = match response.status() {
            StatusCode::OK if length(&response).is_none() => Some(
                self.stat_url(url)
                    .await?
                    .ok_or(StorageError::NotFound)?
                    .size,
            ),
            StatusCode::OK | StatusCode::PARTIAL_CONTENT => None,
            s => return Err(status_error(s)),
        };
        http_object_stream("WebDAV", response, fallback, range, max)
    }
    async fn remove(&self, url: Url) -> Result<(), StorageError> {
        let status = self
            .request(Method::DELETE, url)
            .send()
            .await
            .map_err(remote_error)?
            .status();
        match status {
            StatusCode::OK | StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            s => Err(status_error(s)),
        }
    }
    pub(super) async fn delete(&self, key: &str) -> Result<(), StorageError> {
        let path = join_remote_path(&self.mount, key)?;
        self.remove(self.url(&path)).await?;
        if !self.direct_put {
            self.remove(self.url(&part_path(&path, key))).await?;
        }
        Ok(())
    }
    pub(super) async fn capacity(&self) -> Result<ProbeStats, StorageError> {
        let p = self
            .propfind(
                self.collection_url(&self.mount),
                "<D:quota-available-bytes/><D:quota-used-bytes/>",
            )
            .await?;
        Ok(ProbeStats {
            available_bytes: p.available,
            total_bytes: p.available.zip(p.used).and_then(|(a, u)| a.checked_add(u)),
        })
    }
}

#[cfg(test)]
#[path = "tests/webdav.rs"]
mod tests;
