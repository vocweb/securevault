import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / 'packaging/source_bundle.py'
spec = importlib.util.spec_from_file_location('source_bundle', SCRIPT)
bundle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bundle)


class SourceBundleTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / 'repo'
        self.root.mkdir()
        self.git('init', '-q')
        self.git('config', 'user.email', 'synthetic@example.invalid')
        self.git('config', 'user.name', 'Synthetic')
        for name, data in {
            'LICENSE': 'GPL synthetic',
            'src/securevault/Cargo.toml': '[package]\nname="securevault"\nversion="0.1.0-beta.3"\nlicense="GPL-3.0-or-later"\n',
            'src/securevault/Cargo.lock': 'version=4\n[[package]]\nname="example"\nversion="1.0.0"\nsource="registry+https://github.com/rust-lang/crates.io-index"\nchecksum="' + 'a' * 64 + '"\n',
            'src/securevault/src/main.rs': 'fn main() {}',
            'src/securevault/packaging/package.sh': 'echo synthetic',
            '.github/workflows/release.yml': 'name: synthetic',
            'plans/private.txt': 'PRIVATE',
            'src/securevault/tests/fixtures/private.txt': 'PRIVATE',
            'src/securevault/target/leak': 'PRIVATE',
            'src/securevault/assets/.env': 'SECRET',
            'docs/design/private': 'PRIVATE',
        }.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(data)
        self.git('add', '.')
        self.git('commit', '-qm', 'synthetic')
        self.sha = self.git('rev-parse', 'HEAD').strip()
        self.out = Path(self.temp.name) / 'out'

    def git(self, *args):
        return subprocess.check_output(['git', '-C', str(self.root), *args], text=True)

    def build(self, version='0.1.0-beta.3'):
        return bundle.create_bundle(self.root, self.sha, version, self.out)

    def test_committed_allowlist_and_hashes_exclude_dirty_private_and_untracked(self):
        path = self.root / 'src/securevault/src/main.rs'
        path.write_text('DIRTY')
        (path.parent / 'untracked.rs').write_text('SECRET')
        archive, manifest_path = self.build()
        manifest = json.loads(manifest_path.read_text())
        with tarfile.open(archive) as tar:
            for entry in manifest['files']:
                data = tar.extractfile('SecureVault-0.1.0-beta.3-source/' + entry['path']).read()
                self.assertEqual(hashlib.sha256(data).hexdigest(), entry['sha256'])
                self.assertEqual(len(data), entry['size'])
                self.assertNotIn(b'PRIVATE', data)
                self.assertNotIn(b'SECRET', data)
                self.assertNotIn(b'DIRTY', data)
            self.assertEqual(len(tar.getmembers()), len(manifest['files']))
        self.assertEqual(manifest['commit_sha'], self.sha)
        self.assertEqual(manifest['tag'], 'v0.1.0-beta.3')
        self.assertFalse(manifest['distribution_complete'])
        self.assertTrue(any(item['id'] == 'cargo-registry-sources' for item in manifest['missing_materials']))
        self.assertEqual(manifest['components'][1]['sha256'], 'a' * 64)

    def test_wrong_version_and_revision_are_rejected(self):
        with self.assertRaises(ValueError):
            self.build('0.1.0-beta.4')
        with self.assertRaises(ValueError):
            bundle.create_bundle(self.root, 'HEAD', '0.1.0-beta.3', self.out)
        self.assertFalse(self.out.exists())

    def test_links_are_rejected_without_following_or_archiving_them(self):
        for target in ['main.rs', '../../../../outside']:
            oid = subprocess.check_output(['git', '-C', str(self.root), 'hash-object', '-w', '--stdin'], input=target.encode()).decode().strip()
            self.git('update-index', '--add', '--cacheinfo', '120000,' + oid + ',src/securevault/src/link.rs')
            self.git('commit', '-qm', 'link synthetic')
            self.sha = self.git('rev-parse', 'HEAD').strip()
            with self.assertRaisesRegex(ValueError, 'link'):
                self.build()
        self.assertFalse(self.out.exists())

    def test_material_evidence_binds_runtime_origin_version_and_current_source(self):
        directory = self.root / 'src/securevault/packaging/distribution-materials'
        directory.mkdir()
        entries = []
        requirements = {
            'example': ('1.0.0', ['source']),
            'AppImage type2-runtime': ('20251108', ['source', 'build', 'notices']),
            'libfuse': ('3.15.0', ['source', 'patch', 'build', 'relink', 'notices']),
            'musl': ('synthetic', ['source', 'build', 'notices']),
            'squashfuse': ('0.5.2', ['source', 'build', 'notices']),
            'zstd': ('synthetic', ['source', 'build', 'notices']),
            'zlib': ('synthetic', ['source', 'build', 'notices']),
            'SecureVault': ('0.1.0-beta.3', ['build', 'binary-source-lineage']),
        }
        synthetic_pins = dict(bundle.RUNTIME_SOURCE_PINS)
        for component, (version, roles) in requirements.items():
            for role in roles:
                name = component.replace(' ', '-') + '-' + role + '.txt'
                data = ('Synthetic material ' + component + role).encode()
                (directory / name).write_bytes(data)
                origin = 'registry+https://github.com/rust-lang/crates.io-index' if component == 'example' else 'synthetic'
                if component in synthetic_pins and role == 'source':
                    origin = synthetic_pins[component][1]
                    synthetic_pins[component] = (version, origin, hashlib.sha256(data).hexdigest())
                entries.append({'path': name, 'sha256': hashlib.sha256(data).hexdigest(), 'size': len(data), 'component': component, 'version': version, 'origin': origin, 'license': 'Synthetic test only', 'role': role})
        lock = self.root / 'src/securevault/Cargo.lock'
        lock.write_text(lock.read_text().replace('a' * 64, entries[0]['sha256']))
        material_manifest = directory / 'manifest.json'
        material_manifest.write_text(json.dumps({'schema': 1, 'files': entries}))
        self.git('add', '.')
        self.git('commit', '-qm', 'synthetic material source')
        self.sha = self.git('rev-parse', 'HEAD').strip()
        _, baseline = bundle.create_bundle(self.root, self.sha, '0.1.0-beta.3', self.out / 'baseline')
        fingerprint = json.loads(baseline.read_text())['source_fingerprint']
        proof = dict(schema=1, version='0.1.0-beta.3', source_fingerprint=fingerprint, runtime_commit=bundle.RUNTIME_COMMIT, runtime_sha256=bundle.RUNTIME_BINARY_SHA256, sources=[{key: item[key] for key in ('component', 'version', 'origin', 'sha256')} for item in entries if item['role'] == 'source'])
        proof_entry = next(item for item in entries if item['role'] == 'binary-source-lineage')

        def commit_proof(value):
            data = json.dumps(value).encode()
            (directory / proof_entry['path']).write_bytes(data)
            proof_entry.update(size=len(data), sha256=hashlib.sha256(data).hexdigest())
            material_manifest.write_text(json.dumps({'schema': 1, 'files': entries}))
            self.git('add', '.')
            self.git('commit', '-qm', 'synthetic proof')
            self.sha = self.git('rev-parse', 'HEAD').strip()

        commit_proof(proof)
        with patch.object(bundle, 'RUNTIME_SOURCE_PINS', synthetic_pins):
            _, result = bundle.create_bundle(self.root, self.sha, '0.1.0-beta.3', self.out / 'complete', directory)
            manifest = json.loads(result.read_text())
            self.assertTrue(manifest['materials_complete'])
            self.assertFalse(manifest['distribution_complete'])
            self.assertEqual(manifest['missing_materials'], [])
            for field, value in [('version', '0.1.0-beta.2'), ('source_fingerprint', '0' * 64), ('runtime_commit', '0' * 40), ('runtime_sha256', '0' * 64)]:
                commit_proof(dict(proof, **{field: value}))
                _, result = bundle.create_bundle(self.root, self.sha, '0.1.0-beta.3', self.out / field, directory)
                self.assertFalse(json.loads(result.read_text())['materials_complete'])
            foreign = dict(proof, sources=[dict(item, origin='https://example.invalid/wrong-runtime') for item in proof['sources']])
            commit_proof(foreign)
            _, result = bundle.create_bundle(self.root, self.sha, '0.1.0-beta.3', self.out / 'foreign-origin', directory)
            self.assertTrue(any(item['id'].startswith('runtime-origin:') for item in json.loads(result.read_text())['missing_materials']))
        commit_proof(proof)
        _, result = bundle.create_bundle(self.root, self.sha, '0.1.0-beta.3', self.out / 'official-hashes', directory)
        self.assertFalse(json.loads(result.read_text())['materials_complete'])
        entries[0]['size'] += 1
        material_manifest.write_text(json.dumps({'schema': 1, 'files': entries}))
        self.git('add', '.')
        self.git('commit', '-qm', 'synthetic invalid evidence')
        self.sha = self.git('rev-parse', 'HEAD').strip()
        with self.assertRaisesRegex(ValueError, 'hash or size'):
            bundle.create_bundle(self.root, self.sha, '0.1.0-beta.3', self.out / 'bad', directory)


    def test_same_commit_produces_identical_archive(self):
        archive, _ = self.build()
        first = archive.read_bytes()
        archive.unlink()
        (self.out / 'SecureVault-0.1.0-beta.3-source-manifest.json').unlink()
        self.build()
        self.assertEqual(first, archive.read_bytes())


if __name__ == '__main__':
    unittest.main()
