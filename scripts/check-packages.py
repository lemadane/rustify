#!/usr/bin/env python3
"""Verify distribution notices, metadata and all packaged Rustify dependencies."""
import json
from pathlib import Path
import subprocess
import tarfile
import tomllib

root = Path(__file__).resolve().parents[1]
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"], cwd=root))
for package in metadata["packages"]:
    archive = Path(metadata["target_directory"]) / "package" / f'{package["name"]}-{package["version"]}.crate'
    prefix = f'{package["name"]}-{package["version"]}/'
    with tarfile.open(archive) as tar:
        for notice in ["LICENSE", "THIRD_PARTY_NOTICES"]:
            assert tar.extractfile(prefix + notice).read() == (root / notice).read_bytes(), (archive, notice)
        assert tar.extractfile(prefix + "README.md").read().strip(), archive
        package_root = Path(package["manifest_path"]).parent
        for source in package_root.rglob("*.rs"):
            relative = source.relative_to(package_root).as_posix()
            assert tar.extractfile(prefix + relative).read() == source.read_bytes(), (archive, relative, "stale source")
        manifest = tomllib.loads(tar.extractfile(prefix + "Cargo.toml").read().decode())
        assert manifest["package"]["license"] == "MIT", archive
        assert manifest["package"]["rust-version"] == "1.94", archive
        for name, dependency in manifest.get("dependencies", {}).items():
            if name.startswith("rustify-"):
                assert dependency.get("version") and "path" not in dependency, (archive, name)
        if package["name"] == "rustify-tooling":
            assert tar.extractfile(prefix + "tests/fixtures/OPENAPI-LICENSE").read()
    print(f'OK {archive.name}')
