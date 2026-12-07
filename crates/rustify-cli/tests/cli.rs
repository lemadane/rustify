use rustify_core::*;
use std::process::Command;

#[test]
fn exported_manifest_round_trips_through_cli() {
    let path = std::env::temp_dir().join(format!("rustify-manifest-{}.json", std::process::id()));
    let mut app = Rustify::new();
    app.name("CLI test");
    app.get("/health", async |_, reply| reply.text("ok"))
        .unwrap();
    app.export_manifest(&path).unwrap();
    for command in ["inspect", "routes", "schema", "validate"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args([command, "--manifest"])
            .arg(&path)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        if command == "inspect" {
            assert_eq!(value["application"], "CLI test");
        }
        if command == "validate" {
            assert_eq!(value["valid"], true);
        }
    }
    std::fs::write(&path, "{}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["validate", "--manifest"])
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()["code"],
        "RUSTIFY_CLI_001"
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn invalid_arguments_fail_with_json_diagnostics() {
    for arguments in [
        vec!["unknown"],
        vec!["inspect"],
        vec!["inspect", "--manifest"],
        vec!["inspect", "--bogus"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args(arguments)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(serde_json::from_slice::<serde_json::Value>(&output.stderr).is_ok());
    }
}

#[test]
fn plugin_manifest_inspection_validation_and_legacy_support() {
    let path = std::env::temp_dir().join(format!(
        "rustify-plugin-manifest-{}.json",
        std::process::id()
    ));
    let mut app = Rustify::new();
    app.decorate(String::from("service"));
    app.register_with(PluginOptions::new("users").prefix("/api"), |plugin| {
        plugin.require::<String>();
        plugin.get("/users", async |_, reply| reply.text("users"))?;
        Ok(())
    })
    .unwrap();
    app.export_manifest(&path).unwrap();
    for command in ["plugins", "dependencies"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args([command, "--manifest"])
            .arg(&path)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(!value.as_array().unwrap().is_empty());
    }
    let manifest = serde_json::to_value(app.manifest()).unwrap();
    for broken in 0..4 {
        let mut value = manifest.clone();
        match broken {
            0 => value["scopes"][1]["parent"] = 1.into(),
            1 => value["routes"][0]["scope"] = 999.into(),
            2 => value["scopes"][1]["dependencies"] = json!(["missing"]),
            _ => value["scopes"][0]["services"] = json!([]),
        }
        std::fs::write(&path, value.to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args(["validate", "--manifest"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success());
    }
    let mut legacy = manifest;
    legacy["manifest_version"] = 1.into();
    legacy.as_object_mut().unwrap().remove("scopes");
    legacy["routes"][0].as_object_mut().unwrap().remove("scope");
    std::fs::write(&path, legacy.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["validate", "--manifest"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["plugins", "--manifest"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn schema_inspection_reports_enforcement_and_validation_rejects_invalid_contracts() {
    let path = std::env::temp_dir().join(format!(
        "rustify-schema-manifest-{}.json",
        std::process::id()
    ));
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::POST, "/", async |_: Request, reply: Reply| {
            reply.json(json!({"ok":true}))
        })
        .body_schema(json!({"type":"object"}))
        .response_schema_for(StatusCode::OK, json!({"type":"object", "required":["ok"]})),
    )
    .unwrap();
    app.export_manifest(&path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["schema", "--manifest"])
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(schema[0]["runtime_enforced"], true);
    assert_eq!(schema[0]["responses"]["200"]["required"], json!(["ok"]));
    let mut manifest = serde_json::to_value(app.manifest()).unwrap();
    manifest["routes"][0]["body_schema"] = json!({"type":"bogus"});
    std::fs::write(&path, manifest.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["validate", "--manifest"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()["code"],
        "RUSTIFY_SCHEMA_001"
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn streaming_manifest_metadata_round_trips_and_rejects_buffered_body_contracts() {
    let path = std::env::temp_dir().join(format!(
        "rustify-stream-manifest-{}.json",
        std::process::id()
    ));
    let mut app = Rustify::new();
    app.on_transport(|_, _| {});
    app.route(
        Route::new(Method::POST, "/", async |_, reply: Reply| reply.text("ok")).stream_body(),
    )
    .unwrap();
    let mut manifest = serde_json::to_value(app.manifest()).unwrap();
    assert_eq!(manifest["manifest_version"], 4);
    assert_eq!(manifest["scopes"][0]["transport_hooks"], 1);
    std::fs::write(&path, manifest.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["schema", "--manifest"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()[0]["streaming_body"],
        true
    );
    manifest["routes"][0]["body_schema"] = json!({});
    std::fs::write(&path, manifest.to_string()).unwrap();
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args(["validate", "--manifest"])
            .arg(&path)
            .output()
            .unwrap()
            .status
            .success()
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn openapi_and_diagnose_commands_use_actual_manifest_and_explicit_partial_mode() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("manifest.json");
    let mut app = Rustify::new();
    app.get("/ok", async |_, reply| reply.text("ok")).unwrap();
    app.get("/assets/{*path}", async |_, reply| reply.text("asset"))
        .unwrap();
    app.export_manifest(&path).unwrap();
    let strict = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["openapi", "--manifest"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!strict.status.success());
    let partial = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["openapi", "--manifest"])
        .arg(&path)
        .args(["--allow-partial", "--api-version", "2.0.0", "--json"])
        .output()
        .unwrap();
    assert!(partial.status.success());
    let output: serde_json::Value = serde_json::from_slice(&partial.stdout).unwrap();
    assert_eq!(output["openapi"], "3.1.1");
    assert_eq!(output["info"]["version"], "2.0.0");
    assert_eq!(
        output["x-rustify-omitted-routes"].as_array().unwrap().len(),
        1
    );
    let diagnostics = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["diagnose", "--manifest"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(diagnostics.status.success());
    assert!(
        serde_json::from_slice::<serde_json::Value>(&diagnostics.stdout).unwrap()["findings"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );
}
#[test]
fn scaffold_creates_new_project_and_never_overwrites_existing_directory() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("new app");
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../rustify-web");
    let scaffold = || {
        Command::new(env!("CARGO_BIN_EXE_rustify"))
            .arg("scaffold")
            .arg(&project)
            .args(["--name", "my-app", "--rustify-path"])
            .arg(&source)
            .output()
            .unwrap()
    };
    let created = scaffold();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(project.join("src/main.rs").exists());
    let original = std::fs::read(project.join("Cargo.toml")).unwrap();
    assert!(!scaffold().status.success());
    assert_eq!(std::fs::read(project.join("Cargo.toml")).unwrap(), original);
    let invalid = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .arg("scaffold")
        .arg(root.path().join("invalid"))
        .args(["--name", "../escape", "--rustify-path"])
        .arg(&source)
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(!root.path().join("invalid").exists());
    // Cargo validates the generated TOML/path, including a target directory with spaces.
    let metadata = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(project.join("Cargo.toml"))
        .output()
        .unwrap();
    assert!(
        metadata.status.success(),
        "{}",
        String::from_utf8_lossy(&metadata.stderr)
    );
}

#[test]
fn saved_manifest_versions_remain_readable_and_future_versions_fail_closed() {
    for version in 1..=4 {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/fixtures/manifests/v{version}.json"));
        let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args(["validate", "--manifest"])
            .arg(&path)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "v{version}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
            .args(["openapi", "--manifest"])
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), version >= 3);
    }
    let mut future: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/manifests/v4.json")).unwrap();
    future["manifest_version"] = 99.into();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("future.json");
    std::fs::write(&path, serde_json::to_vec(&future).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .args(["validate", "--manifest"])
        .arg(path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()["code"],
        "RUSTIFY_CLI_001",
    );
}
