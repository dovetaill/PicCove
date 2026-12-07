use super::media::png;
use super::*;
use std::{
    sync::Barrier,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use totp_rs::{Algorithm, Secret, TOTP};

pub(super) fn shares(site: &Site, db: &Db, owner: &User) -> Result<()> {
    let album = uuid(&owner.send(
        "POST",
        "/albums",
        json!({"name":"<旅行> & 海湾","description":"\"合影\""}),
        201,
    )?)?;
    let bytes = png(12, 10, 50, None)?;
    let image = uuid(&owner.upload(
        &format!("/images?private=true&album_id={album}"),
        &bytes,
        201,
    )?)?;
    let shares = format!("/images/{image}/shares");
    let visitor = site.user();
    visitor.raw("GET", &format!("/i/{image}"), Value::Null, 404)?;
    owner.send(
        "POST",
        &shares,
        json!({"ttl_hours":24,"password":"123"}),
        400,
    )?;
    let share = owner.send(
        "POST",
        &shares,
        json!({
            "forever": true, "max_views": 1, "read_mode": "confirm",
            "password": "image-pass", "allow_download": false
        }),
        201,
    )?;
    let url = path(&share)?;
    ensure!(
        share["has_password"] == true && share["expires_at"].is_null(),
        "带口令分享属性不符"
    );
    visitor.raw("HEAD", &url, Value::Null, 200)?;
    ensure!(
        visitor
            .raw("GET", &url, Value::Null, 200)?
            .text()?
            .contains("密码"),
        "锁定分享未提示口令"
    );
    visitor.raw("POST", &format!("{url}/consume"), Value::Null, 403)?;
    visitor.send(
        "POST",
        &format!("{url}/unlock"),
        json!({"password":"wrong"}),
        403,
    )?;
    visitor.send(
        "POST",
        &format!("{url}/unlock"),
        json!({"password":"image-pass"}),
        204,
    )?;
    ensure!(
        visitor
            .raw("GET", &url, Value::Null, 200)?
            .text()?
            .contains("id=\"view\"")
            && owner.get(&shares)?[0]["view_count"] == 0,
        "预览消耗了阅读次数"
    );
    let consume = format!("{url}/consume");
    visitor.finish(visitor.request("POST", &consume, None)?, 403)?;
    let cookie = visitor.cookie(&url);
    let start = Barrier::new(5);
    let results = thread::scope(|s| -> Result<Vec<_>> {
        let threads: Vec<_> = (0..5)
            .map(|_| {
                s.spawn(|| -> Result<(u16, bytes::Bytes)> {
                    start.wait();
                    let req = site
                        .user()
                        .request("POST", &consume, Some(&site.origin))?
                        .header(header::COOKIE, &cookie);
                    let r = req.send()?;
                    Ok((r.status().as_u16(), r.bytes()?))
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().map_err(|_| anyhow::anyhow!("并发消费线程异常"))?)
            .collect()
    })?;
    ensure!(
        results
            .iter()
            .filter(|(s, b)| *s == 200 && b.as_ref() == bytes)
            .count()
            == 1
            && results.iter().filter(|(s, _)| *s == 404).count() == 4,
        "阅后即焚未原子扣减"
    );
    visitor.raw("GET", &url, Value::Null, 404)?;
    let album_shares = format!("/albums/{album}/shares");
    let gallery = owner.send(
        "POST",
        &album_shares,
        json!({"ttl_hours":24,"max_views":1,"password":"album-pass","allow_download":false}),
        201,
    )?;
    let url = path(&gallery)?;
    let thumb = format!("{url}/thumb/{image}");
    let file = format!("{url}/file/{image}");
    visitor.raw("GET", &thumb, Value::Null, 403)?;
    visitor.send(
        "POST",
        &format!("{url}/unlock"),
        json!({"password":"album-pass"}),
        204,
    )?;
    visitor.raw("HEAD", &url, Value::Null, 200)?;
    let page = visitor.raw("GET", &url, Value::Null, 200)?;
    ensure!(
        page.headers()
            .get("Referrer-Policy")
            .context("相册分享缺少 Referrer-Policy")?
            == "no-referrer",
        "Referrer-Policy 错误"
    );
    let html = page.text()?;
    ensure!(
        html.contains("&lt;旅行&gt; &amp; 海湾")
            && !html.contains("<旅行>")
            && !html.contains("download-zip"),
        "分享页未转义或错误开放下载"
    );
    visitor.raw("GET", &format!("{url}/download-zip"), Value::Null, 403)?;
    visitor.raw("GET", &url, Value::Null, 404)?;
    let preview = visitor.raw("GET", &thumb, Value::Null, 200)?.bytes()?;
    ensure!(
        preview.starts_with(b"RIFF")
            && preview.get(8..12) == Some(b"WEBP")
            && visitor
                .raw("GET", &file, Value::Null, 200)?
                .bytes()?
                .as_ref()
                == bytes,
        "阅读后内联媒体不可读"
    );
    let share_id = uuid(&gallery)?;
    db.sql(&format!(
        "UPDATE album_shares SET last_viewed_at=now()-interval '16 minutes' WHERE id='{share_id}'"
    ))?;
    for url in [&thumb, &file] {
        visitor.raw("GET", url, Value::Null, 404)?;
    }
    let single = owner.send("POST", &shares, json!({"ttl_hours":1}), 201)?;
    let album = owner.send(
        "POST",
        &album_shares,
        json!({"ttl_hours":1,"allow_download":true}),
        201,
    )?;
    visitor.raw(
        "GET",
        &format!("{}/download-zip", path(&album)?),
        Value::Null,
        200,
    )?;
    let active = owner.get("/me/shares")?;
    ensure!(
        active["image_shares"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == single["id"])
            && active["album_shares"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == album["id"]),
        "分享未列出"
    );
    ensure!(
        owner.send("POST", "/me/shares/revoke-all", json!({}), 200)?["revoked"]
            .as_u64()
            .unwrap_or(0)
            >= 2,
        "一键撤销未生效"
    );
    for share in [single, album] {
        visitor.raw("GET", &path(&share)?, Value::Null, 404)?;
    }
    Ok(())
}

pub(super) fn accounts(
    site: &Site,
    db: &Db,
    admin: &User,
    alice: &User,
    bob: &User,
    name: &str,
    owner: &str,
    bob_id: &str,
    admin_id: &str,
) -> Result<()> {
    let password = &site.password;
    let start = alice.send(
        "POST",
        "/me/totp/start",
        json!({"current_password":password}),
        200,
    )?;
    let totp = TOTP::new(
        Algorithm::SHA1,
        6,
        1,
        30,
        Secret::Encoded(field(&start, "secret")?.into()).to_bytes()?,
        Some("PicCove".into()),
        name.into(),
    )?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let codes = alice.send(
        "POST",
        "/me/totp/confirm",
        json!({"current_password":password,"code":totp.generate(now)}),
        200,
    )?["recovery_codes"]
        .clone();
    ensure!(
        codes.as_array().context("缺少恢复码")?.len() == 8
            && alice.get("/me")?["user"]["totp_enabled"] == true,
        "TOTP 未绑定"
    );
    alice.send(
        "POST",
        "/me/tokens",
        json!({"name":"client","current_password":password}),
        400,
    )?;
    // The server accepts the adjacent step. Use an unused code even if confirm crossed a boundary.
    let token_time = (now + totp.step).max(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs());
    let token = alice.send(
        "POST",
        "/me/tokens",
        json!({
            "name": "client", "current_password": password, "code": totp.generate(token_time),
            "default_public": false, "default_scene": "hosting"
        }),
        201,
    )?;
    let raw = field(&token, "token")?;
    let anon = site.user();
    let inspect = anon.finish(
        anon.request("GET", "/tokens/me", None)?.bearer_auth(raw),
        200,
    )?;
    ensure!(
        inspect
            .headers()
            .get(header::CACHE_CONTROL)
            .context("自检缺少缓存控制")?
            == "no-store"
    );
    let info: Value = inspect.json()?;
    ensure!(
        info["token"]["scopes"] == json!(["images:upload"])
            && info["token"]["token_prefix"] == raw[..12]
            && info["token"]["last_used_at"].is_null()
            && info["token"]["rate_limit_per_min"] == 300
            && info["account"]["id"] == owner
            && info["site"]["max_image_bytes"].is_number(),
        "旧签发请求的自检契约不符"
    );
    ensure!(
        alice
            .raw("GET", "/tokens/me", Value::Null, 401)?
            .json::<Value>()?["code"]
            == "token_invalid"
    );
    ensure!(
        anon.finish(anon.request("GET", "/images", None)?.bearer_auth(raw), 403)?
            .json::<Value>()?["code"]
            == "insufficient_scope"
    );
    let data = png(14, 7, 52, None)?;
    let request = || anon.upload_request("/images", &data, "cli.png", "image/png", None);
    let upload: Value = anon.finish(request()?.bearer_auth(raw), 201)?.json()?;
    ensure!(
        upload["is_public"] == false
            && upload["scene"] == "hosting"
            && !alice.get("/me/tokens")?[0]["last_used_at"].is_null(),
        "Token 默认行为或使用时间错误"
    );
    anon.finish(
        anon.request("DELETE", &format!("/images/{}", uuid(&upload)?), None)?
            .bearer_auth(raw),
        403,
    )?;
    alice.finish(
        alice
            .upload_request("/images", &data, "cli.png", "image/png", None)?
            .bearer_auth("pcv_invalid"),
        401,
    )?;
    alice.raw("DELETE", "/me/tokens", Value::Null, 204)?;
    ensure!(
        anon.finish(request()?.bearer_auth(raw), 401)?
            .json::<Value>()?["code"]
            == "token_invalid"
    );
    scoped_tokens(site, db, admin, bob, bob_id, owner)?;
    let regen = alice.send(
        "POST",
        "/me/totp/recovery",
        json!({"current_password":password,"code":codes[0]}),
        200,
    )?["recovery_codes"]
        .clone();
    ensure!(
        regen != codes && regen.as_array().unwrap().len() == 8,
        "恢复码未重新生成"
    );
    alice.raw("POST", "/auth/logout", Value::Null, 204)?;
    alice.send(
        "POST",
        "/auth/login",
        json!({"username":name,"password":password,"code":codes[1]}),
        400,
    )?;
    alice.send(
        "POST",
        "/auth/login",
        json!({"username":name,"password":password,"code":regen[0]}),
        200,
    )?;
    ensure!(
        alice.get("/me/security")?["recovery_remaining"] == 7,
        "恢复码未扣减"
    );
    admin.raw(
        "POST",
        &format!("/admin/users/{admin_id}/reset-2fa"),
        Value::Null,
        400,
    )?;
    admin.raw(
        "POST",
        &format!("/admin/users/{owner}/reset-2fa"),
        Value::Null,
        204,
    )?;
    alice.raw("GET", "/me", Value::Null, 401)?;
    alice.login(name, password, 200)?;
    ensure!(
        alice.get("/me")?["user"]["totp_enabled"] == false,
        "管理重置 TOTP 失败"
    );
    let review = Uuid::new_v4();
    db.sql(&format!("INSERT INTO image_reviews(id,user_id,content_hash,status,reason,hold_public,counted) VALUES('{review}','{bob_id}','{}','blocked','fixture',true,true); UPDATE users SET violation_count=3,content_ban='auto' WHERE id='{bob_id}'","a".repeat(64)))?;
    admin.send(
        "PATCH",
        &format!("/admin/users/{bob_id}/moderation"),
        json!({"reset_violations":true}),
        204,
    )?;
    let user = &bob.get("/me")?["user"];
    ensure!(
        user["violation_count"] == 0
            && user["content_ban"].is_null()
            && db.sql(&format!(
                "SELECT count(*) FROM image_reviews WHERE user_id='{bob_id}' AND counted"
            ))? == "0",
        "违规标记未重置"
    );
    let before = alice.upload("/images", &png(12, 11, 53, None)?, 201)?;
    let url = path(&before)?;
    anon.raw("GET", &url, Value::Null, 200)?;
    admin.raw(
        "DELETE",
        &format!("/admin/users/{admin_id}"),
        Value::Null,
        400,
    )?;
    admin.raw("DELETE", &format!("/admin/users/{owner}"), Value::Null, 409)?;
    admin.raw(
        "DELETE",
        &format!("/admin/users/{owner}?purge_images=true"),
        Value::Null,
        204,
    )?;
    anon.raw("GET", &url, Value::Null, 404)?;
    Ok(())
}

fn scoped_tokens(
    site: &Site,
    db: &Db,
    admin: &User,
    bob: &User,
    bob_id: &str,
    other: &str,
) -> Result<()> {
    let anon = site.user();
    let scopes = piccove_api::account::TOKEN_SCOPES;
    let issued = bob.send(
        "POST",
        "/me/tokens",
        json!({"name":"业务系统", "current_password":site.password,
        "scopes":scopes, "expires_in_days":30, "rate_limit_per_min":10}),
        201,
    )?;
    let raw = field(&issued, "token")?;
    let id = uuid(&issued)?;
    let call = |method: &str, path: &str, body: Value, status| {
        let mut req = anon.request(method, path, None)?.bearer_auth(raw);
        if !body.is_null() {
            req = req.json(&body);
        }
        anon.finish(req, status)
    };
    let info: Value = call("GET", "/tokens/me", Value::Null, 200)?.json()?;
    ensure!(
        info["token"]["scopes"] == json!(scopes)
            && info["token"]["rate_limit_per_min"] == 10
            && info["token"]["expires_at"].is_string()
            && info["account"]["id"] == bob_id
    );
    let album = uuid(&call("POST", "/albums", json!({"name":"中文相册"}), 201)?.json()?)?;
    ensure!(call("GET", "/albums", Value::Null, 200)?
        .json::<Vec<Value>>()?
        .iter()
        .any(|a| a["id"] == album));
    let png = png(16, 9, 62, None)?;
    let upload = || anon.upload_request("/images", &png, "对账.png", "image/png", None);
    let image = uuid(&anon.finish(upload()?.bearer_auth(raw), 201)?.json()?)?;
    let batch = |action: &str| json!({"ids":[image],"action":action,"album_id":album});
    ensure!(
        call("POST", "/images/batch", batch("add_album"), 200)?.json::<Value>()?["processed"] == 1
    );
    for action in ["delete", "move", "visibility", "trash"] {
        ensure!(
            call("POST", "/images/batch", batch(action), 403)?.json::<Value>()?["code"]
                == "insufficient_scope"
        );
    }
    let page: Value = call("GET", &format!("/images?ids={image}"), Value::Null, 200)?.json()?;
    ensure!(page["items"][0]["id"] == image);
    call("POST", &format!("/images/{image}/trash"), Value::Null, 204)?;
    db.sql(&format!("UPDATE rate_limits SET hits=10, expires_at=NOW()+interval '40 seconds' WHERE key='upload:{bob_id}'"))?;
    let limited = anon.finish(upload()?.bearer_auth(raw), 429)?;
    let wait: i64 = limited
        .headers()
        .get(header::RETRY_AFTER)
        .context("缺少 Retry-After")?
        .to_str()?
        .parse()?;
    ensure!((1..=40).contains(&wait) && limited.json::<Value>()?["code"] == "rate_limited");
    let count = || -> Result<i64> {
        items(&admin.get("/admin/users")?)?
            .iter()
            .find(|a| a["user"]["id"] == bob_id)
            .and_then(|a| a["api_tokens_count"].as_i64())
            .context("缺少账号活跃令牌数")
    };
    ensure!(count()? == 1);
    db.sql(&format!(
        "UPDATE api_tokens SET expires_at=NOW()-interval '1 second' WHERE id='{id}'"
    ))?;
    ensure!(
        count()? == 0
            && call("GET", "/tokens/me", Value::Null, 401)?.json::<Value>()?["code"]
                == "token_expired"
    );
    let revoke = format!("/admin/users/{bob_id}/tokens");
    bob.raw("DELETE", &revoke, Value::Null, 403)?;
    admin.raw("DELETE", &revoke, Value::Null, 204)?;
    ensure!(
        call("GET", "/tokens/me", Value::Null, 401)?.json::<Value>()?["code"] == "token_invalid"
    );

    let admin_token = admin.send(
        "POST",
        "/me/tokens",
        json!({"name":"只读对账",
        "current_password":site.password, "scopes":["images:read","images:read"]}),
        201,
    )?;
    ensure!(admin_token["scopes"] == json!(["images:read"]));
    let admin_raw = field(&admin_token, "token")?;
    for path in [
        "/images?all=true".to_string(),
        format!("/images?user_id={other}"),
    ] {
        anon.finish(
            anon.request("GET", &path, None)?.bearer_auth(admin_raw),
            403,
        )?;
    }
    admin.raw(
        "DELETE",
        &format!("/me/tokens/{}", uuid(&admin_token)?),
        Value::Null,
        204,
    )?;
    Ok(())
}
