use anyhow::{bail, ensure, Context, Result};
use std::{
    fs::File,
    io::{self, Read, Seek},
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

static CANCELLED: OnceLock<Arc<AtomicBool>> = OnceLock::new();

pub fn install_signals() -> Result<()> {
    let flag = CANCELLED.get_or_init(Default::default);
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        signal_hook::flag::register(signal, flag.clone())?;
    }
    Ok(())
}

pub fn interrupted() -> Result<()> {
    ensure!(
        !CANCELLED.get().is_some_and(|f| f.load(Ordering::Relaxed)),
        "xtask 已中断"
    );
    Ok(())
}

// After the interrupted operation and its process group have stopped, run its cleanup.
pub fn begin_cleanup() -> bool {
    CANCELLED
        .get()
        .is_some_and(|flag| flag.swap(false, Ordering::Relaxed))
}

pub struct Group {
    pub child: Child,
    reaped: bool,
}
impl Group {
    pub fn spawn(cmd: &mut Command) -> Result<Self> {
        cmd.process_group(0);
        Self::start(cmd)
    }
    // A PTY child creates a session (and its process group) in pre_exec instead.
    pub fn start(cmd: &mut Command) -> Result<Self> {
        interrupted()?;
        let child = cmd
            .spawn()
            .with_context(|| format!("启动 {:?} 失败", cmd.get_program()))?;
        Ok(Self {
            child,
            reaped: false,
        })
    }
    pub fn poll(&mut self) -> Result<Option<ExitStatus>> {
        interrupted()?;
        let status = self.child.try_wait()?;
        self.reaped = status.is_some();
        Ok(status)
    }
    pub fn wait(&mut self, limit: Duration) -> Result<ExitStatus> {
        let until = Instant::now() + limit;
        let reason = loop {
            match self.poll() {
                Ok(Some(status)) => return Ok(status),
                Err(error) => break error,
                Ok(None) if Instant::now() >= until => {
                    break anyhow::anyhow!("子进程 {} 超时", self.child.id())
                }
                Ok(None) => thread::sleep(Duration::from_millis(20)),
            }
        };
        self.stop()
            .with_context(|| format!("{reason}，回收进程组失败"))?;
        Err(reason)
    }

    fn stop(&mut self) -> Result<()> {
        if self.reaped {
            return Ok(());
        }
        let pgid = self.child.id() as i32;
        // Do not reap the leader until after the final signal: the PGID cannot be reused.
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            if unsafe { libc::kill(-pgid, signal) } == -1 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ESRCH) {
                    return Err(err).with_context(|| format!("killpg({pgid})"));
                }
                break;
            }
            if signal == libc::SIGTERM {
                // piccovectl also gives its own Docker subprocesses two seconds to exit.
                thread::sleep(Duration::from_secs(4));
            }
        }
        self.child.wait().with_context(|| format!("wait({pgid})"))?;
        self.reaped = true;
        Ok(())
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Err(err) = self.stop() {
            eprintln!("回收子进程组失败：{err:#}");
        }
    }
}

pub fn status(cmd: &mut Command) -> Result<ExitStatus> {
    Group::spawn(cmd)?.wait(Duration::from_secs(3600))
}

pub fn run(cmd: &mut Command) -> Result<()> {
    let exit = status(cmd)?;
    ensure!(exit.success(), "{:?} 失败 ({exit})", cmd.get_program());
    Ok(())
}

pub fn capture(cmd: &mut Command) -> Result<String> {
    let mut file: File = tempfile::tempfile()?;
    cmd.stdout(file.try_clone()?);
    run(cmd)?;
    file.rewind()?;
    let mut output = String::new();
    file.read_to_string(&mut output)?;
    Ok(output)
}

pub fn wait_for<T>(
    label: &str,
    timeout: Duration,
    mut probe: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    let start = Instant::now();
    loop {
        interrupted()?;
        if let Some(value) = probe()? {
            return Ok(value);
        }
        if start.elapsed() >= timeout {
            bail!("{label} 超时");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_reaps_the_worker_and_its_group_leader() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let marker = temp.path().join("worker");
        let mut group = Group::spawn(Command::new("sh").arg("-c").arg(
            r#"sleep 60 & worker=$!; trap 'wait "$worker"; exit 0' TERM; echo "$worker" > "$1"; wait "$worker""#,
        ).arg("group-fixture").arg(&marker))?;
        let worker: u32 =
            wait_for(
                "worker PID",
                Duration::from_secs(5),
                || match std::fs::read_to_string(&marker) {
                    Ok(value) if !value.trim().is_empty() => Ok(Some(value.trim().parse()?)),
                    Ok(_) => Ok(None),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                },
            )?;
        let leader = group.child.id();
        assert!(group
            .wait(Duration::ZERO)
            .unwrap_err()
            .to_string()
            .contains("超时"));
        for pid in [leader, worker] {
            assert!(
                !std::path::Path::new(&format!("/proc/{pid}")).exists(),
                "残留 PID {pid}"
            );
        }
        Ok(())
    }
}
