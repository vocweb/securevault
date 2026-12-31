#!/usr/bin/env python3
import argparse
import json
import os
from pathlib import Path, PurePosixPath
import stat
import subprocess
import tempfile
import zipfile

import inventory


def verify(directory, target, version, sha):
    sidecar = directory / f"{target}.inventory.json"
    expected = json.loads(sidecar.read_text())
    package = directory / expected["artifact"]
    if package.parent != directory or package.is_symlink() or not package.is_file():
        raise ValueError("Unsafe package path")
    if expected.get("commit_sha") != sha or expected.get("tag") != "v" + version or expected.get("target") != target or inventory.digest(package) != expected.get("sha256") or package.stat().st_size != expected.get("size"):
        raise ValueError("Downloaded package identity mismatch")
    with tempfile.TemporaryDirectory(prefix="securevault-verify-") as temporary:
        root = Path(temporary)
        mount = root / "mount"
        mounted = False
        try:
            if "apple" in target:
                mount.mkdir()
                subprocess.run(["/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", str(mount), str(package.resolve())], check=True)
                mounted = True
                tree = mount
                executable = tree / "SecureVault.app/Contents/MacOS/SecureVault"
                notices = tree / "SecureVault.app/Contents/Resources"
                subprocess.run(["/usr/bin/codesign", "--verify", "--strict", str(tree / "SecureVault.app")], check=True)
                bundle = subprocess.check_output(["/usr/libexec/PlistBuddy", "-c", "Print :CFBundleIdentifier", str(tree / "SecureVault.app/Contents/Info.plist")], text=True).strip()
                if bundle != "com.vocweb.securevault":
                    raise ValueError("Wrong bundle identifier")
            elif "windows" in target:
                tree = root / "unpacked"
                tree.mkdir()
                seen = set()
                with zipfile.ZipFile(package) as archive:
                    for entry in archive.infolist():
                        name = entry.orig_filename
                        path = PurePosixPath(name)
                        if name != entry.filename or path.is_absolute() or ".." in path.parts or "\\" in name or ":" in name or not name.isascii() or name.casefold() in seen or stat.S_ISLNK(entry.external_attr >> 16):
                            raise ValueError("Unsafe ZIP entry")
                        seen.add(name.casefold())
                    if sum(entry.file_size for entry in archive.infolist()) != expected["unpacked_size"]:
                        raise ValueError("ZIP unpacked size mismatch")
                    archive.extractall(tree)
                executable = tree / "SecureVault/SecureVault.exe"
                notices = tree / "SecureVault"
            elif target == "x86_64-unknown-linux-gnu":
                package.chmod(0o700)
                subprocess.run([str(package.resolve()), "--appimage-extract"], cwd=root, check=True, stdout=subprocess.DEVNULL, timeout=120)
                tree = root / "squashfs-root"
                executable = tree / "AppRun"
                notices = tree
                probe = json.loads(subprocess.check_output([str(package.resolve()), "--appimage-extract-and-run", "--update-probe"], text=True, timeout=60))
                if probe != expected["probe"]:
                    raise ValueError("Outer AppImage probe mismatch")
            else:
                raise ValueError("Unsupported package target")
            actual = inventory.inventory(argparse.Namespace(package=package, root=tree, executable=executable, target=target, version=version, source_sha=sha))
            if actual != expected:
                raise ValueError("Native payload differs from build inventory")
            required = {"LICENSE", "THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_NOTICES_PLATFORMS.txt", "THIRD_PARTY_NOTICES_GRAMMARS.txt", "THIRD_PARTY_NOTICES_DEV.txt", "THIRD_PARTY_NOTICES_UPSTREAM.txt", "UPDATER_NOTICES.txt", "LICENSE.Tree-sitter-0.24.7"}
            if "linux" in target:
                required |= {"LICENSE.AppImage", "LICENSE.libfuse"}
            for name in required:
                inventory.regular(notices / name)
                if (notices / name).stat().st_size == 0:
                    raise ValueError("Empty notice")
        finally:
            if mounted:
                result = subprocess.run(["/usr/bin/hdiutil", "detach", str(mount)])
                if result.returncode == 16:
                    subprocess.run(["/usr/bin/hdiutil", "detach", "-force", str(mount)], check=True)
                else:
                    result.check_returncode()

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", type=Path, required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--sha", required=True)
    args = parser.parse_args()
    verify(args.dir, args.target, args.version, args.sha)


if __name__ == "__main__":
    main()
