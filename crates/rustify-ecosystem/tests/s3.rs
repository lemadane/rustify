#![cfg(feature = "s3")]
use futures_util::TryStreamExt;
use rustify_core::{Error, PluginOptions, Rustify};
use rustify_ecosystem::s3::{S3Client, S3Config, S3Method, s3};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn config() -> S3Config {
    S3Config::new("test-bucket", "us-east-1", "test-access", "test-secret")
}
struct Exchange {
    method: &'static str,
    target: &'static str,
    request_body: &'static str,
    status: u16,
    body: &'static str,
    length: usize,
}
impl Exchange {
    fn new(method: &'static str, target: &'static str, status: u16, body: &'static str) -> Self {
        Self {
            method,
            target,
            request_body: "",
            status,
            body,
            length: body.len(),
        }
    }
}
async fn fixture(exchanges: Vec<Exchange>) -> (S3Config, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = config();
    config.endpoint = Some(format!("http://{}", listener.local_addr().unwrap()));
    config.allow_http = true;
    config.max_object_bytes = 32;
    let task = tokio::spawn(async move {
        for exchange in exchanges {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut request = Vec::new();
            let header_end = loop {
                let mut buffer = [0; 4096];
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buffer[..n]);
                if let Some(end) = request.windows(4).position(|s| s == b"\r\n\r\n") {
                    break end + 4;
                }
                assert!(request.len() < 16384);
            };
            let headers = String::from_utf8(request[..header_end].to_vec())
                .unwrap()
                .to_lowercase();
            assert!(
                headers.starts_with(&format!(
                    "{} {} http/1.1",
                    exchange.method.to_lowercase(),
                    exchange.target.to_lowercase()
                )),
                "{headers}"
            );
            assert!(headers.contains("authorization: aws4-hmac-sha256 credential=test-access/"));
            let len: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse()
                .unwrap();
            while request.len() < header_end + len {
                let mut buffer = [0; 4096];
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buffer[..n]);
            }
            assert_eq!(
                &request[header_end..header_end + len],
                exchange.request_body.as_bytes()
            );
            let response = format!(
                "HTTP/1.1 {} Test\r\ncontent-length: {}\r\netag: \"fixture\"\r\nlast-modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nconnection: close\r\n\r\n{}",
                exchange.status, exchange.length, exchange.body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (config, task)
}
#[tokio::test]
async fn signed_http_crud_and_encoding() {
    let mut put = Exchange::new("PUT", "/test-bucket/folder/data.json", 200, "");
    put.request_body = "{\"ok\":true}";
    let mut head = Exchange::new("HEAD", "/test-bucket/folder/data.json", 200, "");
    head.length = 11;
    let (config, task) = fixture(vec![
        put,
        Exchange::new("GET", "/test-bucket/folder/data.json", 200, "{\"ok\":true}"),
        head,
        Exchange::new("DELETE", "/test-bucket/folder/data.json", 204, ""),
        Exchange::new("HEAD", "/test-bucket/folder/data.json", 404, ""),
        Exchange::new("HEAD", "/test-bucket/folder/data.json", 403, ""),
        Exchange::new(
            "GET",
            "/test-bucket/folder/data.json",
            404,
            "private-backend-body",
        ),
        Exchange::new("GET", "/test-bucket/folder/data.json", 200, "not json"),
    ])
    .await;
    let file = S3Client::new(config)
        .unwrap()
        .file("folder/data.json")
        .unwrap();
    file.write_json(&serde_json::json!({"ok": true}))
        .await
        .unwrap();
    assert_eq!(
        file.json::<serde_json::Value>().await.unwrap(),
        serde_json::json!({"ok": true})
    );
    assert_eq!(file.stat().await.unwrap().size, 11);
    file.delete().await.unwrap();
    assert!(!file.exists().await.unwrap());
    assert_eq!(
        file.exists().await.unwrap_err().diagnostic().code,
        "RUSTIFY_S3_002"
    );
    let error = file.bytes().await.unwrap_err();
    assert_eq!(error.diagnostic().code, "RUSTIFY_S3_003");
    assert!(!format!("{error:?}").contains("private-backend-body"));
    assert_eq!(
        file.json::<serde_json::Value>()
            .await
            .unwrap_err()
            .diagnostic()
            .code,
        "RUSTIFY_S3_006"
    );
    task.await.unwrap();
}
#[tokio::test]
async fn size_limits_and_local_validation() {
    let (config, task) = fixture(vec![Exchange::new(
        "GET",
        "/test-bucket/large",
        200,
        "12345678901234567890123456789012345",
    )])
    .await;
    let file = S3Client::new(config).unwrap().file("large").unwrap();
    assert_eq!(
        file.bytes().await.unwrap_err().diagnostic().code,
        "RUSTIFY_S3_004"
    );
    assert_eq!(
        file.write(vec![0; 33], None)
            .await
            .unwrap_err()
            .diagnostic()
            .code,
        "RUSTIFY_S3_004"
    );
    assert_eq!(
        file.write_json(&"x".repeat(32))
            .await
            .unwrap_err()
            .diagnostic()
            .code,
        "RUSTIFY_S3_004"
    );
    assert_eq!(
        file.write("x", Some("bad\r\nheader"))
            .await
            .unwrap_err()
            .diagnostic()
            .code,
        "RUSTIFY_S3_001"
    );
    task.await.unwrap();
}
#[test]
fn configuration_and_keys_are_explicit_and_never_normalized() {
    let client = S3Client::new(config()).unwrap();
    for key in ["", "/leading", "trailing/", "a//b", "a/../b", "a/./b"] {
        assert!(client.file(key).is_err(), "{key}");
    }
    assert!(client.file(&"x".repeat(1025)).is_err());
    assert!(client.file("folder/a b+%?#.txt").is_ok());
    let mut invalid = config();
    invalid.access_key_id.clear();
    assert!(S3Client::new(invalid).is_err());
    for endpoint in [
        "http://localhost:9000",
        "https://user:secret@example.com",
        "https://example.com?secret=yes",
        "file:///tmp",
    ] {
        let mut invalid = config();
        invalid.endpoint = Some(endpoint.into());
        assert!(S3Client::new(invalid).is_err());
    }
}
#[tokio::test]
async fn presigning_is_offline_and_handles_special_keys_and_session_tokens() {
    let mut config = config();
    config.endpoint = Some("https://storage.example.invalid".into());
    config.session_token = Some("temporary-token".into());
    let client = S3Client::new(config).unwrap();
    let file = client.file("folder/a b+%?#.txt").unwrap();
    for method in [
        S3Method::Get,
        S3Method::Put,
        S3Method::Head,
        S3Method::Delete,
    ] {
        let signed = file.presign(method, Duration::from_secs(60)).await.unwrap();
        let url = url::Url::parse(&signed).unwrap();
        assert!(url.path().contains("a%20b%2B%25%3F%23.txt"));
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["X-Amz-Expires"], "60");
        assert_eq!(query["X-Amz-Security-Token"], "temporary-token");
        assert!(query.contains_key("X-Amz-Signature"));
        assert!(!signed.contains("test-secret"));
    }
    for expiry in [Duration::ZERO, Duration::from_secs(604801)] {
        assert!(file.presign(S3Method::Get, expiry).await.is_err());
    }
}
#[tokio::test]
async fn list_fetches_continuations_lazily() {
    let first = "<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>next</NextContinuationToken><Contents><Key>a</Key><LastModified>2024-01-01T00:00:00Z</LastModified><ETag>one</ETag><Size>1</Size></Contents></ListBucketResult>";
    let second = "<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>b</Key><LastModified>2024-01-01T00:00:00Z</LastModified><ETag>two</ETag><Size>2</Size></Contents></ListBucketResult>";
    let (config, task) = fixture(vec![
        Exchange::new("GET", "/test-bucket?list-type=2", 200, first),
        Exchange::new(
            "GET",
            "/test-bucket?continuation-token=next&list-type=2",
            200,
            second,
        ),
    ])
    .await;
    let client = S3Client::new(config).unwrap();
    let objects: Vec<_> = client.list(None).unwrap().try_collect().await.unwrap();
    assert_eq!(
        objects.iter().map(|o| o.key.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    task.await.unwrap();
}
#[tokio::test]
async fn operations_have_overall_deadlines() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = config();
    config.endpoint = Some(format!("http://{}", listener.local_addr().unwrap()));
    config.allow_http = true;
    config.timeout = Duration::from_millis(20);
    let file = S3Client::new(config).unwrap().file("key").unwrap();
    assert_eq!(
        file.bytes().await.unwrap_err().diagnostic().code,
        "RUSTIFY_S3_005"
    );
}
#[tokio::test]
async fn plugin_registration_is_scoped_and_transactional() {
    let client = S3Client::new(config()).unwrap();
    let mut app = Rustify::new();
    let result = app.register_with(PluginOptions::new("rollback"), |p| {
        s3(p, client.clone())?;
        Err(Error::internal("rollback"))
    });
    assert!(result.is_err());
    app.register_with(PluginOptions::new("bucket").prefix("/bucket"), |p| {
        s3(p, client.clone())?;
        assert!(s3(p, client.clone()).is_err());
        p.get("/", async |request, reply| {
            reply.json(request.state::<S3Client>().is_some())
        })?;
        Ok(())
    })
    .unwrap();
    app.register_with(PluginOptions::new("sibling"), |p| {
        assert!(p.state::<S3Client>().is_none());
        s3(p, client.clone())
    })
    .unwrap();
    app.get("/", async |request, reply| {
        reply.json(request.state::<S3Client>().is_some())
    })
    .unwrap();
    assert_eq!(app.inject().get("/").send().await.unwrap().body(), "false");
    assert_eq!(
        app.inject().get("/bucket/").send().await.unwrap().body(),
        "true"
    );
}
