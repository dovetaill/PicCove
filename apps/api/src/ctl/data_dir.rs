use super::*;

mod relocation;
pub(super) use relocation::{recover, relocate_data_dir, verify_effective, verify_mount, PENDING};

pub(super) const ENV: &str = "PICCOVE_DATA_DIR";
const OWNER: &str = ".piccove-data-owner";
const MANAGED: [&str; 4] = ["uploads", "master.key", "models", OWNER];

pub(super) fn configured(env: &EnvFile) -> Option<PathBuf> {
    env.get(ENV).filter(|s| !s.is_empty()).map(PathBuf::from)
}

pub(super) fn description(dir: Option<&Path>) -> String {
    dir.map_or_else(
        || "默认 Docker 命名卷 images".into(),
        |p| format!("宿主机 {}", p.display()),
    )
}

struct Mount {
    path: PathBuf,
    kind: String,
    readonly: bool,
}

fn parse_mounts(info: &str) -> Result<Vec<Mount>> {
    info.lines()
        .map(|line| {
            let (mount, fs) = line
                .split_once(" - ")
                .context("无法解析 mountinfo 挂载记录")?;
            let mut fields = mount.split_whitespace().skip(4);
            let path = fields
                .next()
                .context("缺少挂载点")?
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\012", "\n")
                .replace("\\134", "\\");
            let options = fields.next().context("缺少挂载选项")?;
            let (kind, rest) = fs
                .trim()
                .split_once(' ')
                .context("缺少文件系统类型或选项")?;
            ensure!(!kind.is_empty(), "缺少文件系统类型");
            let super_options = rest
                .rsplit(' ')
                .next()
                .filter(|s| !s.is_empty())
                .context("缺少文件系统选项")?;
            Ok(Mount {
                path: path.into(),
                kind: kind.to_owned(),
                readonly: options
                    .split(',')
                    .chain(super_options.split(','))
                    .any(|o| o == "ro"),
            })
        })
        .collect()
}

fn mounts() -> Result<Vec<Mount>> {
    parse_mounts(&fs::read_to_string("/proc/self/mountinfo").context("读取挂载信息失败")?)
}

pub(super) fn mountpoints(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(mounts()?
        .into_iter()
        .map(|m| m.path)
        .filter(|p| p.starts_with(root))
        .collect())
}

impl Mount {
    fn candidate(&self) -> bool {
        !self.readonly
            && !self.kind.starts_with("cgroup")
            && !matches!(
                self.kind.as_str(),
                "proc"
                    | "sysfs"
                    | "devtmpfs"
                    | "devpts"
                    | "tmpfs"
                    | "overlay"
                    | "squashfs"
                    | "iso9660"
                    | "nsfs"
                    | "autofs"
                    | "efivarfs"
                    | "ramfs"
            )
            && self.path != Path::new("/")
            && ![
                "/proc",
                "/sys",
                "/dev",
                "/run",
                "/boot",
                "/tmp",
                "/var/lib/docker",
                "/snap",
            ]
            .iter()
            .any(|p| self.path.starts_with(p))
    }
}

fn existing_ancestor(path: &Path) -> Result<&Path> {
    for parent in path.ancestors() {
        if parent.try_exists()? {
            return Ok(parent);
        }
    }
    bail!("找不到 {} 所在文件系统", path.display())
}

pub(super) fn detect_data_mounts(install_root: &Path) -> Result<(u64, Vec<(PathBuf, u64)>)> {
    let install = existing_ancestor(install_root)?;
    let device = fs::metadata(install)?.dev();
    let free = fs2::available_space(install).context("读取程序盘可用空间失败")?;
    let mut disks = Vec::new();
    for m in mounts()?.into_iter().filter(Mount::candidate) {
        let meta = fs::metadata(&m.path)
            .with_context(|| format!("读取挂载点 {} 失败", m.path.display()))?;
        if meta.is_dir() && meta.dev() != device {
            let bytes = fs2::available_space(&m.path)
                .with_context(|| format!("读取挂载盘 {} 可用空间失败", m.path.display()))?;
            disks.push((meta.dev(), m.path, bytes));
        }
    }
    Ok((free, rank_disks(disks, free)))
}

fn rank_disks(mut disks: Vec<(u64, PathBuf, u64)>, free: u64) -> Vec<(PathBuf, u64)> {
    disks.sort_by_key(|(dev, path, _)| (*dev, path.as_os_str().len()));
    disks.dedup_by_key(|(dev, _, _)| *dev);
    let mut candidates: Vec<_> = disks
        .into_iter()
        .filter(|(_, _, bytes)| *bytes > free && *bytes >= 2 << 30)
        .map(|(_, path, bytes)| (path, bytes))
        .collect();
    candidates.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    candidates
}

fn bounded(raw: &Path, install_root: &Path) -> Result<PathBuf> {
    ensure!(
        raw.is_absolute() && !raw.components().any(|c| c == Component::ParentDir),
        "图片数据目录必须为不含 .. 的绝对路径"
    );
    let dir: PathBuf = raw.components().collect();
    ensure!(
        ![
            "/",
            "/etc",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/boot",
            "/dev",
            "/proc",
            "/sys",
            "/run",
            "/var/lib/docker"
        ]
        .iter()
        .any(|p| dir == Path::new(p)),
        "不能使用系统根目录 {} 作为图片数据目录",
        dir.display()
    );
    ensure!(
        !dir.starts_with(install_root) && !install_root.starts_with(&dir),
        "图片数据目录不能与安装目录重叠"
    );
    ordinary(&dir)?;
    Ok(dir)
}

pub(super) fn normalize_data_dir(
    raw: &Path,
    install_root: &Path,
    mounts: &[PathBuf],
) -> Result<PathBuf> {
    let mut dir = bounded(raw, install_root)?;
    if mounts.contains(&dir) {
        let dedicated = bounded(&dir.join("piccove/storage"), install_root)?;
        println!(
            "{} 是挂载点，将使用专属子目录 {} 保存图片。",
            dir.display(),
            dedicated.display()
        );
        dir = dedicated;
    }
    ensure!(
        !mounts.contains(&dir),
        "专属数据目录本身也是挂载点，请指定盘内独立子目录"
    );
    if dir.try_exists()? {
        for entry in
            fs::read_dir(&dir).with_context(|| format!("无法读取图片数据目录 {}", dir.display()))?
        {
            let entry = entry?;
            ensure!(
                MANAGED.iter().any(|s| entry.file_name() == *s),
                "{} 含有非受管项 {}，请指定独立空目录或专属子目录",
                dir.display(),
                entry.file_name().to_string_lossy()
            );
        }
    }
    Ok(dir)
}

pub(super) fn selected(raw: &Path, root: &Path) -> Result<PathBuf> {
    normalize_data_dir(raw, root, &mountpoints(Path::new("/"))?)
}

fn owner_matches(dir: &Path, root: &Path) -> Result<bool> {
    let marker = dir.join(OWNER);
    ordinary(&marker)?;
    let meta = fs::symlink_metadata(&marker)?;
    ensure!(meta.is_file(), "图片数据目录归属标记不是普通文件");
    // The installer and purge CLI run as root. Only trust their own marker.
    Ok(meta.uid() == unsafe { libc::geteuid() }
        && meta.mode() & 0o022 == 0
        && fs::read(&marker)?
            == root
                .components()
                .collect::<PathBuf>()
                .as_os_str()
                .as_encoded_bytes())
}

fn available_target(dir: &Path, root: &Path) -> Result<()> {
    if dir.join(OWNER).try_exists()? {
        ensure!(
            owner_matches(dir, root)?,
            "{} 的归属标记与本实例不同，拒绝占用",
            dir.display()
        );
    } else if dir.try_exists()? {
        ensure!(
            dir.read_dir()?.next().transpose()?.is_none(),
            "{} 非空且缺少本实例的归属标记，请指定独立空目录",
            dir.display()
        );
    }
    Ok(())
}

pub(super) fn prepare_data_dir(dir: &Path, root: &Path, uid: u32, gid: u32) -> Result<()> {
    available_target(dir, root)?;
    create_program_dirs(dir)?;
    let marker = dir.join(OWNER);
    if !marker.try_exists()? {
        atomic_write(&marker, 0o644, |f| {
            Ok(f.write_all(
                root.components()
                    .collect::<PathBuf>()
                    .as_os_str()
                    .as_encoded_bytes(),
            )?)
        })?;
    }
    let uploads = dir.join("uploads");
    create_program_dirs(&uploads)?;
    for path in [dir, &uploads] {
        set_storage_owner(path, uid, gid)?;
    }
    Ok(())
}

pub(super) fn set_storage_owner(path: &Path, uid: u32, gid: u32) -> Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if (meta.uid(), meta.gid()) != (uid, gid)
        && unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } == -1
    {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("设置 {} 属主失败", path.display()));
    }
    file.set_permissions(fs::Permissions::from_mode(0o750))?;
    Ok(())
}

pub(super) fn purge(dir: &Path, root: &Path, mounts: &[PathBuf]) -> Result<()> {
    let dir = bounded(dir, root)?;
    if !dir.join(OWNER).try_exists()? || !owner_matches(&dir, root)? || !mounts.is_empty() {
        println!(
            "保留宿主机数据目录 {}（缺少本实例归属证明或含有挂载点）",
            dir.display()
        );
        return Ok(());
    }
    for name in MANAGED {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&path)?,
            Ok(_) => fs::remove_file(&path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    match fs::remove_dir(&dir) {
        Ok(()) => println!("已删除本实例图片数据目录 {}", dir.display()),
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
            println!("已删除受管数据，保留 {} 内的其他文件", dir.display())
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
