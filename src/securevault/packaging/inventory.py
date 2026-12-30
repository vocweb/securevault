#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess

TARGETS = {"aarch64-apple-darwin", "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"}

def digest(path):
    with path.open("rb") as stream:
        value = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(chunk)
        return value.hexdigest()

def regular(path):
    mode = path.lstat().st_mode
    if not stat.S_ISREG(mode) or getattr(path.lstat(), "st_file_attributes", 0) & 0x400:
        raise ValueError(f"Not a regular private payload file: {path}")
    return mode

def inventory(args):
    if args.target not in TARGETS or not re.fullmatch(r"[0-9a-f]{40}", args.source_sha):
        raise ValueError("Invalid target or source SHA")
    if not re.fullmatch(r"\d+\.\d+\.\d+-beta\.\d+", args.version):
        raise ValueError("Invalid beta version")
    package, root, executable = map(Path, (args.package, args.root, args.executable))
    suffix = {"aarch64-apple-darwin": "macos-arm64.dmg", "x86_64-pc-windows-msvc": "windows-x64.zip", "x86_64-unknown-linux-gnu": "linux-x64.AppImage"}[args.target]
    if package.name != f"SecureVault-{args.version}-{suffix}":
        raise ValueError("Artifact name does not match release identity")
    regular(package)
    regular(executable)
    if root.is_symlink() or not root.is_dir():
        raise ValueError("Invalid unpacked root")
    expected_executable = {"aarch64-apple-darwin": "SecureVault.app/Contents/MacOS/SecureVault", "x86_64-pc-windows-msvc": "SecureVault/SecureVault.exe", "x86_64-unknown-linux-gnu": "AppRun"}[args.target]
    if executable.absolute() != (root / expected_executable).absolute():
        raise ValueError("Probe must be the packaged executable")
    files = []
    for parent, dirs, names in os.walk(root, followlinks=False):
        for name in dirs + names:
            path = Path(parent) / name
            relative = path.relative_to(root).as_posix()
            if any(not re.fullmatch(r"[A-Za-z0-9_+(). -]+", part) or part in (".", "..") or part.endswith((".", " ")) or part.split(".")[0].upper() in {"CON", "PRN", "AUX", "NUL", *("COM" + str(i) for i in range(1, 10)), *("LPT" + str(i) for i in range(1, 10))} for part in relative.split("/")):
                raise ValueError("Unsafe inventory path")
            info = path.lstat()
            # AppImage 全体を署名対象とするため、展開木のリンクは追跡もファイル列挙もしない。
            # Xác thực toàn bộ AppImage; không theo hoặc liệt kê symlink trong cây đã giải nén.
            if args.target.endswith("linux-gnu") and stat.S_ISLNK(info.st_mode):
                continue
            if path.is_symlink() or getattr(info, "st_file_attributes", 0) & 0x400:
                raise ValueError("Linked payload entry")
            if path.is_dir():
                continue
            mode = regular(path)
            files.append(dict(path=relative, size=path.stat().st_size, sha256=digest(path), executable=bool(mode & 0o111) or (args.target.endswith("windows-msvc") and path.suffix.lower() == ".exe")))
    paths = {item["path"] for item in files}
    if len({path.casefold() for path in paths}) != len(paths):
        raise ValueError("Case-colliding payload paths")
    helper = {"aarch64-apple-darwin": "SecureVault.app/Contents/Helpers/securevault-update", "x86_64-pc-windows-msvc": "SecureVault/securevault-update.exe", "x86_64-unknown-linux-gnu": "securevault-update"}[args.target]
    if helper not in paths:
        raise ValueError("Missing updater helper")
    result = subprocess.run([str(executable.resolve()), "--update-probe"], check=True, capture_output=True, timeout=15)
    def unique(pairs):
        value = {}
        for key, item in pairs:
            if key in value:
                raise ValueError("Duplicate probe field")
            value[key] = item
        return value
    probe = json.loads(result.stdout, object_pairs_hook=unique)
    if not isinstance(probe, dict):
        raise ValueError("Probe identity mismatch")
    line = probe.get("product_line")
    vault_format = probe.get("vault_format")
    if line not in ("r1", "r2") or (line == "r1" and vault_format is not None) or (line == "r2" and (type(vault_format) is not int or vault_format < 1)):
        raise ValueError("Probe storage contract mismatch")
    expected = dict(updater_protocol=1, product_line=line, version=args.version, settings_schema=1, vault_format=vault_format, target=args.target)
    if not next(item["executable"] for item in files if item["path"] == helper):
        raise ValueError("Updater helper is not executable")
    if not isinstance(probe, dict) or probe != expected or any(type(probe.get(key)) is not int for key in ("updater_protocol", "settings_schema")):
        raise ValueError("Probe identity mismatch")
    if args.target.endswith("linux-gnu"):
        files = [dict(path=package.name, size=package.stat().st_size, sha256=digest(package), executable=bool(regular(package) & 0o111))]
        if not files[0]["executable"]:
            raise ValueError("AppImage is not executable")
    return dict(schema=1, target=args.target, tag="v" + args.version, commit_sha=args.source_sha, artifact=package.name, size=package.stat().st_size, sha256=digest(package), unpacked_size=sum(item["size"] for item in files), files=sorted(files, key=lambda item: item["path"]), probe=probe)

def main():
    parser = argparse.ArgumentParser()
    for name in ("package", "root", "executable", "target", "version", "source-sha", "out"):
        parser.add_argument("--" + name, required=True)
    args = parser.parse_args()
    value = inventory(args)
    Path(args.out).write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")

if __name__ == "__main__":
    main()
