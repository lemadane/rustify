#!/usr/bin/env python3
"""Run SQL contract tests against a new private, disposable PostgreSQL cluster."""
import os
from pathlib import Path
import subprocess
import tempfile

pg = Path(os.environ.get("PG_BIN", "/usr/lib/postgresql/16/bin"))
with tempfile.TemporaryDirectory(prefix="rustify-sql-pg-") as directory:
    root = Path(directory)
    data = root / "data"
    subprocess.run([str(pg / "initdb"), "-D", str(data), "-A", "trust", "--no-locale"], check=True, stdout=subprocess.DEVNULL)
    subprocess.run([str(pg / "pg_ctl"), "-D", str(data), "-l", str(root / "postgres.log"), "-o", f"-k {root} -h ''", "-w", "start"], check=True, stdout=subprocess.DEVNULL)
    try:
        env = dict(os.environ, RUSTIFY_SQL_TEST_URL=f"postgresql:///postgres?host={root}")
        subprocess.run(["cargo", "test", "-p", "rustify-sql", "--all-features", "--locked", "--test", "backends", "--", "--ignored"], check=True, env=env)
    finally:
        subprocess.run([str(pg / "pg_ctl"), "-D", str(data), "-m", "fast", "-w", "stop"], check=True, stdout=subprocess.DEVNULL)
