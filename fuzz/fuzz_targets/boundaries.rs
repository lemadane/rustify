#![no_main]
use libfuzzer_sys::fuzz_target;
use rustify_core::{Manifest, Rustify};
use std::sync::OnceLock;

fuzz_target!(|data: &[u8]| {
    // Bound corpus input independently of libFuzzer's command-line setting.
    if data.len() > 4096 {
        return;
    }
    if let Ok(manifest) = serde_json::from_slice::<Manifest>(data) {
        let _ = rustify_tooling::validate_manifest(&manifest);
        let _ = rustify_tooling::openapi::generate(&manifest, Default::default());
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut app = Rustify::new();
    let _ = app.get(text, async |_, reply| reply.text("registered"));
    let _ = app.get("/echo/{value}", async |request, reply| {
        let value = request.param("value")?.to_owned();
        reply.json(rustify_core::json!({"value": value}))
    });
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    });
    runtime.block_on(async {
        let _ = app
            .inject()
            .get(text)
            .header("x-fuzz", text)
            .body(data.to_vec())
            .send()
            .await;
    });
});
