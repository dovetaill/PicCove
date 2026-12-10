use super::*;
use std::sync::Mutex;

#[test]
fn credentials_accept_ini_and_plain_token_and_reject_links() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("credentials");
    for text in [
        "a_B-1\n",
        " # credential\n dns_cloudflare_api_token = 'a_B-1' # token\n",
    ] {
        atomic_write(&file, 0o600, |f| Ok(f.write_all(text.as_bytes())?))?;
        assert_eq!(
            token(std::str::from_utf8(&acme::read_secret(&file)?)?)?,
            "a_B-1"
        );
    }
    for text in [
        "",
        "token\nanother",
        "wrong = secret",
        "dns_cloudflare_api_token = \"x",
        "foo bar",
    ] {
        assert!(token(text).is_err());
    }
    symlink(&file, temp.path().join("link"))?;
    assert!(acme::read_secret(&temp.path().join("link")).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o400))?;
    assert!(acme::read_secret(&file).is_ok());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640))?;
    assert!(acme::read_secret(&file).is_err());
    // User-supplied 0644/0640 file is accepted by read_input_file and auto-tightened to 0600.
    assert_eq!(
        token(std::str::from_utf8(&read_input_file(&file)?)?)?,
        "a_B-1"
    );
    assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o600);
    assert!(read_input_file(&temp.path().join("link")).is_err());

    // Direct token paste and file path resolution share parse_input.
    assert_eq!(
        parse_input("fixture_token_alpha_1234567890")?,
        "fixture_token_alpha_1234567890"
    );
    assert_eq!(
        parse_input("dns_cloudflare_api_token = fixture_direct_123")?,
        "fixture_direct_123"
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    assert_eq!(parse_input(file.to_str().unwrap())?, "a_B-1");
    assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o600);
    assert!(parse_input("/nonexistent/cloudflare.ini")
        .unwrap_err()
        .to_string()
        .contains("未找到凭据文件"));
    assert!(parse_input("invalid token with spaces").is_err());
    assert_eq!(mask("fixture_token_alpha_1234567890"), "fixtu****7890");
    Ok(())
}

#[tokio::test]
async fn zone_discovery_txt_propagation_and_cleanup_by_created_id() -> Result<()> {
    #[derive(Default)]
    struct Api {
        records: BTreeMap<String, Value>,
        deleted: Vec<String>,
        lose_response: bool,
    }
    let state = Arc::new(Mutex::new(Api::default()));
    state
        .lock()
        .unwrap()
        .records
        .insert("foreign".into(), json!({"content":"same TXT"}));
    let mock: MockApi = Arc::new({
        let state = state.clone();
        move |r| {
            let mut api = state.lock().unwrap();
            let path = r.url().path();
            let query = r.url().query_pairs().collect::<BTreeMap<_, _>>();
            let result = if r.url().host_str() != Some("api.cloudflare.com") {
                assert!(r.headers().get("Authorization").is_none());
                assert_eq!(query["name"], "_acme-challenge.sub.example.test");
                json!({"Status":0,"Answer":[{"type":5,"data":"alias"},{"type":16,"data":"\"same TXT\""}]})
            } else {
                assert_eq!(r.headers()["Authorization"], "Bearer fixture-token");
                let payload = match (
                    r.method().as_str(),
                    path.strip_prefix("/client/v4").unwrap(),
                ) {
                    ("GET", "/zones") => {
                        assert_eq!(query["status"], "active");
                        if query["name"] == "example.test" {
                            json!([{"id":"zone-id"}])
                        } else {
                            json!([])
                        }
                    }
                    ("POST", "/zones/zone-id/dns_records") => {
                        let body: Value =
                            serde_json::from_slice(r.body().unwrap().as_bytes().unwrap())?;
                        assert_eq!(body["name"], "_acme-challenge.sub.example.test");
                        assert_eq!(body["type"], "TXT");
                        assert_eq!(body["content"], "same TXT");
                        let id = format!("new-{}", api.deleted.len());
                        api.records.insert(id.clone(), body);
                        ensure!(!api.lose_response, "POST response disconnected");
                        json!({"id":id})
                    }
                    ("GET", "/zones/zone-id/dns_records") => {
                        let mut matched = Vec::new();
                        for (id, body) in &api.records {
                            if body["comment"] == query["comment.exact"].as_ref() {
                                let mut row = body.clone();
                                row["id"] = json!(id);
                                matched.push(row);
                            }
                        }
                        json!(matched)
                    }
                    ("DELETE", path) => {
                        let id = path.strip_prefix("/zones/zone-id/dns_records/").unwrap();
                        assert_ne!(id, "foreign");
                        assert!(api.records.remove(id).is_some());
                        api.deleted.push(id.into());
                        json!({"id":id})
                    }
                    other => panic!("unexpected API request {other:?}"),
                };
                json!({"success":true,"result":payload})
            };
            Ok(reqwest::Response::from(
                axum::http::Response::builder()
                    .status(200)
                    .body(result.to_string())?,
            ))
        }
    });
    for (explicit, lost) in [(true, false), (false, false), (false, true)] {
        let mut dns = Challenge {
            client: client()?,
            base: API.into(),
            token: "fixture-token".into(),
            record: None,
            mock: Some(mock.clone()),
        };
        state.lock().unwrap().lose_response = lost;
        let result = dns.present("sub.example.test", "same TXT").await;
        assert_eq!(result.is_err(), lost);
        if explicit {
            dns.propagation("sub.example.test", "same TXT").await?;
            dns.clear().await?;
        }
        drop(dns);
        assert_eq!(state.lock().unwrap().records.len(), 1);
    }
    assert_eq!(state.lock().unwrap().deleted, ["new-0", "new-1", "new-2"]);
    Ok(())
}
