use super::*;

#[test]
fn interrupted_directory_switch_restores_previous_bytes_and_is_repeatable() -> Result<()> {
    for existing in [false, true] {
        let t = tempfile::tempdir()?;
        let root = t.path().join("site");
        let target = t.path().join("media");
        let m = fs::metadata(t.path())?;
        let job = Relocation {
            id: Uuid::new_v4(),
            old_data_dir: None,
            new_data_dir: target.clone(),
            storage_id: Uuid::new_v4(),
            old_identity: "1:2".into(),
            new_identity: None,
            had_target: existing,
            running: vec![],
            phase: Phase::Switching,
        };
        fs::create_dir(job.work())?;
        let incoming = job.work().join("incoming");
        prepare_data_dir(&incoming, &root, m.uid(), m.gid())?;
        if existing {
            prepare_data_dir(&target, &root, m.uid(), m.gid())?;
            fs::write(target.join("master.key"), b"original key")?;
            fs::rename(&target, job.work().join("previous"))?;
            job.restore_target(&root)?;
            assert_eq!(fs::read(target.join("master.key"))?, b"original key");
            fs::rename(&target, job.work().join("previous"))?;
        }
        fs::rename(&incoming, &target)?;
        for _ in 0..2 {
            job.restore_target(&root)?;
            assert_eq!(target.try_exists()?, existing);
            if existing {
                assert_eq!(fs::read(target.join("master.key"))?, b"original key");
            }
        }
    }
    Ok(())
}

// Exercise configure through its command and SQL interfaces. Only this child resolves
// docker to the fixture. The copies, directory identities and recovery journal are real.
#[test]
fn failed_switch_rolls_back_database_env_files_and_original_services() -> Result<()> {
    const FIXTURE: &str = "PICCOVE_RELOCATION_FIXTURE";
    let Some(temp) = std::env::var_os(FIXTURE) else {
        let t = tempfile::tempdir()?;
        let docker = t.path().join("docker");
        fs::write(
            &docker,
            r#"#!/bin/sh
set -eu
t=$PICCOVE_RELOCATION_FIXTURE
id=00000000-0000-4000-8000-000000000001
if [ "$1" = ps ]; then exit 0; fi
if [ "$1" = inspect ]; then
  printf '[{"Type":"volume","Name":"fixture_images","Source":"%s/source","Destination":"/data","RW":true}]\n' "$t"
  exit 0
fi
test "$1 $2" = "compose --project-directory"
shift 3
dir=$(sed -n 's/^PICCOVE_DATA_DIR=//p' .env)
case "$1" in
config)
  dir=${PICCOVE_DATA_DIR:-$dir}
  if [ -n "$dir" ]; then mount=$(printf '{"type":"bind","target":"/data","source":"%s"}' "$dir")
  else mount='{"type":"volume","target":"/data","source":"images"}'; fi
  printf '{"name":"fixture","services":{"api":{"volumes":[%s],"environment":{"PICCOVE_HOST_DATA_DIR":"%s"}},"postgres":{},"web":{}},"volumes":{"images":{"name":"fixture_images"}}}\n' "$mount" "$dir";;
ps) case "$*" in *--services*) printf 'api\npostgres\n';; *) echo fixture-api;; esac;;
exec)
  sql=$(cat)
  case "$sql" in
    *'SELECT id, identity'*) printf '%s|%s\n' "$id" "$(cat "$t/identity")";;
    *'UPDATE storage_locations SET identity='*)
      identity=$(printf '%s' "$sql" | sed -n "s/^UPDATE storage_locations SET identity='\([^']*\)'.*/\1/p")
      test -n "$identity"
      printf '%s' "$identity" > "$t/identity"
      echo "$id";;
    *) exit 12;; esac;;
run)
  volume=
  while [ "$1" != "--entrypoint" ]; do
    if [ "$1" = -v ]; then volume=$2; shift; fi
    shift
  done
  entry=$2; shift 3
  case "$volume:$entry" in
    :sh) stat -c '%d:%i' "$t/source/uploads"; du -sk "$t/source"; id -u; id -g;;
    *:/data:stat) stat -c '%d:%i' "${volume%:/data}/uploads";;
    *:/piccove-new:sh) bash -ec "$2" sh "$t/source" "${volume%:/piccove-new}" "$6";;
    *) exit 13;; esac;;
stop) test "$*" = 'stop api web';;
up)
  if [ -n "$dir" ]; then
    test "$(stat -c '%d:%i' "$dir/uploads")" = "$(cat "$t/identity")"
    cmp "$dir/master.key" "$t/source/master.key"
    cmp "$dir/uploads/.thumbnails/image" "$t/source/uploads/.thumbnails/image"
    cmp "$dir/uploads/.staging/keep" "$t/source/uploads/.staging/keep"
    cmp "$dir/models/m" "$t/source/models/m"
    test ! -e "$dir/uploads/.piccove.lock" && test ! -e "$dir/uploads/.staging/.upload-x.part"
    cp .piccove-storage-pending.json "$t/switch-record"
    exit 27
  fi
  echo "$*" > "$t/restarted";;
*) exit 14;;
esac
"#,
        )?;
        fs::set_permissions(&docker, fs::Permissions::from_mode(0o700))?;
        let output=Command::new(std::env::current_exe()?).args(["--exact",
            "ctl::data_dir::relocation::tests::failed_switch_rolls_back_database_env_files_and_original_services","--nocapture"])
            .env("PATH",format!("{}:/usr/bin:/bin",t.path().display())).env_remove(ENV)
            .env("TMPDIR",t.path()).env(FIXTURE,t.path()).output()?;
        ensure!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    };
    let t = Path::new(&temp);
    let root = t.join("instance");
    fs::create_dir_all(root.join("bin"))?;
    for f in CORE {
        fs::write(root.join(f), b"")?;
    }
    let old_env = "# retained\nCOMPOSE_PROJECT_NAME=fixture\n";
    fs::write(root.join(".env"), old_env)?;
    let src = t.join("source");
    for d in ["uploads/.staging", "uploads/.thumbnails", "models"] {
        fs::create_dir_all(src.join(d))?;
    }
    for f in [
        "master.key",
        "models/m",
        "uploads/.piccove.lock",
        "uploads/.staging/.upload-x.part",
        "uploads/.staging/keep",
        "uploads/.thumbnails/image",
        "uploads/space and\nnewline",
    ] {
        fs::write(src.join(f), f)?;
    }
    fs::set_permissions(src.join("master.key"), fs::Permissions::from_mode(0o600))?;
    let m = fs::metadata(src.join("uploads"))?;
    let identity = format!("{}:{}", m.dev(), m.ino());
    fs::write(t.join("identity"), &identity)?;
    let dir = t.join("target");
    let args = Args {
        action: "config".into(),
        directory: root.clone(),
        data_dir: Some(dir.clone()),
        explicit_yes: true,
        ..Args::default()
    };
    let error = operations::configure(&Runtime::new()?, &args).unwrap_err();
    assert!(
        format!("{error:#}").contains("已恢复原图片存储"),
        "{error:#}"
    );
    let journal: Relocation = serde_json::from_reader(File::open(t.join("switch-record"))?)?;
    assert_eq!(journal.old_identity, identity);
    assert_eq!(journal.new_data_dir, dir);
    assert_ne!(journal.new_identity.as_deref(), Some(identity.as_str()));
    assert_eq!(fs::read_to_string(t.join("identity"))?, identity);
    assert_eq!(fs::read_to_string(root.join(".env"))?, old_env);
    assert!(fs::read_to_string(t.join("restarted"))?
        .trim_end()
        .ends_with("120 api"));
    assert!(src.join("uploads/.staging/.upload-x.part").is_file());
    assert!(
        !dir.try_exists()? && !journal.work().try_exists()? && !root.join(PENDING).try_exists()?
    );
    Ok(())
}
