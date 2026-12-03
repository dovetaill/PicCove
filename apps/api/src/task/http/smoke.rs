use super::media::png;
use super::*;

pub(super) fn contracts(site: &Site) -> Result<()> {
    let anon = site.user();
    let admin = site.user();
    let password = &site.password;
    let settings = anon.get("/settings")?;
    ensure!(
        settings["registration_open"] == false && settings["private_images"] == true,
        "新安装的注册或隐私设置错误"
    );
    let register = |name: &str, status: u16| {
        anon.send(
            "POST",
            "/auth/register",
            json!({"username":name,"password":password}),
            status,
        )
    };
    register("closed", 403)?;
    anon.raw("GET", "/images", Value::Null, 401)?;
    anon.upload("/images", &png(2, 3, 1, None)?, 401)?;
    admin.login("admin", password, 200)?;
    let enable = json!({"registration_open":true});
    admin.finish(
        admin
            .request("PATCH", "/settings", Some("https://untrusted.example"))?
            .json(&enable),
        403,
    )?;
    let (alice, aid) = site.account(&admin, "alice")?;
    let (bob, _) = site.account(&admin, "bobby")?;
    for endpoint in [
        "/admin/users",
        "/storage-locations",
        "/admin/system",
        "/images?all=true",
    ] {
        alice.raw("GET", endpoint, Value::Null, 403)?;
    }
    for endpoint in ["/admin/system", "/storage-locations"] {
        anon.raw("GET", endpoint, Value::Null, 401)?;
    }
    alice.raw("POST", "/admin/system/restart", Value::Null, 403)?;
    alice.send(
        "POST",
        "/storage-locations",
        json!({"path":"/data/uploads"}),
        403,
    )?;
    for path in ["../bad", "/does-not-exist-piccove-test", "/data"] {
        admin.send("POST", "/storage-locations", json!({"path":path}), 400)?;
    }
    process::wait_for("管理服务连接", Duration::from_secs(10), || {
        let system = admin.get("/admin/system")?;
        ensure!(system["version"].is_string(), "管理 API 缺少版本");
        Ok((!system["manager"].is_null()).then_some(()))
    })?;
    let locations = admin.get("/storage-locations")?;
    ensure!(
        items(&locations)?.len() == 1
            && locations["items"][0]["path"] == "/data/uploads"
            && locations["items"][0]["default"] == true,
        "初始存储位置错误"
    );
    alice.send("PATCH", "/settings", enable.clone(), 403)?;
    admin.send("PATCH", "/settings", enable, 204)?;
    register("publicuser", 201)?;
    admin.send(
        "PATCH",
        "/settings",
        json!({"registration_open":false}),
        204,
    )?;
    register("closedagain", 403)?;
    site.user().login("publicuser", password, 200)?;
    alice.upload("/images", b"not an image", 400)?;
    alice.upload("/images", &png(4, 4, 2, None)?[..40], 400)?;
    let limit = settings["max_image_bytes"]
        .as_u64()
        .context("缺少上传上限")?;
    alice.upload("/images", &vec![0; usize::try_from(limit)? + 1], 400)?;
    let pixels = png(1000, 1000, 3, None)?;
    let image = alice.upload("/images", &pixels, 201)?;
    let id = uuid(&image)?;
    let duplicate = alice.upload("/images?private=true", &pixels, 200)?;
    ensure!(
        duplicate["duplicate"] == true
            && duplicate["id"] == id
            && duplicate["url"] == image["url"]
            && duplicate["is_public"] == true,
        "公开图片去重错误"
    );
    let other = uuid(&bob.upload("/images", &pixels, 201)?)?;
    ensure!(other != id, "跨租户错误去重");
    bob.raw("DELETE", &format!("/images/{other}"), Value::Null, 204)?;
    let dated = path(&image)?;
    let parts: Vec<_> = dated.split('/').collect();
    ensure!(
        parts.len() == 6
            && parts[1] == "i"
            && parts[2].len() == 4
            && parts[3].len() == 2
            && parts[4].len() == 2
            && parts[5] == format!("{id}.png"),
        "日期外链错误"
    );
    let public = format!("/i/{id}");
    for link in [&dated, &public] {
        ensure!(
            anon.raw("GET", link, Value::Null, 200)?.bytes()?.as_ref() == pixels,
            "外链原图不完整"
        );
    }
    let private_bytes = png(8, 10, 4, None)?;
    let private = alice.upload("/images?private=true", &private_bytes, 201)?;
    let dupe = alice.upload("/images", &private_bytes, 200)?;
    ensure!(
        private["is_public"] == false && dupe["id"] == private["id"] && dupe["is_public"] == false,
        "私有图片去重错误"
    );
    let pid = uuid(&private)?;
    let private_url = format!("/i/{pid}");
    let visibility = format!("/images/{pid}/visibility");
    for who in [&anon, &bob] {
        who.raw("GET", &private_url, Value::Null, 404)?;
    }
    for who in [&alice, &admin] {
        ensure!(
            who.raw("GET", &private_url, Value::Null, 200)?
                .bytes()?
                .as_ref()
                == private_bytes,
            "私有图读取错误"
        );
    }
    bob.send("PATCH", &visibility, json!({"is_public":true}), 404)?;
    alice.finish(
        alice
            .request("PATCH", &visibility, Some("https://untrusted.example"))?
            .json(&json!({"is_public":true})),
        403,
    )?;
    for visible in [true, false] {
        alice.send("PATCH", &visibility, json!({"is_public":visible}), 204)?;
        anon.raw(
            "GET",
            &private_url,
            Value::Null,
            if visible { 200 } else { 404 },
        )?;
    }
    alice.raw("DELETE", &format!("/images/{pid}"), Value::Null, 204)?;
    let item = format!("/images/{id}");
    bob.raw("DELETE", &item, Value::Null, 404)?;
    bob.send("PATCH", &item, json!({"original_name":"renamed.png"}), 404)?;
    ensure!(
        items(&bob.get("/images")?)?.is_empty() && alice.get("/me")?["used_bytes"] == pixels.len(),
        "租户列表或配额错误"
    );
    let album = uuid(&alice.send("POST", "/albums", json!({"name":"旅行"}), 201)?)?;
    let foreign = uuid(&bob.send("POST", "/albums", json!({"name":"其他用户"}), 201)?)?;
    for (target, status) in [(&foreign, 404), (&album, 204)] {
        alice.send(
            "PATCH",
            &item,
            json!({"original_name":"renamed.png","album_id":target}),
            status,
        )?;
    }
    ensure!(
        alice.get(&format!("/images?album_id={album}"))?["items"][0]["url"] == image["url"],
        "移动图片改变了外链"
    );
    bob.raw("DELETE", &format!("/albums/{album}"), Value::Null, 404)?;
    alice.raw("DELETE", &format!("/albums/{album}"), Value::Null, 204)?;
    ensure!(
        alice.get("/images")?["items"][0]["album_id"].is_null(),
        "相册删除未释放图片"
    );
    let account = format!("/admin/users/{aid}");
    admin.send(
        "PATCH",
        &account,
        json!({"quota_bytes":pixels.len(),"disabled":false}),
        204,
    )?;
    alice.upload("/images", &png(5, 4, 5, None)?, 400)?;
    ensure!(
        alice.upload("/images", &pixels, 200)?["id"] == id,
        "配额已满时去重错误"
    );
    admin.send(
        "PATCH",
        &account,
        json!({"quota_bytes":1073741824,"disabled":true}),
        204,
    )?;
    alice.raw("GET", "/me", Value::Null, 401)?;
    site.user().login("alice", password, 401)?;
    anon.raw("GET", &public, Value::Null, 200)?;
    let replacement = "replacement-password";
    admin.send(
        "PATCH",
        &account,
        json!({"quota_bytes":1073741824,"disabled":false,"password":replacement}),
        204,
    )?;
    alice.login("alice", replacement, 200)?;
    alice.send(
        "POST",
        "/me/password",
        json!({"current_password":"wrong-password","password":password}),
        401,
    )?;
    alice.send(
        "POST",
        "/me/password",
        json!({"current_password":replacement,"password":password}),
        204,
    )?;
    alice.raw("GET", "/me", Value::Null, 401)?;
    alice.login("alice", password, 200)?;
    admin.raw("DELETE", &item, Value::Null, 204)?;
    for link in [&public, &dated, &format!("/images/{id}/thumbnail")] {
        anon.raw("GET", link, Value::Null, 404)?;
    }
    ensure!(alice.get("/me")?["used_bytes"] == 0, "删除图片未释放配额");
    let kept_bytes = png(20, 20, 6, None)?;
    let kept = bob.upload("/images", &kept_bytes, 201)?;
    bob.raw("POST", "/auth/logout", Value::Null, 204)?;
    bob.raw("GET", "/me", Value::Null, 401)?;
    for i in 0..21 {
        let res = anon
            .request("POST", "/auth/login", Some(&site.origin))?
            .json(&json!({"username":format!("missing-{i}"),"password":password}))
            .send()?;
        if res.status().as_u16() == 429 {
            let image = crate::task::smoke::BackupImage {
                path: path(&kept)?,
                sha256: piccove_api::package::digest_reader(kept_bytes.as_slice())?,
            };
            println!("{}", serde_json::to_string(&image)?);
            return Ok(());
        }
        ensure!(
            res.status().as_u16() == 401,
            "登录限流前返回 {}",
            res.status()
        );
    }
    anyhow::bail!("登录限流未返回 429")
}
