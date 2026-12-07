#!/usr/bin/env python3
"""Exercise actual readiness and SIGTERM behavior of the deployment example."""
import http.client
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time

root = Path(__file__).resolve().parents[1]
with socket.socket() as socket_:
    socket_.bind(("127.0.0.1", 0))
    port = socket_.getsockname()[1]

def request(path):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        conn.request("GET", path)
        response = conn.getresponse()
        return response.status, json.loads(response.read())
    finally:
        conn.close()

env = dict(os.environ, RUSTIFY_LISTEN=f"127.0.0.1:{port}", RUSTIFY_DRAIN_DELAY_SECONDS="2")
binary = root / "target/debug/examples/deployment"
with tempfile.TemporaryFile(mode="w+") as log:
    process = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=log)
    try:
        deadline = time.monotonic() + 10
        while True:
            try:
                if request("/health/ready") == (200, {"ready": True}):
                    break
            except OSError:
                pass
            if process.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError("Deployment example did not become ready")
            time.sleep(.02)
        assert request("/health/live") == (200, {"live": True})
        assert request("/?private_token=do-not-log")[0] == 200
        process.send_signal(signal.SIGTERM)
        deadline = time.monotonic() + 1.5
        while request("/health/ready")[0] != 503:
            assert time.monotonic() < deadline, "Readiness did not change"
            time.sleep(.01)
        assert request("/health/live") == (200, {"live": True})
        assert request("/") == (503, {"error": "draining"})
        assert process.wait(timeout=13) == 0
        log.seek(0)
        logs = log.read()
        assert "application_closed" in logs
        assert "do-not-log" not in logs and "private_token" not in logs
        print("PASS: ready/live, draining 503, SIGTERM cleanup, query redaction")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
