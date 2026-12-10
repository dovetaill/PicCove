use super::*;
use std::{
    fs::File,
    io::{Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    time::Instant,
};

pub(super) struct Pty {
    master: File,
    slave: File,
}
impl Pty {
    pub fn new() -> Result<Self> {
        let (mut master, mut slave) = (-1, -1);
        let status = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if status < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        for fd in [&master, &slave] {
            if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(Self { master, slave })
    }

    pub fn start(&self, command: &mut Command, pipe: bool) -> Result<process::Group> {
        command
            .stdin(if pipe {
                Stdio::piped()
            } else {
                self.slave.try_clone()?.into()
            })
            .stdout(self.slave.try_clone()?)
            .stderr(self.slave.try_clone()?);
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(1, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        process::Group::start(command)
    }
    fn termios(&self) -> Result<libc::termios> {
        // Linux TCGETS fills only the kernel's control-character slots on musl.
        let mut t = MaybeUninit::zeroed();
        if unsafe { libc::tcgetattr(self.slave.as_raw_fd(), t.as_mut_ptr()) } < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(unsafe { t.assume_init() })
    }
    fn read(&mut self, output: &mut Vec<u8>, timeout: i32) -> Result<bool> {
        let mut poll = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut poll, 1, timeout) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if rc == 0 {
            return Ok(false);
        }
        let mut buf = [0; 8192];
        let n = self.master.read(&mut buf)?;
        output.extend_from_slice(&buf[..n]);
        Ok(n > 0)
    }
}

type Step<'a> = (&'a str, &'a [u8]);
fn exercise(command: &mut Command, steps: &[Step], expected: &[&str]) -> Result<()> {
    let mut tty = Pty::new()?;
    let before = tty.termios()?;
    let mut group = tty.start(command, false)?;
    let mut output = Vec::new();
    let mut start = 0;
    for &(marker, keys) in steps {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !String::from_utf8_lossy(&output[start..]).contains(marker) {
            process::interrupted()?;
            ensure!(
                Instant::now() < deadline && group.poll()?.is_none(),
                "等待 {marker} 失败：{}",
                String::from_utf8_lossy(&output)
            );
            tty.read(&mut output, 50)?;
        }
        start = output.len();
        // Prompts flush their text just before switching the terminal to raw mode.
        std::thread::sleep(Duration::from_millis(50));
        tty.master.write_all(keys)?;
    }
    let exit = process::wait_for("菜单退出", Duration::from_secs(5), || {
        tty.read(&mut output, 20)?;
        group.poll()
    })?;
    ensure!(exit.success(), "菜单退出状态 {exit}");
    while tty.read(&mut output, 0)? {}
    let after = tty.termios()?;
    ensure!(
        before.c_iflag == after.c_iflag
            && before.c_oflag == after.c_oflag
            && before.c_cflag == after.c_cflag
            && before.c_lflag == after.c_lflag
            && before.c_cc == after.c_cc
            && before.c_line == after.c_line
            && unsafe {
                libc::cfgetispeed(&before) == libc::cfgetispeed(&after)
                    && libc::cfgetospeed(&before) == libc::cfgetospeed(&after)
            },
        "退出后终端属性未还原"
    );
    let text = String::from_utf8_lossy(&output);
    ensure!(
        text.contains("\x1b[?25h") && !text.contains("^[[A") && !text.contains("^[[B"),
        "终端光标或转义键回显错误"
    );
    for needle in expected {
        ensure!(text.contains(needle), "菜单缺少 {needle}：{text}");
    }
    Ok(())
}

pub(super) fn menu(binary: &Path, root: &Path) -> Result<()> {
    let bin = root.join("bin");
    fs::create_dir(&bin)?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
    let exe = bin.join("piccovectl");
    fs::copy(binary, &exe)?;
    for name in ["compose.yml", "bin/piccove-api"] {
        fs::write(root.join(name), "")?;
    }
    fs::write(
        root.join(".env"),
        "PICCOVE_ORIGIN=https://menu.example\nPICCOVE_PORT=18081\nCOMPOSE_PROJECT_NAME=menu\n",
    )?;
    fs::write(
        root.join("release.json"),
        r#"{"version":"1.2.3","target":"fixture","commit":"fixture","dirty":false}"#,
    )?;
    script(
        &bin.join("docker"),
        r#"case "$*" in
  *'config --format json') echo '{"name":"menu","services":{"api":{},"web":{},"postgres":{}}}';;
  'ps -aq '*) ;;
  *'ps --format '*) printf 'api: Up\nweb: Up\npostgres: Up\n';;
  *' logs '*) echo MOCK_LOG_FAILURE >&2; exit 1;;
  *' stop') echo MOCK_STOP;;
  *) echo MOCK_STATUS;;
esac"#,
    )?;
    let ready = "q / Ctrl+C 退出";
    let back = "按回车返回菜单";
    let confirm = "确认继续？";
    let cases: &[(&[Step], &[&str])] = &[
        (&[(ready, b"\x03")], &[]),
        (&[(ready, b"\x1b[A"), ("❯ 0. 退出", b"\r")], &[]),
        (
            &[
                (ready, b"\x1b[B"),
                ("❯ 2. 启动服务", b"\x1bOA"),
                ("❯ 1. 查看服务状态", b"\r"),
                (back, b"\x1b[D\x1b[C\r"),
                (ready, b"q"),
            ],
            &["MOCK_STATUS"],
        ),
        (&[(ready, b"3"), (confirm, b"\x1b[A\x1b[B\x03")], &[]),
        (
            &[(ready, b"3"), (confirm, b"\r"), (back, b"\x03")],
            &["已取消"],
        ),
        (
            &[(ready, b"3"), (confirm, b"y"), (back, b"\x03")],
            &["MOCK_STOP"],
        ),
        (
            &[(ready, b"5"), (back, b"\x03")],
            &["操作失败", "MOCK_LOG_FAILURE"],
        ),
        (
            &[(ready, b"6"), (back, b"q\r"), (ready, b"0")],
            &["站点访问地址：https://menu.example"],
        ),
        (
            &[(ready, b"7"), ("1. 列出用户", b"1"), (back, b"\x03")],
            &["用户名"],
        ),
        (
            &[(ready, b"R"), (back, b"\x03")],
            &["本实例未启用受管 HTTPS"],
        ),
        (
            &[
                (ready, b"s"),
                ("请选择访问方式", b"1\n"),
                ("请输入完整域名", b"\n"),
                ("请选择验证方式", b"2\n"),
                ("Cloudflare API Token", b"bad token\n"),
                ("格式无效", b"cfut_visible_echo_123"),
                ("cfut_visible_echo_123", b"\x03"),
            ],
            &[
                "HTTPS 模式与 Cloudflare 密钥",
                "menu.example",
                "bad token",
                "cfut_visible_echo_123",
            ],
        ),
        (
            &[(ready, b"B"), ("请输入备份目录", b"\x03")],
            &["从备份恢复"],
        ),
        (
            &[(ready, b"a"), (confirm, b"n"), (back, b"\x03")],
            &["已取消"],
        ),
        (
            &[
                (ready, b"D"),
                ("请选择", b"2\n"),
                ("请输入 PURGE", b"wrong\n"),
                (back, b"\x03"),
            ],
            &["确认词不匹配"],
        ),
        (&[(ready, b"\x1b[3~\x1b[1;5C\x1bOP0")], &[]),
    ];
    for (steps, expected) in cases {
        let mut cmd = Command::new(&exe);
        cmd.current_dir("/")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("TMPDIR", root);
        let mut words = expected.to_vec();
        words.push(root.to_str().context("测试目录需要 UTF-8 路径")?);
        exercise(&mut cmd, steps, &words).with_context(|| format!("PTY 场景 {steps:?}"))?;
    }
    println!("{} 项 PTY 菜单场景通过", cases.len());
    Ok(())
}
