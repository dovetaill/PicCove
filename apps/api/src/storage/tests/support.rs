use super::*;
use suppaftp::tokio_rustls::{self, rustls, TlsAcceptor};
use tokio::net::{TcpListener, TcpStream};

pub(super) async fn listener() -> TcpListener {
    listener_on(IpAddr::from([127, 0, 0, 1])).await
}
pub(super) async fn listener_on(ip: IpAddr) -> TcpListener {
    let socket = TcpListener::bind((ip, 0)).await.unwrap();
    eprintln!(
        "PicCove protocol test listener {}",
        socket.local_addr().unwrap()
    );
    socket
}

pub(super) struct TlsListener(TcpListener, TlsAcceptor);
impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<TcpStream>;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, SocketAddr) {
        loop {
            let (stream, addr) = self.0.accept().await.unwrap();
            match self.1.accept(stream).await {
                Ok(tls) => return (tls, addr),
                Err(error) => eprintln!("Test TLS handshake from {addr} rejected: {error}"),
            }
        }
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

pub(super) fn tls(tcp: TcpListener) -> (TlsListener, reqwest::Certificate) {
    use openssl::{
        asn1::{Asn1Integer, Asn1Time},
        bn::BigNum,
        ec::{EcGroup, EcKey},
        hash::MessageDigest,
        nid::Nid,
        pkey::PKey,
        x509::{extension::SubjectAlternativeName, X509Name, X509},
    };
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
    )
    .unwrap();
    let mut name = X509Name::builder().unwrap();
    name.append_entry_by_text("CN", "PicCove test CDN").unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&Asn1Integer::from_bn(&BigNum::from_u32(1).unwrap()).unwrap())
        .unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    let san = SubjectAlternativeName::new()
        .ip("127.0.0.1")
        .build(&cert.x509v3_context(None, None))
        .unwrap();
    cert.append_extension(san).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    let der = cert.build().to_der().unwrap();
    let trust = reqwest::Certificate::from_der(&der).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![der.into()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(key.private_key_to_pkcs8().unwrap()).into(),
    )
    .unwrap();
    (TlsListener(tcp, TlsAcceptor::from(Arc::new(config))), trust)
}

pub(super) struct TestServer {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}
impl TestServer {
    pub(super) fn start(
        listener: impl axum::serve::Listener<Addr = SocketAddr>,
        app: Router,
    ) -> Self {
        let (stop, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, app.into_make_service())
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await
                .unwrap();
        });
        Self { stop, task }
    }
    pub(super) async fn stop(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
    }
}
pub(super) async fn permit() -> RemoteAccess {
    RemoteAccess {
        location: Uuid::new_v4(),
        permit: Arc::new(Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap()),
        writers: Default::default(),
    }
}
pub(super) fn memory(bytes: &'static [u8]) -> PayloadSource {
    PayloadSource::Memory {
        sha256: hash(bytes),
        bytes: Bytes::from_static(bytes),
    }
}
pub(super) async fn read(stream: ObjectStream) -> Vec<u8> {
    let len = stream.content_length as usize;
    let mut body = stream.body.into_data_stream();
    let mut bytes = Vec::new();
    while let Some(b) = body.next().await {
        let b = b.unwrap();
        assert!(b.len() <= TRANSFER_CHUNK);
        bytes.extend_from_slice(&b);
    }
    assert_eq!(bytes.len(), len);
    bytes
}

#[test]
fn remote_paths_validate_key_segments_before_normalization() {
    for key in [
        "",
        "/x",
        "x/",
        "x//y",
        ".",
        "x/../y",
        "./x",
        "x\\y",
        "x\r\nQUIT",
        "x\0",
    ] {
        assert!(join_remote_path("/root", key).is_err(), "{key:?}");
    }
    assert!(join_remote_path("/root/../etc", "x").is_err());
    assert_eq!(
        join_remote_path("a//./b/", "年/space %?#").unwrap(),
        "/a/b/年/space %?#"
    );
}

#[tokio::test]
async fn configured_drivers_validate_secrets_and_reopen_encrypted_locations() {
    let state = crate::tests::test_state();
    let sftp = json!({"host":"localhost","username":"u","host_key":"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"});
    let ftp = json!({"host":"localhost","username":"u"});
    let dav = json!({"base_url":"https://example.test/dav","username":"u"});
    let credentials = json!({"password":"pw"});
    let s3 = json!({"endpoint":"https://s3.example","region":"us-east-1","bucket":"piccove"});
    let keys = json!({"access_key_id":"key","secret_access_key":"secret"});
    for (kind, config, keys) in [
        (StorageKind::Sftp, &sftp, &credentials),
        (StorageKind::Webdav, &dav, &credentials),
        (StorageKind::Ftp, &ftp, &credentials),
        (StorageKind::Openlist, &dav, &credentials),
        (StorageKind::S3, &s3, &keys),
    ] {
        let provider = kind.provider();
        validate_driver(&state.storage, kind, provider, config, Some(keys)).unwrap();
        assert!(validate_driver(&state.storage, kind, provider, config, None).is_err());
        let id = Uuid::new_v4();
        let mut location = StorageLocation {
            id,
            kind,
            path: None,
            identity: remote_identity(kind, provider, config).unwrap(),
            provider: provider.into(),
            config: config.clone(),
            credentials_cipher: Some(state.master_key.encrypt(id, kind, keys).unwrap()),
            enabled: true,
            max_bytes: None,
            allow_user_select: false,
            health_status: "auth_expired".into(),
            delivery_mode: "proxy".into(),
            public_base_url: None,
        };
        let driver = location.backend(&state).await.unwrap();
        assert!(matches!(
            (kind, driver),
            (StorageKind::Ftp, StorageBackend::Ftp(..))
                | (StorageKind::Sftp, StorageBackend::Sftp(..))
                | (StorageKind::Webdav, StorageBackend::Webdav(..))
                | (StorageKind::Openlist, StorageBackend::Openlist(..))
                | (StorageKind::S3, StorageBackend::S3(..))
        ));
        location.id = Uuid::new_v4();
        assert!(location.backend(&state).await.is_err());
    }
    for pin in ["", "SHA256:wrong", "ssh-ed25519 garbage"] {
        let mut config = sftp.clone();
        config["host_key"] = json!(pin);
        assert!(validate_driver(
            &state.storage,
            StorageKind::Sftp,
            "openssh_sftp",
            &config,
            Some(&credentials)
        )
        .is_err());
    }
    assert!(validate_driver(
        &state.storage,
        StorageKind::Ftp,
        "ftps",
        &ftp,
        Some(&credentials)
    )
    .is_err());
    for secret in ["bearer_token", "private_key", "passphrase", "password"] {
        assert!(validate_config(&json!({secret:"test"})).is_err());
    }
}

#[tokio::test]
async fn host_key_http_endpoint_requires_an_authenticated_session() {
    use axum::{handler::Handler, routing::any_service};
    let mut state = crate::tests::test_state();
    state.origin = "https://photos.example".into();
    let api = any_service(crate::router(Arc::new(state)));
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/storage-locations/sftp-host-key")
        .header(header::ORIGIN, "https://photos.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"host":"127.0.0.1","port":22}"#))
        .unwrap();
    assert_eq!(
        api.call(request, ()).await.status(),
        StatusCode::UNAUTHORIZED
    );
}
