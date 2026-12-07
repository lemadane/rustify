use crate::cli_error;
use rustify_core::Result;
use serde_json::{Value, json};
use std::{fs::OpenOptions, io::Write, path::Path};

pub fn run(arguments: &[String]) -> Result<Value> {
    let target = arguments
        .first()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| cli_error("scaffold requires a new target directory"))?;
    let mut name = None;
    let mut source = None;
    let mut flags = arguments[1..].iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--name" if name.is_none() => {
                name = Some(
                    flags
                        .next()
                        .ok_or_else(|| cli_error("--name requires a value"))?,
                )
            }
            "--rustify-path" if source.is_none() => {
                source = Some(flags.next().ok_or_else(|| {
                    cli_error("--rustify-path requires the rustify-web directory")
                })?)
            }
            "--json" => {}
            _ => return Err(cli_error("Unknown or repeated scaffold option")),
        }
    }
    let name = name.ok_or_else(|| cli_error("--name is required"))?;
    if name.is_empty()
        || name.len() > 64
        || !name.as_bytes()[0].is_ascii_lowercase()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
        || [
            "test",
            "core",
            "std",
            "alloc",
            "proc-macro",
            "self",
            "super",
            "crate",
            "type",
            "fn",
            "mod",
            "pub",
            "use",
            "async",
            "await",
            "move",
            "loop",
            "match",
            "if",
            "else",
            "enum",
            "struct",
            "trait",
            "impl",
            "const",
            "static",
            "ref",
            "let",
            "return",
            "where",
            "while",
            "for",
            "in",
            "as",
            "break",
            "continue",
            "extern",
            "unsafe",
            "dyn",
            "true",
            "false",
            "yield",
            "try",
            "gen",
            "abstract",
            "become",
            "box",
            "do",
            "final",
            "macro",
            "override",
            "priv",
            "typeof",
            "unsized",
            "virtual",
        ]
        .contains(&name.as_str())
    {
        return Err(cli_error(
            "Use a non-keyword lowercase Cargo package name (1–64 letters, digits, hyphens, underscores)",
        ));
    }
    let source =
        std::fs::canonicalize(source.ok_or_else(|| {
            cli_error("--rustify-path is required because Rustify is not published")
        })?)
        .map_err(|_| cli_error("Cannot resolve rustify-web directory"))?;
    let manifest = std::fs::read_to_string(source.join("Cargo.toml"))
        .map_err(|_| cli_error("Cannot read Rustify Cargo.toml"))?;
    if !manifest
        .lines()
        .any(|line| line.trim() == "name = \"rustify-web\"")
        || !source.join("src/lib.rs").is_file()
    {
        return Err(cli_error(
            "--rustify-path must identify the rustify-web crate",
        ));
    }
    let source = source
        .to_str()
        .ok_or_else(|| cli_error("Scaffolding requires a UTF-8 dependency path"))?;
    let cargo = format!(
        "[package]\nname = {}\nversion = \"0.1.0\"\nedition = \"2024\"\nrust-version = \"1.94\"\n\n[workspace]\n\n[dependencies]\nrustify = {{ package = \"rustify-web\", path = {} }}\ntokio = {{ version = \"1\", features = [\"macros\", \"rt-multi-thread\"] }}\n",
        json!(name),
        json!(source)
    );
    // Exclusive directory creation prevents overwriting existing projects, including symlinks.
    // Failures leave the new partial directory for inspection; never remove user files.
    let target = Path::new(target);
    std::fs::create_dir(target)
        .map_err(|_| cli_error("Target must not exist and its parent must be writable"))?;
    std::fs::create_dir(target.join("src"))
        .map_err(|_| cli_error("Cannot create scaffold src directory"))?;
    for (path, content) in [
        ("Cargo.toml", cargo.as_str()),
        ("src/main.rs", MAIN),
        (".gitignore", "/target\n/.rustify\n"),
        ("README.md", README),
    ] {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target.join(path))
            .map_err(|_| cli_error("Cannot create scaffold file; partial project retained"))?;
        file.write_all(content.as_bytes())
            .map_err(|_| cli_error("Cannot write scaffold file; partial project retained"))?;
    }
    Ok(
        json!({"created":true,"directory":target,"name":name,"dependency":"local rustify-web","next":["cargo test","cargo run"]}),
    )
}
const MAIN: &str = r#"use rustify::prelude::*;

fn application() -> Result<Rustify> {
    let mut app = Rustify::new();
    app.get("/health", async |_, reply| reply.json(json!({"status": "ok"})))?;
    Ok(app)
}

#[tokio::main]
async fn main() -> Result<()> {
    let app = application()?;
    if let Some(path) = std::env::args().nth(1) {
        app.validate()?;
        return app.export_manifest(path);
    }
    let address = std::env::var("RUSTIFY_LISTEN").unwrap_or_else(|_| "127.0.0.1:3000".into());
    app.listen(address).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn health() -> Result<()> {
        let response = application()?.inject().get("/health").send().await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), "{\"status\":\"ok\"}");
        Ok(())
    }
}
"#;
const README: &str = "# Rustify application\n\nRun `cargo test`, then `cargo run`. Visit http://127.0.0.1:3000/health.\nSet RUSTIFY_LISTEN to change the bind address. Ctrl-C/SIGTERM drains the server.\nRun `cargo run -- manifest.json` to export registrations without serving.\nThe Cargo dependency points to your local Rustify checkout; update that path when moving this project.\nNo authentication or database is configured.\n";
