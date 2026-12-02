use super::*;
use crate::storage::test_support::*;
use russh::{keys::ssh_key::private::Ed25519Keypair, server, Channel, ChannelId};
use russh_sftp::{extensions, protocol as p};
use std::{
    fs,
    os::unix::fs::FileExt,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst},
};
use tokio::task::JoinSet;

struct Disk {
    root: tempfile::TempDir,
    extensions: AtomicBool,
    auths: AtomicUsize,
    first_read: AtomicU64,
    posix_renames: AtomicUsize,
    regular_renames: AtomicUsize,
}
impl Disk {
    fn path(&self, name: &[u8]) -> Result<PathBuf, SftpStatus> {
        let name = std::str::from_utf8(name).map_err(|_| SftpStatus::BadMessage)?;
        let relative = FsPath::new(name)
            .strip_prefix("/")
            .map_err(|_| SftpStatus::PermissionDenied)?;
        if relative
            .components()
            .any(|p| !matches!(p, std::path::Component::Normal(_)))
        {
            return Err(SftpStatus::PermissionDenied);
        }
        Ok(self.root.path().join(relative))
    }
}
fn key(seed: u8) -> PrivateKey {
    Ed25519Keypair::from_seed(&[seed; 32]).into()
}
struct Ssh {
    disk: Arc<Disk>,
    channel: Option<Channel<server::Msg>>,
}
impl server::Handler for Ssh {
    type Error = russh::Error;
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        self.disk.auths.fetch_add(1, SeqCst);
        Ok(if (user, password) == ("storage", "password") {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }
    async fn auth_publickey(
        &mut self,
        user: &str,
        offered: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        self.disk.auths.fetch_add(1, SeqCst);
        Ok(
            if user == "storage" && offered.public_key == key(2).public_key() {
                server::Auth::Accept
            } else {
                server::Auth::reject()
            },
        )
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }
    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(name, "sftp");
        session.channel_success(id)?;
        russh_sftp::server::run(
            self.channel.take().unwrap().into_stream(),
            Files(self.disk.clone()),
        )
        .await;
        Ok(())
    }
}
struct Files(Arc<Disk>);
fn ok(id: u32) -> p::Status {
    p::Status {
        id,
        status_code: SftpStatus::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}
fn code(e: io::Error) -> SftpStatus {
    if e.kind() == io::ErrorKind::NotFound {
        SftpStatus::NoSuchFile
    } else {
        SftpStatus::Failure
    }
}
impl russh_sftp::server::Handler for Files {
    type Error = SftpStatus;
    fn unimplemented(&self) -> Self::Error {
        SftpStatus::OpUnsupported
    }
    async fn init(
        &mut self,
        _: u32,
        _: HashMap<String, String>,
    ) -> Result<p::Version, Self::Error> {
        let mut v = p::Version::new();
        if self.0.extensions.load(SeqCst) {
            v.extensions
                .insert(extensions::POSIX_RENAME.into(), "1".into());
            v.extensions.insert(extensions::STATVFS.into(), "2".into());
        }
        Ok(v)
    }
    async fn mkdir(
        &mut self,
        id: u32,
        path: p::SftpString,
        _: p::FileAttributes,
    ) -> Result<p::Status, Self::Error> {
        fs::create_dir(self.0.path(path.as_bytes())?).map_err(code)?;
        Ok(ok(id))
    }
    async fn open(
        &mut self,
        id: u32,
        path: p::SftpString,
        flags: OpenFlags,
        _: p::FileAttributes,
    ) -> Result<p::Handle, Self::Error> {
        fs::OpenOptions::new()
            .read(flags.contains(OpenFlags::READ))
            .write(flags.contains(OpenFlags::WRITE))
            .truncate(flags.contains(OpenFlags::TRUNCATE))
            .create(flags.contains(OpenFlags::CREATE))
            .create_new(flags.contains(OpenFlags::EXCLUDE))
            .open(self.0.path(path.as_bytes())?)
            .map_err(code)?;
        Ok(p::Handle {
            id,
            handle: path.into(),
        })
    }
    async fn close(&mut self, id: u32, _: p::SftpHandle) -> Result<p::Status, Self::Error> {
        Ok(ok(id))
    }
    async fn stat(&mut self, id: u32, path: p::SftpString) -> Result<p::Attrs, Self::Error> {
        let m = fs::metadata(self.0.path(path.as_bytes())?).map_err(code)?;
        Ok(p::Attrs {
            id,
            attrs: (&m).into(),
        })
    }
    async fn lstat(&mut self, id: u32, path: p::SftpString) -> Result<p::Attrs, Self::Error> {
        let m = fs::symlink_metadata(self.0.path(path.as_bytes())?).map_err(code)?;
        Ok(p::Attrs {
            id,
            attrs: (&m).into(),
        })
    }
    async fn fstat(&mut self, id: u32, h: p::SftpHandle) -> Result<p::Attrs, Self::Error> {
        self.stat(id, std::str::from_utf8(h.as_bytes()).unwrap().into())
            .await
    }
    async fn write(
        &mut self,
        id: u32,
        h: p::SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<p::Status, Self::Error> {
        assert!(data.len() <= TRANSFER_CHUNK);
        let f = fs::OpenOptions::new()
            .write(true)
            .open(self.0.path(h.as_bytes())?)
            .map_err(code)?;
        f.write_all_at(&data, offset).map_err(code)?;
        Ok(ok(id))
    }
    async fn read(
        &mut self,
        id: u32,
        h: p::SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<p::Data, Self::Error> {
        self.0.first_read.fetch_min(offset, SeqCst);
        assert!(len as usize <= TRANSFER_CHUNK);
        let mut data = vec![0; len as usize];
        let n = fs::File::open(self.0.path(h.as_bytes())?)
            .map_err(code)?
            .read_at(&mut data, offset)
            .map_err(code)?;
        if n == 0 {
            return Err(SftpStatus::Eof);
        }
        data.truncate(n);
        Ok(p::Data { id, data })
    }
    async fn rename(
        &mut self,
        id: u32,
        from: p::SftpString,
        to: p::SftpString,
    ) -> Result<p::Status, Self::Error> {
        self.0.regular_renames.fetch_add(1, SeqCst);
        fs::rename(self.0.path(from.as_bytes())?, self.0.path(to.as_bytes())?).map_err(code)?;
        Ok(ok(id))
    }
    async fn remove(&mut self, id: u32, path: p::SftpString) -> Result<p::Status, Self::Error> {
        fs::remove_file(self.0.path(path.as_bytes())?).map_err(code)?;
        Ok(ok(id))
    }
    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<p::Packet, Self::Error> {
        match request.as_str() {
            extensions::POSIX_RENAME => {
                let paths: extensions::PosixRenameExtension =
                    russh_sftp::de::from_bytes(&mut Bytes::from(data)).unwrap();
                self.0.posix_renames.fetch_add(1, SeqCst);
                fs::rename(
                    self.0.path(paths.oldpath.as_bytes())?,
                    self.0.path(paths.newpath.as_bytes())?,
                )
                .map_err(code)?;
                Ok(ok(id).into())
            }
            extensions::STATVFS => {
                // OpenSSH's eleven unsigned 64-bit fields, in network byte order.
                let data = [4096u64, 1024, 100, 50, 42, 30, 10, 8, 1, 0, 255]
                    .into_iter()
                    .flat_map(u64::to_be_bytes)
                    .collect();
                Ok(p::ExtendedReply { id, data }.into())
            }
            _ => Err(SftpStatus::OpUnsupported),
        }
    }
}

#[tokio::test]
async fn pinned_ssh_auth_stream_publication_range_and_capacity() {
    let listen = listener().await;
    let port = listen.local_addr().unwrap().port();
    let disk = Arc::new(Disk {
        root: tempfile::tempdir().unwrap(),
        extensions: AtomicBool::new(true),
        auths: AtomicUsize::new(0),
        first_read: AtomicU64::new(u64::MAX),
        posix_renames: AtomicUsize::new(0),
        regular_renames: AtomicUsize::new(0),
    });
    let ssh_config = Arc::new(server::Config {
        keys: vec![key(1)],
        auth_rejection_time: Duration::ZERO,
        auth_rejection_time_initial: Some(Duration::ZERO),
        ..Default::default()
    });
    let fs = disk.clone();
    let (stop, mut stopping) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut peers = JoinSet::new();
        loop {
            tokio::select! {
                _=&mut stopping => break,
                Ok((socket,_))=listen.accept()=> {
                    let handler=Ssh{disk:fs.clone(),channel:None};
                    let conf=ssh_config.clone();
                    peers.spawn(async move { if let Ok(session)=server::run_stream(conf,socket,handler).await { let _=session.await; } });
                }
            }
        }
        peers.shutdown().await;
    });
    let info = fetch_host_key("127.0.0.1", port).await.unwrap();
    assert_eq!(info.algorithm, "ssh-ed25519");
    assert_eq!(info.public_key, key(1).public_key().to_openssh().unwrap());
    assert_eq!(
        info.fingerprint,
        key(1).public_key().fingerprint(HashAlg::Sha256).to_string()
    );
    let mut config = json!({"host":"127.0.0.1","port":port,"username":"storage","root_path":"/nas","host_key":key(3).public_key().to_openssh().unwrap()});
    let login = json!({"password":"password"});
    let wrong = SftpBackend::new(&config, &login).unwrap();
    assert!(
        matches!(wrong.stat("file").await,Err(StorageError::BadConfig(msg)) if msg=="SFTP 服务器主机密钥不匹配，已阻断连接")
    );
    assert_eq!(disk.auths.load(SeqCst), 0);
    config["host_key"] = json!(info.public_key);
    let backend = StorageBackend::Sftp(SftpBackend::new(&config, &login).unwrap(), permit().await);
    let stats = backend.probe().await.unwrap();
    assert_eq!(
        (stats.available_bytes, stats.total_bytes),
        (Some(42 * 1024), Some(100 * 1024))
    );
    assert_eq!(
        fs::read_dir(disk.root.path().join("nas")).unwrap().count(),
        0
    );
    let dir = disk.root.path().join("nas");
    let other = dir.join("other");
    fs::write(&other, b"independent").unwrap();
    std::os::unix::fs::symlink(
        &other,
        dir.join(format!(".piccove-{}.part", object_part_id("retry"))),
    )
    .unwrap();
    backend
        .put_new("retry", &memory(b"retried"), "text/plain")
        .await
        .unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"independent");
    assert_eq!(
        backend.get_bounded("retry", None, 7).await.unwrap(),
        b"retried"
    );
    std::os::unix::fs::symlink(dir.join("missing"), dir.join("dangling")).unwrap();
    assert!(matches!(
        backend
            .put_new("dangling", &memory(b"new"), "text/plain")
            .await,
        Err(StorageError::Conflict)
    ));
    config["host_key"] = json!(info.fingerprint);
    let pem = key(2).to_openssh(Default::default()).unwrap();
    let private = SftpBackend::new(&config, &json!({"private_key":pem.as_str()})).unwrap();
    let slot = permit().await;
    let lease = Arc::downgrade(&slot.permit);
    let private = StorageBackend::Sftp(private, slot);
    let key = "2026/12/01/video.mov";
    let stage = tempfile::NamedTempFile::new().unwrap();
    let input = vec![0x8b; TRANSFER_CHUNK];
    for i in 0..9 {
        stage
            .as_file()
            .write_all_at(&input, i * TRANSFER_CHUNK as u64)
            .unwrap();
    }
    let mut source = PayloadSource::StagedFile {
        path: stage.path().into(),
        len: 9 * TRANSFER_CHUNK as u64,
        sha256: String::new(),
    };
    private
        .put_new(key, &source, "video/quicktime")
        .await
        .unwrap();
    let remote = disk.root.path().join("nas").join(key);
    assert_eq!(fs::metadata(&remote).unwrap().len(), source.len());
    assert!(private
        .stat(key, None)
        .await
        .unwrap()
        .unwrap()
        .version
        .is_some());
    assert!(matches!(
        private
            .put_new(key, &memory(b"other"), "video/quicktime")
            .await,
        Err(StorageError::Conflict)
    ));
    assert!(private.get_bounded(key, None, 128).await.is_err());
    if let PayloadSource::StagedFile { len, .. } = &mut source {
        *len += 1;
    }
    assert!(private
        .put_new("bad", &source, "video/quicktime")
        .await
        .is_err());
    assert!(!disk
        .root
        .path()
        .join("nas")
        .join(format!(".piccove-{}.part", object_part_id("bad")))
        .exists());
    let offset = 5 << 30;
    fs::OpenOptions::new()
        .write(true)
        .open(&remote)
        .unwrap()
        .write_all_at(b"abcdef", offset)
        .unwrap();
    disk.first_read.store(u64::MAX, SeqCst);
    let r = ByteRange {
        start: offset + 1,
        end_inclusive: offset + 3,
    };
    let stream = private.get_stream(key, None, Some(r)).await.unwrap();
    assert_eq!(
        (stream.total_size, stream.content_length, stream.range),
        (offset + 6, 3, Some(r))
    );
    drop(private);
    assert!(lease.upgrade().is_some());
    assert_eq!(read(stream).await, b"bcd");
    assert!(lease.upgrade().is_none());
    assert_eq!(disk.first_read.load(SeqCst), offset + 1);
    let partial = remote.with_file_name(format!(".piccove-{}.part", object_part_id(key)));
    fs::write(&partial, b"old").unwrap();
    backend.delete(key, None).await.unwrap();
    assert!(!partial.exists());
    assert!(backend.stat(key, None).await.unwrap().is_none());
    backend.delete(key, None).await.unwrap();
    assert!(disk.posix_renames.load(SeqCst) > 0);
    assert_eq!(disk.regular_renames.load(SeqCst), 0);
    disk.extensions.store(false, SeqCst);
    let unknown = backend.probe().await.unwrap();
    assert_eq!((unknown.available_bytes, unknown.total_bytes), (None, None));
    assert!(disk.regular_renames.load(SeqCst) > 0);
    stop.send(()).unwrap();
    server.await.unwrap();
}
