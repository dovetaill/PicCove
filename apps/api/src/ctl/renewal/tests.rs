use super::*;

#[test]
fn per_instance_timer_and_openrc_daemon_parse_custom_directory() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path();
    fs::create_dir_all(root.join("run/systemd/system"))?;
    let custom = Path::new("/srv/photo store");
    for instance in [Path::new("/opt/piccove"), custom] {
        let units = Schedule::new(root, instance)?;
        assert_eq!(
            units.name,
            format!("piccove-cert-renew{}", https::suffix(instance))
        );
        let service = &units.files[0].1;
        assert!(service.contains("Type=oneshot"));
        assert!(service.contains(&format!(
            "ExecStart=\"{}/bin/piccovectl\" cert-renew --directory \"{}\"",
            instance.display(),
            instance.display()
        )));
        let timer = &units.files[1].1;
        for setting in [
            "OnCalendar=*-*-* 00/12:00:00",
            "RandomizedDelaySec=1800",
            "Persistent=true",
        ] {
            assert!(timer.contains(setting));
        }
    }
    fs::remove_dir(root.join("run/systemd/system"))?;
    fs::create_dir_all(root.join("run/openrc"))?;
    fs::create_dir_all(root.join("sbin"))?;
    fs::write(root.join("run/openrc/softlevel"), "default")?;
    fs::write(root.join("sbin/openrc-run"), "")?;
    let instance = Path::new("/srv/photo '$dir% store");
    let schedule = Schedule::new(root, instance)?;
    let script = &schedule.files[0].1;
    let command=format!("{script}\nprintf '%s\\n' \"$supervisor\"\neval 'set -- ' \"$command\" \"$command_args\"\nprintf '%s\\n' \"$@\"");
    let out = Command::new("/bin/sh")
        .env_clear()
        .args(["-c", &command])
        .output()?;
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)?,
        format!(
            "supervise-daemon\n{}/bin/piccovectl\ncert-renew\n--daemon\n--directory\n{}\n",
            instance.display(),
            instance.display()
        )
    );
    assert!(schedule.files[0].0.starts_with(root.join("etc/init.d")));
    Ok(())
}
