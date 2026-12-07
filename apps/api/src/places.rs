use super::*;
use serde_json::{json, Map, Value};
use sqlx::types::Json as DbJson;
use tokio::time::Instant;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Provider {
    #[default]
    Amap,
    Tencent,
    Nominatim,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Amap => "amap",
            Self::Tencent => "tencent",
            Self::Nominatim => "nominatim",
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct GeocoderConfig {
    pub(super) enabled: bool,
    provider: Provider,
    base_url: String,
    key: String,
}

impl GeocoderConfig {
    fn effective_base_url(&self) -> &str {
        if !self.base_url.is_empty() {
            return self.base_url.trim_end_matches('/');
        }
        match self.provider {
            Provider::Amap => "https://restapi.amap.com",
            Provider::Tencent => "https://apis.map.qq.com",
            Provider::Nominatim => "https://nominatim.openstreetmap.org",
        }
    }

    fn request(&self, http: &reqwest::Client, lat: f64, lon: f64) -> reqwest::RequestBuilder {
        let base = self.effective_base_url();
        let request = match self.provider {
            Provider::Amap | Provider::Tencent => {
                let (lat, lon) = wgs84_to_gcj02(lat, lon);
                if self.provider == Provider::Amap {
                    http.get(format!("{base}/v3/geocode/regeo"))
                        .query(&[("location", format!("{lon:.6},{lat:.6}"))])
                } else {
                    http.get(format!("{base}/ws/geocoder/v1/"))
                        .query(&[("location", format!("{lat:.6},{lon:.6}"))])
                }
                .query(&[("key", self.key.as_str()), ("output", "json")])
            }
            Provider::Nominatim => http
                .get(format!("{base}/reverse"))
                .query(&[("lat", lat), ("lon", lon)])
                .query(&[
                    ("format", "jsonv2"),
                    ("addressdetails", "1"),
                    ("accept-language", "zh-CN"),
                ])
                .header(header::USER_AGENT, "PicCove/0.5"),
        };
        request.timeout(Duration::from_secs(15))
    }
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/v1/admin/smart-config",
            get(get_config).patch(save_config),
        )
        .route("/api/v1/albums/smart/places", get(list))
        .route("/api/v1/albums/smart/backfill", post(backfill))
}

pub(super) async fn geocoder<'a>(db: impl sqlx::PgExecutor<'a>) -> ApiResult<GeocoderConfig> {
    let DbJson(config) = sqlx::query_scalar("SELECT geocoder FROM settings")
        .fetch_one(db)
        .await
        .map_err(internal)?;
    Ok(config)
}

async fn get_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    administrator(&headers, &state).await?;
    config_response(&state).await
}
async fn config_response(state: &AppState) -> ApiResult<Json<Value>> {
    let (DbJson(cfg), DbJson(face)): (DbJson<GeocoderConfig>, DbJson<faces::FaceConfig>) =
        sqlx::query_as("SELECT geocoder,face_config FROM settings")
            .fetch_one(&state.pool)
            .await
            .map_err(internal)?;
    let mut result = faces::config_status(state, &face).await;
    result["geocoder"] = json!({"enabled":cfg.enabled,"provider":cfg.provider,
        "base_url":cfg.base_url,"key":"","key_set":!cfg.key.is_empty()});
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SmartPatch {
    geocoder: Option<Map<String, Value>>,
    face_config: Option<FacePatch>,
    face_enabled: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FacePatch {
    enabled: Option<bool>,
}

async fn save_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut fields): Json<Map<String, Value>>,
) -> ApiResult<Response> {
    administrator(&headers, &state).await?;
    // A client may send the entire redacted GET response back.
    for key in [
        "models_ready",
        "model_dir",
        "missing_models",
        "downloading",
        "download_error",
    ] {
        fields.remove(key);
    }
    let input: SmartPatch = serde_json::from_value(Value::Object(fields)).map_err(|e| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("智能归档配置格式无效: {e}"),
        )
    })?;
    // Face settings return the model snapshot. Legacy geocoder writes, including
    // a round trip of the redacted configuration, retain their 204 response.
    let return_status = (input.face_enabled.is_some() && input.face_config.is_none())
        || (input.geocoder.is_none() && input.face_config.is_some());
    let nested = input.face_config.and_then(|f| f.enabled);
    if input.face_enabled.zip(nested).is_some_and(|(a, b)| a != b) {
        return Err(bad("face_enabled 与 face_config.enabled 不一致"));
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    if let Some(mut fields) = input.geocoder {
        fields.remove("key_set"); // Read-only field from the redacted GET response.
        let reuse = fields.get("key").is_none_or(|key| key.as_str() == Some(""));
        let (DbJson(old), merged): (DbJson<GeocoderConfig>, Value) =
            sqlx::query_as("SELECT geocoder,geocoder || $1::jsonb FROM settings FOR UPDATE")
                .bind(Value::Object(fields))
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
        let mut cfg: GeocoderConfig =
            serde_json::from_value(merged).map_err(|_| bad("逆地理配置格式或服务商无效"))?;
        cfg.base_url = cfg.base_url.trim().to_owned();
        if !cfg.base_url.is_empty() {
            ai::validate_base_url(&cfg.base_url)?;
        }
        if reuse {
            cfg.key = if old.provider == cfg.provider
                && old.effective_base_url() == cfg.effective_base_url()
            {
                old.key
            } else {
                String::new()
            };
        }
        if cfg.enabled && cfg.provider != Provider::Nominatim && cfg.key.trim().is_empty() {
            return Err(bad("启用高德或腾讯逆地理前请填写密钥"));
        }
        if old.enabled && !cfg.enabled {
            sqlx::query("UPDATE image_places SET status=CASE WHEN status='failed' THEN status ELSE 'offline_only' END,
                         gps_lat=NULL,gps_lon=NULL,updated_at=NOW()
                         WHERE gps_lat IS NOT NULL AND status IN ('pending','running','failed')")
                .execute(&mut *tx).await.map_err(internal)?;
        }
        sqlx::query("UPDATE settings SET geocoder=$1")
            .bind(DbJson(cfg))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    if let Some(enabled) = input.face_enabled.or(nested) {
        sqlx::query("UPDATE settings SET face_config=$1")
            .bind(DbJson(faces::FaceConfig { enabled }))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    if return_status {
        Ok(config_response(&state).await?.into_response())
    } else {
        Ok(StatusCode::NO_CONTENT.into_response())
    }
}

pub(super) fn wgs84_to_gcj02(lat: f64, lon: f64) -> (f64, f64) {
    use std::f64::consts::PI;
    // The usual bounding box also contains Seoul, Osaka and much of Southeast Asia.
    // Approximate land border from Natural Earth (public domain), with a coastal
    // envelope including Hainan and the nearshore islands. Vertices are (lon, lat).
    // https://github.com/johan/world.geo.json/blob/master/countries/CHN.geo.json
    #[rustfmt::skip]
    const MAINLAND: &[(f64, f64)] = &[
        (127.657, 49.760), (129.398, 49.441), (130.582, 48.730), (130.987, 47.790),
        (132.507, 47.789), (133.374, 48.183), (135.026, 48.478), (134.501, 47.578),
        (134.112, 47.212), (133.770, 46.117), (133.097, 45.144), (131.883, 45.321),
        (131.025, 44.968), (131.289, 44.112), (131.145, 42.930), (130.634, 42.903),
        (130.640, 42.395), (129.994, 42.985), (129.597, 42.425), (128.052, 41.994),
        (128.208, 41.467), (127.344, 41.503), (126.869, 41.817), (126.182, 41.107),
        (125.080, 40.570), (124.266, 39.928), (124.140, 39.820), (122.940, 39.370),
        (121.000, 38.560), (120.620, 37.970), (122.820, 37.620), (122.810, 36.810),
        (120.520, 35.670), (119.520, 34.730), (121.140, 33.270), (122.300, 31.570),
        (122.930, 30.740), (122.730, 29.510), (121.860, 27.920), (120.890, 26.650),
        (120.160, 25.440), (119.490, 24.870), (118.450, 24.220), (117.550, 23.400),
        (117.230, 23.200), (115.980, 22.580), (114.400, 22.080), (113.560, 21.810),
        (111.890, 21.210), (111.130, 19.590), (110.580, 18.550), (109.600, 18.120),
        (108.570, 18.400), (108.510, 19.530), (109.400, 20.330), (109.410, 20.880),
        (109.820, 21.260), (108.350, 21.460), (108.030, 21.530), (107.043, 21.812),
        (106.567, 22.218), (106.725, 22.794), (105.811, 22.977), (105.329, 23.352),
        (104.477, 22.819), (103.505, 22.704), (102.707, 22.709), (102.170, 22.465),
        (101.652, 22.318), (101.803, 21.174), (101.270, 21.202), (101.180, 21.437),
        (101.150, 21.850), (100.417, 21.559), (99.983, 21.743), (99.241, 22.118),
        (99.532, 22.949), (98.899, 23.143), (98.660, 24.063), (97.605, 23.897),
        (97.725, 25.084), (98.672, 25.919), (98.712, 26.744), (98.683, 27.509),
        (98.246, 27.747), (97.912, 28.336), (97.327, 28.262), (96.249, 28.411),
        (96.587, 28.831), (96.118, 29.453), (95.405, 29.032), (94.566, 29.277),
        (93.413, 28.641), (92.503, 27.897), (91.697, 27.772), (91.259, 28.041),
        (90.731, 28.065), (90.016, 28.296), (89.476, 28.043), (88.814, 27.299),
        (88.730, 28.087), (88.120, 27.877), (86.955, 27.974), (85.823, 28.204),
        (85.012, 28.643), (84.235, 28.840), (83.899, 29.320), (83.337, 29.464),
        (82.328, 30.115), (81.526, 30.423), (81.111, 30.183), (79.721, 30.883),
        (78.739, 31.516), (78.458, 32.618), (79.176, 32.484), (79.209, 32.994),
        (78.811, 33.506), (78.912, 34.322), (77.837, 35.494), (76.193, 35.898),
        (75.897, 36.667), (75.158, 37.133), (74.980, 37.420), (74.830, 37.990),
        (74.865, 38.379), (74.258, 38.607), (73.929, 38.506), (73.675, 39.431),
        (73.960, 39.660), (73.822, 39.894), (74.777, 40.366), (75.468, 40.562),
        (76.526, 40.428), (76.904, 41.066), (78.187, 41.185), (78.544, 41.582),
        (80.119, 42.124), (80.260, 42.350), (80.180, 42.920), (80.866, 43.180),
        (79.966, 44.918), (81.947, 45.317), (82.459, 45.540), (83.180, 47.330),
        (85.164, 47.001), (85.720, 47.453), (85.768, 48.456), (86.599, 48.549),
        (87.360, 49.215), (87.751, 49.297), (88.014, 48.599), (88.854, 48.069),
        (90.281, 47.694), (90.971, 46.888), (90.586, 45.720), (90.946, 45.286),
        (92.134, 45.115), (93.481, 44.975), (94.689, 44.352), (95.307, 44.241),
        (95.762, 43.319), (96.349, 42.726), (97.452, 42.749), (99.516, 42.525),
        (100.846, 42.664), (101.833, 42.515), (103.312, 41.907), (104.522, 41.908),
        (104.965, 41.597), (106.129, 42.134), (107.745, 42.482), (109.244, 42.519),
        (110.412, 42.871), (111.130, 43.407), (111.830, 43.743), (111.668, 44.073),
        (111.348, 44.457), (111.873, 45.102), (112.436, 45.012), (113.464, 44.809),
        (114.460, 45.340), (115.985, 45.727), (116.718, 46.388), (117.422, 46.673),
        (118.874, 46.805), (119.663, 46.693), (119.773, 47.048), (118.867, 47.747),
        (118.064, 48.067), (117.296, 47.698), (116.309, 47.853), (115.743, 47.727),
        (115.485, 48.135), (116.192, 49.135), (116.679, 49.889), (117.879, 49.511),
        (119.288, 50.143), (119.279, 50.583), (120.182, 51.644), (120.738, 51.964),
        (120.726, 52.516), (120.177, 52.754), (121.003, 53.251), (122.246, 53.432),
        (123.572, 53.459), (125.068, 53.161), (125.946, 52.793), (126.564, 51.784),
        (126.939, 51.354), (127.287, 50.740), (127.500, 50.280), (127.570, 50.250),
        (127.600, 50.210), (127.657, 49.760),
    ];
    if !(72.004..=137.8347).contains(&lon)
        || !(0.8293..=55.8271).contains(&lat)
        || ((113.84..=114.44).contains(&lon) && (22.15..=22.52).contains(&lat))
        || ((113.52..=113.60).contains(&lon) && (22.10..=22.22).contains(&lat))
        || ((119.95..=122.02).contains(&lon) && (21.88..=25.32).contains(&lat))
    {
        return (lat, lon);
    }
    let inside = MAINLAND.windows(2).fold(false, |inside, edge| {
        let ((x1, y1), (x2, y2)) = (edge[0], edge[1]);
        inside ^ ((y1 > lat) != (y2 > lat) && lon < x1 + (x2 - x1) * (lat - y1) / (y2 - y1))
    });
    if !inside {
        return (lat, lon);
    }
    let (x, y) = (lon - 105.0, lat - 35.0);
    let wave =
        |a: f64, b: f64, c: f64, d: f64| (a * (b * PI).sin() + c * (d * PI).sin()) * 2.0 / 3.0;
    let common = wave(20.0, 6.0 * x, 20.0, 2.0 * x);
    let dlat = -100.0
        + 2.0 * x
        + 3.0 * y
        + 0.2 * y * y
        + 0.1 * x * y
        + 0.2 * x.abs().sqrt()
        + common
        + wave(20.0, y, 40.0, y / 3.0)
        + wave(160.0, y / 12.0, 320.0, y / 30.0);
    let dlon = 300.0
        + x
        + 2.0 * y
        + 0.1 * x * x
        + 0.1 * x * y
        + 0.1 * x.abs().sqrt()
        + common
        + wave(20.0, x, 40.0, x / 3.0)
        + wave(150.0, x / 12.0, 300.0, x / 30.0);
    const A: f64 = 6_378_245.0;
    const EE: f64 = 0.00669342162296594323;
    let rad = lat.to_radians();
    let magic = 1.0 - EE * rad.sin().powi(2);
    (
        lat + (dlat * magic * magic.sqrt() / (A * (1.0 - EE))).to_degrees(),
        lon + (dlon * magic.sqrt() / (A * rad.cos())).to_degrees(),
    )
}

#[derive(Debug, FromRow, PartialEq)]
struct Address {
    country: Option<String>,
    province: Option<String>,
    city: Option<String>,
    district: Option<String>,
    street: Option<String>,
}

// Provider fields are cleaned before storage so drill-down names match their path segments.
fn build_place_path(parts: [Option<&str>; 3]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join("/")
}

fn parse_address(provider: Provider, body: &Value) -> ApiResult<Address> {
    let invalid = || bad("逆地理响应缺少有效行政区划或字段格式错误");
    let root = match provider {
        Provider::Amap => match body["status"].as_str() {
            Some("1") => &body["regeocode"]["addressComponent"],
            Some("0") => {
                let code = body["infocode"]
                    .as_str()
                    .and_then(|s| s.parse::<u32>().ok());
                return Err(bad(&format!(
                    "高德拒绝逆地理请求，infocode={}",
                    code.map_or_else(|| "未知".into(), |n| n.to_string())
                )));
            }
            _ => return Err(invalid()),
        },
        Provider::Tencent => match body["status"].as_i64() {
            Some(0) => &body["result"],
            Some(code) => return Err(bad(&format!("腾讯拒绝逆地理请求，status={code}"))),
            None => return Err(invalid()),
        },
        Provider::Nominatim => &body["address"],
    };
    let part = |paths: &[&str]| -> ApiResult<Option<String>> {
        for path in paths {
            let mut value = root;
            for key in path.split('.') {
                match value {
                    Value::Object(fields) => value = fields.get(key).unwrap_or(&Value::Null),
                    Value::Null => break,
                    Value::Array(a) if provider == Provider::Amap && a.is_empty() => break,
                    _ => return Err(invalid()),
                }
            }
            match value {
                Value::String(name) => {
                    let name = name.replace('/', "");
                    if !name.trim().is_empty() {
                        return Ok(Some(name.trim().to_owned()));
                    }
                }
                Value::Null => (),
                Value::Array(a) if provider == Provider::Amap && a.is_empty() => (),
                _ => return Err(invalid()),
            }
        }
        Ok(None)
    };
    let mut address = match provider {
        Provider::Amap => Address {
            country: part(&["country"])?,
            province: part(&["province"])?,
            city: part(&["city"])?,
            district: part(&["district"])?,
            street: part(&["township", "streetNumber.street"])?,
        },
        Provider::Tencent => Address {
            country: part(&[
                "address_component.nation",
                "ad_info.nation",
                "ad_info.country",
            ])?,
            province: part(&["address_component.province", "ad_info.province"])?,
            city: part(&["address_component.city", "ad_info.city"])?,
            district: part(&["address_component.district", "ad_info.district"])?,
            street: part(&[
                "address_reference.town.title",
                "ad_info.township",
                if root["ad_info"]["town"].is_object() {
                    "ad_info.town.title"
                } else {
                    "ad_info.town"
                },
                "address_component.street",
            ])?,
        },
        Provider::Nominatim => {
            let mut city = part(&["city", "town", "municipality", "village"])?;
            let mut county = part(&["county"])?;
            if city.is_none() {
                city = county.take();
            }
            Address {
                country: part(&["country"])?,
                province: part(&["state", "province", "region"])?,
                city,
                district: part(&["city_district", "district", "borough"])?.or(county),
                street: part(&["suburb", "quarter", "neighbourhood", "road"])?,
            }
        }
    };
    if address.city.is_none() {
        address.city.clone_from(&address.province);
    }
    if address.city.is_none() {
        return Err(invalid());
    }
    Ok(address)
}

pub(super) async fn write_extracted(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    owner: Uuid,
    id: Uuid,
    meta: Option<&metadata::ExtractedMeta>,
    enabled: bool,
) -> ApiResult<Option<&'static str>> {
    let (country, province, city) = meta
        .and_then(|m| m.offline_place)
        .map(|(c, p, n)| (Some(c), Some(p), Some(n)))
        .unwrap_or_default();
    let (status, retained) = match (meta, meta.and_then(|m| m.gps)) {
        (None, _) => ("stripped", None),
        (_, None) => ("no_gps", None),
        (_, gps) if enabled => ("pending", gps),
        _ => ("offline_only", None),
    };
    let (lat, lon) = retained.unzip();
    sqlx::query("INSERT INTO image_places(user_id,image_id,status,gps_lat,gps_lon,country,province,city,place_path)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
        ON CONFLICT(user_id,image_id) DO UPDATE SET status=EXCLUDED.status,gps_lat=EXCLUDED.gps_lat,
        gps_lon=EXCLUDED.gps_lon,country=EXCLUDED.country,province=EXCLUDED.province,city=EXCLUDED.city,
        district=NULL,street=NULL,place_path=EXCLUDED.place_path,source='offline',attempts=0,
        next_attempt=NOW(),error='',updated_at=NOW()")
        .bind(owner).bind(id).bind(status).bind(lat).bind(lon).bind(country).bind(province).bind(city)
        .bind(city.map(|c| build_place_path([Some(c), None, None])))
        .execute(&mut **tx).await.map_err(internal)?;
    Ok(city)
}

#[derive(Deserialize)]
struct Backfill {
    scope: String,
}
async fn backfill(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Backfill>,
) -> ApiResult<Json<Value>> {
    let user = authenticate(&headers, &state).await?;
    if input.scope == "people" {
        return Ok(Json(
            json!({"queued":faces::backfill(&state.pool,user.id).await?}),
        ));
    }
    if input.scope == "exif" {
        let mut queued = 0u64;
        let mut after: Option<Uuid> = None;
        loop {
            let rows: Vec<ImageRow> = sqlx::query_as("SELECT * FROM images WHERE media_kind='image' AND user_id=$1 AND deleted_at IS NULL AND trashed_at IS NULL
                AND exif_meta IS NULL AND ($2::uuid IS NULL OR id>$2) ORDER BY id LIMIT 48")
                .bind(user.id).bind(after).fetch_all(&state.pool).await.map_err(internal)?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                after = Some(row.id);
                let bytes = match storage::read_image_bounded(&state, &row).await {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::warn!(image_id=%row.id,error=%e.1,"EXIF backfill skipped unreadable image");
                        continue;
                    }
                };
                let meta = tokio::task::spawn_blocking(move || metadata::extract(&bytes))
                    .await
                    .map_err(internal)?;
                queued += sqlx::query("UPDATE images SET exif_meta=$2,taken_at=COALESCE(taken_at,$3)
                        WHERE id=$1 AND deleted_at IS NULL AND trashed_at IS NULL AND exif_meta IS NULL
                        AND content_hash IS NOT DISTINCT FROM $4")
                        .bind(row.id).bind(DbJson(meta.exif.unwrap_or_default())).bind(meta.taken_at).bind(row.content_hash)
                        .execute(&state.pool).await.map_err(internal)?.rows_affected();
            }
        }
        return Ok(Json(json!({"queued":queued})));
    }
    if input.scope != "places" {
        return Err(bad("回填范围无效"));
    }
    // Persist the rescan itself. A restart or a disconnected client cannot lose accepted work.
    let queued = sqlx::query(
        "INSERT INTO image_places(user_id,image_id,status,source)
         SELECT i.user_id,i.id,'pending','backfill' FROM images i
         LEFT JOIN image_places ip ON ip.user_id=i.user_id AND ip.image_id=i.id
         WHERE i.user_id=$1 AND i.media_kind='image' AND i.deleted_at IS NULL AND i.trashed_at IS NULL
           AND (ip.image_id IS NULL OR ip.status IN ('offline_only','failed')) ORDER BY i.id
         ON CONFLICT(user_id,image_id) DO UPDATE SET status='pending',source='backfill',
         gps_lat=NULL,gps_lon=NULL,attempts=0,next_attempt=NOW(),error='',updated_at=NOW()
         WHERE image_places.status IN ('offline_only','failed')",
    )
    .bind(user.id)
    .execute(&state.pool)
    .await
    .map_err(internal)?
    .rows_affected();
    Ok(Json(json!({"queued":queued})))
}

async fn reverse(
    pool: &PgPool,
    http: &reqwest::Client,
    cfg: &GeocoderConfig,
    lat: f64,
    lon: f64,
    next_nominatim: &mut Instant,
) -> ApiResult<Address> {
    let profile = format!("{}:{}", cfg.provider.name(), cfg.effective_base_url());
    let lat_cell = (lat * 2000.0).round() as i32;
    let lon_cell = (lon * 2000.0).round() as i32;
    if let Some(address) = sqlx::query_as(
        "SELECT country,province,city,district,street FROM geo_cache
         WHERE provider_profile=$1 AND lat_cell=$2 AND lon_cell=$3 AND expires_at>NOW()",
    )
    .bind(&profile)
    .bind(lat_cell)
    .bind(lon_cell)
    .fetch_optional(pool)
    .await
    .map_err(internal)?
    {
        return Ok(address);
    }
    if cfg.provider == Provider::Nominatim {
        tokio::time::sleep_until(*next_nominatim).await;
    }
    // The URL contains the API key and raw/converted coordinates. Keep it out of errors and logs.
    let transport = |e: reqwest::Error| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("逆地理网络请求失败：{}", e.without_url()),
        )
    };
    let response = cfg.request(http, lat, lon).send().await;
    if cfg.provider == Provider::Nominatim {
        *next_nominatim = Instant::now() + Duration::from_secs(1);
    }
    let response = response.map_err(transport)?;
    let status = response.status();
    if !status.is_success() {
        return Err(ApiError::new(
            status,
            format!("{} 逆地理请求失败，HTTP {status}", cfg.provider.name()),
        ));
    }
    let body = response.bytes().await.map_err(transport)?;
    let body = serde_json::from_slice(&body).map_err(|_| bad("逆地理响应不是有效的 JSON"))?;
    let address = parse_address(cfg.provider, &body)?;
    sqlx::query("INSERT INTO geo_cache(provider_profile,lat_cell,lon_cell,country,province,city,district,street,expires_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,NOW()+interval '90 days') ON CONFLICT(provider_profile,lat_cell,lon_cell)
        DO UPDATE SET country=EXCLUDED.country,province=EXCLUDED.province,city=EXCLUDED.city,
        district=EXCLUDED.district,street=EXCLUDED.street,expires_at=EXCLUDED.expires_at")
        .bind(profile).bind(lat_cell).bind(lon_cell).bind(&address.country).bind(&address.province)
        .bind(&address.city).bind(&address.district).bind(&address.street)
        .execute(pool).await.map_err(internal)?;
    Ok(address)
}

async fn process(
    state: &AppState,
    owner: Uuid,
    id: Uuid,
    source: &str,
    gps: Option<(f64, f64)>,
    cfg: &GeocoderConfig,
    next_nominatim: &mut Instant,
) -> ApiResult<()> {
    if source == "backfill" {
        let image: Option<ImageRow> = sqlx::query_as(
            "SELECT * FROM images WHERE media_kind='image' AND id=$1 AND user_id=$2 AND deleted_at IS NULL AND trashed_at IS NULL",
        )
        .bind(id)
        .bind(owner)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal)?;
        let Some(image) = image else {
            return Ok(());
        };
        let bytes = storage::read_image_bounded(state, &image).await?;
        let meta = tokio::task::spawn_blocking(move || metadata::extract(&bytes))
            .await
            .map_err(internal)?;
        let mut tx = state.pool.begin().await.map_err(internal)?;
        lock_user(&mut tx, owner).await?;
        let DbJson(latest): DbJson<GeocoderConfig> =
            sqlx::query_scalar("SELECT geocoder FROM settings FOR SHARE")
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
        let still_active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM images i JOIN image_places ip ON ip.user_id=i.user_id AND ip.image_id=i.id
             WHERE i.id=$1 AND i.user_id=$2 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND ip.status='running')",
        )
        .bind(id)
        .bind(owner)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if still_active {
            let city = write_extracted(&mut tx, owner, id, Some(&meta), latest.enabled).await?;
            sqlx::query("UPDATE images SET location_name=$2 WHERE id=$1 AND deleted_at IS NULL AND trashed_at IS NULL AND NOT location_manual")
                .bind(id)
                .bind(city)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
    } else if cfg.enabled {
        let (lat, lon) = gps.ok_or_else(|| bad("缺少待解析的 GPS 坐标"))?;
        let a = reverse(&state.pool, &state.http, cfg, lat, lon, next_nominatim).await?;
        let path = build_place_path([
            a.city.as_deref(),
            a.district.as_deref(),
            a.street.as_deref(),
        ]);
        let mut tx = state.pool.begin().await.map_err(internal)?;
        lock_user(&mut tx, owner).await?;
        let DbJson(latest): DbJson<GeocoderConfig> =
            sqlx::query_scalar("SELECT geocoder FROM settings FOR SHARE")
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
        if latest.enabled {
            sqlx::query("WITH placed AS (UPDATE image_places SET status='completed',gps_lat=NULL,gps_lon=NULL,
                country=$3,province=$4,city=$5,district=$6,street=$7,place_path=$8,source=$9,
                attempts=attempts+1,error='',updated_at=NOW()
                WHERE user_id=$1 AND image_id=$2 AND status='running' RETURNING image_id)
                UPDATE images SET location_name=$10 FROM placed WHERE id=placed.image_id AND deleted_at IS NULL AND trashed_at IS NULL AND NOT location_manual")
                .bind(owner).bind(id).bind(a.country).bind(a.province).bind(a.city).bind(a.district).bind(a.street)
                .bind(&path).bind(cfg.provider.name()).bind(path.replace('/', " · "))
                .execute(&mut *tx).await.map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
    } else {
        sqlx::query(
            "UPDATE image_places SET status='offline_only',gps_lat=NULL,gps_lon=NULL,
                     error='',updated_at=NOW() WHERE user_id=$1 AND image_id=$2 AND status='running'",
        )
        .bind(owner)
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(internal)?;
    }
    Ok(())
}

async fn step(state: &AppState, next_nominatim: &mut Instant) -> ApiResult<bool> {
    let cfg = geocoder(&state.pool).await?;
    let row = sqlx::query(
        "UPDATE image_places ip SET status='running',updated_at=NOW()
         WHERE (ip.user_id,ip.image_id)=(
             SELECT ip2.user_id,ip2.image_id FROM image_places ip2
             JOIN images i ON i.user_id=ip2.user_id AND i.id=ip2.image_id
             WHERE ip2.status='pending' AND ip2.next_attempt<=NOW() AND i.deleted_at IS NULL AND i.trashed_at IS NULL
             ORDER BY ip2.next_attempt,ip2.image_id LIMIT 1 FOR UPDATE OF ip2 SKIP LOCKED
         )
         RETURNING ip.user_id,ip.image_id,ip.source,ip.gps_lat,ip.gps_lon",
    )
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?;
    let Some(row) = row else { return Ok(false) };
    let owner: Uuid = row.try_get("user_id").map_err(internal)?;
    let id: Uuid = row.try_get("image_id").map_err(internal)?;
    let source: String = row.try_get("source").map_err(internal)?;
    let gps = row
        .try_get::<Option<f64>, _>("gps_lat")
        .map_err(internal)?
        .zip(row.try_get::<Option<f64>, _>("gps_lon").map_err(internal)?);
    if let Err(error) = process(state, owner, id, &source, gps, &cfg, next_nominatim).await {
        tracing::warn!(image_id=%id, provider=cfg.provider.name(), error=%error.1, "place lookup failed");
        let transient = error.0.is_server_error()
            || matches!(
                error.0,
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
            );
        sqlx::query(
            "UPDATE image_places SET attempts=attempts+1,status=CASE WHEN $3 AND attempts<2
            THEN 'pending' ELSE 'failed' END,error=$4,updated_at=NOW(),
            next_attempt=NOW()+make_interval(secs=>(attempts+1)*15)
            WHERE user_id=$1 AND image_id=$2 AND status='running'",
        )
        .bind(owner)
        .bind(id)
        .bind(transient)
        .bind(error.1)
        .execute(&state.pool)
        .await
        .map_err(internal)?;
    }
    Ok(true)
}

pub(super) async fn places_worker(
    state: Arc<AppState>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    // The storage lock in main owns a single serial worker, shared by uploads and all backfills.
    let mut next_nominatim = Instant::now() + Duration::from_secs(1);
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            result = step(&state, &mut next_nominatim) => match result {
                Ok(true) => continue,
                Ok(false) => (),
                Err(e) => tracing::error!(error=%e.1, "places worker failed"),
            }
        }
        tokio::select! { _ = stop.changed() => break, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
    }
}

#[derive(Default, Deserialize)]
struct PlaceQuery {
    city: Option<String>,
    district: Option<String>,
}
#[derive(Serialize, FromRow)]
struct PlaceGroup {
    name: String,
    #[sqlx(skip)]
    place_path: String,
    count: i64,
    child_count: i64,
    cover_id: Option<Uuid>,
}
async fn groups(pool: &PgPool, user: &User, query: &PlaceQuery) -> ApiResult<Vec<PlaceGroup>> {
    let (level, child) = match (&query.city, &query.district) {
        (None, None) => ("city", "COUNT(DISTINCT ip.district)"),
        (Some(_), None) => ("district", "COUNT(DISTINCT ip.street)"),
        (Some(_), Some(_)) => ("street", "0::bigint"),
        (None, Some(_)) => return Err(bad("按区县查询时须指定城市")),
    };
    let mut rows: Vec<PlaceGroup> = sqlx::query_as(&format!(
        "SELECT ip.{level} AS name,COUNT(*) AS count,{child} AS child_count,
         (ARRAY_AGG(i.id ORDER BY COALESCE(i.taken_at,i.created_at) DESC,i.id DESC)
          FILTER (WHERE {COVER_VISIBLE}))[1] AS cover_id
         FROM image_places ip JOIN images i ON i.user_id=ip.user_id AND i.id=ip.image_id
         WHERE ip.user_id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND ip.{level} IS NOT NULL
           AND ($3::text IS NULL OR ip.city=$3) AND ($4::text IS NULL OR ip.district=$4)
         GROUP BY ip.{level} ORDER BY count DESC,name"
    ))
    .bind(user.id)
    .bind(user.is_admin)
    .bind(&query.city)
    .bind(&query.district)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    for row in &mut rows {
        row.place_path = build_place_path([
            query.city.as_deref(),
            query.district.as_deref(),
            Some(&row.name),
        ]);
    }
    Ok(rows)
}
async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<PlaceQuery>,
) -> ApiResult<Json<Vec<PlaceGroup>>> {
    let user = authenticate(&headers, &state).await?;
    Ok(Json(groups(&state.pool, &user, &query).await?))
}
pub(super) async fn summary(pool: &PgPool, user: &User) -> ApiResult<Value> {
    let cities = groups(pool, user, &PlaceQuery::default()).await?;
    let (pending, enabled): (i64,bool) = sqlx::query_as("SELECT
        (SELECT COUNT(*) FROM image_places ip JOIN images i ON i.user_id=ip.user_id AND i.id=ip.image_id
         WHERE ip.user_id=$1 AND i.deleted_at IS NULL AND i.trashed_at IS NULL AND ip.status IN ('pending','running')),
         COALESCE((geocoder->>'enabled')::boolean,false) FROM settings")
        .bind(user.id).fetch_one(pool).await.map_err(internal)?;
    Ok(json!({"cities":cities,"pending_count":pending,"geocoder_enabled":enabled}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gcj02_matches_reference_points_and_leaves_other_regions_alone() {
        for ((lat, lon), (expected_lat, expected_lon)) in [
            ((39.908823, 116.397470), (39.91022650, 116.40371358)), // Tiananmen
            ((30.248611, 120.148611), (30.24629119, 120.15332170)), // West Lake
        ] {
            let converted = wgs84_to_gcj02(lat, lon);
            assert!(
                (converted.0 - expected_lat).abs() < 1e-8
                    && (converted.1 - expected_lon).abs() < 1e-8
            );
            let metres = ((converted.0 - lat) * 111_195.0)
                .hypot((converted.1 - lon) * 111_195.0 * lat.to_radians().cos());
            assert!((450.0..=600.0).contains(&metres));
            assert_eq!(wgs84_to_gcj02(lat, lon), converted);
        }
        for p in [
            (22.319, 114.169),
            (22.198, 113.544),
            (25.033, 121.565),
            (37.566, 126.978),
            (34.694, 135.502),
            (21.028, 105.834),
            (48.857, 2.352),
        ] {
            assert_eq!(wgs84_to_gcj02(p.0, p.1), p);
        }
    }

    #[test]
    fn requests_convert_exactly_once_and_keep_the_provider_coordinate_order() {
        let http = reqwest::Client::new();
        for (provider, endpoint, location) in [
            (Provider::Amap, "/v3/geocode/regeo", "116.403714,39.910226"),
            (
                Provider::Tencent,
                "/ws/geocoder/v1/",
                "39.910226,116.403714",
            ),
            (Provider::Nominatim, "/reverse", ""),
        ] {
            let cfg = GeocoderConfig {
                enabled: true,
                provider,
                base_url: "http://localhost/maps/".into(),
                key: "test-key".into(),
            };
            let req = cfg.request(&http, 39.908823, 116.397470).build().unwrap();
            assert_eq!(req.url().path(), format!("/maps{endpoint}"));
            let query: HashMap<_, _> = req.url().query_pairs().collect();
            if provider == Provider::Nominatim {
                assert_eq!(req.headers()[header::USER_AGENT], "PicCove/0.5");
                assert_eq!((&*query["lat"], &*query["lon"]), ("39.908823", "116.39747"));
                assert!(!query.contains_key("key"));
            } else {
                assert_eq!(query["location"], location);
                assert_eq!(query["key"], "test-key");
            }
        }
    }

    #[test]
    fn normalizes_provider_addresses_and_administrative_streets() {
        for (provider, body, expected) in [
            (
                Provider::Amap,
                json!({"status":"1","regeocode":{"addressComponent":{
                "province":"北京市","city":[],"district":" 海/淀区 ","township":"中关村街道","streetNumber":{"street":"中关村路"}}}}),
                "北京市/海淀区/中关村街道",
            ),
            (
                Provider::Amap,
                json!({"status":"1","regeocode":{"addressComponent":{
                "city":"杭州市","district":"西湖区","township":[],"streetNumber":{"street":"北山街"}}}}),
                "杭州市/西湖区/北山街",
            ),
            (
                Provider::Tencent,
                json!({"status":0,"result":{"address_component":{
                "city":"杭州市","district":"西湖区","street":"北山街"},"address_reference":{"town":{"title":"北山街道"}}}}),
                "杭州市/西湖区/北山街道",
            ),
            (
                Provider::Tencent,
                json!({"status":0,"result":{"ad_info":{"province":"海南省",
                "district":"琼海市","town":"博鳌镇"}}}),
                "海南省/琼海市/博鳌镇",
            ),
            (
                Provider::Nominatim,
                json!({"address":{"city":"Paris","city_district":"Centre",
                "suburb":"Halles","quarter":"Quartier","road":"Rue"}}),
                "Paris/Centre/Halles",
            ),
            (
                Provider::Nominatim,
                json!({"address":{"county":"Napa County"}}),
                "Napa County",
            ),
        ] {
            let a = parse_address(provider, &body).unwrap();
            assert_eq!(
                build_place_path([
                    a.city.as_deref(),
                    a.district.as_deref(),
                    a.street.as_deref()
                ]),
                expected
            );
        }
    }

    #[test]
    fn rejects_application_errors_and_malformed_success_responses() {
        for (provider, body) in [
            (Provider::Amap, json!({"status":"0","infocode":"10001"})),
            (
                Provider::Tencent,
                json!({"status":311,"message":"invalid key"}),
            ),
            (Provider::Nominatim, json!({"error":"unable to geocode"})),
            (
                Provider::Amap,
                json!({"status":"1","regeocode":{"addressComponent":{"province":"北京市","city":123}}}),
            ),
            (
                Provider::Tencent,
                json!({"status":0, "result":{"address_component":"malformed"}}),
            ),
            (
                Provider::Nominatim,
                json!({"address":{"state":"A","road":[]}}),
            ),
            (
                Provider::Nominatim,
                json!({"address":{"city":"/ ","road":"Road"}}),
            ),
        ] {
            let e = parse_address(provider, &body).unwrap_err();
            assert_eq!(e.0, StatusCode::BAD_REQUEST);
            assert!(!e.1.is_empty());
        }
    }
}
