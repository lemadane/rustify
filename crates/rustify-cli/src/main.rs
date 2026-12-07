mod format;
mod scaffold;
#[cfg(feature = "sql")]
mod sql;
use rustify_core::{Diagnostic, Error, Manifest, Result, StatusCode};
use serde_json::{Value, json};
use std::process::ExitCode;

const HELP: &str = "Rustify application tooling\n\nUsage: rustify <inspect|routes|schema|plugins|dependencies|validate|diagnose|openapi> --manifest <file> [--json]\n       rustify openapi --manifest <file> [--api-version <version>] [--allow-partial]\n       rustify scaffold <new-directory> --name <name> --rustify-path <rustify-web-directory> [--json]\n       rustify fmt [--check] [--manifest-path <Cargo.toml> | <file.rs>...]\n       rustify fmt --stdin [--edition <edition>]\n       rustify fmt --help\n\nOptional SQL tooling (build with --features sql):\n       rustify sql <validate|schema|explain|generate|lint|migrate> [--file <sql>] [--table <table>] [--dir <migrations>] [--json]\n       Database URL is read from RUSTIFY_DATABASE_URL.\n\nManifest commands read exports from Rustify::export_manifest without application\nexecution. The fmt command formats Rust source using cargo fmt/rustfmt. Schema output describes declared contracts;\nschemas are checked with the framework offline compiler.\n";

fn cli_error(message: impl Into<String>) -> Error {
    Error::new(
        StatusCode::BAD_REQUEST,
        "RUSTIFY_CLI_001",
        message,
        "Run rustify --help for supported arguments.",
    )
}
fn run(arguments: &[String]) -> Result<Option<Value>> {
    if arguments.is_empty() || arguments == ["--help"] || arguments == ["-h"] {
        print!("{HELP}");
        return Ok(None);
    }
    if arguments == ["--version"] {
        println!("rustify {}", env!("CARGO_PKG_VERSION"));
        return Ok(None);
    }
    let command = &arguments[0];
    #[cfg(feature = "sql")]
    if command == "sql" {
        return sql::run(&arguments[1..]).map(Some);
    }
    if command == "scaffold" {
        return scaffold::run(&arguments[1..]).map(Some);
    }
    if ![
        "inspect",
        "routes",
        "schema",
        "plugins",
        "dependencies",
        "validate",
        "openapi",
        "diagnose",
    ]
    .contains(&command.as_str())
    {
        return Err(cli_error(format!("Unknown command: {command}")));
    }
    let mut manifest_path = None;
    let mut api_version = None;
    let mut allow_partial = false;
    let mut flags = arguments[1..].iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--json" => {}
            "--allow-partial" if command == "openapi" && !allow_partial => {
                allow_partial = true;
            }
            "--api-version" if command == "openapi" && api_version.is_none() => {
                api_version = Some(
                    flags
                        .next()
                        .ok_or_else(|| cli_error("--api-version requires a value"))?
                        .clone(),
                );
            }
            "--manifest" if manifest_path.is_none() => {
                manifest_path = Some(
                    flags
                        .next()
                        .ok_or_else(|| cli_error("--manifest requires a file path"))?,
                );
            }
            _ => return Err(cli_error(format!("Unknown or repeated argument: {flag}"))),
        }
    }
    let path = manifest_path.ok_or_else(|| cli_error("--manifest <file> is required"))?;
    let contents =
        std::fs::read(path).map_err(|error| cli_error(format!("Cannot read manifest: {error}")))?;
    let manifest: Manifest = serde_json::from_slice(&contents)
        .map_err(|error| cli_error(format!("Invalid manifest JSON: {error}")))?;
    rustify_tooling::validate_manifest(&manifest).map_err(|error| {
        if error.diagnostic().code == "RUSTIFY_MANIFEST_001" {
            cli_error(error.diagnostic().message.clone())
        } else {
            error
        }
    })?;
    if manifest.manifest_version == 1 && ["plugins", "dependencies"].contains(&command.as_str()) {
        return Err(cli_error(
            "Plugin inspection requires a version 2 manifest; regenerate it with the current framework",
        ));
    }
    let value = match command.as_str() {
        "inspect" => json!(manifest),
        "openapi" => rustify_tooling::openapi::generate(&manifest, rustify_tooling::openapi::OpenApiOptions { version: api_version.unwrap_or_else(|| "0.1.0".into()), allow_partial })?.document,
        "diagnose" => rustify_tooling::openapi::diagnose(&manifest)?,
        "routes" => json!(manifest.routes),
        "plugins" => json!(manifest.scopes.iter().filter(|scope| scope.parent.is_some()).collect::<Vec<_>>()),
        "dependencies" => json!(manifest.scopes.iter().map(|scope| json!({"scope": scope.id, "parent": scope.parent, "name": scope.name, "plugins": scope.dependencies, "services": scope.services, "required_services": scope.required_services})).collect::<Vec<_>>()),
        "schema" => json!(manifest.routes.iter().map(|route| json!({"method": route.method, "path": route.path, "body": route.body_schema, "streaming_body": route.streaming_body, "response": route.response_schema, "responses": route.response_schemas, "params": route.params_schema, "query": route.query_schema, "headers": route.headers_schema, "runtime_enforced": manifest.manifest_version >= 3})).collect::<Vec<_>>()),
        "validate" => json!({"valid": true, "manifest_version": manifest.manifest_version, "routes": manifest.routes.len(), "scope": "manifest structure, route registration, and offline schema compilation; no application execution"}),
        _ => unreachable!("command checked above"),
    };
    Ok(Some(value))
}
fn main() -> ExitCode {
    let native_arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if native_arguments
        .first()
        .is_some_and(|argument| argument == "fmt")
    {
        return match format::run(&native_arguments[1..]) {
            Ok(status) => status,
            Err(error) => {
                eprintln!("{}", json!(error.diagnostic()));
                ExitCode::FAILURE
            }
        };
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(Some(value)) => {
            if arguments.iter().any(|argument| argument == "--json") {
                println!("{value}");
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).expect("JSON value serializes")
                );
            }
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(error) => {
            let diagnostic: &Diagnostic = error.diagnostic();
            eprintln!("{}", json!(diagnostic));
            ExitCode::FAILURE
        }
    }
}
