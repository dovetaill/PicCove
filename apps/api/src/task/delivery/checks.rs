use super::*;
use crate::task::{build, cli};

fn args(action: &str, words: &[&str]) -> Result<Options> {
    Options::parse(action, words.iter().map(|w| w.to_string()))
}

fn tag_checks(dir: &Path, repo: &Path) -> Result<()> {
    let local = dir.join("checkout");
    let remote = dir.join("origin.git");
    fs::create_dir(&local)?;
    for file in [
        "apps/api/Cargo.toml",
        "apps/api/Cargo.lock",
        "admin/package.json",
        "admin/package-lock.json",
    ] {
        let path = local.join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::copy(repo.join(file), path)?;
    }
    version::manifests(&local, Some("1.2.3"))?;
    let git = |words: &[&str]| build::git(&local, words);
    git(&["init", "--quiet", "-b", "main"])?;
    git(&["config", "user.name", "PicCove fixture"])?;
    git(&["config", "user.email", "fixture@example.invalid"])?;
    git(&["config", "commit.gpgsign", "false"])?;
    git(&["config", "tag.gpgsign", "false"])?;
    // Never use the operator's hooks or a real remote in a release regression test.
    git(&["config", "core.hooksPath", "/dev/null"])?;
    git(&["add", "."])?;
    git(&["commit", "-qm", "fixture"])?;
    git(&["init", "--quiet", "--bare", remote.to_str().unwrap()])?;
    git(&["remote", "add", "origin", remote.to_str().unwrap()])?;
    let rejected = |yes: bool, why: &str| -> Result<()> {
        let error = release(&local, yes).expect_err("错误地接受了发版");
        ensure!(error.to_string().contains(why), "发版失败原因错误 {error}");
        Ok(())
    };
    fs::write(local.join("untracked"), "dirty")?;
    rejected(true, "提交")?;
    fs::remove_file(local.join("untracked"))?;
    git(&["switch", "-qc", "topic"])?;
    rejected(true, "main")?;
    git(&["switch", "-q", "main"])?;
    rejected(false, "--yes")?;
    let reference = "refs/tags/v1.2.3";
    git(&["tag", "v1.2.3"])?;
    rejected(true, "本地 tag")?;
    git(&["push", "-q", "origin", reference])?;
    git(&["tag", "-d", "v1.2.3"])?;
    rejected(true, "远端 tag")?;
    git(&["push", "-q", "origin", ":refs/tags/v1.2.3"])?;
    release(&local, true)?;
    ensure!(
        git(&["cat-file", "-t", reference])? == "tag"
            && git(&["tag", "-l", "--format=%(contents:subject)", "v1.2.3"])?
                == "发布 PicCove v1.2.3",
        "没有创建预期的附注标签"
    );
    ensure!(
        build::git(&remote, &["rev-parse", "refs/heads/main"])? == git(&["rev-parse", "HEAD"])?
            && build::git(&remote, &["rev-parse", reference])? == git(&["rev-parse", reference])?,
        "标签和 main 未推送到隔离的本地 origin"
    );
    Ok(())
}

fn fixtures(input: &Path, version: &str, commit: &str) -> Result<()> {
    for arch in Arch::ALL {
        let dir = input.join(format!("release-linux-{}", arch.as_str()));
        let stage = input.join(format!("fixture-{}", arch.as_str()));
        fs::create_dir_all(stage.join("bin"))?;
        fs::create_dir_all(&dir)?;
        fs::write(stage.join("bin/piccovectl"), arch.as_str())?;
        fs::write(stage.join("bin/piccove-api"), "api fixture")?;
        let mut manifest = Manifest {
            version: version.into(),
            commit: commit.into(),
            target: arch.musl_target().into(),
            dirty: false,
            files: BTreeMap::new(),
        };
        build::package(&stage, &dir, arch, &mut manifest)?;
        fs::copy(stage.join("release.json"), dir.join("release.json"))?;
        fs::copy(stage.join("bin/piccovectl"), dir.join(arch.cli_asset()))?;
        fs::write(dir.join("verify-xtask"), "CI only")?;
        build::write_sums(&dir, &names(arch, version))?;
    }
    let android_dir = input.join("release-android");
    fs::create_dir_all(&android_dir)?;
    let apk = android_name(version);
    fs::write(android_dir.join(&apk), "apk fixture")?;
    build::write_sums(&android_dir, std::slice::from_ref(&apk))?;
    Ok(())
}

fn publish_checks(dir: &Path) -> Result<()> {
    let input = dir.join("artifacts");
    let output = dir.join("public");
    let commit = "1234567890123456789012345678901234567890";
    let tag = "v1.2.3";
    fixtures(&input, "1.2.3", commit)?;
    let assemble_args = args(
        "assemble",
        &[
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--tag",
            tag,
            "--commit",
            commit,
        ],
    )?;
    let arch = Arch::Aarch64;
    let arm = input.join(format!("release-linux-{}", arch.as_str()));
    let manifest = arm.join("release.json");
    let original = fs::read(&manifest)?;
    for (key, value) in [
        ("commit", serde_json::json!("wrong")),
        ("dirty", true.into()),
        ("version", "0.0.0".into()),
        ("target", "wrong".into()),
    ] {
        let mut m: serde_json::Value = serde_json::from_slice(&original)?;
        m[key] = value;
        fs::write(&manifest, serde_json::to_vec(&m)?)?;
        ensure!(
            assemble(&assemble_args).is_err() && !output.exists(),
            "接受了错误的 {key}"
        );
    }
    let mut different = original.clone();
    different.push(b'\n');
    fs::write(&manifest, different)?;
    ensure!(
        assemble(&assemble_args).is_err() && !output.exists(),
        "接受了不同的内外清单"
    );
    fs::write(manifest, original)?;
    let sums = arm.join("SHA256SUMS");
    let good = fs::read_to_string(&sums)?;
    fs::write(&sums, good.repeat(2))?;
    ensure!(assemble(&assemble_args).is_err(), "接受了重复校验行");
    fs::write(sums, good)?;
    assemble(&assemble_args)?;
    ensure!(
        fs::read_to_string(output.join("SHA256SUMS"))?
            .lines()
            .count()
            == 5
            && inventory(&output)?.len() == 6,
        "聚合资产数量错误"
    );

    let gh = dir.join("gh");
    cli::script(
        &gh,
        r#"cd "$(dirname "$0")"
echo "$*" >> calls
case "$1 $2" in
  'api repos/fixture/piccove/releases?per_page=100') test "$(cat mode)" != 'api-fail' && cat pages;;
  'release create'|'release edit') :;;
  'release upload')
    shift 6
    for file do cp "$file" remote/; done;;
  'release download')
    cp remote/* "$7/"
    case "$(cat mode)" in
      corrupt) echo changed >> "$7/SHA256SUMS";;
      extra) echo changed > "$7/extra";;
      missing) rm "$7/SHA256SUMS";;
    esac;;
  *) exit 77;;
esac"#,
    )?;
    fs::create_dir(dir.join("remote"))?;
    let calls = dir.join("calls");
    let publish = || publish_with(&gh, &output, "fixture/piccove", tag, commit);
    let pages = dir.join("pages");
    for mode in [
        "api-fail",
        "published",
        "wrong-commit",
        "malformed",
        "empty-response",
        "corrupt",
        "extra",
        "missing",
        "fresh",
        "retry",
    ] {
        fs::write(dir.join("mode"), mode)?;
        fs::write(&calls, "")?;
        let list = match mode {
            "published" | "wrong-commit" | "retry" => format!(
                "[]\n{}",
                serde_json::json!([{"tag_name":tag,"draft":mode!="published","target_commitish":if mode=="wrong-commit" {"wrong"} else {commit}}])
            ),
            "malformed" => "{".into(),
            "empty-response" => String::new(),
            _ => "[]".into(),
        };
        fs::write(&pages, list)?;
        let res = publish();
        let log = fs::read_to_string(&calls)?;
        let success = matches!(mode, "fresh" | "retry");
        ensure!(res.is_ok() == success, "发布回传 {mode} 测试失败 {res:?}");
        ensure!(
            log.contains("release edit") == success
                && (!success
                    || log
                        .lines()
                        .last()
                        .unwrap()
                        .contains("--draft=false --latest")),
            "发布校验前公开了草稿或未发布"
        );
        match mode {
            "api-fail" | "published" | "wrong-commit" | "empty-response" | "malformed" => {
                ensure!(log.lines().count() == 1, "查询异常后仍修改发行")
            }
            "retry" => ensure!(!log.contains("release create"), "重复创建已有草稿"),
            _ => ensure!(
                log.contains("release create")
                    && log.contains("release upload")
                    && log.contains("release download"),
                "遗漏上传/回传步骤"
            ),
        }
    }
    fs::write(output.join("verify-xtask"), "private")?;
    fs::write(&calls, "")?;
    ensure!(
        publish().is_err() && fs::read_to_string(&calls)?.is_empty(),
        "私有附件进入发布"
    );
    fs::remove_file(output.join("verify-xtask"))?;
    fs::write(output.join(arch.cli_asset()), "tampered")?;
    ensure!(
        publish().is_err() && fs::read_to_string(&calls)?.is_empty(),
        "本地校验失败后仍调用 gh"
    );
    Ok(())
}

pub(crate) fn run(repo: &Path) -> Result<()> {
    let temp = tempfile::Builder::new()
        .prefix("piccove-release-check-")
        .tempdir()?;
    tag_checks(temp.path(), repo)?;
    publish_checks(temp.path())?;
    println!("离线验证通过：双架构聚合、标签推送、草稿上传及下载校验");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_both_archives_and_draft_recovery() -> Result<()> {
        let t = tempfile::tempdir()?;
        publish_checks(t.path())
    }
    #[test]
    fn release_only_pushes_a_clean_confirmed_main_and_new_tag() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        tag_checks(t.path(), &root)
    }
}
