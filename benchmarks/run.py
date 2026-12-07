#!/usr/bin/env python3
"""Linux loopback measurements with a disposable, private PostgreSQL cluster."""
import argparse
import concurrent.futures
import datetime
import http.client
import hashlib
import json
import os
from pathlib import Path
import platform
import signal
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
PAYLOAD = json.dumps({"items": [{"quantity": 2, "unit_cents": 1200},
                              {"quantity": 3, "unit_cents": 450},
                              {"quantity": 1, "unit_cents": 999}]}).encode()

def command(*args):
    return subprocess.check_output(args, text=True).strip()

def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]

def usage(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split()
    return (int(fields[13]) + int(fields[14])) / os.sysconf("SC_CLK_TCK")

def rss(pid):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmHWM:"):
            return int(line.split()[1])

def worker(port, path, count):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    timings = []
    try:
        for _ in range(count):
            start = time.perf_counter()
            conn.request("POST", path, PAYLOAD, {"Content-Type": "application/json"})
            response = conn.getresponse()
            body = json.loads(response.read())
            if response.status != 200 or body != {"total_cents": 4749, "items_processed": 3}:
                raise RuntimeError((response.status, body))
            timings.append((time.perf_counter() - start) * 1000)
    finally:
        conn.close()
    return timings

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--requests-per-worker", type=int, default=500)
    parser.add_argument("--concurrency", type=int, nargs="+", default=[1, 8, 32])
    parser.add_argument("--output", type=Path, default=ROOT / "docs/release/benchmark-results.json")
    args = parser.parse_args()
    if args.requests_per_worker < 1 or any(c < 1 for c in args.concurrency):
        parser.error("Counts must be positive")
    pg = Path(os.environ.get("PG_BIN", "/usr/lib/postgresql/16/bin"))
    binary = ROOT / "benchmarks/target/release/rustify-workloads"
    results = {
        "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "platform": platform.platform(), "cpu": command("lscpu"),
        "lockfile_sha256": hashlib.sha256((ROOT / "benchmarks/Cargo.lock").read_bytes()).hexdigest(),
        "server_binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "memory": Path("/proc/meminfo").read_text().splitlines()[0],
        "rustc": command("rustc", "-Vv"), "postgres": command(str(pg / "postgres"), "--version"),
        "configuration": {"profile": "release", "http": "HTTP/1.1 keep-alive",
                          "database_connections": 16, "postgres_defaults": True,
                          "tls": False, "payload": json.loads(PAYLOAD),
                          "load": "closed-loop; Python threads on same host; no think time",
                          "host_isolation": "none; other desktop/build processes may run",
                          "warmup_per_endpoint": 100},
        "results": []
    }
    with tempfile.TemporaryDirectory(prefix="rustify-bench-") as temporary:
        temp = Path(temporary)
        data = temp / "data"
        subprocess.run([str(pg / "initdb"), "-D", str(data), "-A", "trust", "--no-locale"], check=True, stdout=subprocess.DEVNULL)
        # No TCP PostgreSQL listener: trust authentication is only on this mode-0700 socket directory.
        subprocess.run([str(pg / "pg_ctl"), "-D", str(data), "-l", str(temp / "postgres.log"),
                        "-o", f"-k {temp} -h ''", "-w", "start"], check=True, stdout=subprocess.DEVNULL)
        server = None
        try:
            port = free_port()
            env = dict(os.environ, RUSTIFY_BENCH_DATABASE=f"host={temp} dbname=postgres",
                       RUSTIFY_BENCH_LISTEN=f"127.0.0.1:{port}")
            with (temp / "server.log").open("w") as log:
                server = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=log)
                for _ in range(100):
                    if server.poll() is not None:
                        raise RuntimeError((temp / "server.log").read_text())
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=.1):
                            break
                    except OSError:
                        time.sleep(.05)
                else:
                    raise RuntimeError("Server did not become ready")
                for endpoint in ["/json", "/crud"]:
                    worker(port, endpoint, 100)
                    for concurrency in args.concurrency:
                        cpu_before = usage(server.pid)
                        started = time.perf_counter()
                        with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
                            samples = [sample for batch in pool.map(
                                lambda _: worker(port, endpoint, args.requests_per_worker), range(concurrency))
                                for sample in batch]
                        elapsed = time.perf_counter() - started
                        samples.sort()
                        row = {"endpoint": endpoint, "concurrency": concurrency,
                               "requests": len(samples), "errors": 0, "elapsed_seconds": elapsed,
                               "requests_per_second": len(samples) / elapsed,
                               "server_cpu_seconds": usage(server.pid) - cpu_before,
                               "server_peak_rss_kib": rss(server.pid),
                               "latency_ms": {str(p): samples[min(len(samples)-1, int(len(samples)*p/100))]
                                              for p in [50, 95, 99]}}
                        results["results"].append(row)
                        print(json.dumps(row), flush=True)
        finally:
            if server is not None and server.poll() is None:
                server.send_signal(signal.SIGTERM)
                try:
                    server.wait(timeout=35)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()
            subprocess.run([str(pg / "pg_ctl"), "-D", str(data), "-m", "fast", "-w", "stop"],
                           check=True, stdout=subprocess.DEVNULL)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(results, indent=2) + "\n")

if __name__ == "__main__":
    main()
