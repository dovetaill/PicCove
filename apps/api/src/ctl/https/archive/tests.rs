use super::*;

#[test]
fn only_selected_lineage_round_trips_and_other_domain_restore_keeps_ingress() -> Result<()> {
    let work = tempfile::tempdir()?;
    let sys = work.path();
    let instance = sys.join("media");
    fs::create_dir(&instance)?;
    let root = acme::root(sys);
    let name = cert_name(&instance, "media.test");
    let other = cert_name(Path::new("/other"), "media.test");
    let mut current = String::new();
    for (lineage, days) in [(&name, 10), (&other, 60), (&name, 90)] {
        let (cert, key) = acme::tests::pair("media.test", -86400, days * 86400);
        let gen = acme::stage(&root, lineage, &cert, &key)?.keep();
        current = gen.file_name().unwrap().to_str().unwrap().into();
        acme::switch(
            &root,
            lineage,
            Some(&Path::new("../archive").join(lineage).join(&current)),
        )?;
    }
    let site = Site {
        domain: "media.test".into(),
        cert_name: name,
        site_path: Path::new("/etc/nginx/conf.d")
            .join(format!("piccove{}.conf", suffix(&instance))),
        challenge: Challenge::Http01,
        credentials_path: None,
    };
    write_bytes(
        &instance.join(METADATA),
        0o600,
        &serde_json::to_vec(&Ingress::ManagedHttps(site))?,
    )?;
    let dest = sys.join("backup");
    fs::create_dir(&dest)?;
    backup(sys, &instance, &dest)?;
    let (saved, active) = unpack(&mut File::open(dest.join(CERT_ARCHIVE))?, "media.test")?;
    assert_eq!(active, current);
    assert_eq!(versions(saved.path())?.len(), 2);
    for f in [METADATA, CERT_ARCHIVE] {
        assert_eq!(fs::metadata(dest.join(f))?.mode() & 0o777, 0o600);
    }
    let target = sys.join("other-machine");
    fs::create_dir(&target)?;
    EnvFile::default().update(&target, &[("PICCOVE_ORIGIN", "https://new.test")])?;
    let mut verified = BTreeMap::new();
    for f in [METADATA, CERT_ARCHIVE] {
        verified.insert(f.into(), File::open(dest.join(f))?);
    }
    let rt = Runtime::new()?;
    assert!(prepare_restore(&rt, sys, &target, &mut verified, true)?.is_none());
    assert!(!target.join(METADATA).exists() && !sys.join("etc/nginx").exists());
    Ok(())
}
