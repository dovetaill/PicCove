use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Init {
    Systemd,
    OpenRc,
}

impl Init {
    fn current() -> Result<Self> {
        Self::at(Path::new("/"))
    }
    pub(super) fn at(sys_root: &Path) -> Result<Self> {
        Self::detect(
            sys_root.join("run/systemd/system").is_dir(),
            sys_root.join("run/openrc/softlevel").exists()
                && sys_root.join("sbin/openrc-run").is_file(),
        )
    }
    fn detect(systemd: bool, openrc: bool) -> Result<Self> {
        match (systemd, openrc) {
            (true, _) => Ok(Self::Systemd),
            (_, true) => Ok(Self::OpenRc),
            _ => bail!("未检测到运行中的 systemd 或 OpenRC，无法自动启用宿主机管理服务"),
        }
    }

    fn definition(self, root: &Path) -> Result<String> {
        let root = root.to_str().context("安装目录必须为 UTF-8")?;
        ensure!(
            !root.chars().any(char::is_control),
            "安装目录不能含控制字符"
        );
        if root == "/opt/piccove" {
            return Ok(match self {
                Self::Systemd => include_str!("../../../../deploy/piccove-web-manager.service"),
                Self::OpenRc => include_str!("../../../../deploy/piccove-web-manager.openrc"),
            }
            .into());
        }
        let binary = format!("{root}/bin/piccovectl");
        Ok(match self {
            Self::Systemd => include_str!("../../../../deploy/piccove-web-manager.service")
                .replace(
                    "ExecStart=/opt/piccove/bin/piccovectl web-manager --directory /opt/piccove",
                    &format!(
                        "ExecStart={} web-manager --directory {}",
                        systemd_quote(&binary),
                        // Only arguments undergo environment expansion; the executable path does not.
                        systemd_quote(root).replace('$', "$$")
                    ),
                ),
            Self::OpenRc => include_str!("../../../../deploy/piccove-web-manager.openrc")
                // OpenRC evaluates command and command_args after sourcing the script.
                .replace(
                    "command=/opt/piccove/bin/piccovectl",
                    &format!("command={}", shell_quote(&shell_quote(&binary))),
                )
                .replace(
                    "command_args=\"web-manager --directory /opt/piccove\"",
                    &format!(
                        "command_args={}",
                        shell_quote(&format!("web-manager --directory {}", shell_quote(root)))
                    ),
                ),
        })
    }

    fn commands(self, name: &str) -> Vec<Vec<String>> {
        let commands = match self {
            Self::Systemd => vec![
                vec!["systemctl", "daemon-reload"],
                vec!["systemctl", "enable", "--now", name],
            ],
            Self::OpenRc => vec![
                vec!["rc-update", "add", name, "default"],
                vec!["rc-service", "--ifstopped", name, "start"],
            ],
        };
        commands
            .into_iter()
            .map(|c| c.into_iter().map(str::to_string).collect())
            .collect()
    }
}

pub(super) fn start_docker(rt: &Runtime) -> Result<()> {
    let cmd: &[&str] = match Init::current()? {
        Init::Systemd => &["systemctl", "enable", "--now", "docker"],
        Init::OpenRc => &["rc-service", "docker", "start"],
    };
    rt.command(Command::new(cmd[0]).args(&cmd[1..]), None, None, 120)
        .context("启动 Docker 守护进程失败")?;
    Ok(())
}

pub(super) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn systemd_quote(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

use piccove_api::package::manager_name as name;

pub(super) fn logs(rt: &Runtime, root: &Path, lines: usize, follow: bool) -> Result<()> {
    let service = name(root);
    match Init::current()? {
        Init::Systemd => {
            let mut cmd = Command::new("journalctl");
            cmd.args(["-u", &service, "-n", &lines.to_string()]);
            if follow {
                cmd.arg("-f");
            }
            rt.stream(cmd.arg("--no-pager"), follow)
        }
        Init::OpenRc => {
            println!("OpenRC 将管理服务日志交给系统日志；请在 syslog 中查看 {service}。当前状态：");
            rt.stream(Command::new("rc-service").args([&service, "status"]), false)
        }
    }
}

pub(super) fn check_existing(path: &Path, content: &str) -> Result<()> {
    ordinary(path)?;
    if path.exists() {
        let meta = fs::metadata(path)?;
        ensure!(
            meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
            "服务配置不是安全的普通文件：{}",
            path.display()
        );
        ensure!(
            fs::read_to_string(path)? == content,
            "已有服务配置与本实例不一致，请先核对，未覆盖：{}",
            path.display()
        );
    }
    Ok(())
}

pub(super) struct Service {
    init: Init,
    name: String,
    path: PathBuf,
    content: String,
}

impl Service {
    pub(super) fn prepare(root: &Path) -> Result<Self> {
        ensure!(
            unsafe { libc::geteuid() } == 0,
            "安装和升级需要 root，以注册宿主机管理服务"
        );
        verify_root_owned_tree(
            root,
            std::env::var("PICCOVE_SMOKE_DISPOSABLE_HOST").as_deref() == Ok("1"),
        )?;
        let init = Init::current()?;
        let name = name(root);
        let (name, path) = match init {
            Init::Systemd => {
                let unit = format!("{name}.service");
                // Do not shadow a unit supplied by the operator or a distribution.
                for directory in [
                    "/run/systemd/system",
                    "/usr/lib/systemd/system",
                    "/lib/systemd/system",
                ] {
                    ensure!(
                        !Path::new(directory).join(&unit).try_exists()?,
                        "已有服务定义：{directory}/{unit}，请先核对"
                    );
                }
                (unit.clone(), Path::new("/etc/systemd/system").join(unit))
            }
            Init::OpenRc => (name.clone(), Path::new("/etc/init.d").join(name)),
        };
        let content = init.definition(root)?;
        check_existing(&path, &content)?;
        Ok(Self {
            init,
            name,
            path,
            content,
        })
    }

    pub(super) fn active(&self, rt: &Runtime) -> Result<bool> {
        if !self.path.try_exists()? {
            return Ok(false);
        }
        match self.init {
            Init::Systemd => {
                let state = rt.command(
                    Command::new("systemctl").args([
                        "show",
                        "--property=ActiveState",
                        "--value",
                        &self.name,
                    ]),
                    None,
                    None,
                    30,
                )?;
                match state.trim() {
                    "active" | "reloading" => Ok(true),
                    "inactive" | "failed" | "deactivating" | "activating" => Ok(false),
                    other => bail!("无法识别管理服务状态：{other}"),
                }
            }
            Init::OpenRc => {
                let state = rt.command(
                    Command::new("rc-status").arg("--servicelist"),
                    None,
                    None,
                    30,
                )?;
                let line = state
                    .lines()
                    .find(|l| l.split_whitespace().next() == Some(&self.name))
                    .context("OpenRC 未报告管理服务状态")?;
                Ok(line.contains("started"))
            }
        }
    }

    pub(super) fn handoff(&self, rt: &Runtime, root: &Path) -> Result<()> {
        let was_active = self.active(rt)?;
        self.enable(rt)?;
        let path = root.join(".piccove-web-operation.json");
        let running = match fs::read(path) {
            Ok(bytes) => {
                serde_json::from_slice::<Value>(&bytes)?["state"]
                    .as_str()
                    .context("Web 运维记录缺少 state")?
                    == "running"
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e).context("读取 Web 运维记录失败"),
        };
        if running {
            return Ok(());
        }
        if was_active {
            let cmd = match self.init {
                Init::Systemd => vec!["systemctl", "restart", &self.name],
                Init::OpenRc => vec!["rc-service", &self.name, "restart"],
            };
            rt.command(Command::new(cmd[0]).args(&cmd[1..]), None, None, 120)
                .context("交接新版宿主机管理服务失败")?;
        }
        web::manager_status(rt, root, true)
    }

    pub(super) fn remove(&self, rt: &Runtime) -> Result<()> {
        if !self.path.try_exists()? {
            return Ok(());
        }
        check_existing(&self.path, &self.content)?;
        let cmds = match self.init {
            Init::Systemd => vec![vec!["systemctl", "disable", "--now", &self.name]],
            Init::OpenRc => vec![
                vec!["rc-service", "--ifstarted", &self.name, "stop"],
                vec!["rc-update", "del", &self.name, "default"],
            ],
        };
        for cmd in cmds {
            rt.command(Command::new(cmd[0]).args(&cmd[1..]), None, None, 120)
                .with_context(|| format!("停止或禁用管理服务 {} 失败", self.name))?;
        }
        fs::remove_file(&self.path).context("删除本实例管理服务定义失败")?;
        if self.init == Init::Systemd {
            rt.command(
                Command::new("systemctl").arg("daemon-reload"),
                None,
                None,
                120,
            )
            .context("重新加载 systemd 服务定义失败")?;
        }
        Ok(())
    }

    pub(super) fn enable(&self, rt: &Runtime) -> Result<()> {
        check_existing(&self.path, &self.content)?;
        if !self.path.exists() {
            let mode = if self.init == Init::OpenRc {
                0o755
            } else {
                0o644
            };
            write_replacement(&self.path, None, mode, |f| {
                Ok(f.write_all(self.content.as_bytes())?)
            })
            .context("写入宿主机管理服务定义失败")?;
        }
        // Starting an active service is a no-op; restarting would kill a Web-initiated update.
        for command in self.init.commands(&self.name) {
            rt.command(
                Command::new(&command[0]).args(&command[1..]),
                None,
                None,
                120,
            )?;
        }
        println!("宿主机管理服务已配置开机启动：{}", self.name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_running_init_and_never_restarts_manager() {
        assert_eq!(Init::detect(true, false).unwrap(), Init::Systemd);
        assert_eq!(Init::detect(false, true).unwrap(), Init::OpenRc);
        assert!(Init::detect(false, false).is_err());
        assert_eq!(
            Init::Systemd.commands("test.service")[1],
            ["systemctl", "enable", "--now", "test.service"]
        );
        assert_eq!(
            Init::OpenRc.commands("test")[1],
            ["rc-service", "--ifstopped", "test", "start"]
        );
        assert_ne!(name(Path::new("/opt/one")), name(Path::new("/opt/two")));
    }

    #[test]
    fn handoff_and_uninstall_respect_live_jobs_and_command_errors() {
        // Set PATH only in the child test process, leaving parallel tests and host services alone.
        let fixture = "PICCOVE_TEST_SERVICE_FIXTURE";
        if let Some(root) = std::env::var_os(fixture) {
            let root = Path::new(&root);
            let manager = Service {
                init: Init::Systemd,
                name: "fixture.service".into(),
                path: root.join("fixture.service"),
                content: Init::Systemd.definition(root).unwrap(),
            };
            let rt = Runtime::new().unwrap();
            fs::write(&manager.path, &manager.content).unwrap();
            fs::write(
                root.join(".piccove-web-operation.json"),
                r#"{"state":"running"}"#,
            )
            .unwrap();
            manager.handoff(&rt, root).unwrap();
            assert!(!fs::read_to_string(root.join("calls"))
                .unwrap()
                .contains("restart"));
            fs::write(
                root.join(".piccove-web-operation.json"),
                r#"{"state":"succeeded"}"#,
            )
            .unwrap();
            assert!(manager
                .handoff(&rt, root)
                .unwrap_err()
                .to_string()
                .contains("交接"));
            let calls = fs::read_to_string(root.join("calls")).unwrap();
            assert_eq!(
                calls
                    .lines()
                    .filter(|l| *l == "restart fixture.service")
                    .count(),
                1
            );
            assert!(manager.remove(&rt).is_err());
            assert!(manager.path.is_file());
            fs::write(root.join("allow-stop"), "").unwrap();
            manager.remove(&rt).unwrap();
            assert!(!manager.path.exists());
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let stub = work.path().join("systemctl");
        fs::write(
            &stub,
            r#"#!/bin/sh
echo "$*" >> "$PICCOVE_TEST_SERVICE_FIXTURE/calls"
case $1 in
    show) echo active ;;
    restart) exit 1 ;;
    disable) test -f "$PICCOVE_TEST_SERVICE_FIXTURE/allow-stop" ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ctl::service::tests::handoff_and_uninstall_respect_live_jobs_and_command_errors",
            ])
            .env("PATH", work.path())
            .env(fixture, work.path())
            .env("TMPDIR", work.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[test]
    fn renders_paths_without_shell_or_systemd_expansion() {
        let dollar_path = Init::Systemd.definition(Path::new("/opt/$data")).unwrap();
        assert!(dollar_path.contains(
            "ExecStart=\"/opt/$data/bin/piccovectl\" web-manager --directory \"/opt/$$data\""
        ));
        let root = "/opt/a b'\"\\$HOME%name;$(false)";
        let definition = Init::Systemd.definition(Path::new(root)).unwrap();
        assert!(definition.contains("$$HOME%%name;$$(false)"));
        assert!(definition.contains("\\\"\\\\"));
        let definition = Init::OpenRc.definition(Path::new(root)).unwrap();
        let output = Command::new("/bin/sh").env_clear().arg("-c").arg(format!("{definition}\neval 'set -- ' \"$command\" \"$command_args\"\nprintf '%s\\n' \"$@\"\n")).output().unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{root}/bin/piccovectl\nweb-manager\n--directory\n{root}\n")
        );
        assert!(Init::OpenRc.definition(Path::new("/opt/a\nb")).is_err());
    }

    #[test]
    fn preserves_existing_files_and_rejects_conflicts_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("service");
        check_existing(&file, "ours").unwrap();
        fs::write(&file, "ours").unwrap();
        check_existing(&file, "ours").unwrap();
        assert!(check_existing(&file, "other").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "ours");
        let link = dir.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(check_existing(&link, "ours").is_err());
    }
}
