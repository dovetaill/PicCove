pub(super) mod checks;
use super::{
    build::{checksum_file, git, output_dir},
    process, version, Options,
};
use anyhow::{ensure, Context, Result};
use flate2::read::GzDecoder;
use piccove_api::{
    account::Arch,
    package::{digest, digest_reader, Manifest},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::Path,
    process::Command,
};

pub fn release(root: &Path, yes: bool) -> Result<()> {
    let tag = format!("v{}", version::manifests(root, None)?);
    ensure!(
        git(root, &["status", "--porcelain"])?.is_empty(),
        "发版前请先提交全部修改"
    );
    ensure!(
        git(root, &["branch", "--show-current"])? == "main",
        "请在 main 分支发版"
    );
    ensure!(yes, "推送 main 和 tag 需要 --yes");
    let reference = format!("refs/tags/{tag}");
    ensure!(
        git(root, &["tag", "--list", &tag])?.is_empty(),
        "本地 tag 已存在 {tag}"
    );
    ensure!(
        git(root, &["ls-remote", "--tags", "origin", &reference])?.is_empty(),
        "远端 tag 已存在 {tag}"
    );
    git(
        root,
        &["tag", "-a", &tag, "-m", &format!("发布 PicCove {tag}")],
    )?;
    git(
        root,
        &[
            "push",
            "--atomic",
            "origin",
            "HEAD:refs/heads/main",
            &reference,
        ],
    )
    .with_context(|| format!("推送失败，本地 {tag} 已保留，请核对远端状态"))?;
    Ok(())
}

fn names(arch: Arch, version: &str) -> [String; 2] {
    [arch.archive_name(version), arch.cli_asset().into()]
}

fn android_name(version: &str) -> String {
    format!("piccove-android-v{version}.apk")
}

fn sums(dir: &Path, sidecar: &Path, names: &[String]) -> Result<BTreeMap<String, String>> {
    let mut entries = BTreeMap::new();
    for line in fs::read_to_string(sidecar.join("SHA256SUMS"))?.lines() {
        let (hash, name) = line.split_once("  ").context("SHA256SUMS 行格式错误")?;
        ensure!(
            names.iter().any(|n| n == name)
                && entries.insert(name.to_owned(), hash.to_owned()).is_none(),
            "SHA256SUMS 文件名错误或重复 {name}"
        );
    }
    ensure!(entries.len() == names.len(), "SHA256SUMS 缺少公开资产");
    for (name, hash) in &entries {
        ensure!(digest(&dir.join(name))? == *hash, "{name} SHA-256 不匹配");
    }
    Ok(entries)
}

fn inspect(
    dir: &Path,
    sidecar: &Path,
    arch: Arch,
    version: &str,
    commit: &str,
) -> Result<BTreeMap<String, String>> {
    let assets = names(arch, version);
    let sums = sums(dir, sidecar, &assets)?;
    let external = fs::read(sidecar.join("release.json"))?;
    let manifest: Manifest = serde_json::from_slice(&external)?;
    ensure!(
        manifest.version == version
            && manifest.target == arch.musl_target()
            && manifest.commit == commit
            && !manifest.dirty,
        "{} 发行清单的版本、架构、提交或工作区状态不符",
        arch.as_str()
    );
    ensure!(
        manifest.files.get("bin/piccovectl") == sums.get(arch.cli_asset()),
        "独立 CLI 与包内 CLI 不符"
    );
    let stem = assets[0].strip_suffix(".tar.gz").unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(dir.join(&assets[0]))?));
    let mut files = BTreeMap::new();
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let name = path.strip_prefix(stem)?.to_str().context("包内路径无效")?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        ensure!(
            entry.header().entry_type().is_file(),
            "包内包含特殊文件 {name}"
        );
        if name == "release.json" {
            let mut inner = Vec::new();
            entry.read_to_end(&mut inner)?;
            ensure!(!found && inner == external, "内外 release.json 不一致");
            found = true;
        } else {
            ensure!(
                files
                    .insert(name.to_owned(), digest_reader(entry)?)
                    .is_none(),
                "重复的包内文件 {name}"
            );
        }
    }
    ensure!(found && manifest.files == files, "包内文件清单不匹配");
    Ok(sums)
}

fn tag_version(tag: &str) -> Result<&str> {
    version::strict(tag.strip_prefix('v').context("tag 需要以 v 开头")?)
}

pub fn assemble(opts: &Options) -> Result<()> {
    let tag = opts.or_env("--tag", "GITHUB_REF_NAME")?;
    let version = tag_version(&tag)?;
    let commit = opts.or_env("--commit", "GITHUB_SHA")?;
    let input = opts.path("--input")?;
    output_dir(opts.path("--output")?, |output| {
        let mut assets = Vec::new();
        for arch in Arch::ALL {
            let dir = input.join(format!("release-linux-{}", arch.as_str()));
            for name in names(arch, version) {
                fs::copy(dir.join(&name), output.join(&name))?;
            }
            assets.extend(inspect(output, &dir, arch, version, &commit)?);
        }
        let android_dir = input.join("release-android");
        let apk = android_name(version);
        fs::copy(android_dir.join(&apk), output.join(&apk))?;
        assets.extend(sums(output, &android_dir, std::slice::from_ref(&apk))?);
        checksum_file(output, assets)
    })
}

fn inventory(dir: &Path) -> Result<BTreeSet<String>> {
    fs::read_dir(dir)?
        .map(|e| {
            let e = e?;
            ensure!(
                e.file_type()?.is_file(),
                "发行目录包含非普通文件 {}",
                e.path().display()
            );
            e.file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("资产名不是 UTF-8"))
        })
        .collect()
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    target_commitish: String,
}

fn publish_with(gh: &Path, input: &Path, repo: &str, tag: &str, commit: &str) -> Result<()> {
    let version = tag_version(tag)?;
    let mut assets: Vec<_> = Arch::ALL
        .into_iter()
        .flat_map(|a| names(a, version))
        .collect();
    assets.push(android_name(version));
    let mut public: BTreeSet<_> = assets.iter().cloned().collect();
    public.insert("SHA256SUMS".into());
    ensure!(
        inventory(input)? == public,
        "发行目录必须恰好包含六个公开附件"
    );
    let mut hashes = sums(input, input, &assets)?;
    hashes.insert("SHA256SUMS".into(), digest(&input.join("SHA256SUMS"))?);
    let mut parts = repo.split('/');
    ensure!(
        parts.clone().count() == 2
            && parts.all(|p| !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))),
        "仓库须为 owner/repo"
    );
    let endpoint = format!("repos/{repo}/releases?per_page=100");
    let pages = process::capture(Command::new(gh).args(["api", &endpoint, "--paginate"]))?;
    let mut iter = serde_json::Deserializer::from_str(&pages)
        .into_iter::<Vec<Release>>()
        .peekable();
    ensure!(iter.peek().is_some(), "GitHub Release API 返回空响应");
    let mut exists = false;
    for page in iter {
        for release in page? {
            if release.tag_name == tag {
                ensure!(
                    release.draft && release.target_commitish == commit,
                    "拒绝覆盖正式发行或目标提交不同的草稿 {tag}"
                );
                exists = true;
            }
        }
    }
    let command = |verb: &str| {
        let mut cmd = Command::new(gh);
        cmd.args(["release", verb, tag, "--repo", repo]);
        cmd
    };
    if !exists {
        process::run(command("create").args([
            "--verify-tag",
            "--draft",
            "--target",
            commit,
            "--title",
            &format!("PicCove {tag}"),
            "--generate-notes",
        ]))?;
    }
    process::run(
        command("upload")
            .arg("--clobber")
            .args(public.iter().map(|n| input.join(n))),
    )?;
    let tmp = tempfile::tempdir()?;
    process::run(command("download").arg("--dir").arg(tmp.path()))?;
    ensure!(
        inventory(tmp.path())? == public,
        "下载的附件集合不符，已保留草稿"
    );
    for (name, hash) in hashes {
        ensure!(
            digest(&tmp.path().join(&name))? == hash,
            "下载的 {name} 字节不符，已保留草稿"
        );
    }
    process::run(command("edit").args(["--draft=false", "--latest"]))
}

pub fn publish(opts: &Options) -> Result<()> {
    publish_with(
        Path::new("gh"),
        opts.path("--input")?,
        &opts.or_env("--repo", "GITHUB_REPOSITORY")?,
        &opts.or_env("--tag", "GITHUB_REF_NAME")?,
        &opts.or_env("--commit", "GITHUB_SHA")?,
    )
}
