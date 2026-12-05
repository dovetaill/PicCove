use super::media::png;
use super::*;
use piccove_api::package::digest_reader;
use std::{io::Write, net::TcpStream, time::Instant};

pub(super) fn contracts(site: &Site, db: &Db, alice: &User, bob: &User, owner: &str) -> Result<()> {
    let anon = site.user();
    let album = alice.send(
        "POST",
        "/albums",
        json!({"name":"旅行","description":"说明"}),
        201,
    )?;
    let id = uuid(&album)?;
    ensure!(
        album.as_object().unwrap().len() == 3 && bob.get("/albums")? == json!([]),
        "相册创建或租户隔离错误"
    );
    anon.raw("GET", "/albums", Value::Null, 401)?;
    let summary = || -> Result<Value> {
        Ok(alice
            .get("/albums")?
            .as_array()
            .context("缺少相册列表")?
            .iter()
            .find(|a| a["id"] == id)
            .context("相册消失")?
            .clone())
    };
    let counts = |n: i32, cover: Value| -> Result<()> {
        let info = summary()?;
        ensure!(
            info["image_count"] == n && info["cover_id"] == cover,
            "相册计数/封面错误 {info}"
        );
        Ok(())
    };
    counts(0, Value::Null)?;
    let upload = format!("/images?album_id={id}");
    let bytes = png(8, 7, 1, None)?;
    let public = uuid(&alice.upload(&upload, &bytes, 201)?)?;
    let private =
        uuid(&alice.upload(&format!("{upload}&private=true"), &png(8, 7, 2, None)?, 201)?)?;
    counts(2, json!(private))?;
    let thumb = format!("/images/{private}/thumbnail");
    let preview = alice.raw("GET", &thumb, Value::Null, 200)?.bytes()?;
    ensure!(
        preview.starts_with(b"RIFF") && preview.get(8..12) == Some(b"WEBP"),
        "私有封面数据错误"
    );
    for visitor in [&anon, bob] {
        visitor.raw("GET", &thumb, Value::Null, 404)?;
    }
    let ids = format!("/images?ids={public},{private}");
    ensure!(
        items(&alice.get(&ids)?)?.len() == 2 && items(&bob.get(&ids)?)?.is_empty(),
        "批量图片归属错误"
    );
    bob.raw("GET", &format!("{ids}&all=true"), Value::Null, 403)?;
    alice.raw("GET", "/images?ids=invalid", Value::Null, 400)?;
    let hash = digest_reader(bytes.as_slice())?;
    ensure!(
        db.sql(&format!(
            "SELECT content_hash FROM images WHERE id='{public}'"
        ))? == hash,
        "数据库内容摘要不同"
    );
    let lookup = format!("/images?content_hash={hash}");
    ensure!(
        alice.get(&format!("{lookup}&expected_user_id={owner}"))?["items"][0]["id"] == public
            && items(&bob.get(&lookup)?)?.is_empty(),
        "哈希对账或租户隔离错误"
    );
    alice.raw("GET", "/images?content_hash=bad", Value::Null, 400)?;
    bob.raw(
        "GET",
        &format!("{lookup}&expected_user_id={owner}"),
        Value::Null,
        409,
    )?;
    bob.upload(&format!("/images?expected_user_id={owner}"), &bytes, 409)?;
    for (image, state, hold, cover) in [
        (&private, "blocked", false, json!(public)),
        (&public, "review", false, Value::Null),
        (&private, "pending", true, json!(private)),
    ] {
        db.sql(&format!("UPDATE images SET moderation_status='{state}',moderation_hold={hold} WHERE id='{image}'"))?;
        counts(2, cover)?;
    }
    alice.raw("GET", &thumb, Value::Null, 200)?;
    db.sql(&format!(
        "UPDATE images SET deleted_at=now() WHERE id='{private}'"
    ))?;
    counts(1, Value::Null)?;
    ensure!(
        !alice.get(&format!("/images?ids={private}"))?["items"][0]["deleted_at"].is_null(),
        "软删状态未返回"
    );
    db.sql(&format!("UPDATE images SET deleted_at=NULL,moderation_status='passed',moderation_hold=false WHERE id IN ('{private}','{public}')"))?;
    {
        let url = Url::parse(&site.base)?;
        let mut pending = TcpStream::connect(("127.0.0.1", url.port_or_known_default().unwrap()))?;
        write!(pending,"POST /api/v1/images HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nCookie: {}\r\nContent-Type: multipart/form-data; boundary=album-test\r\nContent-Length: 10000\r\n\r\n--album-test\r\n",&site.base[7..],site.origin,alice.cookie("/api/v1/images"))?;
        std::thread::sleep(Duration::from_millis(200));
        ensure!(
            items(&alice.get("/images")?)?.len() == 2,
            "悬挂上传阻塞普通列表"
        );
        let start = Instant::now();
        alice.raw("GET", &lookup, Value::Null, 503)?;
        ensure!(
            start.elapsed() < Duration::from_secs(13),
            "上传对账超时超出契约"
        );
    }
    let mut levels = vec![id.clone()];
    for depth in 2..=5 {
        let parent = levels.last().unwrap();
        let level = alice.send(
            "POST",
            "/albums",
            json!({"name":format!("第{depth}级"),"parent_id":parent}),
            201,
        )?;
        ensure!(level["parent_id"] == *parent, "父相册不符");
        levels.push(uuid(&level)?);
    }
    alice.send(
        "POST",
        "/albums",
        json!({"name":"过深","parent_id":levels[4]}),
        400,
    )?;
    for parent in [&id, &levels[3]] {
        alice.send(
            "PATCH",
            &format!("/albums/{id}"),
            json!({"name":"旅行","parent_id":parent}),
            400,
        )?;
    }
    let foreign = bob.send("POST", "/albums", json!({"name":"其他用户"}), 201)?;
    alice.send(
        "POST",
        "/albums",
        json!({"name":"其他用户的子相册","parent_id":foreign["id"]}),
        400,
    )?;
    bob.raw("DELETE", &format!("/albums/{id}"), Value::Null, 404)?;
    alice.raw(
        "DELETE",
        &format!("/albums/{}", levels[1]),
        Value::Null,
        204,
    )?;
    let albums = alice.get("/albums")?;
    ensure!(
        albums
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == levels[2] && a["parent_id"] == id),
        "删除后子相册未提升"
    );
    alice.raw("DELETE", &format!("/albums/{id}"), Value::Null, 204)?;
    ensure!(
        items(&alice.get(&ids)?)?
            .iter()
            .all(|i| i["album_id"].is_null()),
        "删除相册未保留图片"
    );
    Ok(())
}
