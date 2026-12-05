use super::*;
use image::ImageDecoder;
pub fn key(id: Uuid) -> String {
    format!(".thumbnails/{id}-v3.webp")
}
fn v2_key(id: Uuid) -> String {
    format!(".thumbnails/{id}-v2.png")
}
pub fn legacy_key(id: Uuid) -> String {
    format!(".thumbnails/{id}.png")
}
fn face_key(id: Uuid) -> String {
    format!(".thumbnails/face-{id}.webp")
}
fn legacy_face_key(id: Uuid) -> String {
    format!(".thumbnails/face-{id}.png")
}
pub(super) async fn face_ids<'a>(
    db: impl sqlx::PgExecutor<'a>,
    image: &ImageRow,
) -> ApiResult<Vec<Uuid>> {
    sqlx::query_scalar("SELECT id FROM image_faces WHERE user_id=$1 AND image_id=$2")
        .bind(image.user_id)
        .bind(image.id)
        .fetch_all(db)
        .await
        .map_err(internal)
}
// Callers hold storage_write. The cache stays addressable when the original moves.
pub(super) async fn remove_faces(
    directory: &Arc<storage::Directory>,
    ids: Vec<Uuid>,
) -> ApiResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let dir = directory.clone();
    tokio::task::spawn_blocking(move || {
        for id in ids {
            dir.remove(&face_key(id)).map_err(storage::io_error)?;
            dir.remove(&legacy_face_key(id))
                .map_err(storage::io_error)?;
        }
        Ok(())
    })
    .await
    .map_err(internal)?
}
pub(super) fn remove(dir: &storage::Directory, id: Uuid) -> ApiResult<()> {
    dir.remove(&key(id)).map_err(storage::io_error)?;
    dir.remove(&v2_key(id)).map_err(storage::io_error)?;
    dir.remove(&legacy_key(id)).map_err(storage::io_error)
}
pub(super) fn upright(bytes: &[u8]) -> ApiResult<image::DynamicImage> {
    let format = image::guess_format(bytes).map_err(|_| bad("无效图片"))?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image_limits();
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|_| bad("图片解码失败"))?;
    // ImageReader::decode reserves the output buffer before applying decoder limits.
    limits
        .reserve(decoder.total_bytes())
        .map_err(|_| bad("图片解码失败"))?;
    decoder
        .set_limits(limits)
        .map_err(|_| bad("图片解码失败"))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|_| bad("图片解码失败"))?;
    image.apply_orientation(orientation);
    Ok(image)
}
pub(super) fn render(bytes: &[u8], face: Option<[f32; 4]>) -> ApiResult<Vec<u8>> {
    render_decoded(&upright(bytes)?, face)
}
pub(super) fn render_decoded(
    image: &image::DynamicImage,
    face: Option<[f32; 4]>,
) -> ApiResult<Vec<u8>> {
    let preview = if let Some([x, y, width, height]) = face {
        let (w, h) = (image.width(), image.height());
        let side = ((width * w as f32).max(height * h as f32) * 1.35)
            .ceil()
            .clamp(1., w.min(h) as f32) as u32;
        let start = |center: f32, bound: u32| {
            (center * bound as f32 - side as f32 / 2.)
                .round()
                .clamp(0., (bound - side) as f32) as u32
        };
        image
            .crop_imm(
                start(x + width / 2., w),
                start(y + height / 2., h),
                side,
                side,
            )
            .resize_exact(160, 160, image::imageops::FilterType::Triangle)
    } else if image.width() <= 480 && image.height() <= 480 {
        image.clone()
    } else {
        image.thumbnail(480, 480)
    };
    let mut output = Cursor::new(Vec::new());
    preview
        .write_to(&mut output, ImageFormat::WebP)
        .map_err(internal)?;
    Ok(output.into_inner())
}
pub(super) fn mime_of(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else {
        "image/webp"
    }
}
pub async fn serve(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let row: ImageRow = sqlx::query_as("SELECT * FROM images WHERE id=$1 AND deleted_at IS NULL")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    ai::authorize_image(&state, &headers, &row).await?;
    cached_image(&headers, image_etag("thumb-v3", &row), load(&state, row)).await
}
pub(super) async fn load(state: &AppState, row: ImageRow) -> ApiResult<Vec<u8>> {
    load_crop(state, row, None).await
}
pub(super) async fn load_crop(
    state: &AppState,
    row: ImageRow,
    face: Option<(Uuid, [f32; 4])>,
) -> ApiResult<Vec<u8>> {
    let id = row.id;
    let cache_key = face.map_or_else(|| key(id), |(id, _)| face_key(id));
    let cached = || {
        let dir = state.upload_directory.clone();
        let key = cache_key.clone();
        let previous = face.map_or_else(|| v2_key(id), |(id, _)| legacy_face_key(id));
        async move {
            tokio::task::spawn_blocking(move || {
                for candidate in [key, previous] {
                    match dir.get_bounded(&candidate, 2 * MIB) {
                        Ok((bytes, _)) => return Ok(Some(bytes)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(storage::io_error(e)),
                    }
                }
                Ok(None)
            })
            .await
            .map_err(internal)?
        }
    };
    if let Some(bytes) = cached().await? {
        return Ok(bytes);
    }
    let _same = state.thumbnail_loads[id.as_bytes()[0] as usize % state.thumbnail_loads.len()]
        .lock()
        .await;
    let _permit = state.thumbnails.acquire().await.map_err(internal)?;
    if let Some(bytes) = cached().await? {
        return Ok(bytes);
    }
    let bytes = if row.media_kind == "video" {
        let (w, h) = (row.width as u32, row.height as u32);
        tokio::task::spawn_blocking(move || video::default_poster(w, h))
            .await
            .map_err(internal)??
    } else {
        let original = storage::read_image_bounded(state, &row).await?;
        tokio::task::spawn_blocking(move || render(&original, face.map(|(_, bbox)| bbox)))
            .await
            .map_err(internal)??
    };
    let _write = state.storage_write.lock().await;
    let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM images i WHERE id=$1 AND deleted_at IS NULL AND content_hash IS NOT DISTINCT FROM $2
        AND ($3::uuid IS NULL OR EXISTS(SELECT 1 FROM image_faces f WHERE f.image_id=i.id AND f.id=$3 AND f.bbox=$4)))")
        .bind(id).bind(&row.content_hash).bind(face.map(|(id,_)|id)).bind(face.map(|(_,bbox)|bbox.to_vec())).fetch_one(&state.pool).await.map_err(internal)?;
    if live {
        write_cache(state, cache_key, bytes.clone()).await?;
    }
    Ok(bytes)
}
async fn write_cache(state: &AppState, key: String, bytes: Vec<u8>) -> ApiResult<()> {
    let dir = state.upload_directory.clone();
    tokio::task::spawn_blocking(move || {
        if dir.available().map_err(storage::io_error)? > DISK_RESERVE + bytes.len() as u64 {
            dir.copy_verified(&key, &bytes, Uuid::new_v4())
                .map_err(storage::io_error)?;
        }
        Ok(())
    })
    .await
    .map_err(internal)?
}
pub(super) async fn warm_cache(state: &AppState, id: Uuid, bytes: Vec<u8>) -> ApiResult<()> {
    write_cache(state, key(id), bytes).await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotated_jpeg_uses_visual_dimensions_and_a_new_cache_key() {
        let mut original = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(60, 40)
            .write_to(&mut original, ImageFormat::Jpeg)
            .unwrap();
        let mut bytes = original.into_inner();
        bytes.splice(2..2, *b"\xff\xe1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0");
        let preview = image::load_from_memory(&render(&bytes, None).unwrap()).unwrap();
        assert_eq!((preview.width(), preview.height()), (40, 60));
        let id = Uuid::new_v4();
        assert_ne!(key(id), legacy_key(id));
    }
    #[test]
    fn bounded_preview_preserves_original() {
        let mut original = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1000, 600)
            .write_to(&mut original, ImageFormat::Png)
            .unwrap();
        let before = original.get_ref().clone();
        let preview = render(&before, None).unwrap();
        let decoded = image::load_from_memory(&preview).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (480, 288));
        assert_eq!(original.into_inner(), before);
        assert!(render(b"invalid", None).is_err());
    }
    #[test]
    fn face_crop_uses_upright_pixels_square_margin_and_exact_size() {
        let image = image::RgbImage::from_fn(200, 100, |x, y| image::Rgb([x as u8, y as u8, 90]));
        let mut original = Cursor::new(Vec::new());
        image.write_to(&mut original, ImageFormat::Png).unwrap();
        let crop = render(original.get_ref(), Some([0.4, 0.25, 0.1, 0.2])).unwrap();
        let crop = image::load_from_memory(&crop).unwrap().into_rgb8();
        assert_eq!(crop.dimensions(), (160, 160));
        assert_eq!(crop.get_pixel(0, 0).0, [77, 22, 90]);
        assert_eq!(crop.get_pixel(159, 159).0, [103, 48, 90]);
    }
}
