use super::*;
use crate::storage::test_support::*;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};
use suppaftp::tokio_rustls::{rustls::pki_types::PrivatePkcs8KeyDer, TlsAcceptor};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, BufReader},
    net::TcpStream,
    task::JoinSet,
};

trait Wire: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Wire for T {}
type Socket = Box<dyn Wire>;

#[derive(Default)]
struct Files {
    files: Mutex<HashMap<String, Bytes>>,
    dirs: Mutex<HashSet<String>>,
    commands: Mutex<Vec<(String, bool)>>,
    refused: AtomicBool,
    connections: AtomicUsize,
}
fn test_tls() -> TlsAcceptor {
    use openssl::{
        asn1::Asn1Time,
        ec::{EcGroup, EcKey},
        hash::MessageDigest,
        nid::Nid,
        pkey::PKey,
        x509::{X509Name, X509},
    };
    let pkey = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
    )
    .unwrap();
    let mut name = X509Name::builder().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&pkey).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    cert.sign(&pkey, MessageDigest::sha256()).unwrap();
    let conf = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(cert.build().to_der().unwrap())],
        PrivatePkcs8KeyDer::from(pkey.private_key_to_pkcs8().unwrap()).into(),
    )
    .unwrap();
    TlsAcceptor::from(Arc::new(conf))
}
async fn serve_ftp(
    tcp: TcpStream,
    provider: &str,
    tls: TlsAcceptor,
    fs: Arc<Files>,
) -> io::Result<()> {
    let ip = tcp.local_addr()?.ip();
    let mut encrypted = provider == "ftps_implicit";
    let control: Socket = if encrypted {
        Box::new(tls.accept(tcp).await?)
    } else {
        Box::new(tcp)
    };
    let mut control = BufReader::new(control);
    control.write_all(b"220 test FTP\r\n").await?;
    let mut passive = None;
    let mut restart = 0;
    let mut from = String::new();
    let mut private_data = false;
    let mut binary = false;
    loop {
        let mut line = String::new();
        if control.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let (cmd, arg) = line
            .trim_end()
            .split_once(' ')
            .unwrap_or((line.trim_end(), ""));
        fs.commands.lock().await.push((cmd.into(), encrypted));
        let reply = match cmd {
            "AUTH" if provider == "ftps_explicit" && arg == "TLS" => {
                control.write_all(b"234 proceed\r\n").await?;
                control = BufReader::new(Box::new(tls.accept(control.into_inner()).await?));
                encrypted = true;
                continue;
            }
            "PBSZ" if encrypted && arg == "0" => "200 OK".into(),
            "PROT" if encrypted && arg == "P" => {
                private_data = true;
                "200 OK".into()
            }
            "USER" if arg == "user" => "331 password required".into(),
            "PASS" if arg == "pw" => "230 logged in".into(),
            "TYPE" if arg == "I" => {
                binary = true;
                "200 binary".into()
            }
            "MKD" => {
                let mut dirs = fs.dirs.lock().await;
                let parent = arg.rsplit_once('/').unwrap().0;
                if !parent.is_empty() && !dirs.contains(parent) {
                    "550 no parent".into()
                } else if dirs.insert(arg.into()) {
                    "257 directory created".into()
                } else {
                    "550 already exists".into()
                }
            }
            "CWD" if fs.dirs.lock().await.contains(arg) => "250 OK".into(),
            "SIZE" if arg.ends_with("ambiguous") => "550 Could not get file size.".into(),
            "SIZE" if arg.ends_with("denied") => "550 Permission denied".into(),
            "SIZE" => fs
                .files
                .lock()
                .await
                .get(arg)
                .map(|b| format!("213 {}", b.len()))
                .unwrap_or_else(|| "550 File not found".into()),
            "PASV" | "EPSV" => {
                let l = listener_on(ip).await;
                let port = l.local_addr()?.port();
                passive = Some(l);
                if cmd == "EPSV" {
                    format!("229 Entering Extended Passive Mode (|||{port}|)")
                } else {
                    format!(
                        "227 Entering Passive Mode (127,0,0,1,{},{})",
                        port / 256,
                        port % 256
                    )
                }
            }
            "REST" => {
                restart = arg.parse().unwrap();
                "350 restarting".into()
            }
            "STOR" | "RETR" | "NLST" => {
                assert!(binary);
                assert_eq!(private_data, encrypted);
                let (tcp, _) = passive.take().unwrap().accept().await?;
                control.write_all(b"150 transfer starting\r\n").await?;
                let mut data: Socket = if encrypted {
                    Box::new(tls.accept(tcp).await?)
                } else {
                    Box::new(tcp)
                };
                if cmd == "STOR" {
                    assert!(arg.ends_with(".part"));
                    let mut bytes = Vec::new();
                    data.read_to_end(&mut bytes).await?;
                    fs.files.lock().await.insert(arg.into(), Bytes::from(bytes));
                } else if cmd == "NLST" {
                    if fs.files.lock().await.contains_key(arg) {
                        data.write_all(arg.as_bytes()).await?;
                    }
                } else {
                    let bytes = fs.files.lock().await.get(arg).unwrap().slice(restart..);
                    data.write_all(&bytes).await?;
                    restart = 0;
                }
                data.shutdown().await?;
                drop(data);
                if cmd == "STOR" && fs.refused.swap(false, SeqCst) {
                    "552 insufficient space".into()
                } else {
                    "226 completed".into()
                }
            }
            "RNFR" => {
                from = arg.into();
                "350 ready".into()
            }
            "RNTO" => {
                let mut files = fs.files.lock().await;
                let b = files.remove(&from).unwrap();
                files.insert(arg.into(), b);
                "250 renamed".into()
            }
            "DELE" => {
                if fs.files.lock().await.remove(arg).is_some() {
                    "250 deleted".into()
                } else {
                    "550 No such file".into()
                }
            }
            _ => "502 unsupported".into(),
        };
        control.write_all(format!("{reply}\r\n").as_bytes()).await?;
    }
}
#[tokio::test]
async fn passive_binary_transfers_and_both_tls_modes() {
    let tls = test_tls();
    for provider in ["ftp_plain", "ftps_explicit", "ftps_implicit"] {
        let fs = Arc::new(Files::default());
        let host = if provider == "ftps_implicit" {
            "::1"
        } else {
            "127.0.0.1"
        };
        let listen = listener_on(host.parse().unwrap()).await;
        let port = listen.local_addr().unwrap().port();
        let (stop, mut rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn({
            let fs = fs.clone();
            let tls = tls.clone();
            async move {
                let mut peers = JoinSet::new();
                loop {
                    tokio::select! {
                        _=&mut rx=>break,
                        Ok((tcp,_))=listen.accept()=>{
                            fs.connections.fetch_add(1,SeqCst);
                            peers.spawn(serve_ftp(tcp,provider,tls.clone(),fs.clone()));
                        }
                    }
                }
                peers.shutdown().await;
            }
        });
        let mut c = json!({"host":host,"port":port,"username":"user","root_path":"/nas"});
        let cred = json!({"password":"pw"});
        if provider != "ftp_plain" {
            let checked = FtpBackend::new(provider, &c, &cred).unwrap();
            assert!(checked.stat("file").await.is_err());
            assert_eq!(
                fs.connections.load(SeqCst),
                1,
                "a failed handshake opened a second connection"
            );
            assert!(!fs
                .commands
                .lock()
                .await
                .iter()
                .any(|(c, _)| c == "USER" || c == "PASS"));
            c["insecure_skip_verify"] = json!(true);
        }
        let backend = StorageBackend::Ftp(
            FtpBackend::new(provider, &c, &cred).unwrap(),
            permit().await,
        );
        assert!(backend.stat("ambiguous", None).await.unwrap().is_none());
        fs.files
            .lock()
            .await
            .insert("/nas/ambiguous".into(), Bytes::new());
        assert!(backend.stat("ambiguous", None).await.is_err());
        backend.delete("ambiguous", None).await.unwrap();
        let key = "2026/12/video.mp4";
        backend
            .put_new(key, &memory(b"0123456789"), "video/mp4")
            .await
            .unwrap();
        assert_eq!(backend.stat(key, None).await.unwrap().unwrap().size, 10);
        assert!(backend.stat("denied", None).await.is_err());
        assert!(matches!(
            backend.put_new(key, &memory(b"other"), "video/mp4").await,
            Err(StorageError::Conflict)
        ));
        let r = ByteRange {
            start: 4,
            end_inclusive: 6,
        };
        assert_eq!(
            read(backend.get_stream(key, None, Some(r)).await.unwrap()).await,
            b"456"
        );
        assert_eq!(
            backend.get_bounded(key, None, 10).await.unwrap(),
            b"0123456789"
        );
        fs.refused.store(true, SeqCst);
        assert!(matches!(
            backend
                .put_new("bad", &memory(b"rejected"), "text/plain")
                .await,
            Err(StorageError::QuotaExceeded)
        ));
        assert_eq!(fs.files.lock().await.len(), 1);
        let one = memory(b"first");
        let two = memory(b"second");
        let (a, b) = tokio::join!(
            backend.put_new("race", &one, "text/plain"),
            backend.put_new("race", &two, "text/plain")
        );
        assert!(matches!(
            (&a, &b),
            (Ok(_), Err(StorageError::Conflict)) | (Err(StorageError::Conflict), Ok(_))
        ));
        assert_eq!(
            backend.get_bounded("race", None, 6).await.unwrap(),
            if a.is_ok() {
                b"first".as_slice()
            } else {
                b"second".as_slice()
            }
        );
        backend.delete("race", None).await.unwrap();
        let stats = backend.probe().await.unwrap();
        assert_eq!((stats.available_bytes, stats.total_bytes), (None, None));
        let partial = part_path("/nas/2026/12/video.mp4", key);
        fs.files
            .lock()
            .await
            .insert(partial, Bytes::from_static(b"old"));
        backend.delete(key, None).await.unwrap();
        backend.delete(key, None).await.unwrap();
        assert!(backend.stat(key, None).await.unwrap().is_none());
        assert!(fs.files.lock().await.is_empty());
        let cmds = fs.commands.lock().await;
        for expect in [
            "USER",
            "PASS",
            "TYPE",
            if host == "::1" { "EPSV" } else { "PASV" },
            "STOR",
            "SIZE",
            "REST",
            "RETR",
            "RNFR",
            "RNTO",
            "DELE",
        ] {
            assert!(
                cmds.contains(&(expect.into(), provider != "ftp_plain")),
                "{expect} on {provider}"
            );
        }
        drop(cmds);
        stop.send(()).unwrap();
        server.await.unwrap();
    }
}
