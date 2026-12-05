use super::{bad, internal, ApiError, ApiResult, DateTime, Utc};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

pub struct VideoMeta {
    pub ext: &'static str,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub duration_ms: Option<i64>,
    pub taken_at: Option<DateTime<Utc>>,
}

fn invalid() -> ApiError {
    bad("无效视频或缺少有效画面轨道")
}
const EBML: &[u8] = b"\x1a\x45\xdf\xa3";
const MAX_MOOV: u64 = 64 << 20;
const WEBM_WINDOW: u64 = 4 << 20;

fn brands(ftyp: &[u8]) -> impl Iterator<Item = &[u8]> + Clone {
    ftyp.get(..4)
        .into_iter()
        .chain(ftyp.get(8..).unwrap_or_default().chunks_exact(4))
}
fn still_brand(b: &[u8]) -> bool {
    matches!(
        b,
        b"heic"
            | b"heix"
            | b"hevc"
            | b"hevx"
            | b"heim"
            | b"heis"
            | b"mif1"
            | b"msf1"
            | b"avif"
            | b"avis"
            | b"miaf"
    )
}
fn iso_format(ftyp: &[u8]) -> Option<(&'static str, &'static str)> {
    let mut brands = brands(ftyp);
    if brands.clone().any(still_brand) {
        return None;
    }
    if brands.clone().any(|b| b == b"qt  ") {
        return Some(("mov", "video/quicktime"));
    }
    brands
        .any(|b| {
            matches!(
                b,
                b"isom" | b"mp41" | b"mp42" | b"avc1" | b"M4V " | b"dash" | b"MSNV"
            ) || b.starts_with(b"3gp")
                || b.starts_with(b"iso") && b[3].is_ascii_digit()
        })
        .then_some(("mp4", "video/mp4"))
}
fn ftyp(head: &[u8]) -> Option<&[u8]> {
    if head.get(4..8) != Some(b"ftyp") {
        return None;
    }
    let size = u32::from_be_bytes(head[..4].try_into().unwrap());
    let (offset, end) = match size {
        1 if head.len() >= 16 => (16, u64::from_be_bytes(head[8..16].try_into().unwrap())),
        0 => (8, head.len() as u64),
        _ => (8, size as u64),
    };
    head.get(offset..end.min(head.len() as u64) as usize)
}
pub fn looks_like_video(head: &[u8]) -> bool {
    head.starts_with(EBML) || ftyp(head).and_then(iso_format).is_some()
}
pub fn looks_like_heif_or_avif(head: &[u8]) -> bool {
    ftyp(head).is_some_and(|ftyp| brands(ftyp).any(still_brand))
}

fn be32(data: &[u8], at: usize) -> ApiResult<u32> {
    Ok(u32::from_be_bytes(
        data.get(at..at + 4)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
fn be64(data: &[u8], at: usize) -> ApiResult<u64> {
    Ok(u64::from_be_bytes(
        data.get(at..at + 8)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
fn box_header(r: &mut impl Read, left: u64) -> ApiResult<([u8; 4], u64, u64)> {
    let mut h = [0; 8];
    r.read_exact(&mut h).map_err(|_| invalid())?;
    let (len, header) = match be32(&h, 0)? {
        0 => (left, 8),
        1 => {
            let mut n = [0; 8];
            r.read_exact(&mut n).map_err(|_| invalid())?;
            (u64::from_be_bytes(n), 16)
        }
        n => (u64::from(n), 8),
    };
    if len < header || len > left {
        return Err(invalid());
    }
    Ok((h[4..].try_into().unwrap(), len, header))
}
fn boxes<'a>(
    mut data: &'a [u8],
    mut visit: impl FnMut(&[u8; 4], &'a [u8]) -> ApiResult<()>,
) -> ApiResult<()> {
    while !data.is_empty() {
        let (kind, len, header) = box_header(&mut &*data, data.len() as u64)?;
        visit(&kind, &data[header as usize..len as usize])?;
        data = &data[len as usize..];
    }
    Ok(())
}
fn movie(data: &[u8], meta: &mut VideoMeta, strip: bool) -> ApiResult<()> {
    let mut has_mvhd = false;
    boxes(data, |kind, payload| {
        match kind {
            b"mvhd" => {
                has_mvhd = true;
                let (created, scale, duration) = match payload.first() {
                    Some(0) => (
                        be32(payload, 4)? as u64,
                        be32(payload, 12)?,
                        u64::from(be32(payload, 16)?),
                    ),
                    Some(1) => (be64(payload, 4)?, be32(payload, 20)?, be64(payload, 24)?),
                    _ => return Err(invalid()),
                };
                if scale == 0 {
                    return Err(invalid());
                }
                if duration != u64::MAX && !(payload[0] == 0 && duration == u64::from(u32::MAX)) {
                    meta.duration_ms = Some(
                        i64::try_from(u128::from(duration) * 1000 / u128::from(scale))
                            .map_err(|_| invalid())?,
                    );
                }
                if !strip && created >= 2_082_844_800 {
                    meta.taken_at = i64::try_from(created - 2_082_844_800)
                        .ok()
                        .and_then(|s| DateTime::from_timestamp(s, 0))
                        .filter(|t| *t <= Utc::now() + chrono::Duration::days(1));
                }
            }
            b"trak" if meta.width == 0 => {
                let mut video = false;
                let mut tkhd = None;
                // Track header and media can appear in either order.
                boxes(payload, |k, part| {
                    match k {
                        b"tkhd" => tkhd = Some(part),
                        b"mdia" => boxes(part, |k, v| {
                            if k == b"hdlr" {
                                video = v.get(8..12) == Some(b"vide");
                            }
                            Ok(())
                        })?,
                        _ => {}
                    }
                    Ok(())
                })?;
                if video {
                    let t = tkhd.ok_or_else(invalid)?;
                    let matrix = match t.first() {
                        Some(0) => 40,
                        Some(1) => 52,
                        _ => return Err(invalid()),
                    };
                    let w = be32(t, matrix + 36)? >> 16;
                    let h = be32(t, matrix + 40)? >> 16;
                    let quarter_turn = be32(t, matrix)? == 0
                        && be32(t, matrix + 16)? == 0
                        && (be32(t, matrix + 4)? as i32).signum()
                            * (be32(t, matrix + 12)? as i32).signum()
                            == -1;
                    (meta.width, meta.height) = if quarter_turn { (h, w) } else { (w, h) };
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    has_mvhd.then_some(()).ok_or_else(invalid)
}

fn vint(buf: &mut &[u8], id: bool) -> ApiResult<Option<(u64, bool)>> {
    let Some(&first) = buf.first() else {
        return Ok(None);
    };
    let n = first.leading_zeros() as usize + 1;
    if n > (if id { 4 } else { 8 }) {
        return Err(invalid());
    }
    if buf.len() < n {
        return Ok(None);
    }
    let mut val = u64::from(if id { first } else { first ^ (0x80 >> (n - 1)) });
    for b in &buf[1..n] {
        val = (val << 8) | u64::from(*b);
    }
    *buf = &buf[n..];
    Ok(Some((val, !id && val == (1u64 << (7 * n)) - 1)))
}
// The declared container length distinguishes a truncated file from the end of the 4 MiB window.
fn elements(
    mut data: &[u8],
    mut remaining: u64,
    mut visit: impl FnMut(u64, &[u8], u64) -> ApiResult<()>,
) -> ApiResult<()> {
    while !data.is_empty() {
        let before = data.len();
        let window_ends = (before as u64) < remaining;
        let Some((id, _)) = vint(&mut data, true)? else {
            return if window_ends { Ok(()) } else { Err(invalid()) };
        };
        let Some((size, unknown)) = vint(&mut data, false)? else {
            return if window_ends { Ok(()) } else { Err(invalid()) };
        };
        remaining -= (before - data.len()) as u64;
        let size = if unknown {
            if !matches!(id, 0x18538067 | 0x1f43b675) {
                return Err(invalid());
            }
            remaining
        } else {
            size
        };
        if size > remaining {
            return Err(invalid());
        }
        let n = size.min(data.len() as u64) as usize;
        if id == 0x18538067 || n as u64 == size {
            visit(id, &data[..n], size)?;
        }
        data = &data[n..];
        remaining -= size;
    }
    Ok(())
}
fn uint(b: &[u8]) -> ApiResult<u64> {
    if b.is_empty() || b.len() > 8 {
        return Err(invalid());
    }
    Ok(b.iter().fold(0, |v, b| v << 8 | u64::from(*b)))
}
fn webm(data: &[u8], file_size: u64, meta: &mut VideoMeta, strip: bool) -> ApiResult<()> {
    let mut doctype = false;
    elements(data, file_size, |id, value, size| {
        match id {
            0x1a45dfa3 => elements(value, size, |k, v, _| {
                if k == 0x4282 {
                    doctype = matches!(v, b"webm" | b"matroska");
                }
                Ok(())
            })?,
            0x18538067 if doctype => elements(value, size, |k, v, _| {
                match k {
                    0x1549a966 => {
                        let mut scale = 1_000_000;
                        let mut duration = None;
                        elements(v, v.len() as u64, |k, v, _| {
                            match k {
                                0x2ad7b1 => scale = uint(v)?,
                                0x4489 => {
                                    duration = Some(match v.len() {
                                        4 => f32::from_bits(be32(v, 0)?) as f64,
                                        8 => f64::from_bits(be64(v, 0)?),
                                        _ => return Err(invalid()),
                                    })
                                }
                                0x4461 if !strip => {
                                    let ns =
                                        i64::from_be_bytes(v.try_into().map_err(|_| invalid())?);
                                    meta.taken_at = DateTime::from_timestamp(
                                        978307200 + ns.div_euclid(1_000_000_000),
                                        ns.rem_euclid(1_000_000_000) as u32,
                                    );
                                }
                                _ => {}
                            }
                            Ok(())
                        })?;
                        if let Some(d) = duration {
                            let ms = d * scale as f64 / 1e6;
                            if scale == 0
                                || !ms.is_finite()
                                || !(0.0..i64::MAX as f64).contains(&ms)
                            {
                                return Err(invalid());
                            }
                            meta.duration_ms = Some(ms.round() as i64);
                        }
                    }
                    0x1654ae6b => elements(v, v.len() as u64, |k, track, _| {
                        if k == 0xae && meta.width == 0 {
                            let (mut width, mut height, mut typ) = (0, 0, None);
                            elements(track, track.len() as u64, |k, v, _| {
                                match k {
                                    0x83 => typ = Some(uint(v)?),
                                    0xe0 => elements(v, v.len() as u64, |k, v, _| {
                                        match k {
                                            0xb0 => {
                                                width = u32::try_from(uint(v)?)
                                                    .map_err(|_| invalid())?
                                            }
                                            0xba => {
                                                height = u32::try_from(uint(v)?)
                                                    .map_err(|_| invalid())?
                                            }
                                            _ => {}
                                        }
                                        Ok(())
                                    })?,
                                    _ => {}
                                }
                                Ok(())
                            })?;
                            if typ.is_none_or(|t| t == 1) {
                                (meta.width, meta.height) = (width, height);
                            }
                        }
                        Ok(())
                    })?,
                    _ => {}
                }
                Ok(())
            })?,
            _ => {}
        }
        Ok(())
    })?;
    if !doctype {
        return Err(invalid());
    }
    Ok(())
}
pub fn inspect_video_file(path: &Path, strip_metadata: bool) -> ApiResult<VideoMeta> {
    let mut file = File::open(path).map_err(internal)?;
    let end = file.metadata().map_err(internal)?.len();
    let mut first = [0; 4];
    file.read_exact(&mut first).map_err(|_| invalid())?;
    file.rewind().map_err(internal)?;
    let mut meta = VideoMeta {
        ext: "webm",
        mime: "video/webm",
        width: 0,
        height: 0,
        duration_ms: None,
        taken_at: None,
    };
    if first == EBML {
        let mut data = Vec::new();
        file.take(WEBM_WINDOW)
            .read_to_end(&mut data)
            .map_err(internal)?;
        webm(&data, end, &mut meta, strip_metadata)?;
    } else {
        let mut offset = 0;
        let mut branded = false;
        let mut found_movie = false;
        while offset < end {
            let (kind, len, header) = box_header(&mut file, end - offset)?;
            let n = len - header;
            match &kind {
                b"ftyp" if offset == 0 && n <= 65536 => {
                    let mut f = vec![0; n as usize];
                    file.read_exact(&mut f).map_err(|_| invalid())?;
                    (meta.ext, meta.mime) = iso_format(&f).ok_or_else(invalid)?;
                    branded = true;
                }
                b"moov" if branded && !found_movie && n <= MAX_MOOV => {
                    let mut m = vec![0; n as usize];
                    file.read_exact(&mut m).map_err(|_| invalid())?;
                    movie(&m, &mut meta, strip_metadata)?;
                    found_movie = true;
                }
                b"moov" | b"ftyp" => return Err(invalid()),
                _ => {}
            }
            offset += len;
            file.seek(SeekFrom::Start(offset)).map_err(internal)?;
        }
    }
    if !(1..=16384).contains(&meta.width) || !(1..=16384).contains(&meta.height) {
        return Err(invalid());
    }
    Ok(meta)
}
pub fn default_poster(width: u32, height: u32) -> ApiResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(invalid());
    }
    let scale = 480.0 / width.max(height) as f64;
    let (w, h) = (
        (width as f64 * scale).round().max(120.) as u32,
        (height as f64 * scale).round().max(120.) as u32,
    );
    let size = (w.min(h) / 4) as i32;
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let dx = x as i32 - w as i32 / 2 + size / 3;
        let dy = (y as i32 - h as i32 / 2).abs();
        if dx >= 0 && dx + 2 * dy <= size {
            image::Rgba([245, 248, 255, 255])
        } else {
            let t = ((x + y) * 24 / (w + h)) as u8;
            image::Rgba([13 + t, 21 + t, 38 + t, 255])
        }
    });
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::WebP)
        .map_err(internal)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn atom(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        [
            ((payload.len() + 8) as u32).to_be_bytes().as_slice(),
            tag,
            payload,
        ]
        .concat()
    }
    fn track(rot: i32, v1: bool, w: u32, h: u32, handler: &[u8; 4]) -> Vec<u8> {
        let mut t = vec![0; if v1 { 96 } else { 84 }];
        t[0] = u8::from(v1);
        t[3] = 3;
        let m = if v1 { 52 } else { 40 };
        for (i, v) in (if rot == 0 {
            [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30]
        } else {
            [0, rot << 16, 0, -rot << 16, 0, 0, 0, 0, 1 << 30]
        })
        .into_iter()
        .enumerate()
        {
            t[m + i * 4..m + i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        t[m + 36..m + 40].copy_from_slice(&(w << 16).to_be_bytes());
        t[m + 40..m + 44].copy_from_slice(&(h << 16).to_be_bytes());
        let mut hdlr = vec![0; 24];
        hdlr[8..12].copy_from_slice(handler);
        atom(
            b"trak",
            &[atom(b"tkhd", &t), atom(b"mdia", &atom(b"hdlr", &hdlr))].concat(),
        )
    }
    fn iso(brand: &[u8; 4], rot: i32, v1: bool) -> tempfile::NamedTempFile {
        let mut out = tempfile::NamedTempFile::new().unwrap();
        out.write_all(&atom(b"ftyp", &[brand.as_slice(), &[0; 4], brand].concat()))
            .unwrap();
        let mdat_len = 2_000_000_000u32;
        out.write_all(&mdat_len.to_be_bytes()).unwrap();
        out.write_all(b"mdat").unwrap();
        out.seek(SeekFrom::Current(i64::from(mdat_len) - 8))
            .unwrap();
        let mut mvhd = vec![0; if v1 { 112 } else { 100 }];
        let sec = 2_082_844_800u64 + 1_600_000_000;
        if v1 {
            mvhd[0] = 1;
            mvhd[4..12].copy_from_slice(&sec.to_be_bytes());
            mvhd[20..24].copy_from_slice(&1000u32.to_be_bytes());
            mvhd[24..32].copy_from_slice(&12345u64.to_be_bytes());
        } else {
            mvhd[4..8].copy_from_slice(&(sec as u32).to_be_bytes());
            mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
            mvhd[16..20].copy_from_slice(&12345u32.to_be_bytes());
        }
        let moov = atom(
            b"moov",
            &[
                atom(b"mvhd", &mvhd),
                track(0, v1, 0, 0, b"soun"),
                track(rot, v1, 1920, 1080, b"vide"),
            ]
            .concat(),
        );
        out.write_all(&moov).unwrap();
        out
    }
    #[test]
    fn tail_moov_skips_sparse_mdat_and_uses_visual_track_orientation() {
        for (brand, rot, v1, ext, mime, w, h) in [
            (b"isom", 0, false, "mp4", "video/mp4", 1920, 1080),
            (b"qt  ", 1, true, "mov", "video/quicktime", 1080, 1920),
            (b"mp42", -1, false, "mp4", "video/mp4", 1080, 1920),
        ] {
            let f = iso(brand, rot, v1);
            let meta = inspect_video_file(f.path(), false).unwrap();
            assert_eq!(
                (
                    meta.ext,
                    meta.mime,
                    meta.width,
                    meta.height,
                    meta.duration_ms
                ),
                (ext, mime, w, h, Some(12345))
            );
            assert_eq!(meta.taken_at.unwrap().timestamp(), 1_600_000_000);
            assert!(inspect_video_file(f.path(), true)
                .unwrap()
                .taken_at
                .is_none());
        }
    }
    fn ebml(id: &[u8], value: &[u8]) -> Vec<u8> {
        assert!(value.len() < 127);
        [id, &[0x80 | value.len() as u8], value].concat()
    }
    #[test]
    fn webm_header_tracks_scale_duration_and_utc() {
        for (doc, float, scale, expected) in [
            (b"webm".as_slice(), 2.5f32.to_be_bytes().to_vec(), false, 3),
            (b"matroska", 2.5f64.to_be_bytes().to_vec(), true, 5),
        ] {
            let header = ebml(EBML, &ebml(b"\x42\x82", doc));
            let mut info = ebml(b"\x44\x89", &float);
            if scale {
                info.extend(ebml(b"\x2a\xd7\xb1", &2_000_000u32.to_be_bytes()));
            }
            info.extend(ebml(b"\x44\x61", &(-500_000_000i64).to_be_bytes()));
            let video = ebml(
                b"\xe0",
                &[
                    ebml(b"\xb0", &640u16.to_be_bytes()),
                    ebml(b"\xba", &360u16.to_be_bytes()),
                ]
                .concat(),
            );
            let entry = ebml(b"\xae", &[ebml(b"\x83", &[1]), video].concat());
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(
                &[
                    header,
                    b"\x18\x53\x80\x67\xff".to_vec(),
                    ebml(b"\x15\x49\xa9\x66", &info),
                    ebml(b"\x16\x54\xae\x6b", &entry),
                ]
                .concat(),
            )
            .unwrap();
            let m = inspect_video_file(file.path(), false).unwrap();
            assert_eq!(
                (
                    m.width,
                    m.height,
                    m.duration_ms,
                    m.taken_at.unwrap().timestamp_millis()
                ),
                (640, 360, Some(expected), 978307199500)
            );
            assert!(inspect_video_file(file.path(), true)
                .unwrap()
                .taken_at
                .is_none());
        }
    }
    #[test]
    fn rejects_still_brands_corrupt_boxes_and_missing_tracks() {
        for brand in [b"heic", b"heix", b"mif1", b"avif"] {
            let f = atom(b"ftyp", &[brand.as_slice(), b"\0\0\0\0isom"].concat());
            assert!(!looks_like_video(&f));
            assert!(looks_like_heif_or_avif(&f));
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(&f).unwrap();
            assert!(inspect_video_file(file.path(), false).is_err());
        }
        for input in [
            b"bad".to_vec(),
            [EBML, b"\xff\x00"].concat(),
            atom(b"ftyp", b"mp42\0\0\0\0"),
            [
                atom(b"ftyp", b"mp42\0\0\0\0"),
                atom(b"moov", &track(0, false, 20000, 10, b"vide")),
            ]
            .concat(),
            [
                ebml(EBML, &ebml(b"\x42\x82", b"other")),
                b"\x18\x53\x80\x67\x80".to_vec(),
            ]
            .concat(),
        ] {
            let mut f = tempfile::NamedTempFile::new().unwrap();
            f.write_all(&input).unwrap();
            assert!(inspect_video_file(f.path(), false).is_err());
        }
    }
    #[test]
    fn rejects_truncation_after_valid_headers_but_allows_a_partial_scan_window() {
        let mut mp4 = iso(b"isom", 0, false);
        mp4.write_all(b"\0\0\0\x20mdatshort").unwrap();
        assert!(inspect_video_file(mp4.path(), false).is_err());
        let id_and_partial_size = b"\x1f\x43\xb6\x75\x40";
        assert!(elements(id_and_partial_size, 100, |_, _, _| Ok(())).is_ok());
        assert!(elements(id_and_partial_size, 5, |_, _, _| Ok(())).is_err());
        assert!(elements(b"\x1f\x43\xb6\x75\x8aX", 6, |_, _, _| Ok(())).is_err());
    }
    #[test]
    fn poster_is_bounded_png_with_play_icon() {
        for (w, h, dims) in [(1920, 1080, (480, 270)), (10, 1000, (120, 480))] {
            let img = image::load_from_memory(&default_poster(w, h).unwrap())
                .unwrap()
                .into_rgba8();
            assert_eq!(img.dimensions(), dims);
            assert!(img.get_pixel(dims.0 / 2, dims.1 / 2)[0] > 200);
            assert!(img.get_pixel(0, 0)[0] < 64);
        }
    }
}
