use super::*;
use axum::body::Body;
use std::{collections::HashSet, io};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const MAX_IMAGES: usize = 500;
const MAX_BYTES: i64 = 2_000_000_000;
const TOO_MANY: &str = "单次打包最多支持 500 张图片";

fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\'))
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .trim()
        .to_owned()
}

fn entry_name(original: &str, mime: &str, used: &mut HashSet<String>) -> ApiResult<String> {
    let mut name = clean_name(original);
    if name.is_empty() {
        let ext = ImageFormat::from_mime_type(mime)
            .and_then(image_extension)
            .ok_or_else(|| internal("unknown stored image type"))?;
        name = format!("image.{ext}");
    }
    let stem_len = name.rfind('.').unwrap_or(name.len());
    let (stem, suffix) = name.split_at(stem_len);
    let mut candidate = name.clone();
    for n in 2.. {
        if used.insert(candidate.to_lowercase()) {
            break;
        }
        candidate = format!("{stem} ({n}){suffix}");
    }
    Ok(candidate)
}

fn album_disposition(name: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in clean_name(name).bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("String write");
        }
    }
    format!("attachment; filename=\"piccove-album.zip\"; filename*=UTF-8''{encoded}.zip")
}

struct Entry {
    name: String,
    crc: u32,
    size: u32,
    offset: u32,
}
impl Entry {
    // Both headers describe the same stored member. All fields are little endian.
    fn header(&self, central: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if central {
            out.extend(0x02014b50u32.to_le_bytes());
            out.extend(20u16.to_le_bytes());
        } else {
            out.extend(0x04034b50u32.to_le_bytes());
        }
        for field in [20u16, 0x0800, 0, 0, 33] {
            out.extend(field.to_le_bytes());
        }
        for field in [self.crc, self.size, self.size] {
            out.extend(field.to_le_bytes());
        }
        out.extend((self.name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes()); // extra field length
        if central {
            out.extend([0; 10]); // comment length, disk number, internal and external attributes
            out.extend(self.offset.to_le_bytes());
        }
        out.extend(self.name.as_bytes());
        out
    }
}
fn directory_end(count: u16, size: u32, offset: u32) -> Vec<u8> {
    let mut end = 0x06054b50u32.to_le_bytes().to_vec();
    for n in [0, 0, count, count] {
        end.extend(n.to_le_bytes());
    }
    end.extend(size.to_le_bytes());
    end.extend(offset.to_le_bytes());
    end.extend(0u16.to_le_bytes());
    end
}

async fn stream_zip(
    state: Arc<AppState>,
    rows: Vec<ImageRow>,
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
) {
    let mut used = HashSet::new();
    let mut central = Vec::new();
    let mut offset = 0u32;
    let count = rows.len() as u16;
    for row in rows {
        if tx.is_closed() {
            return;
        }
        let result = async {
            let name = entry_name(&row.original_name, &row.content_type, &mut used)?;
            let raw = storage::read_image(&state, &row).await?;
            if raw.len() as i64 != row.size_bytes {
                return Err(conflict("打包期间图片已更改，请重新下载"));
            }
            let mut crc = flate2::Crc::new();
            crc.update(&raw);
            Ok((
                Entry {
                    name,
                    crc: crc.sum(),
                    size: raw.len() as u32,
                    offset,
                },
                raw,
            ))
        }
        .await;
        let (entry, raw) = match result {
            Ok(item) => item,
            Err(e) => {
                let _ = tx.send(Err(io::Error::other(e.1))).await;
                return;
            }
        };
        let header = entry.header(false);
        offset += header.len() as u32 + entry.size;
        central.extend(entry.header(true));
        if tx.send(Ok(header.into())).await.is_err() {
            return;
        }
        // A slow reader retains at most two small chunks, never another entire original.
        for chunk in raw.chunks(64 * 1024) {
            if tx.send(Ok(Bytes::copy_from_slice(chunk))).await.is_err() {
                return;
            }
        }
    }
    let end = directory_end(count, central.len() as u32, offset);
    central.extend(end);
    let _ = tx.send(Ok(central.into())).await;
}

fn download(state: Arc<AppState>, rows: Vec<ImageRow>, disposition: String) -> ApiResult<Response> {
    if rows.is_empty() {
        return Err(bad("没有可打包下载的图片"));
    }
    if rows.len() > MAX_IMAGES {
        return Err(bad(TOO_MANY));
    }
    if rows.iter().map(|r| r.size_bytes).sum::<i64>() > MAX_BYTES {
        return Err(bad("单次打包总大小不能超过 2 GB"));
    }
    let (tx, rx) = mpsc::channel::<Result<Bytes, io::Error>>(2);
    tokio::spawn(stream_zip(state, rows, tx));
    Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header("X-Accel-Buffering", "no")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .map_err(internal)
}

#[derive(Deserialize)]
pub(super) struct Selected {
    ids: Vec<Uuid>,
}
pub(super) async fn selected(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Selected>,
) -> ApiResult<Response> {
    let user = authenticate(&headers, &state).await?;
    if input.ids.len() > MAX_IMAGES {
        return Err(bad(TOO_MANY));
    }
    let mut rows: Vec<ImageRow> = sqlx::query_as(
        "SELECT * FROM images WHERE id=ANY($1) AND (user_id=$2 OR $3)
        AND deleted_at IS NULL AND trashed_at IS NULL ORDER BY array_position($1,id)",
    )
    .bind(input.ids)
    .bind(user.id)
    .bind(user.is_admin)
    .fetch_all(&state.pool)
    .await
    .map_err(internal)?;
    rows.retain(|r| {
        ai::access(
            &r.moderation_status,
            r.moderation_hold,
            r.is_public,
            r.user_id == user.id,
            user.is_admin,
        )
    });
    download(
        state,
        rows,
        "attachment; filename=\"piccove-images.zip\"".into(),
    )
}
pub(super) async fn album(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let user = authenticate(&headers, &state).await?;
    let mut conn = state.pool.acquire().await.map_err(internal)?;
    let (name, owner): (String, Uuid) =
        sqlx::query_as("SELECT name,user_id FROM albums WHERE id=$1 AND (user_id=$2 OR $3)")
            .bind(id)
            .bind(user.id)
            .bind(user.is_admin)
            .fetch_optional(&mut *conn)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
    album_download(state, &mut conn, id, &name, owner == user.id, user.is_admin).await
}
pub(super) async fn album_download(
    state: Arc<AppState>,
    conn: &mut PgConnection,
    id: Uuid,
    name: &str,
    owner: bool,
    admin: bool,
) -> ApiResult<Response> {
    let rows = shares::album_images(conn, id, None, MAX_IMAGES + 1, owner, admin).await?;
    download(
        state,
        rows.into_iter().map(|i| i.image).collect(),
        album_disposition(name),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_names_are_flat_and_unique_even_if_a_suffix_already_exists() {
        let mut names = HashSet::new();
        for (original, expected) in [
            ("../a\\b\0.png", "ab.png"),
            ("AB (2).png", "AB (2).png"),
            ("AB.png", "AB (3).png"),
            ("..", "image.png"),
        ] {
            assert_eq!(
                entry_name(original, "image/png", &mut names).unwrap(),
                expected
            );
        }
        assert!(album_disposition("海 边").ends_with("%E6%B5%B7%20%E8%BE%B9.zip"));
    }
    #[test]
    fn store_headers_agree_on_crc_sizes_offsets_and_utf8_flag() {
        let e = Entry {
            name: "海.png".into(),
            crc: 0xcbf43926,
            size: 9,
            offset: 123,
        };
        let local = e.header(false);
        let central = e.header(true);
        assert_eq!(&local[..4], b"PK\x03\x04");
        assert_eq!(&central[..4], b"PK\x01\x02");
        assert_eq!(&local[6..10], &[0, 8, 0, 0]);
        assert_eq!(
            &local[14..26],
            &[0x26, 0x39, 0xf4, 0xcb, 9, 0, 0, 0, 9, 0, 0, 0]
        );
        assert_eq!(&central[8..28], &local[6..26]);
        assert_eq!(&central[42..46], &123u32.to_le_bytes());
        assert_eq!(&local[30..], &central[46..]);
        let end = directory_end(1, central.len() as u32, 123);
        assert_eq!(end.len(), 22);
        assert_eq!(&end[..4], b"PK\x05\x06");
    }
}
