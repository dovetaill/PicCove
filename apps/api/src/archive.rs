use super::*;
use axum::body::Body;
use axum::extract::FromRequest;
use futures_util::StreamExt;
use std::{collections::HashSet, io};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const MAX_IMAGES: usize = 500;
const MAX_BYTES: i64 = 20 * 1024 * 1024 * 1024;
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
        let ext = media_extension(mime)?;
        name = format!(
            "{}.{ext}",
            if mime.starts_with("video/") {
                "video"
            } else {
                "image"
            }
        );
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
    size: u64,
    offset: u64,
}
impl Entry {
    // Both headers describe the same stored member. All fields are little endian.
    fn header(&self, central: bool) -> Vec<u8> {
        let mut extra = Vec::new();
        if self.size >= u64::from(u32::MAX) {
            extra.extend(self.size.to_le_bytes()); // uncompressed and stored sizes
            extra.extend(self.size.to_le_bytes());
        }
        if central && self.offset >= u64::from(u32::MAX) {
            extra.extend(self.offset.to_le_bytes());
        }
        let version: u16 = if extra.is_empty() { 20 } else { 45 };
        let mut out = Vec::new();
        if central {
            out.extend(0x02014b50u32.to_le_bytes());
            out.extend(version.to_le_bytes());
        } else {
            out.extend(0x04034b50u32.to_le_bytes());
        }
        for field in [version, 0x0800, 0, 0, 33] {
            out.extend(field.to_le_bytes());
        }
        let size = self.size.min(u32::MAX.into()) as u32;
        for field in [self.crc, size, size] {
            out.extend(field.to_le_bytes());
        }
        out.extend((self.name.len() as u16).to_le_bytes());
        let extra_len = if extra.is_empty() {
            0
        } else {
            4 + extra.len() as u16
        };
        out.extend(extra_len.to_le_bytes());
        if central {
            out.extend([0; 10]); // comment length, disk number, internal and external attributes
            out.extend((self.offset.min(u32::MAX.into()) as u32).to_le_bytes());
        }
        out.extend(self.name.as_bytes());
        if !extra.is_empty() {
            out.extend(0x0001u16.to_le_bytes());
            out.extend((extra.len() as u16).to_le_bytes());
            out.extend(extra);
        }
        out
    }
}
fn directory_end(count: usize, size: u64, offset: u64) -> Vec<u8> {
    let mut end = Vec::new();
    if count >= usize::from(u16::MAX) || size >= u32::MAX.into() || offset >= u32::MAX.into() {
        end.extend(0x06064b50u32.to_le_bytes());
        end.extend(44u64.to_le_bytes());
        end.extend(45u16.to_le_bytes());
        end.extend(45u16.to_le_bytes());
        end.extend([0; 8]); // both disk numbers
        for value in [count as u64, count as u64, size, offset] {
            end.extend(value.to_le_bytes());
        }
        end.extend(0x07064b50u32.to_le_bytes());
        end.extend(0u32.to_le_bytes());
        end.extend((offset + size).to_le_bytes());
        end.extend(1u32.to_le_bytes());
    }
    end.extend(0x06054b50u32.to_le_bytes());
    let count = count.min(u16::MAX.into()) as u16;
    for n in [0, 0, count, count] {
        end.extend(n.to_le_bytes());
    }
    end.extend((size.min(u32::MAX.into()) as u32).to_le_bytes());
    end.extend((offset.min(u32::MAX.into()) as u32).to_le_bytes());
    end.extend(0u16.to_le_bytes());
    end
}

async fn stream_zip(
    state: Arc<AppState>,
    rows: Vec<ImageRow>,
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
) {
    use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
    const INLINE_LIMIT: i64 = 8 * 1024 * 1024;
    let mut used = HashSet::new();
    let mut central = Vec::new();
    let mut offset = 0u64;
    let count = rows.len();
    for row in rows {
        if tx.is_closed() {
            return;
        }
        let result = async {
            let name = entry_name(&row.original_name, &row.content_type, &mut used)?;
            let stream = storage::stream_image(&state, &row, None).await?;
            if stream.total_size != row.size_bytes as u64 {
                return Err(conflict("打包期间文件已更改，请重新下载"));
            }
            let mut digest = flate2::Crc::new();
            let mut chunks = stream.body.into_data_stream();
            let mut buffered = Vec::new();
            let mut staged = if row.size_bytes > INLINE_LIMIT {
                if state.staging_dir.available().map_err(storage::io_error)?
                    < DISK_RESERVE + stream.total_size
                {
                    return Err(bad("暂存空间不足，无法打包大文件"));
                }
                let temp = storage::staged_file(&state)?;
                let (file, path) = temp.into_parts();
                Some((tokio::fs::File::from_std(file), path))
            } else {
                None
            };
            let mut written = 0u64;
            while let Some(chunk) = chunks.next().await {
                if tx.is_closed() {
                    return Ok(false);
                }
                let chunk = chunk.map_err(internal)?;
                written += chunk.len() as u64;
                digest.update(&chunk);
                if let Some((out, _)) = &mut staged {
                    out.write_all(&chunk).await.map_err(storage::io_error)?;
                } else {
                    buffered.push(chunk);
                }
            }
            if written != row.size_bytes as u64 {
                return Err(conflict("打包期间文件大小已变化"));
            }
            if let Some((out, _)) = &mut staged {
                out.flush().await.map_err(storage::io_error)?;
                out.rewind().await.map_err(storage::io_error)?;
            }
            let entry = Entry {
                name,
                crc: digest.sum(),
                size: written,
                offset,
            };
            let header = entry.header(false);
            offset += header.len() as u64 + written;
            if tx.send(Ok(header.into())).await.is_err() {
                return Ok(false);
            }
            if let Some((mut reader, _path)) = staged {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = reader.read(&mut buf).await.map_err(storage::io_error)?;
                    if n == 0 {
                        break;
                    }
                    if tx
                        .send(Ok(Bytes::copy_from_slice(&buf[..n])))
                        .await
                        .is_err()
                    {
                        return Ok(false);
                    }
                }
            } else {
                for chunk in buffered {
                    if tx.send(Ok(chunk)).await.is_err() {
                        return Ok(false);
                    }
                }
            }
            central.extend(entry.header(true));
            Ok(true)
        }
        .await;
        match result {
            Ok(true) => (),
            Ok(false) => return,
            Err(e) => {
                if tx.send(Err(io::Error::other(e.1))).await.is_err() {
                    tracing::debug!("ZIP client disconnected");
                }
                return;
            }
        }
    }
    let end = directory_end(count, central.len() as u64, offset);
    central.extend(end);
    if tx.send(Ok(central.into())).await.is_err() {
        tracing::debug!("ZIP client disconnected");
    }
}

fn download(state: Arc<AppState>, rows: Vec<ImageRow>, disposition: String) -> ApiResult<Response> {
    if rows.is_empty() {
        return Err(bad("没有可打包下载的图片"));
    }
    if rows.len() > MAX_IMAGES {
        return Err(bad(TOO_MANY));
    }
    if rows.iter().map(|r| r.size_bytes).sum::<i64>() > MAX_BYTES {
        return Err(bad("单次打包总大小不能超过 20 GiB"));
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
impl Selected {
    fn from_form(bytes: &[u8]) -> ApiResult<Self> {
        let mut ids = Vec::new();
        for (_, value) in url::form_urlencoded::parse(bytes).filter(|(key, _)| key == "ids") {
            for id in value.split(',') {
                ids.push(Uuid::parse_str(id.trim()).map_err(|_| bad("图片 ID 无效"))?);
            }
        }
        Ok(Self { ids })
    }
}
pub(super) async fn selected(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    request: Request,
) -> ApiResult<Response> {
    let form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| {
            v.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        });
    let input = if form {
        match Bytes::from_request(request, &state).await {
            Ok(bytes) => Selected::from_form(&bytes)?,
            Err(e) => return Ok(e.into_response()),
        }
    } else {
        match Json::<Selected>::from_request(request, &state).await {
            Ok(Json(input)) => input,
            Err(e) => return Ok(e.into_response()),
        }
    };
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
    fn form_selection_keeps_csv_and_repeated_ids_in_order() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let form = format!("ids={a}%2C{b}&ids={a}");
        assert_eq!(Selected::from_form(form.as_bytes()).unwrap().ids, [a, b, a]);
        assert!(Selected::from_form(b"ids=bad").is_err());
    }

    #[test]
    fn zip64_headers_include_only_the_required_64_bit_fields() {
        let max = u64::from(u32::MAX);
        for (size, offset) in [(max, 5), (7, max + 9), (max + 3, max)] {
            let e = Entry {
                name: "a".into(),
                crc: 1,
                size,
                offset,
            };
            let local = e.header(false);
            let central = e.header(true);
            let large = size >= max;
            assert_eq!(
                &local[4..6],
                &(if large { 45u16 } else { 20 }).to_le_bytes()
            );
            assert_eq!(&central[6..8], &45u16.to_le_bytes());
            let field = (size.min(max) as u32).to_le_bytes();
            assert_eq!(&local[18..26], &[field, field].concat());
            assert_eq!(&central[20..28], &local[18..26]);
            assert_eq!(&central[42..46], &(offset.min(max) as u32).to_le_bytes());
            let mut values = Vec::new();
            if large {
                values.extend([size.to_le_bytes(), size.to_le_bytes()].concat());
                assert_eq!(&local[28..30], &20u16.to_le_bytes());
                assert_eq!(&local[31..35], &[1, 0, 16, 0]);
                assert_eq!(&local[35..], values.as_slice());
            } else {
                assert_eq!(&local[28..30], &[0, 0]);
                assert_eq!(local.len(), 31);
            }
            if offset >= max {
                values.extend(offset.to_le_bytes());
            }
            assert_eq!(&central[30..32], &(4 + values.len() as u16).to_le_bytes());
            assert_eq!(&central[47..51], &[1, 0, values.len() as u8, 0]);
            assert_eq!(&central[51..], values.as_slice());
        }
    }

    #[test]
    fn zip64_directory_end_records_point_back_to_the_directory() {
        let max = u64::from(u32::MAX);
        for (count, size, offset) in [(65535, 111, 222), (3, max, 123), (2, 44, max + 7)] {
            let end = directory_end(count, size, offset);
            assert_eq!(end.len(), 98);
            assert_eq!(&end[..4], b"PK\x06\x06");
            assert_eq!(&end[4..12], &44u64.to_le_bytes());
            assert_eq!(&end[12..24], &[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            for (i, n) in [count as u64, count as u64, size, offset]
                .into_iter()
                .enumerate()
            {
                assert_eq!(&end[24 + i * 8..32 + i * 8], &n.to_le_bytes());
            }
            assert_eq!(&end[56..64], b"PK\x06\x07\0\0\0\0");
            assert_eq!(&end[64..72], &(size + offset).to_le_bytes());
            assert_eq!(&end[72..80], b"\x01\0\0\0PK\x05\x06");
            assert_eq!(&end[84..86], &(count as u16).to_le_bytes());
            assert_eq!(&end[88..92], &(size.min(max) as u32).to_le_bytes());
            assert_eq!(&end[92..96], &(offset.min(max) as u32).to_le_bytes());
        }
    }
    #[test]
    fn video_entries_preserve_store_headers_and_chunked_crc() {
        let chunks = [b"123".as_slice(), b"45", b"6789"];
        let mut crc = flate2::Crc::new();
        for chunk in chunks {
            crc.update(chunk);
        }
        let entry = Entry {
            name: entry_name("", "video/quicktime", &mut HashSet::new()).unwrap(),
            crc: crc.sum(),
            size: u64::from(crc.amount()),
            offset: 0,
        };
        assert_eq!(entry.name, "video.mov");
        assert_eq!(entry.crc, 0xcbf43926);
        assert_eq!(entry.size, 9);
        assert_eq!(&entry.header(false)[14..26], &entry.header(true)[16..28]);
    }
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
        let end = directory_end(1, central.len() as u64, 123);
        assert_eq!(end.len(), 22);
        assert_eq!(&end[..4], b"PK\x05\x06");
    }
}
