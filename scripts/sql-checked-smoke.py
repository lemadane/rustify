#!/usr/bin/env python3
"""Prove the checked macro accepts real schema columns and rejects absent ones."""
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory(prefix="rustify-sql-checked-") as directory:
    package = Path(directory)
    database = package / "schema.sqlite"
    with sqlite3.connect(database) as connection:
        connection.execute("CREATE TABLE items (id INTEGER PRIMARY KEY NOT NULL)")
    (package / "src").mkdir()
    (package / "Cargo.toml").write_text(f'''[package]
name = "rustify-sql-checked-smoke"
version = "0.0.0"
edition = "2024"
[workspace]
[dependencies]
rustify-sql = {{ path = "{root / 'crates/rustify-sql'}", features = ["checked"] }}
sqlx = {{ version = "0.9.1", default-features = false, features = ["runtime-tokio", "sqlite", "macros"] }}
''')
    env = dict(os.environ, DATABASE_URL=f"sqlite://{database}", CARGO_TARGET_DIR=str(root / "target"))
    env.pop("SQLX_OFFLINE", None)
    source = package / "src/main.rs"
    for column, expected in [("id", True), ("missing_column", False)]:
        source.write_text(f'use rustify_sql::sql_checked;\nfn main() {{ let _ = sql_checked!("SELECT {column} FROM items"); }}\n')
        result = subprocess.run(["cargo", "check", "--manifest-path", str(package / "Cargo.toml")], env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if (result.returncode == 0) != expected:
            raise RuntimeError(result.stdout)
        if not expected and "missing_column" not in result.stdout:
            raise RuntimeError("Expected schema error, got:\n" + result.stdout)
    print("Checked SQL: valid column compiled; missing column rejected.")
