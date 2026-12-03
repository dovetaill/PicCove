mod build;
mod cli;
mod delivery;
mod http;
mod process;
mod smoke;
mod version;

use anyhow::{bail, ensure, Context, Result};
use piccove_api::account::Arch;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

fn current_arch() -> Result<Arch> {
    ensure!(cfg!(target_os = "linux"), "构建与冒烟仅支持 Linux");
    Arch::current().context("仅支持 x86_64 / aarch64")
}

fn repository() -> Result<PathBuf> {
    for start in [
        env::current_dir()?,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    ] {
        if let Some(dir) = start
            .ancestors()
            .find(|dir| dir.join("apps/api/Cargo.toml").is_file())
        {
            return Ok(dir.into());
        }
    }
    bail!("请在 PicCove 源码仓库运行")
}

struct Options {
    values: BTreeMap<String, String>,
    positional: Option<String>,
    yes: bool,
}

impl Options {
    fn parse(action: &str, words: impl Iterator<Item = String>) -> Result<Self> {
        let allowed: &[&str] = match action {
            "version" => &["--set"],
            "validate" => &["--tag"],
            "build" => &["--work-parent", "--output", "--tag"],
            "assemble" => &["--input", "--output", "--tag", "--commit"],
            "publish-ci" => &["--input", "--repo", "--tag", "--commit"],
            "test-cli" => &["--piccovectl"],
            "smoke" => &["--work-parent"],
            "release" | "test-http" | "api-smoke" => &[],
            _ => bail!("未知子命令 {action}"),
        };
        let mut opts = Self {
            values: BTreeMap::new(),
            positional: None,
            yes: false,
        };
        let mut words = words.peekable();
        while let Some(word) = words.next() {
            if allowed.contains(&word.as_str()) {
                let value = words
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .with_context(|| format!("{word} 缺少值"))?;
                ensure!(opts.values.insert(word, value).is_none(), "重复选项");
            } else if action == "release" && word == "--yes" && !opts.yes {
                opts.yes = true;
            } else if matches!(action, "validate" | "smoke")
                && !word.starts_with('-')
                && opts.positional.is_none()
            {
                opts.positional = Some(word);
            } else {
                bail!("{action} 不接受参数 {word}");
            }
        }
        ensure!(
            opts.positional.is_none() || !opts.values.contains_key("--tag"),
            "重复指定 tag"
        );
        Ok(opts)
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }
    fn path(&self, key: &str) -> Result<&Path> {
        Ok(Path::new(
            self.get(key).with_context(|| format!("缺少 {key}"))?,
        ))
    }
    fn or_env(&self, key: &str, var: &str) -> Result<String> {
        self.get(key)
            .map(str::to_owned)
            .or_else(|| env::var(var).ok())
            .filter(|s| !s.is_empty())
            .with_context(|| format!("缺少 {key} 或 {var}"))
    }
    fn parent(&self) -> PathBuf {
        self.get("--work-parent")
            .map(PathBuf::from)
            .or_else(|| env::var_os("RUNNER_TEMP").map(PathBuf::from))
            .unwrap_or_else(|| "/var/tmp".into())
    }
}

pub fn main() -> Result<()> {
    let mut words = env::args().skip(1);
    let action = words.next().unwrap_or_else(|| "--help".into());
    if matches!(action.as_str(), "--help" | "-h" | "help") {
        println!("PicCove xtask\nversion [--set X.Y.Z] | validate [TAG | --tag TAG] | release --yes\nbuild [--output DIR] [--work-parent DIR] [--tag TAG]\nassemble --input DIR --output DIR [--tag TAG --commit SHA]\npublish-ci --input DIR [--repo OWNER/REPO --tag TAG --commit SHA]\ntest-cli [--piccovectl PATH] | test-http | smoke BUNDLE [--work-parent DIR] | api-smoke");
        return Ok(());
    }
    let opts = Options::parse(&action, words)?;
    process::install_signals()?;
    match action.as_str() {
        "version" => {
            println!("{}", version::manifests(&repository()?, opts.get("--set"))?);
            Ok(())
        }
        "validate" => {
            let tag = match &opts.positional {
                Some(t) => t.clone(),
                None => opts.or_env("--tag", "GITHUB_REF_NAME")?,
            };
            version::validate(&version::manifests(&repository()?, None)?, &tag)
        }
        "build" => build::run(&repository()?, &opts),
        "release" => delivery::release(&repository()?, opts.yes),
        "assemble" => delivery::assemble(&opts),
        "publish-ci" => delivery::publish(&opts),
        "test-cli" => cli::run(&repository()?, opts.get("--piccovectl").map(Path::new)),
        "test-http" => http::run(true),
        "api-smoke" => {
            smoke::require_disposable()?;
            http::run(false)
        }
        "smoke" => smoke::run(&opts),
        _ => unreachable!(),
    }
}
