#!/usr/bin/env python3
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import tomllib

TARGETS = {
    "aarch64-apple-darwin": "macos-arm64.dmg",
    "x86_64-pc-windows-msvc": "windows-x64.zip",
    "x86_64-unknown-linux-gnu": "linux-x64.AppImage",
}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def identity(sha, version):
    if not re.fullmatch(r"[0-9a-f]{40}", sha) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+", version):
        raise ValueError("Invalid beta identity")


def select_artifacts(value, run_id, attempt):
    selected = {}
    for item in value:
        match = re.fullmatch(r"beta-(aarch64-apple-darwin|x86_64-pc-windows-msvc|x86_64-unknown-linux-gnu|source)-([0-9]+)", item["name"])
        if not match:
            continue
        target, generation = match[1], int(match[2])
        if generation > attempt or generation < 1 or item.get("expired") or item.get("workflow_run", {}).get("id") != run_id:
            raise ValueError("Artifact does not belong to this live run")
        if target not in selected or generation > selected[target][0]:
            selected[target] = (generation, item)
        elif generation == selected[target][0]:
            raise ValueError("Ambiguous target artifact")
    if set(selected) != set(TARGETS) | {"source"}:
        raise ValueError("Missing target or source artifact")
    return {key: value[1] for key, value in sorted(selected.items())}


def regular(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Not a regular release file: {path.name}")


def assemble(root, out, artifacts, sha, version, run_id, attempt, jobs):
    identity(sha, version)
    selected = select_artifacts(artifacts, run_id, attempt)
    if out.exists():
        raise ValueError("Bundle output must be new")
    out.mkdir(parents=True)
    assets = {}
    lineage = {}

    def add(path):
        regular(path)
        if path.name in assets:
            raise ValueError("Duplicate release asset")
        assets[path.name] = {"sha256": digest(path), "size": path.stat().st_size}
        shutil.copyfile(path, out / path.name)

    for target, item in selected.items():
        directory = root / item["name"]
        if directory.is_symlink() or not directory.is_dir():
            raise ValueError("Missing artifact directory")
        generation = int(item["name"].rsplit("-", 1)[1])
        job_name = "beta-source" if target == "source" else "beta-package-" + target
        matches = [job for job in jobs if job.get("name") == job_name and job.get("run_id") == run_id and job.get("run_attempt") == generation and job.get("status") == "completed" and job.get("conclusion") == "success"]
        if len(matches) != 1 or item.get("workflow_run", {}).get("head_sha") != sha:
            raise ValueError("Artifact has no successful source job at this SHA/attempt")
        lineage[target] = {"artifact_id": item["id"], "run_attempt": generation, "job_id": matches[0]["id"], "job_name": job_name}
        if target == "source":
            names = {f"SecureVault-{version}-source.tar.gz", f"SecureVault-{version}-source-manifest.json"}
            manifest = json.loads((directory / f"SecureVault-{version}-source-manifest.json").read_text())
            if manifest.get("schema") != 1 or manifest.get("commit_sha") != sha or manifest.get("tag") != "v" + version or manifest.get("version") != version:
                raise ValueError("Source identity mismatch")
            archive = directory / f"SecureVault-{version}-source.tar.gz"
            regular(archive)
            if manifest.get("archive") != dict(name=archive.name, size=archive.stat().st_size, sha256=digest(archive)):
                raise ValueError("Source archive differs from its manifest")
        else:
            name = f"SecureVault-{version}-{TARGETS[target]}"
            sidecar = f"{target}.inventory.json"
            names = {name, sidecar}
            inventory = json.loads((directory / sidecar).read_text())
            package = directory / name
            regular(package)
            if (inventory.get("schema"), inventory.get("target"), inventory.get("tag"), inventory.get("commit_sha"), inventory.get("artifact"), inventory.get("size"), inventory.get("sha256")) != (1, target, "v" + version, sha, name, package.stat().st_size, digest(package)):
                raise ValueError("Package inventory mismatch")
            probe = inventory.get("probe", {})
            if probe != dict(updater_protocol=1, product_line="r1", version=version, settings_schema=1, vault_format=None, target=target):
                raise ValueError("Package probe mismatch")
            files = inventory.get("files", [])
            if not files or len({f["path"] for f in files}) != len(files) or sum(f["size"] for f in files) != inventory.get("unpacked_size"):
                raise ValueError("Invalid payload inventory")
        if {p.name for p in directory.iterdir()} != names:
            raise ValueError("Unexpected files in build artifact")
        for name in sorted(names):
            add(directory / name)
    source_path = out / f"SecureVault-{version}-source-manifest.json"
    source = json.loads(source_path.read_text())
    source["release_lineage"] = {
        "commit_sha": sha, "version": version,
        "targets": {target: dict(artifact=f"SecureVault-{version}-{suffix}", **assets[f"SecureVault-{version}-{suffix}"], inventory_sha256=assets[f"{target}.inventory.json"]["sha256"], artifact_id=lineage[target]["artifact_id"], job_id=lineage[target]["job_id"]) for target, suffix in TARGETS.items()},
    }
    source["distribution_complete"] = source.get("materials_complete") is True and source.get("missing_materials") == [] and bool(source.get("material_evidence"))
    source_path.write_text(json.dumps(source, indent=2) + "\n", encoding="utf-8")
    assets[source_path.name] = {"sha256": digest(source_path), "size": source_path.stat().st_size}
    sums = out / "SHA256SUMS"
    sums.write_text("".join(f"{item['sha256']}  {name}\n" for name, item in sorted(assets.items())), encoding="utf-8")
    assets[sums.name] = {"sha256": digest(sums), "size": sums.stat().st_size}
    receipt = dict(schema=1, commit_sha=sha, tag="v" + version, version=version, run_id=run_id, run_attempt=attempt, lineage=lineage, assets=assets)
    (out / "release-receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    return receipt


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    who = commands.add_parser("identity")
    who.add_argument("--manifest", required=True, type=Path)
    who.add_argument("--sha", required=True)
    select = commands.add_parser("select")
    build = commands.add_parser("assemble")
    for command in (select, build):
        command.add_argument("--artifacts", type=Path, required=True)
        command.add_argument("--run-id", type=int, required=True)
        command.add_argument("--attempt", type=int, required=True)
    build.add_argument("--input", type=Path, required=True)
    build.add_argument("--out", type=Path, required=True)
    build.add_argument("--sha", required=True)
    build.add_argument("--version", required=True)
    build.add_argument("--jobs", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "identity":
        version = tomllib.loads(args.manifest.read_text())["package"]["version"]
        identity(args.sha, version)
        print("tag=v" + version)
        print("version=" + version)
    else:
        artifacts = json.loads(args.artifacts.read_text())
        if args.command == "select":
            print(",".join(str(item["id"]) for item in select_artifacts(artifacts, args.run_id, args.attempt).values()))
        else:
            assemble(args.input, args.out, artifacts, args.sha, args.version, args.run_id, args.attempt, json.loads(args.jobs.read_text()))


if __name__ == "__main__":
    main()
