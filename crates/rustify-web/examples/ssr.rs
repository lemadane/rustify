use rustify_web::{
    ecosystem::templates::{Templates, templates},
    prelude::*,
    tooling::{
        openapi::{OpenApiOptions, generate},
        static_files::{StaticFiles, StaticOptions, static_files},
    },
};
use std::path::Path;
#[tokio::main]
async fn main() -> Result<()> {
    let mut app = Rustify::new();
    app.name("Rustify SSR and tooling example");
    app.route(Route::new(Method::GET, "/api/greeting", async |request: Request, reply: Reply| {
        reply.json(json!({"greeting":format!("Hello, {}!", request.query("name").unwrap_or_else(|| "visitor".into()))}))
    }).name("greeting").description("A JSON endpoint with explicit string query semantics")
        .query_schema(json!({"type":"object","properties":{"name":{"type":"string","maxLength":100}},"additionalProperties":false}))
        .response_schema(json!({"type":"object","properties":{"greeting":{"type":"string"}},"required":["greeting"],"additionalProperties":false})))?;
    // Capture the API registrations deliberately, before adding HTML/assets/docs routes.
    let document = generate(&app.manifest(), OpenApiOptions::default())?.document;
    app.get("/openapi.json", move |_, reply: Reply| {
        let document = document.clone();
        async move { reply.json(document) }
    })?;
    let templates_service = Templates::new(
        [("index.html", include_str!("ssr/index.html"))],
        64 * 1024,
        10_000,
    )?;
    app.register(|plugin| {
        templates(plugin, templates_service)?;
        plugin.route(Route::new(Method::GET, "/", async |request: Request, reply: Reply| {
            let name = request.query("name").unwrap_or_else(|| "visitor".into());
            let html = request.state::<Templates>().unwrap().render("index.html", json!({"name":name}))?;
            reply.header("content-security-policy", "default-src 'none'; style-src 'self'; base-uri 'none'; frame-ancestors 'none'")?.html(html)
        }).query_schema(json!({"type":"object","properties":{"name":{"type":"string","maxLength":100}},"additionalProperties":false})))?;
        Ok(())
    })?;
    let files = StaticFiles::open(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/ssr/assets"),
        StaticOptions::default(),
    )
    .await?;
    app.register_with(PluginOptions::new("assets").prefix("/assets"), |plugin| {
        static_files(plugin, files)
    })?;
    if let Some(path) = std::env::args().nth(1) {
        return app.export_manifest(path);
    }
    app.listen("127.0.0.1:3000").await
}
