#![no_main]
use libfuzzer_sys::fuzz_target;
use rustify_core::Rustify;
use std::{sync::OnceLock, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};

fuzz_target!(|data: &[u8]| {
    if data.len() > 4096 {
        return;
    }
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    });
    runtime.block_on(async {
        let mut app = Rustify::new();
        app.post("/", async |request, reply| {
            let value = request.json::<serde_json::Value>()?;
            reply.json(value)
        })
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(app.serve(listener, async {
            let _ = stopped.await;
        }));
        let mut socket = TcpStream::connect(address).await.unwrap();
        let exchange = async {
            let _ = socket.write_all(data).await;
            let _ = socket.shutdown().await;
            let mut response = Vec::new();
            let _ = (&mut socket).take(65536).read_to_end(&mut response).await;
        };
        let _ = tokio::time::timeout(Duration::from_millis(100), exchange).await;
        drop(socket);
        let _ = stop.send(());
        let mut server = server;
        match tokio::time::timeout(Duration::from_millis(200), &mut server).await {
            Ok(result) => {
                result
                    .expect("server task panicked")
                    .expect("server failed");
            }
            Err(_) => {
                server.abort();
                let result = server.await;
                assert!(result.is_err_and(|error| error.is_cancelled()));
            }
        }
    });
});
