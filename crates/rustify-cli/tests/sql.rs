#![cfg(feature = "sql")]
use std::{
    path::Path,
    process::{Command, Output},
};
fn run(url: &str, command: &str, flag: &str, path: &Path) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rustify"));
    cmd.env("RUSTIFY_DATABASE_URL", url).args(["sql", command]);
    if !flag.is_empty() {
        cmd.arg(flag).arg(path);
    }
    cmd.arg("--json").output().unwrap()
}
#[test]
fn sql_cli_migrations_introspection_validation_and_redaction() {
    let dir = tempfile::tempdir().unwrap();
    let migrations = dir.path().join("migrations");
    std::fs::create_dir(&migrations).unwrap();
    std::fs::write(
        migrations.join("1_initial.sql"),
        "CREATE TABLE items (id INTEGER PRIMARY KEY NOT NULL, name TEXT NOT NULL);",
    )
    .unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("data.sqlite").display()
    );
    for _ in 0..2 {
        let output = run(&url, "migrate", "--dir", &migrations);
        assert!(output.status.success(), "{:?}", output);
    }
    let output = run(&url, "schema", "", dir.path());
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("items"));
    let source = dir.path().join("query.sql");
    std::fs::write(&source, "SELECT id, name FROM items").unwrap();
    for command in ["validate", "explain", "lint"] {
        let output = run(&url, command, "--file", &source);
        assert!(output.status.success(), "{:?}", output);
    }
    let output = run(&url, "generate", "--table", Path::new("items"));
    assert!(output.status.success(), "{:?}", output);
    assert!(String::from_utf8_lossy(&output.stdout).contains("GeneratedRow"));
    for source_text in ["SELECT * FROM nonexistent", "SELECT 1; DROP TABLE items"] {
        std::fs::write(&source, source_text).unwrap();
        assert!(!run(&url, "validate", "--file", &source).status.success());
    }
    std::fs::write(&source, "ANALYZE DELETE FROM items").unwrap();
    assert!(!run(&url, "explain", "--file", &source).status.success());
    let output = run(
        "unknown://user:secret-marker@host/db",
        "schema",
        "",
        dir.path(),
    );
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret-marker"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("secret-marker"));
}
