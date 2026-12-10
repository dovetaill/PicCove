use super::*;

// A second Compose layer is needed only when the operator already supplied an override.
pub(in crate::ctl) const VOLUME_LAYER: &str = "compose.piccove-volumes.yml";

#[derive(Serialize, Deserialize)]
struct Installation {
    restore: PathBuf,
    version: String,
    data_dir: Option<PathBuf>,
    origin: String,
    port: Option<u16>,
    contact: Option<String>,
    domain: Option<String>,
    external_proxy: bool,
    http01: bool,
    data_restored: bool,
    volumes: Option<VolumePlan>,
}

impl Installation {
    fn save(&self, root: &Path) -> Result<()> {
        atomic_write(&root.join(PENDING), 0o600, |out| {
            Ok(serde_json::to_writer(out, self)?)
        })?;
        Ok(File::open(root)?.sync_all()?)
    }

    fn accepted(&mut self, root: &Path) -> Result<()> {
        self.data_restored = true;
        self.save(root)
    }

    fn write_env(&self, root: &Path, env: &EnvFile) -> Result<()> {
        let port = self.port.map(|p| p.to_string());
        let mut changes = vec![
            (ADMIN_PASSWORD, ""),
            ("PICCOVE_ORIGIN", self.origin.as_str()),
        ];
        if let Some(p) = &port {
            changes.push(("PICCOVE_PORT", p));
        }
        if let Some(contact) = &self.contact {
            changes.push(("CONTACT_URL", contact));
        }
        if self.domain.is_some() && !self.external_proxy {
            changes.push(("PICCOVE_TRUST_PROXY", "true"));
        }
        if let Some(dir) = &self.data_dir {
            changes.push((
                data_dir::ENV,
                dir.to_str().context("图片数据目录不是 UTF-8")?,
            ));
        } else if data_dir::configured(env).is_some() {
            changes.push((data_dir::ENV, ""));
        }
        // File selectors from the old host must never select its old Compose program.
        let layers = format!("compose.yml:compose.override.yml:{VOLUME_LAYER}");
        if self.volumes.as_ref().is_some_and(|v| v.layered) {
            changes.extend([
                ("COMPOSE_FILE", layers.as_str()),
                ("COMPOSE_PATH_SEPARATOR", ":"),
            ]);
        } else if env.get("COMPOSE_FILE").is_some() {
            changes.push(("COMPOSE_FILE", ""));
        }
        let text = env.edited(&changes);
        let path = root.join(".env");
        write_replacement(&path, check_replacement(&path)?.as_ref(), 0o600, |out| {
            Ok(out.write_all(text.as_bytes())?)
        })
    }
}

#[derive(Serialize, Deserialize)]
struct VolumePlan {
    layered: bool,
    // These exact host directories were absent when the operation claimed them.
    bindings: BTreeMap<PathBuf, String>,
}

impl VolumePlan {
    fn collect(
        root: &Path,
        data: Option<&Path>,
        compose: &Value,
        locations: &[StorageLocation],
    ) -> Result<Self> {
        let project = compose["name"].as_str().context("缺少 Compose 项目名")?;
        let base = match data {
            Some(dir) => dir.parent().context("图片数据目录缺少父目录")?.to_owned(),
            None => Path::new("/var/lib/piccove").join(project),
        }
        .join("volumes");
        let mounts = compose["services"]["api"]["volumes"]
            .as_array()
            .context("API 缺少存储挂载")?;
        let mut bindings = BTreeMap::new();
        for location in locations {
            let Some(path) = location.external_path() else {
                continue;
            };
            let p = Path::new(path);
            if let Some((mount, value)) = restore::mount_at(mounts, p) {
                if mount == p || mount != Path::new("/data") {
                    ensure!(value["read_only"] != true, "外置存储挂载为只读：{path}");
                    continue;
                }
            }
            ensure!(
                !mounts
                    .iter()
                    .filter_map(|v| v["target"].as_str())
                    .any(|m| Path::new(m).starts_with(p)),
                "外置存储目录包含其他挂载：{path}"
            );
            let dir = base.join(location.id.to_string());
            ordinary(&dir)?;
            ensure!(
                !dir.try_exists()?,
                "自动映射目标已存在，请通过 compose.override.yml 指明其归属：{}",
                dir.display()
            );
            bindings.insert(dir, path.to_owned());
        }
        let layered = !bindings.is_empty() && root.join("compose.override.yml").try_exists()?;
        ensure!(
            !layered || !root.join(VOLUME_LAYER).try_exists()?,
            "自动映射配置文件已存在：{VOLUME_LAYER}"
        );
        Ok(Self { bindings, layered })
    }

    fn apply(&self, root: &Path, uid: u32, gid: u32) -> Result<()> {
        if self.bindings.is_empty() {
            return Ok(());
        }
        let mut volumes = Vec::new();
        for (source, target) in &self.bindings {
            ordinary(source)?;
            create_program_dirs(source.parent().context("自动映射目录缺少父目录")?)?;
            match fs::DirBuilder::new().mode(0o750).create(source) {
                Ok(()) => data_dir::set_storage_owner(source, uid, gid)?,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let m = fs::metadata(source)?;
                    ensure!(m.is_dir(), "自动映射目标不是目录：{}", source.display());
                    if (m.uid(), m.gid(), m.mode() & 0o777) != (uid, gid, 0o750) {
                        ensure!(
                            source.read_dir()?.next().transpose()?.is_none()
                                && data_dir::mountpoints(source)?.is_empty(),
                            "自动映射目录归属已变化：{}",
                            source.display()
                        );
                        data_dir::set_storage_owner(source, uid, gid)?;
                    }
                }
                Err(e) => return Err(e.into()),
            }
            // Compose interpolates even quoted values. Keep '$' in paths literal.
            volumes.push(json!({"type":"bind","source":source.to_str().context("挂载源不是 UTF-8")?.replace('$',"$$"),
                "target":target.replace('$',"$$"),"bind":{"create_host_path":false}}));
        }
        let contents = serde_json::to_vec_pretty(&json!({"services":{"api":{"volumes":volumes}}}))?;
        let path = root.join(if self.layered {
            VOLUME_LAYER
        } else {
            "compose.override.yml"
        });
        if check_replacement(&path)?.is_some() {
            ensure!(
                fs::read(&path)? == contents,
                "挂载配置已被修改，请核对 {}",
                path.display()
            );
        } else {
            write_replacement(&path, None, 0o600, |out| Ok(out.write_all(&contents)?))?;
        }
        Ok(())
    }
}

pub(super) fn install(rt: &Runtime, args: &Args, source: &Path, initial: State) -> Result<()> {
    let root = &args.directory;
    let backup = std::path::absolute(source)?;
    let interactive = !args.explicit_yes && terminal::available();
    let manager = service::Service::prepare(root)?;
    command_slot(root, Path::new(COMMAND_LINK))?;
    ensure_docker(rt, args, interactive)?;
    create_program_dirs(root)?;
    let guard = lock(root, "setup --restore")?;
    ensure!(
        state(root, true)? == initial,
        "安装状态已变化，请重新运行 setup --restore"
    );
    let mut input = restore::BackupSource::open(&backup)?;
    let env = input.env()?;
    env.required("DATABASE_PASSWORD")?;
    env.required("COMPOSE_PROJECT_NAME")?;
    let old_origin = env.required("PICCOVE_ORIGIN")?;
    let mut job = if initial == State::Pending {
        let job: Installation = serde_json::from_reader(File::open(root.join(PENDING))?)
            .context("当前安装记录不属于裸机恢复，请使用原安装命令继续")?;
        ensure!(
            job.restore == backup,
            "请使用上次 setup --restore 的备份路径继续"
        );
        if let Some(dir) = &args.data_dir {
            ensure!(
                Some(data_dir::selected(dir, root)?) == job.data_dir,
                "续装必须沿用本次恢复的数据盘"
            );
        }
        job
    } else {
        let data_dir = Site::data_directory(
            rt,
            args,
            None,
            interactive,
            data_dir::configured(&env).as_deref(),
        )?;
        Installation {
            restore: backup.clone(),
            data_dir,
            origin: args.origin.clone().unwrap_or_else(|| old_origin.clone()),
            domain: args.domain.clone(),
            external_proxy: args.external_proxy,
            http01: args.http01,
            port: args.port,
            contact: args.contact.clone(),
            version: String::new(),
            volumes: None,
            data_restored: false,
        }
    };
    origin(&job.origin)?;
    if let Some(address) = &job.contact {
        contact(address)?;
    }
    if initial != State::Pending {
        let listen = match job.port {
            Some(p) => p,
            None => port(&env.get("PICCOVE_PORT").unwrap_or_else(|| "8080".into()))?,
        };
        free_port(listen)?;
    }
    let mut verified = input.verify(job.data_dir.as_deref())?;
    https::recover(Path::new("/"), root)?;
    let ingress_args = Args {
        directory: root.clone(),
        domain: job.domain.clone(),
        external_proxy: args.external_proxy || job.external_proxy,
        http01: args.http01 || job.http01,
        dns_cloudflare: args.dns_cloudflare.clone(),
        cloudflare_token: args.cloudflare_token.clone(),
        ..Args::default()
    };
    let ingress = https::prepare_restore(
        rt,
        Path::new("/"),
        &ingress_args,
        &job.origin,
        &mut verified.checked,
        interactive,
    )?;
    if root.join(restore::PENDING).try_exists()? {
        rt.compose(
            root,
            &["up", "-d", "--wait", "--wait-timeout", "120", "postgres"],
            None,
        )?;
        restore::recover(rt, root, &backup, || job.accepted(root))?;
    }
    if !job.data_restored {
        with_bundle(args, |bundle, manifest| {
            if !job.version.is_empty() {
                ensure!(
                    version(&manifest.version)? >= version(&job.version)?,
                    "请使用相同或更新的发行包继续裸机恢复"
                );
            }
            job.version.clone_from(&manifest.version);
            job.save(root)?;
            // Recreate the generated layer before enabling it on re-entry.
            if let Some(plan) = &job.volumes {
                plan.apply(root, 10001, 10001)?;
            }
            job.write_env(root, &env)?;
            install_program(root, bundle, manifest, initial == State::Pending)?;
            let mut compose = config(rt, root)?;
            data_dir::verify_effective(&compose, job.data_dir.as_deref())?;
            if let Some(dir) = &job.data_dir {
                data_dir::prepare_data_dir(dir, root, 10001, 10001)?;
            }
            if job.volumes.is_none() {
                job.volumes = Some(VolumePlan::collect(
                    root,
                    job.data_dir.as_deref(),
                    &compose,
                    &verified.locations,
                )?);
                job.save(root)?;
                let plan = job.volumes.as_ref().unwrap();
                if !plan.bindings.is_empty() {
                    plan.apply(root, 10001, 10001)?;
                    if plan.layered {
                        job.write_env(root, &env)?;
                    }
                    compose = owned_compose(rt, root)?;
                }
            }
            build_images(rt, root)?;
            rt.compose(
                root,
                &["up", "-d", "--wait", "--wait-timeout", "120", "postgres"],
                None,
            )?;
            restore::execute_verified(rt, args, &guard, &backup, verified, compose, || {
                job.accepted(root)
            })
        })?;
    }
    manager
        .handoff(rt, root)
        .context("业务数据已恢复，管理服务注册失败，可用原命令继续")?;
    link_command(root, Path::new(COMMAND_LINK))?;
    if origin(&old_origin)?.host() != origin(&job.origin)?.host() {
        println!("域名已更改，请在新域名重新绑定 Passkey。旧域名的凭据可用 piccovectl user reset-auth <用户名> --passkeys 清理。");
    }
    if let Some(ingress) = ingress {
        ingress.apply(rt, Path::new("/"), root).context(
            "业务数据已恢复，HTTPS 尚未就绪；可用原命令重试或运行 piccovectl https 配置入口",
        )?;
    }
    fs::remove_file(root.join(PENDING))?;
    File::open(root)?.sync_all()?;
    println!("整站安装与恢复完成，站点 Origin 为 {}。", job.origin);
    Ok(())
}
