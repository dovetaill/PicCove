use super::*;
use std::io::{Seek, SeekFrom};
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::{Component, Path as FsPath},
};

#[derive(Clone, Serialize, sqlx::FromRow)]
pub struct Location {
    pub path: String,
    pub identity: String,
}

// Keep operations relative to open directory handles: replacing a symlink cannot redirect an in-flight write.
pub struct Directory(File);
fn names(path: &FsPath, absolute: bool) -> std::io::Result<Vec<CString>> {
    if path.is_absolute() != absolute {
        return Err(std::io::Error::other("invalid path"));
    }
    let mut names = Vec::new();
    for part in path.components() {
        match part {
            Component::RootDir if absolute => (),
            Component::Normal(s) => names.push(CString::new(s.as_encoded_bytes())?),
            _ => return Err(std::io::Error::other("invalid component")),
        }
    }
    if names.is_empty() {
        return Err(std::io::Error::other("empty path"));
    }
    Ok(names)
}
fn open_at(parent: &File, name: &CString, flags: i32) -> std::io::Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            0o640,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
impl Directory {
    pub fn open(path: &FsPath) -> std::io::Result<Self> {
        let mut file = File::open("/")?;
        for name in names(path, true)? {
            file = open_at(&file, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        }
        Ok(Self(file))
    }
    pub fn identity(&self) -> std::io::Result<String> {
        let m = self.0.metadata()?;
        Ok(format!("{}:{}", m.dev(), m.ino()))
    }
    pub fn available(&self) -> std::io::Result<u64> {
        fs2::available_space(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
    pub fn lock(&self) -> std::io::Result<File> {
        let file = open_at(
            &self.0,
            &CString::new(".piccove.lock")?,
            libc::O_WRONLY | libc::O_CREAT,
        )?;
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::other("invalid storage lock"));
        }
        fs2::FileExt::try_lock_exclusive(&file)?;
        Ok(file)
    }
    fn parent(&self, key: &str, create: bool) -> std::io::Result<(File, CString)> {
        let mut parts = names(FsPath::new(key), false)?;
        let name = parts.pop().unwrap();
        let mut parent = self.0.try_clone()?;
        for part in parts {
            if create && unsafe { libc::mkdirat(parent.as_raw_fd(), part.as_ptr(), 0o750) } < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
            parent = open_at(&parent, &part, libc::O_RDONLY | libc::O_DIRECTORY)?;
            if parent.metadata()?.dev() != self.0.metadata()?.dev() {
                return Err(std::io::Error::other("nested mount rejected"));
            }
        }
        Ok((parent, name))
    }
    fn regular_file(&self, key: &str) -> std::io::Result<(File, std::fs::Metadata)> {
        let (parent, name) = self.parent(key, false)?;
        let file = open_at(&parent, &name, libc::O_RDONLY)?;
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(std::io::Error::other("not a regular file"));
        }
        Ok((file, before))
    }
    #[cfg(test)]
    pub fn file_len(&self, key: &str) -> std::io::Result<u64> {
        Ok(self.regular_file(key)?.1.len())
    }
    pub fn get_bounded(&self, key: &str, max_bytes: u64) -> std::io::Result<(Vec<u8>, String)> {
        let (mut file, before) = self.regular_file(key)?;
        if before.len() > max_bytes {
            return Err(std::io::Error::other("文件超过读取上限"));
        }
        let mut bytes = Vec::new();
        (&mut file).take(before.len() + 1).read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        if bytes.len() as u64 != before.len() || signature(&before) != signature(&after) {
            return Err(std::io::Error::other("file changed during read"));
        }
        Ok((bytes, signature(&after)))
    }
    #[cfg(test)]
    pub fn read_original(&self, key: &str) -> ApiResult<Vec<u8>> {
        self.get_bounded(key, MAX_IMAGE_BYTES)
            .map(|(bytes, _)| bytes)
            .map_err(|e| ApiError::from(StorageError::from(e)))
    }
    pub fn write_new(&self, key: &str, bytes: &[u8]) -> std::io::Result<()> {
        let (parent, name) = self.parent(key, true)?;
        let mut file = open_at(
            &parent,
            &name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        let result = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| parent.sync_all());
        if result.is_err() {
            if let Err(e) = self.remove(key) {
                tracing::warn!(key, error=%e, "failed to remove partially written file");
            }
        }
        result
    }
    pub fn remove(&self, key: &str) -> std::io::Result<()> {
        let (parent, name) = match self.parent(key, false) {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        match open_at(&parent, &name, libc::O_RDONLY) {
            Ok(file) if !file.metadata()?.is_file() => {
                return Err(std::io::Error::other("not regular"))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            _ => (),
        }
        if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(());
            }
            return Err(error);
        }
        parent.sync_all()
    }
    pub fn probe(&self) -> std::io::Result<()> {
        let name = format!(".piccove-probe-{}", Uuid::new_v4());
        let result = self.write_new(&name, b"probe");
        let cleanup = self.remove(&name);
        result.and(cleanup)
    }
    pub fn copy_verified(&self, key: &str, bytes: &[u8], item: Uuid) -> std::io::Result<()> {
        match self.get_bounded(key, bytes.len() as u64) {
            Ok((existing, _)) if hash(&existing) == hash(bytes) => return Ok(()),
            Ok(_) => return Err(std::io::Error::other("destination conflict")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        self.install_verified(key, bytes, item, false).map(drop)
    }
    #[cfg(test)]
    pub fn replace_verified(&self, key: &str, bytes: &[u8], item: Uuid) -> std::io::Result<()> {
        self.install_verified(key, bytes, item, true).map(drop)
    }
    pub(super) fn install_verified(
        &self,
        key: &str,
        mut source: impl Read,
        item: Uuid,
        replace: bool,
    ) -> std::io::Result<String> {
        let (parent, final_name) = self.parent(key, !replace)?;
        let temporary = CString::new(format!(".piccove-{item}.part"))?;
        // A fixed task-owned temporary name makes an interrupted copy restartable without overwriting the final image.
        if unsafe { libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), 0) } < 0
            && std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotFound
        {
            return Err(std::io::Error::last_os_error());
        }
        let mut file = open_at(
            &parent,
            &temporary,
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        )?;
        let mut installed = false;
        let result = (|| {
            let mut checksum = Sha256::new();
            let mut buffer = vec![0; 128 * 1024];
            loop {
                let n = source.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                checksum.update(&buffer[..n]);
                file.write_all(&buffer[..n])?;
            }
            file.sync_all()?;
            file.rewind()?;
            let mut verified = Sha256::new();
            std::io::copy(&mut file, &mut verified)?;
            let digest = checksum.finalize();
            if verified.finalize() != digest {
                return Err(std::io::Error::other("文件复制校验失败"));
            }
            let fd = parent.as_raw_fd();
            let result = unsafe {
                if replace {
                    libc::renameat(fd, temporary.as_ptr(), fd, final_name.as_ptr()) as libc::c_long
                } else {
                    // musl may lack the renameat2 wrapper.
                    libc::syscall(
                        libc::SYS_renameat2,
                        fd,
                        temporary.as_ptr(),
                        fd,
                        final_name.as_ptr(),
                        libc::RENAME_NOREPLACE,
                    )
                }
            };
            if result < 0 {
                return Err(std::io::Error::last_os_error());
            }
            installed = true;
            parent.sync_all()?;
            Ok(hex::encode(digest))
        })();
        if result.is_err() && !(installed && replace) {
            let name = if installed { &final_name } else { &temporary };
            if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
            parent.sync_all()?;
        }
        result
    }
    pub fn fd_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
    pub fn staging(&self) -> std::io::Result<Self> {
        let (dir, _) = self.parent(".staging/upload", true)?;
        Ok(Self(dir))
    }
    pub fn stat(&self, key: &str) -> std::io::Result<ObjectStat> {
        let (_, m) = self.regular_file(key)?;
        Ok(ObjectStat {
            size: m.len(),
            version: Some(signature(&m)),
        })
    }
    pub fn write_from_path_verified(
        &self,
        key: &str,
        src_path: &FsPath,
        item: Uuid,
        replace: bool,
    ) -> std::io::Result<String> {
        self.install_verified(key, File::open(src_path)?, item, replace)
    }
    pub fn open_range_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
    ) -> std::io::Result<ObjectStream> {
        let (mut file, metadata) = self.regular_file(key)?;
        let total_size = metadata.len();
        let content_length = match range {
            Some(r) if r.end_inclusive < total_size && r.start <= r.end_inclusive => {
                file.seek(SeekFrom::Start(r.start))?;
                r.end_inclusive - r.start + 1
            }
            Some(_) => return Err(std::io::Error::other("读取期间文件大小已变化")),
            None => total_size,
        };
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            let mut remaining = content_length;
            while remaining > 0 {
                let mut chunk = vec![0; remaining.min(128 * 1024) as usize];
                if let Err(e) = file.read_exact(&mut chunk) {
                    if tx.blocking_send(Err(e)).is_err() {
                        return;
                    }
                    break;
                }
                remaining -= chunk.len() as u64;
                if tx
                    .blocking_send(Ok::<_, std::io::Error>(Bytes::from(chunk)))
                    .is_err()
                {
                    return;
                }
            }
        });
        Ok(ObjectStream {
            total_size,
            content_length,
            range,
            body: axum::body::Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)),
        })
    }
    pub fn scan(&self, max_bytes: u64) -> std::io::Result<Vec<Candidate>> {
        fn walk(
            dir: &Directory,
            prefix: &str,
            files: &mut Vec<Candidate>,
            visited: &mut usize,
            max_bytes: u64,
        ) -> std::io::Result<()> {
            for entry in std::fs::read_dir(format!("/proc/self/fd/{}", dir.0.as_raw_fd()))? {
                *visited += 1;
                if *visited > 200_000 {
                    return Err(std::io::Error::other("待导入目录超过 200000 个目录项"));
                }
                let entry = entry?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let key = format!("{prefix}{name}");
                let typ = entry.file_type()?;
                if typ.is_symlink() {
                    continue;
                }
                if typ.is_dir() {
                    if prefix.bytes().filter(|b| *b == b'/').count() >= 32 {
                        return Err(std::io::Error::other(
                            "import directory nesting exceeds 32 levels",
                        ));
                    }
                    let child = open_at(
                        &dir.0,
                        &CString::new(name)?,
                        libc::O_RDONLY | libc::O_DIRECTORY,
                    )?;
                    if child.metadata()?.dev() != dir.0.metadata()?.dev() {
                        continue;
                    }
                    walk(
                        &Directory(child),
                        &format!("{key}/"),
                        files,
                        visited,
                        max_bytes,
                    )?;
                } else if typ.is_file() && candidate_name(&name) {
                    let file = open_at(&dir.0, &CString::new(name)?, libc::O_RDONLY)?;
                    let meta = file.metadata()?;
                    if meta.is_file() && meta.len() <= max_bytes {
                        if files.len() == 100_000 {
                            return Err(std::io::Error::other("待导入目录超过 100000 张候选图片"));
                        }
                        files.push(Candidate {
                            key,
                            size: meta.len(),
                            signature: signature(&meta),
                        });
                    }
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        walk(self, "", &mut files, &mut 0, max_bytes)?;
        files.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(files)
    }
}
fn candidate_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| {
        ["jpg", "jpeg", "png", "webp", "gif"].contains(&e.to_ascii_lowercase().as_str())
    })
}
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn signature(m: &std::fs::Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    )
}
#[derive(Serialize, Deserialize)]
pub struct Candidate {
    pub key: String,
    pub size: u64,
    pub signature: String,
}

impl Location {
    pub fn open(&self) -> Result<Directory, StorageError> {
        let dir = Directory::open(FsPath::new(&self.path)).map_err(mount_error)?;
        if dir.identity().map_err(mount_error)? != self.identity {
            return Err(StorageError::BadConfig(
                "存储目录身份变化，已停止访问；请确认原磁盘已挂载".into(),
            ));
        }
        Ok(dir)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase2_scan_accepts_large_directories_and_filters_before_counting_candidates() {
        let temp = tempfile::tempdir().unwrap();
        for i in 0..5100 {
            File::create(temp.path().join(format!("{i:04}.JpG"))).unwrap();
        }
        std::fs::write(temp.path().join("oversize.png"), [0; 3]).unwrap();
        File::create(temp.path().join(".partial.gif")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("0000.JpG"), temp.path().join("alias.jpg"))
            .unwrap();
        let files = Directory::open(temp.path()).unwrap().scan(2).unwrap();
        assert_eq!(files.len(), 5100);
        assert_eq!(files[0].key, "0000.JpG");
        assert_eq!(files[5099].key, "5099.JpG");
    }
    #[test]
    fn verified_rotation_replaces_only_the_final_name_and_removes_its_part() {
        let folder = tempfile::tempdir().unwrap();
        let dir = Directory::open(folder.path()).unwrap();
        let id = Uuid::new_v4();
        let key = "2026/12/01/photo.png";
        dir.write_new(key, b"old image").unwrap();
        let mut previous = std::fs::File::open(folder.path().join(key)).unwrap();
        dir.replace_verified(key, b"rotated image", id).unwrap();
        let mut old = Vec::new();
        previous.read_to_end(&mut old).unwrap();
        assert_eq!(old, b"old image");
        assert_eq!(
            dir.get_bounded(key, MAX_IMAGE_BYTES).unwrap().0,
            b"rotated image"
        );
        assert!(!folder
            .path()
            .join(format!("2026/12/01/.piccove-{id}.part"))
            .exists());
        assert!(dir.copy_verified(key, b"different image", id).is_err());
    }

    #[test]
    fn bounds_symlinks_copy_and_identity() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Directory::open(temp.path()).unwrap();
        let id = Uuid::new_v4();
        let lock = dir.lock().unwrap();
        assert!(dir.lock().is_err());
        drop(lock);
        std::fs::remove_file(temp.path().join(".piccove.lock")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("other"), temp.path().join(".piccove.lock"))
            .unwrap();
        assert!(dir.lock().is_err());
        assert!(!temp.path().join("other").exists());
        assert!(dir.write_new("../escape", b"x").is_err());
        assert_eq!(
            dir.read_original("absent/image.png").unwrap_err().0,
            StatusCode::NOT_FOUND
        );
        std::os::unix::fs::symlink("/tmp", temp.path().join("link")).unwrap();
        assert!(dir.write_new("link/escape", b"x").is_err());
        dir.copy_verified("2026/10/a.png", b"original", id).unwrap();
        dir.copy_verified("2026/10/a.png", b"original", id).unwrap();
        assert!(dir
            .copy_verified("2026/10/a.png", b"different", id)
            .is_err());
        assert_eq!(
            dir.get_bounded("2026/10/a.png", MAX_IMAGE_BYTES).unwrap().0,
            b"original"
        );
        assert_eq!(dir.file_len("2026/10/a.png").unwrap(), 8);
        assert_eq!(
            dir.file_len("absent").unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert!(dir.file_len("2026/10").is_err());
        dir.write_new("unfinished.part", b"x").unwrap();
        assert!(dir.write_new("unfinished.part", b"replacement").is_err());
        assert_eq!(dir.read_original("unfinished.part").unwrap(), b"x");
        assert_eq!(dir.scan(MAX_IMAGE_BYTES).unwrap().len(), 1);
        let location = Location {
            path: temp.path().to_str().unwrap().into(),
            identity: "wrong".into(),
        };
        assert!(location.open().is_err());
        dir.remove("2026/10/a.png").unwrap();
        dir.remove("2026/10/a.png").unwrap();
    }
}
