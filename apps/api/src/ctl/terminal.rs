use super::*;
use std::io::IsTerminal;
use std::os::fd::AsFd;

pub(super) enum Key {
    Up,
    Down,
    Enter,
    Character(u8),
    Ignore,
    Exit,
}

#[derive(Clone, Copy)]
enum Mode {
    Menu,
    Line,
    Secret,
}

pub(super) struct Terminal {
    input: File,
    pub(super) output: File,
    saved: libc::termios,
    mode: Mode,
    restore_action: libc::c_int,
}

impl Terminal {
    pub(super) fn open() -> Result<Self> {
        Self::with_mode(Mode::Menu)
    }

    fn with_mode(mode: Mode) -> Result<Self> {
        let (input, output) = if io::stdin().is_terminal() && io::stdout().is_terminal() {
            (
                File::from(io::stdin().as_fd().try_clone_to_owned()?),
                File::from(io::stdout().as_fd().try_clone_to_owned()?),
            )
        } else {
            let tty = OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .context("无法打开控制终端，交互输入需要终端")?;
            (tty.try_clone()?, tty)
        };
        let fd = input.as_raw_fd();
        let mut saved = std::mem::MaybeUninit::uninit();
        if unsafe { libc::tcgetattr(fd, saved.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error()).context("无法读取终端设置");
        }
        let saved = unsafe { saved.assume_init() };
        let mut settings = saved;
        match mode {
            Mode::Menu => {
                settings.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ECHONL);
                settings.c_cc[libc::VMIN] = 1;
                settings.c_cc[libc::VTIME] = 0;
            }
            Mode::Line => settings.c_lflag |= libc::ICANON | libc::ECHO,
            Mode::Secret => {
                settings.c_lflag |= libc::ICANON;
                settings.c_lflag &= !(libc::ECHO | libc::ECHONL);
            }
        }
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &settings) } == -1 {
            return Err(io::Error::last_os_error()).context("无法设置终端输入");
        }
        let mut terminal = Self {
            input,
            output,
            saved,
            mode,
            // Discard an unfinished secret before the caller's shell resumes reading.
            restore_action: if matches!(mode, Mode::Secret) {
                libc::TCSAFLUSH
            } else {
                libc::TCSANOW
            },
        };
        if matches!(mode, Mode::Menu) {
            terminal.output.write_all(b"\x1b[?25l")?;
        }
        Ok(terminal)
    }

    fn byte(&self, cancelled: &AtomicBool, timeout: i32) -> Result<Option<u8>> {
        let mut fd = libc::pollfd {
            fd: self.input.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let ready = unsafe { libc::poll(&mut fd, 1, timeout) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(None);
            }
            return Err(error.into());
        }
        if ready == 0 {
            return Ok(None);
        }
        ensure!(
            fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0,
            "终端连接已关闭"
        );
        let mut byte = 0;
        match unsafe { libc::read(fd.fd, &mut byte as *mut u8 as *mut libc::c_void, 1) } {
            1 => Ok(Some(byte)),
            0 => bail!("终端输入已关闭"),
            _ => Err(io::Error::last_os_error().into()),
        }
    }

    pub(super) fn key(&self, cancelled: &AtomicBool) -> Result<Key> {
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(Key::Exit);
            }
            let Some(byte) = self.byte(cancelled, 100)? else {
                continue;
            };
            return Ok(match byte {
                3 | 4 => Key::Exit,
                b'\r' | b'\n' => Key::Enter,
                27 => {
                    // Consume the entire escape sequence so arrows never leak into prompts.
                    match self.byte(cancelled, 100)? {
                        Some(b'[' | b'O') => {
                            let mut final_byte = None;
                            for _ in 0..32 {
                                match self.byte(cancelled, 100)? {
                                    Some(b) if (0x40..=0x7e).contains(&b) => {
                                        final_byte = Some(b);
                                        break;
                                    }
                                    Some(_) => (),
                                    None => break,
                                }
                            }
                            match final_byte {
                                Some(b'A') => Key::Up,
                                Some(b'B') => Key::Down,
                                _ => Key::Ignore,
                            }
                        }
                        _ => Key::Ignore,
                    }
                }
                b => Key::Character(b),
            });
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        loop {
            if unsafe { libc::tcsetattr(self.input.as_raw_fd(), self.restore_action, &self.saved) }
                == 0
            {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                eprintln!("恢复终端设置失败：{error}");
                break;
            }
        }
        let suffix: &[u8] = match self.mode {
            Mode::Menu => b"\x1b[0m\x1b[?25h",
            Mode::Secret => b"\n",
            Mode::Line => b"",
        };
        if let Err(e) = self.output.write_all(suffix) {
            eprintln!("恢复终端显示失败：{e}");
        }
    }
}

fn read_line(label: &str, mode: Mode, cancelled: &AtomicBool) -> Result<String> {
    let mut terminal = Terminal::with_mode(mode)?;
    write!(terminal.output, "{label} ")?;
    let mut bytes = Vec::new();
    loop {
        ensure!(!cancelled.load(Ordering::Relaxed), "操作已中断");
        match terminal.byte(cancelled, 100)? {
            Some(b'\n' | b'\r') => {
                terminal.restore_action = libc::TCSANOW;
                return String::from_utf8(bytes).context("输入不是 UTF-8");
            }
            Some(3 | 4) => bail!("操作已取消"),
            Some(byte) => bytes.push(byte),
            None => (),
        }
    }
}

pub(super) fn prompt_line(label: &str, default: &str, cancelled: &AtomicBool) -> Result<String> {
    let label = if default.is_empty() {
        label.to_owned()
    } else {
        format!("{label} [{default}]")
    };
    let line = read_line(&label, Mode::Line, cancelled)?;
    Ok(if line.is_empty() {
        default.to_owned()
    } else {
        line
    })
}

pub(super) fn prompt_secret(label: &str, cancelled: &AtomicBool) -> Result<String> {
    read_line(label, Mode::Secret, cancelled)
}

pub(super) fn available() -> bool {
    (io::stdin().is_terminal() && io::stdout().is_terminal())
        || OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .is_ok()
}

type Item = (u8, &'static str, &'static str);
type Group = (&'static str, &'static [Item]);

pub(super) const MENU: &[Group] = &[
    (
        "服务管理",
        &[
            (b'1', "status", "查看服务状态"),
            (b'2', "start", "启动服务"),
            (b'3', "stop", "停止服务"),
            (b'4', "restart", "重启服务"),
            (b'5', "logs", "查看日志"),
        ],
    ),
    (
        "账号与配置",
        &[
            (b'6', "access", "查看访问信息"),
            (b'7', "user", "用户与密码管理"),
            (b'8', "config", "修改站点配置"),
            (b's', "https", "HTTPS 模式与 Cloudflare 密钥"),
            (b'r', "cert-renew", "续期 HTTPS 证书"),
        ],
    ),
    (
        "维护与灾备",
        &[
            (b'9', "doctor", "系统全面自检"),
            (b'h', "health", "检查网站与资源"),
            (b'a', "backup", "手动备份数据"),
            (b'b', "restore", "从备份恢复"),
            (b'c', "update", "更新到最新稳定版"),
            (b'd', "uninstall", "卸载实例"),
            (b'i', "import", "批量导入服务端图片"),
            (b'0', "", "退出"),
        ],
    ),
];
pub(super) const USERS: &[Group] = &[(
    "用户与密码管理",
    &[
        (b'1', "list", "列出用户"),
        (b'2', "passwd", "修改密码"),
        (b'3', "create", "新建用户"),
        (b'4', "enable", "启用用户"),
        (b'5', "disable", "禁用用户"),
        (b'6', "reset-auth", "重置二步验证与 Passkey"),
        (b'0', "", "返回"),
    ],
)];

pub(super) fn select(
    rt: &Runtime,
    header: &str,
    groups: &[Group],
    selected: &mut usize,
) -> Result<Option<(&'static str, &'static str)>> {
    let mut terminal = Terminal::open()?;
    let items = || groups.iter().flat_map(|(_, items)| items.iter());
    let count = items().count();
    loop {
        let out = &mut terminal.output;
        writeln!(out, "\x1b[2J\x1b[H\x1b[1;36m  PicCove · 运维管理\x1b[0m\n  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n{header}")?;
        let mut index = 0;
        for (title, group) in groups {
            writeln!(out, "\x1b[36m  {title}\x1b[0m")?;
            for &(key, _, label) in *group {
                let key = char::from(key);
                if index == *selected {
                    writeln!(out, "\x1b[1;7m  ❯ {key}. {label}  \x1b[0m")?;
                } else {
                    writeln!(out, "    {key}. {label}")?;
                }
                index += 1;
            }
        }
        writeln!(
            out,
            "  ↑↓ 选择 · Enter 执行 · 数字/字母快捷键\n  q / Ctrl+C 退出"
        )?;
        let item = match terminal.key(&rt.cancelled)? {
            Key::Up => {
                *selected = (*selected + count - 1) % count;
                continue;
            }
            Key::Down => {
                *selected = (*selected + 1) % count;
                continue;
            }
            Key::Enter => items().nth(*selected),
            Key::Exit | Key::Character(b'q' | b'Q' | b'0') => return Ok(None),
            Key::Character(key) => items()
                .enumerate()
                .find(|(_, i)| i.0 == key.to_ascii_lowercase())
                .map(|(n, i)| {
                    *selected = n;
                    i
                }),
            _ => None,
        };
        if let Some(&(_, action, label)) = item {
            return Ok((!action.is_empty()).then_some((action, label)));
        }
    }
}
