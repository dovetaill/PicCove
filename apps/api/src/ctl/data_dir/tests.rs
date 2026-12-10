use super::*;

#[test]
fn pending_allows_recovery_and_effective_mount_must_match_the_instance() -> Result<()> {
    let t = tempfile::tempdir()?;
    fs::write(t.path().join(PENDING), "{}")?;
    assert!(lock(t.path(), "update").is_err());
    assert!(lock(t.path(), "uninstall").is_err());
    drop(lock(t.path(), "config")?);
    drop(lock(t.path(), "stop")?);
    let mut c = json!({"services":{"api":{"volumes":[{"target":"/data","type":"volume","source":"images"}]}}});
    verify_effective(&c, None)?;
    let dir = Some(Path::new("/disk/piccove/storage"));
    assert!(verify_effective(&c, dir).is_err());
    c["services"]["api"]["volumes"][0] =
        json!({"target":"/data","type":"bind","source":"/disk/piccove/storage"});
    verify_effective(&c, dir)?;
    assert!(verify_effective(&c, None).is_err());
    c["services"]["api"]["volumes"][0]["read_only"] = json!(true);
    assert!(verify_effective(&c, dir).is_err());
    Ok(())
}

#[test]
fn mountinfo_and_candidate_space() -> Result<()> {
    let info = r"1 0 8:1 / /mnt/photo\040disk\1342 rw,relatime shared:4 - ext4 /dev/sdb1 rw
2 0 8:1 / /mnt/readonly ro,relatime - xfs /dev/sdb2 rw
3 0 8:1 / /mnt/readonly2 rw - xfs /dev/sdb2 ro
4 0 1:2 / /mnt/container rw - overlay overlay rw
5 0 1:2 / /tmp/disk rw - ext4 /dev/sdb3 rw
6 0 1:2 / /mnt/cgroup rw - cgroup2 cgroup rw
7 0 0:42 / /mnt/anon rw - ext4  ro";
    let mounts = parse_mounts(info)?;
    assert_eq!(mounts[0].path, Path::new(r"/mnt/photo disk\2"));
    assert!(mounts[0].candidate());
    assert!(mounts[1..].iter().all(|m| !m.candidate()));
    assert!(parse_mounts("invalid").is_err());
    let gib = 1 << 30;
    let disks = vec![
        (1, "/long/bind".into(), 2 * gib),
        (2, "/large".into(), 3 * gib),
        (3, "/small".into(), 2 * gib - 1),
        (1, "/disk".into(), 2 * gib),
    ];
    assert_eq!(
        rank_disks(disks.clone(), gib),
        vec![("/large".into(), 3 * gib), ("/disk".into(), 2 * gib)]
    );
    assert_eq!(rank_disks(disks, 2 * gib), vec![("/large".into(), 3 * gib)]);
    let t = tempfile::tempdir()?;
    assert_eq!(
        existing_ancestor(&t.path().join("not/yet/installed"))?,
        t.path()
    );
    Ok(())
}

#[test]
fn dedicated_directory_permissions_and_owned_purge() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().join("instance");
    let disk = t.path().join("data");
    let neighbor = disk.join("novel_hub");
    fs::create_dir_all(&neighbor)?;
    fs::write(neighbor.join("book"), b"safe")?;
    let metadata = |p: &Path| -> io::Result<_> {
        let m = fs::metadata(p)?;
        Ok((m.uid(), m.gid(), m.mode() & 0o7777, m.ino()))
    };
    let before = (metadata(&disk)?, metadata(&neighbor)?);
    let dir = normalize_data_dir(&disk, &root, std::slice::from_ref(&disk))?;
    assert_eq!(dir, disk.join("piccove/storage"));
    for invalid in [
        Path::new("relative"),
        &disk.join("../bad"),
        &root,
        &root.join("sub"),
        t.path(),
        Path::new("/etc"),
        Path::new("/var/lib/docker"),
    ] {
        assert!(
            normalize_data_dir(invalid, &root, &[]).is_err(),
            "{}",
            invalid.display()
        );
    }
    symlink(&disk, t.path().join("link"))?;
    assert!(normalize_data_dir(&t.path().join("link/child"), &root, &[]).is_err());
    assert!(normalize_data_dir(&disk, &root, &[]).is_err());
    let m = fs::metadata(t.path())?;
    prepare_data_dir(&dir, &root, m.uid(), m.gid())?;
    assert_eq!(metadata(dir.parent().unwrap())?.2, 0o755);
    assert_eq!(metadata(&dir)?.2, 0o750);
    assert_eq!(metadata(&dir.join("uploads"))?.2, 0o750);
    assert_eq!(metadata(&dir.join(OWNER))?.2, 0o644);
    assert!(owner_matches(&dir, &root)?);
    prepare_data_dir(&dir, &root, m.uid(), m.gid())?;
    let foreign = t.path().join("other");
    assert!(prepare_data_dir(&dir, &foreign, m.uid(), m.gid()).is_err());
    fs::write(dir.join("uploads/media"), b"bytes")?;
    purge(&dir, &foreign, &[])?;
    purge(&dir, &root, &[dir.join("uploads/mounted")])?;
    assert_eq!(fs::read(dir.join("uploads/media"))?, b"bytes");
    fs::write(dir.join("notes"), b"keep")?;
    assert!(normalize_data_dir(&dir, &root, &[]).is_err());
    purge(&dir, &root, &[])?;
    assert!(!dir.join("uploads").try_exists()?);
    assert_eq!(fs::read(dir.join("notes"))?, b"keep");
    purge(&disk, &root, &[])?;
    assert_eq!(fs::read(neighbor.join("book"))?, b"safe");
    assert_eq!(before, (metadata(&disk)?, metadata(&neighbor)?));
    Ok(())
}
