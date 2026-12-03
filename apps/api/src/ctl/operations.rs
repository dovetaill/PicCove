use super::*;

pub(super) fn admins(rt: &Runtime, root: &Path) -> Result<String> {
    postgres_stdin(
        rt,
        root,
        "SELECT username FROM users WHERE is_admin ORDER BY username;",
    )
}

pub(super) fn print_access(rt: &Runtime, root: &Path, env: &EnvFile) -> Result<url::Url> {
    let release: Value = serde_json::from_reader(File::open(root.join("release.json"))?)?;
    let address = env.required("PICCOVE_ORIGIN")?;
    let url = setup::origin(&address)?;
    let port = env.get("PICCOVE_PORT").unwrap_or_else(|| "8080".into());
    println!("PicCove {}\n站点访问地址：{address}\n本机监听地址：127.0.0.1:{port}\nCompose 项目名：{}\n信任反向代理：{}",
        release["version"].as_str().context("release.json 缺少版本号")?,
        env.get("COMPOSE_PROJECT_NAME").unwrap_or_else(|| root.file_name().unwrap_or_default().to_string_lossy().into_owned()),
        env.get("PICCOVE_TRUST_PROXY").unwrap_or_else(|| "false".into()));
    if url.scheme() == "https" {
        println!("反代转发目标：http://127.0.0.1:{port}");
    }
    https::describe(rt, Path::new("/"), root, &url, false)?;
    Ok(url)
}

fn running(rt: &Runtime, root: &Path) -> Result<BTreeSet<String>> {
    Ok(rt
        .compose(root, &["ps", "--status", "running", "--services"], None)?
        .lines()
        .map(str::to_owned)
        .collect())
}

pub(super) fn access(rt: &Runtime, root: &Path) -> Result<()> {
    print_access(rt, root, &EnvFile::read(root)?)?;
    config(rt, root)?;
    if running(rt, root)?.contains("postgres") {
        println!(
            "管理员用户名：{}",
            admins(rt, root)?.lines().collect::<Vec<_>>().join("、")
        );
    } else {
        println!("PostgreSQL 已停止，启动后可查看管理员用户名。");
    }
    Ok(())
}

pub(super) fn configure(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    let prompt = args.origin.is_none()
        && args.port.is_none()
        && args.trust_proxy.is_none()
        && args.contact.is_none();
    ensure!(
        !prompt || (!args.explicit_yes && terminal::available()),
        "非交互 config 请至少指定一个修改项"
    );
    let _lock = lock(root, "config")?;
    let sys_root = Path::new("/");
    https::recover(sys_root, root)?;
    core_files(root)?;
    let old_ingress = https::metadata(root)?;
    let env = EnvFile::read(root)?;
    let old_origin = env.get("PICCOVE_ORIGIN").unwrap_or_default();
    let old_port = env.get("PICCOVE_PORT").unwrap_or_else(|| "8080".into());
    let (origin, port, trust, contact) = if prompt {
        let ask = |label, default: &str| terminal::prompt_line(label, default, &rt.cancelled);
        let origin = if let Some(site) = &old_ingress {
            format!(
                "https://{}",
                acme::domain(&ask("受管 HTTPS 域名", &site.domain)?)?
            )
        } else {
            ask("站点 Origin", &old_origin)?
        };
        let port = setup::port(&ask("本机监听端口", &old_port)?)?;
        let trust = if old_ingress.is_some() {
            true
        } else {
            ask(
                "信任反代（true/false）",
                &env.get("PICCOVE_TRUST_PROXY")
                    .unwrap_or_else(|| "false".into()),
            )?
            .parse::<bool>()
            .context("反向代理信任状态必须是 true 或 false")?
        };
        let contact = ask(
            "联系地址（输入 - 可清空）",
            &env.get("CONTACT_URL").unwrap_or_default(),
        )?;
        (
            Some(origin),
            Some(port),
            Some(trust),
            Some(if contact == "-" {
                String::new()
            } else {
                contact
            }),
        )
    } else {
        (
            args.origin.clone(),
            args.port,
            args.trust_proxy,
            args.contact.clone(),
        )
    };
    let explicit_ingress =
        args.origin.is_some() || (prompt && origin.as_ref().is_some_and(|s| s != &old_origin));
    let requested = if args.origin.is_some() {
        https::Request::from_args(args)
    } else {
        let mut saved = old_ingress
            .as_ref()
            .map(|s| https::Request::from_site(sys_root, s))
            .transpose()?;
        if let (Some(req), Some(address)) = (&mut saved, &origin) {
            req.domain = address
                .strip_prefix("https://")
                .context("受管入口需要 HTTPS")?
                .to_owned();
        }
        saved
    };
    let trust = if requested.is_some() {
        ensure!(trust != Some(false), "受管 HTTPS 需要信任本机反代");
        Some(true)
    } else if explicit_ingress && old_ingress.is_some() {
        Some(trust.unwrap_or(false))
    } else {
        trust
    };
    let mut changes = Vec::new();
    let mut domain_changed = false;
    if let Some(address) = &origin {
        let address_url = setup::origin(address)?;
        domain_changed =
            url::Url::parse(&old_origin).is_ok_and(|old| old.host() != address_url.host());
        changes.push(("PICCOVE_ORIGIN", address.as_str()));
    }
    let port_text;
    if let Some(port) = port {
        port_text = port.to_string();
        if port_text != old_port {
            setup::free_port(port)?;
        }
        changes.push(("PICCOVE_PORT", port_text.as_str()));
    }
    if let Some(trust) = trust {
        changes.push(("PICCOVE_TRUST_PROXY", if trust { "true" } else { "false" }));
    }
    if let Some(contact) = &contact {
        setup::contact(contact)?;
        changes.push(("CONTACT_URL", contact.as_str()));
    }
    let group = (old_ingress.is_some() || requested.is_some())
        && (explicit_ingress || port.is_some_and(|p| p.to_string() != old_port));
    let apply = || -> Result<()> {
        env.update(root, &changes)?;
        let rollback = || {
            atomic_write(&root.join(".env"), 0o600, |f| {
                Ok(f.write_all(env.text.as_bytes())?)
            })
        };
        let candidate = match owned_compose(rt, root) {
            Ok(c) => c,
            Err(e) => {
                rollback().with_context(|| format!("候选配置无效（{e:#}），还原 .env 失败"))?;
                return Err(e).context("候选 Compose 配置无效，已恢复 .env");
            }
        };
        if let Err(e) = apply_config(rt, root, &candidate) {
            if group {
                return Err(e).context("新配置的 api/web 验收失败");
            }
            rollback().with_context(|| format!("新配置生效失败（{e:#}），还原 .env 失败"))?;
            let recovery = Runtime {
                cancelled: Arc::new(AtomicBool::new(false)),
            };
            owned_compose(&recovery, root)
                .and_then(|c| apply_config(&recovery, root, &c))
                .with_context(|| {
                    format!("新配置生效失败（{e:#}），已还原 .env，按原配置恢复服务失败")
                })?;
            bail!("新配置生效失败：{e:#}。已恢复原配置并通过健康检查");
        }
        if domain_changed {
            let has = postgres_stdin(
                rt,
                root,
                r"SELECT to_regclass('public.passkeys') IS NOT NULL AS present \gset
\if :present
SELECT EXISTS(SELECT FROM passkeys);
\else
SELECT false;
\endif",
            )
            .context("新配置已生效，检查原域名 Passkey 失败")?;
            match has.trim() {
            "t" => println!("域名已更改，旧域名的 Passkey 需重新绑定。可用 piccovectl user reset-auth <用户名> --passkeys 清理。"),
            "f" => (),
            _ => bail!("新配置已生效，数据库返回的 Passkey 状态无效"),
        }
        }
        Ok(())
    };
    if group {
        let port = port.map(Ok).unwrap_or_else(|| setup::port(&old_port))?;
        https::change(
            rt,
            sys_root,
            root,
            requested.as_ref(),
            port,
            Some(&env),
            apply,
        )?;
    } else {
        apply()?;
    }
    println!("站点配置已生效。");
    Ok(())
}

pub(super) fn apply_config(rt: &Runtime, root: &Path, c: &Value) -> Result<()> {
    rt.compose(
        root,
        &["up", "-d", "--wait", "--wait-timeout", "120", "api", "web"],
        None,
    )?;
    health_with_config(root, c)
}

#[derive(Default)]
struct Report {
    passed: usize,
    warnings: usize,
    failed: usize,
}

impl Report {
    fn check(&mut self, label: &str, result: Result<()>) {
        match result {
            Ok(()) => {
                self.passed += 1;
                println!("[通过] {label}");
            }
            Err(e) => {
                self.failed += 1;
                println!("[失败] {label}：{e:#}");
            }
        }
    }
    fn space(&mut self, label: &str, bytes: Result<u64>) {
        match bytes {
            Ok(n) if n < 1 << 30 => {
                self.warnings += 1;
                println!("[警告] {label} 剩余 {} MiB，低于 1 GiB", n >> 20);
            }
            Ok(n) => self.check(&format!("{label} 剩余 {} MiB", n >> 20), Ok(())),
            Err(e) => self.check(label, Err(e)),
        }
    }
}

fn diagnostic_key(rt: &Runtime, root: &Path, compose: &Value) -> Result<[u8; 32]> {
    let (path, configured) = master_key_source(compose)?;
    if let Some(key) = configured {
        return Ok(key);
    }
    let hex = rt.compose(root, &["exec","-T","api","sh","-ec",
        r#"test -f "$1" && test ! -L "$1" && test "$(stat -c %s "$1")" = 32 && test $((0$(stat -c %a "$1") & 077)) = 0 || exit 1
od -An -v -tx1 "$1""#, "sh", path.to_str().context("主密钥路径不是 UTF-8")?], None).context("容器中的主密钥文件缺失、不可读或权限不安全")?;
    let mut key = [0; 32];
    hex::decode_to_slice(hex.split_whitespace().collect::<String>(), &mut key)
        .context("无效的主密钥")?;
    Ok(key)
}

pub(super) fn doctor(rt: &Runtime, root: &Path) -> Result<()> {
    let mut report = Report::default();
    report.check(
        "入口模式与 HTTPS 证书续期",
        (|| {
            let url = setup::origin(&EnvFile::read(root)?.required("PICCOVE_ORIGIN")?)?;
            https::describe(rt, Path::new("/"), root, &url, true)
        })(),
    );
    for &(name, cmd) in setup::DOCKER_CHECKS {
        report.check(name, rt.docker(cmd).map(drop));
    }
    report.check("安装目录归属与写权限", verify_root_owned_tree(root, true));
    let files = (|| -> Result<()> {
        let manifest: Manifest = serde_json::from_reader(File::open(root.join("release.json"))?)?;
        for &name in CORE
            .iter()
            .chain(["bin/piccovectl", "web/index.html"].iter())
        {
            let path = root.join(name);
            ordinary(&path)?;
            let m = fs::metadata(&path).with_context(|| format!("读取 {name} 失败"))?;
            ensure!(
                m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0,
                "{name} 类型、属主或权限异常"
            );
            if name == ".env" {
                ensure!(m.mode() & 0o777 == 0o600, ".env 应为 0600");
            }
            if !matches!(name, ".env" | "release.json") && !manifest.files.is_empty() {
                ensure!(
                    manifest.files.get(name) == Some(&digest(&path)?),
                    "{name} 与发行清单不符"
                );
            }
        }
        Ok(())
    })();
    report.check("核心程序文件与 .env", files);
    report.check(
        "未完成的运维任务",
        (|| {
            for entry in fs::read_dir(root)? {
                let name = entry?.file_name();
                let name = name.to_string_lossy();
                ensure!(
                    !(name.starts_with(".piccove-") && name.ends_with("-pending.json")),
                    "发现 {name}"
                );
            }
            Ok(())
        })(),
    );
    let compose = owned_compose(rt, root);
    let deployment = || {
        compose
            .as_ref()
            .map_err(|e| anyhow::anyhow!("读取本实例 Compose 配置失败：{e:#}"))
    };
    let states = deployment().and_then(|_| running(rt, root));
    for name in ["postgres", "api", "web"] {
        report.check(
            &format!("Compose 服务 {name}"),
            (|| {
                ensure!(
                    states
                        .as_ref()
                        .map_err(|e| anyhow::anyhow!("{e:#}"))?
                        .contains(name),
                    "{name} 未运行"
                );
                Ok(())
            })(),
        );
    }
    for table in ["users", "settings"] {
        report.check(
            &format!("PostgreSQL 连接与 {table} 表"),
            deployment().and_then(|_| {
                postgres_stdin(rt, root, &format!("SELECT 1 FROM {table} LIMIT 1;")).map(drop)
            }),
        );
    }
    let key = deployment().and_then(|c| diagnostic_key(rt, root, c));
    report.check(
        "存储主密钥",
        key.as_ref()
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!("{e:#}")),
    );
    let locations = deployment().and_then(|_| storage_locations(rt, root, "piccove"));
    match locations {
        Ok(locations) => {
            let locations = locations.unwrap_or_default();
            report.check(
                "存储凭据解密",
                if locations.iter().any(|l| l.has_credentials) {
                    key.and_then(|k| restore::verify_credentials(rt, root, "piccove", &k))
                } else {
                    Ok(())
                },
            );
            report.check("读取本机存储登记", Ok(()));
            for l in locations.iter().filter(|l| l.kind == "local") {
                report.check(&format!("本机存储 {}", l.path.as_deref().unwrap_or("（缺少目录）")), (|| {
                    let path = l.local_path().context("登记中缺少本机目录")?;
                    let stat = rt.compose(root, &["exec","-T","api","sh","-ec",r#"test -d "$1" && test -r "$1" && test -x "$1" && stat -c '%d:%i' "$1""#,"sh",path], None)?;
                    ensure!(l.identity.as_deref() == Some(stat.trim()), "登记的 dev:ino 与容器不一致");
                    Ok(())
                })());
            }
        }
        Err(e) => report.check("读取存储登记并核对凭据及本机目录", Err(e)),
    }
    report.space("安装目录", fs2::available_space(root).map_err(Into::into));
    report.space(
        "默认上传盘",
        deployment().and_then(|c| {
            let directory = postgres_stdin(
                rt,
                root,
                "SELECT COALESCE(to_jsonb(s)->>'upload_dir','') FROM settings s;",
            )?;
            let path = if directory.trim().is_empty() {
                c["services"]["api"]["environment"]["UPLOAD_DIR"]
                    .as_str()
                    .unwrap_or(UPLOADS)
            } else {
                directory.trim_end()
            };
            let df = rt.compose(root, &["exec", "-T", "api", "df", "-Pk", path], None)?;
            df.lines()
                .last()
                .and_then(|l| l.split_whitespace().nth(3))
                .and_then(|v| v.parse::<u64>().ok())
                .and_then(|k| k.checked_mul(1024))
                .context("未取得默认上传盘可用空间")
        }),
    );
    report.check(
        "宿主机 piccove-web-manager",
        service::Service::prepare(root).and_then(|m| {
            ensure!(m.active(rt)?, "服务未运行");
            Ok(())
        }),
    );
    report.check(
        "API 控制套接字 /run/piccove/control.sock",
        deployment().and_then(|_| web::manager_status(rt, root, false)),
    );
    report.check(
        "本机 HTTP、首页及 JS/CSS 字节完整性",
        deployment().and_then(|c| health_with_config(root, c)),
    );
    println!(
        "自检完成，{} 项通过，{} 项警告，{} 项失败。",
        report.passed, report.warnings, report.failed
    );
    ensure!(report.failed == 0, "系统自检发现失败项");
    Ok(())
}

pub(super) const UNINSTALL_PENDING: &str = ".piccove-uninstall-pending.json";

fn uninstall_choice(rt: &Runtime, args: &Args) -> Result<bool> {
    if args.explicit_yes {
        return Ok(args.purge);
    }
    let purge = if args.purge {
        true
    } else {
        match terminal::prompt_line("1) 仅卸载程序与容器，保留数据库与原图数据卷（默认）\n2) 彻底卸载并销毁全部数据库与本机原图数据\n请选择", "1", &rt.cancelled)?.trim() {
            "1" => false, "2" => true, _ => bail!("请选择 1 或 2"),
        }
    };
    let word = if purge { "PURGE" } else { "UNINSTALL" };
    ensure!(
        terminal::prompt_line(
            &format!("请输入 {word} 确认卸载 {}", args.directory.display()),
            "",
            &rt.cancelled
        )? == word,
        "确认词不匹配，已取消卸载"
    );
    Ok(purge)
}

fn mountpoints(root: &Path) -> Result<Vec<PathBuf>> {
    let info =
        fs::read_to_string("/proc/self/mountinfo").context("读取挂载信息以保护子挂载失败")?;
    let mut paths = Vec::new();
    for line in info.lines() {
        let path = line
            .split_whitespace()
            .nth(4)
            .context("无法解析挂载点")?
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\");
        let path = PathBuf::from(path);
        if path.starts_with(root) {
            paths.push(path);
        }
    }
    Ok(paths)
}

#[derive(Serialize, Deserialize)]
struct Removal {
    files: BTreeSet<String>,
    purge: bool,
}

impl Removal {
    fn clean(&self, root: &Path, mounts: &[PathBuf]) -> Result<()> {
        let mut dirs: BTreeSet<PathBuf> = ["bin", "web", "deploy", "docs"]
            .iter()
            .map(|n| root.join(n))
            .collect();
        let mut names = self.files.clone();
        ensure!(names.iter().all(|n| managed(n)), "卸载清单含非受管路径");
        names.extend(
            [
                "bin/piccove-api",
                "bin/piccovectl",
                "release.json",
                "compose.yml",
                "README.md",
                "install.sh",
                "piccove.sh",
                setup::PENDING,
                setup::DNS_INPUT,
                https::METADATA,
                UPDATE_PENDING,
                ".piccove-web-operation.json",
            ]
            .map(str::to_owned),
        );
        if self.purge {
            names.extend([".env".into(), "compose.override.yml".into()]);
        }
        for name in names {
            let path = root.join(name);
            if mounts.iter().any(|m| m != root && path.starts_with(m)) {
                println!("保留挂载中的路径 {}", path.display());
                continue;
            }
            ordinary(path.parent().unwrap())?;
            dirs.extend(
                path.ancestors()
                    .skip(1)
                    .take_while(|p| *p != root)
                    .map(Path::to_owned),
            );
            match fs::symlink_metadata(&path) {
                Ok(m) if m.is_file() => fs::remove_file(&path)
                    .with_context(|| format!("删除 {} 失败", path.display()))?,
                Ok(_) => println!("保留非普通程序文件 {}", path.display()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        for path in dirs.into_iter().rev() {
            if mounts.iter().any(|m| m != root && path.starts_with(m)) {
                continue;
            }
            match fs::remove_dir(&path) {
                Ok(()) => (),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::DirectoryNotEmpty
                            | io::ErrorKind::NotFound
                            | io::ErrorKind::NotADirectory
                    ) =>
                {
                    ()
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("清理目录 {} 失败", path.display()))
                }
            }
        }
        Ok(())
    }
}

fn verify_purge_volumes(rt: &Runtime, compose: &Value) -> Result<()> {
    let Some(volumes) = compose["volumes"].as_object() else {
        return Ok(());
    };
    let existing = rt.docker(&["volume", "ls", "--format", "{{.Name}}"])?;
    for volume in volumes.values().filter(|v| v["external"] != true) {
        let name = volume["name"]
            .as_str()
            .context("Compose 数据卷缺少实际名称")?;
        if existing.lines().any(|n| n == name) {
            let info: Value = serde_json::from_str(&rt.docker(&["volume", "inspect", name])?)?;
            ensure!(
                info[0]["Labels"]["com.docker.compose.project"] == compose["name"],
                "卷 {name} 不属于本实例的 Compose 项目，拒绝销毁"
            );
        }
    }
    Ok(())
}

pub(super) fn uninstall(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    let purge = uninstall_choice(rt, args)
        .context("卸载需要交互确认，自动化执行请显式指定 --yes 或 --non-interactive")?;
    let manager = service::Service::prepare(root)?;
    let _lock = lock(root, "uninstall")?;
    let journal = root.join(UNINSTALL_PENDING);
    let mounts = mountpoints(root)?;
    let removal: Removal = if journal.try_exists()? {
        let removal: Removal =
            serde_json::from_reader(File::open(&journal)?).context("卸载记录损坏")?;
        ensure!(purge == removal.purge, "请按照上次选择的卸载方式继续");
        removal
    } else {
        let compose = config(rt, root)?;
        let manifest: Manifest = serde_json::from_reader(File::open(root.join("release.json"))?)?;
        let removal = Removal {
            files: manifest.files.into_keys().collect(),
            purge,
        };
        ensure!(
            removal.files.iter().all(|n| managed(n)),
            "发行清单含非受管路径"
        );
        if purge {
            verify_purge_volumes(rt, &compose)?;
        } else {
            let env = EnvFile::read(root)?;
            let mut changes = vec![(ADMIN_PASSWORD, "")];
            if env.get("COMPOSE_PROJECT_NAME").is_none_or(|v| v.is_empty()) {
                changes.push((
                    "COMPOSE_PROJECT_NAME",
                    compose["name"].as_str().context("Compose 缺少项目名")?,
                ));
            }
            env.update(root, &changes)?;
        }
        https::recover(Path::new("/"), root)?;
        https::change(rt, Path::new("/"), root, None, 0, None, || Ok(()))?;
        if purge {
            https::purge(Path::new("/"), root)?;
        }
        manager.remove(rt)?;
        let mut cmd = vec!["down", "--rmi", "local", "--remove-orphans"];
        if purge {
            cmd.push("--volumes");
        }
        rt.compose(root, &cmd, None)
            .context("卸载 Compose 容器失败，修复后可重试 uninstall")?;
        atomic_write(&journal, 0o600, |f| Ok(serde_json::to_writer(f, &removal)?))?;
        removal
    };
    let link = Path::new(COMMAND_LINK);
    if link_target(link)?.as_deref() == Some(&root.join("bin/piccovectl"))
        && fs::symlink_metadata(link)?.is_symlink()
    {
        fs::remove_file(link).context("删除本实例全局命令链接失败")?;
    }
    removal.clean(root, &mounts)?;
    fs::remove_file(journal)?;
    fs::remove_file(root.join(".piccove-ops.lock"))?;
    if purge {
        if root.read_dir()?.next().transpose()?.is_none() && !mounts.contains(root) {
            fs::remove_dir(root)?;
            println!("已卸载程序并销毁本实例的 Compose 数据卷。");
        } else {
            println!(
                "本实例的 Compose 数据卷已销毁，目录 {} 内的用户文件或挂载已保留。",
                root.display()
            );
        }
    } else {
        println!("已卸载程序和容器，数据库与原图数据卷、.env 和已有的 compose.override.yml 已保留。重新运行安装引导器，指定 setup --directory '{}' 以及本次使用的 --origin。", root.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_only_manifest_files_including_nested_directories() {
        for purge in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let root = t.path();
            let names = ["web/assets/app.js", "docs/guide", "deploy/mounted/owned"];
            for f in names.into_iter().chain([
                ".env",
                "compose.override.yml",
                "bin/piccovectl",
                "release.json",
                "notes",
                "web/custom",
                "docs/keep",
            ]) {
                let path = root.join(f);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "fixture").unwrap();
            }
            let removal = Removal {
                files: names.map(str::to_owned).into(),
                purge,
            };
            for _ in 0..2 {
                removal.clean(root, &[root.join("deploy/mounted")]).unwrap();
            }
            for f in ["notes", "web/custom", "docs/keep", "deploy/mounted/owned"] {
                assert!(root.join(f).is_file(), "{f}");
            }
            for f in ["bin", "web/assets", "release.json", "docs/guide"] {
                assert!(!root.join(f).exists(), "{f}");
            }
            for f in [".env", "compose.override.yml"] {
                assert_eq!(root.join(f).is_file(), !purge);
            }
            assert!(Removal {
                files: ["../outside".to_owned()].into(),
                purge
            }
            .clean(root, &[])
            .is_err());
        }
    }
}
