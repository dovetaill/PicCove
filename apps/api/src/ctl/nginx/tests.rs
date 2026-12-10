use super::*;

#[test]
fn expands_http_context_including_nested_server_snippets() -> Result<()> {
    let sys = tempfile::tempdir()?;
    let etc = sys.path().join("etc/nginx");
    let instance = Path::new("/opt/piccove");
    for dir in [
        "sites-enabled",
        "sites-available",
        "snippets",
        "conf.d",
        "http.d",
    ] {
        fs::create_dir_all(etc.join(dir))?;
    }
    let main = etc.join("nginx.conf");
    fs::write(
        &main,
        "events {} stream { server { listen 443; } } http { include http-sites; }",
    )?;
    fs::write(
        etc.join("http-sites"),
        "include /etc/nginx/sites-enabled/*;",
    )?;
    let foreign = etc.join("sites-available/example");
    symlink(
        "/etc/nginx/sites-available/example",
        etc.join("sites-enabled/example"),
    )?;
    fs::write(&foreign,"# server_name fake.test;\nserver { include snippets/port; include snippets/name; location / { set $value 'a;b{#}'; return 302 https://$host${request_uri}; } }")?;
    fs::write(etc.join("snippets/port"), "listen [::]:443 ssl;")?;
    for name in [
        "photos.example.test",
        "*.example.test",
        ".example.test",
        "photos.*",
        "~^.+$",
        "~^(?<host>.+)$",
        r"~^photos\.example\.test$",
    ] {
        fs::write(
            etc.join("snippets/name"),
            format!("server_name other.test {name};"),
        )?;
        let err = site_path(sys.path(), instance, "photos.example.test", None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("snippets/name") && err.contains("--origin"),
            "{err}"
        );
    }
    fs::write(etc.join("snippets/name"), "server_name _ *.another.test;")?;
    let expected = etc.join("sites-enabled/piccove.conf");
    assert_eq!(
        site_path(sys.path(), instance, "photos.example.test", None)?,
        expected
    );
    fs::write(
        etc.join("snippets/name"),
        "server_name photos.example.test;",
    )?;
    fs::write(etc.join("snippets/port"), "listen 127.0.0.1:8080;")?;
    assert_eq!(
        site_path(sys.path(), instance, "photos.example.test", None)?,
        expected
    );
    fs::write(&foreign, "server { server_name photos.example.test; }")?;
    assert!(site_path(sys.path(), instance, "photos.example.test", None).is_err());
    for name in ["conf.d", "http.d"] {
        fs::write(&main, format!("http {{ include {name}/*.conf; }}"))?;
        let target = site_path(sys.path(), Path::new("/srv/photos"), "a.test", None)?;
        assert_eq!(target.parent(), Some(etc.join(name).as_path()));
        assert_eq!(
            target.file_name().unwrap().as_encoded_bytes().len(),
            "piccove-.conf".len() + 12
        );
    }
    fs::write(&main, "http { include nginx.conf; }")?;
    assert!(site_path(sys.path(), instance, "a.test", None).is_err());
    assert!(parse(&main, "http {").is_err());
    Ok(())
}

#[test]
fn streaming_locations_and_shared_external_snippet() -> Result<()> {
    let root = Path::new("/");
    let instance = Path::new("/srv/photographs");
    let domain = "photos.example.test";
    let exposed = site(root, instance, domain, "cert", 18999, true)?;
    assert!(exposed.starts_with("# piccove managed https site v1 dir=/srv/photographs\n"));
    assert!(exposed.contains(&proxy(18999)));
    let container = include_str!("../../../../../deploy/nginx.conf");
    let rule = format!("location {LEGACY_MEDIA} {{");
    assert!(container.find(&rule).unwrap() < container.find("location / {").unwrap());
    let block = container
        .split_once(&rule)
        .unwrap()
        .1
        .split('}')
        .next()
        .unwrap();
    assert!(
        block.contains("rewrite ^/(.*)$ /i/$1 break;")
            && block.contains("proxy_pass http://piccove_api;")
            && block.contains("proxy_buffering off;")
    );
    let servers = parse(Path::new("site.conf"), &exposed)?;
    let tls = servers[1].body.as_deref().unwrap();
    let has = |body: &[Directive], words: &[&str]| body.iter().any(|d| d.words == words);
    assert!(has(tls, &["client_max_body_size", "0"]));
    assert!(has(tls, &["listen", "443", "ssl"]));
    assert!(has(
        tls,
        &[
            "add_header",
            "Strict-Transport-Security",
            "max-age=31536000; includeSubDomains",
            "always"
        ]
    ));
    assert!(has(
        tls,
        &["add_header", "X-Content-Type-Options", "nosniff", "always"]
    ));
    assert!(has(tls, &["ssl_protocols", "TLSv1.2", "TLSv1.3"]));
    for (header, value) in [
        ("Connection", ""),
        ("Host", "$http_host"),
        ("Origin", "$http_origin"),
        ("X-Real-IP", "$remote_addr"),
        ("X-Forwarded-Proto", "https"),
    ] {
        assert!(has(tls, &["proxy_set_header", header, value]));
    }
    for prefix in [
        "/app/admin/settings",
        "/api/v1/storage-oauth/",
        "/api/",
        "/s/",
        "/i/",
        LEGACY_MEDIA,
        "/",
    ] {
        let oauth = prefix == "/api/v1/storage-oauth/";
        let settings_page = prefix == "/app/admin/settings";
        let words = if prefix == LEGACY_MEDIA {
            vec!["location", "~", LEGACY_MEDIA.strip_prefix("~ ").unwrap()]
        } else if oauth {
            vec!["location", "^~", prefix]
        } else if settings_page {
            vec!["location", "=", prefix]
        } else {
            vec!["location", prefix]
        };
        let body = tls
            .iter()
            .find(|d| d.words == words)
            .unwrap()
            .body
            .as_deref()
            .unwrap();
        assert!(has(body, &["proxy_pass", "http://127.0.0.1:18999"]));
        assert_eq!(
            has(body, &["proxy_request_buffering", "off"]),
            prefix == "/api/" || oauth
        );
        assert_eq!(
            has(body, &["access_log", "off"]),
            prefix == "/s/" || oauth || settings_page
        );
        for words in [
            ["proxy_buffering", "off"],
            ["proxy_read_timeout", "3600s"],
            ["proxy_send_timeout", "3600s"],
        ] {
            assert_eq!(has(body, &words), prefix != "/" && !settings_page);
        }
    }
    let preflight = site(root, instance, domain, "cert", 18999, false)?;
    assert!(preflight.contains("return 404;") && !preflight.contains("listen 443"));
    assert!(exposed.contains("return 301 https://photos.example.test$request_uri;"));
    Ok(())
}

#[test]
fn identifies_occupied_ports_by_listening_socket_owner() -> Result<()> {
    let sys = tempfile::tempdir()?;
    let base = sys.path().join("proc");
    fs::create_dir_all(base.join("net"))?;
    fs::create_dir_all(base.join("123/fd"))?;
    fs::write(
        base.join("net/tcp"),
        "header\n0: 00000000:0050 00000000:0000 0A 0:0 0:0 0 0 0 1234\n",
    )?;
    assert!(check_ports(sys.path()).is_err());
    symlink("socket:[1234]", base.join("123/fd/5"))?;
    symlink("/usr/sbin/caddy", base.join("123/exe"))?;
    assert!(check_ports(sys.path())
        .unwrap_err()
        .to_string()
        .contains("caddy"));
    fs::remove_file(base.join("123/exe"))?;
    symlink("/usr/sbin/nginx", base.join("123/exe"))?;
    check_ports(sys.path())
}
