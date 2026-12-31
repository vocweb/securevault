#!/usr/bin/env python3
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile
import tomllib

APP = 'src/securevault/'
TREES = {'src', 'assets', 'vendor', 'patches', 'packaging', 'tests', 'examples', '.cargo'}
ROOT_FILES = {'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'build.rs', 'README.md', '.gitignore'}
BLOCKED = {'target', 'private', 'fixtures', 'fixture', 'docs', 'design', 'plans', 'secrets', 'credentials', '__pycache__', '.git', 'node_modules'}
RUNTIME_COMMIT = 'dd6cebedcbddde9c82f89b011e8e1d40b6e43868'
RUNTIME_BINARY_SHA256 = '2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d'
RUNTIME_SOURCE_PINS = {
    'AppImage type2-runtime': ('20251108', 'https://github.com/AppImage/type2-runtime/tree/' + RUNTIME_COMMIT, None),
    'libfuse': ('3.15.0', 'https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz', '70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0'),
    'squashfuse': ('0.5.2', 'https://github.com/vasi/squashfuse/archive/0.5.2.tar.gz', 'db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3'),
}


def git(repo, *args):
    result = subprocess.run(['git', '-C', str(repo), *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode:
        raise ValueError('Git could not read the requested committed source')
    return result.stdout


def allowed(name):
    path = PurePosixPath(name)
    if path.is_absolute() or '..' in path.parts or '\\' in name or ':' in name:
        return False
    if any(part.lower() in BLOCKED or part.lower().startswith(('private-', 'private_', 'fixtures-', 'fixtures_')) for part in path.parts):
        return False
    if any(part.lower().startswith(('.env', 'id_rsa', 'id_ed25519')) or part.lower().endswith(('.pem', '.key', '.p12', '.pfx', '.pkcs8')) for part in path.parts):
        return False
    if name == 'LICENSE':
        return True
    if name.startswith('.github/workflows/'):
        return path.suffix in {'.yml', '.yaml'}
    if not name.startswith(APP):
        return False
    relative = PurePosixPath(name[len(APP):])
    return (len(relative.parts) > 1 and relative.parts[0] in TREES) or (len(relative.parts) == 1 and (relative.name in ROOT_FILES or relative.name.startswith('THIRD_PARTY_NOTICES')))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def material_coverage(materials, repo, source, registry, app_version, fingerprint):
    directory = APP + 'packaging/distribution-materials'
    if Path(materials).resolve() != (Path(repo) / directory).resolve():
        raise ValueError('Materials must use the committed packaging/distribution-materials directory')
    document = json.loads(source(directory + '/manifest.json'))
    if document.get('schema') != 1 or not isinstance(document.get('files'), list):
        raise ValueError('Invalid distribution material manifest')
    verified = []
    seen = set()
    for item in document['files']:
        path = item.get('path', '')
        relative = PurePosixPath(path)
        if not path or relative.is_absolute() or '..' in relative.parts or '\\' in path or ':' in path or path in seen:
            raise ValueError('Unsafe or duplicate material path')
        seen.add(path)
        data = source(directory + '/' + path)
        if not data or len(data) != item.get('size') or digest(data) != item.get('sha256'):
            raise ValueError('Distribution material hash or size mismatch: ' + path)
        for field in ('component', 'version', 'origin', 'license', 'role'):
            if not isinstance(item.get(field), str) or not item[field].strip():
                raise ValueError('Missing material field: ' + field)
        verified.append(item)
    missing = []
    for package in registry:
        if not any(item['component'] == package['name'] and item['version'] == package['version']
                   and item['origin'] == package['origin'] and item['role'] == 'source'
                   and package['sha256'] is not None and item['sha256'] == package['sha256'] for item in verified):
            missing.append({'id': 'cargo-source:' + package['name'] + '@' + package['version'],
                            'required': 'Exact source archive matching Cargo.lock origin and checksum'})
    requirements = {
        'AppImage type2-runtime': ('20251108', {'source', 'build', 'notices'}),
        'libfuse': ('3.15.0', {'source', 'patch', 'build', 'relink', 'notices'}),
        'musl': (None, {'source', 'build', 'notices'}),
        'squashfuse': ('0.5.2', {'source', 'build', 'notices'}),
        'zstd': (None, {'source', 'build', 'notices'}),
        'zlib': (None, {'source', 'build', 'notices'}),
        'SecureVault': (app_version, {'build', 'binary-source-lineage'}),
    }
    for component, (version, roles) in requirements.items():
        for role in sorted(roles):
            if not any(item['component'] == component and item['role'] == role
                       and (version is None or item['version'] == version) for item in verified):
                missing.append({'id': 'material:' + component + ':' + role,
                                'required': 'Committed ' + role + ' material with exact version, origin, hash and license'})
    proof_items = [item for item in verified if item['component'] == 'SecureVault' and item['version'] == app_version and item['role'] == 'binary-source-lineage']
    proof = json.loads(source(directory + '/' + proof_items[0]['path'])) if len(proof_items) == 1 else {}
    if proof.get('schema') != 1 or proof.get('version') != app_version or proof.get('source_fingerprint') != fingerprint or proof.get('runtime_commit') != RUNTIME_COMMIT or proof.get('runtime_sha256') != RUNTIME_BINARY_SHA256:
        missing.append({'id': 'runtime-build-lineage', 'required': 'Structured build evidence for this version and the pinned runtime commit/binary hash'})
    declared = proof.get('sources', [])
    for component in ('AppImage type2-runtime', 'libfuse', 'musl', 'squashfuse', 'zstd', 'zlib'):
        items = [item for item in verified if item['component'] == component and item['role'] == 'source']
        if len(items) != 1:
            missing.append({'id': 'runtime-source:' + component, 'required': 'One exact runtime dependency source with matching build evidence'})
            continue
        item = items[0]
        pin = RUNTIME_SOURCE_PINS.get(component)
        record = {key: item[key] for key in ('component', 'version', 'origin', 'sha256')}
        if record not in declared or (pin and (item['version'] != pin[0] or item['origin'] != pin[1] or (pin[2] is not None and item['sha256'] != pin[2]))):
            missing.append({'id': 'runtime-origin:' + component, 'required': 'Source identity must match the pinned runtime build, not only a component name'})
        if any(value['version'] != item['version'] for value in verified if value['component'] == component):
            missing.append({'id': 'runtime-version:' + component, 'required': 'Patch, source, build, relink and notices must describe the same version'})
    return verified, missing


def create_bundle(repo, sha, version, out, materials=None):
    if not re.fullmatch(r'[0-9a-f]{40}', sha):
        raise ValueError('Pass an immutable full commit SHA')
    if not re.fullmatch(r'\d+\.\d+\.\d+-beta\.\d+', version):
        raise ValueError('Expected a beta Cargo version')
    resolved = git(repo, 'rev-parse', '--verify', sha + '^{commit}').decode().strip()
    if resolved != sha:
        raise ValueError('Commit SHA does not resolve exactly')
    entries = []
    for entry in git(repo, 'ls-tree', '-r', '-z', sha).split(b'\0'):
        if not entry:
            continue
        header, raw_name = entry.split(b'\t', 1)
        mode, kind, oid = header.decode().split()
        name = raw_name.decode('utf-8')
        if not allowed(name):
            continue
        if kind != 'blob' or mode not in {'100644', '100755'}:
            raise ValueError('Source links and submodules require explicit source material: ' + name)
        entries.append((name, mode, oid))
    entries.sort()
    fingerprint = digest('\n'.join(name + ':' + mode + ':' + oid for name, mode, oid in entries if not name.startswith(APP + 'packaging/distribution-materials/')).encode())
    objects = {name: oid for name, _, oid in entries}

    def source(name):
        if name not in objects:
            raise ValueError('Required committed source is missing: ' + name)
        return git(repo, 'cat-file', 'blob', objects[name])

    cargo = tomllib.loads(source(APP + 'Cargo.toml').decode())
    if cargo['package']['version'] != version:
        raise ValueError('Version does not match Cargo.toml at the requested SHA')
    source('LICENSE')
    lock = tomllib.loads(source(APP + 'Cargo.lock').decode())
    components = [{
        'name': 'SecureVault', 'version': version, 'origin': {'commit_sha': sha},
        'sha256': digest(source(APP + 'Cargo.toml')), 'hash_scope': APP + 'Cargo.toml',
        'patches': [], 'license': cargo['package'].get('license', 'not recorded'),
    }]
    registry = []
    for package in lock.get('package', []):
        if 'source' not in package:
            continue
        component = {
            'name': package['name'], 'version': package['version'],
            'origin': package['source'], 'sha256': package.get('checksum'),
            'hash_scope': 'upstream archive declared by Cargo.lock, not bundled or verified',
            'patches': [], 'license': 'Not recorded in Cargo.lock; exact source license review required',
        }
        components.append(component)
        registry.append({'name': package['name'], 'version': package['version'], 'origin': package['source'], 'sha256': package.get('checksum')})
    for name, patch in cargo.get('patch', {}).get('crates-io', {}).items():
        if 'path' not in patch:
            continue
        directory = PurePosixPath(APP + patch['path'])
        manifest_name = str(directory / 'Cargo.toml')
        package = tomllib.loads(source(manifest_name).decode())['package']
        prefix = name + '-' + package['version']
        patches = [p for p in objects if p.startswith(APP + 'patches/' + prefix) and p.endswith('.patch')]
        licenses = [p for p in objects if p.startswith(str(directory) + '/') and PurePosixPath(p).name.startswith('LICENSE')]
        components.append({
            'name': name, 'version': package['version'],
            'origin': 'crates.io ' + prefix + '; see bundled vendor provenance and patches',
            'sha256': digest(source(manifest_name)), 'hash_scope': manifest_name,
            'patches': [{'path': p, 'sha256': digest(source(p))} for p in patches],
            'license': package.get('license', 'not recorded'),
            'license_files': [{'path': p, 'sha256': digest(source(p))} for p in licenses],
        })
    components.extend([
        {'name': 'AppImage type2-runtime', 'version': '20251108', 'origin': 'https://github.com/AppImage/type2-runtime/commit/dd6cebedcbddde9c82f89b011e8e1d40b6e43868', 'sha256': '2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d', 'hash_scope': 'pinned runtime-x86_64 binary, not bundled or verified', 'patches': [], 'license': 'Runtime and static dependency notices require review'},
        {'name': 'libfuse', 'version': '3.15.0', 'origin': 'https://github.com/libfuse/libfuse/tree/fuse-3.15.0', 'sha256': None, 'hash_scope': 'Patched source and linked binary not available', 'patches': ['AppImage runtime mount.c patch and exact build recipe required'], 'license': 'LGPL-2.1-or-later; exact patched source and notices require review'},
    ])
    manifest = {
        'schema': 1, 'commit_sha': sha, 'tag': 'v' + version, 'version': version,
        'distribution_complete': False,
        'materials_complete': False,
        'source_fingerprint': fingerprint,
        'missing_materials': [
            {'id': 'cargo-registry-sources', 'required': 'Exact registry/git source archives, licenses and build dependency sources for the binary graph on each target; lock checksums alone are not corresponding source.', 'components': registry},
            {'id': 'appimage-runtime-sources', 'required': 'Exact source/build scripts and notices for pinned type2-runtime and statically linked musl, squashfuse, zstd and zlib; demonstrate correspondence to the packaged runtime hash.'},
            {'id': 'libfuse-patch-relink', 'required': 'Exact libfuse 3.15.0 patched source including mount.c changes, applicable LGPL notices, object/source materials and tested instructions allowing modification and relinking of the distributed runtime.'},
            {'id': 'binary-source-lineage', 'required': 'Per-target final binary dependency/features, source provenance, reproducible build/package instructions and reviewed material evidence bound to final package digests; Apple binding/SDK redistribution authority remains a separate review gate.'},
        ],
        'components': components,
        'rebuild': {'working_directory': APP.rstrip('/'), 'instructions': [
            'Use rust-toolchain.toml and the native OS SDK/build prerequisites recorded in the bundled release workflow. No SDK redistribution rights are implied.',
            'Obtain the exact reviewed dependency sources and preserve Cargo.lock plus .cargo configuration; this snapshot alone is not an offline build kit.',
            'Run cargo build --locked --release --bins, then bash packaging/package.sh ' + version + ' on each supported native target after satisfying its documented prerequisites.',
            'Local crate replacements and their patch files are included under vendor/ and patches/.',
        ]},
        'relink': {'instructions': ['Rebuild modified application sources with Cargo and the included local patches.', 'For the statically linked AppImage runtime, obtain the missing patched libfuse/runtime source, build configuration and applicable relink materials before attempting redistribution. No verified runtime relink procedure is supplied by this snapshot.']},
        'files': [],
    }
    if materials is not None:
        evidence, missing = material_coverage(materials, repo, source, registry, version, fingerprint)
        manifest['material_evidence'] = evidence
        manifest['missing_materials'] = missing
        manifest['materials_complete'] = not missing
        manifest['relink']['material_manifest'] = APP + 'packaging/distribution-materials/manifest.json'
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    stem = 'SecureVault-' + version + '-source'
    archive_path = out / (stem + '.tar.gz')
    manifest_path = out / (stem + '-manifest.json')
    if archive_path.exists() or manifest_path.exists():
        raise ValueError('Refusing to overwrite existing source outputs')
    created = []
    try:
        with archive_path.open('xb') as raw:
            created.append(archive_path)
            with gzip.GzipFile(filename='', mode='wb', fileobj=raw, mtime=0) as compressed:
                with tarfile.open(fileobj=compressed, mode='w|', format=tarfile.PAX_FORMAT) as archive:
                    for name, mode, oid in entries:
                        data = git(repo, 'cat-file', 'blob', oid)
                        info = tarfile.TarInfo(stem + '/' + name)
                        info.size = len(data)
                        info.mode = int(mode[-3:], 8)
                        info.mtime = 0
                        archive.addfile(info, io.BytesIO(data))
                        manifest['files'].append({'path': name, 'size': len(data), 'sha256': digest(data), 'mode': mode})
        with archive_path.open('rb') as archive_file:
            archive_hash = hashlib.file_digest(archive_file, 'sha256').hexdigest()
        manifest['archive'] = {'name': archive_path.name, 'size': archive_path.stat().st_size, 'sha256': archive_hash}
        with manifest_path.open('x', encoding='utf-8') as output:
            created.append(manifest_path)
            json.dump(manifest, output, ensure_ascii=False, indent=2)
            output.write('\n')
    except BaseException:
        for path in created:
            path.unlink()
        raise
    return archive_path, manifest_path


def main():
    parser = argparse.ArgumentParser(description='Create a committed public source snapshot, not a distribution approval')
    parser.add_argument('--repo', required=True, type=Path)
    parser.add_argument('--sha', required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--materials', type=Path)
    args = parser.parse_args()
    try:
        archive, manifest = create_bundle(args.repo, args.sha, args.version, args.out, args.materials)
    except (ValueError, OSError, KeyError, tomllib.TOMLDecodeError) as error:
        parser.exit(1, str(error) + '\n')
    print(json.dumps({'archive': str(archive), 'manifest': str(manifest)}))


if __name__ == '__main__':
    main()
