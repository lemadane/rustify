#!/usr/bin/env python3
"""Run the MySQL driver contract on a private socket-only MariaDB instance."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from urllib.parse import quote

server_binary = shutil.which("mariadbd")
if not server_binary:
    raise SystemExit("mariadbd is required")
with tempfile.TemporaryDirectory(prefix="rustify-sql-maria-") as directory:
    root = Path(directory)
    data = root / "data"
    socket = root / "database.sock"
    subprocess.run(["mariadb-install-db", "--no-defaults", f"--datadir={data}", "--auth-root-authentication-method=normal", "--skip-test-db"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with (root / "server.log").open("w") as log:
        server = subprocess.Popen([server_binary, "--no-defaults", f"--datadir={data}", "--skip-networking", f"--socket={socket}", f"--pid-file={root / 'server.pid'}"], stdout=log, stderr=log)
        try:
            for _ in range(200):
                if server.poll() is not None:
                    raise RuntimeError((root / "server.log").read_text())
                if subprocess.run(["mariadb-admin", "--no-defaults", f"--socket={socket}", "--user=root", "ping"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                    break
                time.sleep(.1)
            else:
                raise RuntimeError("Private MariaDB did not become ready")
            subprocess.run(["mariadb", "--no-defaults", f"--socket={socket}", "--user=root", "-e", "CREATE DATABASE rustify_sql"], check=True)
            env = dict(os.environ, RUSTIFY_SQL_TEST_URL=f"mysql://root@localhost/rustify_sql?socket={quote(str(socket), safe='')}")
            subprocess.run(["cargo", "test", "-p", "rustify-sql", "--all-features", "--locked", "--test", "backends", "--", "--ignored"], check=True, env=env)
        finally:
            if server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()
