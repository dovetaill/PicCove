use super::*;
use anyhow::{ensure, Result};
use image::{imageops, RgbImage};
use serde_json::{json, Value};
use sqlx::{types::Json as DbJson, PgConnection};
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
};
use tokio::io::AsyncWriteExt;
use tract_onnx::prelude::{
    tvec, Datum, DatumExt, Framework, InferenceModel, InferenceModelExt, IntoRunnable, Tensor,
    TypedRunnableModel,
};

pub(super) const MODEL_REV: &str = "yunet2023mar-sface2021dec-v1";
const STRIDES: [usize; 3] = [8, 16, 32];
const IOU_THRESHOLD: f32 = 0.3;
const TEMPLATE: [[f64; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

struct ModelFile {
    name: &'static str,
    size: u64,
    sha256: &'static str,
    url: &'static str,
}
const MODEL_FILES: [ModelFile; 2] = [
    ModelFile {
        name: "face_detection_yunet_2023mar.onnx",
        size: 232_589,
        sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
        url: "https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx",
    },
    ModelFile {
        name: "face_recognition_sface_2021dec.onnx",
        size: 38_696_353,
        sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
        url: "https://huggingface.co/opencv/face_recognition_sface/resolve/main/face_recognition_sface_2021dec.onnx",
    },
];
type Plan = Arc<TypedRunnableModel>;

fn compile_model(reader: &mut dyn Read, detector: bool) -> Result<Plan> {
    let model = tract_onnx::onnx()
        .model_for_read(reader)
        .context("ONNX 模型解析失败")?;
    build_plan(model, detector).context("ONNX 执行计划构建失败")
}
fn build_plan(mut graph: InferenceModel, detector: bool) -> Result<Plan> {
    let side = if detector { 640 } else { 112 };
    ensure!(
        graph.input_outlets()?.len() == 1,
        "模型必须只有一个图像输入"
    );
    graph.set_input_fact(0, f32::fact([1, 3, side, side]).into())?;
    if detector {
        // Select the named ONNX outlets before optimization can fuse or rename nodes.
        graph.select_outputs_by_name(STRIDES.into_iter().flat_map(|stride| {
            ["cls", "obj", "bbox", "kps"].map(|head| format!("{head}_{stride}"))
        }))?;
    }
    let graph = graph.into_optimized()?;
    let sizes = if detector {
        STRIDES
            .into_iter()
            .flat_map(|s| [1, 1, 4, 10].map(|n| n * (640 / s).pow(2)))
            .collect()
    } else {
        vec![128]
    };
    ensure!(
        graph.output_outlets()?.len() == sizes.len(),
        "模型输出数量不匹配"
    );
    for (i, size) in sizes.into_iter().enumerate() {
        let fact = graph.output_fact(i)?;
        ensure!(
            fact.datum_type == f32::datum_type()
                && fact
                    .shape
                    .as_concrete()
                    .is_some_and(|s| s.iter().product::<usize>() == size),
            "模型输出 {i} 的类型或维度不匹配: {fact:?}"
        );
    }
    Ok(graph.into_runnable()?)
}

impl ModelFile {
    fn verify(&self, size: u64, hash: &str) -> Result<()> {
        ensure!(
            size == self.size,
            "{} 长度不匹配（期望 {}，实际 {size}）",
            self.name,
            self.size
        );
        ensure!(hash == self.sha256, "{} SHA-256 校验失败", self.name);
        Ok(())
    }
}

struct CachedModel {
    signature: String,
    plan: Plan,
}
#[derive(Default)]
struct Download {
    running: bool,
    error: Option<String>,
}
pub(super) struct ModelStore {
    dir: PathBuf,
    cache: [Mutex<Option<CachedModel>>; 2],
    download: Mutex<Download>,
}
struct ModelSnapshot {
    plans: Option<[Plan; 2]>,
    missing: Vec<&'static str>,
    errors: Vec<String>,
}
impl ModelStore {
    pub(super) fn new(upload: &std::path::Path) -> Self {
        Self {
            dir: env::var_os("PICCOVE_MODEL_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| upload.with_file_name("models")),
            cache: Default::default(),
            download: Mutex::default(),
        }
    }

    async fn load(&self, index: usize, spec: &'static ModelFile) -> Result<Option<Plan>> {
        let path = self.dir.join(spec.name);
        let mut slot = self.cache[index].lock().await;
        let metadata = match tokio::fs::metadata(&path).await {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                *slot = None;
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        let signature = storage::signature(&metadata);
        if let Some(entry) = slot.as_ref().filter(|e| e.signature == signature) {
            return Ok(Some(entry.plan.clone()));
        }
        *slot = None;
        let plan = tokio::task::spawn_blocking(move || -> Result<Plan> {
            ensure!(
                metadata.is_file() && metadata.len() == spec.size,
                "{} 文件类型或长度不匹配（期望 {} 字节）",
                spec.name,
                spec.size
            );
            let mut bytes = Vec::with_capacity(spec.size as usize);
            std::fs::File::open(path)?
                .take(spec.size + 1)
                .read_to_end(&mut bytes)?;
            spec.verify(bytes.len() as u64, &storage::hash(&bytes))?;
            compile_model(&mut bytes.as_slice(), index == 0)
        })
        .await??;
        *slot = Some(CachedModel {
            signature,
            plan: plan.clone(),
        });
        Ok(Some(plan))
    }

    async fn inspect(&self) -> ModelSnapshot {
        let mut plans = Vec::new();
        let mut errors = Vec::new();
        let mut missing = Vec::new();
        for (i, spec) in MODEL_FILES.iter().enumerate() {
            match self.load(i, spec).await {
                Ok(Some(plan)) => {
                    plans.push(plan);
                    continue;
                }
                Ok(None) => (),
                Err(e) => errors.push(format!("{}: {e:#}", spec.name)),
            }
            missing.push(spec.name);
        }
        ModelSnapshot {
            plans: plans.try_into().ok(),
            missing,
            errors,
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct FaceConfig {
    pub(super) enabled: bool,
}
pub(super) async fn config<'a>(db: impl sqlx::PgExecutor<'a>) -> ApiResult<FaceConfig> {
    let DbJson(cfg) = sqlx::query_scalar("SELECT face_config FROM settings")
        .fetch_one(db)
        .await
        .map_err(internal)?;
    Ok(cfg)
}
pub(super) async fn config_status(state: &AppState, cfg: &FaceConfig) -> Value {
    let mut snapshot = state.face_models.inspect().await;
    let ready = snapshot.plans.is_some();
    let download = state.face_models.download.lock().await;
    snapshot.errors.extend(download.error.iter().cloned());
    json!({"face_config":cfg, "face_enabled":cfg.enabled, "models_ready":ready,
        "model_dir":state.face_models.dir.to_string_lossy(), "missing_models":snapshot.missing,
        "downloading":download.running, "download_error":(!snapshot.errors.is_empty()).then(|| snapshot.errors.join("；"))})
}

async fn install_models(state: &AppState, missing: &[&str]) -> Result<()> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()?;
    for (index, spec) in MODEL_FILES.iter().enumerate() {
        if missing.contains(&spec.name) {
            let result = async {
                let response = client.get(spec.url).send().await?.error_for_status()?;
                install_model(state, response, index, spec).await
            }
            .await;
            result.with_context(|| spec.name)?;
        }
    }
    Ok(())
}
async fn install_model(
    state: &AppState,
    mut response: reqwest::Response,
    index: usize,
    spec: &ModelFile,
) -> Result<()> {
    let dir = &state.face_models.dir;
    let temp = {
        let _write = state.storage_write.lock().await;
        tokio::fs::create_dir_all(dir).await?;
        tempfile::NamedTempFile::new_in(dir)?
    };
    let result = async {
        let mut writer = tokio::fs::File::from_std(temp.reopen()?);
        let mut size = 0u64;
        let mut hash = Sha256::new();
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            ensure!(size <= spec.size, "下载超过 {} 字节", spec.size);
            hash.update(&chunk);
            writer.write_all(&chunk).await?;
        }
        spec.verify(size, &format!("{:x}", hash.finalize()))?;
        writer.flush().await?;
        writer.sync_all().await?;
        let mut reader = temp.reopen()?;
        tokio::task::spawn_blocking(move || compile_model(&mut reader, index == 0)).await?
    }
    .await;
    let _write = state.storage_write.lock().await;
    match result {
        Ok(plan) => {
            let mut slot = state.face_models.cache[index].lock().await;
            let installed = match temp.persist_noclobber(dir.join(spec.name)) {
                Ok(file) => file,
                Err(e) => {
                    let cause = e.error;
                    e.file
                        .close()
                        .with_context(|| format!("清理临时文件失败（发布错误: {cause}）"))?;
                    return Err(cause).context("原子发布模型失败");
                }
            };
            std::fs::File::open(dir)?.sync_all()?;
            *slot = Some(CachedModel {
                signature: storage::signature(&installed.metadata()?),
                plan,
            });
            Ok(())
        }
        Err(e) => {
            temp.close()
                .with_context(|| format!("清理模型临时文件失败（下载错误: {e:#}）"))?;
            Err(e)
        }
    }
}
async fn download(State(state): State<Arc<AppState>>, headers: HeaderMap) -> ApiResult<StatusCode> {
    administrator(&headers, &state).await?;
    let mut download = state.face_models.download.lock().await;
    if !download.running {
        download.error = None;
        let snapshot = state.face_models.inspect().await;
        if !snapshot.errors.is_empty() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "本地模型无效，请替换损坏的文件，或移除后重新下载。{}",
                    snapshot.errors.join("；")
                ),
            ));
        }
        if snapshot.missing.is_empty() {
            return Ok(StatusCode::OK);
        }
        download.running = true;
        let state = state.clone();
        tokio::spawn(async move {
            let result = install_models(&state, &snapshot.missing).await;
            let mut download = state.face_models.download.lock().await;
            download.running = false;
            if let Err(e) = result {
                tracing::error!(error=%e, "face model download failed");
                download.error = Some(format!("{e:#}"));
            }
        });
    }
    Ok(StatusCode::ACCEPTED)
}

type Vector = [f32; 128];
type BoxRect = [f32; 4]; // x, y, width, height
type Landmarks = [[f64; 2]; 5];

fn encode(v: &Vector) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}
fn decode(bytes: &[u8]) -> ApiResult<Vector> {
    let (chunks, rest) = bytes.as_chunks::<4>();
    let chunks: &[[u8; 4]; 128] = chunks.try_into().map_err(|_| bad("人脸向量长度无效"))?;
    let v = chunks.map(f32::from_le_bytes);
    if !rest.is_empty() || !v.iter().all(|x| x.is_finite()) {
        return Err(bad("人脸向量编码无效"));
    }
    Ok(v)
}
fn dot(a: &Vector, b: &Vector) -> f64 {
    a.iter()
        .zip(b)
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum()
}
fn cosine(unit: &Vector, sum: &Vector) -> f64 {
    let norm = dot(sum, sum).sqrt();
    if norm == 0.0 {
        0.0
    } else {
        dot(unit, sum) / norm
    }
}
struct Centroid {
    sum: Vector,
    count: i32,
}
impl Centroid {
    fn empty() -> Self {
        Self {
            sum: [0.; 128],
            count: 0,
        }
    }
    fn adjust(&mut self, v: &Vector, delta: i32) {
        self.count += delta;
        if self.count == 0 {
            self.sum.fill(0.);
        } else {
            for (s, x) in self.sum.iter_mut().zip(v) {
                *s += delta as f32 * x;
            }
        }
    }
}

// Least-squares, orientation-preserving similarity: [a -b tx; b a ty].
fn similarity(points: &Landmarks) -> Result<[f64; 4]> {
    let mean = |p: &Landmarks, axis: usize| p.iter().map(|v| v[axis]).sum::<f64>() / 5.;
    let (sx, sy) = (mean(points, 0), mean(points, 1));
    let (tx, ty) = (mean(&TEMPLATE, 0), mean(&TEMPLATE, 1));
    let (mut dot, mut cross, mut variance) = (0., 0., 0.);
    for ([x, y], [u, v]) in points.iter().zip(TEMPLATE) {
        let (x, y, u, v) = (x - sx, y - sy, u - tx, v - ty);
        dot += x * u + y * v;
        cross += x * v - y * u;
        variance += x * x + y * y;
    }
    ensure!(variance > 0., "五点关键点重合，无法对齐");
    let (a, b) = (dot / variance, cross / variance);
    ensure!(a * a + b * b > 0., "五点相似变换不可逆");
    Ok([a, b, tx - a * sx + b * sy, ty - b * sx - a * sy])
}

fn aligned_input(image: &RgbImage, points: &Landmarks) -> Result<Tensor> {
    let [a, b, tx, ty] = similarity(points)?;
    let det = a * a + b * b;
    let mut rgb = vec![0f32; 3 * 112 * 112];
    for y in 0..112 {
        for x in 0..112 {
            let (u, v) = (x as f64 - tx, y as f64 - ty);
            let (sx, sy) = ((a * u + b * v) / det, (-b * u + a * v) / det);
            if sx <= -1.
                || sy <= -1.
                || sx >= f64::from(image.width())
                || sy >= f64::from(image.height())
            {
                continue;
            }
            let (ix, iy) = (sx.floor(), sy.floor());
            let (fx, fy) = ((sx - ix) as f32, (sy - iy) as f32);
            let mut pixel = [0f32; 3];
            for (py, wy) in [(iy as i32, 1. - fy), (iy as i32 + 1, fy)] {
                for (px, wx) in [(ix as i32, 1. - fx), (ix as i32 + 1, fx)] {
                    if let Some(p) = image.get_pixel_checked(px as u32, py as u32) {
                        for (out, c) in pixel.iter_mut().zip(p.0) {
                            *out += wx * wy * f32::from(c);
                        }
                    }
                }
            }
            for (c, value) in pixel.into_iter().enumerate() {
                rgb[c * 112 * 112 + y * 112 + x] = value.round();
            }
        }
    }
    Ok(Tensor::from_shape(&[1, 3, 112, 112], &rgb)?)
}

struct Detection {
    bbox: BoxRect,
    points: Landmarks,
    score: f32,
}
fn iou(a: BoxRect, b: BoxRect) -> f32 {
    let overlap = |i: usize| ((a[i] + a[i + 2]).min(b[i] + b[i + 2]) - a[i].max(b[i])).max(0.);
    let area = overlap(0) * overlap(1);
    area / (a[2] * a[3] + b[2] * b[3] - area)
}
fn decode_stride(
    stride: usize,
    cls: &[f32],
    obj: &[f32],
    boxes: &[f32],
    kps: &[f32],
    found: &mut Vec<Detection>,
) -> Result<()> {
    let grid = 640 / stride;
    let s = stride as f32;
    for i in 0..grid * grid {
        let score = (cls[i].clamp(0., 1.) * obj[i].clamp(0., 1.)).sqrt();
        ensure!(score.is_finite(), "YuNet 置信度无效");
        if score < 0.78 {
            continue;
        }
        let (col, row) = ((i % grid) as f32, (i / grid) as f32);
        let offset = &boxes[i * 4..];
        let (cx, cy) = ((col + offset[0]) * s, (row + offset[1]) * s);
        let (w, h) = (offset[2].exp() * s, offset[3].exp() * s);
        let bbox = [cx - 0.5 * w, cy - 0.5 * h, w, h];
        let points: Landmarks = std::array::from_fn(|k| {
            [
                f64::from((col + kps[10 * i + 2 * k]) * s),
                f64::from((row + kps[10 * i + 2 * k + 1]) * s),
            ]
        });
        ensure!(
            bbox.iter().all(|x| x.is_finite()) && points.iter().flatten().all(|x| x.is_finite()),
            "YuNet 坐标无效"
        );
        found.push(Detection {
            bbox,
            points,
            score,
        });
    }
    Ok(())
}
fn suppress(mut found: Vec<Detection>) -> Vec<Detection> {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for face in found {
        if kept
            .iter()
            .all(|other| iou(face.bbox, other.bbox) <= IOU_THRESHOLD)
        {
            kept.push(face);
        }
    }
    kept
}

struct Sample {
    index: i16,
    bbox: BoxRect,
    score: f32,
    embedding: Vector,
}
fn detector_input(image: &RgbImage) -> Result<(Tensor, [u32; 2])> {
    let (w, h) = image.dimensions();
    let scale = (640. / f64::from(w.max(h))).min(1.);
    let size = [w, h].map(|n| (f64::from(n) * scale).round().max(1.) as u32);
    let resized;
    let pixels = if size == [w, h] {
        image
    } else {
        resized = imageops::resize(image, size[0], size[1], imageops::FilterType::Triangle);
        &resized
    };
    let mut bgr = vec![0f32; 3 * 640 * 640];
    for (x, y, p) in pixels.enumerate_pixels() {
        for c in 0..3 {
            bgr[c * 640 * 640 + y as usize * 640 + x as usize] = f32::from(p[2 - c]);
        }
    }
    Ok((Tensor::from_shape(&[1, 3, 640, 640], &bgr)?, size))
}
fn infer(plans: [Plan; 2], bytes: &[u8]) -> Result<Vec<Sample>> {
    let image = thumbnails::upright(bytes)
        .map_err(|e| anyhow::anyhow!(e.1))?
        .into_rgb8();
    let (input, [rw, rh]) = detector_input(&image)?;
    let outputs = plans[0]
        .run(tvec!(input.into()))
        .context("YuNet 推理失败")?;
    let mut found = Vec::new();
    for (stride, heads) in STRIDES.into_iter().zip(outputs.chunks_exact(4)) {
        let head = |i: usize| heads[i].try_as_plain_ram()?.as_slice::<f32>();
        decode_stride(stride, head(0)?, head(1)?, head(2)?, head(3)?, &mut found)?;
    }
    let (w, h) = (image.width() as f32, image.height() as f32);
    let (sx, sy) = (w / rw as f32, h / rh as f32);
    let mut samples = Vec::new();
    for mut face in suppress(found) {
        let [x, y, bw, bh] = face.bbox;
        let (left, top) = ((x * sx).clamp(0., w), (y * sy).clamp(0., h));
        let width = ((x + bw) * sx).clamp(0., w) - left;
        let height = ((y + bh) * sy).clamp(0., h) - top;
        if width.min(height) < 44. {
            continue;
        }
        for p in &mut face.points {
            p[0] = (p[0] * f64::from(sx)).clamp(0., f64::from(image.width() - 1));
            p[1] = (p[1] * f64::from(sy)).clamp(0., f64::from(image.height() - 1));
        }
        let input = aligned_input(&image, &face.points)?;
        let outputs = plans[1]
            .run(tvec!(input.into()))
            .context("SFace 推理失败")?;
        let v: &Vector = outputs[0]
            .try_as_plain_ram()?
            .as_slice::<f32>()?
            .try_into()?;
        let norm = dot(v, v).sqrt();
        ensure!(
            norm.is_finite() && norm > 0.,
            "SFace 输出不是有效的 128 维特征"
        );
        samples.push(Sample {
            index: samples.len().try_into()?,
            bbox: [left / w, top / h, width / w, height / h],
            score: face.score,
            embedding: v.map(|x| (f64::from(x) / norm) as f32),
        });
    }
    Ok(samples)
}

#[derive(FromRow)]
struct StoredFace {
    id: Uuid,
    face_index: i16,
    bbox: Vec<f32>,
    score: f32,
    embedding: Vec<u8>,
    person_id: Option<Uuid>,
    decision: String,
}
impl StoredFace {
    fn rect(&self) -> ApiResult<BoxRect> {
        self.bbox
            .as_slice()
            .try_into()
            .map_err(|_| bad("人脸边界框维度无效"))
    }
    fn sample(&self) -> ApiResult<Sample> {
        Ok(Sample {
            index: self.face_index,
            bbox: self.rect()?,
            score: self.score,
            embedding: decode(&self.embedding)?,
        })
    }
}
async fn stored_faces(
    conn: &mut PgConnection,
    owner: Uuid,
    image: Uuid,
) -> ApiResult<Vec<StoredFace>> {
    sqlx::query_as("SELECT * FROM image_faces WHERE user_id=$1 AND image_id=$2 ORDER BY face_index")
        .bind(owner)
        .bind(image)
        .fetch_all(conn)
        .await
        .map_err(internal)
}
struct Person {
    revision: String,
    center: Centroid,
}
async fn lock_people(
    conn: &mut PgConnection,
    owner: Uuid,
    ids: &[Uuid],
    candidates: Option<&str>,
) -> ApiResult<BTreeMap<Uuid, Person>> {
    let rows: Vec<(Uuid, String, Vec<u8>, i32)> = sqlx::query_as(
        "SELECT id,model_rev,sum_vec,sample_count FROM people WHERE user_id=$1
         AND (id=ANY($2) OR (model_rev=$3 AND sample_count>0)) ORDER BY id FOR UPDATE",
    )
    .bind(owner)
    .bind(ids)
    .bind(candidates)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    let mut people = BTreeMap::new();
    for (id, revision, bytes, count) in rows {
        people.insert(
            id,
            Person {
                revision,
                center: Centroid {
                    sum: decode(&bytes)?,
                    count,
                },
            },
        );
    }
    if let Some(id) = ids.iter().find(|id| !people.contains_key(id)) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            format!("人物 {id} 不存在"),
        ));
    }
    Ok(people)
}
async fn save_center(
    conn: &mut PgConnection,
    owner: Uuid,
    id: Uuid,
    center: &Centroid,
) -> ApiResult<()> {
    sqlx::query(
        "UPDATE people SET sum_vec=$3,sample_count=$4,updated_at=NOW() WHERE user_id=$1 AND id=$2",
    )
    .bind(owner)
    .bind(id)
    .bind(encode(&center.sum))
    .bind(center.count)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}
async fn new_person(
    conn: &mut PgConnection,
    owner: Uuid,
    revision: &str,
    name: Option<&str>,
    v: &Vector,
) -> ApiResult<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO people(id,user_id,model_rev,name,sum_vec,sample_count)
        VALUES($1,$2,$3,$4,$5,1)",
    )
    .bind(id)
    .bind(owner)
    .bind(revision)
    .bind(name)
    .bind(encode(v))
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(id)
}
fn recomputed(embeddings: &[Vec<u8>]) -> ApiResult<Centroid> {
    let mut center = Centroid::empty();
    for bytes in embeddings {
        center.adjust(&decode(bytes)?, 1);
    }
    Ok(center)
}
async fn recount(conn: &mut PgConnection, owner: Uuid, id: Uuid) -> ApiResult<()> {
    let embeddings = sqlx::query_scalar("SELECT f.embedding FROM image_faces f JOIN images i ON i.id=f.image_id
        WHERE f.user_id=$1 AND f.person_id=$2 AND i.deleted_at IS NULL AND i.trashed_at IS NULL ORDER BY f.image_id,f.face_index")
        .bind(owner).bind(id).fetch_all(&mut *conn).await.map_err(internal)?;
    save_center(conn, owner, id, &recomputed(&embeddings)?).await
}
fn subtract(people: &mut BTreeMap<Uuid, Person>, faces: &[StoredFace]) -> ApiResult<HashSet<Uuid>> {
    let mut changed = HashSet::new();
    for face in faces {
        if let Some(id) = face.person_id {
            people
                .get_mut(&id)
                .expect("locked member")
                .center
                .adjust(&decode(&face.embedding)?, -1);
            changed.insert(id);
        }
    }
    Ok(changed)
}
async fn recount_people(conn: &mut PgConnection, owner: Uuid, ids: &[Uuid]) -> ApiResult<()> {
    if !ids.is_empty() {
        for id in lock_people(conn, owner, ids, None).await?.into_keys() {
            recount(conn, owner, id).await?;
        }
    }
    Ok(())
}
pub(super) async fn sync_image(conn: &mut PgConnection, owner: Uuid, image: Uuid) -> ApiResult<()> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT person_id FROM image_faces
        WHERE user_id=$1 AND image_id=$2 AND person_id IS NOT NULL ORDER BY person_id",
    )
    .bind(owner)
    .bind(image)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    recount_people(conn, owner, &ids).await
}
pub(super) async fn rotate_image(
    conn: &mut PgConnection,
    owner: Uuid,
    image: Uuid,
    clockwise: bool,
) -> ApiResult<()> {
    sqlx::query("UPDATE image_faces SET bbox=CASE WHEN $3 THEN
        ARRAY[LEAST(1,GREATEST(0,1-bbox[2]-bbox[4])), LEAST(1,GREATEST(0,bbox[1])), bbox[4], bbox[3]]
        ELSE ARRAY[LEAST(1,GREATEST(0,bbox[2])), LEAST(1,GREATEST(0,1-bbox[1]-bbox[3])), bbox[4], bbox[3]] END
        WHERE user_id=$1 AND image_id=$2")
        .bind(owner).bind(image).bind(clockwise).execute(&mut *conn).await.map_err(internal)?;
    enqueue(conn, owner, image).await
}
pub(super) async fn enqueue(conn: &mut PgConnection, owner: Uuid, image: Uuid) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO face_scans(user_id,image_id,model_rev,status)
        SELECT $1,$2,$3,'pending' FROM settings WHERE face_config @> $4::jsonb
        ON CONFLICT (user_id,image_id) DO UPDATE SET model_rev=EXCLUDED.model_rev,status='pending',
        attempts=0,next_attempt=NOW(),error='',updated_at=NOW()",
    )
    .bind(owner)
    .bind(image)
    .bind(MODEL_REV)
    .bind(DbJson(FaceConfig { enabled: true }))
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}
pub(super) async fn backfill(pool: &PgPool, owner: Uuid) -> ApiResult<u64> {
    let mut tx = pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, owner).await?;
    let queued = sqlx::query("INSERT INTO face_scans(user_id,image_id,model_rev,status)
        SELECT i.user_id,i.id,$2,'pending' FROM images i LEFT JOIN face_scans s ON s.user_id=i.user_id AND s.image_id=i.id
        WHERE i.user_id=$1 AND i.media_kind='image' AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND (s.image_id IS NULL OR s.status='failed' OR s.model_rev<>$2)
        ORDER BY i.id FOR UPDATE OF i
        ON CONFLICT(user_id,image_id) DO UPDATE SET model_rev=EXCLUDED.model_rev,status='pending',
        attempts=0,error='',next_attempt=NOW(),updated_at=NOW() WHERE face_scans.status='failed' OR face_scans.model_rev<>EXCLUDED.model_rev")
        .bind(owner).bind(MODEL_REV).execute(&mut *tx).await.map_err(internal)?.rows_affected();
    tx.commit().await.map_err(internal)?;
    Ok(queued)
}

struct Scan {
    image: ImageRow,
    attempt: i32,
    replacing: bool,
    reuse: Option<Vec<StoredFace>>,
}
const REUSABLE_SOURCE: &str = "SELECT j.id FROM images j JOIN face_scans done ON done.user_id=j.user_id AND done.image_id=j.id
    WHERE j.user_id=i.user_id AND j.content_hash=i.content_hash AND j.id<>i.id AND j.deleted_at IS NULL AND j.trashed_at IS NULL
      AND done.status='completed' AND done.model_rev=s.model_rev ORDER BY j.id LIMIT 1";
async fn claim(pool: &PgPool, ready: bool) -> ApiResult<Option<Scan>> {
    let mut tx = pool.begin().await.map_err(internal)?;
    // The user is the first and only row locked by this selection. A completed
    // zero-face scan also qualifies as a reusable source.
    let candidate: Option<(Uuid,Uuid)> = sqlx::query_as(&format!(
        "SELECT u.id,i.id FROM face_scans s JOIN images i ON i.id=s.image_id JOIN users u ON u.id=s.user_id
         WHERE i.media_kind='image' AND s.status='pending' AND s.model_rev=$1 AND s.next_attempt<=NOW() AND i.deleted_at IS NULL AND i.trashed_at IS NULL
           AND ($2 OR EXISTS({REUSABLE_SOURCE})) ORDER BY s.next_attempt,s.image_id LIMIT 1 FOR UPDATE OF u SKIP LOCKED"))
        .bind(MODEL_REV).bind(ready).fetch_optional(&mut *tx).await.map_err(internal)?;
    let Some((owner, id)) = candidate else {
        return Ok(None);
    };
    // Refresh the snapshot under the owner lock: either image could have been
    // deleted or requeued while the selection above was looking for work.
    let row = sqlx::query(&format!("SELECT i.*,({REUSABLE_SOURCE}) AS source FROM images i JOIN face_scans s ON s.image_id=i.id
        WHERE i.id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND s.status='pending' AND s.model_rev=$2 AND s.next_attempt<=NOW() FOR UPDATE OF i,s"))
        .bind(id).bind(MODEL_REV).fetch_optional(&mut *tx).await.map_err(internal)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let source: Option<Uuid> = row.try_get("source").map_err(internal)?;
    if source.is_none() && !ready {
        return Ok(None);
    }
    let image = ImageRow::from_row(&row).map_err(internal)?;
    let (attempt,replacing) = sqlx::query_as("UPDATE face_scans SET status='running',attempts=attempts+1,updated_at=NOW()
        WHERE user_id=$1 AND image_id=$2 RETURNING attempts,EXISTS(SELECT 1 FROM image_faces WHERE user_id=$1 AND image_id=$2)")
        .bind(owner).bind(id).fetch_one(&mut *tx).await.map_err(internal)?;
    let reuse = if let Some(id) = source {
        Some(stored_faces(&mut tx, owner, id).await?)
    } else {
        None
    };
    tx.commit().await.map_err(internal)?;
    Ok(Some(Scan {
        image,
        attempt,
        replacing,
        reuse,
    }))
}
async fn lock_running(conn: &mut PgConnection, scan: &Scan) -> ApiResult<bool> {
    Ok(sqlx::query("WITH owner AS MATERIALIZED (SELECT id FROM users WHERE id=$1 FOR UPDATE)
        SELECT s.image_id FROM owner u JOIN face_scans s ON s.user_id=u.id JOIN images i ON i.id=s.image_id
        WHERE i.id=$2 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND s.status='running' AND s.model_rev=$3 AND s.attempts=$4 AND i.content_hash IS NOT DISTINCT FROM $5
        FOR UPDATE OF i,s")
        .bind(scan.image.user_id).bind(scan.image.id).bind(MODEL_REV).bind(scan.attempt).bind(&scan.image.content_hash)
        .fetch_optional(conn).await.map_err(internal)?.is_some())
}
async fn insert_face(
    conn: &mut PgConnection,
    owner: Uuid,
    image: Uuid,
    face: Uuid,
    sample: &Sample,
    person: Option<Uuid>,
    decision: &str,
) -> ApiResult<()> {
    sqlx::query("INSERT INTO image_faces(id,user_id,image_id,face_index,bbox,score,embedding,person_id,decision)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(face).bind(owner).bind(image).bind(sample.index).bind(sample.bbox.as_slice()).bind(sample.score)
        .bind(encode(&sample.embedding)).bind(person).bind(decision).execute(conn).await.map_err(internal)?;
    Ok(())
}
fn closest(people: &BTreeMap<Uuid, Person>, used: &HashSet<Uuid>, v: &Vector) -> Option<Uuid> {
    people
        .iter()
        .filter(|(id, p)| p.revision == MODEL_REV && p.center.count > 0 && !used.contains(*id))
        .map(|(&id, p)| (id, cosine(v, &p.center.sum)))
        .filter(|(_, s)| *s >= 0.45)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}
async fn assign_scan(
    conn: &mut PgConnection,
    owner: Uuid,
    image: Uuid,
    mut samples: Vec<Sample>,
) -> ApiResult<()> {
    let old = stored_faces(conn, owner, image).await?;
    let ids: Vec<_> = old.iter().filter_map(|f| f.person_id).collect();
    let mut people = lock_people(conn, owner, &ids, Some(MODEL_REV)).await?;
    let mut changed = HashSet::new();
    if !old.is_empty() {
        sqlx::query("DELETE FROM image_faces WHERE user_id=$1 AND image_id=$2")
            .bind(owner)
            .bind(image)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
    }
    // Detector ordering can change across revisions. Match curated decisions by
    // position, reserving their people before any automatic assignment.
    let mut previous_faces = Vec::new();
    let mut used = HashSet::new();
    for f in &old {
        if f.decision != "auto" {
            used.extend(f.person_id);
        }
        previous_faces.push((f.rect()?, f));
    }
    samples.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.index.cmp(&b.index)));
    for sample in samples {
        let previous = previous_faces
            .iter()
            .enumerate()
            .map(|(i, (bbox, f))| (i, f.decision != "auto", iou(*bbox, sample.bbox)))
            .filter(|(_, _, overlap)| *overlap > IOU_THRESHOLD)
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)))
            .map(|(i, _, _)| previous_faces.remove(i).1);
        let face = previous.map(|f| f.id).unwrap_or_else(Uuid::new_v4);
        let decision = previous.map_or("auto", |f| f.decision.as_str());
        let person = if decision == "auto" {
            closest(&people, &used, &sample.embedding)
        } else {
            previous.and_then(|f| f.person_id)
        };
        let person = if let Some(id) = person {
            people
                .get_mut(&id)
                .expect("locked member")
                .center
                .adjust(&sample.embedding, 1);
            changed.insert(id);
            Some(id)
        } else if decision == "auto" {
            Some(new_person(conn, owner, MODEL_REV, None, &sample.embedding).await?)
        } else {
            None
        };
        used.extend(person);
        insert_face(conn, owner, image, face, &sample, person, decision).await?;
    }
    // Negative indices retain a manually curated region no longer returned by
    // the detector. Only actual model outputs are reused for another image.
    for (index, (_, f)) in previous_faces
        .into_iter()
        .filter(|(_, f)| f.decision != "auto")
        .enumerate()
    {
        let mut sample = f.sample()?;
        sample.index = -1 - i16::try_from(index).map_err(internal)?;
        if let Some(id) = f.person_id {
            people
                .get_mut(&id)
                .expect("locked member")
                .center
                .adjust(&sample.embedding, 1);
        }
        insert_face(conn, owner, image, f.id, &sample, f.person_id, &f.decision).await?;
    }
    // Match against the pre-scan centroids so a named singleton can keep its
    // identity on retry. Remove all old contributions before persisting totals.
    changed.extend(subtract(&mut people, &old)?);
    for id in changed {
        save_center(conn, owner, id, &people[&id].center).await?;
    }
    Ok(())
}
async fn process(state: &AppState, scan: &Scan, plans: Option<[Plan; 2]>) -> ApiResult<()> {
    let samples = if let Some(rows) = &scan.reuse {
        rows.iter()
            .filter(|f| f.face_index >= 0)
            .map(StoredFace::sample)
            .collect::<ApiResult<_>>()?
    } else {
        let bytes = storage::read_image_bounded(state, &scan.image).await?;
        let plans = plans.expect("claim requires models or a completed source");
        tokio::task::spawn_blocking(move || infer(plans, &bytes))
            .await
            .context("本地人脸推理任务中断")
            .and_then(|result| result)
            .map_err(|e| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("本地人脸推理失败: {e:#}"),
                )
            })?
    };
    let _write = if scan.replacing {
        Some(state.storage_write.lock().await)
    } else {
        None
    };
    let mut tx = state.pool.begin().await.map_err(internal)?;
    if !lock_running(&mut tx, scan).await? {
        return Ok(());
    }
    if scan.replacing {
        let faces = thumbnails::face_ids(&mut *tx, &scan.image).await?;
        thumbnails::remove_faces(&state.upload_directory, faces).await?;
    }
    assign_scan(&mut tx, scan.image.user_id, scan.image.id, samples).await?;
    sqlx::query("UPDATE face_scans SET status='completed',error='',updated_at=NOW() WHERE user_id=$1 AND image_id=$2")
        .bind(scan.image.user_id).bind(scan.image.id).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)
}
async fn step(state: &AppState) -> ApiResult<bool> {
    if !config(&state.pool).await?.enabled {
        return Ok(false);
    }
    let snapshot = state.face_models.inspect().await;
    let Some(scan) = claim(&state.pool, snapshot.plans.is_some()).await? else {
        return Ok(false);
    };
    if let Err(e) = process(state, &scan, snapshot.plans).await {
        tracing::warn!(image_id=%scan.image.id, error=%e.1, "face scan failed");
        let mut tx = state.pool.begin().await.map_err(internal)?;
        if lock_running(&mut tx, &scan).await? {
            sqlx::query("UPDATE face_scans SET status=CASE WHEN attempts>=3 THEN 'failed' ELSE 'pending' END,
                error=$3,next_attempt=NOW()+attempts*interval '15 seconds',updated_at=NOW() WHERE user_id=$1 AND image_id=$2")
                .bind(scan.image.user_id).bind(scan.image.id).bind(e.1).execute(&mut *tx).await.map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
    }
    Ok(true)
}
pub(super) async fn faces_worker(
    state: Arc<AppState>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    while !*stop.borrow() {
        match step(&state).await {
            Ok(true) => continue,
            Ok(false) => (),
            Err(e) => tracing::error!(error=%e.1,"face worker failed"),
        }
        tokio::select! { _ = stop.changed() => break, _ = tokio::time::sleep(Duration::from_secs(2)) => {} }
    }
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/admin/smart-config/models/download", post(download))
        .route("/api/v1/faces/{id}/thumbnail", get(thumbnail))
        .route("/api/v1/albums/smart/people", get(list_people))
        .route("/api/v1/albums/smart/people/{id}", patch(edit_person))
        .route("/api/v1/albums/smart/people/{id}/merge", post(merge))
        .route("/api/v1/images/{id}/faces", get(image_faces))
        .route("/api/v1/images/{id}/faces/{face_id}", patch(edit_face))
}
async fn thumbnail(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let row = sqlx::query(
        "SELECT i.*,f.bbox FROM image_faces f JOIN images i ON i.id=f.image_id
        WHERE f.id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let image = ImageRow::from_row(&row).map_err(internal)?;
    ai::authorize_image(&state, &headers, &image).await?;
    let bbox: BoxRect = row
        .try_get::<Vec<f32>, _>("bbox")
        .map_err(internal)?
        .try_into()
        .map_err(internal)?;
    let [x, y, w, h] = bbox.map(f32::to_bits);
    let etag = image_etag(&format!("face-{id}-{x:08x}{y:08x}{w:08x}{h:08x}"), &image);
    let mut response = cached_image(
        &headers,
        etag,
        thumbnails::load_crop(&state, image, Some((id, bbox))),
    )
    .await?;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(response)
}

const GROUPS: &str = "FROM people p JOIN image_faces f ON f.user_id=p.user_id AND f.person_id=p.id
    JOIN images i ON i.id=f.image_id WHERE p.user_id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL";
const SINGLETON: &str = "COUNT(DISTINCT f.image_id)=1 AND p.name IS NULL";
#[derive(Deserialize)]
struct PeopleQuery {
    #[serde(default)]
    include_hidden: bool,
    #[serde(default)]
    include_singletons: bool,
}
#[derive(Serialize, FromRow)]
struct PersonAlbum {
    hidden: bool,
    id: Uuid,
    name: Option<String>,
    image_count: i64,
    cover_face_id: Option<Uuid>,
    is_singleton: bool,
}
async fn list_people(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<PeopleQuery>,
) -> ApiResult<Json<Vec<PersonAlbum>>> {
    let user = authenticate(&headers, &state).await?;
    let rows = sqlx::query_as(&format!(
        "SELECT * FROM (SELECT p.id,p.name,p.hidden,COUNT(DISTINCT f.image_id) AS image_count,
        (ARRAY_AGG(f.id ORDER BY (f.id = p.cover_face_id) IS TRUE DESC, f.score DESC,f.id)
         FILTER(WHERE {COVER_VISIBLE}))[1] AS cover_face_id,({SINGLETON}) AS is_singleton {GROUPS}
         AND ($4 OR NOT p.hidden) GROUP BY p.id) albums
        WHERE $3 OR NOT is_singleton ORDER BY image_count DESC,name NULLS LAST,id"
    ))
    .bind(user.id)
    .bind(user.is_admin)
    .bind(query.include_singletons)
    .bind(query.include_hidden)
    .fetch_all(&state.pool)
    .await
    .map_err(internal)?;
    Ok(Json(rows))
}
pub(super) async fn summary(state: &AppState, user: &User) -> ApiResult<Value> {
    let (ready,singletons,pending,cfg): (i64,i64,i64,DbJson<FaceConfig>) = sqlx::query_as(&format!(
        "SELECT COUNT(*) FILTER(WHERE NOT singleton),COUNT(*) FILTER(WHERE singleton),
         (SELECT COUNT(*) FROM face_scans s JOIN images i ON i.id=s.image_id WHERE s.user_id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL
          AND s.status IN ('pending','running')), (SELECT face_config FROM settings)
         FROM (SELECT ({SINGLETON}) AS singleton {GROUPS} AND NOT p.hidden GROUP BY p.id) albums"))
        .bind(user.id).fetch_one(&state.pool).await.map_err(internal)?;
    Ok(
        json!({"ready_count":ready,"singleton_count":singletons,"pending_count":pending,"enabled":cfg.enabled,
        "models_ready":state.face_models.inspect().await.plans.is_some()}),
    )
}
fn person_name(name: &str) -> ApiResult<Option<String>> {
    let name = name.trim();
    if name.chars().count() > 50 {
        return Err(bad("人物名称最多 50 个字符"));
    }
    Ok((!name.is_empty()).then(|| name.to_owned()))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonPatch {
    #[serde(default, deserialize_with = "deserialize_nullable")]
    name: Option<Option<String>>,
    hidden: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    cover_face_id: Option<Option<Uuid>>,
}
async fn edit_person(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<PersonPatch>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let name = input
        .name
        .as_ref()
        .and_then(|v| v.as_deref())
        .map(person_name)
        .transpose()?
        .flatten();
    let cover = input.cover_face_id.flatten();
    let mut tx = state.pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, user.id).await?;
    if let Some(face) = cover {
        sqlx::query(&format!("SELECT i.id FROM images i JOIN image_faces f ON f.image_id=i.id
            WHERE f.user_id=$1 AND f.id=$3 AND f.person_id=$4 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND ({COVER_VISIBLE}) FOR UPDATE OF i"))
            .bind(user.id).bind(user.is_admin).bind(face).bind(id).fetch_optional(&mut *tx).await.map_err(internal)?
            .ok_or_else(|| bad("封面必须是该人物在可见图片中的人脸"))?;
    }
    let updated = sqlx::query(
        "UPDATE people SET name=CASE WHEN $3 THEN $4 ELSE name END,hidden=COALESCE($5,hidden),
        cover_face_id=CASE WHEN $6 THEN $7 ELSE cover_face_id END,updated_at=NOW()
        WHERE id=(SELECT id FROM people WHERE user_id=$1 AND id=$2 FOR UPDATE)",
    )
    .bind(user.id)
    .bind(id)
    .bind(input.name.is_some())
    .bind(name)
    .bind(input.hidden)
    .bind(input.cover_face_id.is_some())
    .bind(cover)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if updated.rows_affected() == 0 {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Merge {
    target_id: Uuid,
}
async fn merge(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(source): Path<Uuid>,
    Json(input): Json<Merge>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let target = input.target_id;
    if source == target {
        return Err(bad("不能将人物合并到自身"));
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, user.id).await?;
    let ids = [source.min(target), source.max(target)];
    sqlx::query("SELECT i.id FROM images i JOIN face_scans s ON s.image_id=i.id WHERE i.user_id=$1
        AND EXISTS(SELECT 1 FROM image_faces f WHERE f.user_id=$1 AND f.image_id=i.id AND f.person_id=ANY($2))
        ORDER BY i.id FOR UPDATE OF i,s")
        .bind(user.id).bind(&ids[..]).execute(&mut *tx).await.map_err(internal)?;
    lock_people(&mut tx, user.id, &ids, None).await?;
    // Keep the target's existing face in a group photo. The other detection
    // remains inspectable, with no contribution to either centroid.
    sqlx::query("WITH ranked AS (SELECT id,ROW_NUMBER() OVER (PARTITION BY image_id
          ORDER BY (person_id=$3) DESC,score DESC,face_index,id) AS position FROM image_faces
          WHERE user_id=$1 AND person_id IN ($2,$3))
        UPDATE image_faces f SET person_id=NULL,decision='ignored' FROM ranked WHERE ranked.id=f.id AND ranked.position>1")
        .bind(user.id).bind(source).bind(target).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query(
        "UPDATE image_faces SET person_id=$3,decision='manual' WHERE user_id=$1 AND person_id=$2",
    )
    .bind(user.id)
    .bind(source)
    .bind(target)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    recount(&mut tx, user.id, target).await?;
    sqlx::query("DELETE FROM people WHERE user_id=$1 AND id=$2")
        .bind(user.id)
        .bind(source)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
async fn image_faces(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    let faces = sqlx::query_scalar("SELECT COALESCE((SELECT jsonb_agg(jsonb_build_object(
        'id',f.id,'bbox',f.bbox,'score',f.score,'person_id',f.person_id,'person_name',p.name,'decision',f.decision)
        ORDER BY f.score DESC,f.face_index) FROM image_faces f LEFT JOIN people p ON p.user_id=f.user_id AND p.id=f.person_id
        WHERE f.user_id=i.user_id AND f.image_id=i.id),'[]'::jsonb)
        FROM images i WHERE i.user_id=$1 AND i.id=$2 AND i.deleted_at IS NULL AND i.trashed_at IS NULL")
        .bind(user.id).bind(id).fetch_optional(&state.pool).await.map_err(internal)?.ok_or_else(missing)?;
    Ok(Json(faces))
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum FaceAction {
    Assign { person_id: Uuid },
    Split { name: Option<String> },
    Ignore,
}
async fn edit_face(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((image, id)): Path<(Uuid, Uuid)>,
    Json(action): Json<FaceAction>,
) -> ApiResult<StatusCode> {
    let user = authenticate(&headers, &state).await?;
    let mut tx = state.pool.begin().await.map_err(internal)?;
    lock_user(&mut tx, user.id).await?;
    let (old, bytes, revision): (Option<Uuid>, Vec<u8>, String) = sqlx::query_as(
        "SELECT f.person_id,f.embedding,s.model_rev
        FROM images i JOIN face_scans s ON s.image_id=i.id JOIN image_faces f ON f.image_id=i.id
        WHERE f.user_id=$1 AND i.id=$2 AND f.id=$3 AND i.deleted_at IS NULL AND i.trashed_at IS NULL FOR UPDATE OF i,s",
    )
    .bind(user.id)
    .bind(image)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let mut ids: Vec<_> = old.into_iter().collect();
    if let FaceAction::Assign { person_id } = action {
        ids.push(person_id);
    }
    let locked = lock_people(&mut tx, user.id, &ids, None).await?;
    let (person, decision) = match action {
        FaceAction::Assign { person_id } => {
            let duplicate: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM image_faces WHERE user_id=$1 AND image_id=$2
                AND person_id=$3 AND id<>$4)",
            )
            .bind(user.id)
            .bind(image)
            .bind(person_id)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
            if duplicate {
                return Err(conflict("这张图片中已有另一张脸归属该人物"));
            }
            (Some(person_id), "manual")
        }
        FaceAction::Split { name } => {
            let name = name.as_deref().map(person_name).transpose()?.flatten();
            let person = new_person(
                &mut tx,
                user.id,
                &revision,
                name.as_deref(),
                &decode(&bytes)?,
            )
            .await?;
            (Some(person), "manual")
        }
        FaceAction::Ignore => (None, "ignored"),
    };
    sqlx::query("UPDATE image_faces SET person_id=$4,decision=$5 WHERE user_id=$1 AND image_id=$2 AND id=$3")
        .bind(user.id).bind(image).bind(id).bind(person).bind(decision)
        .execute(&mut *tx).await.map_err(internal)?;
    for id in locked.keys() {
        recount(&mut tx, user.id, *id).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use image::Rgb;
    use tract_onnx::pb;

    #[test]
    fn five_point_similarity_and_inverse_rgb_sampling() {
        let (a, b, tx, ty) = (1.25, -0.75, 18., -7.);
        let det = a * a + b * b;
        let source = TEMPLATE.map(|[x, y]| {
            [
                (a * (x - tx) + b * (y - ty)) / det,
                (-b * (x - tx) + a * (y - ty)) / det,
            ]
        });
        for (actual, want) in similarity(&source).unwrap().into_iter().zip([a, b, tx, ty]) {
            assert!((actual - want).abs() < 1e-10);
        }
        assert!(similarity(&[[1., 2.]; 5]).is_err());
        let image = RgbImage::from_fn(120, 120, |x, y| Rgb([x as u8, y as u8, 201]));
        let shifted = TEMPLATE.map(|[x, y]| [x + 2.75, y + 4.25]);
        let aligned = aligned_input(&image, &shifted).unwrap();
        let channels = aligned
            .try_as_plain_ram()
            .unwrap()
            .as_slice::<f32>()
            .unwrap();
        assert_eq!(
            [
                channels[113],
                channels[112 * 112 + 113],
                channels[2 * 112 * 112 + 113]
            ],
            [4., 5., 201.]
        );
        let (input, size) = detector_input(&image).unwrap();
        let bgr = input.try_as_plain_ram().unwrap().as_slice::<f32>().unwrap();
        assert_eq!(size, [120, 120]);
        assert_eq!(
            [bgr[642], bgr[640 * 640 + 642], bgr[2 * 640 * 640 + 642]],
            [201., 1., 2.]
        );
        assert_eq!((bgr[120], bgr[120 * 640]), (0., 0.));
    }

    #[test]
    fn yunet_stride_decode_and_nms() {
        for stride in STRIDES {
            let grid = 640 / stride;
            let n = grid * grid;
            let mut cls = vec![0.; n];
            let mut obj = cls.clone();
            let mut boxes = vec![0.; n * 4];
            let mut points = vec![0.; n * 10];
            let i = 4 * grid + 5;
            for (cell, score, dx) in [
                (i, 1.2, 0.25),
                (i + 1, 0.82, -0.75),
                (i + 6, 0.81, 0.25),
                (i + 8, 0.60, 0.25),
            ] {
                cls[cell] = score;
                obj[cell] = 0.81;
                boxes[4 * cell..4 * cell + 4].copy_from_slice(&[dx, 0.5, 2f32.ln(), 3f32.ln()]);
                for (j, p) in points[cell * 10..cell * 10 + 10].iter_mut().enumerate() {
                    *p = j as f32 / 10.;
                }
            }
            let mut detections = Vec::new();
            decode_stride(stride, &cls, &obj, &boxes, &points, &mut detections).unwrap();
            assert_eq!(detections.len(), 3);
            let kept = suppress(detections);
            assert_eq!(kept.len(), 2);
            let s = stride as f32;
            assert!((kept[0].score - 0.9).abs() < 1e-6);
            for (v, want) in kept[0].bbox.iter().zip([4.25 * s, 3. * s, 2. * s, 3. * s]) {
                assert!((v - want).abs() < 1e-4);
            }
            for (k, [x, y]) in kept[0].points.iter().enumerate() {
                assert!((x - (5. + (2 * k) as f64 / 10.) * s as f64).abs() < 1e-4);
                assert!((y - (4. + (2 * k + 1) as f64 / 10.) * s as f64).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn incremental_removal_matches_deduplicated_merge_recount() {
        let mut a = [0.; 128];
        a[0] = 1.;
        let mut b = [0.; 128];
        b[1] = 1.;
        let mut c = [0.; 128];
        c[..2].copy_from_slice(&[0.6, 0.8]);
        let mut center = Centroid::empty();
        for v in [&a, &b, &c] {
            center.adjust(v, 1);
        }
        center.adjust(&b, -1);
        let merged = recomputed(&[encode(&a), encode(&c)]).unwrap();
        assert_eq!(center.count, merged.count);
        for (actual, want) in center.sum.iter().zip(merged.sum) {
            assert!((actual - want).abs() < 1e-6);
        }
        assert!((cosine(&a, &center.sum) - 2. / 5f64.sqrt()).abs() < 1e-6);
        let id = Uuid::from_u128(1);
        let people = BTreeMap::from([(
            id,
            Person {
                revision: MODEL_REV.into(),
                center: merged,
            },
        )]);
        assert_eq!(closest(&people, &HashSet::new(), &a), Some(id));
        assert_eq!(closest(&people, &HashSet::from([id]), &a), None);
        assert_eq!(closest(&people, &HashSet::new(), &b), None); // 1/sqrt(5) < 0.45
        center.adjust(&c, -1);
        center.adjust(&a, -1);
        assert_eq!((center.count, center.sum), (0, [0.; 128]));
        assert_eq!(&encode(&a)[..4], &[0, 0, 128, 63]);
        assert_eq!(decode(&encode(&c)).unwrap(), c);
        assert!(decode(&[0; 511]).is_err());
        assert!(decode(&[0; 513]).is_err());
    }

    // Opset 9 fixture: Flatten(rgb) then Slice(axis=1, starts=0, ends=128).
    const SFACE_FIXTURE: &str = "CARCAhAJOp4BChQKA3JnYhIEZmxhdCIHRmxhdHRlbgpACgRmbGF0EgdmZWF0dXJlIgVTbGljZSoLCgRheGVzoAEHQAEqDQoGc3RhcnRzoAEHQAAqDAoEZW5kc6ABB0CAARIJc3ludGhldGljWh0KA3JnYhIWChQIARIQCgIIAQoCCAMKAghwCgIIcGIaCgdmZWF0dXJlEg8KDQgBEgkKAggBCgMIgAE=";
    const TEST_FILE: ModelFile = ModelFile {
        name: "synthetic.onnx",
        size: 167,
        sha256: "6bb2934bf2d7f68c217044cb0bebb5525349d068a5fd002208c9c2008f15104a",
        url: "",
    };

    #[tokio::test]
    async fn offline_model_appears_changes_and_recovers_without_restart() {
        let dir = tempfile::tempdir().unwrap();
        let models = ModelStore {
            dir: dir.path().into(),
            cache: Default::default(),
            download: Mutex::default(),
        };
        let path = dir.path().join(TEST_FILE.name);
        assert!(models.load(1, &TEST_FILE).await.unwrap().is_none());
        std::fs::write(&path, b"broken").unwrap();
        assert!(models
            .load(1, &TEST_FILE)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("长度"));
        std::fs::write(&path, vec![0; 167]).unwrap();
        assert!(models
            .load(1, &TEST_FILE)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("SHA-256"));
        std::fs::write(&path, STANDARD.decode(SFACE_FIXTURE).unwrap()).unwrap();
        let plan = models.load(1, &TEST_FILE).await.unwrap().unwrap();
        assert!(Arc::ptr_eq(
            &plan,
            &models.load(1, &TEST_FILE).await.unwrap().unwrap()
        ));
        std::fs::remove_file(&path).unwrap();
        assert!(models.load(1, &TEST_FILE).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn streamed_install_publishes_only_a_verified_plan() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::tests::test_state();
        state.face_models.dir = dir.path().join("models");
        let response = |bytes: Vec<u8>| reqwest::Response::from(axum::http::Response::new(bytes));
        for (size, error) in [(166, "长度"), (168, "超过"), (167, "SHA-256")] {
            let err = install_model(&state, response(vec![0; size]), 1, &TEST_FILE)
                .await
                .unwrap_err();
            assert!(err.to_string().contains(error));
            assert_eq!(
                std::fs::read_dir(&state.face_models.dir).unwrap().count(),
                0
            );
        }
        let invalid = ModelFile {
            size: 1,
            sha256: "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
            ..TEST_FILE
        };
        let err = install_model(&state, response(vec![0]), 1, &invalid)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("ONNX"));
        assert_eq!(
            std::fs::read_dir(&state.face_models.dir).unwrap().count(),
            0
        );
        let bytes = STANDARD.decode(SFACE_FIXTURE).unwrap();
        install_model(&state, response(bytes.clone()), 1, &TEST_FILE)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(state.face_models.dir.join(TEST_FILE.name)).unwrap(),
            bytes
        );
        let cached = state.face_models.cache[1]
            .lock()
            .await
            .as_ref()
            .unwrap()
            .plan
            .clone();
        assert!(Arc::ptr_eq(
            &cached,
            &state
                .face_models
                .load(1, &TEST_FILE)
                .await
                .unwrap()
                .unwrap()
        ));
        assert!(
            install_model(&state, response(bytes.clone()), 1, &TEST_FILE)
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read_dir(&state.face_models.dir).unwrap().count(),
            1
        );
        assert_eq!(
            std::fs::read(state.face_models.dir.join(TEST_FILE.name)).unwrap(),
            bytes
        );
    }

    fn synthetic_detector() -> Plan {
        // ONNX constant outputs deliberately declared in reverse order. Only
        // the cell at (7,7) of stride 8 contains a high-confidence detection.
        let mut graph = pb::GraphProto::default();
        graph.input.push(pb::ValueInfoProto {
            name: "input".into(),
            r#type: Some(pb::TypeProto {
                value: Some(pb::type_proto::Value::TensorType(pb::type_proto::Tensor {
                    elem_type: 1,
                    shape: Some(Default::default()),
                })),
                ..Default::default()
            }),
            ..Default::default()
        });
        for stride in STRIDES {
            let grid = 640 / stride;
            for (head, channels) in [("cls", 1), ("obj", 1), ("bbox", 4), ("kps", 10)] {
                let name = format!("{head}_{stride}");
                let mut data = vec![0.; grid * grid * channels];
                if stride == 8 {
                    let i = (7 * grid + 7) * channels;
                    match head {
                        "bbox" => data[i..i + 4].copy_from_slice(&[0., 0., 10f32.ln(), 10f32.ln()]),
                        "kps" => {
                            for (out, v) in
                                data[i..i + 10].iter_mut().zip(TEMPLATE.iter().flatten())
                            {
                                *out = (*v as f32 - 56.) / 8.;
                            }
                        }
                        _ => data[i] = 1.,
                    }
                }
                let weight = format!("{name}_data");
                graph.initializer.push(pb::TensorProto {
                    name: weight.clone(),
                    data_type: 1,
                    dims: vec![1, (grid * grid) as i64, channels as i64],
                    float_data: data,
                    ..Default::default()
                });
                graph.node.push(pb::NodeProto {
                    op_type: "Identity".into(),
                    input: vec![weight],
                    output: vec![name.clone()],
                    ..Default::default()
                });
                graph.output.push(pb::ValueInfoProto {
                    name,
                    ..Default::default()
                });
            }
        }
        graph.output.reverse();
        let model = pb::ModelProto {
            ir_version: 7,
            opset_import: vec![pb::OperatorSetIdProto {
                version: 13,
                ..Default::default()
            }],
            graph: Some(graph),
            ..Default::default()
        };
        build_plan(
            tract_onnx::onnx().model_for_proto_model(&model).unwrap(),
            true,
        )
        .unwrap()
    }
    #[test]
    fn named_onnx_heads_feed_aligned_normalized_features() {
        let detector = synthetic_detector();
        let recognizer = compile_model(
            &mut STANDARD.decode(SFACE_FIXTURE).unwrap().as_slice(),
            false,
        )
        .unwrap();
        let mut data = Cursor::new(Vec::new());
        let rgb = RgbImage::from_pixel(112, 112, Rgb([10, 50, 90]));
        rgb.write_to(&mut data, ImageFormat::Png).unwrap();
        let plans = [detector, recognizer];
        let samples = infer(plans.clone(), data.get_ref()).unwrap();
        assert_eq!(samples.len(), 1);
        let face = &samples[0];
        assert_eq!((face.index, face.score), (0, 1.));
        for (v, want) in face.bbox.into_iter().zip([16., 16., 80., 80.]) {
            assert!((v * 112. - want).abs() < 1e-4);
        }
        for x in face.embedding {
            assert!((x - 1. / 128f32.sqrt()).abs() < 1e-5);
        }
        let mut tiny = Cursor::new(Vec::new());
        RgbImage::new(54, 112)
            .write_to(&mut tiny, ImageFormat::Png)
            .unwrap();
        assert!(infer(plans.clone(), tiny.get_ref()).unwrap().is_empty()); // Clipped width is 38 px.
        let mut zero = Cursor::new(Vec::new());
        RgbImage::from_pixel(112, 112, Rgb([0, 50, 90]))
            .write_to(&mut zero, ImageFormat::Png)
            .unwrap();
        let error = infer(plans, zero.get_ref()).err().unwrap();
        assert!(error.to_string().contains("SFace"));
    }
}
