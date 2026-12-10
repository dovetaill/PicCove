use super::*;
use axum::{
    body::{to_bytes, Body},
    handler::Handler,
    routing::any_service,
};
use serde_json::Value;

#[sqlx::test]
async fn imported_paths_share_media_authorization_cache_and_lifecycle(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let mut state = tests::test_state();
    state.pool = pool.clone();
    state.origin = "https://pic.example".into();
    state.public_base_url = state.origin.clone();
    state.upload_dir = temp.path().to_owned();
    state.upload_directory = Arc::new(storage::Directory::open(temp.path()).unwrap());
    state.staging_dir = storage::Directory::open(temp.path()).unwrap();
    storage::initialize(&state).await.unwrap();
    let admin = Uuid::new_v4();
    let user = Uuid::new_v4();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO users(id,username,password_hash,is_admin) VALUES($1,'admin','fixture',TRUE),($2,'reader','fixture',FALSE)")
        .bind(admin).bind(user).execute(&mut *tx).await.unwrap();
    let cookie = format!(
        "piccove_session={}",
        issue_session(&mut tx, admin).await.unwrap()
    );
    let regular = format!(
        "piccove_session={}",
        issue_session(&mut tx, user).await.unwrap()
    );
    tx.commit().await.unwrap();
    let api = any_service(router(Arc::new(state)));
    let mut jpeg = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 5)
        .write_to(&mut jpeg, ImageFormat::Jpeg)
        .unwrap();
    let body = Bytes::from(jpeg.into_inner());
    let path = format!("/api/v1/admin/import-image?user_id={user}&original_name=nc.jpg&legacy_key=thumb/nc.jpg&is_public=true");
    let post = |path: &str, body: Bytes, cookie: &str, origin: &str| {
        api.clone().call(
            Request::post(path)
                .header(header::COOKIE, cookie)
                .header(header::ORIGIN, origin)
                .body(Body::from(body))
                .unwrap(),
            (),
        )
    };
    let get = |path: &str, method: Method, headers: &[(&str, &str)]| {
        let mut request = Request::builder().method(method).uri(path);
        for &(name, value) in headers {
            request = request.header(name, value);
        }
        api.clone().call(request.body(Body::empty()).unwrap(), ())
    };
    let origin = "https://pic.example";
    assert_eq!(
        post(&path, body.clone(), &regular, origin).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(&path, body.clone(), &cookie, "https://other.example")
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let token = Request::post(&path)
        .header(
            header::AUTHORIZATION,
            format!("Bearer pcv_{}", "a".repeat(64)),
        )
        .header(header::ORIGIN, origin)
        .body(Body::from(body.clone()))
        .unwrap();
    assert_eq!(
        api.clone().call(token, ()).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(&path, body.slice(..38), &cookie, origin)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let (first, second) = tokio::join!(
        post(&path, body.clone(), &cookie, origin),
        post(&path, body.clone(), &cookie, origin)
    );
    let mut statuses = [first.status(), second.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CREATED]);
    let dto: Value =
        serde_json::from_slice(&to_bytes(first.into_body(), 16384).await.unwrap()).unwrap();
    let id = Uuid::parse_str(dto["image"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        dto["image"]["legacy_url"],
        "https://pic.example/thumb/nc.jpg"
    );
    assert_eq!(dto["image"]["user_id"], user.to_string());
    assert!(!temp.path().join(thumbnails::key(id)).exists());
    let key = "/i/thumb/nc.jpg";
    let original = get(key, Method::GET, &[]).await;
    let etag = original.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        to_bytes(original.into_body(), body.len()).await.unwrap(),
        body
    );
    assert_eq!(
        get(key, Method::GET, &[("if-none-match", &etag)])
            .await
            .status(),
        StatusCode::NOT_MODIFIED
    );
    let range = get(key, Method::GET, &[("range", "bytes=0-5")]).await;
    assert_eq!(range.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        to_bytes(range.into_body(), 6).await.unwrap(),
        body.slice(..6)
    );
    assert_eq!(
        get(key, Method::HEAD, &[]).await.headers()[header::CONTENT_LENGTH],
        body.len().to_string()
    );
    assert_eq!(
        get("/i/thumb/not_exist.jpg", Method::GET, &[])
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&format!("/api/v1/images/{id}/thumbnail"), Method::GET, &[])
            .await
            .status(),
        StatusCode::OK
    );
    assert!(temp.path().join(thumbnails::key(id)).is_file());
    assert_eq!(
        post(&path, Bytes::from_static(b"different"), &cookie, origin)
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        post(
            &path.replace(&user.to_string(), &admin.to_string()),
            body.clone(),
            &cookie,
            origin
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    sqlx::query("UPDATE images SET trashed_at=NOW(),is_public=false WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        post(&path, body.clone(), &cookie, origin).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        get(key, Method::GET, &[("cookie", &cookie)]).await.status(),
        StatusCode::NOT_FOUND
    );
    sqlx::query("UPDATE images SET trashed_at=NULL WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        get(key, Method::GET, &[]).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(key, Method::GET, &[("cookie", &regular)])
            .await
            .status(),
        StatusCode::OK
    );
    sqlx::query("UPDATE users SET quota_bytes=0 WHERE id=$1")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        post(
            &path.replace("thumb/nc.jpg", "thumb/next.jpg"),
            body.clone(),
            &cookie,
            origin
        )
        .await
        .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    sqlx::query("UPDATE images SET is_public=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let cloud = Uuid::new_v4();
    sqlx::query(r#"INSERT INTO storage_locations(id,name,identity,kind,config,public_base_url,delivery_mode)
        VALUES($1,'R2','r2','s3','{"prefix":"covers"}','https://cdn.example/mycovers','public_cdn_redirect')"#)
        .bind(cloud).execute(&pool).await.unwrap();
    sqlx::query("UPDATE images SET storage_id=$2 WHERE id=$1")
        .bind(id)
        .bind(cloud)
        .execute(&pool)
        .await
        .unwrap();
    let cdn = get(key, Method::GET, &[]).await;
    assert_eq!(cdn.status(), StatusCode::FOUND);
    assert!(cdn.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .starts_with("https://cdn.example/mycovers/covers/"));
}
