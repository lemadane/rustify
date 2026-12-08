//! Uses an existing bucket. Configuration and registration perform no remote I/O.
use rustify_web::{
    prelude::*,
    s3::{S3Client, S3Config, s3},
};

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut config = S3Config::new(
        std::env::var("S3_BUCKET")?,
        std::env::var("AWS_REGION").unwrap_or_else(|_| "us-east-1".into()),
        std::env::var("AWS_ACCESS_KEY_ID")?,
        std::env::var("AWS_SECRET_ACCESS_KEY")?,
    );
    config.session_token = std::env::var("AWS_SESSION_TOKEN").ok();
    config.endpoint = std::env::var("S3_ENDPOINT").ok();
    config.allow_http = std::env::var("S3_ALLOW_HTTP").as_deref() == Ok("true");
    let client = S3Client::new(config)?;
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("assets"), |plugin| {
        s3(plugin, client)?;
        // Expose only a fixed public object, not arbitrary bucket access.
        plugin.get("/welcome", async |request, reply| {
            let file = request
                .state::<S3Client>()
                .ok_or_else(|| Error::internal("S3 service unavailable"))?
                .file("public/welcome.txt")?;
            reply.text(file.text().await?)
        })?;
        Ok(())
    })?;
    app.listen("127.0.0.1:3000").await?;
    Ok(())
}
