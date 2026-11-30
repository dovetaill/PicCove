use super::*;

pub(super) const STRIP_ERROR: &str = "无法清除图片元数据，未保存原图";

// The returned orientation is the one still carried by the stripped container.
pub(super) fn strip(raw: &[u8], format: ImageFormat, orientation: u8) -> Option<(Vec<u8>, u8)> {
    match format {
        ImageFormat::Jpeg => Some((jpeg(raw, orientation)?, orientation)),
        ImageFormat::Png => png(raw, orientation),
        ImageFormat::WebP => webp(raw, orientation),
        ImageFormat::Gif => Some((gif(raw)?, 1)),
        _ => None,
    }
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (part, rest) = input.split_at_checked(n)?;
    *input = rest;
    Some(part)
}

fn jpeg_segment<'a>(input: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    *input = input.strip_prefix(&[0xff])?;
    while let Some(rest) = input.strip_prefix(&[0xff]) {
        *input = rest;
    }
    let (&marker, rest) = input.split_first()?;
    *input = rest;
    match marker {
        0x01 | 0xd9 => return Some((marker, &[])),
        0x00 | 0xd0..=0xd8 => return None,
        _ => (),
    }
    let len = u16::from_be_bytes(take(input, 2)?.try_into().ok()?);
    let payload = take(input, usize::from(len.checked_sub(2)?))?;
    if marker == 0xda {
        // Entropy data ends at the next marker, except for stuffed FF bytes and restart markers.
        loop {
            *input = input.get(input.iter().position(|&b| b == 0xff)?..)?;
            let code = input.iter().position(|&b| b != 0xff)?;
            match input.get(code)? {
                0x00 | 0xd0..=0xd7 => {
                    take(input, code + 1)?;
                }
                _ => break,
            }
        }
    }
    Some((marker, payload))
}

fn exif_payload(raw: &[u8]) -> Option<&[u8]> {
    if let Some(mut input) = raw.strip_prefix(b"\xff\xd8") {
        loop {
            let (marker, payload) = jpeg_segment(&mut input)?;
            if marker == 0xd9 {
                return None;
            }
            if marker == 0xe1 {
                if let Some(tiff) = payload.strip_prefix(b"Exif\0\0") {
                    return Some(tiff);
                }
            }
        }
    }
    if let Some(mut input) = raw.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        loop {
            let len = u32::from_be_bytes(take(&mut input, 4)?.try_into().ok()?) as usize;
            let kind = take(&mut input, 4)?;
            let payload = take(&mut input, len)?;
            take(&mut input, 4)?; // CRC
            match kind {
                b"eXIf" => return Some(payload),
                b"IEND" => return None,
                _ => (),
            }
        }
    }
    let mut riff = raw.strip_prefix(b"RIFF")?;
    let len = u32::from_le_bytes(take(&mut riff, 4)?.try_into().ok()?) as usize;
    let mut input = take(&mut riff, len)?.strip_prefix(b"WEBP")?;
    loop {
        let kind = take(&mut input, 4)?;
        let len = u32::from_le_bytes(take(&mut input, 4)?.try_into().ok()?) as usize;
        let payload = take(&mut input, len)?;
        take(&mut input, len & 1)?;
        if kind == b"EXIF" {
            return Some(payload.strip_prefix(b"Exif\0\0").unwrap_or(payload));
        }
    }
}

struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}
impl<'a> Tiff<'a> {
    fn short(&self, bytes: &[u8]) -> Option<u16> {
        let bytes = bytes.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }
    fn long(&self, bytes: &[u8]) -> Option<u32> {
        let bytes = bytes.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }
    fn entries(&self, offset: u32, budget: &mut usize) -> Option<std::slice::ChunksExact<'a, u8>> {
        let mut data = self.data.get(offset as usize..)?;
        let count = usize::from(self.short(take(&mut data, 2)?)?).min(*budget);
        let entries = take(&mut data, count * 12)?.chunks_exact(12);
        *budget -= count;
        Some(entries)
    }
    fn value(&self, entry: &'a [u8], kind: u16) -> Option<&'a [u8]> {
        if self.short(entry.get(2..4)?)? != kind {
            return None;
        }
        let width = match kind {
            2 => 1,
            3 => 2,
            4 => 4,
            5 => 8,
            _ => return None,
        };
        let count = self.long(entry.get(4..8)?)? as usize;
        let len = count.checked_mul(width)?;
        let slot = entry.get(8..12)?;
        if len <= 4 {
            slot.get(..len)
        } else {
            self.data.get(self.long(slot)? as usize..)?.get(..len)
        }
    }
    fn ascii(&self, entry: &'a [u8]) -> Option<&'a str> {
        let data = self.value(entry, 2)?;
        std::str::from_utf8(data.strip_suffix(&[0]).unwrap_or(data)).ok()
    }
    fn degrees(&self, entry: &'a [u8]) -> Option<f64> {
        let mut data = self.value(entry, 5)?;
        if data.len() != 24 {
            return None;
        }
        let mut rational = || {
            let n = self.long(take(&mut data, 4)?)?;
            let d = self.long(take(&mut data, 4)?)?;
            (d != 0).then(|| f64::from(n) / f64::from(d))
        };
        let (degrees, minutes, seconds) = (rational()?, rational()?, rational()?);
        (minutes < 60.0 && seconds < 60.0).then_some(degrees + minutes / 60.0 + seconds / 3600.0)
    }
}

fn camera_time(value: &str, offset: Option<&str>) -> Option<DateTime<Utc>> {
    let date = chrono::NaiveDateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S").ok()?;
    let time = if let Some(offset) = offset {
        if offset.len() != 6 || offset.as_bytes().get(3) != Some(&b':') {
            return None;
        }
        date.and_local_timezone(offset.parse::<chrono::FixedOffset>().ok()?)
            .single()?
            .to_utc()
    } else {
        date.and_utc()
    };
    (time.timestamp() >= 0 && time <= Utc::now() + chrono::Duration::days(2)).then_some(time)
}

pub(super) fn extract(raw: &[u8]) -> (Option<DateTime<Utc>>, Option<&'static str>, u8) {
    let Some(data) = exif_payload(raw) else {
        return (None, None, 1);
    };
    let little = match data.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return (None, None, 1),
    };
    let tiff = Tiff { data, little };
    let mut budget = 128;
    let root = data
        .get(4..8)
        .and_then(|b| tiff.long(b))
        .and_then(|o| tiff.entries(o, &mut budget));
    let (mut date, mut exif, mut gps) = (None, None, None);
    let mut orientation = 1;
    for entry in root.into_iter().flatten() {
        match entry.get(..2).and_then(|b| tiff.short(b)) {
            Some(0x0112) => {
                if let Some(value @ 1..=8) = tiff.value(entry, 3).and_then(|b| tiff.short(b)) {
                    orientation = value as u8;
                }
            }
            Some(0x0132) => date = tiff.ascii(entry),
            Some(0x8769) => exif = tiff.value(entry, 4).and_then(|b| tiff.long(b)),
            Some(0x8825) => gps = tiff.value(entry, 4).and_then(|b| tiff.long(b)),
            _ => (),
        }
    }
    let (mut original, mut offset) = (None, None);
    for entry in exif
        .and_then(|o| tiff.entries(o, &mut budget))
        .into_iter()
        .flatten()
    {
        match entry.get(..2).and_then(|b| tiff.short(b)) {
            Some(0x9003) => original = tiff.ascii(entry),
            Some(0x9011) => offset = tiff.ascii(entry),
            _ => (),
        }
    }
    let taken_at = original.or(date).and_then(|d| camera_time(d, offset));
    let (mut lat_ref, mut lon_ref, mut lat, mut lon) = (None, None, None, None);
    for entry in gps
        .and_then(|o| tiff.entries(o, &mut budget))
        .into_iter()
        .flatten()
    {
        match entry.get(..2).and_then(|b| tiff.short(b)) {
            Some(1) => lat_ref = tiff.ascii(entry),
            Some(2) => lat = tiff.degrees(entry),
            Some(3) => lon_ref = tiff.ascii(entry),
            Some(4) => lon = tiff.degrees(entry),
            _ => (),
        }
    }
    let signed = |n: f64, dir, positive, negative, limit| {
        if n > limit {
            None
        } else if dir == Some(positive) {
            Some(n)
        } else if dir == Some(negative) {
            Some(-n)
        } else {
            None
        }
    };
    let city = lat
        .and_then(|n| signed(n, lat_ref, "N", "S", 90.0))
        .zip(lon.and_then(|n| signed(n, lon_ref, "E", "W", 180.0)))
        .and_then(|(lat, lon)| nearest_city(lat, lon));
    (taken_at, city, orientation)
}

fn nearest_city(lat: f64, lon: f64) -> Option<&'static str> {
    const CITIES: &[(&str, f64, f64)] = &[
        ("北京", 39.904, 116.407),
        ("上海", 31.230, 121.474),
        ("天津", 39.084, 117.201),
        ("重庆", 29.563, 106.552),
        ("广州", 23.129, 113.264),
        ("深圳", 22.543, 114.058),
        ("杭州", 30.274, 120.155),
        ("成都", 30.572, 104.067),
        ("香港", 22.319, 114.169),
        ("澳门", 22.198, 113.544),
        ("台北", 25.033, 121.565),
        ("南京", 32.060, 118.797),
        ("武汉", 30.593, 114.305),
        ("西安", 34.342, 108.940),
        ("苏州", 31.299, 120.585),
        ("宁波", 29.868, 121.544),
        ("青岛", 36.067, 120.383),
        ("大连", 38.914, 121.615),
        ("厦门", 24.479, 118.089),
        ("哈尔滨", 45.804, 126.535),
        ("长春", 43.817, 125.324),
        ("沈阳", 41.806, 123.432),
        ("石家庄", 38.042, 114.515),
        ("太原", 37.871, 112.549),
        ("呼和浩特", 40.842, 111.750),
        ("济南", 36.651, 117.120),
        ("郑州", 34.747, 113.625),
        ("合肥", 31.820, 117.227),
        ("福州", 26.075, 119.296),
        ("南昌", 28.683, 115.858),
        ("长沙", 28.228, 112.939),
        ("南宁", 22.818, 108.367),
        ("海口", 20.045, 110.199),
        ("贵阳", 26.647, 106.630),
        ("昆明", 25.039, 102.718),
        ("拉萨", 29.652, 91.172),
        ("兰州", 36.061, 103.834),
        ("西宁", 36.617, 101.778),
        ("银川", 38.487, 106.231),
        ("乌鲁木齐", 43.826, 87.617),
        ("无锡", 31.491, 120.312),
        ("珠海", 22.271, 113.576),
        ("三亚", 18.253, 109.512),
        ("桂林", 25.274, 110.290),
        ("高雄", 22.627, 120.301),
        ("东京", 35.676, 139.650),
        ("大阪", 34.694, 135.502),
        ("首尔", 37.566, 126.978),
        ("新加坡", 1.352, 103.820),
        ("曼谷", 13.756, 100.502),
        ("吉隆坡", 3.139, 101.687),
        ("雅加达", -6.209, 106.846),
        ("河内", 21.028, 105.834),
        ("新德里", 28.614, 77.209),
        ("迪拜", 25.205, 55.271),
        ("伊斯坦布尔", 41.008, 28.978),
        ("伦敦", 51.507, -0.128),
        ("巴黎", 48.857, 2.352),
        ("柏林", 52.520, 13.405),
        ("罗马", 41.903, 12.496),
        ("马德里", 40.417, -3.704),
        ("莫斯科", 55.756, 37.617),
        ("阿姆斯特丹", 52.368, 4.904),
        ("纽约", 40.713, -74.006),
        ("洛杉矶", 34.052, -118.244),
        ("旧金山", 37.775, -122.419),
        ("芝加哥", 41.878, -87.630),
        ("西雅图", 47.606, -122.332),
        ("多伦多", 43.653, -79.383),
        ("温哥华", 49.283, -123.121),
        ("墨西哥城", 19.433, -99.133),
        ("圣保罗", -23.551, -46.633),
        ("悉尼", -33.869, 151.209),
        ("墨尔本", -37.814, 144.963),
        ("开罗", 30.044, 31.236),
        ("开普敦", -33.925, 18.424),
    ];
    CITIES
        .iter()
        .filter_map(|&(name, city_lat, city_lon)| {
            let a = ((city_lat - lat).to_radians() / 2.0).sin().powi(2)
                + lat.to_radians().cos()
                    * city_lat.to_radians().cos()
                    * ((city_lon - lon).to_radians() / 2.0).sin().powi(2);
            let km = 12_742.0 * a.sqrt().min(1.0).asin();
            (km <= 65.0).then_some((name, km))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(name, _)| name)
}

fn orientation_tiff(orientation: u8) -> [u8; 26] {
    let mut tiff = *b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0";
    tiff[19] = orientation;
    tiff
}
fn jpeg(mut input: &[u8], orientation: u8) -> Option<Vec<u8>> {
    let mut out = take(&mut input, 2)?.to_vec();
    if orientation != 1 {
        out.extend_from_slice(b"\xff\xe1\0\x22Exif\0\0");
        out.extend(orientation_tiff(orientation));
    }
    loop {
        let segment = input;
        let (marker, payload) = jpeg_segment(&mut input)?;
        if !matches!(marker, 0xe1 | 0xed | 0xfe)
            && (marker != 0xe2 || payload.starts_with(b"ICC_PROFILE\0"))
        {
            out.extend_from_slice(segment.get(..segment.len() - input.len())?);
        }
        if marker == 0xd9 {
            return Some(out);
        }
    }
}

fn png(mut input: &[u8], orientation: u8) -> Option<(Vec<u8>, u8)> {
    let mut out = take(&mut input, 8)?.to_vec();
    if input.get(4..8)? != b"IHDR" {
        return None;
    }
    let mut retained = 1;
    loop {
        let chunk = input;
        let size = u32::from_be_bytes(take(&mut input, 4)?.try_into().ok()?) as usize;
        let kind = take(&mut input, 4)?;
        take(&mut input, size)?;
        let data_end = chunk.len() - input.len();
        let crc = u32::from_be_bytes(take(&mut input, 4)?.try_into().ok()?);
        let mut checksum = flate2::Crc::new();
        checksum.update(&chunk[4..data_end]);
        if crc != checksum.sum() {
            return None;
        }
        if !matches!(kind, b"eXIf" | b"tEXt" | b"zTXt" | b"iTXt" | b"tIME") {
            out.extend_from_slice(&chunk[..data_end + 4]);
        }
        if kind == b"acTL" && orientation != 1 {
            // Re-encoding a DynamicImage would flatten an animation to its first frame.
            retained = orientation;
            let tiff = orientation_tiff(retained);
            out.extend((tiff.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend(b"eXIf");
            out.extend(tiff);
            let mut crc = flate2::Crc::new();
            crc.update(&out[start..]);
            out.extend(crc.sum().to_be_bytes());
        }
        if kind == b"IEND" {
            return (size == 0 && input.is_empty()).then_some((out, retained));
        }
    }
}

fn webp(mut input: &[u8], orientation: u8) -> Option<(Vec<u8>, u8)> {
    let header = take(&mut input, 12)?;
    let size = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
    if &header[..4] != b"RIFF" || &header[8..] != b"WEBP" || size != input.len() + 4 {
        return None;
    }
    let mut out = header.to_vec();
    let mut retained = 1;
    while !input.is_empty() {
        let chunk = input;
        let kind = take(&mut input, 4)?;
        let size = u32::from_le_bytes(take(&mut input, 4)?.try_into().ok()?) as usize;
        take(&mut input, size)?;
        take(&mut input, size & 1)?;
        if matches!(kind, b"EXIF" | b"XMP ") {
            continue;
        }
        let start = out.len();
        out.extend_from_slice(&chunk[..chunk.len() - input.len()]);
        if kind == b"VP8X" {
            if size != 10 {
                return None;
            }
            out[start + 8] &= !(0x08 | 0x04);
            if out[start + 8] & 0x02 != 0 && orientation != 1 {
                retained = orientation;
                out[start + 8] |= 0x08;
            }
        }
    }
    if retained != 1 {
        let tiff = orientation_tiff(retained);
        out.extend(b"EXIF");
        out.extend((tiff.len() as u32).to_le_bytes());
        out.extend(tiff);
    }
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some((out, retained))
}

fn gif_subblocks(mut input: &[u8]) -> Option<&[u8]> {
    loop {
        let size = take(&mut input, 1)?[0] as usize;
        if size == 0 {
            return Some(input);
        }
        take(&mut input, size)?;
    }
}
fn gif(mut input: &[u8]) -> Option<Vec<u8>> {
    fn palette_size(flags: u8) -> usize {
        if flags & 0x80 == 0 {
            0
        } else {
            6 << (flags & 7)
        }
    }
    let header = take(&mut input, 13)?;
    let mut out = header.to_vec();
    out.extend_from_slice(take(&mut input, palette_size(header[10]))?);
    loop {
        let block = input;
        let keep = match take(&mut input, 1)?[0] {
            0x3b => {
                out.push(0x3b);
                return input.is_empty().then_some(out);
            }
            0x21 => match take(&mut input, 1)?[0] {
                0xfe => false,
                0xff => {
                    let size = take(&mut input, 1)?[0] as usize;
                    if take(&mut input, size)? == b"XMP DataXMP" {
                        // Bound the search at the next valid block if this is a standard
                        // subblock chain: a later XMP extension may have its own trailer.
                        let rest = gif_subblocks(input)
                            .filter(|r| matches!(r.first(), Some(0x21 | 0x2c | 0x3b)));
                        let end = rest.map_or(input.len(), |r| input.len() - r.len());
                        let trailer: [u8; 258] = std::array::from_fn(|i| match i {
                            0 => 1,
                            1..=256 => (256 - i) as u8,
                            _ => 0,
                        });
                        input = match input[..end]
                            .windows(trailer.len())
                            .position(|w| w == trailer)
                        {
                            Some(pos) => &input[pos + trailer.len()..],
                            None => rest?,
                        };
                        continue;
                    }
                    true
                }
                _ => true,
            },
            0x2c => {
                let descriptor = take(&mut input, 9)?;
                take(&mut input, palette_size(descriptor[8]) + 1)?; // Local palette and LZW code size.
                true
            }
            _ => return None,
        };
        input = gif_subblocks(input)?;
        if keep {
            out.extend_from_slice(&block[..block.len() - input.len()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(format: ImageFormat) -> Vec<u8> {
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(3, 2)
            .write_to(&mut encoded, format)
            .unwrap();
        encoded.into_inner()
    }
    async fn check(raw: Vec<u8>, clean: Vec<u8>) {
        let source_hash = storage::hash(&raw);
        let (stored, info) = validate_image(raw.into(), true).await.unwrap();
        assert_eq!(stored.as_ref(), clean);
        assert_eq!(info.source_hash, source_hash);
        assert_eq!(info.hash, storage::hash(&stored));
        assert_ne!(info.hash, info.source_hash);
        assert_eq!((info.taken_at, info.location_name), (None, None));
        let decoded = image::load_from_memory(&stored).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
    }

    fn tiff_fixture(little: bool, offset: &[u8; 7]) -> Vec<u8> {
        let short = |n: u16| {
            if little {
                n.to_le_bytes()
            } else {
                n.to_be_bytes()
            }
        };
        let long = |n: u32| {
            if little {
                n.to_le_bytes()
            } else {
                n.to_be_bytes()
            }
        };
        let entry = |data: &mut Vec<u8>, tag, kind, count, slot: [u8; 4]| {
            data.extend(short(tag));
            data.extend(short(kind));
            data.extend(long(count));
            data.extend(slot);
        };
        let mut data = if little { b"II*\0" } else { b"MM\0*" }.to_vec();
        data.extend(long(8));
        data.extend(short(3)); // IFD0, then the EXIF and GPS directories.
        entry(&mut data, 0x0132, 2, 20, long(134));
        entry(&mut data, 0x8769, 4, 1, long(50));
        entry(&mut data, 0x8825, 4, 1, long(80));
        data.extend(long(0));
        data.extend(short(2));
        entry(&mut data, 0x9003, 2, 20, long(154));
        entry(&mut data, 0x9011, 2, 7, long(174));
        data.extend(long(0));
        data.extend(short(4));
        entry(&mut data, 1, 2, 2, *b"N\0\0\0");
        entry(&mut data, 2, 5, 3, long(181));
        entry(&mut data, 3, 2, 2, *b"E\0\0\0");
        entry(&mut data, 4, 5, 3, long(205));
        data.extend(long(0));
        data.extend(b"2010:01:01 00:00:00\0");
        data.extend(b"2021:08:09 10:11:12\0");
        data.extend(offset);
        for n in [31, 13, 48, 121, 28, 26] {
            data.extend(long(n));
            data.extend(long(1));
        }
        data
    }

    fn with_exif(format: ImageFormat, tiff: &[u8]) -> Vec<u8> {
        let mut raw = picture(format);
        match format {
            ImageFormat::Jpeg => {
                let mut app1 = vec![0xff, 0xe1];
                app1.extend(((8 + tiff.len()) as u16).to_be_bytes());
                app1.extend(b"Exif\0\0");
                app1.extend(tiff);
                raw.splice(2..2, app1);
            }
            ImageFormat::Png => {
                let mut chunk = (tiff.len() as u32).to_be_bytes().to_vec();
                chunk.extend(b"eXIf");
                chunk.extend(tiff);
                let mut crc = flate2::Crc::new();
                crc.update(&chunk[4..]);
                chunk.extend(crc.sum().to_be_bytes());
                raw.splice(33..33, chunk);
            }
            ImageFormat::WebP => {
                raw.splice(12..12, *b"VP8X\x0a\0\0\0\x08\0\0\0\x02\0\0\x01\0\0");
                raw.extend(b"EXIF");
                raw.extend((tiff.len() as u32).to_le_bytes());
                raw.extend(tiff);
                if tiff.len() % 2 == 1 {
                    raw.push(0);
                }
                let len = (raw.len() - 8) as u32;
                raw[4..8].copy_from_slice(&len.to_le_bytes());
            }
            _ => unreachable!(),
        }
        raw
    }

    #[tokio::test]
    async fn extracts_both_byte_orders_and_never_retains_stripped_fields() {
        for (little, offset, utc) in [
            (true, b"+08:00\0", "2021-08-09T02:11:12Z"),
            (false, b"-03:30\0", "2021-08-09T13:41:12Z"),
        ] {
            let tiff = tiff_fixture(little, offset);
            for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
                let raw = Bytes::from(with_exif(format, &tiff));
                let (unchanged, info) = validate_image(raw.clone(), false).await.unwrap();
                assert_eq!(unchanged, raw);
                assert_eq!(info.taken_at, Some(utc.parse().unwrap()));
                assert_eq!(info.location_name.as_deref(), Some("上海"));
                let (clean, info) = validate_image(raw, true).await.unwrap();
                assert_eq!((info.taken_at, info.location_name), (None, None));
                assert!(exif_payload(&clean).is_none());
            }
        }
    }

    #[tokio::test]
    async fn orientation_survives_stripping_and_dimensions_match_display() {
        for (little, value) in [
            (true, 2u8),
            (false, 5),
            (true, 6),
            (false, 7),
            (true, 8),
            (false, 9),
        ] {
            let mut tiff = tiff_fixture(little, b"+08:00\0");
            let entry = if little {
                [0x12, 1, 3, 0, 1, 0, 0, 0, value, 0, 0, 0]
            } else {
                [1, 0x12, 0, 3, 0, 0, 0, 1, 0, value, 0, 0]
            };
            tiff[10..22].copy_from_slice(&entry);
            let orientation = if value <= 8 { value } else { 1 };
            let visual = if orientation >= 5 { (2, 3) } else { (3, 2) };
            for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
                let source = Bytes::from(with_exif(format, &tiff));
                let (original, info) = validate_image(source.clone(), false).await.unwrap();
                assert_eq!(original, source);
                assert_eq!((info.width, info.height), visual);
                let (clean, info) = validate_image(source, true).await.unwrap();
                assert_eq!((info.width, info.height), visual);
                assert_eq!((info.taken_at, info.location_name), (None, None));
                if format == ImageFormat::Jpeg && orientation != 1 {
                    let mut expected =
                        *b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0";
                    expected[19] = orientation;
                    assert_eq!(&clean[..12], b"\xff\xd8\xff\xe1\0\x22Exif\0\0");
                    assert_eq!(exif_payload(&clean), Some(expected.as_slice()));
                    assert_eq!(&clean[38..], &picture(format)[2..]);
                } else {
                    assert!(exif_payload(&clean).is_none());
                    let decoded = image::load_from_memory(&clean).unwrap();
                    assert_eq!((decoded.width(), decoded.height()), visual);
                }
            }
        }
    }
    #[tokio::test]
    async fn strips_exif_after_jpeg_scan_and_at_end_of_file() {
        let tiff = tiff_fixture(true, b"+08:00\0");
        let clean = picture(ImageFormat::Jpeg);
        let mut raw = with_exif(ImageFormat::Jpeg, &tiff);
        let app1: Vec<_> = raw.drain(2..2 + 10 + tiff.len()).collect();
        let end = raw.len() - 2;
        raw.splice(end..end, app1.iter().copied());
        raw.extend(app1);
        assert_eq!(extract(&raw).1, Some("上海"));
        check(raw, clean).await;
    }

    #[test]
    fn fallback_date_gps_bounds_and_malformed_directories() {
        let mut tiff = tiff_fixture(true, b"+08:00\0");
        tiff[22..24].fill(0); // No ExifIFD: IFD0 DateTime uses UTC.
        tiff[185..189].fill(0); // Zero denominator in GPS latitude.
        assert_eq!(
            extract(&with_exif(ImageFormat::Jpeg, &tiff)),
            (Some("2010-01-01T00:00:00Z".parse().unwrap()), None, 1)
        );
        tiff[4..8].fill(0xff);
        assert_eq!(
            extract(&with_exif(ImageFormat::Png, &tiff)),
            (None, None, 1)
        );
        assert_eq!(camera_time("1969:01:01 01:00:00", None), None);
        assert_eq!(camera_time("2199:01:01 01:00:00", None), None);
        assert_eq!(camera_time("2001:01:01 01:00:00", Some("+27:00")), None);
        assert_eq!(nearest_city(0.0, 0.0), None);
        assert_eq!(nearest_city(-33.87, 151.21), Some("悉尼"));
    }
    #[tokio::test]
    async fn jpeg_strips_metadata_and_preserves_icc_and_scan() {
        fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
            let mut s = vec![0xff, marker];
            s.extend(((data.len() + 2) as u16).to_be_bytes());
            s.extend(data);
            s
        }
        let mut clean = picture(ImageFormat::Jpeg);
        clean.splice(2..2, segment(0xe2, b"ICC_PROFILE\0\x01\x01profile"));
        let mut raw = clean.clone();
        let tags = [
            segment(0xe1, b"Exif\0\0GPS"),
            segment(0xed, b"IPTC"),
            segment(0xfe, b"comment"),
            segment(0xe2, b"other"),
        ]
        .concat();
        raw.splice(2..2, tags);
        check(raw, clean).await;
    }
    #[tokio::test]
    async fn png_strips_text_and_rejects_damaged_metadata() {
        let clean = picture(ImageFormat::Png);
        let mut raw = clean.clone();
        let data = b"tEXtComment\0GPS";
        let mut chunk = ((data.len() - 4) as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(data);
        chunk.extend(crc.sum().to_be_bytes());
        let offset = 33; // Signature and IHDR.
        raw.splice(offset..offset, chunk);
        check(raw.clone(), clean).await;
        raw[offset + 8] ^= 1;
        let error = validate_image(raw.into(), true).await.err().unwrap();
        assert_eq!(
            (error.0, error.1.as_str()),
            (StatusCode::BAD_REQUEST, STRIP_ERROR)
        );
    }
    #[tokio::test]
    async fn webp_removes_odd_sized_chunks_flags_and_padding() {
        fn set_size(data: &mut [u8]) {
            let size = (data.len() - 8) as u32;
            data[4..8].copy_from_slice(&size.to_le_bytes());
        }
        let mut clean = picture(ImageFormat::WebP);
        clean.splice(12..12, *b"VP8X\x0a\0\0\0\0\0\0\0\x02\0\0\x01\0\0");
        set_size(&mut clean);
        let mut raw = clean.clone();
        raw[20] = 0x0c;
        raw.extend(b"EXIF\x03\0\0\0GPS\0XMP \x03\0\0\0xmp\0");
        set_size(&mut raw);
        check(raw, clean).await;
    }
    #[tokio::test]
    async fn gif_removes_only_comment_blocks() {
        let clean = picture(ImageFormat::Gif);
        let mut raw = clean.clone();
        let trailer = raw.len() - 1;
        raw.splice(trailer..trailer, *b"\x21\xfe\x03GPS\x02xy\0");
        check(raw, clean).await;
    }
    #[tokio::test]
    async fn gif_strips_adobe_and_subblocked_xmp_preserving_animation_and_loop() {
        use image::{
            codecs::gif::{GifDecoder, GifEncoder, Repeat},
            AnimationDecoder, Frame, Rgba, RgbaImage,
        };
        let mut animation = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut animation);
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for color in [0, 200] {
                encoder
                    .encode_frame(Frame::new(RgbaImage::from_pixel(
                        3,
                        2,
                        Rgba([color, 0, 0, 255]),
                    )))
                    .unwrap();
            }
        }
        let mut raw = animation.clone();
        let offset = raw.windows(11).position(|w| w == b"NETSCAPE2.0").unwrap() - 3;
        raw.splice(offset..offset, *b"\x21\xff\x0bXMP DataXMP\x03GPS\0");
        let end = raw.len() - 1;
        let mut adobe = b"\x21\xff\x0bXMP DataXMP<x:xmpmeta>GPS</x:xmpmeta>".to_vec();
        adobe.push(1);
        adobe.extend((0..=255u8).rev());
        adobe.push(0);
        raw.splice(end..end, adobe);
        let (clean, _) = validate_image(raw.into(), true).await.unwrap();
        assert_eq!(clean.as_ref(), animation);
        let frames = GifDecoder::new(Cursor::new(clean))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(frames.len(), 2);
        assert_ne!(frames[0].buffer(), frames[1].buffer());
        let end = animation.len() - 1;
        animation.splice(
            end..end,
            *b"\x21\xff\x0bXMP DataXMP<x:xmpmeta>GPS\x01\xff\xfe",
        );
        assert!(gif(&animation).is_none());
    }
    #[tokio::test]
    async fn truncated_containers_fail_closed() {
        for format in [
            ImageFormat::Jpeg,
            ImageFormat::Png,
            ImageFormat::WebP,
            ImageFormat::Gif,
        ] {
            let mut raw = picture(format);
            raw.pop();
            let e = validate_image(raw.into(), true).await.err().unwrap();
            assert_eq!((e.0, e.1.as_str()), (StatusCode::BAD_REQUEST, STRIP_ERROR));
        }
    }
}
