use rustify_web::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("info")
        .init();
    let mut app = Rustify::new();
    app.get("/", async |_request, reply| {
        reply.json(json!({ "message": "Hello World" }))
    })?;
    app.get("/hello/{name}", async |request, reply| {
        reply.text(format!("Hello, {}!", request.param("name")?))
    })?;
    app.listen("127.0.0.1:3000").await
}
