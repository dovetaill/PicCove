use super::*;
use instant_acme::{
    Account, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt, NewAccount, NewOrder,
    OrderStatus, RetryPolicy,
};
use openssl::{
    asn1::Asn1Time,
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    stack::Stack,
    x509::{extension::SubjectAlternativeName, X509Req, X509},
};

pub(super) const RENEW_WINDOW: i64 = 30 * 86400;
pub(super) const PEM_FILES: [&str; 2] = ["fullchain.pem", "privkey.pem"];
#[cfg(test)]
pub(super) mod tests;

pub(super) fn root(sys_root: &Path) -> PathBuf {
    sys_root.join("etc/piccove/acme")
}

pub(super) fn webroot(sys_root: &Path) -> PathBuf {
    sys_root.join("var/lib/piccove-acme")
}

pub(super) fn domain(value: &str) -> Result<String> {
    let name = value.strip_suffix('.').unwrap_or(value);
    ensure!(
        name.len() <= 253
            && name.contains('.')
            && name.split('.').all(|s| !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            && matches!(url::Host::parse(name), Ok(url::Host::Domain(_))),
        "需要完整 DNS 域名，例如 img.example.com"
    );
    Ok(name.to_ascii_lowercase())
}

pub(super) fn private_dir(path: &Path) -> Result<()> {
    ordinary(path)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let meta = fs::metadata(path)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o700,
        "目录须归属当前用户且为 0700：{}",
        path.display()
    );
    Ok(())
}

pub(super) fn private_file(path: &Path) -> Result<File> {
    open_secret(path, true)
}

fn open_secret(path: &Path, managed: bool) -> Result<File> {
    ordinary(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("打开 {} 失败", path.display()))?;
    let m = file.metadata()?;
    ensure!(
        m.is_file()
            && if managed {
                m.mode() & 0o7777 == 0o600
            } else {
                m.mode() & 0o077 == 0
            },
        "需要权限为 {} 的普通文件：{}",
        if managed {
            "0600"
        } else {
            "组及其他用户均不可访问"
        },
        path.display()
    );
    Ok(file)
}

pub(super) fn read_secret(path: &Path) -> Result<Vec<u8>> {
    contents(open_secret(path, false)?)
}

pub(super) fn contents(mut file: File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn lock(root: &Path) -> Result<ExclusiveLock> {
    private_dir(root)?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(".lock"))?;
    ensure!(file.metadata()?.is_file(), "ACME 锁不是普通文件");
    ExclusiveLock::acquire(file).context("无法取得 ACME 排他锁")
}

#[derive(Debug, PartialEq)]
pub(super) enum CertState {
    Absent,
    Valid {
        remaining_secs: i64,
        not_after_unix: i64,
        leaf_der: Vec<u8>,
    },
    NeedsRenewal {
        remaining_secs: i64,
    },
}

pub(super) fn generation_name(name: &str) -> bool {
    name.strip_prefix("cert-").is_some_and(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    })
}

pub(super) fn live_target(root: &Path, name: &str) -> Result<Option<PathBuf>> {
    ensure!(
        Path::new(name).components().count() == 1 && Path::new(name).file_name().is_some(),
        "证书名称无效"
    );
    let live = root.join("live");
    ordinary(&live)?;
    let link = live.join(name);
    let archive = root.join("archive").join(name);
    ordinary(&archive)?;
    if root.try_exists()? {
        let meta = fs::metadata(root)?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o777 == 0o700,
            "ACME 根目录权限异常：{}",
            root.display()
        );
    }
    match fs::read_link(&link) {
        Ok(target) => {
            let generation = target
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| generation_name(n))
                .context("证书软链版本名无效")?;
            ensure!(
                target == Path::new("../archive").join(name).join(generation),
                "证书软链越界：{}",
                link.display()
            );
            let directory = archive.join(generation);
            ordinary(&directory)?;
            ensure!(fs::metadata(&directory)?.is_dir(), "证书软链未指向版本目录");
            Ok(Some(target))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if archive.try_exists()? {
                ensure!(
                    fs::read_dir(&archive)?.next().transpose()?.is_none(),
                    "证书归档存在但 live 软链缺失：{}",
                    link.display()
                );
            }
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| format!("读取证书软链 {} 失败", link.display())),
    }
}

pub(super) fn inspect_generation(dir: &Path, domain: &str) -> Result<CertState> {
    let bytes = contents(private_file(&dir.join(PEM_FILES[0]))?)?;
    let pem = std::str::from_utf8(&bytes)?.trim();
    let end = "-----END CERTIFICATE-----";
    let chain = pem
        .split_inclusive(end)
        .map(|part| {
            let part = part.trim();
            ensure!(
                part.starts_with("-----BEGIN CERTIFICATE-----") && part.ends_with(end),
                "证书链含损坏的 PEM 数据"
            );
            X509::from_pem(part.as_bytes()).context("解析证书链失败")
        })
        .collect::<Result<Vec<_>>>()?;
    let leaf = chain.first().context("证书链为空")?;
    let key = PKey::private_key_from_pem_passphrase(
        &contents(private_file(&dir.join(PEM_FILES[1]))?)?,
        b"",
    )
    .context("解析私钥失败")?;
    ensure!(leaf.public_key()?.public_eq(&key), "证书与私钥不匹配");
    let names = leaf.subject_alt_names().context("证书缺少 SAN")?;
    ensure!(
        names
            .iter()
            .filter_map(|n| n.dnsname())
            .any(|n| n.eq_ignore_ascii_case(domain)
                || n.strip_prefix("*.").is_some_and(|suffix| domain
                    .split_once('.')
                    .is_some_and(|(_, rest)| rest.eq_ignore_ascii_case(suffix)))),
        "证书 SAN 未覆盖 {domain}"
    );
    let now = chrono::Utc::now().timestamp();
    ensure!(
        leaf.not_before() <= Asn1Time::from_unix(now)?.as_ref(),
        "证书尚未生效"
    );
    let diff = Asn1Time::from_unix(0)?.diff(leaf.not_after())?;
    let not_after_unix = i64::from(diff.days) * 86400 + i64::from(diff.secs);
    let remaining_secs = not_after_unix - now;
    Ok(if remaining_secs <= RENEW_WINDOW {
        CertState::NeedsRenewal { remaining_secs }
    } else {
        CertState::Valid {
            remaining_secs,
            not_after_unix,
            leaf_der: leaf.to_der()?,
        }
    })
}

pub(super) fn inspect_certificate(
    acme_root: &Path,
    cert_name: &str,
    domain: &str,
) -> Result<CertState> {
    Ok(current(acme_root, cert_name, domain)?.1)
}

pub(super) fn current(
    acme_root: &Path,
    cert_name: &str,
    domain: &str,
) -> Result<(Option<PathBuf>, CertState)> {
    let target = live_target(acme_root, cert_name)?;
    let state = if let Some(target) = &target {
        inspect_generation(
            &acme_root
                .join("archive")
                .join(cert_name)
                .join(target.file_name().unwrap()),
            domain,
        )?
    } else {
        CertState::Absent
    };
    Ok((target, state))
}

pub(super) fn switch(root: &Path, name: &str, target: Option<&Path>) -> Result<()> {
    let live = root.join("live");
    private_dir(&live)?;
    if let Some(target) = target {
        let temporary = live.join(format!(".{}", uuid::Uuid::new_v4().simple()));
        symlink(target, &temporary)?;
        let temporary = tempfile::TempPath::try_from_path(temporary)?;
        fs::rename(&temporary, live.join(name))?;
    } else {
        fs::remove_file(live.join(name))?;
    }
    Ok(File::open(live)?.sync_all()?)
}

pub(super) struct HttpFile(PathBuf);

impl HttpFile {
    pub(super) fn create(sys_root: &Path, token: &str, body: &str) -> Result<Self> {
        ensure!(
            !token.is_empty()
                && token
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
            "挑战 token 无效"
        );
        let directory = webroot(sys_root).join(".well-known/acme-challenge");
        create_program_dirs(&directory)?;
        let path = directory.join(token);
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&path)?;
        let guard = Self(path);
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.write_all(body.as_bytes())?;
        Ok(guard)
    }
}

impl Drop for HttpFile {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.0) {
            eprintln!("清理 HTTP-01 挑战文件 {} 失败：{e}", self.0.display());
        }
    }
}

async fn order(
    sys_root: &Path,
    domain: &str,
    dns: &mut Option<cloudflare::Challenge>,
    builder: instant_acme::AccountBuilder,
    directory: &str,
) -> Result<(String, Vec<u8>)> {
    let account_file = root(sys_root).join("account.json");
    ordinary(&account_file)?;
    let account = if account_file.try_exists()? {
        builder
            .from_credentials(serde_json::from_reader(private_file(&account_file)?)?)
            .await?
    } else {
        let (account, credentials) = builder
            .create(
                &NewAccount {
                    contact: &[],
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                directory.into(),
                None,
            )
            .await?;
        atomic_write(&account_file, 0o600, |f| {
            Ok(serde_json::to_writer(f, &credentials)?)
        })?;
        account
    };
    let identifiers = [Identifier::Dns(domain.into())];
    let mut order = account.new_order(&NewOrder::new(&identifiers)).await?;
    let mut http = Vec::new();
    let mut authorizations = order.authorizations();
    while let Some(result) = authorizations.next().await {
        let mut auth = result?;
        match auth.status {
            AuthorizationStatus::Valid => continue,
            AuthorizationStatus::Pending => (),
            ref status => bail!("ACME 授权异常：{status:?}"),
        }
        let kind = if dns.is_some() {
            ChallengeType::Dns01
        } else {
            ChallengeType::Http01
        };
        let mut challenge = auth.challenge(kind).context("CA 未提供所选挑战")?;
        if let Some(dns) = dns.as_mut() {
            let txt = challenge.key_authorization().dns_value();
            dns.present(domain, &txt).await?;
            dns.propagation(domain, &txt).await?;
        } else {
            http.push(HttpFile::create(
                sys_root,
                &challenge.token,
                challenge.key_authorization().as_str(),
            )?);
        }
        challenge.set_ready().await?;
    }
    drop(authorizations);
    let retry = RetryPolicy::default().timeout(Duration::from_secs(120));
    ensure!(
        order.poll_ready(&retry).await? == OrderStatus::Ready,
        "ACME 订单验证失败：{:?}",
        order.state()
    );
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)?;
    let key = PKey::from_ec_key(EcKey::generate(&group)?)?;
    let mut csr = X509Req::builder()?;
    csr.set_pubkey(&key)?;
    let mut extensions = Stack::new()?;
    extensions.push(
        SubjectAlternativeName::new()
            .dns(domain)
            .build(&csr.x509v3_context(None))?,
    )?;
    csr.add_extensions(&extensions)?;
    csr.sign(&key, MessageDigest::sha256())?;
    order.finalize_csr(&csr.build().to_der()?).await?;
    Ok((
        order.poll_certificate(&retry).await?,
        key.private_key_to_pem_pkcs8()?,
    ))
}

// The caller holds the host ACME lock through activation, reload and rollback.
pub(super) fn issue(
    sys_root: &Path,
    domain: &str,
    token: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut dns = token.map(cloudflare::Challenge::new).transpose()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (chain, key) = runtime.block_on(async {
        let result = tokio::select! {
            result = order(sys_root,domain,&mut dns,Account::builder()?,LetsEncrypt::Production.url()) => result,
            _ = tokio::time::sleep(Duration::from_secs(360)) => Err(anyhow::anyhow!("ACME 签发超时")),
            _ = async { while !cancelled.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(250)).await; } }
                => Err(anyhow::anyhow!("ACME 签发被中断")),
        };
        if let Some(dns) = &mut dns {
            dns.clear().await.with_context(|| match &result {
                Err(e) => format!("签发失败（{e:#}），清理 DNS 挑战也失败"),
                Ok(_) => "已签发，清理 DNS 挑战失败".into(),
            })?;
        }
        result
    })?;
    Ok((chain.into_bytes(), key))
}

pub(super) fn stage(
    root: &Path,
    name: &str,
    chain: &[u8],
    key: &[u8],
) -> Result<tempfile::TempDir> {
    let archive = root.join("archive").join(name);
    private_dir(&archive)?;
    let generation = tempfile::Builder::new()
        .prefix("cert-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(archive)?;
    write_pems(generation.path(), chain, key)?;
    Ok(generation)
}

pub(super) fn write_pems(generation: &Path, chain: &[u8], key: &[u8]) -> Result<()> {
    for (file, bytes) in PEM_FILES.into_iter().zip([chain, key]) {
        atomic_write(&generation.join(file), 0o600, |f| Ok(f.write_all(bytes)?))?;
    }
    File::open(generation)?.sync_all()?;
    Ok(File::open(generation.parent().unwrap())?.sync_all()?)
}
