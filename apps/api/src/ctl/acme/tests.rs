use super::*;
use openssl::{
    bn::BigNum,
    pkey::{PKeyRef, Private},
    x509::X509NameBuilder,
};

fn key() -> PKey<Private> {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap()
}

fn certificate<T: openssl::pkey::HasPublic>(
    domain: &str,
    public: &PKeyRef<T>,
    signer: &PKeyRef<Private>,
    start: i64,
    end: i64,
) -> X509 {
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&BigNum::from_u32(17).unwrap().to_asn1_integer().unwrap())
        .unwrap();
    let mut subject = X509NameBuilder::new().unwrap();
    subject
        .append_entry_by_nid(Nid::COMMONNAME, domain)
        .unwrap();
    let subject = subject.build();
    cert.set_subject_name(&subject).unwrap();
    cert.set_issuer_name(&subject).unwrap();
    cert.set_pubkey(public).unwrap();
    let now = chrono::Utc::now().timestamp();
    cert.set_not_before(&Asn1Time::from_unix(now + start).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::from_unix(now + end).unwrap())
        .unwrap();
    let san = SubjectAlternativeName::new()
        .dns(domain)
        .build(&cert.x509v3_context(None, None))
        .unwrap();
    cert.append_extension(san).unwrap();
    cert.sign(signer, MessageDigest::sha256()).unwrap();
    cert.build()
}

pub(in crate::ctl) fn pair(domain: &str, start: i64, end: i64) -> (Vec<u8>, Vec<u8>) {
    let signer = key();
    (
        certificate(domain, &signer, &signer, start, end)
            .to_pem()
            .unwrap(),
        signer.private_key_to_pem_pkcs8().unwrap(),
    )
}

#[test]
fn fqdn_and_certificate_boundaries() -> Result<()> {
    assert_eq!(domain("IMG.Example.Com.")?, "img.example.com");
    for bad in [
        "x",
        "*.bad.example",
        "1.2.3.4",
        "127.1",
        "https://x.test",
        "x.test:443",
        "x.test;break",
        "x..test",
        "-x.test",
        "x-.test",
        "a_b.test",
        "../bad",
        " a.test",
        "x.test\n",
    ] {
        assert!(domain(bad).is_err(), "{bad}");
    }
    let temp = tempfile::tempdir()?;
    let root = root(temp.path());
    let name = "test";
    let host = "img.example.test";
    assert_eq!(inspect_certificate(&root, name, host)?, CertState::Absent);
    let _lock = lock(&root)?;
    assert!(lock(&root).is_err());
    for end in [90 * 86400, RENEW_WINDOW, 3, -7200] {
        let (cert, key) = pair("*.example.test", -86400, end);
        let dir = stage(&root, name, &cert, &key)?.keep();
        switch(
            &root,
            name,
            Some(
                &Path::new("../archive")
                    .join(name)
                    .join(dir.file_name().unwrap()),
            ),
        )?;
        let state = inspect_certificate(&root, name, host)?;
        match state {
            CertState::Valid {
                remaining_secs,
                not_after_unix,
                leaf_der,
            } => {
                assert!(end > RENEW_WINDOW && remaining_secs > RENEW_WINDOW);
                assert!(
                    (chrono::Utc::now().timestamp() + remaining_secs - not_after_unix).abs() < 2
                );
                assert_eq!(leaf_der, X509::from_pem(&cert)?.to_der()?);
            }
            CertState::NeedsRenewal { remaining_secs } => {
                assert!(end <= RENEW_WINDOW && remaining_secs <= end)
            }
            CertState::Absent => panic!("missing generation"),
        }
        assert!(inspect_certificate(&root, name, "nested.a.example.test").is_err());
    }
    let target = live_target(&root, name)?.unwrap();
    let dir = root
        .join("archive")
        .join(name)
        .join(target.file_name().unwrap());
    let (future, key) = pair(host, 7200, 90 * 86400);
    fs::write(dir.join(PEM_FILES[0]), &future)?;
    assert!(inspect_certificate(&root, name, host)
        .unwrap_err()
        .to_string()
        .contains("私钥"));
    fs::write(dir.join(PEM_FILES[1]), key)?;
    assert!(inspect_certificate(&root, name, host)
        .unwrap_err()
        .to_string()
        .contains("尚未生效"));
    fs::write(dir.join(PEM_FILES[0]), b"broken")?;
    assert!(inspect_certificate(&root, name, host).is_err());
    fs::remove_file(dir.join(PEM_FILES[1]))?;
    symlink(temp.path(), dir.join(PEM_FILES[1]))?;
    assert!(inspect_certificate(&root, name, host).is_err());
    fs::remove_file(root.join("live").join(name))?;
    assert!(inspect_certificate(&root, name, host).is_err());
    for target in [
        "../archive/other/cert-a",
        "../archive/test/cert-missing",
        "/tmp",
    ] {
        let link = root.join("live").join(name);
        symlink(target, &link)?;
        assert!(inspect_certificate(&root, name, host).is_err());
        fs::remove_file(link)?;
    }
    Ok(())
}

#[test]
fn secrets_permissions_and_http_challenge_lifetime() -> Result<()> {
    let sys = tempfile::tempdir()?;
    let path = webroot(sys.path()).join(".well-known/acme-challenge/token");
    {
        let _guard = HttpFile::create(sys.path(), "token", "proof")?;
        assert_eq!(fs::read(&path)?, b"proof");
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o644);
        assert_eq!(fs::metadata(path.parent().unwrap())?.mode() & 0o777, 0o755);
        assert!(HttpFile::create(sys.path(), "token", "other").is_err());
        assert!(HttpFile::create(sys.path(), "../test", "other").is_err());
    }
    assert!(!path.exists());
    let root = root(sys.path());
    let _lock = lock(&root)?;
    let (cert, key) = pair("a.test", -86400, 90 * 86400);
    let dir = stage(&root, "test", &cert, &key)?;
    for pem in PEM_FILES {
        let path = dir.path().join(pem);
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        for mode in [0o400, 0o644] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            assert!(inspect_generation(dir.path(), "a.test").is_err());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    let path = dir.path().join("privkey.pem");
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    assert!(inspect_generation(dir.path(), "a.test").is_err());
    Ok(())
}

#[tokio::test]
async fn signed_order_serves_challenge_uses_p256_csr_and_reuses_private_account() -> Result<()> {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, Response},
    };
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use instant_acme::{BodyWrapper, BytesResponse, HttpClient};
    use std::{future::Future, pin::Pin, sync::Mutex};
    #[derive(Clone)]
    struct Ca {
        sys: PathBuf,
        accounts: Arc<Mutex<u32>>,
        cert: Arc<Mutex<Vec<u8>>>,
    }
    impl HttpClient for Ca {
        fn request(
            &self,
            r: Request<BodyWrapper<bytes::Bytes>>,
        ) -> Pin<
            Box<
                dyn Future<Output = std::result::Result<BytesResponse, instant_acme::Error>> + Send,
            >,
        > {
            let ca = self.clone();
            Box::pin(async move {
                let path = r.uri().path().to_owned();
                let url = |path: &str| format!("https://ca.test/{path}");
                let mut response =
                    Response::builder().header("Replay-Nonce", uuid::Uuid::new_v4().to_string());
                let challenge = json!({"type":"http-01","url":url("challenge"),"status":"pending","token":"test-key"});
                let order = |status: &str| json!({"status":status,"authorizations":[url("auth")],"finalize":url("finalize"),"certificate":url("pem")});
                let body = match path.as_str() {
                    "/dir" => json!({"newNonce":url("nonce"),"newAccount":url("account"),"newOrder":url("new")}).to_string(),
                    "/nonce" => String::new(),
                    "/account" => {
                        *ca.accounts.lock().unwrap()+=1;
                        response=response.status(201).header("Location",url("account/1"));
                        "{}".into()
                    }
                    "/new" => {
                        ca.cert.lock().unwrap().clear();
                        response=response.status(201).header("Location",url("order"));
                        order("pending").to_string()
                    }
                    "/auth" => json!({"identifier":{"type":"dns","value":"photos.test"},"status":"pending","challenges":[challenge]}).to_string(),
                    "/challenge" => {
                        let contents = fs::read_to_string(webroot(&ca.sys).join(".well-known/acme-challenge/test-key")).unwrap();
                        assert!(contents.starts_with("test-key."));
                        challenge.to_string()
                    }
                    "/order" => order(if ca.cert.lock().unwrap().is_empty() {"ready"} else {"valid"}).to_string(),
                    "/finalize" => {
                        let bytes = to_bytes(Body::new(r.into_body()),usize::MAX).await.unwrap();
                        let envelope:Value = serde_json::from_slice(&bytes).unwrap();
                        let payload:Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(envelope["payload"].as_str().unwrap()).unwrap()).unwrap();
                        let csr = X509Req::from_der(&URL_SAFE_NO_PAD.decode(payload["csr"].as_str().unwrap()).unwrap()).unwrap();
                        let public = csr.public_key().unwrap();
                        assert!(csr.verify(&public).unwrap());
                        assert_eq!(public.ec_key().unwrap().group().curve_name(),Some(Nid::X9_62_PRIME256V1));
                        assert!(csr.to_text().unwrap().windows(11).any(|s| s == b"photos.test"));
                        *ca.cert.lock().unwrap() = certificate("photos.test",&public,&key(),-60,90*86400).to_pem().unwrap();
                        order("valid").to_string()
                    }
                    "/pem" => String::from_utf8(ca.cert.lock().unwrap().clone()).unwrap(),
                    _ => panic!("unexpected CA request {path}"),
                };
                Ok(BytesResponse::from(
                    response.body(Body::from(body)).unwrap(),
                ))
            })
        }
    }
    let sys = tempfile::tempdir()?;
    let root = root(sys.path());
    let _lock = lock(&root)?;
    let ca = Ca {
        sys: sys.path().into(),
        accounts: Default::default(),
        cert: Default::default(),
    };
    for _ in 0..2 {
        let (chain, key) = order(
            sys.path(),
            "photos.test",
            &mut None,
            Account::builder_with_http(Box::new(ca.clone())),
            "https://ca.test/dir",
        )
        .await?;
        let generation = stage(&root, "test", chain.as_bytes(), &key)?;
        assert!(matches!(
            inspect_generation(generation.path(), "photos.test")?,
            CertState::Valid { .. }
        ));
        assert!(!webroot(sys.path())
            .join(".well-known/acme-challenge/test-key")
            .exists());
    }
    assert_eq!(*ca.accounts.lock().unwrap(), 1);
    assert_eq!(
        fs::metadata(root.join("account.json"))?.mode() & 0o777,
        0o600
    );
    Ok(())
}
