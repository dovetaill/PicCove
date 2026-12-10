use super::{current_arch, process, version, Options};
use anyhow::{ensure, Context, Result};
use flate2::{write::GzEncoder, Compression};
use piccove_api::{
    account::Arch,
    package::{digest, Manifest},
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

const PUBLIC_DOCS: &[&str] = &[
    "OPERATIONS.md",
    "BACKUP.md",
    "ANDROID.md",
    "DEPLOY.md",
    "screenshots",
];

pub fn tree(source: &Path, dest: &Path, exclude: &[&str]) -> Result<()> {
    copy_tree(source, dest, exclude, dest)
}

pub(super) fn copy_tree(source: &Path, dest: &Path, exclude: &[&str], work: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if exclude.iter().any(|s| match s.strip_suffix('*') {
            Some(prefix) => name.as_encoded_bytes().starts_with(prefix.as_bytes()),
            None => name == *s,
        }) || entry.path() == work
        {
            continue;
        }
        let target = dest.join(name);
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target, &[], work)?;
        } else {
            ensure!(
                entry.file_type()?.is_file(),
                "需要普通文件 {}",
                entry.path().display()
            );
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn copy_docs(root: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    for name in PUBLIC_DOCS {
        let path = root.join(name);
        if path.is_dir() {
            tree(&path, &dest.join(name), &[])?;
        } else {
            fs::copy(path, dest.join(name))?;
        }
    }
    Ok(())
}

pub fn walk(root: &Path) -> Result<Vec<PathBuf>> {
    fn collect(dir: &Path, result: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                collect(&entry.path(), result)?;
            } else {
                ensure!(
                    entry.file_type()?.is_file(),
                    "需要普通文件 {}",
                    entry.path().display()
                );
                result.push(entry.path());
            }
        }
        Ok(())
    }
    let mut result = Vec::new();
    collect(root, &mut result)?;
    result.sort();
    Ok(result)
}

pub fn write_sums(dir: &Path, names: &[String]) -> Result<()> {
    let mut entries = Vec::new();
    for name in names {
        entries.push((name.clone(), digest(&dir.join(name))?));
    }
    checksum_file(dir, entries)
}

pub fn checksum_file(
    dir: &Path,
    entries: impl IntoIterator<Item = (String, String)>,
) -> Result<()> {
    let mut out = File::create(dir.join("SHA256SUMS"))?;
    for (name, hash) in entries {
        writeln!(out, "{hash}  {name}")?;
    }
    Ok(())
}

pub fn archive(stage: &Path, dest: &Path, stem: &str) -> Result<()> {
    fn add_dir(
        tar: &mut tar::Builder<GzEncoder<File>>,
        base: &Path,
        dir: &Path,
        stem: &str,
    ) -> Result<()> {
        let rel = dir.strip_prefix(base)?;
        let target = if rel.as_os_str().is_empty() {
            PathBuf::from(stem)
        } else {
            Path::new(stem).join(rel)
        };
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_cksum();
        tar.append_data(&mut header, &target, std::io::empty())?;
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                add_dir(tar, base, &path, stem)?;
            } else {
                ensure!(ft.is_file(), "需要普通文件 {}", path.display());
                let rel_file = path.strip_prefix(base)?;
                let rel_str = rel_file.to_str().context("发行包路径不是 UTF-8")?;
                let exec =
                    rel_str.starts_with("bin/") || matches!(rel_str, "install.sh" | "piccove.sh");
                let meta = entry.metadata()?;
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(meta.len());
                header.set_mode(if exec { 0o755 } else { 0o644 });
                header.set_uid(0);
                header.set_gid(0);
                header.set_mtime(0);
                header.set_cksum();
                tar.append_data(
                    &mut header,
                    Path::new(stem).join(rel_file),
                    File::open(&path)?,
                )?;
            }
        }
        Ok(())
    }
    let gz = GzEncoder::new(File::create(dest)?, Compression::fast());
    let mut tar = tar::Builder::new(gz);
    add_dir(&mut tar, stage, stage, stem)?;
    tar.into_inner()?.finish()?;
    Ok(())
}

pub fn package(
    stage: &Path,
    output: &Path,
    arch: Arch,
    manifest: &mut Manifest,
) -> Result<PathBuf> {
    manifest.files.clear();
    for path in walk(stage)? {
        let name = path
            .strip_prefix(stage)?
            .to_str()
            .context("发行包路径不是 UTF-8")?;
        if name != "release.json" {
            manifest.files.insert(name.to_owned(), digest(&path)?);
        }
    }
    fs::write(
        stage.join("release.json"),
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;
    let filename = arch.archive_name(&manifest.version);
    let archive_path = output.join(&filename);
    archive(
        stage,
        &archive_path,
        filename.strip_suffix(".tar.gz").unwrap(),
    )?;
    Ok(archive_path)
}

pub fn git(root: &Path, args: &[&str]) -> Result<String> {
    Ok(
        process::capture(Command::new("git").current_dir(root).args(args))?
            .trim()
            .to_owned(),
    )
}

// Stage outputs on their destination filesystem so a failed run leaves the output retryable.
pub fn output_dir(path: &Path, assemble: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let path = std::path::absolute(path)?;
    ensure!(!path.try_exists()?, "输出目录已存在：{}", path.display());
    let parent = path.parent().context("缺少输出父目录")?;
    fs::create_dir_all(parent)?;
    let temp = tempfile::Builder::new()
        .prefix(".piccove-output-")
        .tempdir_in(parent)?;
    assemble(temp.path())?;
    fs::rename(temp.path(), path)?;
    Ok(())
}

fn default_output(root: &Path, version: &str, arch: Arch) -> PathBuf {
    root.join("release-output/server")
        .join(format!("v{version}-linux-{}", arch.as_str()))
}

pub fn run(root: &Path, opts: &Options) -> Result<()> {
    ensure!(unsafe { libc::geteuid() } != 0, "请使用普通用户构建");
    let arch = current_arch()?;
    let version = version::manifests(root, None)?;
    let commit = git(root, &["rev-parse", "HEAD"])?;
    let dirty = !git(root, &["status", "--porcelain"])?.is_empty();
    if let Some(tag) = opts.get("--tag") {
        version::validate(&version, tag)?;
        ensure!(!dirty, "正式 tag 构建要求工作区干净");
    }
    let output = opts
        .get("--output")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_output(root, &version, arch));
    ensure!(
        !output.try_exists()?,
        "输出目录已存在：{}",
        output.display()
    );
    for tool in ["cargo", "rustc", "node", "npm", "musl-gcc"] {
        process::run(Command::new(tool).arg("--version"))?;
    }
    let temp = tempfile::Builder::new()
        .prefix("piccove-build-")
        .tempdir_in(opts.parent().canonicalize()?)?;
    let work = temp.path();
    let source = work.join("source");
    let api = source.join("apps/api");
    let admin = source.join("admin");
    copy_tree(
        &root.join("apps/api"),
        &api,
        &["target", ".env", ".env.*", "uploads"],
        work,
    )?;
    copy_tree(
        &root.join("admin"),
        &admin,
        &["node_modules", "dist", ".env", ".env.*"],
        work,
    )?;
    for name in ["tests", "deploy", "scripts"] {
        copy_tree(&root.join(name), &source.join(name), &[], work)?;
    }
    let stage = work.join("stage");
    fs::create_dir_all(stage.join("bin"))?;
    for (from, to) in [
        ("scripts/install-server.sh", "install.sh"),
        ("piccove.sh", "piccove.sh"),
        ("README.md", "README.md"),
    ] {
        fs::copy(root.join(from), stage.join(to))?;
    }
    copy_docs(&root.join("docs"), &stage.join("docs"))?;
    if opts.get("--tag").is_some() {
        ensure!(
            git(root, &["rev-parse", "HEAD"])? == commit
                && git(root, &["status", "--porcelain"])?.is_empty(),
            "复制源码期间工作区或提交发生变化"
        );
    }
    let config = work.join("rustfmt.toml");
    fs::write(&config, "")?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::absolute)
        .transpose()?
        .filter(|p| *p != root.join("apps/api/target"))
        .unwrap_or_else(|| work.join("target"));
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(std::path::absolute)
        .transpose()?
        .unwrap_or_else(|| work.join("cargo"));
    let triple = arch.musl_target().replace('-', "_");
    let cmd = |mut c: Command, dir: &Path| {
        c.current_dir(dir)
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_HOME", &cargo_home)
            .env("CARGO_INCREMENTAL", "0")
            .env("CARGO_PROFILE_TEST_DEBUG", "0")
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            .env(format!("CC_{triple}"), "musl-gcc")
            .env(
                format!("CARGO_TARGET_{}_LINKER", triple.to_ascii_uppercase()),
                "musl-gcc",
            )
            .env("npm_config_cache", work.join("npm"))
            .env("TMPDIR", work);
        c
    };
    process::run(
        cmd(Command::new("cargo"), &api)
            .args(["fmt", "--check", "--", "--config-path"])
            .arg(config),
    )?;
    process::run(cmd(Command::new("cargo"), &api).args(["test", "--locked"]))?;
    process::run(cmd(Command::new("cargo"), &api).args([
        "build",
        "--locked",
        "--release",
        "--target",
        arch.musl_target(),
        "--bin",
        "piccove-api",
        "--bin",
        "piccovectl",
        "--bin",
        "xtask",
    ]))?;
    process::run(cmd(Command::new("npm"), &admin).args([
        "ci",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
    ]))?;
    process::run(cmd(Command::new("npm"), &admin).args(["run", "lint:check"]))?;
    process::run(cmd(Command::new("npm"), &admin).args(["run", "build"]))?;
    let tsx = admin.join("node_modules/.bin/tsx");
    for test in ["tests/web.test.mts", "tests/upload.test.mjs"] {
        process::run(cmd(Command::new(&tsx), &source).arg(test))?;
    }
    let bin = target.join(arch.musl_target()).join("release");
    for name in ["piccove-api", "piccovectl"] {
        fs::copy(bin.join(name), stage.join("bin").join(name))?;
    }
    tree(&admin.join("dist"), &stage.join("web"), &[])?;
    tree(&source.join("deploy"), &stage.join("deploy"), &[])?;
    fs::copy(source.join("deploy/compose.yml"), stage.join("compose.yml"))?;
    let mut manifest = Manifest {
        version: version.clone(),
        target: arch.musl_target().into(),
        commit,
        dirty,
        files: BTreeMap::new(),
    };
    output_dir(&output, |dir| {
        package(&stage, dir, arch, &mut manifest)?;
        fs::copy(stage.join("bin/piccovectl"), dir.join(arch.cli_asset()))?;
        write_sums(dir, &[arch.archive_name(&version), arch.cli_asset().into()])?;
        fs::copy(stage.join("release.json"), dir.join("release.json"))?;
        fs::copy(bin.join("xtask"), dir.join("verify-xtask"))?;
        Ok(())
    })?;
    println!("发行包目录 {}", output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_public_docs_are_staged_and_outputs_are_arch_specific() -> Result<()> {
        let work = tempfile::tempdir()?;
        let docs = work.path().join("docs");
        fs::create_dir_all(docs.join("screenshots"))?;
        fs::create_dir_all(docs.join("v0.8-deploy-ops-plan"))?;
        fs::write(docs.join("screenshots/front.png"), "fixture")?;
        for name in [
            "OPERATIONS.md",
            "ANDROID.md",
            "BACKUP.md",
            "DEPLOY.md",
            "private.md",
        ] {
            fs::write(docs.join(name), "doc")?;
        }
        let out = work.path().join("stage");
        copy_docs(&docs, &out)?;
        assert!(!out.join("private.md").exists() && !out.join("v0.8-deploy-ops-plan").exists());
        assert_eq!(walk(&out)?.len(), 5);
        for arch in Arch::ALL {
            assert_eq!(
                default_output(Path::new("/source"), "1.2.3", arch),
                Path::new("/source/release-output/server")
                    .join(format!("v1.2.3-linux-{}", arch.as_str()))
            );
        }
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&out, fs::Permissions::from_mode(0o2775))?;
        let tarball = work.path().join("pkg.tar.gz");
        archive(&out, &tarball, "piccove-v1.2.3-linux-x86_64")?;
        let mut reader = tar::Archive::new(flate2::read::GzDecoder::new(File::open(&tarball)?));
        for entry in reader.entries()? {
            let entry = entry?;
            assert_eq!(entry.header().mode()? & 0o7022, 0);
        }
        Ok(())
    }
}
