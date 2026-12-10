use super::*;
use futures_util::{stream::FuturesUnordered, StreamExt};
use reqwest::{header, Client, StatusCode};
use std::cell::Cell;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

const GIB: u64 = 1 << 30;

#[derive(Default)]
pub(super) struct Options {
    pub source: Option<PathBuf>,
    pub user: String,
    album: Option<String>,
    prefix: Option<String>,
    public: bool,
    quota_gb: Option<u64>,
    jobs: Option<usize>,
    report: Option<PathBuf>,
}

impl Options {
    pub(super) fn argument(
        &mut self,
        flag: &str,
        words: &mut impl Iterator<Item = String>,
    ) -> Result<()> {
        let mut value = || {
            words
                .next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .with_context(|| format!("{flag} 缺少参数"))
        };
        match flag {
            "--user" => self.user = value()?,
            "--album" => self.album = Some(value()?),
            "--prefix" => {
                self.prefix =
                    Some(account::normalize_legacy_prefix(&value()?).map_err(anyhow::Error::msg)?)
            }
            "--public" => self.public = true,
            "--quota-gb" => {
                let gb = value()?.parse().context("--quota-gb 需要正整数")?;
                ensure!(
                    gb > 0 && gb <= i64::MAX as u64 / GIB,
                    "--quota-gb 超出有效范围"
                );
                self.quota_gb = Some(gb);
            }
            "--jobs" => {
                let jobs = value()?.parse().context("--jobs 需要 1–4 的整数")?;
                ensure!((1..=4).contains(&jobs), "--jobs 需要 1–4 的整数");
                self.jobs = Some(jobs);
            }
            "--report" => self.report = Some(std::path::absolute(value()?)?),
            dir if !dir.is_empty() && !dir.starts_with('-') && self.source.is_none() => {
                self.source = Some(std::path::absolute(dir)?);
            }
            _ => bail!("不支持的导入参数：{flag}"),
        }
        Ok(())
    }
}

#[derive(Debug)]
struct SourceFile {
    relative: String,
    legacy_key: Option<String>,
    size_bytes: u64,
}

fn fd_path(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

fn open_dir(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)
}

fn scan(root: &File, prefix: Option<&str>) -> Result<Vec<SourceFile>> {
    fn walk(
        dir: &File,
        parent: &Path,
        depth: usize,
        prefix: Option<&str>,
        files: &mut Vec<SourceFile>,
    ) -> Result<()> {
        for entry in fs::read_dir(fd_path(dir))? {
            use std::os::unix::ffi::OsStrExt;
            let entry = entry?;
            let name = entry.file_name();
            if name.as_bytes().starts_with(b".") {
                continue;
            }
            let kind = entry.file_type()?;
            let relative = parent.join(&name);
            if kind.is_dir() {
                ensure!(depth < 32, "目录超过 32 层：{}", relative.display());
                walk(
                    &open_dir(&entry.path())?,
                    &relative,
                    depth + 1,
                    prefix,
                    files,
                )?;
            } else if kind.is_file()
                && relative
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| {
                        ["jpg", "jpeg", "png", "gif", "webp"]
                            .iter()
                            .any(|x| ext.eq_ignore_ascii_case(x))
                    })
            {
                let relative = relative
                    .into_os_string()
                    .into_string()
                    .map_err(|s| anyhow::anyhow!("图片路径不是 UTF-8：{s:?}"))?;
                let key = prefix.map(|p| format!("{p}/{relative}"));
                if let Some(key) = &key {
                    account::validate_legacy_key(key)
                        .map_err(|msg| anyhow::anyhow!("{relative}：{msg}"))?;
                }
                files.push(SourceFile {
                    relative,
                    legacy_key: key,
                    size_bytes: entry.metadata()?.len(),
                });
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(root, Path::new(""), 0, prefix, &mut files)?;
    files.sort_unstable_by(|a, b| a.relative.cmp(&b.relative));
    Ok(files)
}

// Reopen relative to pinned directory descriptors, even if a scanned directory was later replaced.
fn open_source(root: &File, item: &SourceFile) -> Result<File> {
    let path = Path::new(&item.relative);
    let mut dir = root.try_clone()?;
    for part in path.parent().unwrap().components() {
        dir = open_dir(&fd_path(&dir).join(part))?;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(fd_path(&dir).join(path.file_name().unwrap()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == item.size_bytes,
        "源文件已变化，请重新扫描"
    );
    Ok(file)
}

#[derive(Deserialize)]
struct Owner {
    id: Uuid,
    username: String,
    used_bytes: u64,
    quota_bytes: u64,
    disabled: bool,
}

fn owner(rt: &Runtime, root: &Path, name: &str) -> Result<Owner> {
    let name = sql_literal(name)?;
    let result = postgres_stdin(rt, root, &format!("SELECT row_to_json(account) FROM (
        SELECT id,username,quota_bytes,disabled,(SELECT COALESCE(SUM(size_bytes),0)::bigint FROM images
        WHERE user_id=u.id AND (deleted_at IS NULL OR upload_state='uploading')) AS used_bytes
        FROM users u WHERE lower(username)=lower({name})) account"))?;
    ensure!(!result.trim().is_empty(), "找不到目标用户 {name}");
    let owner: Owner = serde_json::from_str(&result)?;
    ensure!(!owner.disabled, "目标用户 {} 已禁用", owner.username);
    Ok(owner)
}

fn find_album(rt: &Runtime, root: &Path, user: Uuid, name: &str) -> Result<Option<Uuid>> {
    let id = Uuid::parse_str(name).ok();
    let uuid_sql = id.map_or_else(|| "NULL::uuid".to_owned(), |id| format!("'{id}'::uuid"));
    let rows = postgres_stdin(rt, root, &format!(
        "SELECT id FROM albums WHERE user_id='{user}' AND (id={uuid_sql} OR name={}) ORDER BY (id={uuid_sql}) DESC,id LIMIT 2",
        sql_literal(name)?
    ))?;
    let mut rows = rows.lines();
    let first = rows.next().map(Uuid::parse_str).transpose()?;
    ensure!(
        first == id || rows.next().is_none(),
        "存在多个同名相册 {name}，请使用相册 UUID"
    );
    Ok(first)
}

fn storage_preflight(rt: &Runtime, root: &Path, album: Option<Uuid>, total: u64) -> Result<u64> {
    let album_storage = album.map_or_else(
        || "NULL::uuid".into(),
        |id| format!("(SELECT default_storage_id FROM albums WHERE id='{id}')"),
    );
    let result = postgres_stdin(rt, root, &format!("SELECT json_build_array(l.kind,l.path,s.max_image_bytes)
        FROM settings s JOIN storage_locations l ON l.id=COALESCE({album_storage},s.default_storage_id) WHERE l.enabled"))?;
    ensure!(!result.trim().is_empty(), "目标写入存储不存在或已停用");
    let (kind, path, max): (String, Option<String>, u64) = serde_json::from_str(&result)?;
    if kind == "local" {
        let path = path.context("本地存储缺少路径")?;
        let stats = rt.compose(
            root,
            &[
                "exec", "-T", "api", "stat", "-f", "-c", "%a %S", "--", &path,
            ],
            None,
        )?;
        let (blocks, size) = stats
            .trim()
            .split_once(' ')
            .context("无法读取容器内存储剩余空间")?;
        let available = blocks
            .parse::<u64>()?
            .checked_mul(size.parse()?)
            .context("存储容量溢出")?;
        ensure!(available >= total.saturating_add(256 << 20),
            "{path} 可用 {available} 字节，导入需要 {total} 字节及 256 MiB 余量。请用 piccovectl config --data-dir 切换大容量挂载盘");
    }
    Ok(max)
}

fn quota(rt: &Runtime, args: &Args, owner: &Owner, total: u64) -> Result<()> {
    let needed = owner
        .used_bytes
        .checked_add(total)
        .context("导入总容量溢出")?;
    let min_gb = needed.div_ceil(GIB);
    let gb = if let Some(gb) = args.import.quota_gb {
        ensure!(gb >= min_gb, "指定配额不足，至少需要 --quota-gb {min_gb}");
        gb
    } else if needed <= owner.quota_bytes {
        return Ok(());
    } else {
        let detail = format!(
            "剩余配额 {} 字节，待导入 {total} 字节，还差 {} 字节。",
            owner.quota_bytes.saturating_sub(owner.used_bytes),
            needed - owner.quota_bytes
        );
        ensure!(
            !args.explicit_yes && terminal::available(),
            "{detail}请指定 --quota-gb {min_gb}"
        );
        let reply = terminal::prompt_line(
            &format!("{detail}将配额扩至 {min_gb} GiB？[y/N]"),
            "N",
            &rt.cancelled,
        )?;
        ensure!(
            reply.eq_ignore_ascii_case("y") || reply.eq_ignore_ascii_case("yes"),
            "已取消扩容和导入"
        );
        min_gb
    };
    let result = postgres_stdin(rt, &args.directory, &format!(
        "UPDATE users SET quota_bytes=GREATEST(quota_bytes,{}) WHERE id='{}' AND NOT disabled RETURNING quota_bytes", gb * GIB, owner.id))?;
    println!(
        "{} 配额为 {} 字节",
        owner.username,
        result.trim().parse::<u64>()?
    );
    Ok(())
}

struct Session<'a> {
    root: &'a Path,
    token: String,
    id: Uuid,
    revoke_needed: bool,
}

impl<'a> Session<'a> {
    fn issue(rt: &Runtime, root: &'a Path) -> Result<Self> {
        let session = Self {
            root,
            token: account::random_hex::<32>()?,
            id: Uuid::new_v4(),
            revoke_needed: true,
        };
        // Construct the guard first: cancellation can interrupt psql after the database committed.
        let result = postgres_stdin(
            rt,
            root,
            &format!(
                "INSERT INTO sessions(id,token_hash,user_id,device_name,expires_at)
            SELECT '{}','{}',id,'piccovectl import',NOW()+INTERVAL '6 hours' FROM users
            WHERE is_admin AND NOT disabled ORDER BY created_at,id LIMIT 1 RETURNING id",
                session.id,
                account::token_hash(&session.token)
            ),
        )?;
        ensure!(
            !result.trim().is_empty(),
            "没有可签发导入会话的有效管理员账号"
        );
        Ok(session)
    }

    fn revoke(&mut self) -> Result<()> {
        if self.revoke_needed {
            // The foreground cancellation flag must not cancel session cleanup.
            let cleanup = Runtime {
                cancelled: Arc::new(AtomicBool::new(false)),
            };
            postgres_stdin(
                &cleanup,
                self.root,
                &format!("DELETE FROM sessions WHERE id='{}'", self.id),
            )?;
            self.revoke_needed = false;
        }
        Ok(())
    }
}
impl Drop for Session<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.revoke() {
            eprintln!(
                "吊销导入会话 {} 失败：{e:#}，会话将在签发六小时后到期",
                self.id
            );
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    #[serde(rename(deserialize = "id"))]
    image_id: Uuid,
    #[serde(rename(deserialize = "url"))]
    standard_url: String,
    legacy_url: Option<String>,
}

#[derive(Deserialize)]
struct ImportedImage {
    sha256: String,
    image: Receipt,
}

enum Outcome {
    Imported(ImportedImage),
    Skipped(ImportedImage),
    Conflict(String),
    Failed(String),
    Abort(String),
}

struct Upload<'a> {
    client: Client,
    url: String,
    source: &'a Path,
    root: File,
    user: Uuid,
    album: Option<Uuid>,
    public: bool,
    max_bytes: u64,
}

impl Upload<'_> {
    async fn send(
        &self,
        item: &SourceFile,
        stop: &Cell<bool>,
        execute: &impl AsyncFn(reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response>,
    ) -> Result<Outcome> {
        if item.size_bytes > self.max_bytes {
            return Ok(Outcome::Failed(format!(
                "图片超过站点单文件上限 {} 字节",
                self.max_bytes
            )));
        }
        let mut file = tokio::fs::File::from_std(open_source(&self.root, item)?);
        let name = item.relative.rsplit('/').next().unwrap();
        let mut req = self.client.post(&self.url).query(&[
            ("user_id", self.user.to_string()),
            ("original_name", name.into()),
            ("is_public", self.public.to_string()),
        ]);
        if let Some(album) = self.album {
            req = req.query(&[("album_id", album)]);
        }
        if let Some(key) = &item.legacy_key {
            req = req.query(&[("legacy_key", key)]);
        } else {
            // Match the Web import identity (source directory, relative path, user, SHA-256).
            let mut digest = Sha256::new();
            let mut buf = [0u8; 32768];
            loop {
                let n = file.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                digest.update(&buf[..n]);
            }
            file.rewind().await?;
            let key = account::token_hash(&format!(
                "{}\0{}\0{}\0{:x}",
                self.source.display(),
                item.relative,
                self.user,
                digest.finalize()
            ));
            req = req.query(&[("import_key", key)]);
        }
        let body = reqwest::Body::wrap_stream(ReaderStream::new(file.take(item.size_bytes)));
        let response = match execute(
            req.header(header::CONTENT_LENGTH, item.size_bytes)
                .body(body),
        )
        .await
        {
            Ok(response) => response,
            Err(e) => return Ok(Outcome::Abort(format!("连接中断，入库结果待对账：{e}"))),
        };
        let status = response.status();
        if !matches!(
            status,
            StatusCode::CREATED | StatusCode::OK | StatusCode::BAD_REQUEST | StatusCode::CONFLICT
        ) {
            stop.set(true);
        }
        if matches!(status, StatusCode::CREATED | StatusCode::OK) {
            return Ok(match response.json::<ImportedImage>().await {
                Ok(receipt) if status == StatusCode::CREATED => Outcome::Imported(receipt),
                Ok(receipt) => Outcome::Skipped(receipt),
                Err(e) => Outcome::Abort(format!(
                    "HTTP {status}，结果响应无法读取，入库状态待对账：{e}"
                )),
            });
        }
        let detail = match response.text().await {
            Ok(text) => serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or(text),
            Err(e) => return Ok(Outcome::Abort(format!("HTTP {status}，响应中断：{e}"))),
        };
        let message = format!("HTTP {status}：{detail}");
        Ok(match status {
            StatusCode::BAD_REQUEST => Outcome::Failed(message),
            StatusCode::CONFLICT => Outcome::Conflict(message),
            _ => Outcome::Abort(message),
        })
    }
}

#[derive(Serialize)]
struct SourceRecord {
    source_path: PathBuf,
    legacy_key: Option<String>,
    size_bytes: u64,
}
#[derive(Serialize)]
struct Mapping {
    #[serde(flatten)]
    source: SourceRecord,
    #[serde(flatten)]
    image: Receipt,
    sha256: String,
}
#[derive(Serialize)]
struct Problem {
    #[serde(flatten)]
    source: SourceRecord,
    error: String,
}
#[derive(Default, Serialize)]
struct Report {
    total: usize,
    total_bytes: u64,
    imported: Vec<Mapping>,
    skipped_existing: Vec<Mapping>,
    conflict: Vec<Problem>,
    failed: Vec<Problem>,
    aborted: Vec<Problem>,
    unprocessed: usize,
    abort_reason: Option<String>,
}
impl Report {
    fn record(&mut self, dir: &Path, file: &SourceFile, result: Outcome) {
        let source = SourceRecord {
            source_path: dir.join(&file.relative),
            legacy_key: file.legacy_key.clone(),
            size_bytes: file.size_bytes,
        };
        let mapping = |r: ImportedImage, source| Mapping {
            source,
            image: r.image,
            sha256: r.sha256,
        };
        match result {
            Outcome::Imported(r) => self.imported.push(mapping(r, source)),
            Outcome::Skipped(r) => self.skipped_existing.push(mapping(r, source)),
            Outcome::Failed(error) => self.failed.push(Problem { source, error }),
            Outcome::Conflict(error) => self.conflict.push(Problem { source, error }),
            Outcome::Abort(error) => {
                self.abort_reason.get_or_insert_with(|| error.clone());
                self.aborted.push(Problem { source, error });
            }
        }
    }
}

async fn push_files(
    upload: &Upload<'_>,
    files: &[SourceFile],
    jobs: usize,
    cancel: &AtomicBool,
    report: &mut Report,
    execute: impl AsyncFn(reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response>,
) {
    let stop_dispatch = Cell::new(false);
    let stop = &stop_dispatch;
    let mut queue = FuturesUnordered::new();
    let mut active = BTreeSet::new();
    let mut next = 0;
    let mut last_progress = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    let execute = &execute;
    loop {
        if cancel.load(Ordering::Relaxed) {
            report
                .abort_reason
                .get_or_insert_with(|| "导入已中断".into());
            for i in active {
                report.record(
                    upload.source,
                    &files[i],
                    Outcome::Abort("请求已中断，入库状态待对账".into()),
                );
            }
            break;
        }
        while !stop.get()
            && report.abort_reason.is_none()
            && next < files.len()
            && queue.len() < jobs
        {
            let i = next;
            next += 1;
            active.insert(i);
            queue.push(async move { (i, upload.send(&files[i], stop, execute).await) });
        }
        if queue.is_empty() {
            break;
        }
        tokio::select! {
            Some((i, result)) = queue.next() => {
                active.remove(&i);
                report.record(upload.source, &files[i], result.unwrap_or_else(|e| Outcome::Failed(format!("读取源文件失败：{e:#}"))));
                let done = next - active.len();
                if done % 200 == 0 || last_progress.elapsed() >= Duration::from_secs(1) {
                    println!("已处理 {done}/{}，新增 {}，跳过 {}，冲突 {}，失败 {}", files.len(),report.imported.len(),report.skipped_existing.len(),report.conflict.len(),report.failed.len());
                    last_progress = Instant::now();
                }
            }
            _ = tick.tick() => {}
        }
    }
    report.unprocessed = files.len() - next;
}

pub(super) fn run(rt: &Runtime, args: &Args) -> Result<()> {
    let root = &args.directory;
    let opt = &args.import;
    let source = opt.source.as_deref().context("缺少源目录")?;
    ordinary(source)?;
    let dir = open_dir(source)?;
    let source = fs::read_link(fd_path(&dir))?;
    let files = scan(&dir, opt.prefix.as_deref())?;
    let total = files
        .iter()
        .try_fold(0u64, |sum, f| sum.checked_add(f.size_bytes))
        .context("目录总大小溢出")?;
    println!("扫描到 {} 张图片，共 {total} 字节", files.len());
    let _lock = lock(root, "import")?;
    let config = config(rt, root)?;
    let running = operations::running(rt, root)?;
    for service in ["postgres", "api", "web"] {
        ensure!(running.contains(service), "{service} 未运行");
    }
    let env = EnvFile::read(root)?;
    let url = format!("{}/api/v1/admin/import-image", local_web_origin(&config)?);
    let report_path = opt.report.clone().unwrap_or_else(|| {
        let data = env
            .get(data_dir::ENV)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        data.as_deref()
            .and_then(Path::parent)
            .unwrap_or(root)
            .join(format!(
                "import-report-{}.json",
                chrono::Utc::now().format("%Y%m%dT%H%M%S%.6fZ")
            ))
    });
    let previous = check_replacement(&report_path)?;
    let user = owner(rt, root, &opt.user)?;
    let mut album = opt
        .album
        .as_deref()
        .map(|s| find_album(rt, root, user.id, s))
        .transpose()?
        .flatten();
    let max = storage_preflight(rt, root, album, total)?;
    quota(rt, args, &user, total)?;
    if let Some(name) = opt.album.as_deref().filter(|_| album.is_none()) {
        let result = postgres_stdin(rt, root, &format!("INSERT INTO albums(id,user_id,name) VALUES(gen_random_uuid(),'{}',{}) RETURNING id", user.id, sql_literal(name)?))?;
        let id = Uuid::parse_str(result.trim())?;
        println!("已创建相册 {name}（{id}）");
        album = Some(id);
    }
    let mut session = Session::issue(rt, root)?;
    let mut headers = header::HeaderMap::new();
    headers.insert(header::ORIGIN, env.required("PICCOVE_ORIGIN")?.parse()?);
    let mut cookie: header::HeaderValue = format!("piccove_session={}", session.token).parse()?;
    cookie.set_sensitive(true);
    headers.insert(header::COOKIE, cookie);
    let upload = Upload {
        client: Client::builder()
            .no_proxy()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(300))
            .build()?,
        url,
        source: &source,
        root: dir,
        user: user.id,
        album,
        public: opt.public,
        max_bytes: max,
    };
    let mut report = Report {
        total: files.len(),
        total_bytes: total,
        ..Report::default()
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(push_files(
            &upload,
            &files,
            opt.jobs.unwrap_or(2),
            &rt.cancelled,
            &mut report,
            reqwest::RequestBuilder::send,
        ));
    let revoked = session.revoke();
    write_replacement(&report_path, previous.as_ref(), 0o600, |f| {
        let mut out = io::BufWriter::new(f);
        serde_json::to_writer_pretty(&mut out, &report)?;
        Ok(out.flush()?)
    })?;
    println!(
        "总计 {} / 新增入库 {} / 已存在跳过 {} / 冲突 {} / 损坏失败 {} / 中止请求 {} / 未派发 {}",
        report.total,
        report.imported.len(),
        report.skipped_existing.len(),
        report.conflict.len(),
        report.failed.len(),
        report.aborted.len(),
        report.unprocessed
    );
    println!("对账报告 {}", report_path.display());
    for p in report
        .failed
        .iter()
        .chain(&report.conflict)
        .chain(&report.aborted)
        .take(20)
    {
        eprintln!(
            "{}（{} 字节） {}",
            p.source.source_path.display(),
            p.source.size_bytes,
            p.error
        );
    }
    revoked.context("吊销短时导入会话失败")?;
    if let Some(reason) = report.abort_reason {
        bail!("导入中止：{reason}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_import_revokes_its_own_session_and_checks_quota_before_writing() -> Result<()> {
        const FIXTURE: &str = "PICCOVE_TEST_IMPORT_SESSION";
        let Some(path) = std::env::var_os(FIXTURE) else {
            let temp = tempfile::tempdir()?;
            let docker = temp.path().join("docker");
            fs::write(
                &docker,
                "#!/bin/sh\ncat >> \"$PICCOVE_TEST_IMPORT_SESSION/sql\"\necho 1\n",
            )?;
            fs::set_permissions(&docker, fs::Permissions::from_mode(0o700))?;
            let output = Command::new(std::env::current_exe()?)
                .args(["--exact", "ctl::import::tests::cancelled_import_revokes_its_own_session_and_checks_quota_before_writing", "--nocapture"])
                .env(FIXTURE, temp.path()).env("TMPDIR", temp.path())
                .env("PATH", format!("{}:/usr/bin:/bin",temp.path().display())).output()?;
            ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return Ok(());
        };
        let root = Path::new(&path);
        let rt = Runtime::new()?;
        let user = Owner {
            id: Uuid::new_v4(),
            username: "reader".into(),
            quota_bytes: GIB,
            used_bytes: 300,
            disabled: false,
        };
        let mut args = Args {
            directory: root.to_owned(),
            explicit_yes: true,
            ..Default::default()
        };
        assert!(quota(&rt, &args, &user, GIB)
            .unwrap_err()
            .to_string()
            .contains("--quota-gb 2"));
        args.import.quota_gb = Some(1);
        assert!(quota(&rt, &args, &user, GIB).is_err());
        assert!(!root.join("sql").exists());
        args.import.quota_gb = Some(2);
        quota(&rt, &args, &user, GIB)?;
        let session = Session::issue(&rt, root)?;
        let id = session.id;
        let raw = session.token.clone();
        unsafe {
            libc::raise(libc::SIGINT);
        }
        assert!(rt.cancelled.load(Ordering::Relaxed));
        drop(session);
        let sql = fs::read_to_string(root.join("sql"))?;
        assert!(sql.contains("GREATEST(quota_bytes,2147483648)") && sql.contains("6 hours"));
        assert!(sql.contains(&account::token_hash(&raw)) && !sql.contains(&raw));
        assert!(sql.contains(&format!("DELETE FROM sessions WHERE id='{id}'")));
        Ok(())
    }

    #[test]
    fn import_args_and_scan_use_only_regular_visible_sources() -> Result<()> {
        let parse = |s: &str| Args::parse(s.split_whitespace().map(str::to_owned));
        let args = parse("import source --user reader --prefix /thumb/2025/ --public --jobs 4 --quota-gb 20 --yes")?;
        assert_eq!(args.import.prefix.as_deref(), Some("thumb/2025"));
        assert!(args.import.public && args.explicit_yes);
        for s in [
            "import source",
            "import --user reader",
            "import source --user reader --quota-gb 0",
            "import source --user reader --jobs 5",
            "import source --user reader --jobs 0",
            "import source --user reader --prefix APP",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
        let temp = tempfile::tempdir()?;
        let root = open_dir(temp.path())?;
        for d in ["sub", ".hidden"] {
            fs::create_dir(temp.path().join(d))?;
        }
        for f in [
            "sub/a.JPG",
            "z.gif",
            ".hidden/b.png",
            ".hidden.png",
            "z.txt",
        ] {
            fs::write(temp.path().join(f), b"file")?;
        }
        symlink(temp.path().join("sub"), temp.path().join("link"))?;
        symlink(temp.path().join("z.gif"), temp.path().join("link.jpg"))?;
        let files = scan(&root, Some("thumb"))?;
        assert_eq!(
            files
                .iter()
                .map(|f| f.relative.as_str())
                .collect::<Vec<_>>(),
            ["sub/a.JPG", "z.gif"]
        );
        assert_eq!(files[0].legacy_key.as_deref(), Some("thumb/sub/a.JPG"));
        fs::rename(temp.path().join("sub"), temp.path().join("moved"))?;
        symlink(temp.path().join("moved"), temp.path().join("sub"))?;
        assert!(open_source(&root, &files[0]).is_err());
        fs::write(temp.path().join("bad name.png"), [])?;
        assert!(scan(&root, Some("thumb")).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn uploads_bad_file_conflict_skip_and_stop_are_reconcilable() -> Result<()> {
        use axum::{
            body::{Body, Bytes},
            extract::Query,
            handler::Handler,
            routing::{any_service, post},
            Json, Router,
        };
        let temp = tempfile::tempdir()?;
        let id = Uuid::new_v4();
        let app = Router::new().route("/api/v1/admin/import-image", post(move |Query(q): Query<BTreeMap<String,String>>, body: Bytes| async move {
            let name = &q["original_name"];
            assert_eq!(body.as_ref(), name.as_bytes());
            assert_eq!(q["user_id"], id.to_string());
            assert_eq!(q["legacy_key"], format!("thumb/{name}"));
            match name.as_str() {
                "0.jpg" => (StatusCode::BAD_REQUEST, Json(json!({"error":"JPEG 解码失败"}))),
                "3.jpg" => (StatusCode::CONFLICT, Json(json!({"error":"内容冲突"}))),
                "4.jpg" => (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error":"存储配额不足"}))),
                _ => (if name == "1.jpg" {StatusCode::CREATED} else {StatusCode::OK},
                    Json(json!({"image":{"id":id,"url":"https://test/i/image","legacy_url":format!("https://test/thumb/{name}")},
                        "sha256":account::token_hash(name)}))),
            }
        }));
        let api = any_service(app);
        let execute = async |builder: reqwest::RequestBuilder| {
            let request: axum::http::Request<reqwest::Body> = builder.build()?.try_into()?;
            let response = api.clone().call(request.map(Body::new), ()).await;
            let (parts, body) = response.into_parts();
            let body = axum::body::to_bytes(body, 16384).await.unwrap();
            Ok(axum::http::Response::from_parts(parts, body).into())
        };
        for i in 0..7 {
            let name = format!("{i}.jpg");
            fs::write(temp.path().join(&name), &name)?;
        }
        let root = open_dir(temp.path())?;
        let files = scan(&root, Some("thumb"))?;
        let upload = Upload {
            client: Client::builder().no_proxy().build()?,
            url: "http://localhost/api/v1/admin/import-image".into(),
            source: temp.path(),
            root,
            user: id,
            album: None,
            public: true,
            max_bytes: 200,
        };
        let mut report = Report {
            total: files.len(),
            ..Default::default()
        };
        push_files(
            &upload,
            &files,
            1,
            &AtomicBool::new(false),
            &mut report,
            execute,
        )
        .await;
        assert_eq!(
            (
                report.imported.len(),
                report.skipped_existing.len(),
                report.conflict.len(),
                report.failed.len(),
                report.aborted.len(),
                report.unprocessed
            ),
            (1, 1, 1, 1, 1, 2)
        );
        assert!(report.abort_reason.unwrap().contains("413"));
        assert_eq!(
            report.failed[0].source.source_path,
            temp.path().join("0.jpg")
        );
        assert!(report.failed[0].error.contains("JPEG 解码失败"));
        assert_eq!(report.imported[0].sha256, account::token_hash("1.jpg"));
        Ok(())
    }
}
