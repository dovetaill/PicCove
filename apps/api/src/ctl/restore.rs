use super::*;
use uuid::Uuid;

pub(super) const PENDING: &str = ".piccove-restore-pending.json";
const START: &[&str] = &["up", "-d", "--wait", "--wait-timeout", "120", "--no-deps"];

// Only top-level entries move. The mount point, including its dev:ino, stays in place.
// The marker distinguishes a partial evacuation from a partial installation.
const DIRECTORY: &str = r#"
set -eu
dir=$1 id=$2 action=$3
if [ "$(stat -c '%d:%i' "$6")" != "$7" ]; then
    echo "恢复目录的挂载身份已改变，请恢复原挂载：$dir" >&2; exit 1
fi
incoming="$dir/.piccove-restore-incoming-$id"
old="$dir/.piccove-restore-old-$id"
installing="$dir/.piccove-restore-installing-$id"
move_entries() {
    for entry in "$1"/* "$1"/.[!.]* "$1"/..?*; do
        [ -e "$entry" ] || [ -L "$entry" ] || continue
        name=${entry##*/}
        if [ "$1" = "$dir" ]; then
            case "$name" in .piccove-restore-*) continue;; esac
        fi
        if [ -e "$2/$name" ] || [ -L "$2/$name" ]; then
            echo "恢复目录条目冲突：$2/$name" >&2; exit 1
        fi
        mv "$entry" "$2/$name"
    done
}
case "$action" in
    stage)
        umask 077
        if [ "$4" = missing ]; then mkdir "$dir"; fi
        mkdir "$incoming"
        if [ "$5" = images.tar.gz ]; then
            tar -xzf - -C "$incoming" --strip-components=1
        else
            tar -xzf - -C "$incoming"
        fi
        chmod 700 "$incoming"
        sync -f "$incoming"
        ;;
    switch)
        test -d "$incoming" && test ! -L "$incoming" || { echo "缺少已解包的暂存目录：$dir" >&2; exit 1; }
        mkdir -m 700 "$old"
        move_entries "$dir" "$old"
        sync "$dir" "$old"
        mkdir -m 700 "$installing"
        sync "$dir"
        move_entries "$incoming" "$dir"
        sync "$incoming" "$dir"
        ;;
    rollback)
        if [ -d "$installing" ]; then
            test -d "$old" && test -d "$incoming" || { echo "回滚目录缺少原副本或暂存目录：$dir" >&2; exit 1; }
            move_entries "$dir" "$incoming"
            sync "$dir" "$incoming"
            rmdir "$installing"
            sync "$dir"
        fi
        if [ -d "$old" ]; then move_entries "$old" "$dir"; rmdir "$old"; sync -f "$dir"; fi
        ;;
    clean)
        rm -rf "$incoming" "$old" "$installing"
        if [ "$4" = missing ] && [ -d "$dir" ]; then rmdir "$dir"; fi
        ;;
esac"#;

const KEY: &str = r#"
set -eu
key=$1 guard="$(dirname "$1")/.piccove-restore-key-$2"
case "$3" in
    check|switch)
        test ! -L "$key"
        if [ -e "$key" ]; then
            test -f "$key"
            mode=$(stat -c '%a' "$key")
            if [ -r "$key" ] && [ $((0$mode & 077)) -eq 0 ]; then
                [ -n "$4" ] || exit 0
                sum=$(sha256sum < "$key")
                [ "${sum%% *}" != "$4" ] || exit 0
            elif [ -z "$4" ]; then
                echo "原主密钥不可读取或权限不安全，备份中没有替代密钥：$key" >&2; exit 1
            fi
        fi
        test "$5" = writable && test -w "$(dirname "$key")" || {
            echo "主密钥文件无法替换，请核对挂载与备份密钥：$key" >&2; exit 1; }
        [ "$3" = switch ] || exit 0
        umask 077
        mkdir "$guard"
        if [ -n "$4" ]; then
            cat > "$guard/new"
            sum=$(sha256sum < "$guard/new")
            [ "${sum%% *}" = "$4" ] || { echo "收到的主密钥与备份校验值不符" >&2; exit 1; }
        fi
        if [ -e "$key" ]; then mv "$key" "$guard/old"; else touch "$guard/absent"; fi
        sync "$guard" "$(dirname "$key")"
        if [ -n "$4" ]; then mv "$guard/new" "$key"; fi
        sync -f "$guard"
        ;;
    rollback)
        if [ -f "$guard/old" ]; then mv -f "$guard/old" "$key"
        elif [ -f "$guard/absent" ]; then rm -f "$key"; fi
        if [ -d "$guard" ]; then rm -rf "$guard"; sync -f "$(dirname "$key")"; fi
        ;;
    clean) rm -rf "$guard";;
esac"#;

// Report the space available to the actual container user, on the filesystem it will write.
const SPACE: &str = r#"
set -eu
p=${1:-"$PGDATA"}
state=existing
if [ ! -e "$p" ] && [ ! -L "$p" ] && [ "${2:-}" = default ]; then
    p=$(dirname "$p"); state=missing
fi
test -d "$p" && test -w "$p" && test -x "$p" && test "$(realpath "$p")" = "$p" || exit 1
identity=$(stat -c '%d:%i' "$p")
df=$(df -Pk "$p")
blocks=$(printf '%s\n' "$df" | awk 'END { print $4 }')
echo "$identity $blocks $state""#;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Preparing,
    Switching,
    Accepted,
}

#[derive(Serialize, Deserialize)]
struct Target {
    path: String,
    archive: String,
    identity: String,
    missing: bool,
}

#[derive(Serialize, Deserialize)]
struct Restore {
    id: Uuid,
    backup: PathBuf,
    targets: Vec<Target>,
    key_path: Option<String>,
    running: Vec<String>,
    phase: Phase,
}

impl Restore {
    fn container_name(&self) -> String {
        format!("piccove-restore-{}", self.id.simple())
    }

    fn save(&mut self, root: &Path, phase: Phase) -> Result<()> {
        let previous = self.phase;
        self.phase = phase;
        if let Err(e) = atomic_write(&root.join(PENDING), 0o600, |file| {
            Ok(serde_json::to_writer(file, &self)?)
        }) {
            self.phase = previous;
            return Err(e);
        }
        File::open(root)?.sync_all()?;
        Ok(())
    }

    fn directory(
        &self,
        rt: &Runtime,
        root: &Path,
        t: &Target,
        action: &str,
        input: Option<File>,
    ) -> Result<()> {
        let state = if t.missing && self.phase != Phase::Accepted {
            "missing"
        } else {
            "existing"
        };
        let path = Path::new(&t.path);
        let probe = if t.missing {
            path.parent().context("恢复目录缺少父目录")?
        } else {
            path
        };
        run_named_api(
            rt,
            root,
            &self.container_name(),
            (
                "sh",
                &[
                    "-ec",
                    DIRECTORY,
                    "sh",
                    &t.path,
                    &self.id.simple().to_string(),
                    action,
                    state,
                    &t.archive,
                    probe.to_str().context("恢复目录不是 UTF-8")?,
                    &t.identity,
                ],
            ),
            input,
            None,
            3600,
        )
        .with_context(|| format!("恢复目录 {}，步骤 {action} 失败", t.path))?;
        Ok(())
    }

    fn key(
        &self,
        rt: &Runtime,
        root: &Path,
        action: &str,
        expected: &str,
        writable: bool,
        input: Option<File>,
    ) -> Result<()> {
        if let Some(path) = &self.key_path {
            run_named_api(
                rt,
                root,
                &self.container_name(),
                (
                    "sh",
                    &[
                        "-ec",
                        KEY,
                        "sh",
                        path,
                        &self.id.simple().to_string(),
                        action,
                        expected,
                        if writable { "writable" } else { "readonly" },
                    ],
                ),
                input,
                None,
                120,
            )
            .with_context(|| format!("主密钥 {path}，步骤 {action} 失败"))?;
        }
        Ok(())
    }

    fn swap(&self, rt: &Runtime, root: &Path, rollback: bool) -> Result<()> {
        let id = self.id.simple();
        let old = format!("piccove_old_{id}");
        let candidate = format!("piccove_restore_{id}");
        let old_lit = sql_literal(&old)?;
        let candidate_lit = sql_literal(&candidate)?;
        // PostgreSQL forbids ALTER DATABASE inside a transaction block; coordinate with a
        // session-level advisory lock and reconcile against pg_database so retries are idempotent.
        let sql = if rollback {
            format!(
                "SELECT pg_advisory_lock(hashtextextended({old_lit}, 0));
SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = {old_lit}) AS has_old,
       EXISTS(SELECT 1 FROM pg_database WHERE datname = 'piccove') AS has_live,
       EXISTS(SELECT 1 FROM pg_database WHERE datname = {candidate_lit}) AS has_candidate \\gset
\\if :has_old
\\if :has_live
\\if :has_candidate
\\else
SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = 'piccove' AND pid <> pg_backend_pid();
ALTER DATABASE piccove RENAME TO {candidate};
\\endif
\\endif
SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = {old_lit} AND pid <> pg_backend_pid();
ALTER DATABASE {old} RENAME TO piccove;
\\endif"
            )
        } else {
            format!(
                "SELECT pg_advisory_lock(hashtextextended({old_lit}, 0));
SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = {old_lit}) AS has_old,
       EXISTS(SELECT 1 FROM pg_database WHERE datname = 'piccove') AS has_live,
       EXISTS(SELECT 1 FROM pg_database WHERE datname = {candidate_lit}) AS has_candidate \\gset
\\if :has_live
\\if :has_old
\\else
SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = 'piccove' AND pid <> pg_backend_pid();
ALTER DATABASE piccove RENAME TO {old};
\\endif
\\endif
\\if :has_candidate
SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = {candidate_lit} AND pid <> pg_backend_pid();
ALTER DATABASE {candidate} RENAME TO piccove;
\\endif"
            )
        };
        postgres_database(rt, root, "postgres", &sql).context("切换 PostgreSQL 数据库名称失败")?;
        Ok(())
    }

    fn finish(&self, rt: &Runtime, root: &Path) -> Result<()> {
        let accepted = self.phase == Phase::Accepted;
        if self.phase == Phase::Switching {
            rt.compose(root, &["stop", "api", "web"], None)
                .context("回滚前停止应用失败")?;
            self.swap(rt, root, true)?;
            self.key(rt, root, "rollback", "", true, None)?;
            for target in self.targets.iter().rev() {
                self.directory(rt, root, target, "rollback", None)?;
            }
        }
        if accepted {
            self.key(rt, root, "clean", "", true, None)?;
        } else {
            for target in self.targets.iter().filter(|t| t.missing) {
                self.directory(rt, root, target, "clean", None)?;
            }
        }
        let restart = (|| -> Result<()> {
            if !accepted && !self.running.is_empty() {
                let mut start = START.to_vec();
                start.extend(self.running.iter().map(String::as_str));
                rt.compose(root, &start, None).context("恢复原有服务失败")?;
                if self.running.len() == 2 {
                    health(rt, root).context("原有服务回滚验收失败")?;
                }
            }
            Ok(())
        })();
        if let Err(error) = &restart {
            eprintln!("原数据已还原，但服务未就绪：{error:#}");
        }
        // Reopen the original site before reclaiming potentially large staged archives.
        for target in self.targets.iter().filter(|t| accepted || !t.missing) {
            self.directory(rt, root, target, "clean", None)?;
        }
        let prefix = if accepted { "old" } else { "restore" };
        postgres_database(
            rt,
            root,
            "postgres",
            &format!(
                "DROP DATABASE IF EXISTS piccove_{prefix}_{} WITH (FORCE);",
                self.id.simple()
            ),
        )
        .context("清理恢复数据库副本失败")?;
        fs::remove_file(root.join(PENDING))?;
        File::open(root)?.sync_all()?;
        // An already-unhealthy original site must still be able to retry from its backup.
        restart
    }
}

fn mount_at<'a>(mounts: &'a [Value], path: &Path) -> Option<(&'a Path, &'a Value)> {
    mounts
        .iter()
        .filter_map(|m| Some((Path::new(m["target"].as_str()?), m)))
        .filter(|(target, _)| path.starts_with(target))
        .max_by_key(|(target, _)| target.components().count())
}

// Inspect the same verified file descriptor later given to tar. Links and special files
// cannot be safely installed as image objects, and archive entries must stay inside staging.
fn archive_bytes(file: &mut File, images: bool) -> Result<u64> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&mut *file));
    let mut bytes = 0u64;
    let mut has_root = false;
    for entry in archive.entries()? {
        let entry = entry?;
        let path = entry.path()?;
        ensure!(
            path.components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
            "原图归档含越界路径"
        );
        let relative = if images {
            path.strip_prefix("uploads")
                .context("原图归档缺少 uploads 根目录")?
        } else {
            &path
        };
        let top = relative.components().find_map(|c| {
            if let Component::Normal(n) = c {
                Some(n)
            } else {
                None
            }
        });
        ensure!(
            !top.is_some_and(|n| n.as_encoded_bytes().starts_with(b".piccove-restore-")),
            "归档含恢复工作目录"
        );
        let kind = entry.header().entry_type();
        ensure!(kind.is_file() || kind.is_dir(), "原图归档含链接或特殊文件");
        ensure!(top.is_some() || kind.is_dir(), "归档的根条目不是目录");
        has_root = true;
        bytes = bytes.checked_add(entry.size()).context("原图归档过大")?;
    }
    ensure!(has_root, "原图归档为空或损坏");
    io::copy(&mut archive.into_inner(), &mut io::sink()).context("原图归档 gzip 校验失败")?;
    file.rewind()?;
    Ok(bytes)
}

fn disk_space(
    report: &str,
    required: u64,
    disks: &mut BTreeMap<u64, (u64, u64)>,
) -> Result<(String, bool)> {
    let mut fields = report.split_whitespace();
    let identity = fields.next().context("缺少恢复目录设备信息")?;
    let (dev, _) = identity.split_once(':').context("设备身份格式错误")?;
    let available = fields
        .next()
        .context("缺少磁盘剩余空间")?
        .parse::<u64>()?
        .checked_mul(1024)
        .context("磁盘容量溢出")?;
    let missing = match fields.next() {
        Some("missing") => true,
        Some("existing") => false,
        _ => bail!("恢复目录状态无效"),
    };
    let (used, free) = disks.entry(dev.parse()?).or_insert((64 << 20, available));
    *used = used.checked_add(required).context("所需空间溢出")?;
    *free = (*free).min(available);
    ensure!(
        *free >= *used,
        "恢复空间不足，设备 {dev} 需要 {used} 字节，可用 {free} 字节"
    );
    Ok((identity.to_owned(), missing))
}

pub(super) fn verify_credentials(
    rt: &Runtime,
    root: &Path,
    database: &str,
    key: &[u8; 32],
) -> Result<()> {
    let rows = postgres_database(
        rt,
        root,
        database,
        "SELECT id,kind,encode(credentials_cipher,'hex')
            FROM storage_locations WHERE credentials_cipher IS NOT NULL;",
    )?;
    for row in rows.lines() {
        let mut fields = row.splitn(3, '|');
        let id: Uuid = fields.next().context("凭据缺少存储 ID")?.parse()?;
        let kind = fields.next().context("凭据缺少存储类型")?;
        let data = hex::decode(fields.next().context("凭据缺少密文")?)?;
        piccove_api::credentials::decrypt(key, id, kind, &data)
            .with_context(|| format!("存储 {id} 的凭据校验失败"))?;
    }
    Ok(())
}

fn verify_candidate(
    rt: &Runtime,
    root: &Path,
    database: &str,
    manifest: &[StorageLocation],
    complete_manifest: bool,
    key: Option<&[u8; 32]>,
) -> Result<()> {
    let registered = storage_locations(rt, root, database)?.unwrap_or_default();
    ensure!(
        (!complete_manifest || manifest.len() == registered.len())
            && manifest
                .iter()
                .all(|e| registered.iter().any(|r| e.id == r.id
                    && e.kind == r.kind
                    && e.path == r.path
                    && e.has_credentials == r.has_credentials)),
        "存储清单与候选数据库的登记不一致"
    );
    if registered.iter().any(|r| r.has_credentials) {
        let key = key.context("候选库含加密凭据，缺少备份主密钥")?;
        verify_credentials(rt, root, database, key)?;
    }
    let mut sql = String::from("BEGIN; UPDATE storage_locations l SET identity=id::text WHERE COALESCE(to_jsonb(l)->>'kind','local')='local';\n");
    let mut identities = BTreeSet::new();
    for location in &registered {
        let Some(path) = location.local_path() else {
            continue;
        };
        let id = sql_literal(&location.id.to_string())?;
        if !complete_manifest
            && location.external_path().is_some()
            && !manifest.iter().any(|e| e.id == location.id)
        {
            let sql = format!("SELECT count(*) FROM images i JOIN storage_locations s ON
                s.id=(to_jsonb(i)->>'storage_id')::uuid OR ((to_jsonb(i)->>'storage_id') IS NULL AND s.path=i.storage_root)
                WHERE s.id={id};");
            ensure!(
                postgres_database(rt, root, database, &sql)?.trim() == "0",
                "旧备份缺少已登记文件的归档：{path}"
            );
        }
        let stat = run_api(rt, root, "stat", &["-c", "%d:%i", path], None, None, 120)
            .with_context(|| format!("读取 {path} 的设备号和 inode 失败"))?;
        let identity = stat.trim();
        ensure!(
            identities.insert(identity.to_owned()),
            "多个本机存储指向同一目录：{path}"
        );
        sql.push_str(&format!(
            "UPDATE storage_locations SET identity={} WHERE id={id};\n",
            sql_literal(identity)?
        ));
    }
    if !identities.is_empty() {
        sql.push_str("COMMIT;");
        postgres_database(rt, root, database, &sql).context("重绑候选库的存储目录身份失败")?;
    }
    Ok(())
}

// Through v0.6 a manifest listed only external disks and could be absent altogether.
fn read_manifest(file: Option<File>) -> Result<(Vec<StorageLocation>, bool)> {
    let Some(file) = file else {
        return Ok((Vec::new(), false));
    };
    let rows: Vec<Value> = serde_json::from_reader(file).context("多盘备份清单损坏")?;
    let complete = rows.first().is_none_or(|r| r.get("kind").is_some());
    let mut entries = Vec::new();
    let mut ids = BTreeSet::new();
    for row in rows {
        ensure!(
            row.get("kind").is_some() == complete,
            "存储清单含混用的版本格式"
        );
        let archive = row.get("archive").cloned();
        let entry: StorageLocation = serde_json::from_value(row).context("存储登记格式损坏")?;
        ensure!(
            ids.insert(entry.id) && (entry.kind == "local") == entry.path.is_some(),
            "存储登记重复或类型与清单路径不匹配"
        );
        if let Some(name) = archive {
            ensure!(
                name == json!(entry.archive_name()),
                "存储清单中的归档名不正确"
            );
        }
        entries.push(entry);
    }
    Ok((entries, complete))
}

pub(super) fn run(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    confirm(rt, args)?;
    let _lock = lock(root, "restore")?;
    https::recover(Path::new("/"), root)?;
    let compose = config(rt, root)?;
    let backup = std::path::absolute(args.backup.as_deref().context("restore 需要备份目录")?)?;
    let pending = root.join(PENDING);
    if check_replacement(&pending)?.is_some() {
        let previous: Restore =
            serde_json::from_reader(File::open(&pending)?).context("恢复进度记录损坏")?;
        // A killed CLI may have left Docker executing a move inside this one-off container.
        remove_api_container(rt, &previous.container_name())
            .context("回收上次恢复的工作容器失败")?;
        if let Err(e) = previous.finish(rt, root) {
            if pending.try_exists()? {
                return Err(e).with_context(|| {
                    format!("接续恢复 {} 失败，保留 {}", previous.id, pending.display())
                });
            }
            eprintln!("上次恢复收尾报告：{e:#}");
        }
        if previous.phase == Phase::Accepted && previous.backup == backup {
            println!("已清理上次验收成功的恢复副本。");
            return Ok(());
        }
        eprintln!(
            "已处理上次恢复记录 {}，开始恢复本次指定的备份。",
            previous.id
        );
    }
    let mut checked = verified_backup(&backup)?;
    let ingress = https::prepare_restore(
        rt,
        Path::new("/"),
        root,
        &mut checked,
        !args.explicit_yes && terminal::available(),
    )?;
    let (locations, complete_manifest) = read_manifest(checked.remove("storage-manifest.json"))?;
    let mut archives = BTreeMap::from([(UPLOADS.to_owned(), "images.tar.gz".to_owned())]);
    for l in &locations {
        if let Some(path) = l.external_path() {
            let name = l.archive_name().context("本机存储缺少归档名")?;
            ensure!(
                checked.contains_key(&name) && archives.insert(path.to_owned(), name).is_none(),
                "存储归档缺失或目录重复：{path}"
            );
        }
    }
    ensure!(
        archives.len() - 1
            == checked
                .keys()
                .filter(|n| n.starts_with("storage-") && n.ends_with(".tar.gz"))
                .count(),
        "多盘清单与已校验的存储归档不一致"
    );
    let services = rt.compose(root, &["ps", "--status", "running", "--services"], None)?;
    ensure!(services.lines().any(|s| s == "postgres"), "数据库未运行");
    let mut restore = Restore {
        id: Uuid::new_v4(),
        backup,
        phase: Phase::Preparing,
        targets: Vec::new(),
        key_path: None,
        running: services
            .lines()
            .filter(|s| matches!(*s, "api" | "web"))
            .map(str::to_owned)
            .collect(),
    };
    let dump = checked.get_mut("database.dump").context("备份缺少数据库")?;
    let storage_sql = rt
        .command(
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
        )
        .context("检查数据库归档失败")?;
    dump.rewind()?;
    let mut disks = BTreeMap::new();
    let report = rt
        .compose(root, &["exec", "-T", "postgres", "sh", "-ec", SPACE], None)
        .context("检查候选库磁盘失败")?;
    disk_space(
        &report,
        dump.metadata()?
            .len()
            .checked_mul(2)
            .context("数据库归档过大")?,
        &mut disks,
    )?;
    check_master_key(
        checked.get("master.key"),
        dump_requires_key(&storage_sql)? || locations.iter().any(|l| l.has_credentials),
    )?;
    let key = checked
        .get_mut("master.key")
        .map(|file| -> Result<_> {
            let mut bytes = [0; 32];
            file.read_exact(&mut bytes)?;
            file.rewind()?;
            Ok(bytes)
        })
        .transpose()?;
    let (path, fixed_key) = master_key_source(&compose)?;
    let mounts = compose["services"]["api"]["volumes"]
        .as_array()
        .context("API 缺少存储挂载")?;
    let writable_key = if let Some(fixed) = fixed_key {
        ensure!(
            key.is_none_or(|k| k == fixed),
            "部署环境主密钥与备份不匹配，请先修正部署配置"
        );
        false
    } else {
        restore.key_path = Some(path.to_str().context("主密钥路径不是 UTF-8")?.to_owned());
        mount_at(mounts, &path).map_or(
            compose["services"]["api"]["read_only"] != true,
            |(mount, m)| mount != path && m["read_only"] != true,
        )
    };
    let checksum = key
        .as_ref()
        .map(|k| hex::encode(Sha256::digest(k)))
        .unwrap_or_default();
    restore.key(rt, root, "check", &checksum, writable_key, None)?;
    let mut identities = BTreeSet::new();
    for (path, name) in archives {
        let p = Path::new(&path);
        ensure!(
            p.is_absolute()
                && p.parent().is_some()
                && !p.components().any(|c| c == Component::ParentDir)
                && restore
                    .targets
                    .iter()
                    .all(|other| !p.starts_with(&other.path)
                        && !Path::new(&other.path).starts_with(p)),
            "恢复目录无效或重叠：{path}"
        );
        ensure!(
            !mounts
                .iter()
                .filter_map(|m| m["target"].as_str())
                .map(Path::new)
                .any(|m| m != p && m.starts_with(p)),
            "恢复目录含嵌套挂载：{path}"
        );
        ensure!(
            mount_at(mounts, p).is_some_and(|(_, m)| matches!(
                m["type"].as_str(),
                Some("bind" | "volume")
            ) && m["read_only"] != true),
            "恢复目录缺少可写挂载：{path}"
        );
        let file = checked.get_mut(&name).context("备份缺少原图归档")?;
        let bytes = archive_bytes(file, name == "images.tar.gz")
            .with_context(|| format!("校验原图归档 {name} 失败"))?;
        let report = run_api(
            rt,
            root,
            "sh",
            &[
                "-ec",
                SPACE,
                "sh",
                &path,
                if path == UPLOADS {
                    "default"
                } else {
                    "external"
                },
            ],
            None,
            None,
            120,
        )
        .with_context(|| format!("检查恢复目录 {path} 失败"))?;
        let (identity, missing) = disk_space(&report, bytes, &mut disks)?;
        ensure!(
            missing || identities.insert(identity.clone()),
            "恢复目录指向同一物理挂载：{path}"
        );
        restore.targets.push(Target {
            path,
            archive: name,
            identity,
            missing,
        });
    }
    restore.save(root, Phase::Preparing)?;
    let result = (|| -> Result<()> {
        rt.compose(root, &["stop", "api", "web"], None)
            .context("暂停应用失败")?;
        for target in &restore.targets {
            restore.directory(rt, root, target, "stage", checked.remove(&target.archive))?;
        }
        let database = format!("piccove_restore_{}", restore.id.simple());
        postgres_database(
            rt,
            root,
            "postgres",
            &format!("CREATE DATABASE {database} OWNER piccove TEMPLATE template0;"),
        )
        .context("创建空白候选库失败")?;
        rt.command(
            &mut compose_command(
                root,
                &[
                    "exec",
                    "-T",
                    "postgres",
                    "pg_restore",
                    "--exit-on-error",
                    "--no-owner",
                    "--no-privileges",
                    "-U",
                    "piccove",
                    "-d",
                    &database,
                ],
            ),
            checked.remove("database.dump"),
            None,
            3600,
        )
        .context("将归档恢复到空白候选库失败")?;
        verify_candidate(
            rt,
            root,
            &database,
            &locations,
            complete_manifest,
            key.as_ref(),
        )?;
        restore.save(root, Phase::Switching)?;
        for target in &restore.targets {
            restore.directory(rt, root, target, "switch", None)?;
        }
        restore.key(
            rt,
            root,
            "switch",
            &checksum,
            writable_key,
            checked.remove("master.key"),
        )?;
        restore.swap(rt, root, false)?;
        let mut start = START.to_vec();
        start.extend(["api", "web"]);
        rt.compose(root, &start, None)
            .context("启动恢复后的应用失败")?;
        health(rt, root).context("恢复后的业务验收失败")?;
        restore
            .save(root, Phase::Accepted)
            .context("持久化恢复验收记录失败")
    })();
    let cleanup = Runtime {
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    if let Err(error) = result {
        if restore.phase == Phase::Accepted {
            return Err(error).context("业务验收通过，验收记录已替换但目录同步失败，已保留旧副本，请修复后再次运行 restore");
        }
        if let Err(e) = restore.finish(&cleanup, root) {
            if pending.try_exists()? {
                return Err(e).with_context(|| {
                    format!(
                        "{error:#}；自动回滚未完成，保留 {}，修复后再次运行 restore",
                        pending.display()
                    )
                });
            }
            return Err(e).with_context(|| format!("{error:#}；原数据已还原，可再次运行 restore"));
        }
        bail!("{error:#}；恢复 {} 已回滚至原状态", restore.id);
    }
    restore.finish(&cleanup, root).with_context(|| {
        format!(
            "业务验收通过，清理未完成，保留 {}，请再次运行 restore",
            pending.display()
        )
    })?;
    println!("数据库、主密钥与原图恢复完成，业务验收通过。");
    if let Some(ingress) = ingress {
        ingress
            .apply(rt, Path::new("/"), root)
            .context("业务数据已恢复，恢复可选 HTTPS 入口失败")?;
        println!("已恢复受管 HTTPS 入口及实例证书归档。");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Output;

    #[test]
    fn older_manifests_only_listed_external_disks() {
        let id = Uuid::new_v4();
        let read = |rows: Value| {
            let mut file = tempfile::tempfile().unwrap();
            serde_json::to_writer(&file, &rows).unwrap();
            file.rewind().unwrap();
            read_manifest(Some(file))
        };
        let (locations, complete) = read(json!([{"id":id,"path":"/storage/pictures"}])).unwrap();
        assert!(!complete);
        assert_eq!(
            locations[0].archive_name(),
            Some(format!("storage-{id}.tar.gz"))
        );
        assert!(!read_manifest(None).unwrap().1);
        assert!(
            read(
                json!([{"id":id,"path":"/data/uploads","kind":"local","archive":"images.tar.gz"}])
            )
            .unwrap()
            .1
        );
        assert!(read(
            json!([{"id":id,"path":"/data/uploads","kind":"local","archive":"other.tar.gz"}])
        )
        .is_err());
    }

    fn image_archive(source: &Path) -> File {
        let gzip = flate2::write::GzEncoder::new(
            tempfile::tempfile().unwrap(),
            flate2::Compression::fast(),
        );
        let mut tar = tar::Builder::new(gzip);
        tar.append_dir_all("uploads", source).unwrap();
        let mut file = tar.into_inner().unwrap().finish().unwrap();
        file.rewind().unwrap();
        file
    }

    fn directory_step(dir: &Path, action: &str, identity: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-ec", DIRECTORY, "sh"])
            .arg(dir)
            .args(["fixture", action, "existing", "images.tar.gz"])
            .arg(dir)
            .arg(identity);
        cmd
    }

    #[test]
    fn stage_switch_and_rollback_preserve_mount_inode_dotfiles_and_old_bytes() {
        let volume = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let p = volume.path();
        let metadata = p.metadata().unwrap();
        let ino = metadata.ino();
        let identity = format!("{}:{ino}", metadata.dev());
        fs::write(p.join("picture"), b"old").unwrap();
        fs::write(p.join(".hidden"), b"original").unwrap();
        fs::write(p.join(".piccove-restore-unrelated"), b"keep").unwrap();
        fs::write(source.path().join("picture"), b"new").unwrap();
        fs::create_dir(source.path().join(".nested")).unwrap();
        fs::write(source.path().join(".nested/object"), b"image").unwrap();
        let mut archive = image_archive(source.path());
        assert_eq!(archive_bytes(&mut archive, true).unwrap(), 8);
        let step = |action: &str, input: Option<File>| {
            let out = directory_step(p, action, &identity)
                .stdin(input.map_or_else(Stdio::null, Stdio::from))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        assert!(!directory_step(p, "switch", &identity)
            .output()
            .unwrap()
            .status
            .success());
        assert_eq!(fs::read(p.join("picture")).unwrap(), b"old");
        step("stage", Some(archive));
        assert!(!directory_step(p, "switch", "0:0")
            .output()
            .unwrap()
            .status
            .success());
        assert_eq!(fs::read(p.join("picture")).unwrap(), b"old");
        step("switch", None);
        assert_eq!(fs::read(p.join(".nested/object")).unwrap(), b"image");
        assert_eq!(fs::read(p.join("picture")).unwrap(), b"new");
        assert_eq!(
            fs::read(p.join(".piccove-restore-old-fixture/.hidden")).unwrap(),
            b"original"
        );
        step("rollback", None);
        step("rollback", None);
        step("clean", None);
        assert_eq!(fs::read(p.join("picture")).unwrap(), b"old");
        assert_eq!(fs::read(p.join(".hidden")).unwrap(), b"original");
        assert_eq!(
            fs::read(p.join(".piccove-restore-unrelated")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read_dir(p).unwrap().count(), 3);
        assert_eq!(p.metadata().unwrap().ino(), ino);
    }

    #[test]
    fn interrupted_moves_in_either_phase_can_roll_back_twice() {
        for installing in [false, true] {
            let volume = tempfile::tempdir().unwrap();
            let root = volume.path();
            let metadata = root.metadata().unwrap();
            let identity = format!("{}:{}", metadata.dev(), metadata.ino());
            let old = root.join(".piccove-restore-old-fixture");
            let incoming = root.join(".piccove-restore-incoming-fixture");
            fs::create_dir(&old).unwrap();
            fs::create_dir(&incoming).unwrap();
            fs::write(old.join("a"), "old a").unwrap();
            if installing {
                fs::write(old.join("b"), "old b").unwrap();
                fs::write(root.join("a"), "new a").unwrap();
                fs::create_dir(root.join(".piccove-restore-installing-fixture")).unwrap();
            } else {
                fs::write(root.join("b"), "old b").unwrap();
            }
            fs::write(incoming.join("b"), "new b").unwrap();
            for action in ["rollback", "rollback", "clean"] {
                assert!(directory_step(root, action, &identity)
                    .status()
                    .unwrap()
                    .success());
            }
            assert_eq!(fs::read(root.join("a")).unwrap(), b"old a");
            assert_eq!(fs::read(root.join("b")).unwrap(), b"old b");
        }
    }

    #[test]
    fn master_key_switch_restores_existing_or_absent_file() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("custom.key");
        let checksum = hex::encode(Sha256::digest([7; 32]));
        let step = |action: &str, input: Option<File>| -> Output {
            Command::new("sh")
                .args(["-ec", KEY, "sh"])
                .arg(&key)
                .args(["fixture", action, &checksum, "writable"])
                .stdin(input.map_or_else(Stdio::null, Stdio::from))
                .output()
                .unwrap()
        };
        for existing in [false, true] {
            if existing {
                fs::write(&key, [3u8; 32]).unwrap();
            }
            assert!(!step("switch", Some(tempfile::tempfile().unwrap()))
                .status
                .success());
            assert!(step("rollback", None).status.success());
            if existing {
                assert_eq!(fs::read(&key).unwrap(), [3; 32]);
            } else {
                assert!(!key.exists());
            }
            let mut input = tempfile::tempfile().unwrap();
            input.write_all(&[7; 32]).unwrap();
            input.rewind().unwrap();
            assert!(step("switch", Some(input)).status.success());
            assert_eq!(fs::read(&key).unwrap(), [7; 32]);
            assert_eq!(key.metadata().unwrap().mode() & 0o777, 0o600);
            assert!(step("rollback", None).status.success());
            if existing {
                assert_eq!(fs::read(&key).unwrap(), [3; 32]);
            } else {
                assert!(!key.exists());
            }
        }
    }

    #[test]
    fn shared_filesystem_capacity_is_charged_once_per_archive() {
        let mut disks = BTreeMap::new();
        assert!(disk_space("1:22 70000 existing", 3 << 20, &mut disks).is_ok());
        assert!(
            disk_space("2:33 70000 missing", 3 << 20, &mut disks)
                .unwrap()
                .1
        );
        assert!(disk_space("1:44 70000 existing", 3 << 20, &mut disks).is_err());
    }
}
