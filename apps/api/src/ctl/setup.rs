use super::*;
use std::net::TcpListener;

pub(super) const PENDING: &str = ".piccove-install-pending.json";
pub(super) const DNS_INPUT: &str = ".piccove-install-cloudflare.ini";
pub(super) const DEFAULT_PORT: u16 = 18081;
const DEFAULT_PROJECT: &str = "piccove-tu";

pub(super) fn port(value: &str) -> Result<u16> {
    let port: u16 = value.parse().context("端口须为 1024–65535 的整数")?;
    ensure!(port >= 1024, "端口须为 1024–65535 的整数");
    Ok(port)
}

pub(super) fn origin(value: &str) -> Result<url::Url> {
    let url = url::Url::parse(value).context("Origin 不是有效网址")?;
    ensure!(
        matches!(url.scheme(), "https" | "http")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && !value.ends_with('/')
            && url.query().is_none()
            && url.fragment().is_none()
            && !value.contains(['\r', '\n', '$', '\'', '"', '\\'])
            && !value.chars().any(char::is_whitespace)
            && value
                .split_once("://")
                .is_some_and(|(_, authority)| !authority.contains(['/', '@'])),
        "Origin 必须只含协议、主机及可选端口"
    );
    ensure!(
        url.scheme() == "https" || matches!(url.host_str(), Some("127.0.0.1" | "localhost")),
        "公网需要 HTTPS"
    );
    Ok(url)
}

pub(super) fn contact(value: &str) -> Result<()> {
    ensure!(
        (value.is_empty() || value.starts_with("https://") || value.starts_with("mailto:"))
            && !value.contains(['\r', '\n', '$', '\'', '"']),
        "联系地址须为空、https:// 网址或 mailto: 地址"
    );
    Ok(())
}

fn project(value: &str) -> Result<()> {
    ensure!(
        value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && value.len() <= 40
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "项目名须以小写字母开头，由 1–40 位小写字母、数字或连字符组成"
    );
    Ok(())
}

pub(super) fn free_port(port: u16) -> Result<()> {
    TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("无法使用本机端口 {port}，请通过 --port 选择空闲端口"))?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Fresh,
    Retained,
    Pending,
    Installed,
}

fn state(root: &Path) -> Result<State> {
    ordinary(root)?;
    if !root.try_exists()? {
        return Ok(State::Fresh);
    }
    if root.join(PENDING).try_exists()? {
        return Ok(State::Pending);
    }
    for (marker, action) in [
        (UPDATE_PENDING, "update"),
        (restore::PENDING, "restore --backup"),
        (operations::UNINSTALL_PENDING, "uninstall"),
    ] {
        ensure!(
            !root.join(marker).try_exists()?,
            "存在未完成的运维任务，请先执行 piccovectl {action}"
        );
    }
    if CORE.iter().all(|p| root.join(p).is_file()) {
        return Ok(State::Installed);
    }
    ensure!(
        !root.join("compose.yml").try_exists()?
            && !root.join("release.json").try_exists()?
            && !root.join("bin/piccove-api").try_exists()?,
        "安装文件不完整，请检查原安装目录和安装记录"
    );
    if root.join(".env").try_exists()? {
        return Ok(State::Retained);
    }
    for entry in fs::read_dir(root)? {
        ensure!(
            entry?.file_name() == ".piccove-ops.lock",
            "目标目录已有其他文件，请核对安装目录"
        );
    }
    Ok(State::Fresh)
}

// Only public deployment choices go into the journal. Credentials live exclusively in .env.
#[derive(Serialize, Deserialize)]
struct Site {
    origin: String,
    port: u16,
    contact: String,
    project: String,
    username: String,
    retained: bool,
    #[serde(default)]
    ingress: Option<https::Request>,
    #[serde(skip)]
    pasted_token: Option<String>,
}

impl Site {
    fn collect(
        rt: &Runtime,
        args: &Args,
        retained: Option<&EnvFile>,
        interactive: bool,
    ) -> Result<Self> {
        let project_name = if let Some(env) = retained {
            let name = env.required("COMPOSE_PROJECT_NAME")?;
            ensure!(
                args.project.as_ref().is_none_or(|p| *p == name),
                "重装必须保留原 Compose 项目名 {name}"
            );
            ensure!(
                args.admin_username.is_none(),
                "保留数据重装沿用数据库中的管理员账号"
            );
            env.required("DATABASE_PASSWORD")?;
            name
        } else {
            let name = args.project.as_deref().unwrap_or(DEFAULT_PROJECT);
            project(name)?;
            name.to_string()
        };
        let mut selected = args.origin.clone();
        let mut ingress = https::Request::from_args(args);
        let mut pasted_token = None;
        if selected.is_none() {
            ensure!(interactive, "非交互安装必须指定 --origin 或 --domain");
            match terminal::prompt_line("1) 公网域名 + 自动配置宿主机 Nginx 与 HTTPS 443 证书（推荐全新服务器）\n2) 公网域名 + 接入已有反向代理\n3) 本机或 SSH 隧道试用\n请选择访问方式", "1", &rt.cancelled)?.trim() {
                "1" => {
                    let domain = acme::domain(&terminal::prompt_line("请输入完整域名", "", &rt.cancelled)?)?;
                    let dns = match terminal::prompt_line("1) HTTP-01（域名解析到本机，公网开放 80）\n2) Cloudflare DNS-01\n请选择验证方式","1",&rt.cancelled)?.trim() {
                        "1" => None,
                        "2" => {
                            let path = terminal::prompt_line("Cloudflare 凭据文件（回车可无回显粘贴 API Token）","",&rt.cancelled)?;
                            if path.is_empty() {
                                let secret = terminal::prompt_secret("Cloudflare API Token：",&rt.cancelled)?;
                                pasted_token = Some(cloudflare::token(&secret)?.to_owned());
                                Some(args.directory.join(DNS_INPUT))
                            } else { Some(std::path::absolute(path)?) }
                        }
                        _ => bail!("请选择 1 或 2"),
                    };
                    selected = Some(format!("https://{domain}"));
                    ingress = Some(https::Request{domain,dns});
                }
                "2" => {
                    let value = terminal::prompt_line("请输入完整的 HTTPS Origin", "", &rt.cancelled)?;
                    ensure!(value.starts_with("https://"), "公网域名需要 https://");
                    selected = Some(value);
                }
                "3" => (),
                _ => bail!("请选择 1、2 或 3"),
            }
        }
        if let Some(path) = ingress
            .as_ref()
            .and_then(|s| s.dns.as_ref())
            .filter(|_| pasted_token.is_none())
        {
            cloudflare::token(std::str::from_utf8(&acme::read_secret(path)?)?)?;
        }
        let listen = if let Some(port) = args.port {
            free_port(port)?;
            port
        } else if interactive {
            loop {
                let value = terminal::prompt_line(
                    "本机监听端口",
                    &DEFAULT_PORT.to_string(),
                    &rt.cancelled,
                )?;
                let listen = match port(&value) {
                    Ok(listen) => listen,
                    Err(e) => {
                        eprintln!("{e}");
                        continue;
                    }
                };
                match free_port(listen) {
                    Ok(()) => break listen,
                    Err(e)
                        if e.downcast_ref::<io::Error>()
                            .is_some_and(|err| err.kind() == io::ErrorKind::AddrInUse) =>
                    {
                        eprintln!("{e:#}")
                    }
                    Err(e) => return Err(e),
                }
            }
        } else {
            free_port(DEFAULT_PORT)?;
            DEFAULT_PORT
        };
        let selected = selected.unwrap_or_else(|| format!("http://127.0.0.1:{listen}"));
        origin(&selected)?;
        let address = match &args.contact {
            Some(value) => value.clone(),
            None if interactive => terminal::prompt_line("联系地址（可留空）", "", &rt.cancelled)?,
            None => String::new(),
        };
        contact(&address)?;
        let username = match (&args.admin_username, retained) {
            (_, Some(env)) => env
                .get("PICCOVE_ADMIN_USERNAME")
                .unwrap_or_else(|| "admin".into()),
            (Some(name), _) => name.clone(),
            (None, _) if interactive => {
                terminal::prompt_line("初始管理员用户名", "admin", &rt.cancelled)?
            }
            _ => "admin".into(),
        };
        ensure!(
            account::valid_username(&username),
            "管理员用户名须为 3–32 位字母、数字、下划线或连字符"
        );
        Ok(Self {
            origin: selected,
            port: listen,
            contact: address,
            project: project_name,
            username,
            retained: retained.is_some(),
            ingress,
            pasted_token,
        })
    }

    fn write_env(&self, root: &Path, env: Option<&EnvFile>, password: Option<&str>) -> Result<()> {
        let port = self.port.to_string();
        let mut changes = vec![
            ("PICCOVE_ORIGIN", self.origin.as_str()),
            ("PICCOVE_PORT", port.as_str()),
            ("CONTACT_URL", self.contact.as_str()),
        ];
        let database;
        if self.ingress.is_some() {
            changes.push(("PICCOVE_TRUST_PROXY", "true"));
        }
        if env.is_none() {
            ensure!(
                !self.retained,
                "保留数据重装缺少原 .env，请从备份恢复数据库凭据"
            );
            database = account::generate_password()?;
            changes.extend([
                ("COMPOSE_PROJECT_NAME", self.project.as_str()),
                ("DATABASE_PASSWORD", &database),
                ("PICCOVE_ADMIN_USERNAME", &self.username),
                (ADMIN_PASSWORD, password.context("缺少初始密码")?),
            ]);
        } else if self.retained {
            changes.push((ADMIN_PASSWORD, ""));
        }
        env.unwrap_or(&EnvFile::default()).update(root, &changes)
    }
}

fn initial_password(rt: &Runtime, interactive: bool) -> Result<String> {
    if interactive {
        let password = terminal::prompt_secret(
            "初始管理员密码（回车自动生成 24 位随机强密码）：",
            &rt.cancelled,
        )?;
        if !password.is_empty() {
            ensure!(account::valid_password(&password), "密码须为 12–128 字节");
            ensure!(
                password == terminal::prompt_secret("请再次输入初始密码：", &rt.cancelled)?,
                "两次输入的密码不一致"
            );
            return Ok(password);
        }
    }
    account::generate_password()
}

pub(super) const DOCKER_CHECKS: &[(&str, &[&str])] = &[
    ("Docker Engine", &["info"]),
    ("Docker Compose", &["compose", "version"]),
    ("Docker Buildx", &["buildx", "version"]),
];

fn missing_docker(rt: &Runtime, start: bool) -> Result<Vec<&'static str>> {
    let mut missing = Vec::new();
    for &(name, cmd) in DOCKER_CHECKS {
        if let Err(e) = rt.docker(cmd) {
            eprintln!("{name} 检查失败：{e:#}");
            if start && cmd == ["info"] && executable_on_path("docker") {
                match service::start_docker(rt) {
                    Ok(()) => {
                        rt.docker(cmd)
                            .context("Docker 启动后 docker info 仍失败，请检查守护进程")?;
                        continue;
                    }
                    Err(e) if executable_on_path("dockerd") => return Err(e),
                    Err(e) => eprintln!("启动 Docker 失败，未找到 dockerd：{e:#}"),
                }
            }
            missing.push(name);
        }
    }
    Ok(missing)
}

fn ensure_docker(rt: &Runtime, args: &Args, interactive: bool) -> Result<()> {
    let missing = missing_docker(rt, true)?;
    if missing.is_empty() {
        return Ok(());
    }
    if !args.install_docker {
        ensure!(
            interactive,
            "缺少 {}。请手动安装或指定 --install-docker",
            missing.join("、")
        );
        let reply = terminal::prompt_line(
            "未检测到完整的 Docker Engine / Compose / Buildx，是否通过系统官方源自动安装？[y/N]",
            "",
            &rt.cancelled,
        )?;
        ensure!(
            matches!(reply.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
            "已取消 Docker 安装，请安装所缺组件后重试"
        );
    }
    install_docker(rt)
        .context("通过系统软件源安装 Docker 失败，请核对上述错误并手动处理软件包冲突")?;
    let missing = missing_docker(rt, false)?;
    ensure!(
        missing.is_empty(),
        "安装后仍无法使用 {}，请检查 Docker 服务及插件",
        missing.join("、")
    );
    Ok(())
}

fn install_docker(rt: &Runtime) -> Result<()> {
    let release = fs::read_to_string("/etc/os-release")
        .context("无法识别系统，请手动安装 Docker Engine、Compose 和 Buildx")?;
    let field = |key: &str| {
        release
            .lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim_matches(['\'', '"']))
            .unwrap_or("")
    };
    let run = |cmd: &[&str]| -> Result<()> {
        let mut command = Command::new(cmd[0]);
        command
            .args(&cmd[1..])
            .env("DEBIAN_FRONTEND", "noninteractive")
            .stdin(Stdio::null());
        let finished = rt
            .execute(&mut command, Some(900))
            .with_context(|| format!("执行 {} 失败", cmd.join(" ")))?;
        ensure!(finished, "Docker 安装已中断");
        Ok(())
    };
    let packages = [
        "docker-ce",
        "docker-ce-cli",
        "containerd.io",
        "docker-buildx-plugin",
        "docker-compose-plugin",
    ];
    let id = field("ID");
    match id {
        "alpine" => {
            run(&["apk", "add", "--no-cache", "docker", "docker-cli-compose", "docker-cli-buildx"])?;
            run(&["rc-update", "add", "docker", "default"])?;
        }
        "debian" | "ubuntu" => {
            let suite = field("VERSION_CODENAME");
            ensure!(
                !suite.is_empty() && suite.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "发行版代号无效，请手动配置 Docker 官方源"
            );
            let inventory = rt.command(
                Command::new("dpkg-query").args(["-W","-f","${db:Status-Status} ${Package}\n"]), None,None,60
            ).context("查询已安装的冲突包失败")?;
            let incompatible = ["docker.io", "docker-compose", "docker-compose-v2", "docker-doc",
                "docker-buildx", "podman-docker", "containerd", "runc"];
            let conflicts: Vec<_> = inventory.lines().filter_map(|line| line.strip_prefix("installed "))
                .filter(|name| incompatible.contains(name)).collect();
            ensure!(conflicts.is_empty(), "检测到与 Docker CE 冲突的软件包 {}，请先手动处理", conflicts.join("、"));

            let repo = format!("https://download.docker.com/linux/{id}");
            let key = Path::new("/etc/apt/keyrings/docker.asc");
            let arch = rt.command(Command::new("dpkg").arg("--print-architecture"), None, None, 30).context("查询 Debian 包架构失败")?;
            let source = Path::new("/etc/apt/sources.list.d/docker.sources");
            let entry = format!(
                "Types: deb\nURIs: {repo}\nSuites: {suite}\nComponents: stable\nArchitectures: {}\nSigned-By: {}\n",
                arch.trim(), key.display()
            );
            let exists = source.try_exists()?;
            if exists {
                ensure!(fs::read_to_string(source)?.trim() == entry.trim(),
                    "已有 {} 与目标源配置不同，请核对后手动安装 Docker", source.display());
            }
            run(&["apt-get", "update"])?;
            run(&["apt-get", "install", "-y", "--no-remove", "ca-certificates", "curl", "gnupg"])?;
            let work = tempfile::tempdir_in(temp_root())?;
            let candidate = work.path().join("docker.asc");
            download(&format!("{repo}/gpg"), &candidate, 65536)?;
            atomic_write(key, 0o644, |out| {
                io::copy(&mut File::open(candidate)?, out)?;
                Ok(())
            })?;
            if !exists {
                atomic_write(source, 0o644, |out| Ok(out.write_all(entry.as_bytes())?))?;
            }
            run(&["apt-get", "update"])?;
            let mut cmd = vec!["apt-get", "install", "-y", "--no-remove"];
            cmd.extend(packages);
            run(&cmd)?;
        }
        "rhel" | "rocky" | "almalinux" | "centos" => {
            run(&["dnf", "-y", "install", "dnf-plugins-core"])?;
            run(&["dnf", "config-manager", "--add-repo", "https://download.docker.com/linux/centos/docker-ce.repo"])?;
            let mut cmd = vec!["dnf", "-y", "--setopt=obsoletes=0", "install"];
            cmd.extend(packages);
            run(&cmd)?;
        }
        _ => bail!("暂不支持在 {id} 自动安装，请按发行版官方说明安装 Docker Engine、Compose v2 和 Buildx 后重试"),
    }
    service::start_docker(rt)
}

pub(super) fn run(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    let initial = state(root)?;
    if args.action == "install" {
        ensure!(
            !root.try_exists()?,
            "安装目录已存在，请使用 setup、update 或 start"
        );
    }
    if initial == State::Installed {
        operations::print_access(rt, root, &EnvFile::read(root)?)?;
        println!(
            "运行 piccovectl 打开菜单，piccovectl config 修改站点配置，piccovectl update 升级。"
        );
        return Ok(());
    }
    let interactive = args.action == "setup" && !args.explicit_yes && terminal::available();
    let manager = service::Service::prepare(root)?;
    command_slot(root, Path::new(COMMAND_LINK))?;
    let saved = if root.join(".env").try_exists()? {
        Some(EnvFile::read(root)?)
    } else {
        None
    };
    let journal = root.join(PENDING);
    let mut previous_release = None;
    let mut saved_ingress: Option<https::Request> = None;
    let mut staged_dns = false;
    let site = if initial == State::Pending {
        let bytes = fs::read(&journal).context("读取中断安装记录失败")?;
        let record: Value = serde_json::from_slice(&bytes).context("安装记录损坏")?;
        previous_release = record["version"].as_str().map(version).transpose()?;
        saved_ingress = serde_json::from_value(record["ingress"].clone())?;
        staged_dns = record["staged_dns"].as_bool().unwrap_or(false);
        match record.get("site") {
            Some(site) => {
                Some(serde_json::from_value(site.clone()).context("安装记录中的站点参数损坏")?)
            }
            None => {
                ensure!(saved.is_some(), "中断安装缺少 .env 和站点参数");
                None
            }
        }
    } else {
        Some(Site::collect(rt, args, saved.as_ref(), interactive)?)
    };
    let previous_ingress = site
        .as_ref()
        .and_then(|s| s.ingress.clone())
        .or(saved_ingress);
    let new_origin = args.origin.as_ref().filter(|_| initial == State::Pending);
    let ingress = if let Some(address) = new_origin {
        origin(address)?;
        https::Request::from_args(args)
    } else {
        previous_ingress.clone()
    };
    if initial == State::Pending {
        if let Some(source) = ingress.as_ref().and_then(|s| s.dns.as_ref()) {
            cloudflare::token(std::str::from_utf8(&acme::read_secret(source)
                .context("可用 setup --domain 原域名 --dns-cloudflare 凭据文件继续，也可用 --origin 切换外部反代")?)?)?;
        }
    }
    staged_dns |= site.as_ref().is_some_and(|s| s.pasted_token.is_some());
    if initial == State::Pending && saved.is_none() {
        ensure!(
            !root.join("compose.yml").try_exists()? && !root.join("release.json").try_exists()?,
            "中断安装缺少已使用的 .env，请从备份恢复数据库凭据"
        );
    }
    let password = if saved.is_none() {
        Some(initial_password(rt, interactive)?)
    } else {
        None
    };
    ensure_docker(rt, args, interactive)?;
    with_bundle(args, |bundle, manifest| {
        create_program_dirs(root)?;
        let _lock = lock(root, &args.action)?;
        ensure!(
            state(root)? == initial,
            "读取安装状态后现场已变化，请重新运行 setup"
        );
        let saved = if root.join(".env").try_exists()? {
            Some(EnvFile::read(root)?)
        } else {
            None
        };
        if let Some(previous) = previous_release {
            ensure!(
                version(&manifest.version)? >= previous,
                "拒绝使用更旧的发行包继续安装，请使用相同或更高版本"
            );
        }
        let names = manifest
            .files
            .keys()
            .map(String::as_str)
            .chain(["release.json"]);
        if initial != State::Pending {
            for name in names.clone() {
                let path = root.join(name);
                ensure!(
                    !path.try_exists()?,
                    "目标文件已存在，请核对：{}",
                    path.display()
                );
            }
            atomic_write(&journal, 0o600, |f| {
                Ok(serde_json::to_writer(
                    f,
                    &json!({"site":site,"version":manifest.version,"staged_dns":staged_dns}),
                )?)
            })?;
            if let Some(token) = site.as_ref().and_then(|s| s.pasted_token.as_ref()) {
                write_replacement(&root.join(DNS_INPUT), None, 0o600, |f| {
                    Ok(writeln!(f, "dns_cloudflare_api_token = {token}")?)
                })?;
            }
        }
        if let Some(site) = &site {
            if let Some(env) = &saved {
                env.required("DATABASE_PASSWORD")?;
                ensure!(
                    env.required("COMPOSE_PROJECT_NAME")? == site.project,
                    "现场项目名与安装记录不同"
                );
            }
            if initial != State::Pending || saved.is_none() || site.retained {
                site.write_env(root, saved.as_ref(), password.as_deref())?;
            }
        }
        // An explicit new entrance can recover an interrupted managed installation after a conflict.
        if let Some(address) = new_origin {
            let env = EnvFile::read(root)?;
            let mut changes = vec![("PICCOVE_ORIGIN", address.as_str())];
            if ingress.is_some() || previous_ingress.is_some() {
                changes.push((
                    "PICCOVE_TRUST_PROXY",
                    if ingress.is_some() { "true" } else { "false" },
                ));
            }
            env.update(root, &changes)?;
        }
        let ingress = ingress.as_ref();
        atomic_write(&journal, 0o600, |f| {
            Ok(serde_json::to_writer(
                f,
                &json!({"version":manifest.version,"ingress":ingress,"staged_dns":staged_dns}),
            )?)
        })?;
        for name in names {
            let dest = root.join(name);
            if initial == State::Pending && dest.try_exists()? {
                ordinary(&dest)?;
                if let Some(expected) = manifest.files.get(name) {
                    if digest(&dest)? == *expected {
                        continue;
                    }
                }
                replace(&bundle.join(name), &dest)?;
            } else {
                let mut source = File::open(bundle.join(name))?;
                write_replacement(&dest, None, source.metadata()?.mode() & 0o777, |out| {
                    io::copy(&mut source, out)?;
                    Ok(())
                })?;
            }
        }
        config(rt, root)?;
        build_images(rt, root)?;
        rt.compose(root, &["up", "-d", "--wait", "--wait-timeout", "120"], None)?;
        health(rt, root)?;
        let admins = operations::admins(rt, root)?;
        ensure!(!admins.trim().is_empty(), "数据库中未找到已初始化的管理员");
        manager
            .handoff(rt, root)
            .context("网站已启动，宿主机管理服务尚未就绪，修复后可再次运行 setup")?;
        link_command(root, Path::new(COMMAND_LINK))?;
        https::recover(Path::new("/"), root)?;
        let env = EnvFile::read(root)?;
        let port = port(&env.get("PICCOVE_PORT").unwrap_or_else(|| "8080".into()))?;
        https::change(rt, Path::new("/"), root, ingress, port, None, || Ok(()))?;
        if ingress.is_some_and(|s| s.dns.is_some()) || staged_dns {
            let durable = https::metadata(root)?
                .as_ref()
                .map(|s| https::Request::from_site(Path::new("/"), s))
                .transpose()?;
            atomic_write(&journal, 0o600, |f| {
                Ok(serde_json::to_writer(
                    f,
                    &json!({"version":manifest.version,"ingress":durable,"staged_dns":staged_dns}),
                )?)
            })?;
            if staged_dns && root.join(DNS_INPUT).try_exists()? {
                fs::remove_file(root.join(DNS_INPUT))?;
            }
        }
        let url = operations::print_access(rt, root, &env)?;
        println!(
            "管理员用户名：{}",
            admins.lines().collect::<Vec<_>>().join("、")
        );
        if let Some(secret) = env.get(ADMIN_PASSWORD).filter(|p| !p.is_empty()) {
            let name = env
                .get("PICCOVE_ADMIN_USERNAME")
                .unwrap_or_else(|| "admin".into());
            let hash = postgres_stdin(
                rt,
                root,
                &format!(
                    "SELECT password_hash FROM users WHERE is_admin AND username={}",
                    sql_literal(&name)?
                ),
            )?;
            if !hash.trim().is_empty() && account::verify_password_raw(&secret, hash.trim())? {
                println!("初始密码：{secret}");
                io::stdout().flush()?;
            } else {
                println!("检测到已存在的管理员，登录请使用原密码。");
            }
        }
        if ingress.is_none() && url.scheme() == "https" {
            println!(
                "宿主机 Nginx 反代示例（放入 HTTPS server 块）\n    server_name {};\n{}",
                url.host_str().unwrap(),
                nginx::proxy(port)
            );
        }
        env.update(root, &[(ADMIN_PASSWORD, "")])?;
        fs::remove_file(&journal).context("清理中断安装记录失败")?;
        println!("安装完成。");
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_precedes_complete_and_reinstallation_preserves_database_identity() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        assert_eq!(state(root).unwrap(), State::Fresh);
        let mut site = Site {
            origin: "https://old.example".into(),
            port: 18081,
            contact: String::new(),
            project: "old-project".into(),
            username: "old-admin".into(),
            retained: false,
            ingress: None,
            pasted_token: None,
        };
        site.write_env(root, None, Some("fresh-password")).unwrap();
        let fresh = EnvFile::read(root).unwrap();
        let db = fresh.required("DATABASE_PASSWORD").unwrap();
        assert!(fresh.required("PICCOVE_ADMIN_PASSWORD").is_ok());
        assert_eq!(state(root).unwrap(), State::Retained);
        fs::create_dir(root.join("bin")).unwrap();
        for f in ["compose.yml", "release.json", "bin/piccove-api", PENDING] {
            fs::write(root.join(f), "{}").unwrap();
        }
        assert_eq!(state(root).unwrap(), State::Pending);
        fs::remove_file(root.join(PENDING)).unwrap();
        assert_eq!(state(root).unwrap(), State::Installed);
        fresh.update(root, &[("UNKNOWN", "keep")]).unwrap();
        site.retained = true;
        site.origin = "https://new.example".into();
        site.port = 19000;
        site.write_env(root, Some(&EnvFile::read(root).unwrap()), None)
            .unwrap();
        let after = EnvFile::read(root).unwrap();
        for (key, value) in [
            ("DATABASE_PASSWORD", db.as_str()),
            ("COMPOSE_PROJECT_NAME", "old-project"),
            ("UNKNOWN", "keep"),
            ("PICCOVE_PORT", "19000"),
            ("PICCOVE_ORIGIN", "https://new.example"),
            (ADMIN_PASSWORD, ""),
        ] {
            assert_eq!(after.get(key).as_deref(), Some(value));
        }
        assert!(site.write_env(root, None, None).is_err());
    }
}
