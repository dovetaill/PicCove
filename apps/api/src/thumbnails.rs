use super::*;
use image::ImageDecoder;
pub fn key(id: Uuid) -> String {
    format!(".thumbnails/{id}-v2.png")
}
pub fn legacy_key(id: Uuid) -> String {
    format!(".thumbnails/{id}.png")
}
fn face_key(id: Uuid) -> String {
    format!(".thumbnails/face-{id}.png")
}
// Callers hold storage_write. The cache stays addressable when the original moves.
pub(super) async fn remove_faces<'a>(
    db: impl sqlx::PgExecutor<'a>,
    directory: &Arc<storage::Directory>,
    image: &ImageRow,
) -> ApiResult<()> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM image_faces WHERE user_id=$1 AND image_id=$2")
            .bind(image.user_id)
            .bind(image.id)
            .fetch_all(db)
            .await
            .map_err(internal)?;
    if ids.is_empty() {
        return Ok(());
    }
    let dir = directory.clone();
    tokio::task::spawn_blocking(move || {
        for id in ids {
            dir.remove(&face_key(id)).map_err(storage::io_error)?;
        }
        Ok(())
    })
    .await
    .map_err(internal)?
}
pub(super) fn remove(dir: &storage::Directory, id: Uuid) -> ApiResult<()> {
    dir.remove(&key(id)).map_err(storage::io_error)?;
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
fn render(bytes: &[u8], face: Option<[f32; 4]>) -> ApiResult<Vec<u8>> {
    let image = upright(bytes)?;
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
    } else {
        image.thumbnail(480, 480)
    };
    let mut output = Cursor::new(Vec::new());
    preview
        .write_to(&mut output, ImageFormat::Png)
        .map_err(internal)?;
    Ok(output.into_inner())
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
    cached_image(
        &headers,
        image_etag("thumb-v2", &row),
        "image/png",
        load(&state, row),
    )
    .await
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
    let cache_key = move || face.map(|(id, _)| face_key(id)).unwrap_or_else(|| key(id));
    let original_location = if face.is_none() {
        Some(storage::image_location(&state.pool, &state.upload_dir, &row).await?)
    } else {
        None
    };
    let upload_directory = state.upload_directory.clone();
    let (dir, cached) = tokio::task::spawn_blocking(move || {
        let dir = match original_location {
            Some(location) => Arc::new(location.open()?),
            None => upload_directory,
        };
        match dir.read(&cache_key()) {
            Ok((bytes, _)) => Ok((dir, Some(bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((dir, None)),
            Err(e) => Err(storage::io_error(e)),
        }
    })
    .await
    .map_err(internal)??;
    if let Some(bytes) = cached {
        return Ok(bytes);
    }
    let _permit = state.thumbnails.acquire().await.map_err(internal)?;
    let source = if face.is_some() {
        Some(storage::read_image(state, &row).await?)
    } else {
        None
    };
    let (bytes, cache) = tokio::task::spawn_blocking(move || -> ApiResult<_> {
        let original = match source {
            Some(bytes) => bytes,
            None => dir.read_original(&row.storage_key)?,
        };
        let bytes = render(&original, face.map(|(_, bbox)| bbox))?;
        let space = dir.available().map_err(storage::io_error)? > DISK_RESERVE + bytes.len() as u64;
        Ok((bytes, space.then_some(dir)))
    })
    .await
    .map_err(internal)??;
    if let Some(dir) = cache {
        let _write = state.storage_write.lock().await;
        let live: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM images i WHERE id=$1 AND deleted_at IS NULL AND storage_root IS NOT DISTINCT FROM $2
             AND i.content_hash IS NOT DISTINCT FROM $5
             AND ($3::uuid IS NULL OR EXISTS(SELECT 1 FROM image_faces f WHERE f.image_id=i.id AND f.id=$3 AND f.bbox=$4)))",
        )
        .bind(id)
        .bind(&row.storage_root)
        .bind(face.map(|(id,_)| id))
        .bind(face.map(|(_,bbox)| bbox.to_vec()))
        .bind(&row.content_hash)
        .fetch_one(&state.pool)
        .await
        .map_err(internal)?;
        if live {
            let cached = bytes.clone();
            tokio::task::spawn_blocking(move || {
                match dir.copy_verified(&cache_key(), &cached, face.map_or(id, |(f, _)| f)) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(e) => {
                        tracing::warn!(image_id = %id, error = %e, "thumbnail cache write skipped")
                    }
                }
            })
            .await
            .map_err(internal)?;
        }
    }
    Ok(bytes)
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
        assert_eq!((preview.width(), preview.height()), (320, 480));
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
