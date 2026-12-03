use super::*;
use service::{shell_quote, systemd_quote, Init};
#[cfg(test)]
mod tests;

pub(super) struct Schedule {
    init: Init,
    name: String,
    files: Vec<(PathBuf, String)>,
    runlevel: PathBuf,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct State {
    files: Vec<bool>,
    pub enabled: bool,
    pub active: bool,
}

impl Schedule {
    pub(super) fn new(sys_root: &Path, instance: &Path) -> Result<Self> {
        let init = Init::at(sys_root)?;
        let name = format!("piccove-cert-renew{}", https::suffix(instance));
        let root = instance.to_str().context("安装目录不是 UTF-8")?;
        ensure!(!root.chars().any(char::is_control), "安装目录含控制字符");
        let bin = format!("{root}/bin/piccovectl");
        let files = match init {
            Init::Systemd => {
                let dir = sys_root.join("etc/systemd/system");
                let service = format!("{name}.service");
                let timer = format!("{name}.timer");
                for base in ["run/systemd/system", "usr/lib/systemd/system", "lib/systemd/system"] {
                    for unit in [&service, &timer] {
                        ensure!(!sys_root.join(base).join(unit).try_exists()?, "系统已提供 {unit}，请检查归属");
                    }
                }
                vec![
                    (dir.join(service), format!("[Unit]\nDescription=Renew PicCove HTTPS certificate\nAfter=network-online.target\n\n[Service]\nType=oneshot\nExecStart={} cert-renew --directory {}\n", systemd_quote(&bin), systemd_quote(root).replace('$', "$$"))),
                    (dir.join(timer), "[Unit]\nDescription=Check PicCove HTTPS certificate twice daily\n\n[Timer]\nOnCalendar=*-*-* 00/12:00:00\nRandomizedDelaySec=1800\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n".into())
                ]
            }
            Init::OpenRc => vec![(sys_root.join("etc/init.d").join(&name), format!("#!/sbin/openrc-run\ndescription=\"Renew PicCove HTTPS certificate\"\nsupervisor=supervise-daemon\ncommand={}\ncommand_args={}\ncommand_user=root:root\nrespawn_delay=10\nrespawn_max=0\noutput_logger=\"logger -t $RC_SVCNAME\"\nerror_logger=\"logger -t $RC_SVCNAME\"\ndepend() {{\n    need net\n    after nginx\n}}\n", shell_quote(&shell_quote(&bin)), shell_quote(&format!("cert-renew --daemon --directory {}", shell_quote(root)))))],
        };
        let runlevel = sys_root.join("etc/runlevels/default").join(&name);
        Ok(Self {
            init,
            name,
            files,
            runlevel,
        })
    }

    fn command(&self, rt: &Runtime, cmd: &str, args: &[&str]) -> Result<String> {
        rt.command(Command::new(cmd).args(args), None, None, 90)
            .with_context(|| format!("{cmd} {} 失败", args.join(" ")))
    }

    pub(super) fn state(&self, rt: &Runtime) -> Result<State> {
        let files = self
            .files
            .iter()
            .map(|(p, text)| {
                service::check_existing(p, text)?;
                Ok(p.try_exists()?)
            })
            .collect::<Result<Vec<_>>>()?;
        let (enabled, active) = if files.last() != Some(&true) {
            (false, false)
        } else {
            match self.init {
                Init::Systemd => {
                    let output = self.command(
                        rt,
                        "systemctl",
                        &[
                            "show",
                            "-p",
                            "UnitFileState",
                            "-p",
                            "ActiveState",
                            &format!("{}.timer", self.name),
                        ],
                    )?;
                    let property = |name: &str| {
                        output
                            .lines()
                            .find_map(|l| l.strip_prefix(name))
                            .context("systemd 返回的续期状态不完整")
                    };
                    (
                        property("UnitFileState=")? == "enabled",
                        property("ActiveState=")? == "active",
                    )
                }
                Init::OpenRc => {
                    let output = self.command(rt, "rc-status", &["--servicelist"])?;
                    let line = output
                        .lines()
                        .find(|l| l.split_whitespace().next() == Some(&self.name))
                        .context("OpenRC 未报告续期任务状态")?;
                    (self.runlevel.try_exists()?, line.contains("started"))
                }
            }
        };
        Ok(State {
            files,
            enabled,
            active,
        })
    }

    pub(super) fn desired(&self, present: bool) -> State {
        State {
            files: vec![present; self.files.len()],
            enabled: present,
            active: present,
        }
    }

    pub(super) fn set(&self, rt: &Runtime, goal: &State) -> Result<()> {
        let state = self.state(rt)?;
        if &state == goal {
            return Ok(());
        }
        let timer = format!("{}.timer", self.name);
        if state.active && !goal.active {
            match self.init {
                Init::Systemd => self.command(rt, "systemctl", &["stop", &timer])?,
                Init::OpenRc => self.command(rt, "rc-service", &[&self.name, "stop"])?,
            };
        }
        if state.enabled && !goal.enabled {
            match self.init {
                Init::Systemd => self.command(rt, "systemctl", &["disable", &timer])?,
                Init::OpenRc => self.command(rt, "rc-update", &["del", &self.name, "default"])?,
            };
        }
        for (i, (path, text)) in self.files.iter().enumerate() {
            if goal.files[i] && !state.files[i] {
                write_replacement(
                    path,
                    None,
                    if self.init == Init::OpenRc {
                        0o755
                    } else {
                        0o644
                    },
                    |f| Ok(f.write_all(text.as_bytes())?),
                )?;
            } else if state.files[i] && !goal.files[i] {
                fs::remove_file(path)?;
            }
        }
        if self.init == Init::Systemd && state.files != goal.files {
            self.command(rt, "systemctl", &["daemon-reload"])?;
        }
        if goal.enabled && !state.enabled {
            match self.init {
                Init::Systemd => self.command(rt, "systemctl", &["enable", &timer])?,
                Init::OpenRc => self.command(rt, "rc-update", &["add", &self.name, "default"])?,
            };
        }
        if goal.active && !state.active {
            match self.init {
                Init::Systemd => self.command(rt, "systemctl", &["start", &timer])?,
                Init::OpenRc => self.command(rt, "rc-service", &[&self.name, "start"])?,
            };
        }
        ensure!(
            self.state(rt)? == *goal,
            "续期任务 {} 未达到预期状态",
            self.name
        );
        Ok(())
    }
}
