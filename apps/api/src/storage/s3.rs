use super::*;
use hmac::{Hmac, Mac};
use percent_encoding::percent_decode_str;
use quick_xml::{events::Event, Reader};
use reqwest::{Client, RequestBuilder, Response, Url};
use std::collections::BTreeMap;
use tokio::io::AsyncReadExt;

const SINGLE_PUT_LIMIT: u64 = 32 * 1024 * 1024;
const PART_SIZE: u64 = 16 * 1024 * 1024;
const EMPTY_HASH: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const ALGORITHM: &str = "AWS4-HMAC-SHA256";

fn query(params: &[(&str, &str)]) -> String {
    let mut pairs: Vec<_> = params
        .iter()
        .map(|(k, v)| (uri_encode(k), uri_encode(v)))
        .collect();
    pairs.sort_unstable();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

pub(super) struct S3Config {
    base: Url,
    prefix: String,
    region: String,
    access: String,
    secret: String,
    token: Option<String>,
}

impl S3Config {
    pub(super) fn new(provider: &str, config: &Value, keys: &Value) -> Result<Self, StorageError> {
        let path_style = match provider {
            "cloudflare_r2" | "custom_s3" => true,
            "aliyun_oss" | "tencent_cos" | "aws_s3" => false,
            _ => return Err(StorageError::BadConfig("S3 provider 无效".into())),
        };
        let region = if provider == "cloudflare_r2" {
            match config_or(config, "region", "auto")? {
                "" => "auto",
                r => r,
            }
        } else {
            required(config, "region")?
        };
        let mut base =
            public_url(required(config, "endpoint")?).map_err(|e| StorageError::BadConfig(e.1))?;
        let bucket = required(config, "bucket")?;
        if bucket.contains(['/', '\\', '?', '#', '@', ':']) || matches!(bucket, "." | "..") {
            return Err(StorageError::BadConfig("S3 bucket 无效".into()));
        }
        let mut segments = Vec::new();
        for part in base.path().split('/').filter(|s| !s.is_empty()) {
            segments.push(uri_encode(
                &percent_decode_str(part)
                    .decode_utf8()
                    .map_err(|_| StorageError::BadConfig("S3 endpoint 路径无效".into()))?,
            ));
        }
        if config_or(config, "path_style", path_style)? {
            segments.push(uri_encode(bucket));
        } else {
            let host = format!("{bucket}.{}", base.host_str().expect("HTTP endpoint"));
            base.set_host(Some(&host))
                .map_err(|_| StorageError::BadConfig("S3 bucket 主机名无效".into()))?;
        }
        base.set_path(&segments.join("/"));
        Ok(Self {
            base,
            prefix: remote_root(config_or(config, "prefix", "/")?)?,
            region: region.into(),
            access: required(keys, "access_key_id")?.into(),
            secret: required(keys, "secret_access_key")?.into(),
            token: config_or::<Option<String>>(keys, "session_token", None)?
                .filter(|s| !s.is_empty()),
        })
    }

    fn object_url(&self, key: &str) -> Result<Url, StorageError> {
        let path = join_remote_path(&self.prefix, key)?;
        let path = path
            .split('/')
            .map(uri_encode)
            .collect::<Vec<_>>()
            .join("/");
        let mut url = self.base.clone();
        url.set_path(&format!("{}{path}", self.base.path().trim_end_matches('/')));
        Ok(url)
    }

    pub(super) fn presign_get(
        &self,
        key: &str,
        now: DateTime<Utc>,
        ttl: u32,
    ) -> Result<String, StorageError> {
        let mut url = self.object_url(key)?;
        let signing = Signing::new(self, now);
        let credential = format!("{}/{}", self.access, signing.scope);
        let ttl = ttl.to_string();
        let mut params = vec![
            ("X-Amz-Algorithm", ALGORITHM),
            ("X-Amz-Credential", &credential),
            ("X-Amz-Date", &signing.time),
            ("X-Amz-Expires", &ttl),
            ("X-Amz-SignedHeaders", "host"),
        ];
        if let Some(token) = &self.token {
            params.push(("X-Amz-Security-Token", token));
        }
        let query = query(&params);
        url.set_query(Some(&query));
        let headers = BTreeMap::from([("host", authority(&url))]);
        let (_, signature) = signing.signature(&Method::GET, &url, &headers, "UNSIGNED-PAYLOAD");
        url.set_query(Some(&format!("{query}&X-Amz-Signature={signature}")));
        Ok(url.into())
    }
}

fn authority(url: &Url) -> &str {
    &url[url::Position::BeforeHost..url::Position::AfterPort]
}

struct Signing<'a> {
    config: &'a S3Config,
    time: String,
    scope: String,
}
impl<'a> Signing<'a> {
    fn new(config: &'a S3Config, now: DateTime<Utc>) -> Self {
        let time = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{}/{}/s3/aws4_request", &time[..8], config.region);
        Self {
            config,
            time,
            scope,
        }
    }

    fn signature(
        &self,
        method: &Method,
        url: &Url,
        headers: &BTreeMap<&str, &str>,
        payload: &str,
    ) -> (String, String) {
        let signed = headers.keys().copied().collect::<Vec<_>>().join(";");
        let mut fields = String::new();
        for (name, value) in headers {
            let value = value.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            fields.push_str(&format!("{name}:{value}\n"));
        }
        // A valueless S3 subresource on the wire has an empty value in the canonical query.
        let query = match url.query() {
            Some("uploads") => "uploads=",
            query => query.unwrap_or(""),
        };
        let canonical = format!(
            "{method}\n{}\n{query}\n{fields}\n{signed}\n{payload}",
            url.path()
        );
        let to_sign = format!(
            "{ALGORITHM}\n{}\n{}\n{}",
            self.time,
            self.scope,
            hash(canonical.as_bytes())
        );
        let mut key = format!("AWS4{}", self.config.secret).into_bytes();
        for value in [
            &self.time[..8],
            &self.config.region,
            "s3",
            "aws4_request",
            &to_sign,
        ] {
            let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("valid HMAC key");
            mac.update(value.as_bytes());
            key = mac.finalize().into_bytes().to_vec();
        }
        (signed, hex::encode(key))
    }
}

#[derive(Clone)]
pub struct S3Backend {
    config: Arc<S3Config>,
    client: Client,
}

fn status_error(status: StatusCode) -> StorageError {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => StorageError::BadConfig(format!(
            "S3 访问被拒绝（HTTP {status}），请检查凭据与桶权限"
        )),
        StatusCode::NOT_FOUND => StorageError::NotFound,
        StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED => StorageError::Conflict,
        _ => remote_error(format!("S3 HTTP {status}")),
    }
}

async fn send(request: RequestBuilder) -> Result<Response, StorageError> {
    let response = request
        .send()
        .await
        .map_err(|e| remote_error(e.without_url()))?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(status_error(response.status()))
    }
}

// Read the entire control document, including its closing tag. S3 can stream an Error after HTTP 200.
fn multipart_xml(xml: &[u8], root: &[u8]) -> Result<Option<String>, StorageError> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0;
    let mut seen = false;
    let mut upload_id = None;
    let mut error = false;
    let mut details = Vec::new();
    loop {
        match reader.read_event().map_err(remote_error)? {
            Event::Start(e) => {
                let name = e.local_name();
                let name = name.as_ref();
                if depth == 0 {
                    if seen || (name != root && name != b"Error") {
                        return Err(remote_error(format!(
                            "S3 分片响应根元素无效：{}",
                            String::from_utf8_lossy(name)
                        )));
                    }
                    seen = true;
                }
                error |= name == b"Error";
                if (depth == 1 && name == b"UploadId")
                    || (error && matches!(name, b"Code" | b"Message"))
                {
                    let text = reader.read_text(e.name()).map_err(remote_error)?;
                    let text = text.decode().map_err(remote_error)?;
                    let value = quick_xml::escape::unescape(&text)
                        .map_err(remote_error)?
                        .into_owned();
                    if error {
                        details.push(value);
                    } else {
                        upload_id = Some(value);
                    }
                } else {
                    depth += 1;
                }
            }
            Event::End(_) => depth -= 1,
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if depth == 0 => {
                return Err(remote_error("S3 分片响应 XML 无效"))
            }
            Event::Eof if error => {
                return Err(remote_error(format!(
                    "S3 分片上传 Error：{}",
                    details.join(" ")
                )))
            }
            Event::Eof if seen && depth == 0 => return Ok(upload_id),
            Event::Eof => return Err(remote_error("S3 分片响应 XML 不完整")),
            _ => (),
        }
    }
}

impl S3Backend {
    pub(super) fn new(provider: &str, config: &Value, keys: &Value) -> Result<Self, StorageError> {
        Ok(Self {
            config: Arc::new(S3Config::new(provider, config, keys)?),
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(RESPONSE_IDLE)
                .build()
                .map_err(remote_error)?,
        })
    }

    fn request(
        &self,
        method: Method,
        url: &Url,
        payload: &str,
        extra: &[(&str, &str)],
    ) -> RequestBuilder {
        let signing = Signing::new(&self.config, Utc::now());
        let mut headers = BTreeMap::from([
            ("host", authority(url)),
            ("x-amz-content-sha256", payload),
            ("x-amz-date", &signing.time),
        ]);
        if let Some(token) = &self.config.token {
            headers.insert("x-amz-security-token", token);
        }
        headers.extend(extra.iter().copied());
        let (signed, signature) = signing.signature(&method, url, &headers, payload);
        let auth = format!(
            "{ALGORITHM} Credential={}/{}, SignedHeaders={signed}, Signature={signature}",
            self.config.access, signing.scope
        );
        let mut request = self
            .client
            .request(method, url.clone())
            .header(header::AUTHORIZATION, auth);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        request
    }

    pub(super) async fn stat(&self, key: &str) -> Result<Option<ObjectStat>, StorageError> {
        self.stat_url(&self.config.object_url(key)?).await
    }

    async fn stat_url(&self, url: &Url) -> Result<Option<ObjectStat>, StorageError> {
        match send(self.request(Method::HEAD, url, EMPTY_HASH, &[])).await {
            Ok(r) if r.status() == StatusCode::OK => Ok(Some(ObjectStat {
                size: length(&r).ok_or_else(|| remote_error("S3 HEAD 缺少 Content-Length"))?,
                version: r
                    .headers()
                    .get(header::ETAG)
                    .map(|v| v.to_str().map(str::to_owned))
                    .transpose()
                    .map_err(remote_error)?,
            })),
            Ok(r) => Err(status_error(r.status())),
            Err(StorageError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(super) async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
        mime: &str,
    ) -> Result<StoredObject, StorageError> {
        let mut url = self.config.object_url(key)?;
        if self.stat_url(&url).await?.is_some() {
            return Err(StorageError::Conflict);
        }
        if source.len() <= SINGLE_PUT_LIMIT {
            // The caller holds the per-location/key writer lock across HEAD and publication.
            // Older S3-compatible endpoints reject conditional writes.
            let request = self
                .request(Method::PUT, &url, source.hash(), &[("content-type", mime)])
                .header(header::CONTENT_LENGTH, source.len())
                .body(source.reqwest_body().await?);
            send(request).await?;
        } else {
            if source.len().div_ceil(PART_SIZE) > 10_000 {
                return Err(StorageError::BadConfig(
                    "文件超过 S3 每次上传 10000 个分片的上限".into(),
                ));
            }
            url.set_query(Some("uploads"));
            let create =
                send(self.request(Method::POST, &url, EMPTY_HASH, &[("content-type", mime)]))
                    .await?;
            let id = multipart_xml(
                &control_bytes(create).await?,
                b"InitiateMultipartUploadResult",
            )?
            .filter(|id| !id.is_empty())
            .ok_or_else(|| remote_error("S3 创建分片会话缺少 UploadId"))?;
            url.set_query(Some(&query(&[("uploadId", &id)])));
            let mut pending = PendingUpload {
                backend: self.clone(),
                url,
                active: true,
            };
            let result = pending.write(source, &id).await;
            if result.is_err() {
                self.abort(&pending.url).await;
            }
            pending.active = false;
            result?;
        }
        Ok(StoredObject { remote_id: None })
    }

    async fn abort(&self, url: &Url) {
        if let Err(e) = send(self.request(Method::DELETE, url, EMPTY_HASH, &[])).await {
            tracing::warn!(error=?e, "S3 AbortMultipartUpload failed");
        }
    }

    pub(super) async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let url = self.config.object_url(key)?;
        let request = match range {
            Some(r) => self.request(
                Method::GET,
                &url,
                EMPTY_HASH,
                &[("range", &format!("bytes={}-{}", r.start, r.end_inclusive))],
            ),
            None => self.request(Method::GET, &url, EMPTY_HASH, &[]),
        };
        http_object_stream("S3", send(request).await?, None, range, max)
    }

    pub(super) async fn delete(&self, key: &str) -> Result<(), StorageError> {
        let url = self.config.object_url(key)?;
        match send(self.request(Method::DELETE, &url, EMPTY_HASH, &[])).await {
            Ok(r) if matches!(r.status(), StatusCode::OK | StatusCode::NO_CONTENT) => Ok(()),
            Ok(r) => Err(status_error(r.status())),
            Err(StorageError::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

struct PendingUpload {
    backend: S3Backend,
    url: Url,
    active: bool,
}
impl PendingUpload {
    async fn write(&self, source: &PayloadSource, id: &str) -> Result<(), StorageError> {
        let mut reader = source.open_reader().await?;
        let mut remaining = source.len();
        let mut complete = String::from("<CompleteMultipartUpload>");
        for number in 1..=remaining.div_ceil(PART_SIZE) {
            let len = remaining.min(PART_SIZE);
            let mut part = vec![0; len as usize];
            reader.read_exact(&mut part).await?;
            let mut url = self.url.clone();
            url.set_query(Some(&query(&[
                ("partNumber", &number.to_string()),
                ("uploadId", id),
            ])));
            let request = self
                .backend
                .request(Method::PUT, &url, &hash(&part), &[])
                .header(header::CONTENT_LENGTH, len)
                .body(part);
            let response = send(request).await?;
            let etag = response
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| remote_error("S3 UploadPart 缺少 ETag"))?;
            complete.push_str(&format!(
                "<Part><PartNumber>{number}</PartNumber><ETag>{}</ETag></Part>",
                quick_xml::escape::escape(etag)
            ));
            remaining -= len;
        }
        complete.push_str("</CompleteMultipartUpload>");
        let request = self
            .backend
            .request(
                Method::POST,
                &self.url,
                &hash(complete.as_bytes()),
                &[("content-type", "application/xml")],
            )
            .body(complete);
        multipart_xml(
            &control_bytes(send(request).await?).await?,
            b"CompleteMultipartUploadResult",
        )?;
        Ok(())
    }
}
impl Drop for PendingUpload {
    fn drop(&mut self) {
        if self.active {
            let backend = self.backend.clone();
            let url = self.url.clone();
            tokio::spawn(async move { backend.abort(&url).await });
        }
    }
}

#[cfg(test)]
#[path = "tests/s3.rs"]
mod tests;
