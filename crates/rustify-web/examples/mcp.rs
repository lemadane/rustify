//! Local MCP subprocess; stdout contains protocol messages only.
use rustify_web::{
    Result, json,
    tooling::mcp::{McpOptions, McpServer},
};
#[tokio::main]
async fn main() -> Result<()> {
    // The launching application/OS account is the principal. No clientInfo trust.
    let mut server = McpServer::new(
        "local-demo",
        McpOptions::default(),
        |authorization| async move {
            Ok(authorization.principal == "local-demo" && authorization.tool == "greet")
        },
    )?;
    server.tool("greet", "Build a greeting without external effects", json!({
        "type":"object", "properties":{"name":{"type":"string","minLength":1,"maxLength":100}},
        "required":["name"], "additionalProperties":false
    }), |arguments| async move { Ok(json!({"greeting":format!("Hello, {}!", arguments["name"].as_str().expect("validated"))})) })?;
    server.serve_stdio().await
}
