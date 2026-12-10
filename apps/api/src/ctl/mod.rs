use piccove_api::account;
mod acme;
mod cloudflare;
mod data_dir;
mod env_file;
mod https;
mod import;
mod nginx;
mod operations;
mod renewal;
mod restore;
mod setup;
use env_file::{EnvFile, ADMIN_PASSWORD};
mod service;
mod terminal;
mod users;
mod web;
use users::{postgres_database, postgres_stdin, sql_literal};

use anyhow::{bail, ensure, Context, Result};
use piccove_api::package::{digest, digest_reader, Manifest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::fd::AsRawFd,
    os::unix::{
        fs::{symlink, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const REPO: &str = "https://github.com/dovetaill/PicCove";
// Only remove byte-identical v0.1.3 runtime scripts when migrating an unmanifested installation.
const LEGACY_FILES: [(&str, &str); 2] = [
    (
        "scripts/manage.py",
        "ce28685daca19af3440c45723a5c573be386f98bec807e94a2333254482e5ff9",
    ),
    (
        "configure.py",
        "e40dce031bf31574976ca05cebc39fd575600b7881064329b2ab3f523ade3cd3",
    ),
];
#[derive(Default)]
struct Args {
    action: String,
    username: String,
    user: Option<users::Action>,
    import: import::Options,
    follow: bool,
    lines: usize,
    service: Option<String>,
    directory: PathBuf,
    data_dir: Option<PathBuf>,
    archive: Option<PathBuf>,
    version: Option<String>,
    origin: Option<String>,
    domain: Option<String>,
    dns_cloudflare: Option<PathBuf>,
    cloudflare_token: Option<String>,
    http01: bool,
    external_proxy: bool,
    daemon: bool,
    port: Option<u16>,
    project: Option<String>,
    contact: Option<String>,
    trust_proxy: Option<bool>,
    admin_username: Option<String>,
    install_docker: bool,
    purge: bool,
    explicit_yes: bool,
    backup: Option<PathBuf>,
    restore: Option<PathBuf>,
    output: Option<PathBuf>,
    leave_stopped: bool,
    keep: Option<usize>,
    yes: bool,
}
impl Args {
    fn parse(words: impl Iterator<Item = String>) -> Result<Self> {
        let mut result = Self {
            directory: installation_directory(std::env::current_exe().ok().as_deref()),
            yes: true,
            lines: 100,
            ..Self::default()
        };
        let mut words = words.peekable();
        let mut seen = BTreeSet::new();
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                let flag = match word.as_str() {
                    "-f" => "--follow",
                    "-n" => "--lines",
                    "--package" => "--archive",
                    s => s,
                };
                ensure!(seen.insert(flag.to_owned()), "重复参数：{word}");
            }
            match word.as_str() {
                "--help" | "-h" => result.action = "help".into(),
                "--non-interactive" | "--yes" => result.explicit_yes = true,
                "--install-docker" => result.install_docker = true,
                "--purge" => result.purge = true,
                "--trust-proxy" => {
                    result.trust_proxy = Some(
                        words
                            .next()
                            .context("缺少反代信任状态")?
                            .parse()
                            .context("--trust-proxy 必须是 true 或 false")?,
                    )
                }
                "--admin-username" => {
                    let name = words.next().context("缺少管理员用户名")?;
                    ensure!(
                        account::valid_username(&name),
                        "用户名须为 3–32 位字母、数字、下划线或连字符"
                    );
                    result.admin_username = Some(name);
                }
                "--directory" | "--install-dir" => {
                    result.directory = words.next().context("缺少安装目录")?.into()
                }
                "--data-dir" => {
                    result.data_dir = Some(
                        words
                            .next()
                            .filter(|s| !s.is_empty() && !s.starts_with("--"))
                            .context("--data-dir 缺少宿主机目录")?
                            .into(),
                    );
                }
                "--archive" | "--package" => {
                    result.archive = Some(
                        words
                            .next()
                            .filter(|v| !v.is_empty() && !v.starts_with("--"))
                            .context("缺少发行包路径")?
                            .into(),
                    )
                }
                "--version" | "-V"
                    if result.action.is_empty() && words.peek().is_none() && seen.len() == 1 =>
                {
                    result.action = "version".into()
                }
                "--version" => result.version = Some(words.next().context("缺少版本号")?),
                "-f" | "--follow" if result.action == "logs" => result.follow = true,
                "-n" | "--lines" if result.action == "logs" => {
                    result.lines = words
                        .next()
                        .context("缺少日志行数")?
                        .parse()
                        .context("日志行数须为非负整数")?;
                }
                "--service" if result.action == "logs" => {
                    let service = words.next().context("缺少日志服务名")?;
                    ensure!(
                        matches!(service.as_str(), "api" | "web" | "postgres" | "manager"),
                        "未知日志服务"
                    );
                    result.service = Some(service);
                }
                "--origin" => result.origin = Some(words.next().context("缺少网站 Origin")?),
                "--domain" => {
                    result.domain = Some(acme::domain(&words.next().context("缺少域名")?)?);
                }
                "--dns-cloudflare" => {
                    let raw = words
                        .next()
                        .filter(|s| !s.is_empty() && !s.starts_with("--"))
                        .context("缺少 Cloudflare 凭据路径或 API Token")?;
                    if !raw.contains(['/', '.']) && !Path::new(&raw).try_exists().unwrap_or(false) {
                        if let Ok(tok) = cloudflare::token(&raw) {
                            result.cloudflare_token = Some(tok.to_owned());
                        } else {
                            result.dns_cloudflare = Some(std::path::absolute(raw)?);
                        }
                    } else {
                        result.dns_cloudflare = Some(std::path::absolute(raw)?);
                    }
                }
                "--cloudflare-token" => {
                    let raw = words
                        .next()
                        .filter(|s| !s.is_empty() && !s.starts_with("--"))
                        .context("缺少 Cloudflare API Token")?;
                    result.cloudflare_token = Some(
                        cloudflare::token(&raw)
                            .context("Cloudflare API Token 格式无效（应由字母、数字、下划线或连字符组成）")?
                            .to_owned(),
                    );
                }
                "--http01" => result.http01 = true,
                "--external-proxy" => result.external_proxy = true,
                "--daemon" => result.daemon = true,
                "--port" => result.port = Some(setup::port(&words.next().context("缺少端口")?)?),
                "--project" => result.project = Some(words.next().context("缺少项目名")?),
                "--contact" => result.contact = Some(words.next().context("缺少联系地址")?),
                "--backup" | "--restore" | "--output" => {
                    let path = words
                        .next()
                        .filter(|s| !s.is_empty() && !s.starts_with("--"))
                        .with_context(|| format!("{word} 缺少备份路径"))?;
                    let slot = match word.as_str() {
                        "--backup" => &mut result.backup,
                        "--restore" => &mut result.restore,
                        _ => &mut result.output,
                    };
                    *slot = Some(path.into());
                }
                "--leave-stopped" => result.leave_stopped = true,
                "--keep" => {
                    let count = words
                        .next()
                        .context("缺少备份保留份数")?
                        .parse::<usize>()
                        .context("--keep 必须为正整数")?;
                    ensure!(count >= 1, "--keep 必须至少为 1");
                    result.keep = Some(count);
                }
                _ if !word.starts_with('-') && result.action.is_empty() => result.action = word,
                _ if result.action == "import" => result.import.argument(&word, &mut words)?,
                _ if result.action == "user" && result.user.is_none() => {
                    result.user = Some(users::Action::parse(&word)?);
                }
                _ if result.action == "user" && word.starts_with('-') && word != "--" => {
                    result
                        .user
                        .as_mut()
                        .expect("已解析子命令")
                        .option(&word, &mut words)?;
                }
                _ if matches!(result.action.as_str(), "reset-2fa" | "user")
                    && result.username.is_empty() =>
                {
                    let name = if word == "--" {
                        words.next().context("缺少要重置的用户名")?
                    } else {
                        word
                    };
                    ensure!(
                        account::valid_username(&name),
                        "用户名须为 3–32 位字母、数字、下划线或连字符"
                    );
                    result.username = name;
                }
                _ => bail!("不支持的参数：{word}"),
            }
        }
        ensure!(
            [
                "",
                "help",
                "menu",
                "version",
                "setup",
                "access",
                "config",
                "https",
                "doctor",
                "cert-renew",
                "uninstall",
                "install",
                "update",
                "upgrade",
                "status",
                "start",
                "stop",
                "restart",
                "logs",
                "health",
                "backup",
                "import",
                "restore",
                "web-manager",
                "user",
                "reset-2fa"
            ]
            .contains(&result.action.as_str()),
            "未知操作"
        );
        if result.action == "reset-2fa" {
            result.user = Some(users::Action::ResetAuth {
                totp: true,
                passkeys: false,
            });
        }
        if result.action == "import" {
            ensure!(
                result.import.source.is_some() && !result.import.user.is_empty(),
                "import 需要源目录与 --user <用户名>"
            );
        }
        ensure!(
            result.action != "user" || result.user.is_some(),
            "缺少 user 子命令"
        );
        if result.action == "help" {
            result.user = None;
        }
        if let Some(action) = &result.user {
            ensure!(
                matches!(action, users::Action::List) == result.username.is_empty(),
                "请为账号操作指定一个用户名，user list 无需用户名"
            );
            match action {
                users::Action::TokenCreate { name, .. } => {
                    ensure!(!name.is_empty(), "请用 --name 指定令牌名称")
                }
                users::Action::TokenRevoke { all, id } => {
                    ensure!(*all != id.is_some(), "请指定 --all 或 --id <UUID> 其中一项")
                }
                _ => (),
            }
        }
        if seen.contains("--install-dir") {
            ensure!(
                result.action == "reset-2fa",
                "--install-dir 仅用于 reset-2fa"
            );
            ensure!(!seen.contains("--directory"), "重复指定安装目录");
        }
        ensure!(
            result.directory.is_absolute()
                && !result
                    .directory
                    .components()
                    .any(|c| matches!(c, Component::ParentDir)),
            "安装目录必须为不含 .. 的绝对路径"
        );
        result.directory = result.directory.components().collect();
        if let Some(v) = &result.version {
            ensure!(!v.starts_with('v'), "版本必须为 X.Y.Z");
            version(v)?;
        }
        ensure!(
            result.archive.is_none() || result.version.is_none(),
            "--archive 与 --version 不能同时使用"
        );
        let install = matches!(result.action.as_str(), "setup" | "install");
        let restoring = result.restore.is_some() || result.action == "restore";
        ensure!(
            result.restore.is_none() || install,
            "--restore 仅用于 setup 或 install"
        );
        ensure!(
            result.restore.is_none()
                || (result.project.is_none() && result.admin_username.is_none()),
            "恢复沿用备份中的 Compose 项目与管理员账号"
        );
        ensure!(
            result.data_dir.is_none()
                || install
                || matches!(result.action.as_str(), "config" | "restore"),
            "--data-dir 仅用于 setup、install、config 或 restore"
        );
        if let Some(domain) = &result.domain {
            let origin = format!("https://{domain}");
            ensure!(
                result.origin.as_ref().is_none_or(|s| s == &origin),
                "--origin 必须等于 {origin}"
            );
            result.origin = Some(origin);
        }
        let site_config = matches!(result.action.as_str(), "config" | "https");
        let has_acme_challenge_flag =
            result.dns_cloudflare.is_some() || result.cloudflare_token.is_some() || result.http01;
        ensure!(
            result.dns_cloudflare.is_none() || result.cloudflare_token.is_none(),
            "--dns-cloudflare 与 --cloudflare-token 不能同时使用"
        );
        ensure!(
            !result.http01
                || (result.dns_cloudflare.is_none() && result.cloudflare_token.is_none()),
            "--http01 不能与 Cloudflare DNS-01 参数同时使用"
        );
        ensure!(
            !result.daemon || result.action == "cert-renew",
            "--daemon 仅用于 cert-renew"
        );
        ensure!(
            !result.external_proxy || result.origin.is_some() || restoring,
            "--external-proxy 需要指定 --origin 或 --domain"
        );
        ensure!(
            !result.external_proxy || !has_acme_challenge_flag,
            "--external-proxy 不能与受管 HTTPS 验证参数同时使用"
        );
        ensure!(
            restoring || result.domain.is_some() || result.origin.is_none() || !has_acme_challenge_flag,
            "受管 HTTPS 验证参数需要配合 --domain（或直接用于已启用受管 HTTPS 的实例），不能只指定 --origin"
        );
        ensure!(
            restoring
                || result.action != "install"
                || !has_acme_challenge_flag
                || result.domain.is_some(),
            "install 指定证书验证参数时必须同时指定 --domain"
        );
        ensure!(
            (result.domain.is_none() && !has_acme_challenge_flag)
                || result.external_proxy
                || result.trust_proxy != Some(false),
            "受管 HTTPS 需要信任本机反代"
        );
        let upgrade = install || matches!(result.action.as_str(), "update" | "upgrade");
        ensure!(
            upgrade || (result.archive.is_none() && result.version.is_none()),
            "--archive／--version 仅用于安装或升级"
        );
        ensure!(
            result.backup.is_none() || matches!(result.action.as_str(), "backup" | "restore"),
            "--backup 仅用于 backup 或 restore"
        );
        ensure!(
            result.action != "restore" || result.backup.is_some(),
            "restore 必须指定 --backup <备份目录或 .tar>"
        );
        ensure!(
            (result.output.is_none() && !result.leave_stopped) || result.action == "backup",
            "--output 与 --leave-stopped 仅用于 backup"
        );
        if let Some(output) = &result.output {
            ensure!(
                output.extension().is_some_and(|s| s == "tar"),
                "--output 需要 .tar 后缀"
            );
            ensure!(
                result.backup.is_none() && result.keep.is_none(),
                "--output 不能与目录备份参数 --backup 或 --keep 同用"
            );
        }
        ensure!(
            result.keep.is_none() || result.action == "backup",
            "--keep 仅用于 backup"
        );
        ensure!(
            result.action != "https"
                || (result.port.is_none()
                    && result.contact.is_none()
                    && result.trust_proxy.is_none()),
            "https 子命令仅用于配置域名、验证方式与 Cloudflare 密钥；修改端口或联系地址请用 config"
        );
        ensure!(
            install
                || site_config
                || (result.action == "restore" && result.origin.is_none() && result.port.is_none()
                    && result.contact.is_none() && !result.http01)
                || (result.origin.is_none()
                    && result.port.is_none()
                    && result.contact.is_none()
                    && !has_acme_challenge_flag
                    && !result.external_proxy),
            "站点参数仅用于 setup、install、config 或 https；restore 支持 Cloudflare 凭据与 --external-proxy"
        );
        ensure!(
            install
                || (result.project.is_none()
                    && result.admin_username.is_none()
                    && !result.install_docker),
            "安装参数仅用于 setup 或 install"
        );
        ensure!(
            result.trust_proxy.is_none() || result.action == "config",
            "--trust-proxy 仅用于 config"
        );
        ensure!(
            !result.purge || result.action == "uninstall",
            "--purge 仅用于 uninstall"
        );
        Ok(result)
    }
}
fn installation_directory(executable: Option<&Path>) -> PathBuf {
    executable
        .and_then(Path::parent)
        .filter(|p| p.file_name().is_some_and(|n| n == "bin"))
        .and_then(Path::parent)
        .filter(|p| {
            p.join(setup::PENDING).is_file()
                || (p.join(".env").is_file()
                    && p.join("compose.yml").is_file()
                    && p.join("release.json").is_file())
        })
        .unwrap_or(Path::new("/opt/piccove"))
        .to_path_buf()
}
fn version(value: &str) -> Result<(u64, u64, u64)> {
    account::parse_version(value).context("版本必须为 X.Y.Z")
}
fn ordinary(path: &Path) -> Result<()> {
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) => {
                ensure!(
                    !m.file_type().is_symlink(),
                    "拒绝符号链接路径：{}",
                    p.display()
                );
                ensure!(
                    !(m.is_dir() && m.mode() & 0o002 != 0 && m.mode() & libc::S_ISVTX as u32 == 0),
                    "拒绝无 sticky 位的全局可写目录：{}",
                    p.display()
                );
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub(super) fn verify_root_owned_tree(root: &Path, allow_sticky: bool) -> Result<()> {
    ordinary(root)?;
    for p in root.ancestors() {
        let m = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            m.uid() == 0
                && (m.mode() & 0o022 == 0
                    || (allow_sticky && m.mode() & libc::S_ISVTX as u32 != 0)),
            "安装目录及其上级目录必须归属 root 且禁止非授权写入：{}",
            p.display()
        );
    }
    Ok(())
}
fn managed(name: &str) -> bool {
    let path = Path::new(name);
    !name.is_empty()
        && path.components().all(|p| matches!(p, Component::Normal(_)))
        && (matches!(
            name,
            "compose.yml"
                | "release.json"
                | "install.sh"
                | "piccove.sh"
                | "README.md"
                | "bin/piccove-api"
                | "bin/piccovectl"
        ) || name.starts_with("web/")
            || name.starts_with("deploy/")
            || name.starts_with("docs/"))
}
struct Runtime {
    cancelled: Arc<AtomicBool>,
}
fn compose_command(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("docker");
    cmd.args(["compose", "--project-directory"])
        .arg(root)
        .args(args)
        .env_remove(data_dir::ENV)
        .current_dir(root);
    cmd
}
fn temp_root() -> PathBuf {
    std::env::var_os("TMPDIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"))
}
impl Runtime {
    fn new() -> Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, cancelled.clone())?;
        }
        Ok(Self { cancelled })
    }
    // External tools run in an owned process group; output stays in a task-owned temporary file.
    fn command(
        &self,
        cmd: &mut Command,
        input: Option<File>,
        output: Option<&Path>,
        timeout: u64,
    ) -> Result<String> {
        let temporary = tempfile::NamedTempFile::new_in(temp_root())?;
        let stdout = match output {
            Some(p) => OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(p)?,
            None => temporary.reopen()?,
        };
        cmd.stdin(input.map_or_else(Stdio::null, Stdio::from))
            .stdout(stdout)
            .stderr(Stdio::inherit());
        ensure!(self.execute(cmd, Some(timeout))?, "操作已中断");
        if output.is_some() {
            Ok(String::new())
        } else {
            let bytes = fs::read(temporary.path())?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
    }

    fn stream(&self, cmd: &mut Command, follow: bool) -> Result<()> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        self.execute(cmd, (!follow).then_some(600)).map(|_| ())
    }

    // A cancelled foreground stream ends normally; a cancelled mutation must report failure.
    fn execute(&self, cmd: &mut Command, timeout: Option<u64>) -> Result<bool> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let label = cmd.get_program().to_string_lossy().into_owned();
        let mut child = cmd.process_group(0).spawn()?;
        let pid = child.id() as i32;
        let start = Instant::now();
        let result = loop {
            if self.cancelled.load(Ordering::Relaxed) {
                break Ok(None);
            }
            match child.try_wait() {
                Ok(Some(s)) => break Ok(Some(s)),
                Err(e) => break Err(e.into()),
                _ => (),
            }
            if timeout.is_some_and(|s| start.elapsed() > Duration::from_secs(s)) {
                break Err(anyhow::anyhow!("{label} 执行超时"));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let status = match result {
            Ok(Some(status)) => status,
            interrupted => {
                // Keep the group leader unreaped until the last signal so its PID cannot be reused.
                for signal in [libc::SIGTERM, libc::SIGKILL] {
                    if unsafe { libc::kill(-pid, signal) } == -1 {
                        let e = io::Error::last_os_error();
                        if e.raw_os_error() == Some(libc::ESRCH) {
                            break;
                        }
                        return Err(e).with_context(|| format!("终止 {label} 进程组 {pid} 失败"));
                    }
                    if signal == libc::SIGTERM {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
                child.wait().with_context(|| format!("回收 {label} 失败"))?;
                return interrupted.map(|_| false);
            }
        };
        ensure!(
            status.success(),
            "{label} 执行失败（{status}）；请检查上方错误"
        );
        Ok(true)
    }
    fn docker(&self, args: &[&str]) -> Result<String> {
        self.command(Command::new("docker").args(args), None, None, 120)
    }
    fn compose(&self, root: &Path, args: &[&str], output: Option<&Path>) -> Result<String> {
        self.compose_timeout(root, args, output, 600)
    }
    fn compose_timeout(
        &self,
        root: &Path,
        args: &[&str],
        output: Option<&Path>,
        timeout: u64,
    ) -> Result<String> {
        self.command(&mut compose_command(root, args), None, output, timeout)
    }
}
fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(300))
        .user_agent("piccovectl")
        .build()?)
}
fn download(url: &str, path: &Path, limit: u64) -> Result<()> {
    let mut response = client()?
        .get(url)
        .send()?
        .error_for_status()?
        .take(limit + 1);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    ensure!(
        io::copy(&mut response, &mut file)? <= limit,
        "下载文件超出大小限制"
    );
    Ok(())
}
fn fetch(work: &Path, selected: Option<&str>) -> Result<PathBuf> {
    let tag = match selected {
        Some(v) => {
            version(v)?;
            format!("v{}", v.trim_start_matches('v'))
        }
        None => {
            let response = client()?
                .get("https://api.github.com/repos/dovetaill/PicCove/releases/latest")
                .send()?
                .error_for_status()?;
            let mut bytes = Vec::new();
            response.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 1024 * 1024, "Release 元数据过大");
            let data: Value = serde_json::from_slice(&bytes)?;
            ensure!(
                data["draft"] == false && data["prerelease"] == false,
                "不是稳定 Release"
            );
            let tag = data["tag_name"].as_str().context("Release 缺少 tag")?;
            version(tag)?;
            tag.to_string()
        }
    };
    let name = account::Arch::current()
        .context("不支持当前架构")?
        .archive_name(tag.trim_start_matches('v'));
    println!("下载 GitHub Release {tag}…");
    download(
        &format!("{REPO}/releases/download/{tag}/SHA256SUMS"),
        &work.join("SHA256SUMS"),
        65536,
    )?;
    download(
        &format!("{REPO}/releases/download/{tag}/{name}"),
        &work.join(&name),
        512 * 1024 * 1024,
    )?;
    Ok(work.join(name))
}
fn with_bundle<T>(
    args: &Args,
    use_bundle: impl FnOnce(&Path, &Manifest) -> Result<T>,
) -> Result<T> {
    let work = tempfile::Builder::new()
        .prefix("piccove-download-")
        .tempdir_in(temp_root())?;
    let archive = match &args.archive {
        Some(p) => p.canonicalize().context("本地发行包不存在或不可读")?,
        None => fetch(work.path(), args.version.as_deref())?,
    };
    let (bundle, manifest) = unpack(&archive, &work.path().join("stage"))?;
    use_bundle(&bundle, &manifest)
}
fn unpack(archive: &Path, destination: &Path) -> Result<(PathBuf, Manifest)> {
    ordinary(archive)?;
    let name = archive
        .file_name()
        .context("发行包名称无效")?
        .to_string_lossy();
    let sums = fs::read_to_string(archive.with_file_name("SHA256SUMS"))?;
    let mut matches = sums.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let checksum = fields.next()?;
        let file = fields.next()?;
        (file.strip_prefix('*').unwrap_or(file) == name).then_some((checksum, fields.next()))
    });
    let (expected, extra) = matches.next().context("SHA256SUMS 缺少发行包条目")?;
    ensure!(
        extra.is_none()
            && matches.next().is_none()
            && expected.eq_ignore_ascii_case(&digest(archive)?),
        "发行包 SHA-256 不匹配或清单条目无效"
    );
    let root = name.strip_suffix(".tar.gz").context("发行包名称无效")?;
    let arch = account::Arch::current().context("不支持当前架构")?;
    let v = root
        .strip_prefix("piccove-v")
        .and_then(|s| s.split_once('-'))
        .context("发行包名称无效")?
        .0;
    version(v)?;
    ensure!(arch.archive_name(v) == name, "发行包名称或架构无效");
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    let mut seen = BTreeSet::new();
    let mut size = 0u64;
    for item in tar.entries()? {
        let mut item = item?;
        let path = item.path()?.into_owned();
        ensure!(
            path.components().all(|c| matches!(c, Component::Normal(_))),
            "发行包含不安全路径"
        );
        let relative = path.strip_prefix(root).context("发行包有多个根目录")?;
        let text = relative.to_str().context("发行包路径不是 UTF-8")?;
        let kind = item.header().entry_type();
        ensure!(kind.is_file() || kind.is_dir(), "发行包含链接或特殊文件");
        ensure!(
            seen.insert(path.clone()) && seen.len() < 100000,
            "发行包路径重复或过多"
        );
        size = size.checked_add(item.size()).context("发行包过大")?;
        ensure!(size < 2 * 1024 * 1024 * 1024, "发行包过大");
        ensure!(item.header().mode()? & 0o7000 == 0, "发行包含特殊权限");
        let dest = destination.join(&path);
        if kind.is_dir() {
            ensure!(
                text.is_empty()
                    || ["bin", "web", "deploy", "docs"]
                        .iter()
                        .any(|prefix| text == *prefix || text.starts_with(&format!("{prefix}/"))),
                "发行包含未授权目录"
            );
            fs::create_dir_all(&dest)?;
            continue;
        }
        ensure!(managed(text), "发行包含未授权路径：{text}");
        fs::create_dir_all(dest.parent().unwrap())?;
        let mode = if text.starts_with("bin/") || matches!(text, "piccove.sh" | "install.sh") {
            0o755
        } else {
            0o644
        };
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(mode)
            .open(dest)?;
        io::copy(&mut item, &mut output)?;
        output.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    let bundle = destination.join(root);
    let manifest: Manifest = serde_json::from_slice(&fs::read(bundle.join("release.json"))?)?;
    ensure!(
        manifest.version == v && manifest.target == arch.musl_target() && !manifest.dirty,
        "发行元数据无效或是未提交工作区构建"
    );
    ensure!(
        manifest.commit.len() == 40 && manifest.commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "发行提交无效"
    );
    for n in [
        "bin/piccove-api",
        "bin/piccovectl",
        "web/index.html",
        "compose.yml",
        "deploy/nginx.conf",
        "deploy/Dockerfile.api",
        "deploy/Dockerfile.web",
    ] {
        ensure!(manifest.files.contains_key(n), "发行包缺少 {n}");
    }
    for (n, hash) in &manifest.files {
        ensure!(managed(n) && n != "release.json", "文件清单路径不安全");
        ensure!(digest(&bundle.join(n))? == *hash, "文件校验失败：{n}");
    }
    let actual = files(&bundle)?;
    ensure!(
        actual.len() == manifest.files.len() + 1
            && actual
                .keys()
                .all(|n| n == "release.json" || manifest.files.contains_key(n)),
        "发行文件清单不完整"
    );
    Ok((bundle, manifest))
}
fn files(root: &Path) -> Result<BTreeMap<String, String>> {
    fn walk(root: &Path, path: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
        for entry in fs::read_dir(path)? {
            let p = entry?.path();
            let m = fs::symlink_metadata(&p)?;
            ensure!(
                !m.file_type().is_symlink(),
                "拒绝目录内链接：{}",
                p.display()
            );
            if m.is_dir() {
                walk(root, &p, out)?;
            } else {
                ensure!(m.is_file(), "不是普通文件");
                out.insert(
                    p.strip_prefix(root)?
                        .to_str()
                        .context("非 UTF-8 路径")?
                        .to_string(),
                    digest(&p)?,
                );
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out)?;
    Ok(out)
}
const CORE: &[&str] = &["compose.yml", ".env", "bin/piccove-api", "release.json"];
fn core_files(root: &Path) -> Result<()> {
    ordinary(root)?;
    for p in CORE {
        ordinary(&root.join(p))?;
        ensure!(root.join(p).is_file(), "不是完整安装：{p}");
    }
    Ok(())
}
fn config(rt: &Runtime, root: &Path) -> Result<Value> {
    core_files(root)?;
    owned_compose(rt, root)
}
fn owned_compose(rt: &Runtime, root: &Path) -> Result<Value> {
    let c: Value =
        serde_json::from_str(&rt.compose(root, &["config", "--format", "json"], None)?)?;
    let services = c["services"].as_object().context("无服务配置")?;
    ensure!(
        services.len() == 3
            && ["api", "web", "postgres"]
                .iter()
                .all(|s| services.contains_key(*s)),
        "服务配置不属于 PicCove"
    );
    let project = c["name"].as_str().context("缺少 Compose 项目名")?;
    for id in rt
        .docker(&[
            "ps",
            "-aq",
            "--filter",
            &format!("label=com.docker.compose.project={project}"),
        ])?
        .lines()
    {
        let owner = rt.docker(&[
            "inspect",
            "--format",
            "{{index .Config.Labels \"com.docker.compose.project.working_dir\"}}",
            id,
        ])?;
        ensure!(
            Path::new(owner.trim()).canonicalize()? == root.canonicalize()?,
            "同名 Compose 项目属于其他安装目录"
        );
    }
    Ok(c)
}
struct ExclusiveLock(File);

impl ExclusiveLock {
    fn acquire(file: File) -> io::Result<Self> {
        fs2::FileExt::try_lock_exclusive(&file)?;
        Ok(Self(file))
    }
}

impl Drop for ExclusiveLock {
    fn drop(&mut self) {
        // A child between fork and exec can still hold a duplicate of this open file description.
        if let Err(e) = fs2::FileExt::unlock(&self.0) {
            eprintln!("释放排他文件锁失败：{e}");
        }
    }
}

fn lock(root: &Path, action: &str) -> Result<ExclusiveLock> {
    let path = root.join(".piccove-ops.lock");
    ordinary(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "安装锁不是普通文件");
    let guard = ExclusiveLock::acquire(file).context("已有运维任务正在执行")?;
    ensure!(
        matches!(action, "config" | "stop") || !root.join(data_dir::PENDING).try_exists()?,
        "上次切盘尚未收尾，请执行 piccovectl config 接续验收或回滚"
    );
    ensure!(
        matches!(action, "restore" | "setup --restore" | "stop")
            || !root.join(restore::PENDING).try_exists()?,
        "上次恢复尚未收尾，请使用原恢复命令完成回滚或清理"
    );
    if matches!(
        action,
        "start" | "restart" | "config" | "https" | "update" | "upgrade" | "restore"
    ) && root.join(setup::PENDING).try_exists()?
    {
        let pending: Value = serde_json::from_reader(File::open(root.join(setup::PENDING))?)?;
        ensure!(
            pending.get("restore").is_none() || pending["data_restored"] == true,
            "裸机恢复尚未验收，请用原 setup --restore 命令继续"
        );
    }
    ensure!(
        action == "uninstall" || !root.join(operations::UNINSTALL_PENDING).try_exists()?,
        "上次卸载尚未收尾，请按原模式再次执行 uninstall"
    );
    ensure!(
        !matches!(action, "config" | "https" | "start" | "restart")
            || !root.join(UPDATE_PENDING).try_exists()?,
        "升级未完成，拒绝启动；请先执行 update 继续升级"
    );
    Ok(guard)
}
fn health(rt: &Runtime, root: &Path) -> Result<()> {
    health_with_config(root, &config(rt, root)?)
}
fn local_web_origin(c: &Value) -> Result<String> {
    let published = &c["services"]["web"]["ports"][0]["published"];
    let port: u16 = published
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .or_else(|| published.as_str().and_then(|s| s.parse().ok()))
        .context("本机监听端口缺失或无效")?;
    Ok(format!("http://127.0.0.1:{port}"))
}
fn health_with_config(root: &Path, c: &Value) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .no_proxy()
        .build()?;
    let origin = local_web_origin(c)?;
    ensure!(
        client
            .get(format!("{origin}/api/health"))
            .send()?
            .error_for_status()?
            .text()?
            == "ok",
        "API 不健康"
    );
    let response = client.get(format!("{origin}/api/v1/settings")).send()?;
    ensure!(
        response.status().is_success(),
        "读取 API 设置失败，HTTP {}",
        response.status()
    );
    let settings: Value = response.json()?;
    ensure!(
        settings["private_images"] == true,
        "API 设置或数据库读取异常"
    );
    let html = client
        .get(format!("{origin}/"))
        .send()?
        .error_for_status()?
        .text()?;
    ensure!(html.contains("PicCove"), "网页入口无效");
    let mut count = 0;
    for part in html.split('"') {
        if part.starts_with("/assets/") {
            ensure!(
                Path::new(part.trim_start_matches('/'))
                    .components()
                    .all(|p| matches!(p, Component::Normal(_))),
                "资源路径无效"
            );
            let data = client
                .get(format!("{origin}{part}"))
                .send()?
                .error_for_status()?
                .bytes()?;
            ensure!(
                data.as_ref()
                    == fs::read(root.join("web").join(part.trim_start_matches('/')))?.as_slice(),
                "资源传输不完整：{part}"
            );
            count += 1;
        }
    }
    ensure!(count >= 2, "网页缺少 JS/CSS");
    println!("本机 API、网页及 JS/CSS 完整传输检查通过。");
    Ok(())
}
fn confirm(rt: &Runtime, args: &Args) -> Result<()> {
    if args.yes {
        return Ok(());
    }
    if matches!(args.action.as_str(), "update" | "upgrade") {
        println!("升级成功后不保留历史程序版本，也不自动备份；需要备份请先执行 backup。");
    }
    let mut terminal = terminal::Terminal::open()?;
    write!(terminal.output, "确认继续？[y/N]：")?;
    loop {
        match terminal.key(&rt.cancelled)? {
            terminal::Key::Character(b'y' | b'Y') => {
                println!("y");
                break;
            }
            terminal::Key::Character(b'n' | b'N') | terminal::Key::Enter => bail!("已取消"),
            terminal::Key::Exit => bail!("操作已中断"),
            _ => (),
        }
    }
    Ok(())
}
fn create_program_dirs(path: &Path) -> Result<()> {
    ordinary(path)?;
    if path.exists() {
        ensure!(path.is_dir(), "目标不是目录");
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        create_program_dirs(parent)?;
    }
    fs::create_dir(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}
fn check_replacement(dest: &Path) -> Result<Option<fs::Metadata>> {
    ordinary(dest)?;
    let m = match fs::metadata(dest) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        m.is_file() && m.nlink() == 1 && m.mode() & 0o7000 == 0,
        "目标不是独立普通文件：{}",
        dest.display()
    );
    let path = std::ffi::CString::new(dest.as_os_str().as_encoded_bytes())?;
    let count = unsafe { libc::listxattr(path.as_ptr(), std::ptr::null_mut(), 0) };
    if count == -1 {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("读取扩展属性失败：{}", dest.display()));
    }
    ensure!(
        count == 0,
        "拒绝在替换时丢失 ACL／扩展属性：{}",
        dest.display()
    );
    Ok(Some(m))
}

fn atomic_write(
    dest: &Path,
    new_mode: u32,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let previous = check_replacement(dest)?;
    let mode = previous.as_ref().map_or(new_mode, |m| m.mode() & 0o777);
    write_replacement(dest, previous.as_ref(), mode, write)
}

fn write_replacement(
    dest: &Path,
    previous: Option<&fs::Metadata>,
    mode: u32,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let parent = dest.parent().context("目标文件无父目录")?;
    if previous.is_none() {
        create_program_dirs(parent)?;
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    write(temp.as_file_mut())?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    if let Some(m) = previous {
        if (m.uid() != unsafe { libc::geteuid() }
            || m.gid() != unsafe { libc::getegid() }
            || temp.as_file().metadata()?.gid() != m.gid())
            && unsafe { libc::fchown(temp.as_file().as_raw_fd(), m.uid(), m.gid()) } == -1
        {
            return Err(io::Error::last_os_error())
                .with_context(|| format!("保留文件属主失败：{}", dest.display()));
        }
    }
    temp.as_file().sync_all()?;
    if previous.is_some() {
        temp.persist(dest)?;
    } else {
        temp.persist_noclobber(dest)?;
    }
    Ok(())
}

fn replace(source: &Path, dest: &Path) -> Result<()> {
    let mut input = File::open(source)?;
    atomic_write(dest, input.metadata()?.mode() & 0o777, |out| {
        io::copy(&mut input, out)?;
        Ok(())
    })
}

const UPDATE_PENDING: &str = ".piccove-update-pending.json";
const COMMAND_LINK: &str = "/usr/local/bin/piccovectl";

// Resolve relative symlink targets against the link directory as the kernel would.
fn link_target(link: &Path) -> Result<Option<PathBuf>> {
    match fs::symlink_metadata(link) {
        Ok(m) if m.is_symlink() => {
            let target = link.parent().unwrap().join(fs::read_link(link)?);
            Ok(Some(if target.try_exists()? {
                target.canonicalize()?
            } else {
                target
            }))
        }
        Ok(_) => Ok(Some(link.to_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn command_slot(root: &Path, link: &Path) -> Result<Option<PathBuf>> {
    ordinary(link.parent().unwrap())?;
    let target = link_target(link)?;
    if let Some(path) = &target {
        let own = root.join("bin/piccovectl");
        if *path != own && root == Path::new("/opt/piccove") {
            ensure!(
                path.ends_with("bin/piccovectl")
                    && path.is_file()
                    && path
                        .parent()
                        .and_then(Path::parent)
                        .is_some_and(
                            |p| p.join("release.json").is_file() && p.join("compose.yml").is_file()
                        ),
                "{} 已被其他程序占用",
                link.display()
            );
        }
    }
    Ok(target)
}
fn link_command(root: &Path, link: &Path) -> Result<()> {
    create_program_dirs(link.parent().unwrap())?;
    let own = root.join("bin/piccovectl");
    match symlink(&own, link) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let target =
                command_slot(root, link)?.context("全局命令链接在注册期间发生变化，请重试")?;
            if target != own {
                println!("全局命令已被占用，本实例请使用 {}", own.display());
            }
        }
        Err(e) => return Err(e).context("创建全局 piccovectl 链接失败"),
    }
    Ok(())
}

fn build_images(rt: &Runtime, project_dir: &Path) -> Result<()> {
    println!("构建运行镜像…");
    let docker_cfg = tempfile::tempdir_in(temp_root())?;
    rt.command(
        compose_command(project_dir, &["build", "api", "web"])
            .env("DOCKER_CONFIG", docker_cfg.path())
            .env_remove("BUILDX_BUILDER"),
        None,
        None,
        600,
    )?;
    Ok(())
}
fn old_images(rt: &Runtime, root: &Path) -> Result<BTreeSet<String>> {
    let mut result = BTreeSet::new();
    for service in ["api", "web"] {
        for id in rt.compose(root, &["ps", "-aq", service], None)?.lines() {
            result.insert(
                rt.docker(&["inspect", "--format", "{{.Image}}", id])?
                    .trim()
                    .to_string(),
            );
        }
    }
    Ok(result)
}
fn prune_images(rt: &Runtime, old: &BTreeSet<String>) -> Result<()> {
    let existing = rt.docker(&["image", "ls", "--no-trunc", "-q"])?;
    for id in old {
        if !existing.lines().any(|line| line.trim() == id) {
            continue;
        }
        if !rt
            .docker(&["ps", "-aq", "--filter", &format!("ancestor={id}")])?
            .trim()
            .is_empty()
        {
            continue;
        }
        let info: Value = serde_json::from_str(&rt.docker(&["image", "inspect", id])?)?;
        if info[0]["RepoTags"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            println!("保留仍有标签引用的镜像 {id}");
            continue;
        }
        rt.docker(&["image", "rm", id])?;
    }
    Ok(())
}
fn update(
    rt: &Runtime,
    args: &Args,
    bundle: &Path,
    new: &Manifest,
    manager: &service::Service,
) -> Result<()> {
    let root = &args.directory;
    let _lock = lock(root, &args.action)?;
    let compose = config(rt, root)?;
    let pending = root.join(UPDATE_PENDING);
    let resuming = check_replacement(&pending)?.is_some();
    let target = version(&new.version)?;
    let old = match serde_json::from_slice::<Manifest>(&fs::read(root.join("release.json"))?) {
        Ok(old) => Some(old),
        Err(e) if resuming => {
            eprintln!("原 release.json 无法解析（{e}），将核验挂起记录以恢复。");
            None
        }
        Err(e) => return Err(e).context("原 release.json 损坏"),
    };
    if let Some(old) = &old {
        let installed = version(&old.version)?;
        ensure!(target >= installed, "拒绝降级，以免旧认证接口绕过二步验证");
        if target == installed {
            ensure!(new.commit == old.commit, "相同版本提交不一致");
            if !resuming {
                https::refresh_media_proxy(rt, Path::new("/"), root)?;
                println!("已是 {}，无需升级。", new.version);
                return manager.handoff(rt, root);
            }
        }
    }
    let mut old_files: BTreeMap<String, String>;
    let mut metadata: BTreeMap<String, Value> = BTreeMap::new();
    let images: BTreeSet<String>;
    let from;
    if resuming {
        let mut record: Value =
            serde_json::from_slice(&fs::read(&pending)?).context("上次升级记录损坏")?;
        let to = record["to"].as_str().context("上次升级记录缺少目标版本")?;
        let pending_version = version(to)?;
        ensure!(
            target >= pending_version,
            "不能恢复到挂起目标 {to} 之前的版本"
        );
        if target == pending_version {
            if let Some(commit) = record["commit"].as_str() {
                ensure!(commit == new.commit, "相同版本提交不一致");
            }
        }
        old_files = serde_json::from_value(record["old_files"].take())
            .context("升级记录 old_files 损坏")?;
        images = serde_json::from_value(record["old_images"].take())
            .context("升级记录 old_images 损坏")?;
        metadata = serde_json::from_value(record["metadata_before"].take())
            .context("升级记录 metadata_before 损坏")?;
        ensure!(
            images.iter().all(|id| id
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))),
            "升级记录含无效镜像 ID"
        );
        from = record["from"].take();
        println!("复用上次升级前的快照，继续升级到 {}。", new.version);
    } else {
        let old = old.unwrap();
        from = json!(old.version);
        old_files = old.files;
        if old_files.is_empty() {
            // Older releases only have identifiable immutable assets and known legacy scripts.
            if root.join("web/assets").is_dir() {
                for (n, h) in files(&root.join("web/assets"))? {
                    old_files.insert(format!("web/assets/{n}"), h);
                }
            }
            for (n, hash) in LEGACY_FILES {
                let p = root.join(n);
                ordinary(&p)?;
                if p.is_file() && digest(&p)? == hash {
                    old_files.insert(n.into(), hash.into());
                }
            }
        }
        images = old_images(rt, root)?;
    }
    command_slot(root, Path::new(COMMAND_LINK))?;
    let program_path = |n: &str| {
        managed(n)
            || LEGACY_FILES
                .iter()
                .any(|(name, hash)| n == *name && old_files.get(n).is_some_and(|h| h == hash))
    };
    for (n, hash) in &old_files {
        ensure!(
            program_path(n) && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "现有清单含无效文件：{n}"
        );
    }
    let names: BTreeSet<&str> = new
        .files
        .keys()
        .chain(old_files.keys())
        .map(String::as_str)
        .chain(["release.json", ".env"])
        .collect();
    for name in names {
        let path = root.join(name);
        let before = if name == ".env" {
            Some(fs::metadata(path)?)
        } else {
            check_replacement(&path)?
        };
        if let Some(m) = before {
            if !resuming {
                metadata.insert(name.into(), json!({"device":m.dev(),"inode":m.ino(),"uid":m.uid(),"gid":m.gid(),"mode":m.mode(),"ctime":m.ctime()}));
            }
        }
    }
    if resuming {
        for n in metadata.keys() {
            ensure!(
                n == ".env" || program_path(n),
                "升级记录含无效文件路径：{n}"
            );
        }
        verify_update_metadata(root, &metadata).context("升级前快照与现场不一致")?;
    }
    confirm(rt, args)?;
    // Compose falls back to the directory name when the deployment has no explicit project name.
    let project_bundle = bundle.with_file_name(compose["name"].as_str().unwrap());
    fs::rename(bundle, &project_bundle).context("准备与当前 Compose 项目同名的候选目录")?;
    let bundle = project_bundle.as_path();
    let mut staged = Vec::new();
    for name in [".env", "compose.override.yml", setup::VOLUME_LAYER] {
        let source = root.join(name);
        ordinary(&source)?;
        if name != ".env" && !source.try_exists()? {
            continue;
        }
        let mut file = tempfile::Builder::new()
            .prefix(name)
            .rand_bytes(0)
            .tempfile_in(bundle)?;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        io::copy(&mut File::open(source)?, &mut file)?;
        staged.push(file);
    }
    let build = build_images(rt, bundle);
    for file in staged {
        file.close().context("清理候选目录的临时部署配置失败")?;
    }
    build.context("候选镜像预构建失败")?;
    atomic_write(&pending, 0o600, |file| {
        serde_json::to_writer_pretty(
            file,
            &json!({"from":from,"to":new.version,"commit":new.commit,"old_images":images,"old_files":old_files,"metadata_before":metadata}),
        )?;
        Ok(())
    })?;
    let outcome = (|| -> Result<()> {
        rt.compose(root, &["stop", "api", "web"], None)?;
        for n in new.files.keys() {
            replace(&bundle.join(n), &root.join(n))?;
        }
        rt.compose(root, &["up", "-d", "--wait", "--wait-timeout", "120"], None)?;
        health(rt, root)
    })();
    if let Err(e) = outcome {
        let cleanup = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        if let Err(stop) = cleanup.compose(root, &["stop", "api", "web"], None) {
            eprintln!("停止失败：{stop:#}");
        }
        bail!(
            "升级未完成：{e:#}。保留 {}；修复后用相同或更高版本继续升级。",
            pending.display()
        );
    }
    replace(&bundle.join("release.json"), &root.join("release.json"))?;
    link_command(root, Path::new(COMMAND_LINK))?;
    verify_update_metadata(root, &metadata)?;
    fs::remove_file(&pending)?;
    for (n, hash) in &old_files {
        if new.files.contains_key(n) {
            continue;
        }
        let path = root.join(n);
        let remove = (|| -> Result<()> {
            if path.try_exists()? {
                ensure!(digest(&path)? == *hash, "旧程序文件已被修改，保留现场");
                fs::remove_file(&path)?;
            }
            Ok(())
        })();
        if let Err(e) = remove {
            eprintln!("警告：新版本已生效，旧文件 {n} 清理失败：{e:#}");
        }
    }
    if let Err(e) = prune_images(rt, &images) {
        eprintln!("警告：新版本已生效，但旧镜像清理未完全完成：{e:#}");
    }
    manager
        .handoff(rt, root)
        .context("应用升级已完成，管理服务交接失败；可再次执行 update 重试")?;
    https::refresh_media_proxy(rt, Path::new("/"), root)
        .context("应用升级已完成，受管 Nginx 站点更新失败；可再次执行 update 重试")?;
    println!("升级到 {} 完成，未创建自动备份。", new.version);
    Ok(())
}
fn verify_update_metadata(root: &Path, metadata: &BTreeMap<String, Value>) -> Result<()> {
    for (n, before) in metadata {
        let m =
            fs::symlink_metadata(root.join(n)).with_context(|| format!("核验升级前文件 {n}"))?;
        ensure!(
            before["uid"] == m.uid() && before["gid"] == m.gid() && before["mode"] == m.mode(),
            "文件属主或权限变化：{n}"
        );
    }
    Ok(())
}
const UPLOADS: &str = "/data/uploads";
const MODELS: &str = "/data/models";
const MODELS_ARCHIVE: &str = "models.tar.gz";

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct StorageLocation {
    id: uuid::Uuid,
    path: Option<String>,
    #[serde(default = "legacy_local")]
    kind: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    has_credentials: bool,
    #[serde(default, skip_serializing)]
    identity: Option<String>,
}
fn legacy_local() -> String {
    "local".into()
}
impl StorageLocation {
    fn local_path(&self) -> Option<&str> {
        self.path.as_deref().filter(|_| self.kind == "local")
    }
    fn external_path(&self) -> Option<&str> {
        self.local_path().filter(|p| *p != UPLOADS)
    }
    fn archive_name(&self) -> Option<String> {
        self.local_path().map(|p| {
            if p == UPLOADS {
                "images.tar.gz".to_owned()
            } else {
                format!("storage-{}.tar.gz", self.id)
            }
        })
    }
}

fn storage_locations(
    rt: &Runtime,
    root: &Path,
    database: &str,
) -> Result<Option<Vec<StorageLocation>>> {
    match postgres_database(
        rt,
        root,
        database,
        "SELECT to_regclass('public.storage_locations') IS NOT NULL",
    )?
    .trim()
    {
        "f" => return Ok(None),
        "t" => (),
        _ => bail!("无法确认 storage_locations 表是否存在"),
    }
    // to_jsonb also reads pre-0015 databases, where every registered volume was local.
    let sql = "SELECT COALESCE(json_agg(s),'[]') FROM (SELECT l.id,l.path,l.identity,
        COALESCE(to_jsonb(l)->>'kind','local') AS kind,to_jsonb(l)->>'name' AS name,
        (to_jsonb(l)->>'credentials_cipher') IS NOT NULL AS has_credentials
        FROM storage_locations l ORDER BY l.created_at,l.id) s";
    Ok(Some(serde_json::from_str(&postgres_database(
        rt, root, database, sql,
    )?)?))
}
fn backup_locations(rt: &Runtime, root: &Path) -> Result<Vec<StorageLocation>> {
    let locations = storage_locations(rt, root, "piccove")?;
    let registered = if locations.is_some() {
        "AND NOT EXISTS(SELECT 1 FROM storage_locations s WHERE s.path=i.path AND COALESCE(to_jsonb(s)->>'kind','local')='local')"
    } else {
        ""
    };
    let sql=format!("SELECT count(*) FROM (SELECT to_jsonb(i)->>'storage_root' AS path FROM images i WHERE to_jsonb(i)->>'storage_id' IS NULL) i
        WHERE path <> '/data/uploads' AND path NOT LIKE '/data/uploads/%' {registered}");
    let missing: u64 = postgres_stdin(rt, root, &sql)?.trim().parse()?;
    ensure!(
        missing == 0,
        "有 {missing} 张图片位于未登记的外部存储目录，无法完整备份"
    );
    Ok(locations.unwrap_or_default())
}

fn run_api(
    rt: &Runtime,
    root: &Path,
    entrypoint: &str,
    args: &[&str],
    input: Option<File>,
    output: Option<&Path>,
    timeout: u64,
) -> Result<String> {
    let name = format!("piccove-ops-{}", uuid::Uuid::new_v4().simple());
    run_named_api(
        rt,
        root,
        &name,
        (&[], entrypoint, args),
        input,
        output,
        timeout,
    )
}

fn remove_api_container(rt: &Runtime, name: &str) -> Result<()> {
    let ids = rt.docker(&["ps", "-aq", "--filter", &format!("name=^/{name}$")])?;
    if !ids.trim().is_empty() {
        rt.docker(&["rm", "-f", ids.trim()])?;
    }
    Ok(())
}

fn run_named_api(
    rt: &Runtime,
    root: &Path,
    name: &str,
    (options, entrypoint, args): (&[&str], &str, &[&str]),
    input: Option<File>,
    output: Option<&Path>,
    timeout: u64,
) -> Result<String> {
    let mut command = vec!["run", "--rm", "--no-deps", "-T", "--name", name];
    command.extend_from_slice(options);
    command.extend(["--entrypoint", entrypoint, "api"]);
    command.extend_from_slice(args);
    let result = rt.command(&mut compose_command(root, &command), input, output, timeout);
    if let Err(error) = &result {
        // Killing the Docker client need not terminate a one-off container already accepted by the daemon.
        let cleanup = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        remove_api_container(&cleanup, name)
            .with_context(|| format!("{error:#}；清理临时容器 {name} 失败"))?;
    }
    result
}

fn rotate_backups(dest: &Path, keep: usize) -> Result<()> {
    let mut others = Vec::new();
    'candidate: for entry in fs::read_dir(dest.parent().unwrap())? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if path == dest
            || !entry.file_type()?.is_dir()
            || !(name.starts_with(b"manual-") || name.starts_with(b"auto-"))
        {
            continue;
        }
        // SHA256SUMS alone also occurs in unrelated release and download directories.
        for name in ["SHA256SUMS", "database.dump", "images.tar.gz"] {
            match fs::symlink_metadata(path.join(name)) {
                Ok(m) if m.is_file() => (),
                Ok(_) => continue 'candidate,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue 'candidate,
                Err(e) => return Err(e.into()),
            }
        }
        others.push(path);
    }
    fn sort_key(path: &Path) -> (&[u8], &[u8]) {
        let bytes = path.file_name().map_or(&b""[..], |n| n.as_encoded_bytes());
        let suffix = bytes
            .strip_prefix(b"manual-")
            .or_else(|| bytes.strip_prefix(b"auto-"))
            .unwrap_or(bytes);
        (suffix, bytes)
    }
    others.sort_unstable_by(|a, b| sort_key(b).cmp(&sort_key(a)));
    for path in others.into_iter().skip(keep - 1) {
        fs::remove_dir_all(&path).with_context(|| format!("删除旧备份失败：{}", path.display()))?;
    }
    Ok(())
}

fn backup_destination(args: &Args, data: Option<&Path>, project: &str) -> Result<PathBuf> {
    if let Some(output) = &args.output {
        return Ok(std::path::absolute(output)?);
    }
    if let Some(dir) = &args.backup {
        return Ok(dir.clone());
    }
    let base = match data {
        Some(dir) => dir
            .parent()
            .context("图片数据目录缺少父目录")?
            .join("backups")
            .join(project),
        None => PathBuf::from("/var/backups/piccove"),
    };
    Ok(base.join(format!(
        "manual-{}",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    )))
}

fn check_backup_destination(dest: &Path, root: &Path, sources: &[PathBuf]) -> Result<()> {
    ensure!(
        dest.is_absolute()
            && !dest.components().any(|c| c == Component::ParentDir)
            && !dest.starts_with(root),
        "备份目标必须是安装目录外的绝对路径"
    );
    ordinary(dest)?;
    for source in sources {
        let path = source
            .canonicalize()
            .with_context(|| format!("无法解析存储挂载源 {}", source.display()))?;
        ensure!(
            !dest.starts_with(&path),
            "备份目标位于存储挂载源 {} 内",
            path.display()
        );
    }
    ensure!(!dest.try_exists()?, "备份目标已存在：{}", dest.display());
    Ok(())
}

fn backup_mount_sources(rt: &Runtime, compose: &Value) -> Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    let mut volumes = BTreeSet::new();
    for service in compose["services"]
        .as_object()
        .context("缺少 Compose 服务")?
        .values()
    {
        for mount in service["volumes"].as_array().into_iter().flatten() {
            match mount["type"].as_str() {
                Some("bind") => {
                    sources.push(mount["source"].as_str().context("绑定挂载缺少来源")?.into())
                }
                Some("volume") => {
                    let source = mount["source"].as_str().context("数据卷缺少来源")?;
                    volumes.insert(
                        compose["volumes"][source]["name"]
                            .as_str()
                            .context("缺少数据卷的实际名称")?,
                    );
                }
                _ => (),
            }
        }
    }
    if !volumes.is_empty() {
        let mut command = vec!["volume", "inspect"];
        command.extend(volumes);
        let inspected: Vec<Value> = serde_json::from_str(&rt.docker(&command)?)?;
        for volume in inspected {
            sources.push(
                volume["Mountpoint"]
                    .as_str()
                    .context("无法确定数据卷的宿主机挂载点")?
                    .into(),
            );
            if let Some(path) = volume["Options"]["device"]
                .as_str()
                .map(Path::new)
                .filter(|p| p.is_absolute())
            {
                sources.push(path.into());
            }
        }
    }
    Ok(sources)
}

fn publish_backup(
    output: &Path,
    directory: &Path,
    mut checked: BTreeMap<String, File>,
) -> Result<()> {
    checked.insert(
        "SHA256SUMS".into(),
        File::open(directory.join("SHA256SUMS"))?,
    );
    write_replacement(output, None, 0o600, |out| {
        let mut tar = tar::Builder::new(io::BufWriter::with_capacity(128 << 10, out));
        for (name, mut file) in checked {
            tar.append_file(&name, &mut file)
                .with_context(|| format!("写入迁移包成员 {name} 失败"))?;
        }
        tar.into_inner()?.flush()?;
        Ok(())
    })?;
    Ok(File::open(output.parent().context("备份文件缺少父目录")?)?.sync_all()?)
}

fn backup(rt: &Runtime, args: &Args) -> Result<()> {
    confirm(rt, args)?;
    let root = &args.directory;
    let _lock = lock(root, &args.action)?;
    let mut files = vec![".env", "release.json", "compose.yml"];
    for name in ["compose.override.yml", setup::VOLUME_LAYER] {
        let path = root.join(name);
        ordinary(&path)?;
        if path.try_exists()? {
            files.push(name);
        }
    }
    let compose = config(rt, root)?;
    let data = data_dir::configured(&EnvFile::read(root)?);
    let output = backup_destination(
        args,
        data.as_deref(),
        compose["name"].as_str().context("缺少项目名")?,
    )?;
    let active = rt.compose(root, &["ps", "--status", "running", "--services"], None)?;
    ensure!(active.lines().any(|s| s == "postgres"), "数据库未运行");
    let running: Vec<_> = ["api", "web"]
        .into_iter()
        .filter(|s| active.lines().any(|v| v == *s))
        .collect();
    let parent = output.parent().context("备份目标缺少父目录")?;
    let locations = backup_locations(rt, root)?;
    for path in
        std::iter::once(UPLOADS).chain(locations.iter().filter_map(StorageLocation::external_path))
    {
        run_api(
            rt,
            root,
            "sh",
            &[
                "-c",
                r#"test -d "$1" && test -r "$1" && test -x "$1""#,
                "sh",
                path,
            ],
            None,
            None,
            120,
        )
        .with_context(|| format!("API 容器无法读取存储目录 {path}"))?;
    }
    for loc in &locations {
        let Some(path) = loc.local_path() else {
            continue;
        };
        if let Some(expected) = &loc.identity {
            let actual = run_api(rt, root, "stat", &["-c", "%d:%i", path], None, None, 120)?;
            ensure!(
                actual.trim() == expected,
                "外部存储目录未正常挂载或设备身份已变更：{}",
                path
            );
        }
    }
    let mut sources = backup_mount_sources(rt, &compose)?;
    sources.extend(data);
    check_backup_destination(&output, root, &sources)?;
    fs::create_dir_all(parent)?;
    let mut paths = vec![UPLOADS];
    paths.extend(locations.iter().filter_map(StorageLocation::external_path));
    let models = run_api(
        rt,
        root,
        "sh",
        &[
            "-ec",
            r#"
        test ! -L "$1"
        if [ -e "$1" ]; then
            test -d "$1"
            entry=$(find "$1" -mindepth 1 -maxdepth 1 -print -quit)
            if [ -n "$entry" ]; then echo models; fi
        fi"#,
            "sh",
            MODELS,
        ],
        None,
        None,
        120,
    )?;
    let has_models = models.trim() == "models";
    if has_models {
        paths.push(MODELS);
    }
    let mut du = vec!["-sk"];
    du.extend(paths);
    let usage = run_api(rt, root, "du", &du, None, None, 3600)?;
    let mut estimate: u64 = postgres_stdin(rt, root, "SELECT pg_database_size('piccove')")?
        .trim()
        .parse()?;
    for line in usage.lines() {
        let kib: u64 = line
            .split_whitespace()
            .next()
            .context("无法读取目录占用")?
            .parse()?;
        estimate = estimate.saturating_add(kib.saturating_mul(1024));
    }
    let available = fs2::available_space(parent)?;
    let required = estimate
        .saturating_mul(if args.output.is_some() { 2 } else { 1 })
        .saturating_add(64 << 20);
    ensure!(
        available >= required,
        "备份空间不足：需要 {required} 字节，可用 {available} 字节（{}）",
        parent.display()
    );
    let work = if args.output.is_some() {
        Some(
            tempfile::Builder::new()
                .prefix(".piccove-backup-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(parent)?,
        )
    } else {
        fs::DirBuilder::new().mode(0o700).create(&output)?;
        None
    };
    let dest = work.as_ref().map_or(output.as_path(), |w| w.path());
    https::backup(Path::new("/"), root, dest).context("备份实例 HTTPS 入口失败")?;
    let result = (|| -> Result<BTreeMap<String, File>> {
        if !running.is_empty() {
            let mut stop = vec!["stop"];
            stop.extend(&running);
            rt.compose(root, &stop, None)?;
        }
        if running.contains(&"api") {
            // The API could register a disk between the online preflight and the write pause.
            ensure!(
                backup_locations(rt, root)? == locations,
                "预检期间存储登记发生变化，请重新备份"
            );
        }
        rt.compose_timeout(
            root,
            &[
                "exec", "-T", "postgres", "pg_dump", "-U", "piccove", "-d", "piccove", "-Fc",
            ],
            Some(&dest.join("database.dump")),
            3600,
        )?;
        run_api(
            rt,
            root,
            "tar",
            &["-czf", "-", "-C", "/data", "uploads"],
            None,
            Some(&dest.join("images.tar.gz")),
            3600,
        )?;
        for location in &locations {
            if let Some(path) = location.external_path() {
                let archive = dest.join(location.archive_name().context("本机存储缺少归档名")?);
                run_api(
                    rt,
                    root,
                    "tar",
                    &["-czf", "-", "-C", path, "."],
                    None,
                    Some(&archive),
                    3600,
                )
                .with_context(|| format!("归档 {path} 失败"))?;
            }
        }
        if has_models {
            run_api(
                rt,
                root,
                "tar",
                &["-czf", "-", "-C", MODELS, "."],
                None,
                Some(&dest.join(MODELS_ARCHIVE)),
                3600,
            )
            .context("归档人脸模型失败")?;
        }
        backup_master_key(
            rt,
            root,
            dest,
            &compose,
            locations.iter().any(|l| l.has_credentials),
        )?;
        let manifest = locations
            .iter()
            .map(|l| -> Result<Value> {
                let mut entry = serde_json::to_value(l)?;
                entry["archive"] = json!(l.archive_name());
                Ok(entry)
            })
            .collect::<Result<Vec<_>>>()?;
        atomic_write(&dest.join("storage-manifest.json"), 0o600, |file| {
            serde_json::to_writer_pretty(file, &manifest)?;
            Ok(())
        })?;
        if locations.iter().any(|l| l.kind != "local") {
            println!("远端存储仅备份实例引用与加密凭据，远端原文件保留在对应服务。");
        }
        for n in files {
            let mut out = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dest.join(n))?;
            let mut source = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(root.join(n))?;
            io::copy(&mut source, &mut out)?;
        }
        let mut sums = String::new();
        for entry in fs::read_dir(dest)? {
            let path = entry?.path();
            ensure!(
                path.file_name().unwrap() == "compose.override.yml" || path.metadata()?.len() > 0,
                "备份为空"
            );
            sums.push_str(&format!(
                "{}  {}\n",
                digest(&path)?,
                path.file_name().unwrap().to_string_lossy()
            ));
        }
        atomic_write(&dest.join("SHA256SUMS"), 0o600, |file| {
            Ok(file.write_all(sums.as_bytes())?)
        })?;
        verified_backup(dest)
    })();
    let cleanup = Runtime {
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    let restart = || -> Result<()> {
        if !running.is_empty() {
            let mut start = vec!["up", "-d", "--wait", "--wait-timeout", "120", "--no-deps"];
            start.extend(&running);
            cleanup.compose(root, &start, None)?;
            if running.len() == 2 {
                health(&cleanup, root)?;
            }
        }
        Ok(())
    };
    let checked = match result {
        Err(e) => {
            restart()
                .with_context(|| format!("归档失败：{e:#}；恢复服务 {} 失败", running.join(" ")))?;
            return Err(e).context("备份归档失败");
        }
        Ok(files) => files,
    };
    if !args.leave_stopped {
        restart().context("备份已校验，恢复原服务失败")?;
    }
    if work.is_some() {
        if let Err(e) = publish_backup(&output, dest, checked) {
            if args.leave_stopped {
                restart().with_context(|| format!("发布迁移包失败：{e:#}；恢复原服务失败"))?;
            }
            return Err(e).context("发布迁移包失败");
        }
    } else if let Some(keep) = args.keep {
        rotate_backups(dest, keep)?;
    }
    println!("手动备份：{}（含凭据，请妥善保管）", output.display());
    Ok(())
}
// Compose includes environment overrides; UPLOAD_DIR otherwise comes from the API image.
fn master_key_source(compose: &Value) -> Result<(PathBuf, Option<[u8; 32]>)> {
    let env = &compose["services"]["api"]["environment"];
    let upload = Path::new(env["UPLOAD_DIR"].as_str().unwrap_or(UPLOADS));
    let path = account::master_key_path(
        upload,
        env["PICCOVE_MASTER_KEY_FILE"].as_str().map(Path::new),
    );
    let cwd = compose["services"]["api"]["working_dir"]
        .as_str()
        .unwrap_or("/");
    let path = Path::new(cwd).join(path);
    let key = env["PICCOVE_MASTER_KEY"]
        .as_str()
        .map(|s| {
            let mut bytes = [0; 32];
            hex::decode_to_slice(s, &mut bytes).context("部署环境中的主密钥格式无效")?;
            Ok::<_, anyhow::Error>(bytes)
        })
        .transpose()?;
    Ok((path, key))
}

fn backup_master_key(
    rt: &Runtime,
    root: &Path,
    dest: &Path,
    compose: &Value,
    required: bool,
) -> Result<()> {
    let (path, key) = master_key_source(compose)?;
    let backup = dest.join("master.key");
    if let Some(key) = key {
        return atomic_write(&backup, 0o600, |f| Ok(f.write_all(&key)?));
    }
    let path = path.to_str().context("主密钥路径不是 UTF-8")?;
    // Only absence can omit a key. Read errors and links invalidate the backup.
    let state = run_api(
        rt,
        root,
        "sh",
        &[
            "-ec",
            r#"
        test ! -L "$1"
        if [ -f "$1" ]; then echo file
        elif [ -e "$1" ]; then exit 1
        else test -x "$(dirname "$1")"; echo absent; fi"#,
            "sh",
            path,
        ],
        None,
        None,
        120,
    )?;
    match state.trim() {
        "file" => {
            run_api(rt, root, "cat", &[path], None, Some(&backup), 120)?;
            check_master_key(Some(&File::open(backup)?), required)
        }
        "absent" => check_master_key(None, required),
        _ => bail!("无法确定主密钥文件状态"),
    }
}
// Inspect the verified pg_dump COPY before stopping services or replacing the live database.
fn dump_requires_key(sql: &str) -> Result<bool> {
    let mut column = None;
    for line in sql.lines() {
        if let Some(fields) = line
            .strip_prefix("COPY public.storage_locations (")
            .and_then(|s| s.strip_suffix(") FROM stdin;"))
        {
            column = fields.split(", ").position(|s| s == "credentials_cipher");
        } else if line == r"\." {
            column = None;
        } else if let Some(index) = column {
            if line
                .split('\t')
                .nth(index)
                .context("备份中的存储登记行损坏")?
                != r"\N"
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn check_master_key(file: Option<&File>, required: bool) -> Result<()> {
    if let Some(file) = file {
        ensure!(file.metadata()?.len() == 32, "备份主密钥长度无效");
    } else {
        ensure!(!required, "备份数据库包含加密凭据，缺少已校验的 master.key");
    }
    Ok(())
}
fn backup_checksums(sums: &str) -> Result<BTreeMap<&str, &str>> {
    let mut entries = BTreeMap::new();
    for line in sums.lines() {
        let (hash, name) = line.split_once(' ').context("SHA256SUMS 行格式错误")?;
        let name = name
            .strip_prefix(' ')
            .or_else(|| name.strip_prefix('*'))
            .context("SHA256SUMS 文件名格式错误")?;
        ensure!(
            Path::new(name).file_name() == Some(std::ffi::OsStr::new(name))
                && entries.insert(name, hash).is_none(),
            "SHA256SUMS 文件名无效或重复：{name}"
        );
    }
    Ok(entries)
}

fn verify_digest(name: &str, hash: &str, reader: impl Read) -> Result<()> {
    ensure!(
        hash.eq_ignore_ascii_case(&digest_reader(reader)?),
        "备份 SHA-256 不匹配：{name}"
    );
    Ok(())
}

fn verified_backup(src: &Path) -> Result<BTreeMap<String, File>> {
    ordinary(src)?;
    ensure!(src.is_dir(), "备份目录不存在：{}", src.display());
    let sums = src.join("SHA256SUMS");
    ordinary(&sums)?;
    ensure!(sums.is_file(), "备份缺少 SHA256SUMS 普通文件");
    let mut checked = BTreeMap::new();
    let sums = fs::read_to_string(sums)?;
    for (name, hash) in backup_checksums(&sums)? {
        let path = src.join(name);
        ordinary(&path)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .with_context(|| format!("打开备份文件失败：{name}"))?;
        ensure!(file.metadata()?.is_file(), "备份内容不是普通文件：{name}");
        verify_digest(name, hash, &mut file)?;
        // Retain the verified inodes even if a concurrent backup rotates their directory.
        file.rewind()?;
        checked.insert(name.to_owned(), file);
    }
    for name in ["database.dump", "images.tar.gz"] {
        ensure!(checked.contains_key(name), "SHA256SUMS 缺少 {name}");
    }
    for name in [
        "storage-manifest.json",
        "master.key",
        https::METADATA,
        https::CERT_ARCHIVE,
        https::DNS_CREDENTIALS,
        MODELS_ARCHIVE,
    ] {
        let path = src.join(name);
        ordinary(&path)?;
        ensure!(
            !path.try_exists()? || checked.contains_key(name),
            "备份文件 {name} 未纳入 SHA256SUMS"
        );
    }
    Ok(checked)
}

fn dispatch(rt: &Runtime, args: &Args) -> Result<()> {
    if args.action == "version" {
        println!("piccovectl {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.action == "help" {
        println!("piccovectl import <源目录> --user <用户名> [--album <相册名或UUID>] [--prefix <原路径前缀>] [--public] [--quota-gb N] [--jobs 1..4] [--report 路径] [--non-interactive|--yes]");
        println!("piccovectl setup|install|config --data-dir <宿主机目录>  指定图片数据盘，config 在线迁移");
        println!(
            "piccovectl backup [--backup 目录 [--keep N] | --output 文件.tar] [--leave-stopped]"
        );
        println!("piccovectl restore --backup <目录或.tar> [--data-dir <宿主机目录>] [--cloudflare-token <Token> | --external-proxy]");
        println!("piccovectl setup|install --restore <目录或.tar> [--data-dir <宿主机目录>] [--domain 域名 | --origin URL] [--install-docker] [--non-interactive]");
        println!("piccovectl user token-list <用户名>\npiccovectl user token-create <用户名> --name <名称> [--preset upload|spiderflow] [--private] [--expires-days <1..3650>]\npiccovectl user token-revoke <用户名> --all | --id <UUID>");
        println!("piccovectl user list | enable <用户名> | disable <用户名>\npiccovectl user passwd <用户名> [--generate | --password-stdin] [--revoke-tokens]\npiccovectl user create <用户名> [--admin] [--quota-gb N] [--generate | --password-stdin]\npiccovectl user reset-auth <用户名> [--totp] [--passkeys] [--all]\npiccovectl logs [-f | --follow] [-n N | --lines N] [--service api|web|postgres|manager]");
        println!("piccovectl reset-2fa <username> [--install-dir 目录]  重置二步验证并注销该账号的全部会话");
        println!("piccovectl                              打开中文运维菜单\npiccovectl update                       更新到最新稳定版并重启\npiccovectl status|start|stop|restart|logs|health\npiccovectl backup [--backup 目录] [--keep N]  手动备份并可轮转历史备份\npiccovectl restore --backup 目录          恢复数据库与全部原图\npiccovectl install --origin https://域名\npiccovectl web-manager\n自动识别程序所在的安装目录，默认 /opt/piccove。卸载默认保留数据，并要求输入确认词。\n高级选项：--directory 其他实例目录；update --version X.Y.Z 或 --archive 包路径。\nLinux x86_64 / aarch64。升级成功不保留历史程序版本、不自动备份。");
        println!("piccovectl setup|install [--domain 域名 [--cloudflare-token Token | --dns-cloudflare 凭据文件] | --origin URL] [--port 端口] [--admin-username 用户名] [--install-docker] [--non-interactive]\npiccovectl setup|install|update|upgrade [--version X.Y.Z | --package 本地发行包]\npiccovectl access | doctor | version\npiccovectl https [--domain 域名] [--cloudflare-token Token | --dns-cloudflare 凭据文件 | --http01 | --external-proxy --origin URL]\npiccovectl config [--domain 域名 [--cloudflare-token Token | --dns-cloudflare 凭据文件 | --http01] | --external-proxy --origin URL] [--port 端口] [--trust-proxy true|false] [--contact URL]\n--domain 默认启用受管 HTTPS 443，传入 --cloudflare-token 自动生成 0600 受管凭据；--origin 或 --domain 加 --external-proxy 使用已有反代。\npiccovectl cert-renew [--directory 目录]\npiccovectl uninstall [--purge] [--yes]");
        return Ok(());
    }
    if args.action == "web-manager" {
        return web::run(rt, &args.directory);
    }
    if args.action == "menu" {
        return menu(rt, &args.directory);
    }
    let root = &args.directory;
    match args.action.as_str() {
        "import" => return import::run(rt, args),
        "cert-renew" => return https::renew(rt, Path::new("/"), root, args.daemon),
        "access" => return operations::access(rt, root),
        "config" | "https" => return operations::configure(rt, args),
        "doctor" => return operations::doctor(rt, root),
        "uninstall" => return operations::uninstall(rt, args),
        _ => (),
    }
    if matches!(
        args.action.as_str(),
        "setup" | "install" | "update" | "upgrade"
    ) {
        ensure!(
            std::env::consts::OS == "linux" && account::Arch::current().is_some(),
            "仅支持 Linux x86_64 / aarch64"
        );
        if matches!(args.action.as_str(), "setup" | "install") {
            return setup::run(rt, args);
        }
        let manager = service::Service::prepare(root)?;
        with_bundle(args, |bundle, manifest| {
            update(rt, args, bundle, manifest, &manager)
        })
    } else if args.action == "backup" {
        backup(rt, args)
    } else if args.action == "restore" {
        restore::run(rt, args)
    } else {
        let root = &args.directory;
        if args.action == "health" {
            return health(rt, root);
        }
        if let Some(action) = &args.user {
            return users::run(rt, root, &args.username, action.clone());
        }
        if args.action == "logs" && args.service.as_deref() == Some("manager") {
            return service::logs(rt, root, args.lines, args.follow);
        }
        let _lock = if matches!(args.action.as_str(), "status" | "logs") {
            None
        } else {
            Some(lock(root, &args.action)?)
        };
        config(rt, root)?;
        let pending = root.join(UPDATE_PENDING);
        match args.action.as_str() {
            "status" => {
                print!("{}", rt.compose(root, &["ps", "-a"], None)?);
                let release: Value =
                    serde_json::from_reader(File::open(root.join("release.json"))?)
                        .context("读取 release.json 版本失败")?;
                println!(
                    "版本 {}\n挂起升级：{}",
                    release["version"]
                        .as_str()
                        .context("release.json 缺少版本号")?,
                    if pending.try_exists()? { "是" } else { "否" }
                );
                return Ok(());
            }
            "logs" => {
                let tail = format!("--tail={}", args.lines);
                let mut cmd = compose_command(root, &["logs", &tail]);
                if args.follow {
                    cmd.arg("-f");
                }
                cmd.args(&args.service);
                return rt.stream(&mut cmd, args.follow);
            }
            _ => (),
        }
        match args.action.as_str() {
            "start" => {
                rt.compose(root, &["up", "-d", "--wait", "--wait-timeout", "120"], None)?;
            }
            "restart" => {
                rt.compose(root, &["restart", "api", "web"], None)?;
                rt.compose(
                    root,
                    &[
                        "up",
                        "-d",
                        "--no-deps",
                        "--no-recreate",
                        "--wait",
                        "--wait-timeout",
                        "120",
                        "api",
                        "web",
                    ],
                    None,
                )?;
            }
            "stop" => {
                confirm(rt, args)?;
                print!("{}", rt.compose(root, &["stop"], None)?);
                return Ok(());
            }
            _ => bail!("未知操作"),
        }
        health(rt, root)
    }
}
fn menu(rt: &Runtime, root: &Path) -> Result<()> {
    let mut selected = 0;
    loop {
        if rt.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let installed = fs::read(root.join("release.json"))
            .ok()
            .and_then(|data| serde_json::from_slice::<Manifest>(&data).ok())
            .map(|m| m.version)
            .unwrap_or_else(|| "未安装或版本信息不可读".into());
        let status = match config(rt, root).and_then(|_| {
            rt.compose(
                root,
                &["ps", "--format", "{{.Service}}: {{.Status}}", "-a"],
                None,
            )
        }) {
            Ok(status) => status.trim_end().to_string(),
            Err(e) => format!("  服务状态不可用：{e}"),
        };
        if rt.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let header = format!("  版本  {installed}\n  目录  {}\n{status}", root.display());
        let Some((action, label)) = terminal::select(rt, &header, terminal::MENU, &mut selected)?
        else {
            return Ok(());
        };
        println!("\n── {label} ──");
        let outcome = (|| -> Result<()> {
            let mut words = vec![
                action.to_owned(),
                "--directory".into(),
                root.display().to_string(),
            ];
            if action == "user" {
                let Some((sub, _)) = terminal::select(rt, "", terminal::USERS, &mut 0)? else {
                    return Ok(());
                };
                words.push(sub.into());
                if sub != "list" {
                    words.push(terminal::prompt_line("用户名", "", &rt.cancelled)?);
                }
            } else if action == "import" {
                words.extend([
                    terminal::prompt_line("宿主机图片源目录", "", &rt.cancelled)?,
                    "--user".into(),
                    terminal::prompt_line("归属用户名", "", &rt.cancelled)?,
                ]);
                for (flag, label) in [
                    ("--album", "目标相册（可留空）"),
                    ("--prefix", "保留原路径前缀（可留空）"),
                ] {
                    let value = terminal::prompt_line(label, "", &rt.cancelled)?;
                    if !value.is_empty() {
                        words.extend([flag.into(), value]);
                    }
                }
                if terminal::prompt_line("公开导入的图片？[y/N]", "N", &rt.cancelled)?
                    .eq_ignore_ascii_case("y")
                {
                    words.push("--public".into());
                }
            } else if action == "restore" {
                words.extend([
                    "--backup".into(),
                    terminal::prompt_line("请输入备份目录", "", &rt.cancelled)?,
                ]);
            }
            let mut args = Args::parse(words.into_iter())?;
            args.yes = false;
            dispatch(rt, &args)
        })();
        match outcome {
            Ok(()) if action == "uninstall" => return Ok(()),
            Ok(()) => println!("操作完成。"),
            Err(e) => eprintln!("操作失败：{e:#}"),
        }
        if rt.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut terminal = terminal::Terminal::open()?;
        write!(terminal.output, "\n按回车返回菜单，Ctrl+C 退出…")?;
        loop {
            match terminal.key(&rt.cancelled)? {
                terminal::Key::Enter => break,
                terminal::Key::Exit => return Ok(()),
                _ => (),
            }
        }
    }
}

fn executable_on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths)
            .any(|p| fs::metadata(p.join(name)).is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0))
    })
}

pub fn run() -> Result<()> {
    let mut args = Args::parse(std::env::args().skip(1))?;
    if unsafe { libc::geteuid() } != 0 && !matches!(args.action.as_str(), "help" | "version") {
        let message = "此操作需要 root 权限，请使用 sudo piccovectl 执行";
        ensure!(
            std::env::var_os("PICCOVE_NO_AUTO_SUDO").as_deref() != Some(std::ffi::OsStr::new("1"))
                && terminal::available()
                && executable_on_path("sudo"),
            "{message}"
        );
        let error = Command::new("sudo")
            .arg("--")
            .arg(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .exec();
        return Err(error).context(message);
    }
    if args.action.is_empty() {
        args.action = "menu".into();
    }
    dispatch(&Runtime::new()?, &args)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn effective_compose_resolves_file_and_environment_keys() {
        let mut config = json!({"services":{"api":{"environment":{},"working_dir":"/srv/app"}}});
        assert_eq!(
            master_key_source(&config).unwrap(),
            ("/data/master.key".into(), None)
        );
        let env = &mut config["services"]["api"]["environment"];
        *env = json!({"UPLOAD_DIR":"photos","PICCOVE_MASTER_KEY_FILE":""});
        assert_eq!(
            master_key_source(&config).unwrap(),
            ("/srv/app/photos/.piccove.master.key".into(), None)
        );
        config["services"]["api"]["environment"]["PICCOVE_MASTER_KEY_FILE"] =
            json!("/secrets/volume.key");
        config["services"]["api"]["environment"]["PICCOVE_MASTER_KEY"] = json!("42".repeat(32));
        assert_eq!(
            master_key_source(&config).unwrap(),
            ("/secrets/volume.key".into(), Some([0x42; 32]))
        );
        config["services"]["api"]["environment"]["PICCOVE_MASTER_KEY"] = json!("");
        assert!(master_key_source(&config).is_err());
    }
    #[test]
    fn logs_arguments() {
        let parse = |s: &str| Args::parse(s.split_whitespace().map(str::to_owned));
        let defaults = parse("logs").unwrap();
        assert_eq!(
            (defaults.lines, defaults.follow, defaults.service),
            (100, false, None)
        );
        for (follow, lines) in [("-f", "-n"), ("--follow", "--lines")] {
            for service in ["api", "web", "postgres", "manager"] {
                let args = parse(&format!("logs {follow} --service {service} {lines} 0")).unwrap();
                assert_eq!(
                    (args.lines, args.follow, args.service.as_deref()),
                    (0, true, Some(service))
                );
            }
        }
        for bad in [
            "logs -n",
            "logs -n -1",
            "logs --service other",
            "logs -n 1 --lines 2",
            "logs -f --follow",
            "status --service api",
            "start -f",
        ] {
            assert!(parse(bad).is_err());
        }
    }
    #[test]
    fn storage_manifest_separates_archives_from_remote_references_and_reads_legacy() {
        let id = uuid::Uuid::new_v4();
        let legacy: StorageLocation =
            serde_json::from_value(json!({"id":id,"path":"/mnt/disk"})).unwrap();
        assert_eq!(legacy.external_path(), Some("/mnt/disk"));
        assert_eq!(legacy.archive_name(), Some(format!("storage-{id}.tar.gz")));
        let default: StorageLocation =
            serde_json::from_value(json!({"id":id,"kind":"local","path":UPLOADS})).unwrap();
        assert!(default.external_path().is_none());
        assert_eq!(default.archive_name().as_deref(), Some("images.tar.gz"));
        let remote: StorageLocation =
            serde_json::from_value(json!({"id":id,"kind":"s3","path":null,"has_credentials":true}))
                .unwrap();
        assert!(remote.archive_name().is_none());
        assert!(remote.local_path().is_none());
        assert!(check_master_key(None, remote.has_credentials).is_err());
    }
    #[test]
    fn restore_detects_encrypted_copy_rows_and_requires_verified_key() {
        let row = "COPY public.storage_locations (id, credentials_cipher, path) FROM stdin;\n";
        assert!(!dump_requires_key(&format!("{row}id\t\\N\t/path\n\\.\n")).unwrap());
        assert!(dump_requires_key(&format!("{row}id\t\\\\x01abcd\t\\N\n\\.\n")).unwrap());
        assert!(dump_requires_key(&format!("{row}short\n")).is_err());
        assert!(!dump_requires_key(
            "COPY public.storage_locations (id, path) FROM stdin;\nid\t/path\n\\.\n"
        )
        .unwrap());
        let mut f = tempfile::tempfile().unwrap();
        assert!(check_master_key(Some(&f), true).is_err());
        f.write_all(&[1; 32]).unwrap();
        check_master_key(Some(&f), true).unwrap();
        check_master_key(None, false).unwrap();
    }
    #[test]
    fn reset_2fa_arguments() {
        let parse = |args: &[&str]| Args::parse(args.iter().map(|s| s.to_string()));
        let args = parse(&["reset-2fa", "Admin_01-x", "--install-dir", "/srv/photos"]).unwrap();
        assert_eq!(args.username, "Admin_01-x");
        assert_eq!(args.directory, Path::new("/srv/photos"));
        assert_eq!(
            parse(&["reset-2fa", "--", "--help"]).unwrap().username,
            "--help"
        );
        assert!(parse(&["update", "--install-dir", "/srv/photos"]).is_err());
        for args in [
            vec!["reset-2fa"],
            vec!["reset-2fa", "ab"],
            vec!["reset-2fa", "a'b"],
            vec!["reset-2fa", "a b"],
            vec!["reset-2fa", "用户"],
            vec!["reset-2fa", "alice", "bob"],
        ] {
            assert!(parse(&args).is_err());
        }
        assert!(parse(&["reset-2fa", &"a".repeat(32)]).is_ok());
        assert!(parse(&["reset-2fa", &"a".repeat(33)]).is_err());
    }
    #[test]
    fn arguments_and_versions() {
        let normalized = Args::parse(
            ["install", "--directory", "/opt//piccove/./"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert_eq!(normalized.directory.as_os_str(), "/opt/piccove");
        let update = Args::parse(["update"].into_iter().map(str::to_string)).unwrap();
        assert!(update.version.is_none());
        assert!(update.yes);
        assert!(confirm(
            &Runtime {
                cancelled: Arc::new(AtomicBool::new(false))
            },
            &update
        )
        .is_ok());
        assert!(version("1.2.3").is_ok());
        for v in ["1.2", "01.2.3", "1.2.3/../x", "-1.2.3"] {
            assert!(version(v).is_err());
        }
        assert!(Args::parse(["update", "--unknown"].into_iter().map(str::to_string)).is_err());
        assert!(Args::parse(
            ["update", "--version", "1.2.3", "--archive", "x"]
                .into_iter()
                .map(str::to_string)
        )
        .is_err());
    }
    #[test]
    fn wave_two_cli_contract() {
        let parse = |s: &str| Args::parse(s.split_whitespace().map(str::to_owned));
        for query in ["version", "--version", "-V"] {
            assert_eq!(parse(query).unwrap().action, "version");
        }
        for action in ["setup", "install", "update", "upgrade"] {
            assert_eq!(
                parse(&format!("{action} --version 1.2.3"))
                    .unwrap()
                    .version
                    .as_deref(),
                Some("1.2.3")
            );
            assert_eq!(
                parse(&format!("{action} --package /pkg"))
                    .unwrap()
                    .archive
                    .as_deref(),
                Some(Path::new("/pkg"))
            );
        }
        assert_eq!(
            parse("setup --domain img.example --admin-username owner --install-docker")
                .unwrap()
                .origin
                .as_deref(),
            Some("https://img.example")
        );
        for bad in [
            "setup --domain 127.0.0.1",
            "install --domain example.com/path",
            "setup --domain a.example --origin https://b.example",
            "config --port 80",
            "install --package a --archive b",
            "config --trust-proxy yes",
            "doctor --version",
            "access --purge",
            "update --admin-username abc",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let args = Args::parse(["config", "--contact", ""].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(args.contact.as_deref(), Some(""));
        assert!(parse("uninstall --purge --yes").unwrap().explicit_yes);
        assert!(parse("uninstall --non-interactive").unwrap().explicit_yes);
        for action in [
            "uninstall",
            "doctor",
            "access",
            "setup",
            "update",
            "stop",
            "backup",
        ] {
            assert!(!parse(action).unwrap().explicit_yes);
        }
    }

    #[test]
    fn managed_https_arguments_and_matching_origin_in_either_order() {
        let parse = |s: &str| Args::parse(s.split_whitespace().map(str::to_owned));
        for action in ["install", "setup", "config", "https"] {
            for flags in [
                "--domain a.test --origin https://a.test",
                "--origin https://a.test --domain a.test",
            ] {
                let args = parse(&format!("{action} {flags} --dns-cloudflare /token")).unwrap();
                let managed = https::Request::from_args(&args).unwrap();
                assert_eq!(managed.domain, "a.test");
                assert_eq!(managed.dns.as_deref(), Some(Path::new("/token")));
                assert!(managed.token.is_none());

                let direct = parse(&format!(
                    "{action} {flags} --cloudflare-token cfut_token_123"
                ))
                .unwrap();
                let managed_direct = https::Request::from_args(&direct).unwrap();
                assert_eq!(managed_direct.domain, "a.test");
                assert!(managed_direct.dns.is_none());
                assert_eq!(managed_direct.token.as_deref(), Some("cfut_token_123"));

                // Passing a bare API token to --dns-cloudflare is accepted as a token instead of a missing file.
                let fallback =
                    parse(&format!("{action} {flags} --dns-cloudflare cfut_token_123")).unwrap();
                assert_eq!(fallback.cloudflare_token.as_deref(), Some("cfut_token_123"));
                assert!(fallback.dns_cloudflare.is_none());
            }
            for flags in [
                "--origin https://a.test",
                "--domain a.test --external-proxy",
            ] {
                let args = parse(&format!("{action} {flags}")).unwrap();
                assert!(https::Request::from_args(&args).is_none());
                assert_eq!(args.origin.as_deref(), Some("https://a.test"));
            }
        }
        for valid in [
            "config --dns-cloudflare /secret",
            "config --cloudflare-token cfut_token_123",
            "config --http01",
            "https --cloudflare-token cfut_token_123",
            "https --dns-cloudflare /secret",
            "https --http01",
            "https",
        ] {
            assert!(parse(valid).is_ok(), "{valid}");
        }
        assert!(
            parse("cert-renew --daemon --directory /srv/photos")
                .unwrap()
                .daemon
        );
        for s in [
            "cert-renew --domain a.test",
            "doctor --daemon",
            "config --domain a.test --trust-proxy false",
            "install --dns-cloudflare /secret",
            "install --cloudflare-token cfut_token_123",
            "install --http01",
            "install --domain a.test --external-proxy --dns-cloudflare /secret",
            "install --domain a.test --external-proxy --cloudflare-token cfut_token_123",
            "config --external-proxy",
            "config --domain a.test --domain b.test",
            "config --domain a.test --origin https://a.test:443",
            "config --dns-cloudflare /secret --cloudflare-token cfut_token_123",
            "config --http01 --cloudflare-token cfut_token_123",
            "config --origin https://a.test --cloudflare-token cfut_token_123",
            "https --port 18081",
            "https --contact mailto:a@b.test",
            "https --trust-proxy true",
            "status --cloudflare-token cfut_token_123",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn interrupted_operations_keep_their_recovery_entry_points() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(UPDATE_PENDING), "{}").unwrap();
        for action in ["config", "https", "start", "restart"] {
            assert!(lock(root, action).is_err());
        }
        assert!(lock(root, "update").is_ok());
        assert!(lock(root, "stop").is_ok());
        fs::remove_file(root.join(UPDATE_PENDING)).unwrap();
        fs::write(root.join(operations::UNINSTALL_PENDING), "{}").unwrap();
        assert!(lock(root, "start").is_err());
        assert!(lock(root, "uninstall").is_ok());
    }

    #[test]
    fn completed_operation_releases_lock_while_a_child_still_holds_a_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let task = lock(dir.path(), "cert-renew").unwrap();
        let inherited = task.0.try_clone().unwrap();
        assert!(lock(dir.path(), "uninstall").is_err());
        drop(task);
        let _next_task = lock(dir.path(), "uninstall").unwrap();
        drop(inherited);
    }

    #[test]
    fn global_link_keeps_the_first_instance_and_detects_foreign_occupants() {
        let t = tempfile::tempdir().unwrap();
        let first = t.path().join("first");
        fs::create_dir_all(first.join("bin")).unwrap();
        for f in ["bin/piccovectl", "compose.yml", "release.json"] {
            fs::write(first.join(f), "fixture").unwrap();
        }
        let link = t.path().join("piccovectl");
        link_command(&first, &link).unwrap();
        let inode = fs::symlink_metadata(&link).unwrap().ino();
        link_command(&first, &link).unwrap();
        link_command(&t.path().join("second"), &link).unwrap();
        assert_eq!(fs::symlink_metadata(&link).unwrap().ino(), inode);
        assert_eq!(fs::read_link(&link).unwrap(), first.join("bin/piccovectl"));
        assert!(command_slot(Path::new("/opt/piccove"), &link).is_ok());
        fs::remove_file(&link).unwrap();
        fs::write(&link, "foreign").unwrap();
        assert!(command_slot(Path::new("/opt/piccove"), &link).is_err());
        assert_eq!(fs::read_to_string(&link).unwrap(), "foreign");
    }
    #[test]
    fn detects_installation_from_executable_not_working_directory() {
        let t = tempfile::tempdir().unwrap();
        let executable = t.path().join("bin/piccovectl");
        assert_eq!(
            installation_directory(Some(&executable)),
            Path::new("/opt/piccove")
        );
        fs::write(t.path().join("compose.yml"), "fixture").unwrap();
        fs::write(t.path().join(".env"), "fixture").unwrap();
        fs::write(t.path().join("release.json"), "fixture").unwrap();
        assert_eq!(installation_directory(Some(&executable)), t.path());
        assert_eq!(installation_directory(None), Path::new("/opt/piccove"));
        let args = Args::parse(
            ["update", "--directory", "/srv/other"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert_eq!(args.directory, Path::new("/srv/other"));
    }
    #[test]
    fn rejects_ignored_options() {
        for words in [
            vec!["update", "--backup", "/some/backup"],
            vec!["update", "--origin", "https://new.example.com"],
            vec!["start", "--version", "1.2.3"],
            vec!["https", "--data-dir", "/data/photos"],
            vec!["update", "--data-dir", "/data/photos"],
            vec!["uninstall", "--data-dir", "/data/photos"],
            vec!["config", "--data-dir"],
            vec!["config", "--data-dir", "--yes"],
        ] {
            assert!(Args::parse(words.into_iter().map(str::to_string)).is_err());
        }
        for action in ["setup", "install", "config", "restore"] {
            let mut words = vec![action, "--data-dir", "/disk/piccove photos"];
            if action == "restore" {
                words.extend(["--backup", "/backup"]);
            }
            assert_eq!(
                Args::parse(words.into_iter().map(str::to_owned))
                    .unwrap()
                    .data_dir
                    .as_deref(),
                Some(Path::new("/disk/piccove photos"))
            );
        }
    }
    #[test]
    fn backup_and_restore_arguments() {
        let parse = |words: &[&str]| Args::parse(words.iter().map(|s| s.to_string()));
        assert_eq!(parse(&["backup", "--keep", "1"]).unwrap().keep, Some(1));
        let export = parse(&["backup", "--output", "site backup.tar", "--leave-stopped"]).unwrap();
        assert_eq!(export.output.as_deref(), Some(Path::new("site backup.tar")));
        assert!(export.leave_stopped);
        for action in ["setup", "install"] {
            for path in ["/disk/site.tar", "/disk/old directory"] {
                let args = parse(&[
                    action,
                    "--restore",
                    path,
                    "--data-dir",
                    "/disk/storage",
                    "--domain",
                    "new.test",
                    "--port",
                    "19002",
                    "--contact",
                    "mailto:a@b",
                    "--cloudflare-token",
                    "fixture",
                    "--non-interactive",
                    "--install-docker",
                ])
                .unwrap();
                assert_eq!(args.restore.as_deref(), Some(Path::new(path)));
                assert_eq!(args.origin.as_deref(), Some("https://new.test"));
                assert!(args.install_docker && args.explicit_yes && args.port == Some(19002));
                assert!(parse(&[action, "--restore", path, "--dns-cloudflare", "/a.ini"]).is_ok());
            }
        }
        assert!(parse(&["restore", "--backup", "a.tar", "--external-proxy"]).is_ok());
        assert!(parse(&[
            "restore",
            "--backup",
            "a.tar",
            "--cloudflare-token",
            "fixture"
        ])
        .is_ok());
        assert_eq!(
            parse(&["backup", "--backup", "/backup", "--keep", "7"])
                .unwrap()
                .keep,
            Some(7)
        );
        assert_eq!(
            parse(&["restore", "--backup", "/backup"])
                .unwrap()
                .backup
                .unwrap(),
            Path::new("/backup")
        );
        for words in [
            vec!["restore"],
            vec!["restore", "--backup"],
            vec!["restore", "--backup", "--yes"],
            vec!["backup", "--keep"],
            vec!["backup", "--keep", "0"],
            vec!["backup", "--keep", "-1"],
            vec!["backup", "--keep", "x"],
            vec!["restore", "--backup", "/backup", "--keep", "2"],
            vec!["status", "--keep", "1"],
            vec!["status", "--restore", "b"],
            vec!["setup", "--restore", "--non-interactive"],
            vec!["restore", "--backup", "a.tar", "--domain", "other.test"],
            vec!["setup", "--restore", "b", "--project", "other"],
            vec!["backup", "--output", "b.tar.gz"],
            vec!["backup", "--backup", "/dir", "--output", "b.tar"],
            vec!["backup", "--output", "b.tar", "--keep", "2"],
            vec!["restore", "--backup", "b", "--leave-stopped"],
            vec!["setup", "--output", "b.tar"],
        ] {
            assert!(parse(&words).is_err(), "{words:?}");
        }
    }
    #[test]
    fn default_backups_and_portable_outputs_stay_outside_every_source() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("install");
        let disk = t.path().join("piccove/storage");
        let external = t.path().join("camera");
        for p in [&root, &disk, &external] {
            fs::create_dir_all(p)?;
        }
        let args = Args::default();
        let default = backup_destination(&args, Some(&disk), "photos")?;
        assert_eq!(
            default.parent(),
            Some(t.path().join("piccove/backups/photos").as_path())
        );
        assert!(default
            .file_name()
            .unwrap()
            .as_encoded_bytes()
            .starts_with(b"manual-"));
        assert_eq!(
            backup_destination(&args, None, "photos")?.parent(),
            Some(Path::new("/var/backups/piccove"))
        );
        let sources = [disk.clone(), external.clone()];
        check_backup_destination(&default, &root, &sources)?;
        for base in [&root, &disk, &external] {
            for name in ["manual", "export.tar"] {
                assert!(check_backup_destination(&base.join(name), &root, &sources).is_err());
            }
        }
        symlink(&disk, t.path().join("alias"))?;
        assert!(
            check_backup_destination(&t.path().join("alias/export.tar"), &root, &sources).is_err()
        );
        let existing = t.path().join("taken.tar");
        fs::write(&existing, b"keep")?;
        assert!(check_backup_destination(&existing, &root, &sources).is_err());
        Ok(())
    }
    #[test]
    fn backup_checks_all_files_and_rotation_preserves_other_directories() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("manual-01");
        for name in [
            "manual-01",
            "manual-02",
            "auto-03",
            "manual-incomplete",
            "manual-foreign",
            "unrelated",
        ] {
            let p = temp.path().join(name);
            fs::create_dir(&p).unwrap();
            if name != "manual-incomplete" {
                fs::write(p.join("SHA256SUMS"), "").unwrap();
            }
            if matches!(name, "manual-02" | "auto-03") {
                fs::write(p.join("database.dump"), "db").unwrap();
                fs::write(p.join("images.tar.gz"), "images").unwrap();
            }
        }
        symlink(
            temp.path().join("manual-02"),
            temp.path().join("manual-link"),
        )
        .unwrap();
        let mut sums = String::new();
        for name in ["database.dump", "images.tar.gz", ".env"] {
            fs::write(dest.join(name), name).unwrap();
            sums.push_str(&format!("{}  {name}\n", digest(&dest.join(name)).unwrap()));
        }
        let manifest = dest.join("SHA256SUMS");
        fs::write(&manifest, &sums).unwrap();
        let mut db = String::new();
        verified_backup(&dest).unwrap()["database.dump"]
            .try_clone()
            .unwrap()
            .read_to_string(&mut db)
            .unwrap();
        assert_eq!(db, "database.dump");
        fs::write(dest.join(".env"), "changed").unwrap();
        assert!(verified_backup(&dest).is_err());
        fs::write(&manifest, sums.lines().next().unwrap()).unwrap();
        assert!(verified_backup(&dest).is_err());
        fs::write(&manifest, format!("{}  ../outside\n{sums}", "0".repeat(64))).unwrap();
        assert!(verified_backup(&dest).is_err());
        fs::write(dest.join(".env"), ".env").unwrap();
        fs::write(&manifest, &sums).unwrap();
        fs::write(dest.join("storage-manifest.json"), "[]").unwrap();
        assert!(verified_backup(&dest).is_err());
        rotate_backups(&dest, 2).unwrap();
        assert!(!temp.path().join("manual-02").exists());
        for name in [
            "manual-01",
            "auto-03",
            "manual-incomplete",
            "manual-foreign",
            "unrelated",
        ] {
            assert!(temp.path().join(name).exists());
        }
        assert!(fs::symlink_metadata(temp.path().join("manual-link"))
            .unwrap()
            .file_type()
            .is_symlink());
    }
    #[test]
    fn command_streams_binary_input_and_decodes_log_text_lossily() {
        let rt = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let t = tempfile::tempdir().unwrap();
        let input = t.path().join("bytes");
        let output = t.path().join("archive");
        let bytes = b"line\xff\n";
        fs::write(&input, bytes).unwrap();
        assert_eq!(
            rt.command(
                &mut Command::new("cat"),
                Some(File::open(&input).unwrap()),
                None,
                3
            )
            .unwrap(),
            "line\u{fffd}\n"
        );
        rt.command(
            &mut Command::new("cat"),
            Some(File::open(input).unwrap()),
            Some(&output),
            3,
        )
        .unwrap();
        assert_eq!(fs::read(output).unwrap(), bytes);
    }
    #[test]
    fn paths_and_symlinks() {
        for p in [
            "../.env",
            "/tmp/x",
            ".env",
            "web/../../.env",
            "scripts/other",
        ] {
            assert!(!managed(p));
        }
        assert!(managed("web/assets/app.js"));
        let t = tempfile::tempdir().unwrap();
        symlink("/tmp", t.path().join("link")).unwrap();
        assert!(ordinary(&t.path().join("link/child")).is_err());
    }
    #[test]
    fn ordinary_rejects_world_writable_ancestors_without_sticky_bit() {
        let t = tempfile::tempdir().unwrap();
        fs::set_permissions(t.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let parent = t.path().join("runner");
        fs::create_dir(&parent).unwrap();
        for (mode, allowed) in [(0o777, false), (0o1777, true), (0o775, true)] {
            fs::set_permissions(&parent, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(ordinary(&parent.join("install")).is_ok(), allowed);
        }
    }
    #[test]
    fn root_owned_tree_checks_existing_ancestors_and_sticky_exception() {
        verify_root_owned_tree(Path::new("/"), false).unwrap();
        let outer = tempfile::tempdir_in(temp_root()).unwrap();
        fs::set_permissions(outer.path(), fs::Permissions::from_mode(0o1777)).unwrap();
        let t = tempfile::tempdir_in(outer.path()).unwrap();
        let candidate = t.path().join("future");
        assert!(verify_root_owned_tree(&candidate, false).is_err());
        assert_eq!(
            verify_root_owned_tree(&candidate, true).is_ok(),
            unsafe { libc::geteuid() } == 0
        );
        fs::set_permissions(t.path(), fs::Permissions::from_mode(0o770)).unwrap();
        assert!(verify_root_owned_tree(&candidate, true).is_err());
        symlink("/", &candidate).unwrap();
        assert!(verify_root_owned_tree(&candidate, true).is_err());
    }
    #[test]
    fn installation_origin_and_generated_credentials() {
        assert!(setup::origin("https://img.example.com").is_ok());
        assert!(setup::origin("https://img.example.com/$bad").is_err());
        assert_ne!(
            account::generate_password().unwrap(),
            account::generate_password().unwrap()
        );
    }
    #[test]
    fn replacement_preserves_metadata_and_rejects_links() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("new");
        fs::write(&src, b"new binary").unwrap();
        for name in ["piccovectl", "app.js"] {
            let dest = t.path().join(name);
            fs::write(&dest, b"old").unwrap();
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o750)).unwrap();
            if unsafe { libc::geteuid() } == 0 {
                let _ = std::os::unix::fs::chown(&dest, Some(12345), Some(23456));
            }
            let before = fs::metadata(&dest).unwrap();
            let mut reader = File::open(&dest).unwrap();
            replace(&src, &dest).unwrap();
            let after = fs::metadata(&dest).unwrap();
            assert_ne!(before.ino(), after.ino());
            let mut original = String::new();
            reader.read_to_string(&mut original).unwrap();
            assert_eq!(original, "old");
            assert_eq!(
                (before.uid(), before.gid(), before.mode()),
                (after.uid(), after.gid(), after.mode())
            );
            assert_eq!(fs::read(&dest).unwrap(), b"new binary");
            assert!(atomic_write(&dest, 0o600, |f| {
                f.write_all(b"partial")?;
                bail!("写入中断")
            })
            .is_err());
            assert_eq!(fs::metadata(&dest).unwrap().ino(), after.ino());
            assert_eq!(fs::read(&dest).unwrap(), b"new binary");
        }
        let dest = t.path().join("hardlink");
        fs::hard_link(&src, &dest).unwrap();
        assert!(replace(&src, &dest).is_err());
    }
    #[test]
    fn new_program_directories_are_readable_without_changing_existing_ones() {
        let t = tempfile::tempdir().unwrap();
        let existing = t.path().join("existing");
        fs::create_dir(&existing).unwrap();
        fs::set_permissions(&existing, fs::Permissions::from_mode(0o700)).unwrap();
        let nested = existing.join("web/assets");
        create_program_dirs(&nested).unwrap();
        assert_eq!(fs::metadata(&existing).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&nested).unwrap().mode() & 0o777, 0o755);
    }
    fn archive_fixture(root: &Path, extra: Option<(&str, bool)>) -> PathBuf {
        let arch = account::Arch::current().unwrap();
        let archive_name = arch.archive_name("1.2.3");
        let name = archive_name.strip_suffix(".tar.gz").unwrap();
        let stage = root.join(name);
        fs::create_dir(&stage).unwrap();
        for n in [
            "bin/piccove-api",
            "bin/piccovectl",
            "web/index.html",
            "compose.yml",
            "deploy/nginx.conf",
            "deploy/Dockerfile.api",
            "deploy/Dockerfile.web",
        ] {
            let p = stage.join(n);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"fixture").unwrap();
        }
        let manifest = Manifest {
            version: "1.2.3".into(),
            target: arch.musl_target().into(),
            commit: "a".repeat(40),
            dirty: false,
            files: files(&stage).unwrap(),
        };
        fs::write(
            stage.join("release.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let archive = root.join(format!("{name}.tar.gz"));
        let gzip = flate2::write::GzEncoder::new(
            File::create(&archive).unwrap(),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(gzip);
        tar.append_dir_all(name, &stage).unwrap();
        if let Some((path, link)) = extra {
            let mut h = tar::Header::new_gnu();
            h.set_size(0);
            h.set_mode(0o644);
            if link {
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_link_name("/tmp").unwrap();
            }
            h.set_cksum();
            tar.append_data(&mut h, path, io::empty()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        fs::write(
            root.join("SHA256SUMS"),
            format!(
                "{}  {}\n",
                digest(&archive).unwrap(),
                archive.file_name().unwrap().to_str().unwrap()
            ),
        )
        .unwrap();
        archive
    }
    #[test]
    fn archive_checks_contents_checksum_and_links() {
        let t = tempfile::tempdir().unwrap();
        let a = archive_fixture(t.path(), None);
        let (root, _) = unpack(&a, &t.path().join("out")).unwrap();
        assert!(root.join("bin/piccovectl").is_file());
        assert_eq!(
            fs::metadata(root.join("bin/piccovectl")).unwrap().mode() & 0o777,
            0o755
        );
        fs::write(&a, b"tampered").unwrap();
        assert!(unpack(&a, &t.path().join("bad")).is_err());
        let name = root.file_name().unwrap().to_str().unwrap();
        for (path, link) in [
            (format!("{name}/.env"), false),
            (format!("{name}/web/link"), true),
            ("outside/file".to_owned(), false),
        ] {
            let t = tempfile::tempdir().unwrap();
            let a = archive_fixture(t.path(), Some((&path, link)));
            assert!(unpack(&a, &t.path().join("out")).is_err());
        }
    }
}
