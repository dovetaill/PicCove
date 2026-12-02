#[path = "../account.rs"]
mod account;
mod service;
mod terminal;
mod web;

use anyhow::{bail, ensure, Context, Result};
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
const TARGET: &str = "x86_64-unknown-linux-musl";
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
    directory: PathBuf,
    archive: Option<PathBuf>,
    version: Option<String>,
    origin: Option<String>,
    port: u16,
    project: String,
    contact: String,
    backup: Option<PathBuf>,
    keep: Option<usize>,
    yes: bool,
}
impl Args {
    fn parse(words: impl Iterator<Item = String>) -> Result<Self> {
        let mut result = Self {
            directory: installation_directory(std::env::current_exe().ok().as_deref()),
            yes: true,
            port: 18081,
            project: "piccove-tu".into(),
            ..Self::default()
        };
        let mut words = words.peekable();
        let mut seen = BTreeSet::new();
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                ensure!(seen.insert(word.clone()), "重复参数：{word}");
            }
            match word.as_str() {
                "--help" | "-h" => result.action = "help".into(),
                "--non-interactive" | "--yes" => result.yes = true,
                "--directory" | "--install-dir" => {
                    result.directory = words.next().context("缺少安装目录")?.into()
                }
                "--archive" => {
                    result.archive = Some(words.next().context("缺少发行包路径")?.into())
                }
                "--version" => result.version = Some(words.next().context("缺少版本号")?),
                "--origin" => result.origin = Some(words.next().context("缺少网站 Origin")?),
                "--port" => result.port = words.next().context("缺少端口")?.parse()?,
                "--project" => result.project = words.next().context("缺少项目名")?,
                "--contact" => result.contact = words.next().context("缺少联系地址")?,
                "--backup" => {
                    let dir = words
                        .next()
                        .filter(|s| !s.is_empty() && !s.starts_with("--"))
                        .context("缺少备份目录")?;
                    result.backup = Some(dir.into());
                }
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
                _ if result.action == "reset-2fa" && result.username.is_empty() => {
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
                "restore",
                "web-manager",
                "reset-2fa"
            ]
            .contains(&result.action.as_str()),
            "未知操作"
        );
        ensure!(
            result.action != "reset-2fa" || !result.username.is_empty(),
            "缺少要重置的用户名"
        );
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
            version(v)?;
        }
        ensure!(
            result.archive.is_none() || result.version.is_none(),
            "--archive 与 --version 不能同时使用"
        );
        let upgrade = matches!(result.action.as_str(), "install" | "update" | "upgrade");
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
            "restore 必须指定 --backup 目录"
        );
        ensure!(
            result.keep.is_none() || result.action == "backup",
            "--keep 仅用于 backup"
        );
        ensure!(
            result.action == "install"
                || !["--origin", "--port", "--project", "--contact"]
                    .iter()
                    .any(|flag| seen.contains(*flag)),
            "配置参数仅用于首次安装，升级保留现有 .env"
        );
        Ok(result)
    }
}
fn installation_directory(executable: Option<&Path>) -> PathBuf {
    executable
        .and_then(Path::parent)
        .filter(|p| p.file_name().is_some_and(|n| n == "bin"))
        .and_then(Path::parent)
        .filter(|p| p.join("compose.yml").is_file() && p.join("release.json").is_file())
        .unwrap_or(Path::new("/opt/piccove"))
        .to_path_buf()
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    version: String,
    target: String,
    commit: String,
    dirty: bool,
    #[serde(default)]
    files: BTreeMap<String, String>,
}
fn version(value: &str) -> Result<(u64, u64, u64)> {
    account::parse_version(value).context("版本必须为 X.Y.Z")
}
fn digest(path: &Path) -> Result<String> {
    digest_reader(&mut File::open(path)?)
}
fn digest_reader(file: &mut File) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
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
        ensure!(!self.cancelled.load(Ordering::Relaxed), "操作已中断");
        let temporary = tempfile::NamedTempFile::new_in(temp_root())?;
        let stdout = match output {
            Some(p) => OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(p)?,
            None => temporary.reopen()?,
        };
        let label = cmd.get_program().to_string_lossy().into_owned();
        let mut child = cmd
            .stdin(input.map_or_else(Stdio::null, Stdio::from))
            .stdout(stdout)
            .stderr(Stdio::inherit())
            .process_group(0)
            .spawn()?;
        let pid = child.id() as i32;
        let start = Instant::now();
        let result = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s),
                Err(e) => break Err(e.into()),
                _ => (),
            }
            if self.cancelled.load(Ordering::Relaxed)
                || start.elapsed() > Duration::from_secs(timeout)
            {
                break Err(anyhow::anyhow!("{label} 中断或超时"));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let status = match result {
            Ok(status) => status,
            Err(error) => {
                // Keep the group leader unreaped until the last signal so its PID cannot be reused.
                for signal in [libc::SIGTERM, libc::SIGKILL] {
                    if unsafe { libc::kill(-pid, signal) } == -1 {
                        let e = io::Error::last_os_error();
                        if e.raw_os_error() == Some(libc::ESRCH) {
                            break;
                        }
                        return Err(e).with_context(|| format!("{error}；终止进程组 {pid} 失败"));
                    }
                    if signal == libc::SIGTERM {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
                child
                    .wait()
                    .with_context(|| format!("{error}；回收 {label} 失败"))?;
                return Err(error);
            }
        };
        ensure!(
            status.success(),
            "{label} 执行失败（{status}）；请检查上方错误"
        );
        if output.is_some() {
            Ok(String::new())
        } else {
            let bytes = fs::read(temporary.path())?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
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
    let name = format!("piccove-{tag}-linux-x86_64.tar.gz");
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
fn unpack(archive: &Path, destination: &Path) -> Result<(PathBuf, Manifest)> {
    ordinary(archive)?;
    let name = archive
        .file_name()
        .context("发行包名称无效")?
        .to_string_lossy();
    let sums = fs::read_to_string(archive.with_file_name("SHA256SUMS"))?;
    let matches: Vec<_> = sums
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?, w.next()?.trim_start_matches('*')))
        })
        .filter(|(_, n)| *n == name)
        .collect();
    ensure!(
        matches.len() == 1 && matches[0].0 == digest(archive)?,
        "发行包 SHA-256 不匹配"
    );
    let root = name.strip_suffix(".tar.gz").context("发行包名称无效")?;
    let v = root
        .strip_prefix("piccove-v")
        .and_then(|s| s.strip_suffix("-linux-x86_64"))
        .context("发行包名称无效")?;
    version(v)?;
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
        manifest.version == v && manifest.target == TARGET && !manifest.dirty,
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
fn config(rt: &Runtime, root: &Path) -> Result<Value> {
    ordinary(root)?;
    for p in ["compose.yml", ".env", "bin/piccove-api", "release.json"] {
        ordinary(&root.join(p))?;
        ensure!(root.join(p).is_file(), "不是完整安装：{p}");
    }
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
fn lock(root: &Path) -> Result<File> {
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
    fs2::FileExt::try_lock_exclusive(&file).context("已有运维任务正在执行")?;
    Ok(file)
}
fn health(rt: &Runtime, root: &Path) -> Result<()> {
    let c = config(rt, root)?;
    let published = &c["services"]["web"]["ports"][0]["published"];
    let port: u16 = published
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .or_else(|| published.as_str().and_then(|s| s.parse().ok()))
        .context("本机监听端口缺失或无效")?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .no_proxy()
        .build()?;
    let origin = format!("http://127.0.0.1:{port}");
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
    print!("确认继续？[y/N]：");
    io::stdout().flush()?;
    let terminal = terminal::Terminal::open()?;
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
fn environment(args: &Args) -> Result<String> {
    let origin = args
        .origin
        .as_deref()
        .context("首次安装需要 --origin https://你的域名")?;
    let url = reqwest::Url::parse(origin)?;
    ensure!(
        ["https", "http"].contains(&url.scheme())
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && !origin.ends_with('/')
            && url.query().is_none()
            && url.fragment().is_none(),
        "Origin 必须只含协议、主机及可选端口"
    );
    ensure!(
        url.scheme() == "https" || matches!(url.host_str(), Some("127.0.0.1" | "localhost")),
        "公网需要 HTTPS"
    );
    ensure!(
        args.port >= 1024
            && !args.project.is_empty()
            && args.project.len() <= 40
            && args.project.as_bytes()[0].is_ascii_lowercase()
            && args
                .project
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "端口或项目名无效"
    );
    for value in [origin, &args.contact] {
        ensure!(
            !value
                .chars()
                .any(|c| matches!(c, '\r' | '\n' | '$' | '\'' | '"')),
            "配置含不安全字符"
        );
    }
    ensure!(
        args.contact.is_empty()
            || args.contact.starts_with("https://")
            || args.contact.starts_with("mailto:"),
        "联系地址无效"
    );
    let random = || {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )
    };
    Ok(format!("COMPOSE_PROJECT_NAME={}\nPICCOVE_ORIGIN={origin}\nPICCOVE_PORT={}\nDATABASE_PASSWORD={}\nPICCOVE_ADMIN_PASSWORD={}\nCONTACT_URL={}\n",args.project,args.port,random(),random(),args.contact))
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
fn copy_new(source: &Path, dest: &Path) -> Result<()> {
    ordinary(dest)?;
    create_program_dirs(dest.parent().unwrap())?;
    let mode = fs::metadata(source)?.mode() & 0o777;
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(dest)?;
    io::copy(&mut File::open(source)?, &mut out)?;
    out.set_permissions(fs::Permissions::from_mode(mode))?;
    out.sync_all()?;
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
    let parent = dest.parent().context("目标文件无父目录")?;
    if previous.is_none() {
        create_program_dirs(parent)?;
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    write(temp.as_file_mut())?;
    let mode = previous.as_ref().map_or(new_mode, |m| m.mode() & 0o777);
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    if let Some(m) = &previous {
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

const COMMAND_LINK: &str = "/usr/local/bin/piccovectl";

fn check_link_command(root: &Path) -> Result<()> {
    if root == Path::new("/opt/piccove") {
        let link = Path::new(COMMAND_LINK);
        match fs::symlink_metadata(link) {
            Ok(m) => ensure!(
                m.is_symlink() && fs::read_link(link)? == root.join("bin/piccovectl"),
                "{COMMAND_LINK} 已被其他程序占用"
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => ordinary(link.parent().unwrap())?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn link_command(root: &Path) -> Result<()> {
    check_link_command(root)?;
    if root == Path::new("/opt/piccove") && !Path::new(COMMAND_LINK).try_exists()? {
        symlink(root.join("bin/piccovectl"), COMMAND_LINK)?;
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
    for id in old {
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
fn install(rt: &Runtime, args: &Args, bundle: &Path, manifest: &Manifest) -> Result<()> {
    ordinary(&args.directory)?;
    ensure!(
        !args.directory.exists(),
        "安装目录已存在，请使用 update 或 start"
    );
    let env = environment(args)?;
    confirm(rt, args)?;
    create_program_dirs(args.directory.parent().context("安装目录无父目录")?)?;
    fs::create_dir(&args.directory)?;
    fs::set_permissions(&args.directory, fs::Permissions::from_mode(0o755))?;
    let _lock = lock(&args.directory)?;
    for n in manifest
        .files
        .keys()
        .chain(std::iter::once(&"release.json".to_string()))
    {
        copy_new(&bundle.join(n), &args.directory.join(n))?;
    }
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(args.directory.join(".env"))?;
    f.write_all(env.as_bytes())?;
    f.sync_all()?;
    config(rt, &args.directory)?;
    build_images(rt, &args.directory)?;
    rt.compose(
        &args.directory,
        &["up", "-d", "--wait", "--wait-timeout", "120"],
        None,
    )?;
    health(rt, &args.directory)?;
    link_command(&args.directory)?;
    println!(
        "安装完成。管理员 admin；初始密码保存在 {}/.env，不在日志打印。",
        args.directory.display()
    );
    Ok(())
}
fn update(rt: &Runtime, args: &Args, bundle: &Path, new: &Manifest) -> Result<()> {
    let root = &args.directory;
    let _lock = lock(root)?;
    let compose = config(rt, root)?;
    let pending = root.join(".piccove-update-pending.json");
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
                println!("已是 {}，无需升级。", new.version);
                return Ok(());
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
    check_link_command(root)?;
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
    for name in [".env", "compose.override.yml"] {
        let source = root.join(name);
        ordinary(&source)?;
        if name == "compose.override.yml" && !source.try_exists()? {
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
    link_command(root)?;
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

fn postgres(rt: &Runtime, root: &Path, sql: &str) -> Result<String> {
    rt.compose(
        root,
        &[
            "exec",
            "-T",
            "postgres",
            "psql",
            "-X",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            "piccove",
            "-d",
            "piccove",
            "-Atqc",
            sql,
        ],
        None,
    )
}

fn storage_locations(rt: &Runtime, root: &Path) -> Result<Option<Vec<StorageLocation>>> {
    match postgres(
        rt,
        root,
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
    Ok(Some(serde_json::from_str(&postgres(rt, root, sql)?)?))
}
fn backup_locations(rt: &Runtime, root: &Path) -> Result<Vec<StorageLocation>> {
    let locations = storage_locations(rt, root)?;
    let registered = if locations.is_some() {
        "AND NOT EXISTS(SELECT 1 FROM storage_locations s WHERE s.path=i.path AND COALESCE(to_jsonb(s)->>'kind','local')='local')"
    } else {
        ""
    };
    let sql=format!("SELECT count(*) FROM (SELECT to_jsonb(i)->>'storage_root' AS path FROM images i WHERE to_jsonb(i)->>'storage_id' IS NULL) i
        WHERE path <> '/data/uploads' AND path NOT LIKE '/data/uploads/%' {registered}");
    let missing: u64 = postgres(rt, root, &sql)?.trim().parse()?;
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
    let mut command = vec![
        "run",
        "--rm",
        "--no-deps",
        "-T",
        "--name",
        &name,
        "--entrypoint",
        entrypoint,
        "api",
    ];
    command.extend_from_slice(args);
    let result = rt.command(&mut compose_command(root, &command), input, output, timeout);
    if let Err(error) = &result {
        // Killing the Docker client need not terminate a one-off container already accepted by the daemon.
        let cleanup = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let ids = cleanup
            .docker(&["ps", "-aq", "--filter", &format!("name=^/{name}$")])
            .with_context(|| format!("{error:#}；检查临时容器 {name} 失败"))?;
        if !ids.trim().is_empty() {
            cleanup
                .docker(&["rm", "-f", ids.trim()])
                .with_context(|| format!("{error:#}；清理临时容器 {name} 失败"))?;
        }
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

fn backup(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    let override_path = root.join("compose.override.yml");
    ordinary(&override_path)?;
    let mut files = vec![".env", "release.json", "compose.yml"];
    if override_path.try_exists()? {
        files.push("compose.override.yml");
    }
    config(rt, root)?;
    let _lock = lock(root)?;
    let dest = args.backup.clone().unwrap_or_else(|| {
        PathBuf::from(format!(
            "/var/backups/piccove/manual-{}",
            chrono::Utc::now().format("%Y%m%d-%H%M%S")
        ))
    });
    ensure!(
        dest.is_absolute()
            && !dest.components().any(|c| matches!(c, Component::ParentDir))
            && !dest.starts_with(root),
        "备份目录必须是安装目录外的绝对路径"
    );
    ordinary(&dest)?;
    ensure!(!dest.exists(), "备份目录已存在");
    let active = rt.compose(root, &["ps", "--status", "running", "--services"], None)?;
    ensure!(active.lines().any(|s| s == "postgres"), "数据库未运行");
    let running: Vec<_> = ["api", "web"]
        .into_iter()
        .filter(|s| active.lines().any(|v| v == *s))
        .collect();
    let parent = dest.parent().context("备份目录无父目录")?;
    fs::create_dir_all(parent)?;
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
    let usage = if locations.is_empty() {
        "SELECT pg_database_size('piccove')+COALESCE(SUM(size_bytes),0) FROM images WHERE deleted_at IS NULL"
    } else {
        "SELECT pg_database_size('piccove')+COALESCE(SUM(i.size_bytes),0) FROM images i WHERE i.deleted_at IS NULL
        AND (to_jsonb(i)->>'storage_id' IS NULL OR EXISTS(SELECT 1 FROM storage_locations l WHERE l.id=(to_jsonb(i)->>'storage_id')::uuid AND COALESCE(to_jsonb(l)->>'kind','local')='local'))"
    };
    let estimate: u64 = postgres(rt, root, usage)?.trim().parse()?;
    // fs2 uses libc::statvfs and the unprivileged f_bavail on the destination filesystem.
    let available = fs2::available_space(parent)?;
    let required = estimate.div_ceil(2) + 64 * 1024 * 1024;
    ensure!(
        available >= required,
        "备份空间不足：需要 {required} 字节，可用 {available} 字节（{}）",
        parent.display()
    );
    fs::DirBuilder::new().mode(0o700).create(&dest)?;
    let result = (|| -> Result<()> {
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
        backup_master_key(rt, root, &dest, locations.iter().any(|l| l.has_credentials))?;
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
        for entry in fs::read_dir(&dest)? {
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
        Ok(())
    })();
    let cleanup = Runtime {
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    let restart = (|| -> Result<()> {
        if !running.is_empty() {
            let mut start = vec!["up", "-d", "--wait", "--wait-timeout", "120", "--no-deps"];
            start.extend(&running);
            cleanup.compose(root, &start, None)?;
            if running.len() == 2 {
                health(&cleanup, root)?;
            }
        }
        Ok(())
    })();
    let errors: Vec<_> = [
        result.context("归档失败"),
        restart.with_context(|| format!("恢复服务 {} 失败", running.join(" "))),
    ]
    .into_iter()
    .filter_map(Result::err)
    .map(|e| format!("{e:#}"))
    .collect();
    ensure!(
        errors.is_empty(),
        "备份操作未完成，保留现场 {}。{}",
        dest.display(),
        errors.join("；")
    );
    if let Some(keep) = args.keep {
        rotate_backups(&dest, keep)?;
    }
    println!("手动备份：{}（含凭据，请妥善保管）", dest.display());
    Ok(())
}
fn backup_master_key(rt: &Runtime, root: &Path, dest: &Path, required: bool) -> Result<()> {
    let source = run_api(
        rt,
        root,
        "sh",
        &[
            "-ec",
            r#"
        key=${PICCOVE_MASTER_KEY_FILE:-/data/master.key}
        if [ "${PICCOVE_MASTER_KEY+x}" = x ]; then echo env
        elif [ -f "$key" ] && [ ! -L "$key" ]; then echo file
        elif [ -e "$key" ] || [ -L "$key" ]; then exit 1
        else echo absent; fi"#,
        ],
        None,
        None,
        120,
    )?;
    let path = dest.join("master.key");
    match source.trim() {
        "absent" => ensure!(!required, "数据库包含加密凭据，备份缺少主密钥"),
        "file" => {
            run_api(
                rt,
                root,
                "sh",
                &[
                    "-ec",
                    r#"cat "${PICCOVE_MASTER_KEY_FILE:-/data/master.key}""#,
                ],
                None,
                Some(&path),
                120,
            )?;
        }
        "env" => {
            let encoded = run_api(
                rt,
                root,
                "sh",
                &["-ec", r#"printf '%s' "$PICCOVE_MASTER_KEY""#],
                None,
                None,
                120,
            )?;
            let mut key = [0; 32];
            hex::decode_to_slice(encoded, &mut key).context("环境变量中的主密钥格式无效")?;
            atomic_write(&path, 0o600, |file| Ok(file.write_all(&key)?))?;
        }
        _ => bail!("无法确定容器主密钥来源"),
    }
    if source.trim() != "absent" {
        ensure!(fs::metadata(path)?.len() == 32, "备份的主密钥长度无效");
    }
    Ok(())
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
fn verified_backup(src: &Path) -> Result<BTreeMap<String, File>> {
    ordinary(src)?;
    ensure!(src.is_dir(), "备份目录不存在：{}", src.display());
    let sums = src.join("SHA256SUMS");
    ordinary(&sums)?;
    ensure!(sums.is_file(), "备份缺少 SHA256SUMS 普通文件");
    let mut checked = BTreeMap::new();
    for line in fs::read_to_string(sums)?.lines() {
        let (hash, name) = line.split_once(' ').context("SHA256SUMS 行格式错误")?;
        let name = name
            .strip_prefix(' ')
            .or_else(|| name.strip_prefix('*'))
            .context("SHA256SUMS 文件名格式错误")?;
        ensure!(
            Path::new(name).file_name() == Some(std::ffi::OsStr::new(name))
                && !checked.contains_key(name),
            "SHA256SUMS 文件名无效或重复：{name}"
        );
        let path = src.join(name);
        ordinary(&path)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .with_context(|| format!("打开备份文件失败：{name}"))?;
        ensure!(file.metadata()?.is_file(), "备份内容不是普通文件：{name}");
        ensure!(
            hash.eq_ignore_ascii_case(&digest_reader(&mut file)?),
            "备份 SHA-256 不匹配：{name}"
        );
        // Retain the verified inodes even if a concurrent backup rotates their directory.
        file.rewind()?;
        checked.insert(name.to_owned(), file);
    }
    for name in ["database.dump", "images.tar.gz"] {
        ensure!(checked.contains_key(name), "SHA256SUMS 缺少 {name}");
    }
    for name in ["storage-manifest.json", "master.key"] {
        let path = src.join(name);
        ordinary(&path)?;
        ensure!(
            !path.try_exists()? || checked.contains_key(name),
            "备份文件 {name} 未纳入 SHA256SUMS"
        );
    }
    Ok(checked)
}

fn restore(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    let mut checked = verified_backup(args.backup.as_deref().context("restore 需要备份目录")?)?;
    let manifest: Vec<StorageLocation> = match checked.remove("storage-manifest.json") {
        Some(f) => serde_json::from_reader(f).context("多盘备份清单损坏")?,
        None => Vec::new(),
    };
    ensure!(
        manifest
            .iter()
            .all(|l| (l.kind == "local") == l.path.is_some()),
        "存储类型与清单路径不匹配"
    );
    check_master_key(
        checked.get("master.key"),
        manifest.iter().any(|l| l.has_credentials),
    )?;
    let external: Vec<_> = manifest
        .iter()
        .filter_map(|l| Some((l, l.external_path()?)))
        .collect();
    let archives: BTreeSet<_> = external
        .iter()
        .filter_map(|(l, _)| l.archive_name())
        .collect();
    ensure!(
        archives.len() == external.len()
            && archives.iter().all(|n| checked.contains_key(n))
            && checked
                .keys()
                .filter(|n| n.starts_with("storage-") && n.ends_with(".tar.gz"))
                .count()
                == archives.len(),
        "多盘清单与已校验的存储归档不一致"
    );

    confirm(rt, args)?;
    let _lock = lock(root)?;
    let compose = config(rt, root)?;
    ensure!(
        rt.compose(
            root,
            &["ps", "--status", "running", "--services", "postgres"],
            None
        )?
        .trim()
            == "postgres",
        "数据库未运行"
    );
    let dump = checked.get_mut("database.dump").context("备份缺少数据库")?;
    let storage_sql = rt.command(
        &mut compose_command(
            root,
            &[
                "exec",
                "-T",
                "postgres",
                "pg_restore",
                "--data-only",
                "--table=storage_locations",
                "--file=-",
            ],
        ),
        Some(dump.try_clone()?),
        None,
        3600,
    )?;
    dump.rewind()?;
    check_master_key(checked.get("master.key"), dump_requires_key(&storage_sql)?)?;
    if let Some(file) = checked.get_mut("master.key") {
        let expected = digest_reader(file)?;
        file.rewind()?;
        // An environment override takes precedence over /data/master.key at the next API start.
        let override_key = compose["services"]["api"]["environment"]["PICCOVE_MASTER_KEY"].as_str();
        if let Some(encoded) = override_key {
            let mut key = [0; 32];
            hex::decode_to_slice(encoded, &mut key).context("部署环境的主密钥格式无效")?;
            ensure!(
                hex::encode(Sha256::digest(key)) == expected,
                "部署环境主密钥与备份不匹配，请先修正部署配置"
            );
        } else if let Some(path) = compose["services"]["api"]["environment"]
            ["PICCOVE_MASTER_KEY_FILE"]
            .as_str()
            .filter(|p| *p != "/data/master.key")
        {
            let checksum = run_api(rt, root, "sha256sum", &[path], None, None, 120)?;
            ensure!(
                checksum.split_whitespace().next() == Some(&expected),
                "部署配置指定的密钥文件与备份不匹配"
            );
        }
    }
    let mounts = compose["services"]["api"]["volumes"]
        .as_array()
        .context("API 缺少存储挂载")?;
    let mut destinations = Vec::new();
    for path in std::iter::once(UPLOADS).chain(external.iter().map(|(_, path)| *path)) {
        let p = Path::new(path);
        ensure!(
            p.is_absolute()
                && p.parent().is_some()
                && !p.components().any(|c| c == Component::ParentDir)
                && !destinations
                    .iter()
                    .any(|other: &&Path| other.starts_with(p) || p.starts_with(other)),
            "备份清单的恢复目录无效或重叠：{path}"
        );
        destinations.push(p);
        ensure!(
            !mounts
                .iter()
                .filter_map(|m| m["target"].as_str())
                .map(Path::new)
                .any(|target| target != p && target.starts_with(p)),
            "恢复目录含其他挂载，无法安全清空：{path}"
        );
        let mount = mounts
            .iter()
            .filter_map(|m| Some((Path::new(m["target"].as_str()?), m)))
            .filter(|(target, _)| p.starts_with(target))
            .max_by_key(|(target, _)| target.components().count());
        ensure!(
            mount.is_some_and(
                |(_, m)| matches!(m["type"].as_str(), Some("bind" | "volume"))
                    && m["read_only"] != true
            ),
            "恢复目录缺少可写挂载：{path}"
        );
        run_api(rt, root, "sh", &["-c", r#"
            if [ "$1" = /data/uploads ] && [ ! -e "$1" ] && [ ! -L "$1" ]; then test -w /data
            else test -d "$1" && test -w "$1" && test -x "$1" && [ "$(realpath "$1")" = "$1" ]; fi"#, "sh", path],
            None, None, 120).with_context(|| format!("无法写入 API 容器中的恢复目录 {path}"))?;
    }

    let mut seen_identities = BTreeSet::new();
    for path in std::iter::once(UPLOADS).chain(external.iter().map(|(_, path)| *path)) {
        let stat = run_api(
            rt,
            root,
            "sh",
            &["-c", r#"mkdir -p "$1" && stat -c '%d:%i' "$1""#, "sh", path],
            None,
            None,
            120,
        )?;
        ensure!(
            seen_identities.insert(stat.trim().to_owned()),
            "恢复目录指向同一物理挂载，拒绝相互覆盖：{path}"
        );
    }

    rt.compose(root, &["stop", "api", "web"], None)?;
    rt.command(
        &mut compose_command(
            root,
            &[
                "exec",
                "-T",
                "postgres",
                "pg_restore",
                "--clean",
                "--if-exists",
                "--no-owner",
                "--no-privileges",
                "--single-transaction",
                "-U",
                "piccove",
                "-d",
                "piccove",
            ],
        ),
        checked.remove("database.dump"),
        None,
        3600,
    )
    .context("恢复数据库失败")?;
    let registered = storage_locations(rt, root)?.unwrap_or_default();
    ensure!(
        manifest.iter().all(|l| registered
            .iter()
            .any(|r| r.id == l.id && r.kind == l.kind && r.path == l.path)),
        "存储清单与恢复数据库的登记不一致"
    );
    check_master_key(
        checked.get("master.key"),
        registered.iter().any(|l| l.has_credentials),
    )?;
    for location in &registered {
        if let Some(path) = location.external_path() {
            if !external.iter().any(|(l, _)| l.id == location.id) {
                let sql=format!("SELECT count(*) FROM images i JOIN storage_locations s ON s.id=(to_jsonb(i)->>'storage_id')::uuid OR (to_jsonb(i)->>'storage_id' IS NULL AND s.path=i.storage_root) WHERE s.id='{}'",location.id);
                ensure!(
                    postgres(rt, root, &sql)?.trim() == "0",
                    "备份缺少已登记文件的归档：{path}"
                );
            }
        }
    }
    if let Some(key) = checked.remove("master.key") {
        run_api(
            rt,
            root,
            "sh",
            &[
                "-ec",
                r#"umask 077
            tmp=$(mktemp /data/.master.key.XXXXXX)
            trap 'rm -f "$tmp"' EXIT
            cat > "$tmp"
            test "$(wc -c < "$tmp")" -eq 32
            chmod 600 "$tmp"
            test ! -d /data/master.key
            mv -f "$tmp" /data/master.key"#,
            ],
            Some(key),
            None,
            120,
        )
        .context("恢复主密钥失败")?;
    }
    run_api(rt, root, "sh", &["-c", "mkdir -p /data/uploads && find /data/uploads -mindepth 1 -delete && tar -xzf - -C /data"],
        checked.remove("images.tar.gz"), None, 3600).context("恢复默认原图目录失败")?;
    for (location, path) in &external {
        let archive = location.archive_name().context("本机目录缺少归档名")?;
        run_api(
            rt,
            root,
            "sh",
            &[
                "-c",
                r#"find "$1" -mindepth 1 -delete && tar -xzf - -C "$1""#,
                "sh",
                path,
            ],
            checked.remove(&archive),
            None,
            3600,
        )
        .with_context(|| format!("恢复 {path} 失败"))?;
    }
    if registered.iter().any(|l| l.kind == "local") {
        // Old and new dev:ino values can swap places. Rebind all rows in one transaction.
        let mut sql = String::from("BEGIN; UPDATE storage_locations l SET identity=id::text WHERE COALESCE(to_jsonb(l)->>'kind','local')='local';");
        for location in registered {
            let Some(path) = location.local_path() else {
                continue;
            };
            let stat = run_api(rt, root, "stat", &["-c", "%d:%i", path], None, None, 120)
                .with_context(|| format!("读取 {path} 的设备号和 inode 失败"))?;
            let (dev, ino) = stat.trim().split_once(':').context("存储身份格式错误")?;
            let (dev, ino) = (dev.parse::<u64>()?, ino.parse::<u64>()?);
            sql.push_str(&format!(
                "UPDATE storage_locations SET identity='{dev}:{ino}' WHERE id='{}';",
                location.id
            ));
        }
        sql.push_str("COMMIT;");
        postgres(rt, root, &sql).context("重绑存储目录身份失败")?;
    }
    rt.compose(root, &["up", "-d", "--wait", "--wait-timeout", "120"], None)?;
    health(rt, root)?;
    println!("数据库与原图恢复完成。");
    Ok(())
}
fn dispatch(rt: &Runtime, args: &Args) -> Result<()> {
    if ["help", ""].contains(&args.action.as_str()) {
        println!("piccovectl reset-2fa <username> [--install-dir 目录]  重置二步验证并注销该账号的全部会话");
        println!("piccovectl                              打开中文运维菜单\npiccovectl update                       更新到最新稳定版并重启\npiccovectl status|start|stop|restart|logs|health\npiccovectl backup [--backup 目录] [--keep N]  手动备份并可轮转历史备份\npiccovectl restore --backup 目录          恢复数据库与全部原图\npiccovectl install --origin https://域名\npiccovectl web-manager\n自动识别程序所在的安装目录，默认 /opt/piccove。命令直接执行，无需确认参数。\n高级选项：--directory 其他实例目录；update --version X.Y.Z 或 --archive 包路径。\n仅 Linux x86_64；依赖 Docker Compose。升级成功不保留历史程序版本、不自动备份。");
        return Ok(());
    }
    if args.action == "web-manager" {
        return web::run(rt, &args.directory);
    }
    if args.action == "menu" {
        return menu(rt, &args.directory);
    }
    if ["install", "update", "upgrade"].contains(&args.action.as_str()) {
        ensure!(
            std::env::consts::OS == "linux" && std::env::consts::ARCH == "x86_64",
            "仅支持 Linux x86_64"
        );
        let manager = service::Service::prepare(&args.directory)?;
        if args.action != "install" {
            config(rt, &args.directory)?;
        }
        let work = tempfile::Builder::new()
            .prefix("piccove-download-")
            .tempdir_in(temp_root())?;
        let archive = match &args.archive {
            Some(p) => p.canonicalize()?,
            None => fetch(work.path(), args.version.as_deref())?,
        };
        let (bundle, manifest) = unpack(&archive, &work.path().join("stage"))?;
        if args.action == "install" {
            install(rt, args, &bundle, &manifest)?;
        } else {
            update(rt, args, &bundle, &manifest)?;
        }
        manager
            .enable(rt)
            .context("网站安装或升级已完成，但管理服务启用失败；请检查服务配置与日志")
    } else if args.action == "backup" {
        backup(rt, args)
    } else if args.action == "restore" {
        restore(rt, args)
    } else {
        config(rt, &args.directory)?;
        if args.action == "health" {
            return health(rt, &args.directory);
        }
        let _lock = lock(&args.directory)?;
        if args.action == "reset-2fa" {
            let sql = format!("DO $$ DECLARE target uuid; BEGIN
                UPDATE users SET {}, security_version=security_version+1 WHERE username='{}' RETURNING id INTO target;
                IF NOT FOUND THEN RAISE EXCEPTION '用户不存在'; END IF;
                DELETE FROM sessions WHERE user_id=target;
                END; $$", account::CLEAR_TOTP, args.username);
            rt.compose(
                &args.directory,
                &[
                    "exec",
                    "-T",
                    "postgres",
                    "psql",
                    "-X",
                    "-v",
                    "ON_ERROR_STOP=1",
                    "-U",
                    "piccove",
                    "-d",
                    "piccove",
                    "-c",
                    &sql,
                ],
                None,
            )?;
            println!("已重置 {} 的二步验证并注销全部会话", args.username);
            return Ok(());
        }
        ensure!(
            !args.directory.join(".piccove-update-pending.json").exists()
                || matches!(args.action.as_str(), "status" | "logs" | "stop"),
            "升级未完成，拒绝启动；请检查升级记录"
        );
        let cmd = match args.action.as_str() {
            "status" => vec!["ps"],
            "logs" => vec!["logs", "--tail=100"],
            "start" => vec!["up", "-d", "--wait", "--wait-timeout", "120"],
            "restart" => vec!["restart", "api", "web"],
            "stop" => {
                confirm(rt, args)?;
                vec!["stop"]
            }
            _ => bail!("未知操作"),
        };
        print!("{}", rt.compose(&args.directory, &cmd, None)?);
        Ok(())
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
        let status = match config(rt, root)
            .and_then(|_| rt.compose(root, &["ps", "--format", "{{.Service}}: {{.Status}}"], None))
        {
            Ok(status) => status.trim_end().to_string(),
            Err(e) => format!("  服务状态不可用：{e}"),
        };
        if rt.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(index) = terminal::select(rt, root, &installed, &status, &mut selected)? else {
            return Ok(());
        };
        let (action, label) = terminal::ITEMS[index];
        let mut args = Args::parse(
            [
                action.to_string(),
                "--directory".into(),
                root.display().to_string(),
            ]
            .into_iter(),
        )?;
        args.yes = false;
        println!("\n── {label} ──");
        match dispatch(rt, &args) {
            Ok(()) => println!("操作完成。"),
            Err(e) => eprintln!("操作失败：{e:#}"),
        }
        if rt.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        print!("\n按回车返回菜单，Ctrl+C 退出…");
        io::stdout().flush()?;
        let terminal = terminal::Terminal::open()?;
        loop {
            match terminal.key(&rt.cancelled)? {
                terminal::Key::Enter => break,
                terminal::Key::Exit => return Ok(()),
                _ => (),
            }
        }
    }
}

pub fn run() -> Result<()> {
    let mut args = Args::parse(std::env::args().skip(1))?;
    if args.action.is_empty() {
        args.action = "menu".into();
    }
    dispatch(&Runtime::new()?, &args)
}
#[cfg(test)]
mod tests {
    use super::*;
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
    fn detects_installation_from_executable_not_working_directory() {
        let t = tempfile::tempdir().unwrap();
        let executable = t.path().join("bin/piccovectl");
        assert_eq!(
            installation_directory(Some(&executable)),
            Path::new("/opt/piccove")
        );
        fs::write(t.path().join("compose.yml"), "fixture").unwrap();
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
        ] {
            assert!(Args::parse(words.into_iter().map(str::to_string)).is_err());
        }
    }
    #[test]
    fn backup_and_restore_arguments() {
        let parse = |words: &[&str]| Args::parse(words.iter().map(|s| s.to_string()));
        assert_eq!(parse(&["backup", "--keep", "1"]).unwrap().keep, Some(1));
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
        ] {
            assert!(parse(&words).is_err(), "{words:?}");
        }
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
    fn configuration_keeps_secrets_out_of_output() {
        let a = Args::parse(
            ["install", "--origin", "https://img.example.com"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        let env = environment(&a).unwrap();
        assert!(env.contains("PICCOVE_ORIGIN=https://img.example.com"));
        assert_ne!(env, environment(&a).unwrap());
        let a = Args::parse(
            ["install", "--origin", "https://img.example.com/$bad"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert!(environment(&a).is_err());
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
        let name = "piccove-v1.2.3-linux-x86_64";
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
            target: TARGET.into(),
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
        for extra in [
            ("piccove-v1.2.3-linux-x86_64/.env", false),
            ("piccove-v1.2.3-linux-x86_64/web/link", true),
            ("outside/file", false),
        ] {
            let t = tempfile::tempdir().unwrap();
            let a = archive_fixture(t.path(), Some(extra));
            assert!(unpack(&a, &t.path().join("out")).is_err());
        }
    }
}
