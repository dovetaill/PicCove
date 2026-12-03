use super::media::{exif, png};
use super::*;
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use tokio::{net::TcpListener, sync::oneshot};

#[derive(Default)]
struct Mock {
    block: AtomicBool,
    reviews: AtomicUsize,
    geocodes: AtomicUsize,
}

async fn review(
    State(mock): State<Arc<Mock>>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if headers.get("Authorization").and_then(|v| v.to_str().ok()) != Some("Bearer test-review")
        || !payload["messages"][0]["content"]
            .as_str()
            .unwrap_or("")
            .contains("审核分类器")
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    mock.reviews.fetch_add(1, Ordering::SeqCst);
    let decision = if mock.block.load(Ordering::SeqCst) {
        json!({"decision":"blocked","categories":["graphic"],"reason":"fixture"})
    } else {
        json!({"decision":"passed","categories":[],"reason":"fixture"})
    };
    Ok(Json(
        json!({"choices":[{"message":{"content":decision.to_string()}}]}),
    ))
}

async fn geocode(
    State(mock): State<Arc<Mock>>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    if query.get("key").map(String::as_str) != Some("test-geo")
        || query.get("location").map(String::as_str) != Some("121.478411,31.228057")
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    mock.geocodes.fetch_add(1, Ordering::SeqCst);
    Ok(Json(
        json!({"status":"1","regeocode":{"addressComponent":{"country":"中国","province":"上海市","city":[],"district":"黄浦区","township":"外滩街道","streetNumber":{"street":"中山东一路"}}}}),
    ))
}

pub(super) fn contracts(
    site: &Site,
    db: &Db,
    admin: &User,
    alice: &User,
    bob: &User,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = runtime.block_on(TcpListener::bind(("127.0.0.1", 0)))?;
    let address = listener.local_addr()?;
    let url = format!("http://{address}");
    let mock = Arc::new(Mock::default());
    let app = Router::new()
        .route("/v1/chat/completions", post(review))
        .route("/v3/geocode/regeo", get(geocode))
        .with_state(mock.clone());
    let (stop, stopped) = oneshot::channel::<()>();
    let server = runtime.spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
    });
    let old_ai: Value = serde_json::from_str(&db.sql("SELECT ai FROM settings")?)?;
    let mut old_geo = admin.get("/admin/smart-config")?["geocoder"].clone();
    old_geo["key"] = json!(db.sql("SELECT COALESCE(geocoder->>'key','') FROM settings")?);
    let result = (|| -> Result<()> {
        alice.raw("GET", "/admin/smart-config", Value::Null, 403)?;
        admin.send(
            "PATCH",
            "/admin/smart-config",
            json!({"geocoder":{"enabled":true,"provider":"amap","base_url":url,"key":"test-geo"}}),
            204,
        )?;
        let geocoder = &admin.get("/admin/smart-config")?["geocoder"];
        ensure!(
            geocoder["key_set"] == true && geocoder["key"] == "",
            "地理编码密钥未脱敏"
        );
        let config = json!({"generation":{"base_url":"","key":"","model":""},"image_model":"","moderation":{"base_url":format!("{url}/v1"),"key":"test-review","model":"fixture"},"moderation_enabled":true,"classification_enabled":false,"classification_use_moderation":true,"before_publish":true,"daily_limit":20,"concurrent_limit":1,"ban_threshold":5});
        admin.send("PATCH", "/admin/ai", config, 204)?;
        let mut passed = Vec::new();
        for (seed, blocked) in [(61, false), (62, false), (63, true)] {
            mock.block.store(blocked, Ordering::SeqCst);
            let bytes = png(14, 13, seed, Some(exif()))?;
            let image = alice.upload("/images", &bytes, 201)?;
            let id = uuid(&image)?;
            let state = if blocked { "blocked" } else { "passed" };
            process::wait_for("图片审核", Duration::from_secs(20), || {
                Ok(
                    (alice.get(&format!("/images?ids={id}"))?["items"][0]["moderation_status"]
                        == state)
                        .then_some(()),
                )
            })?;
            let response = site.user().raw(
                "GET",
                &path(&image)?,
                Value::Null,
                if blocked { 404 } else { 200 },
            )?;
            if !blocked {
                ensure!(response.bytes()?.as_ref() == bytes, "已放行图片字节错误");
                passed.push(id);
            }
        }
        ensure!(
            mock.reviews.load(Ordering::SeqCst) >= 3,
            "审核未命中本地 mock"
        );
        for id in &passed {
            process::wait_for("地理编码", Duration::from_secs(15), || {
                Ok((db.sql(&format!(
                    "SELECT status FROM image_places WHERE image_id='{id}'"
                ))? == "completed")
                    .then_some(()))
            })?;
        }
        ensure!(
            mock.geocodes.load(Ordering::SeqCst) > 0,
            "未调用本地逆地理编码"
        );
        let cities = alice.get("/albums/smart/places")?;
        let city = cities
            .as_array()
            .context("缺少城市列表")?
            .iter()
            .find(|v| v["name"] == "上海市")
            .context("地点智能相册缺少上海市")?;
        ensure!(
            city["count"].as_u64().unwrap_or(0) >= 2 && city["child_count"] == 1,
            "城市聚合错误 {city}"
        );
        ensure!(
            alice.get("/albums/smart/places?city=上海市")?[0]["name"] == "黄浦区"
                && alice.get("/albums/smart/places?city=上海市&district=黄浦区")?[0]["name"]
                    == "外滩街道",
            "地点层级错误"
        );
        let found = alice.get("/images?place_path=上海市/黄浦区")?;
        ensure!(
            passed
                .iter()
                .all(|id| items(&found).unwrap().iter().any(|v| v["id"] == *id))
                && bob.get("/albums/smart/places")? == json!([]),
            "地点图片或归属错误"
        );
        ensure!(
            alice.get("/albums/smart")?["places_summary"]["geocoder_enabled"] == true,
            "智能相册未开启地理编码"
        );
        Ok(())
    })();
    let restore_ai = admin.send("PATCH", "/admin/ai", old_ai, 204);
    let restore_geo = admin.send(
        "PATCH",
        "/admin/smart-config",
        json!({"geocoder":old_geo}),
        204,
    );
    drop(stop);
    runtime.block_on(server)??;
    restore_ai.context("恢复审核配置失败")?;
    restore_geo.context("恢复地理编码配置失败")?;
    result
}
