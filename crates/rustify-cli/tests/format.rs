use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustify"))
        .current_dir(root)
        .arg("fmt")
        .args(args)
        .output()
        .unwrap()
}

fn pipe(root: &Path, args: &[&str], source: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .current_dir(root)
        .args(["fmt", "--stdin"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(source).unwrap();
    child.wait_with_output().unwrap()
}

fn success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn file_check_write_and_idempotence_preserve_literals_and_comments() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a file.rs");
    let source = "// retain this comment\nfn main(){let text=r###\" { not Rust }  \"###;println!(\"{}\",text);}\n";
    std::fs::write(&path, source).unwrap();
    let check = cli(root.path(), &["--check", "a file.rs"]);
    assert!(!check.status.success());
    assert!(!check.stdout.is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    success(&cli(root.path(), &["a file.rs"]));
    let formatted = std::fs::read_to_string(&path).unwrap();
    assert!(formatted.contains("// retain this comment"));
    assert!(formatted.contains("r###\" { not Rust }  \"###"));
    assert!(formatted.contains("    let text ="));
    success(&cli(root.path(), &["--check", "a file.rs"]));
    success(&cli(root.path(), &["a file.rs"]));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), formatted);
}

#[test]
fn stdin_outputs_only_source_and_check_never_creates_files() {
    let root = tempfile::tempdir().unwrap();
    let source = b"async fn handler(){let x=async {42};x.await;}";
    let output = pipe(root.path(), &[], source);
    success(&output);
    assert!(output.stdout.starts_with(b"async fn handler() {\n"));
    let repeated = pipe(root.path(), &[], &output.stdout);
    success(&repeated);
    assert_eq!(repeated.stdout, output.stdout);
    assert!(!pipe(root.path(), &["--check"], source).status.success());
    success(&pipe(root.path(), &["--check"], &output.stdout));
    // Both sides exceed a pipe buffer; checking must drain output while sending input.
    let large = b"fn repeated() {}\n".repeat(10_000);
    success(&pipe(root.path(), &["--check"], &large));
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    assert!(
        !pipe(root.path(), &["--edition", "2015"], source)
            .status
            .success()
    );
}

#[test]
fn workspace_discovers_members_and_uses_manifest_editions_and_configuration() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nmembers=['one','two']\nresolver='3'\n",
    )
    .unwrap();
    for member in ["one", "two"] {
        let path = root.path().join(member);
        std::fs::create_dir_all(path.join("src")).unwrap();
        std::fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname='{member}'\nversion='0.1.0'\nedition='2024'\n"),
        )
        .unwrap();
        std::fs::write(
            path.join("src/lib.rs"),
            "pub async fn handler(){let _x=42;}",
        )
        .unwrap();
    }
    std::fs::write(root.path().join("rustfmt.toml"), "tab_spaces = 2\n").unwrap();
    assert!(!cli(root.path(), &["--check"]).status.success());
    success(&cli(root.path(), &[]));
    for member in ["one", "two"] {
        let source = std::fs::read_to_string(root.path().join(member).join("src/lib.rs")).unwrap();
        assert!(source.contains("\n  let _x = 42;\n"), "{source}");
    }
    success(&cli(
        root.path(),
        &["--check", "--manifest-path", "Cargo.toml"],
    ));
}

#[test]
fn invalid_arguments_and_inputs_fail_before_modifying_valid_files() {
    let root = tempfile::tempdir().unwrap();
    let source = "fn main(){}";
    std::fs::write(root.path().join("valid.rs"), source).unwrap();
    for args in [
        vec!["--bogus"],
        vec!["--check", "--check"],
        vec!["--edition", "2027", "valid.rs"],
        vec!["--edition", "2024"],
        vec!["--stdin", "valid.rs"],
        vec!["--manifest-path"],
        vec!["--manifest-path", "Cargo.toml", "valid.rs"],
        vec!["valid.rs", "missing.rs"],
        vec!["valid.rs", "--config-path", "missing.toml"],
        vec!["valid.rs", "."],
    ] {
        let output = cli(root.path(), &args);
        assert!(!output.status.success(), "{args:?}");
        let diagnostic: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(diagnostic["code"], "RUSTIFY_FMT_001");
        assert_eq!(
            std::fs::read_to_string(root.path().join("valid.rs")).unwrap(),
            source
        );
    }
    std::fs::write(root.path().join("invalid.rs"), "fn main( {").unwrap();
    assert!(!cli(root.path(), &["invalid.rs"]).status.success());
    assert_eq!(
        std::fs::read_to_string(root.path().join("invalid.rs")).unwrap(),
        "fn main( {"
    );
    success(&cli(root.path(), &["--help"]));
}

#[test]
fn explicit_configuration_and_dash_prefixed_filename() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("style.toml"), "tab_spaces = 2\n").unwrap();
    std::fs::write(root.path().join("-source.rs"), "fn main(){let x=1;}").unwrap();
    success(&cli(
        root.path(),
        &["--config-path", "style.toml", "--", "-source.rs"],
    ));
    assert!(
        std::fs::read_to_string(root.path().join("-source.rs"))
            .unwrap()
            .contains("\n  let x = 1;\n")
    );
}

#[test]
fn missing_formatter_has_actionable_diagnostic() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustify"))
        .current_dir(root.path())
        .env("PATH", root.path())
        .args(["fmt", "--stdin"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let diagnostic: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(diagnostic["code"], "RUSTIFY_FMT_002");
}
