use super::{build, current_arch, process, Options};
use anyhow::{bail, ensure, Context, Result};
use piccove_api::{
    account::{parse_version, Arch},
    package::{manager_name, Manifest},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    net::TcpListener,
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use uuid::Uuid;

fn disposable(value: Option<&str>) -> Result<()> {
    ensure!(
        value == Some("1"),
        "仅限可销毁测试机，请显式设置 PICCOVE_SMOKE_DISPOSABLE_HOST=1"
    );
    Ok(())
}

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

pub(super) fn require_disposable() -> Result<()> {
    disposable(env::var("PICCOVE_SMOKE_DISPOSABLE_HOST").ok().as_deref())
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct BackupImage {
    pub path: String,
    pub sha256: String,
}

impl BackupImage {
    fn verify_archive(&self, backup: &Path) -> Result<()> {
        let stored =
            Path::new("uploads").join(self.path.strip_prefix("/i/").context("图片外链缺少 /i/")?);
        let gzip = flate2::read::GzDecoder::new(File::open(backup.join("images.tar.gz"))?);
        for entry in tar::Archive::new(gzip).entries()? {
            let entry = entry?;
            if entry.path()?.as_ref() == stored {
                ensure!(
                    piccove_api::package::digest_reader(entry)? == self.sha256,
                    "备份原图摘要不同"
                );
                return Ok(());
            }
        }
        bail!("备份中缺少 {}", stored.display())
    }
}

fn released(port: u16) -> Result<()> {
    // TcpSocket sets SO_REUSEADDR before bind. TIME_WAIT is acceptable, a listener is not.
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket
        .bind(([127, 0, 0, 1], port).into())
        .with_context(|| format!("端口 {port} 未释放"))
}

fn config(path: &Path) -> Result<BTreeMap<String, String>> {
    fs::read_to_string(path)?
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (k, v) = line.split_once('=').context("安装生成的 .env 格式错误")?;
            Ok((k.to_owned(), v.to_owned()))
        })
        .collect()
}

fn snapshot(root: &Path) -> Result<BTreeMap<PathBuf, (u32, u32, u32)>> {
    build::walk(root)?
        .into_iter()
        .map(|p| {
            let m = fs::metadata(&p)?;
            Ok((p, (m.uid(), m.gid(), m.mode())))
        })
        .collect()
}

struct Smoke {
    stage: PathBuf,
    root: PathBuf,
    work: PathBuf,
    project: String,
    manager: String,
    service: PathBuf,
    systemd: bool,
    port: u16,
    new_port: Option<u16>,
}

impl Smoke {
    fn cli(&self, installed: bool, action: &str) -> Command {
        let mut cmd =
            Command::new(if installed { &self.root } else { &self.stage }.join("bin/piccovectl"));
        cmd.arg("--directory")
            .arg(&self.root)
            .arg(action)
            .env("TMPDIR", &self.work)
            .stdin(Stdio::null());
        cmd
    }
    fn compose(&self) -> Command {
        let mut cmd = Command::new("docker");
        cmd.args(["compose", "--project-directory"])
            .arg(&self.root)
            .arg("-p")
            .arg(&self.project);
        cmd
    }
    fn counts(&self) -> Result<String> {
        process::capture(self.compose().args(["exec","-T","postgres","psql","-U","piccove","-d","piccove","-Atc","SELECT (SELECT count(*) FROM users),(SELECT count(*) FROM images),(SELECT count(*) FROM albums)"]))
    }
    fn images(&self) -> Result<BTreeSet<String>> {
        Ok(
            process::capture(self.compose().args(["images", "-q", "api", "web"]))?
                .split_whitespace()
                .map(String::from)
                .collect(),
        )
    }
    fn main_pid(&self) -> Result<u32> {
        Ok(process::capture(Command::new("systemctl").args([
            "show",
            &self.manager,
            "--property=MainPID",
            "--value",
        ]))?
        .trim()
        .parse()?)
    }
    fn pack(&self, arch: Arch, manifest: &mut Manifest, dir: &str) -> Result<PathBuf> {
        let dest = self.work.join(dir);
        fs::create_dir(&dest)?;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
        let path = build::package(&self.stage, &dest, arch, manifest)?;
        build::write_sums(&dest, &[arch.archive_name(&manifest.version)])?;
        Ok(path)
    }

    fn exercise(&mut self, arch: Arch) -> Result<()> {
        let mut manifest: Manifest =
            serde_json::from_reader(File::open(self.stage.join("release.json"))?)?;
        ensure!(
            manifest.target == arch.musl_target(),
            "发行包架构与宿主机不同"
        );
        let obsolete = "web/assets/obsolete-smoke.js";
        fs::write(self.stage.join(obsolete), "old asset")?;
        let archive = self.pack(arch, &mut manifest, "first")?;
        let dockerfile = self.stage.join("deploy/Dockerfile.api");
        let original = fs::read(&dockerfile)?;
        fs::write(&dockerfile, "INVALID_SMOKE_INSTRUCTION\n")?;
        let broken = self.pack(arch, &mut manifest, "interrupted")?;
        fs::write(dockerfile, original)?;
        let port = self.port.to_string();
        let origin = format!("http://127.0.0.1:{port}");
        let pending = self.root.join(".piccove-install-pending.json");
        let env_path = self.root.join(".env");
        let status = process::status(
            self.cli(false, "install")
                .arg("--package")
                .arg(broken)
                .args([
                    "--origin",
                    &origin,
                    "--port",
                    &port,
                    "--project",
                    &self.project,
                    "--non-interactive",
                ]),
        )?;
        ensure!(
            !status.success() && pending.is_file(),
            "中断安装未留下续装记录"
        );
        let previous = config(&env_path)?;
        let setup = process::capture(
            self.cli(false, "setup")
                .arg("--package")
                .arg(&archive)
                .arg("--non-interactive"),
        )?;
        let password = setup
            .lines()
            .find_map(|l| l.strip_prefix("初始密码："))
            .context("续装未交付初始密码")?;
        let installed = config(&env_path)?;
        ensure!(
            !pending.try_exists()?
                && password.len() == 24
                && previous.get("PICCOVE_ADMIN_PASSWORD").map(String::as_str) == Some(password)
                && installed.get("PICCOVE_ADMIN_PASSWORD").map(String::as_str) == Some("")
                && installed
                    .get("DATABASE_PASSWORD")
                    .context("缺少数据库密码")?
                    == previous
                        .get("DATABASE_PASSWORD")
                        .context("中断后缺少数据库密码")?,
            "续装未保留凭据"
        );
        let kept = api_as_nobody(&origin, password)?;
        let before = self.counts()?;
        let counts: Vec<u64> = before
            .trim()
            .split('|')
            .map(str::parse)
            .collect::<Result<_, _>>()?;
        ensure!(
            counts.len() == 3 && counts[0] >= 4 && counts[1] >= 1,
            "备份前缺少 HTTP 测试数据"
        );
        let backup = self.work.join("manual-backup");
        process::run(self.cli(false, "backup").arg("--backup").arg(&backup))?;
        let verify_backup = || {
            process::run(
                Command::new("sha256sum")
                    .args(["-c", "SHA256SUMS"])
                    .current_dir(&backup),
            )
        };
        verify_backup()?;
        kept.verify_archive(&backup)?;
        let listing = process::capture(
            self.compose()
                .args(["exec", "-T", "postgres", "pg_restore", "--list"])
                .stdin(File::open(backup.join("database.dump"))?),
        )?;
        ensure!(
            listing.contains("TABLE DATA") && listing.contains("images"),
            "pg_restore 未列出图片表数据"
        );
        let meta = snapshot(&self.root)?;
        let env_before = fs::read(&env_path)?;
        let images = self.images()?;
        let (major, minor, patch) = parse_version(&manifest.version).context("无效版本")?;
        manifest.version = format!(
            "{major}.{minor}.{}",
            patch.checked_add(1).context("版本溢出")?
        );
        fs::remove_file(self.stage.join(obsolete))?;
        writeln!(
            OpenOptions::new()
                .append(true)
                .open(self.stage.join("web/index.html"))?,
            "\n<!-- smoke upgrade fixture -->"
        )?;
        let newer = self.pack(arch, &mut manifest, "next")?;
        let pid = if self.systemd {
            let p = self.main_pid()?;
            ensure!(p > 0, "升级前管理服务未运行");
            Some(p)
        } else {
            None
        };
        let update = |this: &Self, archive: &Path| {
            let mut cmd = this.cli(true, "update");
            cmd.arg("--archive").arg(archive).arg("--non-interactive");
            cmd
        };
        process::run(&mut update(self, &newer))?;
        if let Some(old) = pid {
            let expected = fs::metadata(self.root.join("bin/piccovectl"))?;
            process::wait_for("管理服务新进程", Duration::from_secs(20), || {
                let new = self.main_pid()?;
                if new == 0 || new == old {
                    return Ok(None);
                }
                let exe = match fs::metadata(format!("/proc/{new}/exe")) {
                    Ok(m) => m,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                Ok(((exe.dev(), exe.ino()) == (expected.dev(), expected.ino())).then_some(()))
            })?;
        }
        ensure!(
            env_before == fs::read(&env_path)?
                && before == self.counts()?
                && !self.root.join(obsolete).try_exists()?
                && !self
                    .root
                    .join(".piccove-update-pending.json")
                    .try_exists()?,
            "升级未保留配置/数据或未清理旧文件"
        );
        for (path, prior) in meta {
            if path.try_exists()? {
                let m = fs::metadata(&path)?;
                ensure!(
                    (m.uid(), m.gid(), m.mode()) == prior,
                    "升级改变了文件权限 {}",
                    path.display()
                );
            }
        }
        verify_backup()?;
        process::run(&mut self.cli(true, "health"))?;
        process::run(&mut update(self, &newer))?;
        ensure!(
            !process::status(&mut update(self, &archive))?.success(),
            "错误接受降级"
        );
        // A successful inventory distinguishes a removed image from a Docker API failure.
        let remaining = self.images()?;
        let inventory =
            process::capture(Command::new("docker").args(["image", "ls", "--no-trunc", "-q"]))?;
        for old in images.difference(&remaining) {
            ensure!(
                !inventory.lines().any(|id| id
                    .trim_start_matches("sha256:")
                    .starts_with(old.trim_start_matches("sha256:"))),
                "旧镜像未清理 {old}"
            );
        }
        for action in ["access", "doctor"] {
            process::run(&mut self.cli(true, action))?;
        }
        let new_port = free_port()?;
        self.new_port = Some(new_port);
        let new_origin = format!("http://127.0.0.1:{new_port}");
        process::run(self.cli(true, "config").args([
            "--origin",
            &new_origin,
            "--port",
            &new_port.to_string(),
            "--contact",
            "",
        ]))?;
        process::run(&mut self.cli(true, "health"))?;
        released(self.port)?;
        process::run(self.cli(true, "uninstall").arg("--yes"))?;
        released(new_port)?;
        ensure!(
            env_path.is_file()
                && !self.service.try_exists()?
                && !self.root.join("release.json").try_exists()?,
            "保留数据卸载状态错误"
        );
        let setup = process::capture(self.cli(false, "setup").arg("--package").arg(newer).args([
            "--origin",
            &origin,
            "--port",
            &port,
            "--non-interactive",
        ]))?;
        let retained = config(&env_path)?;
        ensure!(
            !setup.contains("初始密码：")
                && retained.get("DATABASE_PASSWORD") == installed.get("DATABASE_PASSWORD")
                && retained.get("COMPOSE_PROJECT_NAME") == Some(&self.project)
                && self.counts()? == before,
            "重装未保留数据库、用户或图片"
        );
        let restored = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()?
            .get(format!("{origin}{}", kept.path))
            .send()?
            .error_for_status()?;
        ensure!(
            piccove_api::package::digest_reader(restored)? == kept.sha256,
            "重装后原图不同"
        );
        process::run(self.cli(false, "uninstall").args(["--purge", "--yes"]))?;
        ensure!(!self.root.try_exists()?, "彻底卸载后安装目录仍存在");
        Ok(())
    }

    fn cleanup(&self) -> Result<()> {
        if self.service.try_exists()? {
            if self.systemd {
                process::run(Command::new("systemctl").args(["disable", "--now", &self.manager]))?;
            } else {
                process::run(Command::new("rc-service").args([
                    "--ifstarted",
                    &self.manager,
                    "stop",
                ]))?;
                process::run(Command::new("rc-update").args(["del", &self.manager, "default"]))?;
            }
            fs::remove_file(&self.service)?;
            if self.systemd {
                process::run(Command::new("systemctl").arg("daemon-reload"))?;
            }
        }
        let link = Path::new("/usr/local/bin/piccovectl");
        if link.is_symlink() && fs::read_link(link)? == self.root.join("bin/piccovectl") {
            fs::remove_file(link)?;
        }
        let config = self.root.join(".env");
        if config.is_file() {
            let mut cmd = self.compose();
            cmd.arg("--env-file").arg(config);
            if !self.root.join("compose.yml").is_file() {
                cmd.arg("-f").arg(self.stage.join("compose.yml"));
            }
            process::run(cmd.args(["down", "--volumes", "--rmi", "local", "--remove-orphans"]))?;
        }
        let filter = format!("label=com.docker.compose.project={}", self.project);
        for args in [
            &["ps", "-aq"][..],
            &["volume", "ls", "-q"],
            &["network", "ls", "-q"],
            &["image", "ls", "-q"],
        ] {
            ensure!(
                process::capture(
                    Command::new("docker")
                        .args(args)
                        .args(["--filter", &filter])
                )?
                .trim()
                .is_empty(),
                "Compose 资源未清理 {} {args:?}",
                self.project
            );
        }
        for port in [Some(self.port), self.new_port].into_iter().flatten() {
            released(port)?;
        }
        Ok(())
    }
}

fn api_as_nobody(origin: &str, password: &str) -> Result<BackupImage> {
    let identity = |arg: &str| -> Result<u32> {
        Ok(process::capture(Command::new("id").args([arg, "nobody"]))?
            .trim()
            .parse()?)
    };
    let (uid, gid) = (identity("-u")?, identity("-g")?);
    ensure!(uid != 0, "nobody 必须为非特权账户");
    // RUNNER_TEMP may be inaccessible after setuid. Expose only the verifier.
    let tmp = tempfile::Builder::new()
        .prefix("piccove-smoke-client-")
        .tempdir_in("/var/tmp")?;
    let exe = tmp.path().join("verify-xtask");
    fs::copy(env::current_exe()?, &exe)?;
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o711))?;
    let mut cmd = Command::new(exe);
    cmd.arg("api-smoke")
        .current_dir("/")
        .env_clear()
        .env("PICCOVE_SMOKE_DISPOSABLE_HOST", "1")
        .env("PICCOVE_TEST_URL", origin)
        .env("PICCOVE_TEST_ORIGIN", origin)
        .env("PICCOVE_TEST_ADMIN_PASSWORD", password);
    unsafe {
        cmd.pre_exec(move || {
            if libc::setgroups(0, std::ptr::null()) < 0
                || libc::setgid(gid) < 0
                || libc::setuid(uid) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(serde_json::from_str(&process::capture(&mut cmd)?)?)
}

pub fn run(opts: &Options) -> Result<()> {
    require_disposable()?;
    ensure!(unsafe { libc::geteuid() } == 0, "安装冒烟需要 root");
    let arch = current_arch()?;
    let bundle =
        Path::new(opts.positional.as_deref().context("缺少解包发行目录")?).canonicalize()?;
    ensure!(!bundle.join(".env").try_exists()?, "请使用未安装的发行包");
    let work_parent = opts
        .get("--work-parent")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/tmp".into())
        .canonicalize()?;
    let temp = tempfile::Builder::new()
        .prefix("piccove-smoke-")
        .tempdir_in(work_parent)?;
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755))?;
    let stage = temp.path().join("stage");
    build::copy_tree(&bundle, &stage, &[], temp.path())?;
    // The installation and all its ancestors must satisfy piccovectl's ownership contract.
    let install = tempfile::Builder::new()
        .prefix("piccove-smoke-install-")
        .tempdir_in("/var/tmp")?;
    let root = install.path().join("installed");
    let manager = manager_name(&root);
    let systemd = Path::new("/run/systemd/system").is_dir();
    let service = if systemd {
        Path::new("/etc/systemd/system").join(format!("{manager}.service"))
    } else {
        Path::new("/etc/init.d").join(&manager)
    };
    ensure!(
        !service.try_exists()? && !service.is_symlink(),
        "冒烟实例的服务路径已存在"
    );
    let mut smoke = Smoke {
        stage,
        root,
        work: temp.path().into(),
        project: format!(
            "piccove-smoke-{}",
            &Uuid::new_v4().simple().to_string()[..12]
        ),
        manager,
        service,
        systemd,
        port: free_port()?,
        new_port: None,
    };
    eprintln!(
        "Compose {}，端口 {}，工作目录 {}，安装目录 {}",
        smoke.project,
        smoke.port,
        smoke.work.display(),
        smoke.root.display()
    );
    let result = smoke.exercise(arch);
    let interrupted = process::begin_cleanup();
    if let Err(e) = smoke.cleanup() {
        bail!(
            "冒烟结果 {result:?}；清理失败 {e:#}；保留 {} 和 {} 供恢复",
            temp.keep().display(),
            install.keep().display()
        );
    }
    result?;
    ensure!(!interrupted, "冒烟被中断，已清理测试实例");
    println!("Compose 冒烟与清理通过 {}", smoke.project);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disposable_host_must_be_explicit() {
        for flag in [None, Some(""), Some("0"), Some("true")] {
            assert!(disposable(flag).is_err());
        }
        assert!(disposable(Some("1")).is_ok());
    }
    #[test]
    fn release_check_distinguishes_time_wait_from_live_listener() -> Result<()> {
        use std::io::Read;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        assert!(released(port).is_err());
        let mut client = std::net::TcpStream::connect(listener.local_addr()?)?;
        let (server, _) = listener.accept()?;
        server.shutdown(std::net::Shutdown::Write)?;
        assert_eq!(client.read(&mut [0])?, 0);
        drop((server, client, listener));
        released(port)
    }
}
