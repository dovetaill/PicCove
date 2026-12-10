use super::*;

pub(in crate::ctl) const CERT_ARCHIVE: &str = "piccove-certificates.tar.gz";
#[cfg(test)]
mod tests;

fn versions(directory: &Path) -> Result<Vec<String>> {
    ordinary(directory)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("证书版本名不是 UTF-8"))?;
        ensure!(
            entry.file_type()?.is_dir() && acme::generation_name(&name),
            "证书归档含意外条目：{name}"
        );
        names.push(name);
    }
    names.sort();
    Ok(names)
}

pub(in crate::ctl) fn backup(sys_root: &Path, instance: &Path, dest: &Path) -> Result<()> {
    let Some(bytes) = secret_before(&instance.join(METADATA))? else {
        return Ok(());
    };
    let site = metadata(instance)?;
    write_bytes(&dest.join(METADATA), 0o600, &bytes)?;
    let Some(site) = site else { return Ok(()) };
    let root = acme::root(sys_root);
    let _lock = acme::lock(&root)?;
    let current =
        acme::live_target(&root, &site.cert_name)?.context("受管证书缺失，无法备份活动版本")?;
    let current = current.file_name().unwrap().as_encoded_bytes();
    let directory = root.join("archive").join(&site.cert_name);
    atomic_write(&dest.join(CERT_ARCHIVE), 0o600, |out| {
        let gzip = flate2::write::GzEncoder::new(out, flate2::Compression::default());
        let mut tar = tar::Builder::new(gzip);
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o600);
        header.set_size(current.len() as u64);
        tar.append_data(&mut header, "CURRENT", current)?;
        for name in versions(&directory)? {
            let dir = directory.join(&name);
            acme::inspect_generation(&dir, &site.domain)?;
            for file in acme::PEM_FILES {
                tar.append_file(
                    Path::new(&name).join(file),
                    &mut acme::private_file(&dir.join(file))?,
                )?;
            }
        }
        tar.into_inner()?.finish()?;
        Ok(())
    })
}

pub(in crate::ctl) struct Import {
    dir: tempfile::TempDir,
    active: String,
    request: Request,
}

fn unpack(archive: &mut File, domain: &str) -> Result<(tempfile::TempDir, String)> {
    let dir = tempfile::Builder::new()
        .prefix("piccove-cert-restore-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(temp_root())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut current = None;
    for item in tar.entries()? {
        let mut item = item?;
        let path = item.path()?.into_owned();
        ensure!(
            item.header().entry_type().is_file(),
            "证书备份含链接或特殊文件"
        );
        if path == Path::new("CURRENT") {
            ensure!(current.is_none(), "活动证书版本重复");
            let mut name = String::new();
            item.read_to_string(&mut name)?;
            ensure!(acme::generation_name(&name), "活动证书版本无效");
            current = Some(name);
        } else {
            let parts: Vec<_> = path.components().collect();
            let [Component::Normal(generation), Component::Normal(pem)] = parts.as_slice() else {
                bail!("证书备份路径越界")
            };
            ensure!(
                generation.to_str().is_some_and(acme::generation_name)
                    && pem.to_str().is_some_and(|s| acme::PEM_FILES.contains(&s)),
                "证书备份路径无效：{}",
                path.display()
            );
            acme::private_dir(&dir.path().join(generation))?;
            let mut out = File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dir.path().join(path))?;
            io::copy(&mut item, &mut out)?;
        }
    }
    let current = current.context("备份缺少活动证书版本")?;
    let names = versions(dir.path())?;
    ensure!(names.contains(&current), "备份缺少活动证书文件");
    for n in names {
        acme::inspect_generation(&dir.path().join(n), domain)?;
    }
    Ok((dir, current))
}

pub(in crate::ctl) fn prepare_restore(
    rt: &Runtime,
    sys_root: &Path,
    instance: &Path,
    checked: &mut BTreeMap<String, File>,
    interactive: bool,
) -> Result<Option<Import>> {
    let Some(file) = checked.remove(METADATA) else {
        ensure!(
            !checked.contains_key(CERT_ARCHIVE),
            "证书归档缺少入口元数据"
        );
        return Ok(None);
    };
    let Ingress::ManagedHttps(site) = serde_json::from_reader(file)? else {
        return Ok(None);
    };
    let domain = acme::domain(&site.domain)?;
    let mut archive = checked
        .remove(CERT_ARCHIVE)
        .context("受管入口备份缺少证书归档")?;
    let origin = EnvFile::read(instance)?.required("PICCOVE_ORIGIN")?;
    println!("备份包含 {domain} 的受管入口和证书归档。当前 Origin 为 {origin}。");
    if origin != format!("https://{domain}") || !interactive {
        println!("本次仅恢复业务数据。证书文件保存在备份的 {CERT_ARCHIVE} 中，当前机器继续使用自己的入口配置。");
        return Ok(None);
    }
    if !matches!(
        terminal::prompt_line(
            "同时恢复此域名的证书归档并启用受管 HTTPS？[y/N]",
            "n",
            &rt.cancelled
        )?
        .trim(),
        "y" | "Y"
    ) {
        return Ok(None);
    }
    let (dns, token) = if site.challenge == Challenge::DnsCloudflare {
        let expected = host_path(sys_root, &credentials(&cert_name(instance, &domain)))?;
        if expected.try_exists()? {
            cloudflare::token(std::str::from_utf8(&acme::read_secret(&expected)?)?)?;
            (Some(expected), None)
        } else {
            let value = loop {
                let raw = terminal::prompt_line(
                    "请输入 Cloudflare API Token（明文回显便于核对，也可填凭据文件路径）",
                    "",
                    &rt.cancelled,
                )?;
                match cloudflare::parse_input(&raw) {
                    Ok(t) => break t,
                    Err(e) => eprintln!("{e}"),
                }
            };
            (None, Some(value))
        }
    } else {
        (None, None)
    };
    let (dir, active) = unpack(&mut archive, &domain)?;
    Ok(Some(Import {
        dir,
        active,
        request: Request { domain, dns, token },
    }))
}

impl Import {
    pub(in crate::ctl) fn apply(
        self,
        rt: &Runtime,
        sys_root: &Path,
        instance: &Path,
    ) -> Result<()> {
        verify_root_owned_tree(instance, true)?;
        let root = acme::root(sys_root);
        let _lock = acme::lock(&root)?;
        let old = metadata(instance)?;
        let env = EnvFile::read(instance)?;
        let port = setup::port(&env.get("PICCOVE_PORT").unwrap_or_else(|| "8080".into()))?;
        let target = root
            .join("archive")
            .join(cert_name(instance, &self.request.domain));
        let active = self.dir.path().join(&self.active);
        let restored = matches!(
            acme::inspect_generation(&active, &self.request.domain)?,
            CertState::Valid { .. }
        )
        .then_some(active.as_path());
        let names = versions(self.dir.path())?;
        for name in &names {
            let dir = target.join(name);
            ordinary(&dir)?;
            if dir.try_exists()? {
                for file in acme::PEM_FILES {
                    ensure!(
                        acme::read_secret(&dir.join(file))?
                            == acme::read_secret(&self.dir.path().join(name).join(file))?,
                        "本机已有不同的证书归档 {name}"
                    );
                }
            }
        }
        transition(
            &Host,
            rt,
            sys_root,
            instance,
            old.as_ref(),
            Some(&self.request),
            Operation::Configure {
                port,
                restored,
                env: Some(&env),
            },
            || {
                if env.get("PICCOVE_TRUST_PROXY").as_deref() != Some("true") {
                    env.update(instance, &[("PICCOVE_TRUST_PROXY", "true")])?;
                    operations::apply_config(rt, instance, &owned_compose(rt, instance)?)?;
                }
                Ok(())
            },
        )?;
        // Immutable generations can be imported idempotently. The live link is only changed by transition.
        for name in names {
            let dest = target.join(&name);
            if dest.try_exists()? {
                continue;
            }
            let source = self.dir.path().join(name);
            let stage = acme::stage(
                &root,
                &cert_name(instance, &self.request.domain),
                &acme::read_secret(&source.join("fullchain.pem"))?,
                &acme::read_secret(&source.join("privkey.pem"))?,
            )?;
            fs::rename(stage.path(), dest)?;
        }
        Ok(())
    }
}

pub(in crate::ctl) fn purge(sys_root: &Path, instance: &Path) -> Result<()> {
    let root = acme::root(sys_root);
    ordinary(&root)?;
    if !root.try_exists()? {
        return Ok(());
    }
    let prefix = format!("piccove{}-", suffix(instance));
    let ours = |name: &str| {
        name.strip_prefix(&prefix)
            .is_some_and(|s| s.len() == 24 && s.bytes().all(|c| c.is_ascii_hexdigit()))
    };
    let mut names = BTreeSet::new();
    for base in ["live", "archive", ""] {
        let directory = root.join(base);
        ordinary(&directory)?;
        if !directory.try_exists()? {
            continue;
        }
        for entry in fs::read_dir(directory)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            let name = if base.is_empty() {
                name.strip_prefix("cloudflare-")
                    .and_then(|s| s.strip_suffix(".ini"))
            } else {
                Some(name.as_ref())
            };
            if let Some(name) = name.filter(|n| ours(n)) {
                names.insert(name.to_owned());
            }
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    let _lock = acme::lock(&root)?;
    for name in names {
        let archive = root.join("archive").join(&name);
        let link = root.join("live").join(&name);
        // A previous purge can have removed the link before removing the archive.
        match fs::symlink_metadata(&link) {
            Ok(_) => {
                acme::live_target(&root, &name)?;
                fs::remove_file(link)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        ordinary(&archive)?;
        if archive.try_exists()? {
            fs::remove_dir_all(&archive)?;
        }
        let credential = host_path(sys_root, &credentials(&name))?;
        ordinary(&credential)?;
        if credential.try_exists()? {
            fs::remove_file(credential)?;
        }
    }
    Ok(())
}
