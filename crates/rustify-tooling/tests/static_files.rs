#![cfg(feature = "static-files")]
use rustify_core::*;
use rustify_tooling::static_files::*;
use std::path::Path;
async fn application(root: &Path, max: usize) -> Rustify {
    let files = StaticFiles::open(
        root,
        StaticOptions {
            max_file_bytes: max,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("assets").prefix("/assets"), |plugin| {
        static_files(plugin, files)
    })
    .unwrap();
    app
}
#[tokio::test]
async fn static_get_head_and_conditional_precedence() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("style.css"), "body{}").unwrap();
    let app = application(root.path(), 100).await;
    let get = app.inject().get("/assets/style.css").send().await.unwrap();
    assert_eq!(get.status(), StatusCode::OK);
    assert_eq!(get.body(), "body{}");
    assert_eq!(get.headers()["content-type"], "text/css");
    assert_eq!(get.headers()["x-content-type-options"], "nosniff");
    let etag = get.headers()["etag"].to_str().unwrap();
    let modified = get.headers()["last-modified"].to_str().unwrap();
    let head = app.inject().head("/assets/style.css").send().await.unwrap();
    assert!(head.body().is_empty());
    assert_eq!(head.headers()["content-length"], "6");
    assert_eq!(head.headers()["etag"], etag);
    for tag in [
        etag.to_owned(),
        format!("W/{etag}"),
        "*".into(),
        format!("\"other\", {etag}"),
    ] {
        let cached = app
            .inject()
            .get("/assets/style.css")
            .header("if-none-match", &tag)
            .send()
            .await
            .unwrap();
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        assert!(cached.body().is_empty());
    }
    assert_eq!(
        app.inject()
            .get("/assets/style.css")
            .header("if-modified-since", modified)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_MODIFIED
    );
    assert_eq!(
        app.inject()
            .get("/assets/style.css")
            .header("if-none-match", "\"different\"")
            .header("if-modified-since", modified)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.inject()
            .get("/assets/style.css")
            .header("if-match", &format!("W/{etag}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        app.inject()
            .get("/assets/style.css")
            .header("if-unmodified-since", "Thu, 01 Jan 1970 00:00:00 GMT")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_FAILED
    );
    std::fs::write(root.path().join("style.css"), "body{color:red}").unwrap();
    assert_eq!(
        app.inject()
            .get("/assets/style.css")
            .header("if-none-match", etag)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}
#[tokio::test]
async fn static_rejects_traversal_hidden_files_directories_and_oversized_files() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".env"), "secret").unwrap();
    std::fs::write(root.path().join("large"), "123456789").unwrap();
    std::fs::create_dir(root.path().join("dir")).unwrap();
    let app = application(root.path(), 8).await;
    for path in [
        "/assets/../secret",
        "/assets/%2e%2e/secret",
        "/assets/%252e%252e/secret",
        "/assets/.env",
        "/assets/dir",
        "/assets/%5csecret",
        "/assets/C:secret",
        "/assets/missing",
        "/assets//large",
    ] {
        let response = app.inject().get(path).send().await.unwrap();
        assert_ne!(response.status(), StatusCode::OK, "{path}");
        assert!(!String::from_utf8_lossy(response.body()).contains(root.path().to_str().unwrap()));
    }
    assert_eq!(
        app.inject()
            .get("/assets/large")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
}
#[cfg(unix)]
#[tokio::test]
async fn capabilities_block_outside_symlinks_and_special_files() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "secret").unwrap();
    std::fs::write(root.path().join("ok"), "public").unwrap();
    symlink(outside.path().join("secret"), root.path().join("escape")).unwrap();
    symlink("ok", root.path().join("inside")).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(root.path().join("pipe"))
            .status()
            .unwrap()
            .success()
    );
    let app = application(root.path(), 100).await;
    for path in ["/assets/escape", "/assets/pipe"] {
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            app.inject().get(path).send(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    assert_eq!(
        app.inject()
            .get("/assets/inside")
            .send()
            .await
            .unwrap()
            .body(),
        "public"
    );
}
#[tokio::test]
async fn static_wire_response_matches_injection_and_stays_scoped() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::oneshot,
    };
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("hello.txt"), "hello").unwrap();
    let app = application(root.path(), 100).await;
    assert_eq!(
        app.inject()
            .get("/hello.txt")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(app.serve(listener, async {
        let _ = stopped.await;
    }));
    let mut socket = TcpStream::connect(addr).await.unwrap();
    socket
        .write_all(
            b"GET /assets/hello.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    let mut output = String::new();
    socket.read_to_string(&mut output).await.unwrap();
    assert!(output.starts_with("HTTP/1.1 200"));
    assert!(output.ends_with("hello"));
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
