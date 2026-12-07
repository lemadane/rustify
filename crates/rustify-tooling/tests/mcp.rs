#![cfg(feature = "mcp")]
use rustify_core::{Error, json};
use rustify_tooling::mcp::{rmcp::ServiceExt, *};
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
struct Client {
    reader: BufReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    server: tokio::task::JoinHandle<()>,
}
impl Client {
    async fn start(server: McpServer) -> Self {
        let (server_io, client_io) = tokio::io::duplex(65536);
        let server = tokio::spawn(async move {
            server
                .serve(server_io)
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap();
        });
        let (read, writer) = tokio::io::split(client_io);
        let mut client = Self {
            reader: BufReader::new(read),
            writer,
            server,
        };
        client.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"untrusted-claimed-admin","version":"1"}}})).await;
        let response = client.receive().await;
        assert_eq!(response["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(response["result"]["capabilities"]["tools"], json!({}));
        client
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        client
    }
    async fn send(&mut self, value: Value) {
        self.writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn receive(&mut self) -> Value {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(3), self.reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    async fn request(&mut self, id: u32, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        let result = self.receive().await;
        assert_eq!(result["id"], id);
        result
    }
    async fn stop(self) {
        drop(self.reader);
        drop(self.writer);
        tokio::time::timeout(Duration::from_secs(3), self.server)
            .await
            .unwrap()
            .unwrap();
    }
}
#[tokio::test]
async fn sdk_negotiation_listing_authorization_and_validation_are_explicit() {
    let allowed = Arc::new(AtomicBool::new(true));
    let authorization = allowed.clone();
    let mut server = McpServer::new("actual-user", McpOptions::default(), move |request| {
        let allowed = authorization.clone();
        async move {
            assert_eq!(request.principal, "actual-user");
            Ok(allowed.load(Ordering::SeqCst) && request.tool == "echo")
        }
    })
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    server.tool("echo","Echo validated text",json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}),move |value|{called.fetch_add(1,Ordering::SeqCst);async move{Ok(value)}}).unwrap();
    server
        .tool(
            "hidden",
            "Not authorized",
            json!({"type":"object"}),
            |_| async { panic!("must never execute") },
        )
        .unwrap();
    let mut client = Client::start(server).await;
    let listed = client.request(1, "tools/list", json!({})).await;
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"]["tools"][0]["name"], "echo");
    assert!(
        client
            .request(
                2,
                "tools/call",
                json!({"name":"echo","arguments":{"text":42}})
            )
            .await
            .get("error")
            .is_some()
    );
    assert!(
        client
            .request(3, "tools/call", json!({"name":"hidden","arguments":{}}))
            .await
            .get("error")
            .is_some()
    );
    assert!(
        client
            .request(4, "tools/call", json!({"name":"unknown","arguments":{}}))
            .await
            .get("error")
            .is_some()
    );
    let result = client
        .request(
            5,
            "tools/call",
            json!({"name":"echo","arguments":{"text":"hello"}}),
        )
        .await;
    assert_eq!(result["result"]["isError"], false);
    assert!(
        result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("hello")
    );
    allowed.store(false, Ordering::SeqCst);
    assert_eq!(
        client.request(6, "tools/list", json!({})).await["result"]["tools"],
        json!([])
    );
    assert!(
        client
            .request(
                7,
                "tools/call",
                json!({"name":"echo","arguments":{"text":"no"}})
            )
            .await
            .get("error")
            .is_some()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    client.stop().await;
}
#[tokio::test]
async fn tool_errors_panics_and_timeouts_are_redacted_and_cancellation_drops_work() {
    let options = McpOptions {
        timeout: Duration::from_millis(200),
        ..Default::default()
    };
    let mut server = McpServer::new("local", options, |_| async { Ok(true) }).unwrap();
    server
        .tool("error", "error", json!({"type":"object"}), |_| async {
            Err(Error::internal("TOP-SECRET"))
        })
        .unwrap();
    server
        .tool("panic", "panic", json!({"type":"object"}), |_| async {
            panic!("private panic")
        })
        .unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let count = drops.clone();
    let started = Arc::new(tokio::sync::Notify::new());
    let notify = started.clone();
    struct Guard(Arc<AtomicUsize>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    server
        .tool("slow", "slow", json!({"type":"object"}), move |_| {
            let count = count.clone();
            let notify = notify.clone();
            async move {
                let _guard = Guard(count);
                notify.notify_one();
                std::future::pending().await
            }
        })
        .unwrap();
    let mut client = Client::start(server).await;
    for (id, name) in [(1, "error"), (2, "panic"), (3, "slow")] {
        let response = client
            .request(id, "tools/call", json!({"name":name,"arguments":{}}))
            .await;
        assert_eq!(response["result"]["isError"], true);
        assert!(!response.to_string().contains("TOP-SECRET"));
    }
    started.notified().await; // Consume the completed timeout call notification.
    client.send(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"slow","arguments":{}}})).await;
    started.notified().await; // Cancellation must interrupt an executing handler.
    client
        .send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":4}}))
        .await;
    // The upgraded SDK suppresses responses to cancelled requests. A subsequent
    // request must still succeed and cancellation must release the handler.
    let response = client.request(5, "tools/list", json!({})).await;
    assert_eq!(response["id"], 5);
    tokio::time::timeout(Duration::from_secs(1), async {
        while drops.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    client.stop().await;
}
#[test]
fn tool_registration_rejects_duplicates_external_schemas_and_invalid_names() {
    let mut server =
        McpServer::new("local", McpOptions::default(), |_| async { Ok(false) }).unwrap();
    server
        .tool("ok", "ok", json!({"type":"object"}), |_| async {
            Ok(json!({}))
        })
        .unwrap();
    for (name, schema) in [
        ("ok", json!({"type":"object"})),
        ("bad name", json!({"type":"object"})),
        (
            "remote",
            json!({"type":"object","$ref":"https://invalid.example/schema"}),
        ),
        ("array", json!({"type":"array"})),
    ] {
        assert!(
            server
                .tool(name, "test", schema, |_| async { Ok(json!({})) })
                .is_err()
        );
    }
}
