use super::*;
use image::{
    codecs::{gif::GifEncoder, png::PngEncoder},
    ExtendedColorType, Frame, GenericImageView, ImageEncoder, RgbImage, Rgba, RgbaImage,
};
use piccove_api::package::digest_reader;
use std::collections::BTreeSet;

pub(super) fn png(w: u32, h: u32, seed: u8, exif: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let image = RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([seed.wrapping_add(x as u8), y as u8, seed])
    });
    let mut bytes = Vec::new();
    let mut encoder = PngEncoder::new(&mut bytes);
    if let Some(exif) = exif {
        encoder.set_exif_metadata(exif)?;
    }
    encoder.write_image(image.as_raw(), w, h, ExtendedColorType::Rgb8)?;
    Ok(bytes)
}

// Big-endian TIFF. The root IFD references camera and GPS IFDs; long field values
// follow the three directories. Offsets are relative to the start of the TIFF header.
pub(super) fn exif() -> Vec<u8> {
    fn field(buf: &mut Vec<u8>, offset: usize, tag: u16, kind: u16, count: u32, data: &[u8]) {
        let value = if data.len() > 4 {
            let pos = (buf.len() as u32).to_be_bytes();
            buf.extend(data);
            pos
        } else {
            let mut inline = [0u8; 4];
            inline[..data.len()].copy_from_slice(data);
            inline
        };
        let entry = &mut buf[offset..offset + 12];
        entry[..2].copy_from_slice(&tag.to_be_bytes());
        entry[2..4].copy_from_slice(&kind.to_be_bytes());
        entry[4..8].copy_from_slice(&count.to_be_bytes());
        entry[8..].copy_from_slice(&value);
    }
    let root = 8;
    let camera = root + 2 + 4 * 12 + 4;
    let gps = camera + 2 + 6 * 12 + 4;
    let mut buf = vec![0; gps + 2 + 4 * 12 + 4];
    buf[..8].copy_from_slice(b"MM\x00*\x00\x00\x00\x08");
    for (at, count) in [(root, 4u16), (camera, 6), (gps, 4)] {
        buf[at..at + 2].copy_from_slice(&count.to_be_bytes());
    }
    let root = root + 2;
    field(&mut buf, root, 0x010f, 2, 5, b"Sony\0");
    field(&mut buf, root + 12, 0x0110, 2, 10, b"ILCE-7RM5\0");
    field(
        &mut buf,
        root + 24,
        0x8769,
        4,
        1,
        &(camera as u32).to_be_bytes(),
    );
    field(
        &mut buf,
        root + 36,
        0x8825,
        4,
        1,
        &(gps as u32).to_be_bytes(),
    );
    let camera = camera + 2;
    for (i, tag, n, d) in [
        (0, 0x829a, 1u32, 250u32),
        (1, 0x829d, 28, 10),
        (3, 0x920a, 50, 1),
    ] {
        field(
            &mut buf,
            camera + i * 12,
            tag,
            5,
            1,
            &[n.to_be_bytes(), d.to_be_bytes()].concat(),
        );
    }
    field(&mut buf, camera + 24, 0x8827, 3, 1, &400u16.to_be_bytes());
    field(&mut buf, camera + 48, 0xa405, 3, 1, &50u16.to_be_bytes());
    let lens = b"FE 24-70mm F2.8 GM II\0";
    field(&mut buf, camera + 60, 0xa434, 2, lens.len() as u32, lens);
    let gps = gps + 2;
    for (i, reference, coords) in [(0, b"N\0", [31u32, 13, 48]), (2, b"E\0", [121, 28, 26])] {
        field(&mut buf, gps + i * 12, i as u16 + 1, 2, 2, reference);
        let data: Vec<_> = coords
            .into_iter()
            .flat_map(|n| [n.to_be_bytes(), 1u32.to_be_bytes()].concat())
            .collect();
        field(&mut buf, gps + (i + 1) * 12, i as u16 + 2, 5, 3, &data);
    }
    buf
}

fn recycled(user: &User, site: &Site, admin: &User, album: &str) -> Result<(String, Vec<u8>)> {
    let anon = site.user();
    ensure!(
        anon.get("/settings")?["trash_retention_days"] == 30,
        "默认回收期不是 30 天"
    );
    for days in [0, 366, 15, 30] {
        admin.send(
            "PATCH",
            "/settings",
            json!({"trash_retention_days":days}),
            if days == 0 || days == 366 { 400 } else { 204 },
        )?;
        if days == 15 {
            ensure!(
                anon.get("/settings")?["trash_retention_days"] == 15,
                "保留期更新未生效"
            );
        }
    }
    let bytes = png(16, 12, 21, None)?;
    let img = user.upload(&format!("/images?album_id={album}"), &bytes, 201)?;
    let id = uuid(&img)?;
    let used = user.get("/me")?["used_bytes"].clone();
    for expected in [204, 404] {
        user.send("POST", &format!("/images/{id}/trash"), json!({}), expected)?;
    }
    let page = user.get("/trash")?;
    let trashed = &page["items"][0];
    let timestamp =
        |key| -> Result<_> { Ok(chrono::DateTime::parse_from_rfc3339(field(trashed, key)?)?) };
    ensure!(
        page["total"] == 1
            && page["trash_bytes"] == img["size_bytes"]
            && page["items"][0]["id"] == id
            && timestamp("purge_at")? - timestamp("trashed_at")? == chrono::Duration::days(30),
        "回收站清单错误"
    );
    ensure!(
        user.get("/me")?["used_bytes"] == used
            && items(&user.get(&format!("/images?album_id={album}"))?)?.is_empty(),
        "软删未隔离图片或错误退还配额"
    );
    anon.raw("GET", &path(&img)?, Value::Null, 404)?;
    user.raw("GET", &path(&img)?, Value::Null, 404)?;
    let thumb = format!("/images/{id}/thumbnail");
    anon.raw("GET", &thumb, Value::Null, 404)?;
    let preview = user.raw("GET", &thumb, Value::Null, 200)?.bytes()?;
    ensure!(
        preview.starts_with(b"RIFF") && preview.get(8..12) == Some(b"WEBP"),
        "回收站无法预览"
    );
    ensure!(
        user.send("POST", "/trash/restore", json!({"ids":[id]}), 200)?
            == json!({"processed":1,"skipped":0})
            && user.get("/trash")?["total"] == 0,
        "恢复失败"
    );
    ensure!(
        anon.raw("GET", &path(&img)?, Value::Null, 200)?
            .bytes()?
            .as_ref()
            == bytes,
        "恢复后原图错误"
    );
    let mut ids = Vec::new();
    for seed in [22, 23] {
        ids.push(uuid(&user.upload(
            "/images",
            &png(8, 6, seed, None)?,
            201,
        )?)?);
    }
    ensure!(
        user.send(
            "POST",
            "/images/batch",
            json!({"action":"trash","ids":ids}),
            200
        )?["processed"]
            == 2,
        "批量软删失败"
    );
    ensure!(
        user.send("POST", "/trash/purge", json!({"ids":[ids[0]]}), 200)?["processed"] == 1,
        "彻底删除失败"
    );
    ensure!(
        user.send("DELETE", "/trash", Value::Null, 200)?["deleted"] == 1
            && user.get("/trash")?["total"] == 0
            && user.get("/me")?["used_bytes"] == used,
        "清空回收站/配额错误"
    );
    Ok((id, bytes))
}

// Verify both directory records and the STORE member contents in memory.
fn zip(response: Response, expected: &[&[u8]]) -> Result<()> {
    ensure!(
        response.headers()[header::CONTENT_TYPE] == "application/zip"
            && response.headers()["x-accel-buffering"] == "no",
        "ZIP 未返回流式响应"
    );
    let bytes = response.bytes()?;
    let u16at = |at: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(bytes.get(at..at + 2).context("ZIP 截断")?.try_into()?) as usize)
    };
    let u32at = |at: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            bytes.get(at..at + 4).context("ZIP 截断")?.try_into()?,
        ))
    };
    let end = bytes.len().checked_sub(22).context("缺少 ZIP 目录尾")?;
    ensure!(
        u32at(end)? == 0x06054b50 && u16at(end + 10)? == expected.len(),
        "ZIP 文件数错误"
    );
    let mut dir = u32at(end + 16)? as usize;
    ensure!(
        dir + u32at(end + 12)? as usize == end,
        "ZIP 中央目录长度错误"
    );
    let mut payloads = BTreeSet::new();
    let mut names = BTreeSet::new();
    for _ in expected {
        ensure!(
            u32at(dir)? == 0x02014b50 && u16at(dir + 8)? == 0x0800 && u16at(dir + 10)? == 0,
            "ZIP 中央目录不是 UTF-8 STORE"
        );
        let size = u32at(dir + 24)? as usize;
        let local = u32at(dir + 42)? as usize;
        ensure!(
            u32at(local)? == 0x04034b50
                && u16at(local + 6)? == 0x0800
                && u16at(local + 8)? == 0
                && u32at(local + 18)? as usize == size
                && u32at(local + 22)? as usize == size,
            "ZIP 本地头大小/标志错误"
        );
        let name_len = u16at(dir + 28)?;
        let name = bytes
            .get(dir + 46..dir + 46 + name_len)
            .context("ZIP 文件名截断")?;
        ensure!(
            u16at(local + 26)? == name_len
                && bytes.get(local + 30..local + 30 + name_len) == Some(name),
            "ZIP 文件名错误"
        );
        names.insert(std::str::from_utf8(name)?);
        let pos = local + 30 + name_len + u16at(local + 28)?;
        let data = bytes.get(pos..pos + size).context("ZIP 内容截断")?;
        let mut crc = flate2::Crc::new();
        crc.update(data);
        ensure!(
            crc.sum() == u32at(local + 14)? && crc.sum() == u32at(dir + 16)?,
            "ZIP 成员 CRC32 不符"
        );
        payloads.insert(data);
        dir += 46 + name_len + u16at(dir + 30)? + u16at(dir + 32)?;
    }
    ensure!(
        dir == end
            && names == BTreeSet::from(["photo.png", "photo (2).png"])
            && payloads == expected.iter().copied().collect(),
        "ZIP 的文件名或内容不符"
    );
    Ok(())
}

pub(super) fn contracts(site: &Site, db: &Db, admin: &User, user: &User, bob: &User) -> Result<()> {
    let a = uuid(&user.send("POST", "/albums", json!({"name":"主相册"}), 201)?)?;
    let b = uuid(&user.send("POST", "/albums", json!({"name":"副相册"}), 201)?)?;
    let (id, first) = recycled(user, site, admin, &a)?;
    let item = format!("/images/{id}");
    user.send(
        "PATCH",
        &item,
        json!({"album_ids":[a,b],"scene":"album"}),
        204,
    )?;
    for album in [&a, &b] {
        ensure!(
            user.get(&format!("/images?album_id={album}"))?["items"][0]["id"] == id,
            "多对多相册缺少图片"
        );
    }
    let second = png(14, 14, 24, None)?;
    let other =
        uuid(&user.upload(&format!("/images?album_id={b}&scene=hosting"), &second, 201)?)?;
    for (scene, yes, no) in [("hosting", &other, &id), ("album", &id, &other)] {
        let page = user.get(&format!("/images?scene={scene}"))?;
        ensure!(
            items(&page)?.iter().any(|i| i["id"] == *yes)
                && items(&page)?.iter().all(|i| i["id"] != *no),
            "场景 {scene} 未隔离"
        );
    }
    user.send("PATCH", &item, json!({"scene":"both"}), 204)?;
    for scene in ["hosting", "album"] {
        ensure!(
            items(&user.get(&format!("/images?scene={scene}"))?)?
                .iter()
                .any(|i| i["id"] == id),
            "both 场景缺失"
        );
    }
    user.raw("DELETE", &format!("/albums/{a}"), Value::Null, 204)?;
    ensure!(
        user.get(&format!("/images?ids={id}"))?["items"][0]["album_id"] == b,
        "主相册未提升"
    );
    let payloads = [first.as_slice(), second.as_slice()];
    zip(
        user.raw(
            "POST",
            "/images/download-zip",
            json!({"ids":[id,other]}),
            200,
        )?,
        &payloads,
    )?;
    zip(
        user.raw(
            "GET",
            &format!("/albums/{b}/download-zip"),
            Value::Null,
            200,
        )?,
        &payloads,
    )?;
    bob.raw(
        "GET",
        &format!("/albums/{b}/download-zip"),
        Value::Null,
        404,
    )?;
    let camera = user.upload("/images", &png(24, 10, 31, Some(exif()))?, 201)?;
    let meta = json!({"make":"Sony","model":"ILCE-7RM5","lens_model":"FE 24-70mm F2.8 GM II","focal_length":50.0,"focal_length_35mm":50,"f_number":2.8,"exposure_time":"1/250","iso":400});
    ensure!(
        camera["exif_meta"] == meta,
        "相机 EXIF 提取失败 {}",
        camera["exif_meta"]
    );
    let source = png(18, 12, 32, Some(exif()))?;
    let stripped = user.upload("/images?strip_metadata=true", &source, 201)?;
    ensure!(
        stripped["exif_meta"].is_null() && stripped["location_name"].is_null(),
        "剥离后仍含元数据"
    );
    let stored = site
        .user()
        .raw("GET", &path(&stripped)?, Value::Null, 200)?
        .bytes()?;
    ensure!(!stored.windows(4).any(|w| w == b"eXIf"), "保留了 EXIF 字节");
    let h = digest_reader(source.as_slice())?;
    ensure!(
        user.get(&format!("/images?content_hash={h}&stripped=true"))?["items"][0]["id"]
            == stripped["id"]
            && items(&user.get(&format!("/images?content_hash={h}&stripped=false"))?)?.is_empty(),
        "源哈希与剥离状态对账错误"
    );
    let id = uuid(&camera)?;
    db.sql(&format!("UPDATE images SET exif_meta=NULL WHERE id='{id}'"))?;
    user.send(
        "POST",
        "/albums/smart/backfill",
        json!({"scope":"exif"}),
        200,
    )?;
    let get = |id: &str| -> Result<Value> {
        Ok(user.get(&format!("/images?ids={id}"))?["items"][0].clone())
    };
    ensure!(
        get(&id)?["exif_meta"] == meta && get(field(&stripped, "id")?)?["exif_meta"].is_null(),
        "EXIF 回填越过剥离标志或未恢复"
    );
    user.send(
        "PATCH",
        &format!("/images/{id}"),
        json!({"taken_at":"2026-06-15T08:30:00Z","location_name":"杭州西湖"}),
        204,
    )?;
    let edited = get(&id)?;
    ensure!(
        edited["location_name"] == "杭州西湖"
            && field(&edited, "taken_at")?.starts_with("2026-06-15T08:30:00"),
        "元数据编辑未保存"
    );
    let url = path(&camera)?;
    let anon = site.user();
    let etag = anon
        .raw("GET", &url, Value::Null, 200)?
        .headers()
        .get(header::ETAG)
        .context("缺少 ETag")?
        .clone();
    anon.finish(
        anon.request("GET", &url, None)?
            .header(header::IF_NONE_MATCH, &etag),
        304,
    )?;
    let rotated = user.send(
        "POST",
        &format!("/images/{id}/rotate"),
        json!({"direction":"cw"}),
        200,
    )?;
    ensure!(
        rotated["width"] == 10 && rotated["height"] == 24 && rotated["url"] == camera["url"],
        "旋转尺寸或 URL 错误"
    );
    let image = anon.finish(
        anon.request("GET", &url, None)?
            .header(header::IF_NONE_MATCH, &etag),
        200,
    )?;
    ensure!(
        image
            .headers()
            .get(header::ETAG)
            .context("旋转后缺少 ETag")?
            != etag
            && image::load_from_memory(&image.bytes()?)?.dimensions() == (10, 24),
        "旋转未更新 ETag 或实际像素"
    );
    let mut gif = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut gif);
        for c in [0, 255] {
            enc.encode_frame(Frame::new(RgbaImage::from_pixel(
                2,
                3,
                Rgba([c, 0, 1, 255]),
            )))?;
        }
    }
    let anim: Value = user
        .finish(
            user.upload_request(
                "/images",
                &gif,
                "animated.gif",
                "image/gif",
                Some(&site.origin),
            )?,
            201,
        )?
        .json()?;
    user.send(
        "POST",
        &format!("/images/{}/rotate", uuid(&anim)?),
        json!({"direction":"cw"}),
        400,
    )?;
    Ok(())
}
