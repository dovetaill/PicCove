use super::*;
use uuid::Uuid;

pub(in crate::ctl) const PENDING: &str = ".piccove-storage-pending.json";

pub(in crate::ctl) fn verify_effective(c: &Value, dir: Option<&Path>) -> Result<()> {
    let mount = c["services"]["api"]["volumes"]
        .as_array()
        .and_then(|v| v.iter().find(|m| m["target"] == "/data"))
        .context("Compose 缺少 /data 挂载")?;
    let matches = match dir {
        Some(p) => mount["type"] == "bind" && mount["source"].as_str().map(Path::new) == Some(p),
        None => mount["type"] == "volume" && mount["source"] == "images",
    };
    ensure!(
        matches && mount["read_only"] != true,
        "有效 Compose 的 /data 挂载与 .env 不一致，请核对发行模板和 compose.override.yml"
    );
    Ok(())
}

fn actual_source(rt: &Runtime, root: &Path, c: &Value, dir: Option<&Path>) -> Result<PathBuf> {
    let id = rt.compose(root, &["ps", "-q", "api"], None)?;
    ensure!(!id.trim().is_empty(), "API 容器未运行");
    let mounts: Vec<Value> = serde_json::from_str(&rt.docker(&[
        "inspect",
        "--format",
        "{{json .Mounts}}",
        id.trim(),
    ])?)
    .context("无法读取 API 容器挂载信息")?;
    let mount = mounts
        .iter()
        .find(|m| m["Destination"] == "/data")
        .context("API 容器缺少 /data 挂载")?;
    let source = Path::new(
        mount["Source"]
            .as_str()
            .context("/data 挂载缺少宿主机来源")?,
    );
    let matches = match dir {
        Some(p) => mount["Type"] == "bind" && source == p,
        None => {
            mount["Type"] == "volume"
                && mount["Name"].as_str()
                    == Some(
                        c["volumes"]["images"]["name"]
                            .as_str()
                            .context("Compose 缺少 images 卷的实际名称")?,
                    )
        }
    };
    ensure!(
        matches && mount["RW"] == true,
        "运行中 API 的 /data 挂载源与 .env 不一致（{}）",
        source.display()
    );
    Ok(source.to_owned())
}

pub(in crate::ctl) fn verify_mount(
    rt: &Runtime,
    root: &Path,
    c: &Value,
    dir: Option<&Path>,
) -> Result<()> {
    verify_effective(c, dir)?;
    actual_source(rt, root, c, dir).map(drop)
}

// The destination is an empty, instance-owned staging directory. Pass names as argv,
// including dotfiles and newlines. cp -a preserves modes and numeric ownership.
const COPY: &str = r#"
set -eu
set -o pipefail
src=$1 dst=$2
test "$(stat -c '%d:%i' "$src/uploads")" = "$3"
copy_children() {
    from=$1 to=$2
    shift 2
    find "$from" -mindepth 1 -maxdepth 1 "$@" -exec sh -ec 'to=$1; shift; cp -a -- "$@" "$to/"' sh "$to" {} +
}
copy_children "$src" "$dst" ! -name uploads ! -name .piccove-data-owner ! -name .piccove.lock
copy_children "$src/uploads" "$dst/uploads" ! -name .piccove.lock ! -name .staging
if [ -d "$src/uploads/.staging" ]; then
    stage="$src/uploads/.staging"
    test ! -L "$stage"
    mkdir "$dst/uploads/.staging"
    copy_children "$stage" "$dst/uploads/.staging" ! -name '.upload-*.part'
    owner=$(stat -c '%u:%g' "$stage")
    mode=$(stat -c '%a' "$stage")
    chown "$owner" "$dst/uploads/.staging"
    chmod "$mode" "$dst/uploads/.staging"
fi
sync -f "$dst"
if [ -e "$src/master.key" ]; then cmp "$src/master.key" "$dst/master.key" >/dev/null; fi
totals() {
    (cd "$1" && find . -type f ! -path './.piccove.lock' ! -path './.staging/.upload-*.part' -exec stat -c '%s' {} +) |
        awk '{ bytes += $1 } END { printf "%d %.0f\n", NR, bytes }'
}
old=$(totals "$src/uploads")
new=$(totals "$dst/uploads")
test "$old" = "$new" || { echo "上传目录普通文件数或总字节不一致：$old / $new" >&2; exit 1; }
"#;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Preparing,
    Copying,
    Switching,
    RollingBack,
    Accepted,
    RolledBack,
}

#[derive(Serialize, Deserialize)]
struct Relocation {
    id: Uuid,
    old_data_dir: Option<String>,
    new_data_dir: PathBuf,
    storage_id: Uuid,
    old_identity: String,
    new_identity: Option<String>,
    had_target: bool,
    running: Vec<String>,
    phase: Phase,
}

impl Relocation {
    // Both renames stay on the destination filesystem. The old source is never moved.
    fn work(&self) -> PathBuf {
        self.new_data_dir
            .with_file_name(format!(".piccove-storage-{}", self.id))
    }

    fn container(&self) -> String {
        format!("piccove-storage-{}", self.id)
    }

    fn save(&mut self, root: &Path, phase: Phase) -> Result<()> {
        let previous = self.phase;
        self.phase = phase;
        if let Err(e) = atomic_write(&root.join(PENDING), 0o600, |f| {
            Ok(serde_json::to_writer(f, &self)?)
        }) {
            self.phase = previous;
            return Err(e);
        }
        Ok(File::open(root)?.sync_all()?)
    }

    fn set_identity(&self, rt: &Runtime, root: &Path, forward: bool) -> Result<()> {
        let new = self
            .new_identity
            .as_deref()
            .context("切盘记录缺少新目录身份")?;
        let old = sql_literal(&self.old_identity)?;
        let new = sql_literal(new)?;
        let (from, to) = if forward { (&old, &new) } else { (&new, &old) };
        let id = self.storage_id;
        let sql = format!("UPDATE storage_locations SET identity={to} WHERE id='{id}' AND kind='local' AND path='/data/uploads' AND identity IN ({from},{to}) RETURNING id;");
        ensure!(
            postgres_stdin(rt, root, &sql)?.trim() == id.to_string(),
            "基础存储登记或身份已改变，无法成对切换"
        );
        Ok(())
    }

    fn sync_names(&self) -> Result<()> {
        File::open(self.work())?.sync_all()?;
        Ok(File::open(
            self.new_data_dir
                .parent()
                .context("图片数据目录缺少父目录")?,
        )?
        .sync_all()?)
    }

    fn restore_target(&self, root: &Path) -> Result<()> {
        let work = self.work();
        let previous = work.join("previous");
        let incoming = work.join("incoming");
        if !incoming.try_exists()? && (!self.had_target || previous.try_exists()?) {
            ensure!(
                owner_matches(&self.new_data_dir, root)?,
                "候选目录归属不同，拒绝撤回"
            );
            fs::rename(&self.new_data_dir, &incoming)?;
        }
        if previous.try_exists()? {
            fs::rename(previous, &self.new_data_dir)?;
        }
        self.sync_names()
    }

    fn accept(&mut self, rt: &Runtime, root: &Path) -> Result<()> {
        let c = owned_compose(rt, root)?;
        let expected = Some(self.new_data_dir.as_path());
        verify_effective(&c, expected)?;
        // Verify the live API mount before starting web and opening external traffic.
        rt.compose(
            root,
            &[
                "up",
                "-d",
                "--no-deps",
                "--wait",
                "--wait-timeout",
                "120",
                "api",
            ],
            None,
        )?;
        actual_source(rt, root, &c, expected)?;
        rt.compose(
            root,
            &["up", "-d", "--wait", "--wait-timeout", "120", "api", "web"],
            None,
        )?;
        health_with_config(root, &c)?;
        self.save(root, Phase::Accepted)
    }

    fn switch(&mut self, rt: &Runtime, root: &Path, uid: u32, gid: u32) -> Result<()> {
        let work = self.work();
        fs::DirBuilder::new().mode(0o700).create(&work)?;
        let incoming = work.join("incoming");
        prepare_data_dir(&incoming, root, uid, gid)?;
        self.save(root, Phase::Copying)?;
        rt.compose(root, &["stop", "api", "web"], None)
            .context("停止图片写入失败")?;
        let bind = format!("{}:/piccove-new", incoming.display());
        run_named_api(
            rt,
            root,
            &self.container(),
            (
                &[
                    "-v",
                    &bind,
                    "--user",
                    "0:0",
                    "--cap-add",
                    "CHOWN",
                    "--cap-add",
                    "FOWNER",
                    "--cap-add",
                    "DAC_OVERRIDE",
                ],
                "sh",
                &[
                    "-ec",
                    COPY,
                    "sh",
                    "/data",
                    "/piccove-new",
                    &self.old_identity,
                ],
            ),
            None,
            None,
            86400,
        )
        .context("复制图片数据或核对主密钥、普通文件数与字节失败")?;
        File::open(&incoming)?.sync_all()?;
        self.save(root, Phase::Switching)?;
        if self.had_target {
            let previous = work.join("previous");
            fs::rename(&self.new_data_dir, &previous)?;
            self.sync_names()?;
            // Check the displaced directory under our private parent: another writer
            // could have added files while the candidate was being copied.
            ensure!(
                mountpoints(&previous)?.is_empty(),
                "切盘期间目标目录内出现了挂载"
            );
            normalize_data_dir(&previous, root, &[])?;
            available_target(&previous, root)?;
        } else {
            ensure!(
                !self.new_data_dir.try_exists()?,
                "复制期间目标目录被其他操作创建"
            );
        }
        fs::rename(&incoming, &self.new_data_dir)?;
        self.sync_names()?;
        let bind = format!("{}:/data", self.new_data_dir.display());
        let identity = run_named_api(
            rt,
            root,
            &self.container(),
            (&["-v", &bind], "stat", &["-c", "%d:%i", UPLOADS]),
            None,
            None,
            120,
        )
        .context("从容器核验目标 uploads 身份失败")?;
        ensure!(
            !identity.trim().is_empty() && identity.trim() != self.old_identity,
            "目标 uploads 并非独立的新目录"
        );
        self.new_identity = Some(identity.trim().to_owned());
        self.save(root, Phase::Switching)?;
        self.set_identity(rt, root, true)?;
        EnvFile::read(root)?.update(
            root,
            &[(
                ENV,
                self.new_data_dir.to_str().context("图片目录不是 UTF-8")?,
            )],
        )?;
        self.accept(rt, root)
    }

    fn rollback(&mut self, rt: &Runtime, root: &Path) -> Result<()> {
        if self.phase != Phase::Preparing {
            remove_api_container(rt, &self.container())?;
        }
        if self.phase == Phase::Switching {
            self.save(root, Phase::RollingBack)?;
        }
        if self.phase == Phase::RollingBack && self.new_identity.is_some() {
            rt.compose(root, &["stop", "api", "web"], None)?;
            self.set_identity(rt, root, false)?;
            let env = EnvFile::read(root)?;
            match &self.old_data_dir {
                Some(dir) => env.update(root, &[(ENV, dir)])?,
                None => env.remove(root, ENV)?,
            }
        }
        let restart = (|| -> Result<()> {
            if self.phase == Phase::Preparing || self.running.is_empty() {
                return Ok(());
            }
            let mut up = vec!["up", "-d", "--no-deps", "--wait", "--wait-timeout", "120"];
            up.extend(self.running.iter().map(String::as_str));
            rt.compose(root, &up, None)?;
            let c = owned_compose(rt, root)?;
            if self.running.iter().any(|s| s == "api") {
                verify_mount(rt, root, &c, configured(&EnvFile::read(root)?).as_deref())?;
            }
            if self.running.len() == 2 {
                health_with_config(root, &c)?;
            }
            Ok(())
        })();
        if let Err(error) = &restart {
            eprintln!("原图片盘配置已还原，原服务未就绪：{error:#}");
        }
        if self.phase == Phase::RollingBack {
            self.restore_target(root)?;
        }
        self.save(root, Phase::RolledBack)?;
        self.clean(root)?;
        restart.context("数据与配置已回滚，修复上述服务错误后可再次运行 piccovectl start 或 config")
    }

    fn publish(&self, root: &Path) -> Result<()> {
        ensure!(
            owner_matches(&self.new_data_dir, root)?,
            "已验收的数据盘未挂载或归属已改变"
        );
        self.clean(root)
    }

    fn clean(&self, root: &Path) -> Result<()> {
        let work = self.work();
        if work.try_exists()? {
            ensure!(
                mountpoints(&work)?.is_empty(),
                "切盘暂存目录中出现挂载，拒绝清理 {}",
                work.display()
            );
            fs::remove_dir_all(&work)?;
            File::open(work.parent().context("暂存目录缺少父目录")?)?.sync_all()?;
        }
        fs::remove_file(root.join(PENDING))?;
        Ok(File::open(root)?.sync_all()?)
    }
}

pub(in crate::ctl) fn recover(rt: &Runtime, root: &Path) -> Result<()> {
    verify_root_owned_tree(&root.join(PENDING), true)?;
    let mut job: Relocation =
        serde_json::from_reader(File::open(root.join(PENDING))?).context("读取切盘恢复日志失败")?;
    bounded(&job.new_data_dir, root)?;
    ordinary(&job.work())?;
    if matches!(job.phase, Phase::Preparing | Phase::RolledBack) {
        return job.clean(root);
    }
    config(rt, root)?;
    if job.phase == Phase::Accepted {
        job.accept(rt, root)?;
        return job.publish(root);
    }
    if !operations::running(rt, root)?.contains("postgres") {
        rt.compose(
            root,
            &["up", "-d", "--wait", "--wait-timeout", "120", "postgres"],
            None,
        )?;
    }
    if job.phase == Phase::Switching
        && configured(&EnvFile::read(root)?).as_ref() == Some(&job.new_data_dir)
    {
        match job
            .set_identity(rt, root, true)
            .and_then(|()| job.accept(rt, root))
        {
            Ok(()) => return job.publish(root),
            Err(e) if job.phase == Phase::Accepted => {
                return Err(e).context("切盘已验收，请再次执行 piccovectl config 收尾")
            }
            Err(e) => {
                job.rollback(rt, root)
                    .with_context(|| format!("接续验收失败（{e:#}），回滚尚未完成"))?;
                return Err(e).context("接续切盘验收失败，已回滚原图片存储");
            }
        }
    }
    job.rollback(rt, root)
        .context("回滚尚未完成，请修复上述错误后再次执行 piccovectl config")?;
    println!("已回滚上次中断的切盘，恢复原图片存储。");
    Ok(())
}

pub(in crate::ctl) fn relocate_data_dir(rt: &Runtime, root: &Path, raw: &Path) -> Result<()> {
    let mounts = mountpoints(Path::new("/"))?;
    let dir = normalize_data_dir(raw, root, &mounts)?;
    let env = EnvFile::read(root)?;
    let old = configured(&env);
    let c = config(rt, root)?;
    verify_effective(&c, old.as_deref())?;
    let services = operations::running(rt, root)?;
    ensure!(
        services.contains("postgres"),
        "在线切盘需要 PostgreSQL 正在运行"
    );
    let source = if services.contains("api") {
        actual_source(rt, root, &c, old.as_deref())?
    } else if let Some(p) = &old {
        p.clone()
    } else {
        let name = c["volumes"]["images"]["name"]
            .as_str()
            .context("缺少原图片卷名称")?;
        PathBuf::from(
            rt.docker(&["volume", "inspect", "--format", "{{.Mountpoint}}", name])?
                .trim(),
        )
    };
    if old.as_deref() == Some(&dir) {
        println!("图片主存储已位于 {}", dir.display());
        return Ok(());
    }
    ensure!(
        !dir.starts_with(&source) && !source.starts_with(&dir),
        "新旧图片目录不能重叠"
    );
    ensure!(
        !mounts.iter().any(|p| p.starts_with(&dir)),
        "目标图片目录含有子挂载，请使用独立目录"
    );
    available_target(&dir, root)?;
    let candidate: Value = serde_json::from_str(&rt.command(
        compose_command(root, &["config", "--format", "json"]).env(ENV, &dir),
        None,
        None,
        120,
    )?)?;
    verify_effective(&candidate, Some(&dir))?;
    let record = postgres_stdin(
        rt,
        root,
        "SELECT id, identity FROM storage_locations WHERE kind='local' AND path='/data/uploads';",
    )?;
    let (id, identity) = record
        .trim_end()
        .split_once('|')
        .context("未找到基础上传目录登记")?;
    let storage_id = id.parse().context("基础存储 ID 无效")?;
    let info = run_api(
        rt,
        root,
        "sh",
        &[
            "-ec",
            "stat -c '%d:%i' /data/uploads; du -sk /data; id -u; id -g",
        ],
        None,
        None,
        3600,
    )
    .context("读取原图片盘身份、占用与容器身份失败")?;
    let mut lines = info.lines();
    ensure!(
        lines.next() == Some(identity),
        "旧 uploads 的容器身份与数据库不一致，请核对挂载"
    );
    let used: u64 = lines
        .next()
        .and_then(|s| s.split_whitespace().next())
        .context("缺少图片盘占用量")?
        .parse()
        .context("图片盘占用量无效")?;
    let required = used
        .checked_mul(1024)
        .and_then(|b| b.checked_add(256 << 20))
        .context("图片盘占用量过大")?;
    let free =
        fs2::available_space(existing_ancestor(&dir)?).context("读取目标图片盘可用空间失败")?;
    ensure!(
        free >= required,
        "目标盘可用 {free} 字节，切盘至少需要 {required} 字节（含 256 MiB 余量）"
    );
    let uid = lines
        .next()
        .context("缺少 API 用户 ID")?
        .parse()
        .context("API 用户 ID 无效")?;
    let gid = lines
        .next()
        .context("缺少 API 组 ID")?
        .parse()
        .context("API 组 ID 无效")?;
    create_program_dirs(dir.parent().context("图片目录缺少父目录")?)?;
    let mut job = Relocation {
        id: Uuid::new_v4(),
        old_data_dir: env.get(ENV),
        had_target: dir.try_exists()?,
        new_data_dir: dir,
        storage_id,
        old_identity: identity.into(),
        new_identity: None,
        running: services
            .into_iter()
            .filter(|s| matches!(s.as_str(), "api" | "web"))
            .collect(),
        phase: Phase::Preparing,
    };
    job.save(root, Phase::Preparing)?;
    if let Err(e) = job.switch(rt, root, uid, gid) {
        let recovery = Runtime {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        if job.phase == Phase::Accepted {
            return Err(e).context("切盘已验收，持久化收尾失败，请执行 piccovectl config");
        }
        job.rollback(&recovery, root)
            .with_context(|| format!("切盘失败（{e:#}），恢复原部署时出错"))?;
        bail!("切盘失败，已恢复原图片存储：{e:#}");
    }
    job.publish(root)
        .context("切盘已验收，清理暂存目录失败，请执行 piccovectl config")?;
    println!("图片主存储已切换并通过验收：{}", job.new_data_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests;
