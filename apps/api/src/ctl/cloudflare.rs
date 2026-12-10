use super::*;
use reqwest::Method;

const API: &str = "https://api.cloudflare.com/client/v4";
#[cfg(test)]
mod tests;

pub(super) fn token(raw: &str) -> Result<&str> {
    let mut lines = raw
        .lines()
        .map(|s| s.split('#').next().unwrap().trim())
        .filter(|s| !s.is_empty());
    let line = lines.next().context("Cloudflare token 为空")?;
    ensure!(lines.next().is_none(), "Cloudflare 凭据需要一个 token");
    let value = if let Some((key, value)) = line.split_once('=') {
        ensure!(
            key.trim() == "dns_cloudflare_api_token",
            "Cloudflare 凭据字段无效"
        );
        value.trim()
    } else {
        line
    };
    let value = match value.as_bytes().first() {
        Some(b'"' | b'\'') => value[1..]
            .strip_suffix(&value[..1])
            .context("Cloudflare 凭据引号未闭合")?,
        _ => value,
    };
    ensure!(
        !value.is_empty()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "Cloudflare API token 格式无效"
    );
    Ok(value)
}

pub(super) fn mask(raw: &str) -> String {
    let value = token(raw).unwrap_or(raw);
    if value.len() >= 12 {
        format!("{}****{}", &value[..5], &value[value.len() - 4..])
    } else {
        "****".into()
    }
}

pub(super) fn read_input_file(path: &Path) -> Result<Vec<u8>> {
    ordinary(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("打开 Cloudflare 凭据文件 {} 失败", path.display()))?;
    let m = file.metadata()?;
    ensure!(
        m.is_file(),
        "Cloudflare 凭据路径不是普通文件：{}",
        path.display()
    );
    ensure!(
        m.len() <= 65536,
        "Cloudflare 凭据文件过大：{}",
        path.display()
    );
    if m.mode() & 0o077 != 0 {
        if m.uid() == unsafe { libc::geteuid() }
            && file
                .set_permissions(fs::Permissions::from_mode(0o600))
                .is_ok()
        {
            eprintln!("已自动将凭据文件权限设为 0600：{}", path.display());
        } else {
            eprintln!(
                "提示：PicCove 将生成独立的 0600 受管凭据文件，建议随后对 {} 执行 chmod 600 或清理",
                path.display()
            );
        }
    }
    let bytes = acme::contents(file)?;
    token(std::str::from_utf8(&bytes).context("Cloudflare 凭据文件不是有效 UTF-8")?)?;
    Ok(bytes)
}

fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

pub(super) fn parse_input(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "请输入 Cloudflare API Token");
    let candidate = expand_home(trimmed);
    match fs::symlink_metadata(&candidate) {
        Ok(_) => {
            let bytes = read_input_file(&candidate)?;
            Ok(token(std::str::from_utf8(&bytes)?)?.to_owned())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if !trimmed.contains('=')
                && (trimmed.contains('/')
                    || Path::new(trimmed).extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("ini")
                            || ext.eq_ignore_ascii_case("conf")
                            || ext.eq_ignore_ascii_case("txt")
                    }))
            {
                bail!(
                    "未找到凭据文件：{trimmed}（可直接粘贴 Cloudflare API Token，程序会自动创建凭据文件）"
                );
            }
            Ok(token(trimmed)
                .context(
                    "Cloudflare API Token 格式无效（应由字母、数字、下划线或连字符组成；也可填写已有凭据文件路径）",
                )?
                .to_owned())
        }
        Err(e) => match token(trimmed) {
            Ok(value) => Ok(value.to_owned()),
            Err(_) => Err(e).with_context(|| format!("读取 {trimmed} 失败")),
        },
    }
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()?)
}

struct Record {
    zone: String,
    name: String,
    comment: String,
    id: Option<String>,
}

#[cfg(test)]
type MockApi = Arc<dyn Fn(reqwest::Request) -> Result<reqwest::Response> + Send + Sync>;

pub(super) struct Challenge {
    client: reqwest::Client,
    base: String,
    token: String,
    record: Option<Record>,
    #[cfg(test)]
    mock: Option<MockApi>,
}

impl Challenge {
    pub(super) fn new(token: &str) -> Result<Self> {
        Ok(Self {
            client: client()?,
            base: API.into(),
            token: token.into(),
            record: None,
            #[cfg(test)]
            mock: None,
        })
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return mock(request.build()?);
        }
        Ok(request.send().await?)
    }

    async fn api(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = self.send(request).await?;
        let status = response.status();
        let reply: Value = response
            .json()
            .await
            .with_context(|| format!("Cloudflare HTTP {status}，响应无法解析"))?;
        ensure!(
            status.is_success() && reply["success"] == true,
            "Cloudflare HTTP {status}：{}",
            reply["errors"]
        );
        Ok(reply["result"].clone())
    }

    fn id(item: &Value) -> Result<String> {
        item["id"]
            .as_str()
            .filter(|id| {
                !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
            .map(str::to_owned)
            .context("Cloudflare 响应缺少有效 ID")
    }

    pub(super) async fn zone(&self, domain: &str) -> Result<String> {
        let mut suffix = domain;
        loop {
            let result = self
                .api(
                    Method::GET,
                    &format!("/zones?name={suffix}&status=active"),
                    None,
                )
                .await?;
            match result
                .as_array()
                .context("Cloudflare Zone 响应无效")?
                .as_slice()
            {
                [zone] => break Self::id(zone),
                [] => {
                    suffix = suffix
                        .split_once('.')
                        .map(|(_, s)| s)
                        .filter(|s| s.contains('.'))
                        .context(
                            "未找到活动的 Cloudflare Zone（请确认 Token 拥有该域名的 Zone:Read 与 DNS:Edit 权限）",
                        )?
                }
                _ => bail!("匹配多个活动的 Cloudflare Zone：{suffix}"),
            }
        }
    }

    pub(super) async fn present(&mut self, domain: &str, txt: &str) -> Result<()> {
        let zone = self.zone(domain).await?;
        let name = format!("_acme-challenge.{domain}");
        let comment = format!("piccove-acme-{}", uuid::Uuid::new_v4());
        let body = json!({"type":"TXT","name":name,"content":txt,"ttl":120,"comment":comment});
        let path = format!("/zones/{zone}/dns_records");
        // A disconnected POST can still create the record. Reconcile this order's unique comment on cleanup.
        self.record = Some(Record {
            zone,
            name,
            comment,
            id: None,
        });
        let created = self.api(Method::POST, &path, Some(body)).await?;
        self.record.as_mut().unwrap().id = Some(Self::id(&created)?);
        Ok(())
    }

    async fn txt(&self, resolver: &str, host: &str, txt: &str) -> Result<bool> {
        let answer: Value = self
            .send(
                self.client
                    .get(resolver)
                    .query(&[("name", host), ("type", "TXT")])
                    .header("Accept", "application/dns-json"),
            )
            .await?
            .error_for_status()?
            .json()
            .await?;
        ensure!(
            matches!(answer["Status"].as_u64(), Some(0 | 3)),
            "DNS 状态异常：{}",
            answer["Status"]
        );
        Ok(answer["Answer"].as_array().into_iter().flatten().any(|r| {
            r["type"] == 16
                && r["data"].as_str().is_some_and(|v| {
                    v == txt || v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) == Some(txt)
                })
        }))
    }

    pub(super) async fn propagation(&self, domain: &str, txt: &str) -> Result<()> {
        let host = format!("_acme-challenge.{domain}");
        let start = Instant::now();
        loop {
            let results = tokio::join!(
                self.txt("https://cloudflare-dns.com/dns-query", &host, txt),
                self.txt("https://dns.google/resolve", &host, txt)
            );
            match results {
                (Ok(true), _) | (_, Ok(true)) => return Ok(()),
                (Err(a), Err(b)) => bail!("查询 {host} TXT 失败：Cloudflare {a:#}，Google {b:#}"),
                _ => (),
            }
            ensure!(
                start.elapsed() < Duration::from_secs(120),
                "等待 {host} TXT 传播超时"
            );
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    pub(super) async fn clear(&mut self) -> Result<()> {
        let Some(record) = &self.record else {
            return Ok(());
        };
        let path = format!("/zones/{}/dns_records", record.zone);
        let id = if let Some(id) = &record.id {
            Some(id.clone())
        } else {
            let records = self
                .api(
                    Method::GET,
                    &format!(
                        "{path}?type=TXT&name={}&comment.exact={}",
                        record.name, record.comment
                    ),
                    None,
                )
                .await?;
            records
                .as_array()
                .context("Cloudflare 记录列表无效")?
                .iter()
                .find(|v| v["comment"] == record.comment && v["name"] == record.name)
                .map(Self::id)
                .transpose()?
        };
        if let Some(id) = id {
            self.api(Method::DELETE, &format!("{path}/{id}"), None)
                .await
                .with_context(|| format!("删除 {path}/{id} 失败"))?;
        }
        self.record = None;
        Ok(())
    }
}

pub(super) fn verify(domain: &str, token: &str, cancelled: &AtomicBool) -> Result<()> {
    let dns = Challenge::new(token)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::select! {
            result = dns.zone(domain) => result.map(|_| ()),
            _ = tokio::time::sleep(Duration::from_secs(20)) => Err(anyhow::anyhow!("连接 Cloudflare API 验证 Token 超时")),
            _ = async {
                while !cancelled.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            } => Err(anyhow::anyhow!("Cloudflare Token 验证被中断")),
        }
    })
}

impl Drop for Challenge {
    fn drop(&mut self) {
        let Some(record) = self.record.take() else {
            return;
        };
        let base = self.base.clone();
        let token = std::mem::take(&mut self.token);
        #[cfg(test)]
        let mock = self.mock.clone();
        let result = std::thread::spawn(move || -> Result<()> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(async {
                let mut cleanup = Challenge {
                    base,
                    token,
                    client: client()?,
                    record: Some(record),
                    #[cfg(test)]
                    mock,
                };
                let result = cleanup.clear().await;
                if let Some(r) = cleanup.record.take() {
                    eprintln!(
                        "DNS 挑战待清理：zone={} record={:?} comment={}",
                        r.zone, r.id, r.comment
                    );
                }
                result
            })
        })
        .join();
        match result {
            Ok(Ok(())) => (),
            Ok(Err(e)) => eprintln!("清理 Cloudflare TXT 失败：{e:#}"),
            Err(_) => eprintln!("清理 Cloudflare TXT 的线程中断"),
        }
    }
}
