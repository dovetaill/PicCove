use super::*;
use acme::CertState;
use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
use std::net::{SocketAddr, TcpStream};
mod archive;
#[cfg(test)]
mod tests;
pub(super) use archive::{backup, prepare_restore, purge, CERT_ARCHIVE, DNS_CREDENTIALS};

pub(super) const METADATA: &str = ".piccove-ingress.json";
const PENDING: &str = ".piccove-ingress-pending.json";

pub(super) fn suffix(instance: &Path) -> String {
    if instance == Path::new("/opt/piccove") {
        String::new()
    } else {
        format!(
            "-{}",
            &hex::encode(Sha256::digest(instance.as_os_str().as_encoded_bytes()))[..12]
        )
    }
}

fn cert_name(instance: &Path, domain: &str) -> String {
    format!(
        "piccove{}-{}",
        suffix(instance),
        &hex::encode(Sha256::digest(domain.as_bytes()))[..24]
    )
}

fn credentials(name: &str) -> PathBuf {
    Path::new("/etc/piccove/acme").join(format!("cloudflare-{name}.ini"))
}

fn host_path(sys_root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(
        !path.components().any(|c| c == Component::ParentDir),
        "无效的宿主机路径：{}",
        path.display()
    );
    Ok(sys_root.join(path.strip_prefix("/").context("宿主机路径必须为绝对路径")?))
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Challenge {
    #[serde(rename = "http01")]
    Http01,
    DnsCloudflare,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub(super) struct Site {
    pub domain: String,
    site_path: PathBuf,
    cert_name: String,
    pub(super) challenge: Challenge,
    pub(super) credentials_path: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum Ingress {
    ManagedHttps(Site),
    External,
}

pub(super) fn metadata(instance: &Path) -> Result<Option<Site>> {
    let path = instance.join(METADATA);
    ordinary(&path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    match serde_json::from_reader(acme::private_file(&path)?)? {
        Ingress::External => Ok(None),
        Ingress::ManagedHttps(site) => {
            ensure!(
                acme::domain(&site.domain)? == site.domain
                    && site.cert_name == cert_name(instance, &site.domain)
                    && site
                        .site_path
                        .file_name()
                        .is_some_and(|n| n == format!("piccove{}.conf", suffix(instance)).as_str())
                    && site.credentials_path
                        == (site.challenge == Challenge::DnsCloudflare)
                            .then(|| credentials(&site.cert_name)),
                "受管入口记录与本实例不符"
            );
            Ok(Some(site))
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub(super) struct Request {
    #[serde(deserialize_with = "read_domain")]
    pub domain: String,
    pub dns: Option<PathBuf>,
    #[serde(skip)]
    pub token: Option<String>,
}

fn read_domain<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    acme::domain(&String::deserialize(d)?).map_err(serde::de::Error::custom)
}

impl Request {
    pub(super) fn uses_cloudflare(&self) -> bool {
        self.dns.is_some() || self.token.is_some()
    }

    pub(super) fn from_args(args: &Args) -> Option<Self> {
        args.domain
            .as_ref()
            .filter(|_| !args.external_proxy)
            .map(|domain| Self {
                domain: domain.clone(),
                dns: args.dns_cloudflare.clone(),
                token: args.cloudflare_token.clone(),
            })
    }

    pub(super) fn from_site(sys_root: &Path, site: &Site) -> Result<Self> {
        Ok(Self {
            domain: site.domain.clone(),
            dns: site
                .credentials_path
                .as_ref()
                .map(|p| host_path(sys_root, p))
                .transpose()?,
            token: None,
        })
    }
}

pub(super) fn saved_dns_credentials(
    sys_root: &Path,
    instance: &Path,
    domain: &str,
    old: Option<&Site>,
) -> Result<Option<PathBuf>> {
    let direct = host_path(sys_root, &credentials(&cert_name(instance, domain)))?;
    let mut candidates = vec![direct];
    if let Some(prev) = old.and_then(|s| s.credentials_path.as_deref()) {
        let prev_host = host_path(sys_root, prev)?;
        if !candidates.contains(&prev_host) {
            candidates.push(prev_host);
        }
    }
    for path in candidates {
        ordinary(&path)?;
        if !path.try_exists()? {
            continue;
        }
        if let Ok(bytes) = acme::private_file(&path).and_then(acme::contents) {
            if std::str::from_utf8(&bytes).is_ok_and(|s| cloudflare::token(s).is_ok()) {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

pub(super) fn host_credentials_path(sys_root: &Path, site: &Site) -> Result<Option<PathBuf>> {
    site.credentials_path
        .as_deref()
        .map(|p| host_path(sys_root, p))
        .transpose()
}

fn write_bytes(path: &Path, mode: u32, bytes: &[u8]) -> Result<()> {
    atomic_write(path, mode, |f| Ok(f.write_all(bytes)?))
}

fn secret_before(path: &Path) -> Result<Option<Vec<u8>>> {
    ordinary(path)?;
    if path.try_exists()? {
        Ok(Some(acme::contents(acme::private_file(path)?)?))
    } else {
        Ok(None)
    }
}

fn restore_secret(path: &Path, bytes: Option<&[u8]>) -> Result<()> {
    if secret_before(path)?.as_deref() == bytes {
        return Ok(());
    }
    match bytes {
        Some(b) => write_bytes(path, 0o600, b),
        None => Ok(fs::remove_file(path)?),
    }
}

fn owned_site(path: &Path, instance: &Path) -> Result<Option<String>> {
    if check_replacement(path)?.is_none() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)?;
    ensure!(
        text.lines().next() == Some(&nginx::owner(instance)?),
        "站点 {} 不属于本实例，请使用 --origin 接入已有反代",
        path.display()
    );
    Ok(Some(text))
}

fn replace_site(
    path: &Path,
    instance: &Path,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<()> {
    ensure!(
        owned_site(path, instance)?.as_deref() == before,
        "站点在操作期间发生改变：{}",
        path.display()
    );
    if before != after {
        match after {
            Some(s) => write_bytes(path, 0o644, s.as_bytes())?,
            None => fs::remove_file(path)?,
        }
    }
    Ok(())
}

fn await_probe(mut probe: impl FnMut() -> Result<()>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match probe() {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

pub(super) fn refresh_media_proxy(rt: &Runtime, sys_root: &Path, instance: &Path) -> Result<()> {
    refresh_proxy_with(&Host, rt, sys_root, instance)
}

fn refresh_proxy_with(
    backend: &impl Backend,
    rt: &Runtime,
    sys_root: &Path,
    instance: &Path,
) -> Result<()> {
    let Some(site) = metadata(instance)? else {
        return Ok(());
    };
    let path = host_path(sys_root, &site.site_path)?;
    if check_replacement(&path)?.is_none() {
        return Ok(());
    }
    let before = fs::read_to_string(&path)?;
    if before.lines().next() != Some(&nginx::owner(instance)?) {
        eprintln!("跳过其他实例的 Nginx 站点 {}", path.display());
        return Ok(());
    }
    let location = format!("location {} {{", nginx::LEGACY_MEDIA);
    if before.lines().any(|line| line.trim() == location) {
        return Ok(());
    }
    let port = setup::port(
        &EnvFile::read(instance)?
            .get("PICCOVE_PORT")
            .unwrap_or_else(|| "8080".into()),
    )?;
    let after = nginx::site(
        sys_root,
        instance,
        &site.domain,
        &site.cert_name,
        port,
        true,
    )?;
    replace_site(&path, instance, Some(&before), Some(&after))?;
    if let Err(error) = backend.reload(rt, sys_root) {
        replace_site(&path, instance, Some(&after), Some(&before))
            .with_context(|| format!("加载历史媒体配置失败：{error:#}，恢复原配置失败"))?;
        let recovery = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        backend
            .reload(&recovery, sys_root)
            .with_context(|| format!("加载历史媒体配置失败：{error:#}，重新加载原配置失败"))?;
        return Err(error).context("已恢复原 Nginx 站点，可再次执行 update 重试");
    }
    Ok(())
}

fn http_probe(sys_root: &Path, domain: &str, port: u16) -> Result<()> {
    let token = uuid::Uuid::new_v4().simple().to_string();
    let body = uuid::Uuid::new_v4().to_string();
    let _challenge = acme::HttpFile::create(sys_root, &token, &body)?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?;
    let url = format!("http://127.0.0.1:{port}/.well-known/acme-challenge/{token}");
    await_probe(|| {
        let response = client
            .get(&url)
            .header("Host", domain)
            .send()
            .with_context(|| format!("无法连接 127.0.0.1:{port} 或读取 HTTP 响应"))?;
        let status = response.status();
        ensure!(
            status.is_success(),
            "本机挑战路由返回 HTTP {status}，请检查 {domain} 的站点归属与文件访问权限"
        );
        let mut data = Vec::new();
        response
            .take(body.len() as u64 + 1)
            .read_to_end(&mut data)?;
        ensure!(
            data == body.as_bytes(),
            "本机挑战内容不匹配，{domain} 的请求由其他路由响应"
        );
        Ok(())
    })
}

fn served_leaf(addr: SocketAddr, domain: &str) -> Result<Vec<u8>> {
    let timeout = Duration::from_secs(2);
    let stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    handshake(domain, stream)
}

fn handshake(domain: &str, stream: impl Read + Write + std::fmt::Debug) -> Result<Vec<u8>> {
    let mut tls = SslConnector::builder(SslMethod::tls_client())?;
    // The issued leaf itself is the pin. This also permits rollback verification of an expired leaf.
    tls.set_verify(SslVerifyMode::NONE);
    let stream = tls
        .build()
        .connect(domain, stream)
        .map_err(|e| anyhow::anyhow!("TLS 握手失败：{e}"))?;
    Ok(stream
        .ssl()
        .peer_certificate()
        .context("SNI 未返回叶证书")?
        .to_der()?)
}

trait Backend {
    fn prepare(&self, rt: &Runtime, sys_root: &Path) -> Result<()>;
    fn reload(&self, rt: &Runtime, sys_root: &Path) -> Result<()>;
    fn http(&self, sys_root: &Path, domain: &str) -> Result<()>;
    fn tls(&self, domain: &str, expected: &[u8]) -> Result<()>;
    fn issue(
        &self,
        rt: &Runtime,
        sys_root: &Path,
        site: &Site,
        dns: Option<&str>,
    ) -> Result<(Vec<u8>, Vec<u8>)>;
    fn verify_dns(&self, rt: &Runtime, domain: &str, token: &str) -> Result<()>;
    fn restore_app(&self, rt: &Runtime, instance: &Path) -> Result<()> {
        operations::apply_config(rt, instance, &owned_compose(rt, instance)?)
    }
}

struct Host;
impl Backend for Host {
    fn prepare(&self, rt: &Runtime, sys_root: &Path) -> Result<()> {
        nginx::check_ports(sys_root)?;
        nginx::install(rt, sys_root)
    }
    fn reload(&self, rt: &Runtime, sys_root: &Path) -> Result<()> {
        nginx::reload(rt, sys_root)
    }
    fn http(&self, sys_root: &Path, domain: &str) -> Result<()> {
        http_probe(sys_root, domain, 80)
    }
    fn tls(&self, domain: &str, expected: &[u8]) -> Result<()> {
        await_probe(|| {
            ensure!(
                served_leaf(([127, 0, 0, 1], 443).into(), domain)? == expected,
                "127.0.0.1:443 的 SNI {domain} 返回了不同的叶证书"
            );
            Ok(())
        })
    }
    fn issue(
        &self,
        rt: &Runtime,
        sys_root: &Path,
        site: &Site,
        dns: Option<&str>,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        acme::issue(sys_root, &site.domain, dns, &rt.cancelled)
    }
    fn verify_dns(&self, rt: &Runtime, domain: &str, token: &str) -> Result<()> {
        cloudflare::verify(domain, token, &rt.cancelled).context("Cloudflare API Token 验证未通过")
    }
}

// All paths below come from the private local transaction, never from a backup manifest.
#[derive(Serialize, Deserialize)]
struct Undo {
    site_path: PathBuf,
    before: Option<String>,
    removed_attributes: Option<(u32, u32, u32)>,
    preflight: Option<String>,
    final_site: Option<String>,
    candidate: Option<Site>,
    old_link: Option<PathBuf>,
    new_generation: Option<String>,
    credentials: Option<Vec<u8>>,
    metadata: Option<Vec<u8>>,
    schedule: renewal::State,
    env: Option<Vec<u8>>,
}

impl Undo {
    fn save(&self, instance: &Path) -> Result<()> {
        atomic_write(&instance.join(PENDING), 0o600, |f| {
            Ok(serde_json::to_writer(f, self)?)
        })?;
        Ok(File::open(instance)?.sync_all()?)
    }

    fn rollback(&self, backend: &impl Backend, sys_root: &Path, instance: &Path) -> Result<()> {
        let rt = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let mut errors = Vec::new();
        let mut record = |label: &str, result: Result<()>| {
            if let Err(e) = result {
                errors.push(format!("{label}：{e:#}"));
            }
        };
        let root = acme::root(sys_root);
        if let (Some(site), Some(generation)) = (&self.candidate, &self.new_generation) {
            record(
                "恢复证书软链",
                (|| {
                    let new = Path::new("../archive")
                        .join(&site.cert_name)
                        .join(generation);
                    let current = match fs::read_link(root.join("live").join(&site.cert_name)) {
                        Ok(target) => Some(target),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                        Err(e) => return Err(e.into()),
                    };
                    if current.as_ref() == Some(&new) {
                        acme::switch(&root, &site.cert_name, self.old_link.as_deref())?;
                    } else {
                        ensure!(current == self.old_link, "活动证书已被其他操作更改");
                    }
                    Ok(())
                })(),
            );
        }
        record(
            "恢复 Nginx 站点并重载",
            (|| {
                let path = host_path(sys_root, &self.site_path)?;
                let current = owned_site(&path, instance)?;
                if current != self.before {
                    ensure!(
                        current == self.preflight || current == self.final_site,
                        "受管文件已被独立修改，保留现场 {}",
                        path.display()
                    );
                    if let (None, Some(text), Some((uid, gid, mode))) =
                        (&current, &self.before, self.removed_attributes)
                    {
                        write_replacement(&path, None, mode, |f| {
                            let m = f.metadata()?;
                            if (m.uid(), m.gid()) != (uid, gid) {
                                std::os::unix::fs::fchown(&*f, Some(uid), Some(gid))?;
                            }
                            Ok(f.write_all(text.as_bytes())?)
                        })?;
                    } else {
                        replace_site(&path, instance, current.as_deref(), self.before.as_deref())?;
                    }
                }
                // On retry a previous rollback may already have restored the bytes but failed its reload.
                backend.reload(&rt, sys_root)?;
                if let Some(bytes) = self.metadata.as_ref().filter(|_| self.before.is_some()) {
                    if let Ingress::ManagedHttps(old) = serde_json::from_slice(bytes)? {
                        if let CertState::Valid { leaf_der, .. } =
                            acme::inspect_certificate(&root, &old.cert_name, &old.domain)?
                        {
                            backend.tls(&old.domain, &leaf_der)?;
                        }
                    }
                }
                Ok(())
            })(),
        );
        if let Some(site) = &self.candidate {
            if let Some(path) = &site.credentials_path {
                record(
                    "恢复 DNS 凭据",
                    host_path(sys_root, path)
                        .and_then(|p| restore_secret(&p, self.credentials.as_deref())),
                );
            }
        }
        record(
            "恢复入口元数据",
            restore_secret(&instance.join(METADATA), self.metadata.as_deref()),
        );
        record(
            "恢复续期任务",
            renewal::Schedule::new(sys_root, instance).and_then(|s| s.set(&rt, &self.schedule)),
        );
        if let Some(env) = &self.env {
            record(
                "恢复 .env 与原 Compose 服务",
                (|| {
                    let path = instance.join(".env");
                    if fs::read(&path)? != *env {
                        write_bytes(&path, 0o600, env)?;
                    }
                    backend.restore_app(&rt, instance)
                })(),
            );
        }
        ensure!(errors.is_empty(), "{}", errors.join("；"));
        if let (Some(site), Some(generation)) = (&self.candidate, &self.new_generation) {
            let dir = root.join("archive").join(&site.cert_name).join(generation);
            if dir.try_exists()? {
                fs::remove_dir_all(dir)?;
            }
        }
        fs::remove_file(instance.join(PENDING))?;
        Ok(())
    }
}

pub(super) fn recover(sys_root: &Path, instance: &Path) -> Result<()> {
    let pending = instance.join(PENDING);
    ordinary(&pending)?;
    if pending.try_exists()? {
        verify_root_owned_tree(instance, true)?;
        let _lock = acme::lock(&acme::root(sys_root))?;
        let file = acme::private_file(&pending)?;
        ensure!(
            file.metadata()?.uid() == unsafe { libc::geteuid() },
            "入口回滚记录属主异常"
        );
        let undo: Undo = serde_json::from_reader(file)?;
        undo.rollback(&Host, sys_root, instance)
            .context("接续回滚受管入口失败，保留进度记录")?;
        println!("已恢复中断操作前的入口配置。");
    }
    Ok(())
}

pub(super) fn change(
    rt: &Runtime,
    sys_root: &Path,
    instance: &Path,
    request: Option<&Request>,
    port: u16,
    env: Option<&EnvFile>,
    apply: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let old = metadata(instance)?;
    if request.is_none() && old.is_none() {
        return apply();
    }
    verify_root_owned_tree(instance, true)?;
    let _lock = acme::lock(&acme::root(sys_root))?;
    transition(
        &Host,
        rt,
        sys_root,
        instance,
        old.as_ref(),
        request,
        Operation::Configure {
            port,
            restored: None,
            env,
        },
        apply,
    )
}

enum Operation<'a> {
    Renew,
    Configure {
        port: u16,
        restored: Option<&'a Path>,
        env: Option<&'a EnvFile>,
    },
}

fn transition(
    backend: &impl Backend,
    rt: &Runtime,
    sys_root: &Path,
    instance: &Path,
    old: Option<&Site>,
    request: Option<&Request>,
    operation: Operation<'_>,
    apply: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let root = acme::root(sys_root);
    let (old_link, state) = match request {
        Some(req) => acme::current(&root, &cert_name(instance, &req.domain), &req.domain)?,
        None => (None, CertState::Absent),
    };
    let (port, restored, env) = match operation {
        Operation::Configure {
            port,
            restored,
            env,
        } => (port, restored, env),
        Operation::Renew => {
            if let CertState::Valid {
                remaining_secs,
                not_after_unix,
                ..
            } = state
            {
                println!(
                    "{} 证书剩余 {} 天，到期 Unix 时间 {not_after_unix}。",
                    request.unwrap().domain,
                    remaining_secs / 86400
                );
                return Ok(());
            }
            (
                setup::port(
                    &EnvFile::read(instance)?
                        .get("PICCOVE_PORT")
                        .unwrap_or_else(|| "8080".into()),
                )?,
                None,
                None,
            )
        }
    };
    let previous = old.map(|s| host_path(sys_root, &s.site_path)).transpose()?;
    let (path, candidate) = if let Some(req) = request {
        backend.prepare(rt, sys_root)?;
        let path = nginx::site_path(sys_root, instance, &req.domain, previous.as_deref())
            .context("无法接管 Nginx 站点，可通过 --origin 使用外部反代")?;
        let name = cert_name(instance, &req.domain);
        let use_dns = req.uses_cloudflare();
        let site = Site {
            domain: req.domain.clone(),
            site_path: Path::new("/").join(path.strip_prefix(sys_root)?),
            credentials_path: use_dns.then(|| credentials(&name)),
            challenge: if use_dns {
                Challenge::DnsCloudflare
            } else {
                Challenge::Http01
            },
            cert_name: name,
        };
        (path, Some(site))
    } else {
        (previous.context("缺少原受管站点路径")?, None)
    };
    let before = owned_site(&path, instance)?;
    let schedule = renewal::Schedule::new(sys_root, instance)?;
    let dns_path = candidate
        .as_ref()
        .and_then(|s| s.credentials_path.as_deref())
        .map(|p| host_path(sys_root, p))
        .transpose()?;
    let prior = dns_path
        .as_deref()
        .map(secret_before)
        .transpose()?
        .flatten();
    let source = if let Some(raw_token) = request.and_then(|r| r.token.as_deref()) {
        let normalized = cloudflare::token(raw_token)?;
        Some(format!("dns_cloudflare_api_token = {normalized}\n").into_bytes())
    } else {
        request
            .and_then(|r| r.dns.as_deref())
            .filter(|p| Some(*p) != dns_path.as_deref())
            .map(cloudflare::read_input_file)
            .transpose()?
    };
    let updated_dns = source.is_some();
    let token = if dns_path.is_some() {
        let bytes = source
            .as_deref()
            .or(prior.as_deref())
            .context("缺少本实例 Cloudflare 凭据")?;
        Some(cloudflare::token(std::str::from_utf8(bytes)?)?.to_owned())
    } else {
        None
    };
    let final_site = candidate
        .as_ref()
        .map(|s| nginx::site(sys_root, instance, &s.domain, &s.cert_name, port, true))
        .transpose()?;
    let preflight = match (&candidate, &state) {
        (Some(s), CertState::Absent | CertState::NeedsRenewal { .. })
            if s.challenge == Challenge::Http01 && restored.is_none() =>
        {
            let http = nginx::site(sys_root, instance, &s.domain, &s.cert_name, port, false)?;
            Some(match (&before, old) {
                (Some(current), Some(previous))
                    if previous.domain == s.domain
                        && matches!(state, CertState::NeedsRenewal { .. }) =>
                {
                    current.clone()
                }
                (_, Some(previous)) if previous.domain == s.domain => http,
                (Some(current), Some(_)) => {
                    format!("{current}\n{}", http.split_once('\n').unwrap().1)
                }
                _ => http,
            })
        }
        _ => None,
    };
    let removed_attributes = if before.is_some() && candidate.is_none() {
        let m = fs::metadata(&path)?;
        Some((m.uid(), m.gid(), m.mode() & 0o777))
    } else {
        None
    };
    let mut undo = Undo {
        site_path: Path::new("/").join(path.strip_prefix(sys_root)?),
        before,
        preflight,
        final_site,
        candidate: candidate.clone(),
        old_link,
        removed_attributes,
        new_generation: None,
        credentials: prior,
        metadata: secret_before(&instance.join(METADATA))?,
        schedule: schedule.state(rt)?,
        env: None,
    };
    undo.save(instance)?;
    let result = (|| -> Result<()> {
        if let (Some(path), Some(bytes)) = (&dns_path, source) {
            if undo.credentials.as_deref() != Some(&bytes) {
                write_bytes(path, 0o600, &bytes)?;
            }
        }
        if let (Some(s), Some(preflight)) = (&candidate, &undo.preflight) {
            replace_site(&path, instance, undo.before.as_deref(), Some(preflight))?;
            backend
                .reload(rt, sys_root)
                .context("加载 HTTP-01 预检站点失败")?;
            backend.http(sys_root, &s.domain)?;
        }
        let mut leaf = None;
        if let Some(s) = &candidate {
            leaf = Some(match state {
                CertState::Valid { leaf_der, .. } => {
                    if updated_dns {
                        if let Some(tok) = token.as_deref() {
                            backend.verify_dns(rt, &s.domain, tok)?;
                        }
                    }
                    leaf_der
                }
                _ => {
                    let (chain, key) = if let Some(saved) = restored {
                        (
                            acme::read_secret(&saved.join("fullchain.pem"))?,
                            acme::read_secret(&saved.join("privkey.pem"))?,
                        )
                    } else {
                        backend
                            .issue(rt, sys_root, s, token.as_deref())
                            .context("ACME 签发失败")?
                    };
                    let name = format!("cert-{}", uuid::Uuid::new_v4().simple());
                    undo.new_generation = Some(name.clone());
                    undo.save(instance)?;
                    let archive = root.join("archive").join(&s.cert_name);
                    acme::private_dir(&archive)?;
                    let generation = archive.join(&name);
                    fs::DirBuilder::new().mode(0o700).create(&generation)?;
                    acme::write_pems(&generation, &chain, &key)?;
                    let CertState::Valid { leaf_der, .. } =
                        acme::inspect_generation(&generation, &s.domain)?
                    else {
                        bail!("新签发证书的剩余有效期不足")
                    };
                    acme::switch(
                        &root,
                        &s.cert_name,
                        Some(&Path::new("../archive").join(&s.cert_name).join(name)),
                    )?;
                    leaf_der
                }
            });
        }
        replace_site(
            &path,
            instance,
            undo.preflight.as_deref().or(undo.before.as_deref()),
            undo.final_site.as_deref(),
        )?;
        if undo.before.is_some() || candidate.is_some() {
            backend
                .reload(rt, sys_root)
                .context("加载变更后的 Nginx 站点失败")?;
        }
        if let (Some(s), Some(leaf)) = (&candidate, leaf) {
            backend.tls(&s.domain, &leaf)?;
        }
        let ingress = candidate
            .clone()
            .map_or(Ingress::External, Ingress::ManagedHttps);
        write_bytes(
            &instance.join(METADATA),
            0o600,
            &serde_json::to_vec_pretty(&ingress)?,
        )?;
        schedule.set(rt, &schedule.desired(candidate.is_some()))?;
        if let Some(env) = env {
            undo.env = Some(env.text.as_bytes().to_vec());
            undo.save(instance)?;
        }
        apply()?;
        fs::remove_file(instance.join(PENDING))?;
        Ok(())
    })();
    if let Err(error) = result {
        match undo.rollback(backend, sys_root, instance) {
            Ok(()) => bail!("{error:#}。已回滚原站点、活动证书、入口配置与续期任务"),
            Err(e) => bail!(
                "{error:#}。回滚未完成：{e:#}。修复后重新执行可接续 {}",
                instance.join(PENDING).display()
            ),
        }
    }
    if let Some(site) = candidate.as_ref().filter(|_| undo.new_generation.is_some()) {
        println!("{} 新证书已生效，已通过本机 SNI 核验。", site.domain);
    } else if let Some(site) = candidate.as_ref().filter(|_| updated_dns) {
        if let Some(path) = &site.credentials_path {
            println!(
                "已为 {} 保存 Cloudflare DNS-01 受管凭据（0600）：{}",
                site.domain,
                path.display()
            );
        }
    }
    Ok(())
}

fn renew_once(rt: &Runtime, sys_root: &Path, instance: &Path) -> Result<()> {
    let _lock = lock(instance, "cert-renew")?;
    recover(sys_root, instance)?;
    let old = metadata(instance)?.context("本实例未启用受管 HTTPS")?;
    verify_root_owned_tree(instance, true)?;
    let root = acme::root(sys_root);
    let _acme = acme::lock(&root)?;
    let request = Request::from_site(sys_root, &old)?;
    transition(
        &Host,
        rt,
        sys_root,
        instance,
        Some(&old),
        Some(&request),
        Operation::Renew,
        || Ok(()),
    )
}

pub(super) fn renew(rt: &Runtime, sys_root: &Path, instance: &Path, daemon: bool) -> Result<()> {
    loop {
        let result = renew_once(rt, sys_root, instance);
        if !daemon {
            return result;
        }
        if let Err(e) = result {
            eprintln!("本轮证书检查失败：{e:#}");
        }
        let next = Instant::now() + Duration::from_secs(12 * 3600);
        while Instant::now() < next {
            if rt.cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

pub(super) fn describe(
    rt: &Runtime,
    sys_root: &Path,
    instance: &Path,
    origin: &url::Url,
    doctor: bool,
) -> Result<()> {
    let Some(site) = metadata(instance)? else {
        println!(
            "入口模式：{}",
            if origin.scheme() == "https" {
                "外部反向代理"
            } else {
                "本机或 SSH 隧道"
            }
        );
        return Ok(());
    };
    let verification = match site.challenge {
        Challenge::Http01 => "HTTP-01".to_owned(),
        Challenge::DnsCloudflare => {
            let masked = site
                .credentials_path
                .as_deref()
                .and_then(|p| host_path(sys_root, p).ok())
                .and_then(|p| acme::private_file(&p).and_then(acme::contents).ok())
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|s| cloudflare::token(&s).ok().map(cloudflare::mask));
            match (&site.credentials_path, masked) {
                (Some(path), Some(m)) => {
                    format!("Cloudflare DNS-01（Token: {m}，凭据：{}）", path.display())
                }
                (Some(path), None) => format!("Cloudflare DNS-01（凭据：{}）", path.display()),
                _ => "Cloudflare DNS-01".to_owned(),
            }
        }
    };
    println!(
        "入口模式：受管 HTTPS 443\n域名：{}\n验证方式：{verification}\n受管站点：{}",
        site.domain,
        site.site_path.display()
    );
    let cert = acme::inspect_certificate(&acme::root(sys_root), &site.cert_name, &site.domain)?;
    match &cert {
        CertState::Absent => println!("证书尚未签发"),
        CertState::Valid { remaining_secs, .. } | CertState::NeedsRenewal { remaining_secs } => {
            println!("证书剩余 {} 天", remaining_secs.div_euclid(86400))
        }
    }
    let state = renewal::Schedule::new(sys_root, instance)?.state(rt)?;
    println!(
        "续期任务：{}，{}",
        if state.enabled {
            "已启用"
        } else {
            "未启用"
        },
        if state.active {
            "运行中"
        } else {
            "未运行"
        }
    );
    if doctor {
        if site.challenge == Challenge::DnsCloudflare {
            let cred = host_path(
                sys_root,
                site.credentials_path
                    .as_deref()
                    .context("缺少 Cloudflare 凭据路径")?,
            )?;
            let bytes = acme::contents(acme::private_file(&cred)?)?;
            cloudflare::token(std::str::from_utf8(&bytes)?)?;
        }
        ensure!(state.active && state.enabled, "自动续期任务异常");
        match cert {
            CertState::Absent => bail!("缺少活动证书"),
            CertState::NeedsRenewal { remaining_secs } => ensure!(remaining_secs > 0, "证书已过期"),
            CertState::Valid { leaf_der, .. } => Host.tls(&site.domain, &leaf_der)?,
        }
    }
    Ok(())
}
