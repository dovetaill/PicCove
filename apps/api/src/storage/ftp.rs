use super::*;
use suppaftp::{
    tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream},
    tokio_rustls::{
        rustls::{
            self,
            client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
            pki_types::{CertificateDer, ServerName, UnixTime},
        },
        TlsConnector,
    },
    types::FileType,
    FtpError, Mode, Status,
};
use tokio::io::AsyncWriteExt;

pub(super) fn default_port(provider: &str) -> Result<u16, StorageError> {
    match provider {
        "ftp_plain" | "ftps_explicit" => Ok(21),
        "ftps_implicit" => Ok(990),
        _ => Err(StorageError::BadConfig("FTP provider 无效".into())),
    }
}

// Only used when the instance explicitly opts out of certificate trust verification.
// The TLS handshake must still prove possession of the certificate's private key.
#[derive(Debug)]
struct SkipTrust(rustls::crypto::WebPkiSupportedAlgorithms);
impl ServerCertVerifier for SkipTrust {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(msg, cert, sig, &self.0)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(msg, cert, sig, &self.0)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.supported_schemes()
    }
}

pub struct FtpBackend {
    endpoint: RemoteEndpoint,
    password: String,
    provider: String,
    skip_verify: bool,
}
fn ftp_error(error: FtpError) -> StorageError {
    if let FtpError::UnexpectedResponse(r) = &error {
        return match r.status {
            Status::InvalidCredentials | Status::NotLoggedIn => StorageError::AuthExpired,
            Status::RequestedActionNotTaken | Status::ExceededStorage => {
                StorageError::QuotaExceeded
            }
            // 550 is also used for access denial. Only treat a missing object as absent.
            Status::FileUnavailable
                if {
                    let msg = String::from_utf8_lossy(&r.body).to_ascii_lowercase();
                    [
                        "not found",
                        "no such",
                        "does not exist",
                        "missing",
                        "cannot find",
                    ]
                    .iter()
                    .any(|s| msg.contains(s))
                } =>
            {
                StorageError::NotFound
            }
            status => remote_error(format!("FTP 请求失败 ({})", status as u32)),
        };
    }
    remote_error(error)
}
// 550 conflates missing paths with access and SIZE failures. Servers such as vsftpd
// send a generic 550, but an exact-name NLST completes with an empty data stream for absence.
async fn confirm_absent(
    ftp: &mut AsyncRustlsFtpStream,
    path: &str,
    error: FtpError,
) -> Result<(), StorageError> {
    let ambiguous = matches!(&error, FtpError::UnexpectedResponse(r) if r.status == Status::FileUnavailable && {
        let text = String::from_utf8_lossy(&r.body).to_ascii_lowercase();
        !["denied", "permission", "not allowed"].iter().any(|s| text.contains(s))
    });
    let original = ftp_error(error);
    if matches!(original, StorageError::NotFound) {
        return Ok(());
    }
    if !ambiguous {
        return Err(original);
    }
    let (_, mut data) = ftp
        .custom_data_command(
            format!("NLST {path}"),
            &[Status::AlreadyOpen, Status::AboutToSend],
        )
        .await
        .map_err(ftp_error)?;
    let bytes = tokio::io::copy(&mut data, &mut tokio::io::sink()).await?;
    data.finish().await.map_err(ftp_error)?;
    if bytes == 0 {
        Ok(())
    } else {
        Err(original)
    }
}
async fn stat_path(
    ftp: &mut AsyncRustlsFtpStream,
    path: &str,
) -> Result<Option<ObjectStat>, StorageError> {
    match ftp.size(path).await {
        Ok(size) => Ok(Some(ObjectStat {
            size: size as u64,
            version: None,
        })),
        Err(e) => confirm_absent(ftp, path, e).await.map(|()| None),
    }
}
async fn remove(ftp: &mut AsyncRustlsFtpStream, path: &str) -> Result<(), StorageError> {
    match ftp.rm(path).await {
        Ok(()) => Ok(()),
        Err(e) => confirm_absent(ftp, path, e).await,
    }
}
impl FtpBackend {
    pub(super) fn new(
        provider: &str,
        config: &Value,
        credentials: &Value,
    ) -> Result<Self, StorageError> {
        Ok(Self {
            endpoint: RemoteEndpoint::new(config, default_port(provider)?)?,
            password: required(credentials, "password")?.to_owned(),
            provider: provider.into(),
            skip_verify: config_or(config, "insecure_skip_verify", false)?,
        })
    }
    fn tls(&self) -> Result<AsyncRustlsConnector, StorageError> {
        let crypto = rustls::crypto::ring::default_provider();
        let algs = crypto.signature_verification_algorithms;
        let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(crypto))
            .with_safe_default_protocol_versions()
            .map_err(remote_error)?
            .with_root_certificates(rustls::RootCertStore::from_iter(
                webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
            ))
            .with_no_client_auth();
        if self.skip_verify {
            config
                .dangerous()
                .set_certificate_verifier(Arc::new(SkipTrust(algs)));
        }
        Ok(TlsConnector::from(Arc::new(config)).into())
    }
    async fn connect(&self) -> Result<AsyncRustlsFtpStream, StorageError> {
        let ep = &self.endpoint;
        let addr = (ep.host.as_str(), ep.port);
        tokio::time::timeout(CONNECT_TIMEOUT, async {
            let mut ftp = match self.provider.as_str() {
                "ftp_plain" => AsyncRustlsFtpStream::connect(addr).await,
                "ftps_explicit" => {
                    AsyncRustlsFtpStream::connect(addr)
                        .await
                        .map_err(ftp_error)?
                        .into_secure(self.tls()?, &ep.host)
                        .await
                }
                "ftps_implicit" => {
                    AsyncRustlsFtpStream::connect_secure_implicit(addr, self.tls()?, &ep.host).await
                }
                _ => unreachable!("validated FTP provider"),
            }
            .map_err(ftp_error)?;
            ftp.login(&ep.username, &self.password)
                .await
                .map_err(ftp_error)?;
            if self.provider == "ftps_implicit" {
                // into_secure negotiates these for explicit TLS. Implicit TLS only wraps the socket.
                for cmd in ["PBSZ 0", "PROT P"] {
                    ftp.custom_command(cmd, &[Status::CommandOk])
                        .await
                        .map_err(ftp_error)?;
                }
            }
            ftp.transfer_type(FileType::Binary)
                .await
                .map_err(ftp_error)?;
            let addr = ftp.get_ref().await.peer_addr()?;
            ftp.set_mode(if addr.is_ipv6() {
                Mode::ExtendedPassive
            } else {
                Mode::Passive
            });
            ftp.set_passive_nat_workaround(true);
            Ok(ftp)
        })
        .await
        .map_err(remote_error)?
    }
    pub(super) async fn put_new(
        &self,
        key: &str,
        source: &PayloadSource,
    ) -> Result<StoredObject, StorageError> {
        let path = join_remote_path(&self.endpoint.root, key)?;
        let part = part_path(&path, key);
        let mut ftp = self.connect().await?;
        for dir in parents(&path) {
            if let Err(e) = ftp.mkdir(dir).await {
                if !matches!(&e, FtpError::UnexpectedResponse(_)) {
                    return Err(ftp_error(e));
                }
                // MKD has no distinct "already exists" response. Verify it is a directory.
                ftp.cwd(dir).await.map_err(ftp_error)?;
            }
        }
        if stat_path(&mut ftp, &path).await?.is_some() {
            return Err(StorageError::Conflict);
        }
        let mut data = ftp.put_with_stream(&part).await.map_err(ftp_error)?;
        let result = async {
            let write = source.write_to(&mut data).await;
            let finish = data.finish().await.map_err(ftp_error);
            write.and(finish)?;
            if stat_path(&mut ftp, &path).await?.is_some() {
                return Err(StorageError::Conflict);
            }
            ftp.rename(&part, &path).await.map_err(ftp_error)?;
            Ok(StoredObject { remote_id: None })
        }
        .await;
        if result.is_err() {
            if let Err(e) = remove(&mut ftp, &part).await {
                tracing::warn!(error=?e, "FTP partial upload cleanup failed");
            }
        }
        result
    }
    pub(super) async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
        max: Option<u64>,
    ) -> Result<ObjectStream, StorageError> {
        let path = join_remote_path(&self.endpoint.root, key)?;
        let mut ftp = self.connect().await?;
        let total = stat_path(&mut ftp, &path)
            .await?
            .ok_or(StorageError::NotFound)?
            .size;
        check_read_limit(total, max)?;
        if let Some(r) = range {
            ftp.resume_transfer(r.start as usize)
                .await
                .map_err(ftp_error)?;
        }
        let data = ftp.retr_as_stream(&path).await.map_err(ftp_error)?;
        reader_stream(data, total, range, 0, move |mut data| async move {
            let _control = ftp;
            if range.is_some_and(|r| r.end_inclusive < total - 1) {
                // A bounded RETR can terminate mid-file. Discard this dedicated control connection.
                data.shutdown().await
            } else {
                data.finish()
                    .await
                    .map_err(|e| io::Error::other(crypto::redact_secrets(&e.to_string())))
            }
        })
    }
    pub(super) async fn stat(&self, key: &str) -> Result<Option<ObjectStat>, StorageError> {
        let path = join_remote_path(&self.endpoint.root, key)?;
        stat_path(&mut self.connect().await?, &path).await
    }
    pub(super) async fn delete(&self, key: &str) -> Result<(), StorageError> {
        let path = join_remote_path(&self.endpoint.root, key)?;
        let mut ftp = self.connect().await?;
        remove(&mut ftp, &path).await?;
        remove(&mut ftp, &part_path(&path, key)).await
    }
}

#[cfg(test)]
#[path = "tests/ftp.rs"]
mod tests;
