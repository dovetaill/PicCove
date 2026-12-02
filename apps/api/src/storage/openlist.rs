use super::*;
use futures_util::TryStreamExt;
use reqwest::{Client, ClientBuilder, RequestBuilder, Response, Url};
use tokio::sync::Notify;

#[derive(PartialEq)]
pub(super) struct Config {
    base: Url,
    mount: String,
    token: Option<Arc<str>>,
    login: Option<(String, String)>,
}
impl Config {
    pub(super) fn new(config: &Value, credentials: &Value) -> Result<Self, StorageError> {
        let mut base =
            public_url(required(config, "base_url")?).map_err(|e| StorageError::BadConfig(e.1))?;
        base.path_segments_mut()
            .expect("HTTP endpoint")
            .pop_if_empty()
            .push("");
        let token = credentials["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Arc::from);
        let login = match credentials["password"].as_str().filter(|s| !s.is_empty()) {
            Some(password) => Some((required(config, "username")?.into(), password.into())),
            None if token.is_some() => None,
            None => {
                return Err(StorageError::BadConfig(
                    "OpenList 凭据缺少 token 或 password".into(),
                ))
            }
        };
        Ok(Self {
            base,
            mount: remote_root(config_or(config, "mount_path", "/")?)?,
            token,
            login,
        })
    }
}

#[derive(Default)]
pub(super) struct Cache(std::sync::Mutex<HashMap<Uuid, Arc<OpenlistBackend>>>);
impl Cache {
    pub(super) fn get(
        &self,
        id: Uuid,
        config: &Value,
        credentials: &Value,
    ) -> Result<Arc<OpenlistBackend>, StorageError> {
        let config = Config::new(config, credentials)?;
        let mut entries = self.0.lock().expect("OpenList cache mutex");
        if let Some(backend) = entries.get(&id).filter(|b| b.config == config) {
            return Ok(backend.clone());
        }
        let backend = Arc::new(OpenlistBackend::new(config)?);
        entries.insert(id, backend.clone());
        Ok(backend)
    }
    pub(super) fn remove(&self, id: Uuid) {
        self.0.lock().expect("OpenList cache mutex").remove(&id);
    }
}

fn download_client() -> ClientBuilder {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(RESPONSE_IDLE)
        .referer(false)
        .redirect(reqwest::redirect::Policy::none())
}

pub struct OpenlistBackend {
    config: Config,
    api: Client,
    download: Client,
    token: Mutex<Option<Arc<str>>>,
    // Consecutive uploads usually share a date directory. Keep this cache bounded.
    last_directory: Mutex<Option<String>>,
}

#[derive(Deserialize)]
struct Reply {
    code: i64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    data: Value,
}

impl Reply {
    async fn read(response: Response) -> Result<Self, StorageError> {
        let status = response.status();
        let bytes = control_bytes(response).await?;
        let mut reply: Self = serde_json::from_slice(&bytes).map_err(|e| {
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                StorageError::AuthExpired
            } else {
                remote_error(format!("OpenList HTTP {status}，响应 JSON 无效：{e}"))
            }
        })?;
        if matches!(status.as_u16(), 401 | 403) {
            reply.code = i64::from(status.as_u16());
        } else if !status.is_success() && reply.code == 200 {
            return Err(remote_error(format!(
                "OpenList HTTP {status}，响应 code 为 200"
            )));
        }
        Ok(reply)
    }
}

fn missing_object(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.split(':').map(str::trim).any(|cause| {
        cause.contains("no such file or directory")
            || ["not found", "does not exist", "not exist"]
                .iter()
                .any(|reason| {
                    let Some((subject, _)) = cause.split_once(reason) else {
                        return false;
                    };
                    subject.is_empty()
                        || subject.split_ascii_whitespace().any(|s| {
                            matches!(s, "object" | "file" | "path" | "directory" | "folder")
                                || s.starts_with('/')
                        })
                })
    })
}

#[derive(Deserialize)]
struct FileInfo {
    size: u64,
    is_dir: bool,
    modified: Option<String>,
    raw_url: Option<String>,
    header: Option<HashMap<String, HeaderValues>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum HeaderValues {
    One(String),
    Many(Vec<String>),
}

impl OpenlistBackend {
    fn new(config: Config) -> Result<Self, StorageError> {
        Ok(Self {
            token: Mutex::new(config.token.clone()),
            config,
            api: Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(remote_error)?,
            download: download_client().build().map_err(remote_error)?,
            last_directory: Mutex::new(None),
        })
    }

    fn url(&self, route: &str) -> Url {
        self.config.base.join(route).expect("static API route")
    }

    fn data(&self, reply: Reply, route: &str, token: Option<&str>) -> Result<Value, StorageError> {
        match reply.code {
            200 => Ok(reply.data),
            401 | 403 => Err(StorageError::AuthExpired),
            404 | 500
                if matches!(route, "api/fs/get" | "api/fs/remove")
                    && missing_object(&reply.message) =>
            {
                Err(StorageError::NotFound)
            }
            code => {
                let mut message = crypto::redact_secrets(&reply.message);
                for secret in [
                    token,
                    self.config.token.as_deref(),
                    self.config.login.as_ref().map(|(_, p)| p.as_str()),
                ]
                .into_iter()
                .flatten()
                {
                    message = message.replace(secret, "REDACTED");
                }
                Err(StorageError::Unavailable(format!(
                    "OpenList {route} ({code})：{message}"
                )))
            }
        }
    }

    // A concurrent 401 for an older token reuses the refresh that already completed.
    async fn token(&self, rejected: Option<&Arc<str>>) -> Result<Arc<str>, StorageError> {
        let mut cached = self.token.lock().await;
        if let Some(current) = cached.as_ref() {
            if rejected.is_none_or(|old| !Arc::ptr_eq(old, current)) {
                return Ok(current.clone());
            }
        }
        let (username, password) = self
            .config
            .login
            .as_ref()
            .ok_or(StorageError::AuthExpired)?;
        let route = "api/auth/login";
        let response = self
            .api
            .post(self.url(route))
            .timeout(RESPONSE_IDLE)
            .json(&json!({ "username": username, "password": password }))
            .send()
            .await
            .map_err(|e| remote_error(e.without_url()))?;
        let data = self.data(Reply::read(response).await?, route, None)?;
        let token: Arc<str> = data["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| remote_error("OpenList 登录响应缺少 token"))?
            .into();
        *cached = Some(token.clone());
        Ok(token)
    }

    async fn call(
        &self,
        route: &str,
        build: impl Fn() -> RequestBuilder,
        upload: Option<&PayloadSource>,
    ) -> Result<(Value, Arc<str>), StorageError> {
        let send = |token: &str| {
            let request = build().header(header::AUTHORIZATION, token);
            async move {
                let response = match upload {
                    Some(source) => send_upload(request, source).await?,
                    None => request
                        .timeout(RESPONSE_IDLE)
                        .send()
                        .await
                        .map_err(|e| remote_error(e.without_url()))?,
                };
                Reply::read(response).await
            }
        };
        let mut token = self.token(None).await?;
        let mut reply = send(&token).await?;
        if reply.code == 401 && self.config.login.is_some() {
            token = self.token(Some(&token)).await?;
            reply = send(&token).await?;
        }
        Ok((self.data(reply, route, Some(&token))?, token))
    }

    async fn post(&self, route: &str, body: Value) -> Result<(Value, Arc<str>), StorageError> {
        self.call(route, || self.api.post(self.url(route)).json(&body), None)
            .await
    }

    async fn info(&self, path: &str) -> Result<(FileInfo, Arc<str>), StorageError> {
        let (data, token) = self
            .post("api/fs/get", json!({"path":path, "password":""}))
            .await?;
        let file: FileInfo = serde_json::from_value(data).map_err(remote_error)?;
        if file.is_dir {
            return Err(StorageError::Conflict);
        }
        Ok((file, token))
    }

    pub(super) async fn stat(&self, key: &str) -> Result<Option<ObjectStat>, StorageError> {
        self.stat_path(&join_remote_path(&self.config.mount, key)?)
            .await
    }

    async fn stat_path(&self, path: &str) -> Result<Option<ObjectStat>, StorageError> {
        match self.info(path).await {
            Ok((file, _)) => Ok(Some(ObjectStat {
                size: file.size,
                version: file.modified,
            })),
            Err(StorageError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn ensure_directory(&self, dir: &str) -> Result<(), StorageError> {
        let mut last = self.last_directory.lock().await;
        if dir != "/" && last.as_deref() != Some(dir) {
            self.post("api/fs/mkdir", json!({"path":dir})).await?;
            *last = Some(dir.to_owned());
        }
        Ok(())
    }

    pub(super) async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
        mime: &str,
    ) -> Result<StoredObject, StorageError> {
        let path = join_remote_path(&self.config.mount, key)?;
        if self.stat_path(&path).await?.is_some() {
            return Err(StorageError::Conflict);
        }
        let (parent, _) = path.rsplit_once('/').expect("absolute remote path");
        self.ensure_directory(if parent.is_empty() { "/" } else { parent })
            .await?;
        let encoded = uri_encode(&path);
        let route = "api/fs/put";
        let result = self
            .call(
                route,
                || {
                    self.api
                        .put(self.url(route))
                        .header("File-Path", &encoded)
                        .header("As-Task", "false")
                        .header(header::CONTENT_TYPE, mime)
                        .header(header::CONTENT_LENGTH, source.len())
                },
                Some(source),
            )
            .await;
        if let Err(e) = result {
            let mut last = self.last_directory.lock().await;
            if last.as_deref() == Some(parent) {
                *last = None;
            }
            return Err(e);
        }
        Ok(StoredObject { remote_id: None })
    }

    pub(super) async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let path = join_remote_path(&self.config.mount, key)?;
        let (file, management_token) = self.info(&path).await?;
        check_read_limit(file.size, max)?;
        let url = Url::parse(
            file.raw_url
                .as_deref()
                .ok_or_else(|| remote_error("OpenList 缺少 raw_url"))?,
        )
        .map_err(remote_error)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(remote_error("OpenList raw_url 须为无凭据的 HTTP(S) 地址"));
        }
        let mut headers = HeaderMap::new();
        for (name, values) in file.header.unwrap_or_default() {
            let name = header::HeaderName::from_bytes(name.as_bytes()).map_err(remote_error)?;
            if matches!(
                name,
                header::HOST | header::RANGE | header::CONTENT_LENGTH | header::TRANSFER_ENCODING
            ) {
                continue;
            }
            let values = match values {
                HeaderValues::One(v) => vec![v],
                HeaderValues::Many(v) => v,
            };
            for value in values {
                if name == header::AUTHORIZATION
                    && value.split_ascii_whitespace().last() == Some(&management_token)
                {
                    continue;
                }
                headers.append(&name, HeaderValue::from_str(&value).map_err(remote_error)?);
            }
        }
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        if let Some(r) = range {
            headers.insert(
                header::RANGE,
                format!("bytes={}-{}", r.start, r.end_inclusive)
                    .parse()
                    .expect("numeric byte range"),
            );
        }
        let response = self.download_url(url, headers).await?;
        http_object_stream("OpenList", response, Some(file.size), range, max)
    }

    async fn download_url(
        &self,
        mut url: Url,
        mut headers: HeaderMap,
    ) -> Result<Response, StorageError> {
        let mut hops = 0;
        loop {
            let response = self
                .download
                .get(url.clone())
                .headers(headers.clone())
                .send()
                .await
                .map_err(|e| remote_error(e.without_url()))?;
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            if hops == 5 {
                return Err(remote_error("OpenList 下载跳转超过 5 次"));
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .ok_or_else(|| remote_error("OpenList 下载跳转缺少 Location"))?
                .to_str()
                .map_err(remote_error)?;
            let next = url.join(location).map_err(remote_error)?;
            if !matches!(next.scheme(), "http" | "https")
                || (url.scheme() == "https" && next.scheme() != "https")
                || !next.username().is_empty()
                || next.password().is_some()
            {
                return Err(remote_error("OpenList 下载跳转地址无效或发生协议降级"));
            }
            if next.origin() != url.origin() {
                // Remove credentials from the carried headers for every subsequent hop.
                headers.remove(header::AUTHORIZATION);
                headers.remove(header::PROXY_AUTHORIZATION);
                headers.remove(header::COOKIE);
                headers.remove("cookie2");
            }
            url = next;
            hops += 1;
        }
    }

    pub(super) async fn delete(&self, key: &str) -> Result<(), StorageError> {
        let path = join_remote_path(&self.config.mount, key)?;
        let (dir, name) = path.rsplit_once('/').expect("absolute remote path");
        let dir = if dir.is_empty() { "/" } else { dir };
        match self
            .post("api/fs/remove", json!({"dir":dir, "names":[name]}))
            .await
        {
            Ok(_) | Err(StorageError::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

// reqwest's read_timeout also starts while waiting for response headers. Start a new
// idle window on upload progress so a healthy GB-sized PUT can outlive that window.
async fn send_upload(
    request: RequestBuilder,
    source: &PayloadSource,
) -> Result<Response, StorageError> {
    let progress = Arc::new(Notify::new());
    let signal = progress.clone();
    let body = source
        .chunks()
        .await?
        .inspect_ok(move |_| signal.notify_one());
    let send = request.body(reqwest::Body::wrap_stream(body)).send();
    tokio::pin!(send);
    loop {
        tokio::select! {
            result = &mut send => return result.map_err(|e| remote_error(e.without_url())),
            _ = progress.notified() => (),
            _ = tokio::time::sleep(RESPONSE_IDLE) => return Err(remote_error("OpenList 上传或等待响应超时")),
        }
    }
}

#[cfg(test)]
#[path = "tests/openlist.rs"]
mod tests;
