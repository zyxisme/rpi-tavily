#!/usr/bin/env python3
"""Package a built extension library into a release archive.

Usage:
  python scripts/package.py --target x86_64-unknown-linux-gnu --format tar.gz --out-dir dist
"""

import argparse
import os
import sys
import tarfile
import tomllib
import zipfile


def load_package() -> tuple[str, str]:
    with open("Cargo.toml", "rb") as f:
        cargo = tomllib.load(f)
    return cargo["package"]["name"], cargo["package"]["version"]


def library_name(name: str, target: str) -> str:
    stem = name.replace("-", "_")
    if target.endswith("windows-msvc") or target.endswith("windows-gnu"):
        return f"{stem}.dll"
    if target.endswith("apple-darwin"):
        return f"lib{stem}.dylib"
    return f"lib{stem}.so"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", required=True)
    parser.add_argument("--format", choices=["tar.gz", "zip"], required=True)
    parser.add_argument("--out-dir", default="dist")
    args = parser.parse_args()

    name, version = load_package()
    library = library_name(name, args.target)
    source = os.path.join("target", args.target, "release", library)
    if not os.path.isfile(source):
        print(f"library not found: {source}", file=sys.stderr)
        return 1

    os.makedirs(args.out_dir, exist_ok=True)
    archive = os.path.join(args.out_dir, f"{name}-{version}-{args.target}.{args.format}")
    if args.format == "tar.gz":
        with tarfile.open(archive, "w:gz") as tf:
            tf.add(source, arcname=library)
    else:
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.write(source, arcname=library)
    print(archive)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
