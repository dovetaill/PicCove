use super::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Fixture {
    site: PathBuf,
    reloads: RefCell<Vec<String>>,
    failure: Cell<Option<&'static str>>,
    issued: Cell<usize>,
    app_rollbacks: Cell<usize>,
}

impl Fixture {
    fn check(&self, stage: &'static str) -> Result<()> {
        if self.failure.get() == Some(stage) {
            self.failure.set(None);
            bail!("fixture {stage}");
        }
        Ok(())
    }
}

impl Backend for Fixture {
    fn prepare(&self, _: &Runtime, _: &Path) -> Result<()> {
        Ok(())
    }
    fn reload(&self, _: &Runtime, _: &Path) -> Result<()> {
        self.reloads.borrow_mut().push(if self.site.try_exists()? {
            fs::read_to_string(&self.site)?
        } else {
            String::new()
        });
        self.check("reload")
    }
    fn http(&self, _: &Path, domain: &str) -> Result<()> {
        let body = fs::read_to_string(&self.site)?;
        ensure!(
            body.contains(&format!("server_name {domain};"))
                && body.contains("/.well-known/acme-challenge/")
        );
        self.check("http")
    }
    fn tls(&self, _: &str, der: &[u8]) -> Result<()> {
        openssl::x509::X509::from_der(der)?;
        self.check("tls")
    }
    fn issue(
        &self,
        _: &Runtime,
        _: &Path,
        site: &Site,
        dns: Option<&str>,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        self.check("issue")?;
        self.issued.set(self.issued.get() + 1);
        if let Some(token) = dns {
            ensure!(matches!(token, "fixture-token" | "rotated-token"));
        }
        Ok(acme::tests::pair(&site.domain, -600, 90 * 86400))
    }
    fn verify_dns(&self, _: &Runtime, _: &str, token: &str) -> Result<()> {
        self.check("verify_dns")?;
        ensure!(
            matches!(token, "fixture-token" | "rotated-token"),
            "invalid Cloudflare token"
        );
        Ok(())
    }
    fn restore_app(&self, _: &Runtime, instance: &Path) -> Result<()> {
        ensure!(fs::read(instance.join(".env"))? == b"PICCOVE_PORT=18081\n");
        self.app_rollbacks.set(self.app_rollbacks.get() + 1);
        self.check("restore-app")
    }
}

#[test]
fn update_refreshes_only_old_owned_media_proxy_and_restores_failed_reload() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let instance = temp.path().join("instance");
    fs::create_dir(&instance)?;
    let rt = Runtime::new()?;
    let domain = "old.test";
    let site = Site {
        domain: domain.into(),
        cert_name: cert_name(&instance, domain),
        site_path: PathBuf::from(format!("/piccove{}.conf", suffix(&instance))),
        credentials_path: None,
        challenge: Challenge::Http01,
    };
    let path = host_path(temp.path(), &site.site_path)?;
    let fixture = Fixture {
        site: path.clone(),
        ..Default::default()
    };
    let refresh = || refresh_proxy_with(&fixture, &rt, temp.path(), &instance);
    refresh()?;
    write_bytes(
        &instance.join(METADATA),
        0o600,
        &serde_json::to_vec(&Ingress::ManagedHttps(site.clone()))?,
    )?;
    write_bytes(&instance.join(".env"), 0o600, b"PICCOVE_PORT=18999\n")?;
    fs::write(&path, "foreign")?;
    refresh()?;
    assert_eq!(fs::read_to_string(&path)?, "foreign");
    let new = nginx::site(temp.path(), &instance, domain, &site.cert_name, 18999, true)?;
    let start = new
        .find(&format!("    location {} {{", nginx::LEGACY_MEDIA))
        .unwrap();
    let end = start + new[start..].find("    }\n").unwrap() + "    }\n".len();
    let mut old = new.clone();
    old.replace_range(start..end, "");
    fs::write(&path, &old)?;
    fixture.failure.set(Some("reload"));
    assert!(refresh().is_err());
    assert_eq!(fs::read_to_string(&path)?, old);
    refresh()?;
    refresh()?;
    assert_eq!(fs::read_to_string(path)?, new);
    assert_eq!(*fixture.reloads.borrow(), [new.clone(), old, new]);
    Ok(())
}

#[test]
fn mode_changes_and_recovery_protect_original_site_certificate_and_schedule() -> Result<()> {
    const FIXTURE: &str = "PICCOVE_WAVE3_FIXTURE";
    // Keep the service manager executable and its state private to this test process.
    let Some(work) = std::env::var_os(FIXTURE) else {
        let t = tempfile::tempdir()?;
        let script = t.path().join("systemctl");
        fs::write(
            &script,
            r#"#!/bin/sh
set -eu
dir=$PICCOVE_WAVE3_FIXTURE
case "$1" in
show)
    enabled=disabled; active=inactive
    if [ -f "$dir/enabled" ]; then read -r enabled < "$dir/enabled"; fi
    if [ -f "$dir/active" ]; then read -r active < "$dir/active"; fi
    printf 'UnitFileState=%s\nActiveState=%s\n' "$enabled" "$active";;
daemon-reload) ;;
enable) echo enabled > "$dir/enabled";;
disable) echo disabled > "$dir/enabled";;
start) echo active > "$dir/active";;
stop) echo inactive > "$dir/active";;
*) exit 25;;
esac
"#,
        )?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
        let result=Command::new(std::env::current_exe()?).args(["--exact","ctl::https::tests::mode_changes_and_recovery_protect_original_site_certificate_and_schedule","--nocapture"])
            .env("PATH",t.path()).env("TMPDIR",t.path()).env(FIXTURE,t.path()).output()?;
        ensure!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return Ok(());
    };
    let sys = Path::new(&work);
    let instance = &sys.join("srv/media site");
    let etc = sys.join("etc/nginx");
    fs::create_dir_all(instance)?;
    fs::create_dir_all(etc.join("conf.d"))?;
    fs::create_dir_all(sys.join("run/systemd/system"))?;
    fs::write(etc.join("nginx.conf"), "http { include conf.d/*.conf; }")?;
    let neighbor = etc.join("conf.d/neighbor.conf");
    fs::write(
        &neighbor,
        "server { listen 443; server_name neighbor.test; }",
    )?;
    let rt = Runtime::new()?;
    let root = acme::root(sys);
    let _host = acme::lock(&root)?;
    let a = Request {
        domain: "old.test".into(),
        dns: None,
        token: None,
    };
    let dns = sys.join("source.ini");
    write_bytes(&dns, 0o644, b"fixture-token")?;
    let b = Request {
        domain: "new.test".into(),
        dns: Some(dns),
        token: None,
    };
    let backend = Fixture {
        site: nginx::site_path(sys, instance, &a.domain, None)?,
        ..Fixture::default()
    };
    write_bytes(&instance.join(".env"), 0o600, b"PICCOVE_PORT=18081\n")?;
    let env = EnvFile::read(instance)?;
    let activate = |req: Option<&Request>, app: &dyn Fn() -> Result<()>| -> Result<()> {
        transition(
            &backend,
            &rt,
            sys,
            instance,
            metadata(instance)?.as_ref(),
            req,
            Operation::Configure {
                port: 18081,
                restored: None,
                env: Some(&env),
            },
            app,
        )
    };
    for stage in ["http", "issue", "reload", "tls"] {
        backend.failure.set(Some(stage));
        let e = activate(Some(&a), &|| Ok(())).unwrap_err();
        assert!(e.to_string().contains("已回滚"), "{e:#}");
        assert!(
            !backend.site.exists()
                && !instance.join(PENDING).exists()
                && !instance.join(METADATA).exists()
        );
        assert_eq!(
            acme::inspect_certificate(&root, &cert_name(instance, &a.domain), &a.domain)?,
            CertState::Absent
        );
    }
    activate(Some(&a), &|| Ok(()))?;
    let old = metadata(instance)?.unwrap();
    let old_bytes = fs::read(&backend.site)?;
    let meta = fs::read(instance.join(METADATA))?;
    assert_eq!(fs::metadata(instance.join(METADATA))?.mode() & 0o777, 0o600);
    assert_eq!(
        serde_json::from_slice::<Value>(&meta)?["challenge"],
        "http01"
    );
    let sched = renewal::Schedule::new(sys, instance)?;
    assert_eq!(sched.state(&rt)?, sched.desired(true));
    let issued = backend.issued.get();
    activate(Some(&a), &|| Ok(()))?;
    assert_eq!(backend.issued.get(), issued);
    let renew = || {
        transition(
            &backend,
            &rt,
            sys,
            instance,
            Some(&old),
            Some(&a),
            Operation::Renew,
            || Ok(()),
        )
    };
    let reloads = backend.reloads.borrow().len();
    renew()?;
    assert_eq!(backend.reloads.borrow().len(), reloads);
    let (cert, key) = acme::tests::pair(&a.domain, -86400, 5 * 86400);
    let near = acme::stage(&root, &old.cert_name, &cert, &key)?.keep();
    let previous = Path::new("../archive")
        .join(&old.cert_name)
        .join(near.file_name().unwrap());
    acme::switch(&root, &old.cert_name, Some(&previous))?;
    backend.failure.set(Some("tls"));
    assert!(renew().unwrap_err().to_string().contains("已回滚"));
    assert_eq!(acme::live_target(&root, &old.cert_name)?, Some(previous));
    assert_eq!(fs::read(&backend.site)?, old_bytes);
    renew()?;
    let old_link = acme::live_target(&root, &old.cert_name)?;
    assert!(matches!(
        acme::inspect_certificate(&root, &old.cert_name, &a.domain)?,
        CertState::Valid { .. }
    ));
    // New HTTP-01 preflight keeps the old HTTPS server until validation succeeds.
    backend.failure.set(Some("issue"));
    let http = Request {
        domain: "new.test".into(),
        dns: None,
        token: None,
    };
    assert!(activate(Some(&http), &|| Ok(())).is_err());
    assert!(backend
        .reloads
        .borrow()
        .iter()
        .any(|t| t.contains("listen 443 ssl;")
            && t.contains("server_name old.test;")
            && t.contains("server_name new.test;")
            && t.contains("return 404;")));
    let failed = activate(Some(&b), &|| {
        fs::write(instance.join(".env"), b"broken")?;
        bail!("api/web failure")
    });
    assert!(failed.unwrap_err().to_string().contains("已回滚"));
    assert_eq!(fs::read(&backend.site)?, old_bytes);
    assert_eq!(fs::read(instance.join(METADATA))?, meta);
    assert_eq!(acme::live_target(&root, &old.cert_name)?, old_link);
    assert_eq!(backend.app_rollbacks.get(), 1);
    assert!(!host_path(sys, &credentials(&cert_name(instance, &b.domain)))?.exists());
    // Unknown reload outcome and an interrupted rollback are resumed from the same journal.
    backend.failure.set(Some("restore-app"));
    assert!(activate(None, &|| {
        fs::write(instance.join(".env"), b"new")?;
        bail!("compose")
    })
    .unwrap_err()
    .to_string()
    .contains("回滚未完成"));
    let undo: Undo = serde_json::from_reader(acme::private_file(&instance.join(PENDING))?)?;
    undo.rollback(&backend, sys, instance)?;
    assert_eq!(sched.state(&rt)?, sched.desired(true));
    activate(Some(&b), &|| Ok(()))?;
    let site = metadata(instance)?.unwrap();
    assert_eq!(site.challenge, Challenge::DnsCloudflare);
    let managed_cred = host_path(sys, site.credentials_path.as_ref().unwrap())?;
    assert_eq!(fs::read(&managed_cred)?, b"fixture-token");
    assert_eq!(fs::metadata(&managed_cred)?.mode() & 0o777, 0o600);
    // Direct inline token rotation auto-writes managed 0600 file and rolls back if token verification fails.
    let rotated = Request {
        domain: "new.test".into(),
        dns: None,
        token: Some("rotated-token".into()),
    };
    activate(Some(&rotated), &|| Ok(()))?;
    assert_eq!(
        fs::read_to_string(&managed_cred)?,
        "dns_cloudflare_api_token = rotated-token\n"
    );
    let invalid_token = Request {
        domain: "new.test".into(),
        dns: None,
        token: Some("bad-token".into()),
    };
    assert!(activate(Some(&invalid_token), &|| Ok(()))
        .unwrap_err()
        .to_string()
        .contains("已回滚"));
    assert_eq!(
        fs::read_to_string(&managed_cred)?,
        "dns_cloudflare_api_token = rotated-token\n"
    );
    let backup = sys.join("backup");
    fs::create_dir(&backup)?;
    drop(_host);
    super::backup(sys, instance, &backup)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(
        backup.join(CERT_ARCHIVE),
    )?));
    let entries = tar
        .entries()?
        .map(|r| Ok(r?.path()?.into_owned()))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(entries.len(), 3);
    assert!(entries.contains(&PathBuf::from("CURRENT")));
    let mode = fs::metadata(&backend.site)?.mode() & 0o777;
    fs::set_permissions(&backend.site, fs::Permissions::from_mode(0o640))?;
    backend.failure.set(Some("reload"));
    assert!(activate(None, &|| Ok(())).is_err());
    assert_eq!(fs::metadata(&backend.site)?.mode() & 0o777, 0o640);
    fs::set_permissions(&backend.site, fs::Permissions::from_mode(mode))?;
    activate(None, &|| Ok(()))?;
    assert!(!backend.site.exists() && metadata(instance)?.is_none());
    assert_eq!(sched.state(&rt)?, sched.desired(false));
    // A second instance can hold a certificate for the same domain independently.
    let other = Path::new("/srv/other");
    let other_name = cert_name(other, &b.domain);
    let (cert, key) = acme::tests::pair(&b.domain, -60, 90 * 86400);
    let gen = acme::stage(&root, &other_name, &cert, &key)?.keep();
    acme::switch(
        &root,
        &other_name,
        Some(
            &Path::new("../archive")
                .join(&other_name)
                .join(gen.file_name().unwrap()),
        ),
    )?;
    purge(sys, instance)?;
    assert!(matches!(
        acme::inspect_certificate(&root, &other_name, &b.domain)?,
        CertState::Valid { .. }
    ));
    for s in [&old, &site] {
        assert!(!root.join("archive").join(&s.cert_name).exists());
        assert!(!root.join("live").join(&s.cert_name).try_exists()?);
    }
    assert!(root.join(".lock").is_file());
    assert_eq!(
        fs::read_to_string(&neighbor)?,
        "server { listen 443; server_name neighbor.test; }"
    );
    fs::write(
        &backend.site,
        "# piccove managed https site v1 dir=/a/different-instance\n",
    )?;
    assert!(activate(Some(&a), &|| Ok(()))
        .unwrap_err()
        .to_string()
        .contains("不属于本实例"));
    Ok(())
}

#[test]
fn openssl_handshake_sends_sni_and_returns_exact_leaf() -> Result<()> {
    use openssl::{
        pkey::PKey,
        ssl::{NameType, SslAcceptor},
        x509::X509,
    };
    #[derive(Debug)]
    struct Duplex(io::PipeReader, io::PipeWriter);
    impl Read for Duplex {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }
    impl Write for Duplex {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.1.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.1.flush()
        }
    }
    let (pem, key) = acme::tests::pair("img.example.test", -60, 90 * 86400);
    let cert = X509::from_pem(&pem)?;
    let key = PKey::private_key_from_pem(&key)?;
    let mut accept = SslAcceptor::mozilla_intermediate(SslMethod::tls())?;
    accept.set_certificate(&cert)?;
    accept.set_private_key(&key)?;
    let (to_server, client_writer) = io::pipe()?;
    let (to_client, server_writer) = io::pipe()?;
    let server = Duplex(to_server, server_writer);
    let client = Duplex(to_client, client_writer);
    let thread = std::thread::spawn(move || {
        let stream = accept.build().accept(server).unwrap();
        assert_eq!(
            stream.ssl().servername(NameType::HOST_NAME),
            Some("img.example.test")
        );
    });
    let der = handshake("img.example.test", client)?;
    thread.join().unwrap();
    assert_eq!(der, cert.to_der()?);
    Ok(())
}
