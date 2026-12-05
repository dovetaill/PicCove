use super::*;
use crate::storage::test_support::*;
use axum::http::request::Parts;
use axum::response::Response as HttpResponse;
use std::io::Write;
use tokio::sync::oneshot;

fn keys() -> Value {
    json!({"access_key_id":"AKIAIOSFODNN7EXAMPLE","secret_access_key":"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY","session_token":"session+/="})
}

// Reconstruct the signed input from the actual HTTP request and independently read body.
fn verify_signature(parts: &Parts, digest: &str, region: &str) {
    let h = &parts.headers;
    let config = S3Config::new(
        "aws_s3",
        &json!({"endpoint":"https://s3.amazonaws.com","bucket":"examplebucket","region":region}),
        &keys(),
    )
    .unwrap();
    let time =
        chrono::NaiveDateTime::parse_from_str(h["x-amz-date"].to_str().unwrap(), "%Y%m%dT%H%M%SZ")
            .unwrap()
            .and_utc();
    let signing = Signing::new(&config, time);
    let auth = h[header::AUTHORIZATION].to_str().unwrap();
    let fields = auth
        .strip_prefix(&format!(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/{}, SignedHeaders=",
            signing.scope
        ))
        .unwrap();
    let (names, signature) = fields.split_once(", Signature=").unwrap();
    let headers: BTreeMap<_, _> = names
        .split(';')
        .map(|n| (n, h[n].to_str().unwrap()))
        .collect();
    assert_eq!(headers["x-amz-content-sha256"], digest);
    assert_eq!(headers["x-amz-security-token"], "session+/=");
    let url = Url::parse(&format!("http://{}{}", headers["host"], parts.uri)).unwrap();
    assert_eq!(
        signing.signature(&parts.method, &url, &headers, digest),
        (names.to_owned(), signature.to_owned())
    );
}

#[test]
fn header_signature_matches_aws_get_object_reference() {
    let config = S3Config::new("aws_s3", &json!({"endpoint":"https://s3.amazonaws.com","bucket":"examplebucket","region":"us-east-1"}), &keys()).unwrap();
    let signing = Signing::new(&config, "2013-05-24T00:00:00Z".parse().unwrap());
    let url = config.object_url("test.txt").unwrap();
    let fields = BTreeMap::from([
        ("host", authority(&url)),
        ("range", "bytes=0-9"),
        ("x-amz-content-sha256", EMPTY_HASH),
        ("x-amz-date", "20130524T000000Z"),
    ]);
    assert_eq!(
        signing.signature(&Method::GET, &url, &fields, EMPTY_HASH).1,
        "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
    );
}

#[tokio::test]
async fn provider_addresses_and_session_token_are_signed_on_the_wire() {
    let tcp = listener().await;
    let addr = tcp.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let received = seen.clone();
    let server = TestServer::start(
        tcp,
        Router::new().fallback(move |req: Request| {
            let received = received.clone();
            async move {
                let (parts, _) = req.into_parts();
                let region = if parts.uri.path().contains("cloudflare_r2") {
                    "auto"
                } else {
                    "ap-test-1"
                };
                verify_signature(&parts, EMPTY_HASH, region);
                assert_eq!(parts.method, Method::HEAD);
                received.lock().await.push((
                    parts.headers[header::HOST].to_str().unwrap().to_owned(),
                    parts.uri.path().to_owned(),
                ));
                StatusCode::NOT_FOUND
            }
        }),
    );
    for (provider, override_style, path_style) in [
        ("cloudflare_r2", None, true),
        ("aliyun_oss", None, false),
        ("tencent_cos", None, false),
        ("aws_s3", None, false),
        ("custom_s3", None, true),
        ("custom_s3", Some(false), false),
    ] {
        let mut config = json!({"endpoint":format!("http://store.test:{}/base%20path",addr.port()),"bucket":"a.b","prefix":"/视频/"});
        if provider != "cloudflare_r2" {
            config["region"] = json!("ap-test-1");
        }
        if let Some(style) = override_style {
            config["path_style"] = json!(style);
        }
        let host = if path_style {
            "store.test"
        } else {
            "a.b.store.test"
        };
        let authority = format!("{host}:{}", addr.port());
        let key = format!("{provider}/100% #?.mp4");
        let path = format!(
            "/base%20path{}/%E8%A7%86%E9%A2%91/{provider}/100%25%20%23%3F.mp4",
            if path_style { "/a.b" } else { "" }
        );
        let client = Client::builder()
            .no_proxy()
            .resolve(host, addr)
            .build()
            .unwrap();
        let driver = S3Backend::new(client, provider, &config, &keys()).unwrap();
        assert!(driver.stat(&key).await.unwrap().is_none());
        assert_eq!(
            seen.lock().await.pop().unwrap(),
            (authority.clone(), path.clone())
        );
        let signed = driver.config.presign_get(&key, Utc::now(), 300).unwrap();
        assert!(signed.starts_with(&format!("http://{authority}{path}?")));
        assert!(signed.contains("X-Amz-Security-Token=session%2B%2F%3D"));
    }
    server.stop().await;
}

#[derive(Default)]
struct Bucket {
    objects: HashMap<String, (u64, Bytes)>,
    parts: Option<Vec<u64>>,
    calls: Vec<String>,
    pause_part: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
    aborted: Option<oneshot::Sender<()>>,
}

async fn object_store(State(bucket): State<Arc<Mutex<Bucket>>>, req: Request) -> HttpResponse {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path();
    let query = parts.uri.query();
    let h = &parts.headers;
    let mut stream = body.into_data_stream();
    let mut len = 0;
    let mut digest = Sha256::new();
    let mut sample = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        digest.update(&chunk);
        len += chunk.len() as u64;
        sample.extend_from_slice(&chunk[..chunk.len().min(4096 - sample.len())]);
    }
    verify_signature(&parts, &hex::encode(digest.finalize()), "us-east-1");
    let mut bucket = bucket.lock().await;
    let response = HttpResponse::builder();
    let status = match (parts.method.clone(), query) {
        (Method::HEAD, None) => {
            bucket.calls.push("head".into());
            if path.ends_with("/denied") {
                403
            } else if let Some((size, _)) = bucket.objects.get(path) {
                return response
                    .header(header::CONTENT_LENGTH, *size)
                    .header(header::ETAG, "\"v1\"")
                    .body(Body::empty())
                    .unwrap();
            } else {
                404
            }
        }
        (Method::PUT, None) => {
            assert_eq!(h[header::CONTENT_LENGTH].to_str().unwrap(), len.to_string());
            assert_eq!(
                h[header::CONTENT_TYPE],
                if path.contains(".piccove-probe-") {
                    "application/octet-stream"
                } else {
                    "video/mp4"
                }
            );
            assert!(!h.contains_key(header::IF_NONE_MATCH), "legacy endpoint");
            bucket.calls.push("put".into());
            assert!(bucket
                .objects
                .insert(path.into(), (len, sample.into()))
                .is_none());
            200
        }
        (Method::POST, Some("uploads")) => {
            assert_eq!(h[header::CONTENT_TYPE], "video/mp4");
            bucket.calls.push("create".into());
            assert!(bucket.parts.replace(Vec::new()).is_none());
            return response.body(Body::from("<InitiateMultipartUploadResult xmlns='urn:s3'><UploadId>u+/= &amp;1</UploadId></InitiateMultipartUploadResult>")).unwrap();
        }
        (Method::PUT, Some(q)) => {
            let n: usize = q
                .strip_prefix("partNumber=")
                .unwrap()
                .strip_suffix("&uploadId=u%2B%2F%3D%20%261")
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(h[header::CONTENT_LENGTH].to_str().unwrap(), len.to_string());
            assert_eq!(len, if n <= 2 { PART_SIZE } else { 3 * MIB });
            assert!(sample.iter().all(|b| usize::from(*b) == n));
            bucket.calls.push(format!("part{n}"));
            if let Some((started, resume)) = bucket.pause_part.take() {
                drop(bucket);
                started.send(()).unwrap();
                let _ = resume.await;
                return response
                    .header(header::ETAG, "\"p1\"")
                    .body(Body::empty())
                    .unwrap();
            }
            if path.ends_with("/bad-part") && n == 2 {
                503
            } else {
                let uploaded = bucket.parts.as_mut().unwrap();
                assert_eq!(uploaded.len() + 1, n);
                uploaded.push(len);
                return response
                    .header(header::ETAG, format!("\"p&{n}\""))
                    .body(Body::empty())
                    .unwrap();
            }
        }
        (Method::POST, Some("uploadId=u%2B%2F%3D%20%261")) => {
            bucket.calls.push("complete".into());
            assert_eq!(h[header::CONTENT_TYPE], "application/xml");
            let expected = (1..=3).map(|n| format!("<Part><PartNumber>{n}</PartNumber><ETag>&quot;p&amp;{n}&quot;</ETag></Part>")).collect::<String>();
            assert_eq!(
                std::str::from_utf8(&sample).unwrap(),
                format!("<CompleteMultipartUpload>{expected}</CompleteMultipartUpload>")
            );
            let body = if path.ends_with("/bad-complete") {
                " \n<Error><Code>InvalidPart</Code></Error>"
            } else {
                let size = bucket.parts.take().unwrap().into_iter().sum();
                bucket.objects.insert(path.to_owned(), (size, Bytes::new()));
                " \n<CompleteMultipartUploadResult xmlns='urn:s3'><ETag>done</ETag></CompleteMultipartUploadResult>"
            };
            return response.body(Body::from(body)).unwrap();
        }
        (Method::DELETE, Some("uploadId=u%2B%2F%3D%20%261")) => {
            bucket.calls.push("abort".into());
            assert!(bucket.parts.take().is_some());
            if let Some(aborted) = bucket.aborted.take() {
                aborted.send(()).unwrap();
            }
            204
        }
        (Method::GET, None) => {
            bucket.calls.push("get".into());
            let (size, bytes) = bucket.objects.get(path).unwrap();
            if let Some(range) = h.get(header::RANGE) {
                let r = parse_range(range.to_str().unwrap(), *size).unwrap();
                return response
                    .status(206)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{size}", r.start, r.end_inclusive),
                    )
                    .body(Body::from(
                        bytes.slice(r.start as usize..=r.end_inclusive as usize),
                    ))
                    .unwrap();
            }
            return response.body(Body::from(bytes.clone())).unwrap();
        }
        (Method::DELETE, None) => {
            bucket.calls.push("delete".into());
            if bucket.objects.remove(path).is_some() {
                204
            } else {
                404
            }
        }
        _ => panic!("unexpected request {} {}", parts.method, parts.uri),
    };
    response.status(status).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn streamed_put_range_probe_and_multipart_commit_or_abort() {
    let tcp = listener().await;
    let config = json!({"endpoint":format!("http://{}",tcp.local_addr().unwrap()),"bucket":"bucket","region":"us-east-1","prefix":"/root"});
    let bucket = Arc::new(Mutex::new(Bucket::default()));
    let server = TestServer::start(
        tcp,
        Router::new()
            .fallback(object_store)
            .with_state(bucket.clone()),
    );
    let b = StorageBackend::S3(
        S3Backend::new(
            StorageCoordinator::default().s3_client,
            "custom_s3",
            &config,
            &keys(),
        )
        .unwrap(),
        permit().await,
    );
    let small = memory(b"abcdefg");
    b.put_new("small", &small, "video/mp4").await.unwrap();
    let stat = b.stat("small", None).await.unwrap().unwrap();
    assert_eq!((stat.size, stat.version.as_deref()), (7, Some("\"v1\"")));
    assert!(matches!(
        b.put_new("small", &small, "video/mp4").await,
        Err(StorageError::Conflict)
    ));
    let r = ByteRange {
        start: 2,
        end_inclusive: 5,
    };
    let stream = b.get_stream("small", None, Some(r)).await.unwrap();
    assert_eq!(
        (stream.total_size, stream.content_length, stream.range),
        (7, 4, Some(r))
    );
    assert_eq!(read(stream).await, b"cdef");
    assert!(b.get_bounded("small", None, 6).await.is_err());
    let stats = b.probe().await.unwrap();
    assert_eq!((stats.available_bytes, stats.total_bytes), (None, None));
    b.delete("small", None).await.unwrap();
    b.delete("small", None).await.unwrap();
    assert!(bucket.lock().await.objects.is_empty());
    bucket.lock().await.calls.clear();
    assert!(
        matches!(b.put_new("denied",&small,"video/mp4").await,Err(StorageError::BadConfig(e)) if e.contains("403"))
    );
    assert_eq!(bucket.lock().await.calls, ["head"]);
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut digest = Sha256::new();
    for (n, mib) in [(1, 16), (2, 16), (3, 3)] {
        let block = vec![n; MIB as usize];
        for _ in 0..mib {
            file.write_all(&block).unwrap();
            digest.update(&block);
        }
        if n == 2 {
            let boundary = PayloadSource::StagedFile {
                path: file.path().into(),
                len: 32 * MIB,
                sha256: hex::encode(digest.clone().finalize()),
            };
            bucket.lock().await.calls.clear();
            b.put_new("boundary", &boundary, "video/mp4").await.unwrap();
            assert_eq!(bucket.lock().await.calls, ["head", "put"]);
        }
    }
    let source = PayloadSource::StagedFile {
        path: file.path().into(),
        len: 35 * MIB,
        sha256: hex::encode(digest.finalize()),
    };
    for (key, expected) in [
        (
            "video",
            &["head", "create", "part1", "part2", "part3", "complete"][..],
        ),
        (
            "bad-part",
            &["head", "create", "part1", "part2", "abort"][..],
        ),
        (
            "bad-complete",
            &[
                "head", "create", "part1", "part2", "part3", "complete", "abort",
            ][..],
        ),
    ] {
        bucket.lock().await.calls.clear();
        let result = b.put_new(key, &source, "video/mp4").await;
        match key {
            "bad-part" => {
                assert!(matches!(result,Err(StorageError::Unavailable(s)) if s.contains("503")))
            }
            "bad-complete" => {
                assert!(
                    matches!(result,Err(StorageError::Unavailable(s)) if s.contains("InvalidPart"))
                )
            }
            _ => {
                result.unwrap();
            }
        }
        let bucket = bucket.lock().await;
        assert_eq!(bucket.calls, expected);
        assert!(bucket.parts.is_none());
        assert_eq!(
            bucket.objects.contains_key(&format!("/bucket/root/{key}")),
            key == "video"
        );
    }
    assert_eq!(b.stat("video", None).await.unwrap().unwrap().size, 35 * MIB);
    let (started, first_part) = oneshot::channel();
    let (resume, paused) = oneshot::channel();
    let (aborted, cleanup) = oneshot::channel();
    {
        let mut bucket = bucket.lock().await;
        bucket.calls.clear();
        bucket.pause_part = Some((started, paused));
        bucket.aborted = Some(aborted);
    }
    let mut upload = Box::pin(b.put_new("cancelled", &source, "video/mp4"));
    tokio::select! {
        _ = &mut upload => panic!("upload finished before the paused part"),
        result = tokio::time::timeout(Duration::from_secs(10), first_part) => result.unwrap().unwrap(),
    }
    drop(upload);
    tokio::time::timeout(Duration::from_secs(5), cleanup)
        .await
        .unwrap()
        .unwrap();
    let _ = resume.send(());
    assert_eq!(
        bucket.lock().await.calls,
        ["head", "create", "part1", "abort"]
    );

    file.as_file().set_len(0).unwrap();
    bucket.lock().await.calls.clear();
    assert!(b
        .put_new("changed-source", &source, "video/mp4")
        .await
        .is_err());
    assert_eq!(bucket.lock().await.calls, ["head", "create", "abort"]);
    server.stop().await;
}

#[test]
fn complete_requires_one_complete_result_document() {
    let root = b"CompleteMultipartUploadResult";
    for xml in [
        "",
        "<Other><CompleteMultipartUploadResult/></Other>",
        "<CompleteMultipartUploadResult>",
        "<CompleteMultipartUploadResult/><Error/>",
        "<CompleteMultipartUploadResult><Error/></CompleteMultipartUploadResult>",
    ] {
        assert!(multipart_xml(xml.as_bytes(), root).is_err());
    }
}
