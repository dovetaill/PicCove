use super::*;
use russh::{
    client,
    keys::{
        self, ssh_key::Fingerprint, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey,
        PublicKeyOrCertificate,
    },
};
use russh_sftp::{
    client::{error::Error as SftpError, SftpSession},
    protocol::{OpenFlags, StatusCode as SftpStatus},
};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::sync::oneshot;

enum HostKeyCheck {
    Pinned(Fingerprint),
    Fetch(Option<oneshot::Sender<PublicKey>>),
}
impl client::Handler for HostKeyCheck {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = presented.public_key();
        match self {
            Self::Pinned(expected) => Ok(key.fingerprint(HashAlg::Sha256) == *expected),
            Self::Fetch(sender) => {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(key);
                }
                // End this unauthenticated handshake at the key exchange.
                Ok(false)
            }
        }
    }
}

#[derive(Deserialize)]
pub struct HostKeyInput {
    host: String,
    port: u16,
}
#[derive(Serialize)]
pub struct HostKeyInfo {
    algorithm: String,
    public_key: String,
    fingerprint: String,
}
async fn fetch_host_key(host: &str, port: u16) -> Result<HostKeyInfo, StorageError> {
    if host.trim().is_empty() || port == 0 {
        return Err(StorageError::BadConfig("SSH 主机或端口无效".into()));
    }
    let (tx, rx) = oneshot::channel();
    let config = client::Config {
        inactivity_timeout: Some(CONNECT_TIMEOUT),
        ..Default::default()
    };
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        match client::connect(
            Arc::new(config),
            (host, port),
            HostKeyCheck::Fetch(Some(tx)),
        )
        .await
        {
            Err(russh::Error::UnknownKey) => (),
            Err(e) => return Err(remote_error(e)),
            Ok(_) => return Err(StorageError::Unavailable("SSH 指纹预取握手状态异常".into())),
        }
        let key = rx.await.map_err(remote_error)?;
        Ok(HostKeyInfo {
            algorithm: key.algorithm().to_string(),
            public_key: key.to_openssh().map_err(remote_error)?,
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        })
    })
    .await
    .map_err(remote_error)?
}
pub async fn sftp_host_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<HostKeyInput>,
) -> ApiResult<Json<HostKeyInfo>> {
    administrator(&headers, &state).await?;
    Ok(Json(fetch_host_key(&input.host, input.port).await?))
}

enum Auth {
    Password(String),
    Key(Arc<PrivateKey>),
}
pub struct SftpBackend {
    endpoint: RemoteEndpoint,
    pin: Fingerprint,
    auth: Auth,
}

fn sftp_error(e: SftpError) -> StorageError {
    match &e {
        SftpError::Status(s) if s.status_code == SftpStatus::NoSuchFile => StorageError::NotFound,
        SftpError::Status(s) if s.status_code == SftpStatus::PermissionDenied => {
            StorageError::BadConfig("SFTP 访问被拒绝".into())
        }
        _ => remote_error(e),
    }
}
async fn ensure_absent(fs: &SftpSession, path: &str) -> Result<(), StorageError> {
    match fs.symlink_metadata(path).await.map_err(sftp_error) {
        Ok(_) => Err(StorageError::Conflict),
        Err(StorageError::NotFound) => Ok(()),
        Err(e) => Err(e),
    }
}
async fn stat_path(fs: &SftpSession, path: &str) -> Result<Option<ObjectStat>, StorageError> {
    match fs.metadata(path).await.map_err(sftp_error) {
        Ok(m) => Ok(Some(ObjectStat {
            size: m.size.ok_or_else(|| remote_error("SFTP 未返回文件长度"))?,
            version: m.mtime.map(|t| t.to_string()),
        })),
        Err(StorageError::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}
async fn remove(fs: &SftpSession, path: &str) -> Result<(), StorageError> {
    match fs.remove_file(path).await.map_err(sftp_error) {
        Ok(()) | Err(StorageError::NotFound) => Ok(()),
        Err(e) => Err(e),
    }
}
impl SftpBackend {
    pub(super) fn new(config: &Value, credentials: &Value) -> Result<Self, StorageError> {
        let endpoint = RemoteEndpoint::new(config, 22)?;
        let key = required(config, "host_key")?.trim();
        let invalid =
            |_| StorageError::BadConfig("host_key 须为 OpenSSH 主机公钥或 SHA256 指纹".into());
        let pin = if key.starts_with("SHA256:") {
            key.parse::<Fingerprint>().map_err(invalid)?
        } else {
            PublicKey::from_openssh(key)
                .map_err(invalid)?
                .fingerprint(HashAlg::Sha256)
        };
        let auth = if let Some(pem) = credentials["private_key"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            Auth::Key(Arc::new(
                keys::decode_secret_key(pem, credentials["passphrase"].as_str())
                    .map_err(|_| StorageError::BadConfig("SFTP 私钥或解密口令无效".into()))?,
            ))
        } else {
            Auth::Password(required(credentials, "password")?.to_owned())
        };
        Ok(Self {
            endpoint,
            pin,
            auth,
        })
    }
    async fn connect(&self) -> Result<(client::Handle<HostKeyCheck>, SftpSession), StorageError> {
        tokio::time::timeout(CONNECT_TIMEOUT, async {
            let ep = &self.endpoint;
            let mut ssh = client::connect(
                Arc::new(client::Config::default()),
                (ep.host.as_str(), ep.port),
                HostKeyCheck::Pinned(self.pin),
            )
            .await
            .map_err(|e| match e {
                russh::Error::UnknownKey => {
                    StorageError::BadConfig("SFTP 服务器主机密钥不匹配，已阻断连接".into())
                }
                e => remote_error(e),
            })?;
            let auth = match &self.auth {
                Auth::Password(p) => ssh.authenticate_password(&ep.username, p).await,
                Auth::Key(k) => {
                    let hash = if k.algorithm().is_rsa() {
                        ssh.best_supported_rsa_hash()
                            .await
                            .map_err(remote_error)?
                            .flatten()
                    } else {
                        None
                    };
                    ssh.authenticate_publickey(
                        &ep.username,
                        PrivateKeyWithHashAlg::new(k.clone(), hash),
                    )
                    .await
                }
            }
            .map_err(remote_error)?;
            if !auth.success() {
                return Err(StorageError::AuthExpired);
            }
            let channel = ssh.channel_open_session().await.map_err(remote_error)?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(remote_error)?;
            let fs = SftpSession::new(channel.into_stream())
                .await
                .map_err(sftp_error)?;
            Ok((ssh, fs))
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
        let (_ssh, fs) = self.connect().await?;
        for dir in parents(&path) {
            if let Err(e) = fs.create_dir(dir).await {
                if !fs.metadata(dir).await.is_ok_and(|m| m.is_dir()) {
                    return Err(sftp_error(e));
                }
            }
        }
        ensure_absent(&fs, &path).await?;
        // Reclaim this object's interrupted staging name without following links to other files.
        remove(&fs, &part).await?;
        let mut file = fs
            .open_with_flags(
                part.as_str(),
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            )
            .await
            .map_err(sftp_error)?;
        let result = async {
            source.write_to(&mut file).await?;
            file.shutdown().await?;
            ensure_absent(&fs, &path).await?;
            match fs.posix_rename(part.as_str(), path.as_str()).await {
                Ok(true) => (),
                Ok(false) => fs
                    .rename(part.as_str(), path.as_str())
                    .await
                    .map_err(sftp_error)?,
                Err(SftpError::Status(s)) if s.status_code == SftpStatus::OpUnsupported => fs
                    .rename(part.as_str(), path.as_str())
                    .await
                    .map_err(sftp_error)?,
                Err(e) => return Err(sftp_error(e)),
            }
            Ok(StoredObject { remote_id: None })
        }
        .await;
        if result.is_err() {
            drop(file);
            if let Err(e) = remove(&fs, &part).await {
                tracing::warn!(error=?e, "SFTP partial upload cleanup failed");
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
        let (ssh, fs) = self.connect().await?;
        let mut file = fs.open(path.as_str()).await.map_err(sftp_error)?;
        let total = file
            .metadata()
            .await
            .map_err(sftp_error)?
            .size
            .ok_or_else(|| remote_error("SFTP 未返回文件长度"))?;
        check_read_limit(total, max)?;
        if let Some(r) = range {
            file.seek(SeekFrom::Start(r.start)).await?;
        }
        reader_stream(file, total, range, 0, move |mut file| async move {
            let _session = (ssh, fs);
            file.shutdown().await
        })
    }
    pub(super) async fn stat(&self, key: &str) -> Result<Option<ObjectStat>, StorageError> {
        let path = join_remote_path(&self.endpoint.root, key)?;
        let (_ssh, fs) = self.connect().await?;
        stat_path(&fs, &path).await
    }
    pub(super) async fn delete(&self, key: &str) -> Result<(), StorageError> {
        let path = join_remote_path(&self.endpoint.root, key)?;
        let (_ssh, fs) = self.connect().await?;
        remove(&fs, &path).await?;
        remove(&fs, &part_path(&path, key)).await
    }
    pub(super) async fn capacity(&self) -> Result<ProbeStats, StorageError> {
        let (_ssh, fs) = self.connect().await?;
        let info = match fs.fs_info(self.endpoint.root.as_str()).await {
            Ok(info) => info,
            Err(SftpError::Status(s)) if s.status_code == SftpStatus::OpUnsupported => None,
            Err(e) => return Err(sftp_error(e)),
        };
        let bytes = |n: u64, size: u64| {
            n.checked_mul(size)
                .ok_or_else(|| remote_error("SFTP 容量数值溢出"))
        };
        Ok(ProbeStats {
            available_bytes: info
                .as_ref()
                .map(|s| bytes(s.blocks_avail, s.fragment_size))
                .transpose()?,
            total_bytes: info.map(|s| bytes(s.blocks, s.fragment_size)).transpose()?,
        })
    }
}

#[cfg(test)]
#[path = "tests/sftp.rs"]
mod tests;
