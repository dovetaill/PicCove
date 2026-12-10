mod pty;
use super::{build, current_arch, process};
use anyhow::{ensure, Context, Result};
use piccove_api::account::Arch;
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub(super) fn script(path: &Path, body: &str) -> Result<()> {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

struct Bootstrap<'a> {
    root: &'a Path,
    script: PathBuf,
    arch: Arch,
}

impl Bootstrap<'_> {
    fn cmd(&self) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.current_dir(self.root)
            .env_clear()
            .env(
                "PATH",
                format!("{}/tools:/usr/bin:/bin", self.root.display()),
            )
            .env("FIXTURE", self.root)
            .env("MACHINE", self.arch.as_str())
            .env("TMPDIR", self.root.join("primary"))
            .env("PICCOVE_BOOTSTRAP_FALLBACK", self.root.join("fallback"))
            .stdin(Stdio::null());
        cmd
    }
    fn clean(&self) -> Result<()> {
        for name in ["primary", "fallback"] {
            ensure!(
                fs::read_dir(self.root.join(name))?.next().is_none(),
                "bootstrap 未清理 {name}"
            );
        }
        ensure!(
            !self.root.join("docker-called").exists(),
            "bootstrap 意外调用 Docker"
        );
        Ok(())
    }
    fn execute(&self, args: &[&str], env: &[(&str, &str)], expected: i32) -> Result<String> {
        let mut cmd = self.cmd();
        let mut log = tempfile::tempfile_in(self.root)?;
        cmd.arg(&self.script)
            .args(args)
            .envs(env.iter().copied())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?);
        let status = detached(&mut cmd)?.wait(Duration::from_secs(10))?;
        log.rewind()?;
        let mut text = String::new();
        log.read_to_string(&mut text)?;
        ensure!(
            status.code() == Some(expected),
            "bootstrap {args:?} -> {status}, expected {expected}: {text}"
        );
        self.clean()?;
        Ok(text)
    }
    fn lines(&self, name: &str) -> Result<Vec<String>> {
        Ok(fs::read_to_string(self.root.join(name))?
            .lines()
            .map(String::from)
            .collect())
    }
    fn package(&self, arch: Arch, payload: &str) -> Result<PathBuf> {
        let stage = self.root.join("stage");
        fs::create_dir_all(stage.join("bin"))?;
        script(&stage.join("bin/piccovectl"), payload)?;
        let name = arch.archive_name("1.2.3");
        let out = self.root.join("packages");
        build::archive(
            &stage,
            &out.join(&name),
            name.strip_suffix(".tar.gz").unwrap(),
        )?;
        build::write_sums(&out, std::slice::from_ref(&name))?;
        Ok(out.join(name))
    }
}

fn detached(cmd: &mut Command) -> Result<process::Group> {
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    process::Group::start(cmd)
}

fn bootstrap(repo: &Path, root: &Path) -> Result<()> {
    for name in ["tools", "primary", "fallback", "packages", "scripts"] {
        fs::create_dir(root.join(name))?;
    }
    let arch = current_arch()?;
    let b = Bootstrap {
        root,
        script: root.join("scripts/install-server.sh"),
        arch,
    };
    fs::copy(repo.join("scripts/install-server.sh"), &b.script)?;
    script(
        &root.join("tools/uname"),
        r#"case "$1" in -s) echo Linux;; -m) echo "$MACHINE";; esac"#,
    )?;
    script(
        &root.join("tools/docker"),
        r#"touch "$FIXTURE/docker-called"; exit 99"#,
    )?;
    script(
        &root.join("tools/curl"),
        r#"for arg do
  case $arg in https://*) url=$arg;; esac
  if [ "${prev:-}" = -o ]; then dest=$arg; fi
  prev=$arg
done
echo "$url" >> "$FIXTURE/urls"
case $url in
  */latest) echo "https://github.com/dovetaill/PicCove/releases/tag/${TAG:-v1.2.3}";;
  *) cp "$FIXTURE/packages/${url##*/}" "$dest";;
esac"#,
    )?;
    let payload = r#"printf '%s\n' "$@" > "$FIXTURE/args"
if [ "${2:-}" = --restore ]; then
  test -f "$3"
  test -z "${TMPDIR:-}"
  copies=$(find "$FIXTURE/primary" "$FIXTURE/fallback" -type f -exec cmp -s "$3" '{}' \; -print)
  test -z "$copies"
fi
if [ -t 0 ]; then echo tty > "$FIXTURE/tty"; fi
exit "${CLI_EXIT:-0}""#;
    let archive = b.package(arch, payload)?;
    let local = archive.to_str().context("测试路径不是 UTF-8")?;
    let name = arch.archive_name("1.2.3");
    let repo = "https://github.com/dovetaill/PicCove/releases";
    for flag in ["help", "-h", "--help"] {
        let help = b.execute(&[flag], &[], 0)?;
        for word in [
            "零参数",
            "--non-interactive",
            "--data-dir",
            "--restore",
            "--origin",
            "--domain",
            "--package",
            "--cloudflare-token",
            "--dns-cloudflare",
            "--external-proxy",
            "cert-renew",
        ] {
            ensure!(help.contains(word), "帮助缺少 {word}");
        }
    }
    for args in [
        &["--package"][..],
        &["--version", "v1.2.3"],
        &["--version", "01.2.3"],
        &["--archive", local, "--package", local],
        &["--package", local, "--version", "1.2.3"],
        &["--package", "http://mirror/a.tar.gz"],
    ] {
        b.execute(args, &[], 1)?;
    }
    ensure!(!root.join("urls").exists(), "离线参数校验触发下载");
    b.execute(&[], &[], 0)?;
    let args = b.lines("args")?;
    ensure!(
        args[..2] == ["setup", "--archive"] && Path::new(&args[2]).ends_with(&name),
        "零参数未进入 setup"
    );
    ensure!(
        b.lines("urls")?
            == [
                format!("{repo}/latest"),
                format!("{repo}/download/v1.2.3/SHA256SUMS"),
                format!("{repo}/download/v1.2.3/{name}")
            ],
        "稳定版下载 URL 不符"
    );
    fs::remove_file(root.join("urls"))?;
    fs::remove_file(root.join("args"))?;
    b.execute(&[], &[("TAG", "v1.2.3-rc.1")], 1)?;
    ensure!(!root.join("args").exists(), "接受了预发布版本");
    fs::remove_file(root.join("urls"))?;
    b.execute(
        &[
            "update",
            "--package",
            &format!("https://mirror.example/releases/{name}"),
        ],
        &[],
        0,
    )?;
    ensure!(
        b.lines("urls")?
            == [
                "https://mirror.example/releases/SHA256SUMS".into(),
                format!("https://mirror.example/releases/{name}")
            ],
        "镜像来源不一致"
    );
    fs::remove_file(root.join("urls"))?;
    let migration = root.join("site backup.tar");
    fs::write(&migration, b"fixture for restore path forwarding")?;
    for flags in [
        &["--data-dir", "/disk/piccove photos"][..],
        &[
            "--restore",
            migration.to_str().context("测试路径不是 UTF-8")?,
            "--data-dir",
            "/disk/piccove photos",
        ],
        &[
            "--domain",
            "img.example.com",
            "--dns-cloudflare",
            "/private/credentials file",
        ][..],
        &[
            "--domain",
            "img.example.com",
            "--cloudflare-token",
            "cfut_test_token_123",
        ],
        &[
            "--origin",
            "https://img.example.com",
            "--domain",
            "img.example.com",
            "--external-proxy",
        ],
    ] {
        let mut args = vec!["--package", local];
        args.extend_from_slice(flags);
        b.execute(&args, &[], 0)?;
        let recorded = b.lines("args")?;
        ensure!(
            recorded[0] == "setup" && recorded[1..1 + flags.len()] == *flags,
            "安装参数未原样转发"
        );
    }
    script(
        &root.join("tools/df"),
        r#"case "$2" in "$FIXTURE/primary") echo 'fs 100 99 1 99% /';; *) exec /bin/df "$@";; esac"#,
    )?;
    for flag in ["--package", "--archive"] {
        b.execute(
            &["--origin", "https://img.example.com", flag, local],
            &[],
            0,
        )?;
        let args = b.lines("args")?;
        ensure!(
            args[..4] == ["setup", "--origin", "https://img.example.com", "--archive"]
                && Path::new(&args[4]).parent().and_then(Path::parent)
                    == Some(root.join("fallback").as_path()),
            "未回退到指定目录"
        );
    }
    fs::remove_file(root.join("tools/df"))?;
    b.execute(
        &["user", "--package", local, "reset-auth", "--", "--help"],
        &[],
        0,
    )?;
    ensure!(
        b.lines("args")? == ["user", "reset-auth", "--", "--help"],
        "管理参数转发错误"
    );
    let sums = root.join("packages/SHA256SUMS");
    let good = fs::read_to_string(&sums)?;
    fs::remove_file(root.join("args"))?;
    fs::remove_file(&sums)?;
    b.execute(&["install", "--package", local], &[], 1)?;
    for bad in [
        good.repeat(2),
        good.replace(&name, "other.tar.gz"),
        format!("{}  {name}", "0".repeat(64)),
        good[1..].into(),
        format!("{good}extra{good}"),
    ] {
        fs::write(&sums, bad)?;
        b.execute(&["install", "--package", local], &[], 1)?;
        ensure!(!root.join("args").exists(), "篡改包被执行");
    }
    ensure!(!root.join("urls").exists(), "本地包触发网络请求");
    let arm = b.package(Arch::Aarch64, payload)?;
    b.execute(
        &["upgrade", "--version", "1.2.3", "--yes"],
        &[("MACHINE", "arm64"), ("CLI_EXIT", "27")],
        27,
    )?;
    let args = b.lines("args")?;
    ensure!(
        args[..3] == ["upgrade", "--yes", "--archive"]
            && Path::new(&args[3]).file_name() == arm.file_name()
            && !b.lines("urls")?.iter().any(|u| u.ends_with("/latest")),
        "arm64 固定版本错误"
    );
    b.package(arch, payload)?;
    let tty = pty::Pty::new()?;
    let mut cmd = b.cmd();
    let mut child = tty.start(cmd.args(["-s", "--", "--package", local]), true)?;
    child
        .child
        .stdin
        .take()
        .context("缺少标准输入管道")?
        .write_all(&fs::read(&b.script)?)?;
    ensure!(
        child.wait(Duration::from_secs(10))?.success()
            && b.lines("tty")? == ["tty"]
            && b.lines("args")?[0] == "setup",
        "管道未重绑到 /dev/tty"
    );
    b.clean()?;
    b.package(
        arch,
        r#"trap 'exit 0' TERM
echo $$ > "$FIXTURE/pid"
while read -r line; do :; done"#,
    )?;
    let mut cmd = b.cmd();
    let mut child = detached(
        cmd.arg(&b.script)
            .args(["--package", local])
            .stdin(Stdio::piped()),
    )?;
    let child_pid = process::wait_for("bootstrap 子进程", Duration::from_secs(5), || {
        let path = root.join("pid");
        if !path.try_exists()? {
            return Ok(None);
        }
        Ok(fs::read_to_string(path)?.trim().parse::<i32>().ok())
    })?;
    ensure!(
        unsafe { libc::kill(child.child.id() as i32, libc::SIGTERM) } == 0,
        "发送 SIGTERM 失败"
    );
    ensure!(
        child.wait(Duration::from_secs(5))?.code() == Some(143)
            && !Path::new(&format!("/proc/{child_pid}")).exists(),
        "bootstrap 未回收子进程"
    );
    b.clean()?;
    b.package(arch, payload)?;
    fs::create_dir(root.join("bin"))?;
    script(&root.join("bin/piccovectl"), payload)?;
    fs::remove_file(root.join("urls"))?;
    for (args, expected) in [
        (&[][..], &["setup"][..]),
        (&["--non-interactive"], &["setup", "--non-interactive"]),
        (&["status"], &["status"]),
        (&["user", "list"], &["user", "list"]),
        (
            &["update", "--version", "1.2.3", "--yes"],
            &["update", "--version", "1.2.3", "--yes"],
        ),
    ] {
        b.execute(args, &[], 0)?;
        ensure!(b.lines("args")? == expected, "同目录 CLI 转发失败");
    }
    for name in [".env", "compose.yml", "release.json"] {
        File::create(root.join(name))?;
    }
    b.execute(&["update", "--package", local], &[], 0)?;
    let args = b.lines("args")?;
    ensure!(
        args[..4] == ["update", "--directory", root.to_str().unwrap(), "--archive"]
            && !root.join("urls").exists(),
        "自定义实例目录转发错误"
    );
    println!("bootstrap 沙箱测试通过");
    Ok(())
}

#[cfg(test)]
#[test]
fn installer_forwards_migration_and_data_paths_without_staging_the_backup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    bootstrap(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .as_path(),
        dir.path(),
    )
}

pub fn run(repo: &Path, binary: Option<&Path>) -> Result<()> {
    let temp = tempfile::Builder::new()
        .prefix("piccove-cli-")
        .tempdir_in("/tmp")?;
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755))?;
    let fixture = temp.path().join("bootstrap");
    fs::create_dir(&fixture)?;
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o755))?;
    bootstrap(repo, &fixture)?;
    super::delivery::checks::run(repo)?;
    let sibling = std::env::current_exe()?.with_file_name("piccovectl");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("apps/api/target"));
    let compiled = [
        sibling,
        target.join("debug/piccovectl"),
        target.join("release/piccovectl"),
        target
            .join(current_arch()?.musl_target())
            .join("release/piccovectl"),
    ];
    if let Some(binary) =
        binary.or_else(|| compiled.iter().find(|p| p.is_file()).map(PathBuf::as_path))
    {
        let dir = temp.path().join("menu");
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        pty::menu(binary, &dir)?;
    } else {
        println!("未指定或找到 piccovectl，已仅运行引导脚本验证");
    }
    Ok(())
}
