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
    let mut site = Site {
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
        &serde_json::to_vec(&Ingress::ManagedHttps(site.clone()))?,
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
    let checked = || -> Result<BTreeMap<String, File>> {
        dest.read_dir()?
            .map(|entry| {
                let e = entry?;
                Ok((e.file_name().into_string().unwrap(), File::open(e.path())?))
            })
            .collect()
    };
    let rt = Runtime::new()?;
    let mut args = Args {
        directory: target.clone(),
        ..Default::default()
    };
    let same = "https://media.test";
    assert!(prepare_restore(&rt, sys, &args, "https://new.test", &mut checked()?, true)?.is_none());
    assert!(!target.join(METADATA).exists() && !sys.join("etc/nginx").exists());
    assert!(
        matches!(prepare_restore(&rt, sys, &args, same, &mut checked()?, false)?,
        Some(Import::Certificates { request, .. }) if !request.uses_cloudflare())
    );
    let creds = credentials(&site.cert_name);
    site.credentials_path = Some(creds.clone());
    site.challenge = Challenge::DnsCloudflare;
    write_bytes(
        &instance.join(METADATA),
        0o600,
        &serde_json::to_vec(&Ingress::ManagedHttps(site))?,
    )?;
    assert!(backup(sys, &instance, &dest).is_err());
    let secret = b"dns_cloudflare_api_token = fixture-token\n";
    write_bytes(&host_path(sys, &creds)?, 0o600, secret)?;
    backup(sys, &instance, &dest)?;
    assert_eq!(fs::read(dest.join(DNS_CREDENTIALS))?, secret);
    assert_eq!(
        fs::metadata(dest.join(DNS_CREDENTIALS))?.mode() & 0o777,
        0o600
    );
    let restore = |args: &Args, archived: bool| -> Result<Option<Import>> {
        let mut files = checked()?;
        if !archived {
            files.remove(DNS_CREDENTIALS);
        }
        prepare_restore(&rt, sys, args, same, &mut files, false)
    };
    assert!(
        matches!(restore(&args,true)?, Some(Import::Certificates { active, request, .. })
        if active == current && request.token.as_deref() == Some("fixture-token"))
    );
    let err = restore(&args, false).err().unwrap().to_string();
    assert!(err.contains("--cloudflare-token") && err.contains("--external-proxy"));
    args.cloudflare_token = Some("explicit-token".into());
    assert!(
        matches!(restore(&args,true)?, Some(Import::Certificates { request, .. })
        if request.token.as_deref() == Some("explicit-token"))
    );
    args.cloudflare_token = None;
    let local = host_path(sys, &credentials(&cert_name(&target, "media.test")))?;
    write_bytes(&local, 0o600, secret)?;
    assert!(
        matches!(restore(&args,false)?, Some(Import::Certificates { request, .. }) if request.dns.as_ref() == Some(&local))
    );
    args.external_proxy = true;
    assert!(matches!(
        restore(&args, false)?,
        Some(Import::Configure(None))
    ));
    args.external_proxy = false;
    args.domain = Some("new.test".into());
    assert!(
        matches!(prepare_restore(&rt,sys,&args,"https://new.test",&mut checked()?,false)?,
        Some(Import::Configure(Some(request))) if request.domain == "new.test")
    );
    Ok(())
}
