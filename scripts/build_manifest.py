#!/usr/bin/env python3
"""Generate the rpi-extension.json release manifest from built archives.

Usage:
  python scripts/build_manifest.py --repository OWNER/REPO --tag rpi-tavily-v0.1.0 \
      --source-commit <40-hex> --dist-dir dist --output dist/rpi-extension.json
"""

import argparse
import hashlib
import json
import os
import sys
import tarfile
import tomllib
import zipfile

PLUGIN_ABI = 4


def sha256_file(path: str) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_package() -> tuple[str, str, str]:
    with open("Cargo.toml", "rb") as f:
        cargo = tomllib.load(f)
    package = cargo["package"]
    sdk = cargo["dependencies"]["rpi-plugin-sdk"]
    sdk_version = sdk if isinstance(sdk, str) else sdk["version"]
    return package["name"], package["version"], sdk_version


def library_name(name: str, target: str) -> str:
    stem = name.replace("-", "_")
    if target.endswith("windows-msvc") or target.endswith("windows-gnu"):
        return f"{stem}.dll"
    if target.endswith("apple-darwin"):
        return f"lib{stem}.dylib"
    return f"lib{stem}.so"


def archive_library(archive: str, expected: str) -> bytes:
    if archive.endswith(".zip"):
        with zipfile.ZipFile(archive) as zf:
            for member in zf.namelist():
                if os.path.basename(member) == expected:
                    return zf.read(member)
    else:
        with tarfile.open(archive, "r:gz") as tf:
            for member in tf.getmembers():
                if os.path.basename(member.name) == expected and member.isfile():
                    handle = tf.extractfile(member)
                    if handle is not None:
                        return handle.read()
    raise SystemExit(f"library {expected} not found in {archive}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repository", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--dist-dir", default="dist")
    parser.add_argument("--output", default="dist/rpi-extension.json")
    args = parser.parse_args()

    name, version, sdk_version = load_package()
    expected_tag = f"{name}-v{version}"
    if args.tag != expected_tag:
        print(
            f"tag {args.tag!r} does not match Cargo package {expected_tag!r}",
            file=sys.stderr,
        )
        return 1
    if not (len(args.source_commit) == 40 and all(c in "0123456789abcdef" for c in args.source_commit)):
        print(f"source commit must be a 40-char lowercase hex SHA: {args.source_commit!r}", file=sys.stderr)
        return 1

    prefix = f"{name}-{version}-"
    targets = {}
    for entry in sorted(os.listdir(args.dist_dir)):
        if not entry.startswith(prefix):
            continue
        if entry.endswith(".tar.gz"):
            target = entry[len(prefix):-len(".tar.gz")]
            fmt = "tar.gz"
        elif entry.endswith(".zip"):
            target = entry[len(prefix):-len(".zip")]
            fmt = "zip"
        else:
            continue
        path = os.path.join(args.dist_dir, entry)
        library = library_name(name, target)
        data = archive_library(path, library)
        targets[target] = {
            "url": f"https://github.com/{args.repository}/releases/download/{args.tag}/{entry}",
            "format": fmt,
            "size": os.path.getsize(path),
            "sha256": sha256_file(path),
            "library": {
                "path": library,
                "sha256": hashlib.sha256(data).hexdigest(),
            },
        }

    if not targets:
        print("no release archives found in dist", file=sys.stderr)
        return 1

    manifest = {
        "schema_version": 1,
        "name": name,
        "version": version,
        "repository": f"https://github.com/{args.repository}",
        "tag": args.tag,
        "source_commit": args.source_commit,
        "sdk": {"version": sdk_version, "plugin_abi": PLUGIN_ABI},
        "targets": targets,
    }
    os.makedirs(os.path.dirname(args.output) or ".", exist_ok=True)
    with open(args.output, "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(json.dumps(manifest, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
