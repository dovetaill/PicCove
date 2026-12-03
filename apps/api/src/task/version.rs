use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use piccove_api::account::parse_version;
use serde::de::IgnoredAny;
use std::{
    fs::{self, File},
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const FILES: [&str; 4] = [
    "apps/api/Cargo.toml",
    "apps/api/Cargo.lock",
    "admin/package.json",
    "admin/package-lock.json",
];

pub fn strict(version: &str) -> Result<&str> {
    ensure!(
        !version.starts_with('v') && parse_version(version).is_some(),
        "版本须为严格 X.Y.Z：{version}"
    );
    Ok(version)
}

pub fn validate(version: &str, tag: &str) -> Result<()> {
    ensure!(
        tag.strip_prefix('v') == Some(version),
        "tag 必须为 v{version}"
    );
    Ok(())
}

fn cargo_range(text: &str, lock: bool) -> Result<Range<usize>> {
    let header = if lock { "[[package]]" } else { "[package]" };
    let mut sections = Vec::new();
    let mut section = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let clean = line.trim();
        if clean.starts_with('[') {
            if let Some(previous) = section.take() {
                sections.push(previous);
            }
            if clean.split('#').next().unwrap().trim_end() == header {
                section = Some((String::new(), None));
            }
        } else if let Some((name, version)) = &mut section {
            if let Some((key, raw)) = line.split_once('=') {
                if matches!(key.trim(), "name" | "version") {
                    let quoted = raw.trim_start();
                    let quote = quoted
                        .chars()
                        .next()
                        .filter(|c| matches!(c, '"' | '\''))
                        .context("Cargo 包字段缺少引号")?;
                    let value = quoted[1..]
                        .split_once(quote)
                        .context("Cargo 包字段缺少引号")?
                        .0;
                    if key.trim() == "name" {
                        ensure!(name.is_empty(), "重复的 Cargo name");
                        *name = value.to_owned();
                    } else {
                        let from = offset + line.len() - quoted.len() + 1;
                        ensure!(
                            version.replace(from..from + value.len()).is_none(),
                            "重复的 Cargo version"
                        );
                    }
                }
            }
        }
        offset += line.len();
    }
    sections.extend(section);
    let mut matches = sections
        .into_iter()
        .filter(|(name, _)| name == "piccove-api");
    let range = matches
        .next()
        .and_then(|(_, v)| v)
        .context("缺少 piccove-api 的 version")?;
    ensure!(matches.next().is_none(), "重复的 piccove-api 包");
    Ok(range)
}

// Locate a JSON value using serde's token boundaries, preserving npm's key order and formatting.
fn json_member(text: &str, parent: Range<usize>, key: &str) -> Result<Range<usize>> {
    let mut found = None;
    let mut tail = text[parent]
        .trim_start()
        .strip_prefix('{')
        .context("npm 清单字段不是对象")?
        .trim_start();
    while !tail.starts_with('}') {
        let mut keys = serde_json::Deserializer::from_str(tail).into_iter::<String>();
        let name = keys.next().context("npm 清单字段缺失")??;
        tail = tail[keys.byte_offset()..]
            .trim_start()
            .strip_prefix(':')
            .context("无效 JSON")?
            .trim_start();
        let mut values = serde_json::Deserializer::from_str(tail).into_iter::<IgnoredAny>();
        values.next().context("npm 清单缺少值")??;
        let len = values.byte_offset();
        if name == key {
            let offset = tail.as_ptr() as usize - text.as_ptr() as usize;
            ensure!(
                found.replace(offset..offset + len).is_none(),
                "npm 清单重复字段 {key}"
            );
        }
        tail = tail[len..].trim_start();
        if let Some(rest) = tail.strip_prefix(',') {
            tail = rest.trim_start();
        }
    }
    found.with_context(|| format!("npm 清单缺少字段 {key}"))
}

struct Source {
    path: PathBuf,
    text: String,
    slots: Vec<Range<usize>>,
}

fn read(root: &Path) -> Result<Vec<Source>> {
    FILES
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let path = root.join(name);
            let text = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
            let slots = if i < 2 {
                vec![cargo_range(&text, i == 1)?]
            } else {
                serde_json::from_str::<IgnoredAny>(&text)?;
                let mut ranges = vec![json_member(&text, 0..text.len(), "version")?];
                if i == 3 {
                    let packages = json_member(&text, 0..text.len(), "packages")?;
                    let root = json_member(&text, packages, "")?;
                    ranges.push(json_member(&text, root, "version")?);
                }
                for r in &mut ranges {
                    ensure!(text[r.clone()].starts_with('"'), "npm version 不是字符串");
                    r.start += 1;
                    r.end -= 1;
                }
                ranges.sort_by_key(|r| r.start);
                ranges
            };
            Ok(Source { path, text, slots })
        })
        .collect()
}

fn agreed(files: &[Source]) -> Result<String> {
    let mut values = files
        .iter()
        .flat_map(|f| f.slots.iter().map(|r| &f.text[r.clone()]));
    let version = strict(values.next().unwrap())?;
    ensure!(
        values.all(|v| v == version),
        "Cargo/npm 五处版本不一致，请运行 version --set X.Y.Z"
    );
    Ok(version.to_owned())
}

fn stage(path: &Path, text: &str) -> Result<NamedTempFile> {
    let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file()
        .set_permissions(fs::metadata(path)?.permissions())?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

pub fn manifests(root: &Path, new: Option<&str>) -> Result<String> {
    // Serialize xtask readers and writers without creating an untracked repository lock file.
    let lock = File::open(root)?;
    if new.is_some() {
        FileExt::lock_exclusive(&lock)?;
    } else {
        FileExt::lock_shared(&lock)?;
    }
    let files = read(root)?;
    let Some(new) = new else {
        return agreed(&files);
    };
    strict(new)?;
    let mut changes = Vec::new();
    for file in &files {
        let mut text = file.text.clone();
        for slot in file.slots.iter().rev() {
            text.replace_range(slot.clone(), new);
        }
        if text != file.text {
            changes.push((
                &file.path,
                stage(&file.path, &text)?,
                stage(&file.path, &file.text)?,
            ));
        }
    }
    let mut committed = Vec::new();
    let result = (|| {
        for (path, next, backup) in changes {
            next.persist(path)?;
            committed.push((path, backup));
        }
        agreed(&read(root)?)
    })();
    if let Err(error) = &result {
        for (path, backup) in committed.into_iter().rev() {
            backup
                .persist(path)
                .with_context(|| format!("版本写入失败 ({error})，回退 {} 失败", path.display()))?;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_only_five_root_versions_and_repair_mismatch() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        for (name, text) in FILES.iter().zip([
            "[package]\nversion = \"1.0.0\"\nname = \"piccove-api\"\n",
            "version = 4\n[[package]]\nversion = \"1.0.0\"\nname = \"other\"\n[[package]]\nname = \"piccove-api\"\nversion = \"1.0.1\"\n",
            r#"{"name":"piccove","version":"1.0.0"}"#,
            r#"{"packages":{"dep":{"version":"9.9.9"},"":{"version":"1.0.0"}},"version":"1.0.0"}"#,
        ]) { let path=root.join(name); fs::create_dir_all(path.parent().unwrap())?; fs::write(path,text)?; }
        assert!(manifests(root, None).is_err());
        for bad in ["v1.0.0", "01.0.0", "1.0", "1.2.3-rc.1"] {
            assert!(manifests(root, Some(bad)).is_err());
        }
        assert_eq!(manifests(root, Some("2.1.0"))?, "2.1.0");
        assert_eq!(manifests(root, None)?, "2.1.0");
        assert!(fs::read_to_string(root.join(FILES[1]))?.contains("version = \"1.0.0\""));
        assert!(fs::read_to_string(root.join(FILES[3]))?.contains(r#""dep":{"version":"9.9.9"}"#));
        assert!(validate("2.1.0", "v2.1.0").is_ok());
        assert!(validate("2.1.0", "2.1.0").is_err());
        Ok(())
    }
}
