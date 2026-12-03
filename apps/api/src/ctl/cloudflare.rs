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

    pub(super) async fn present(&mut self, domain: &str, txt: &str) -> Result<()> {
        let mut suffix = domain;
        let zone = loop {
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
                [zone] => break Self::id(zone)?,
                [] => {
                    suffix = suffix
                        .split_once('.')
                        .map(|(_, s)| s)
                        .filter(|s| s.contains('.'))
                        .context("未找到活动的 Cloudflare Zone")?
                }
                _ => bail!("匹配多个活动的 Cloudflare Zone：{suffix}"),
            }
        };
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
