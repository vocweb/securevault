import copy
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile
from unittest.mock import patch

PACKAGING = Path(__file__).resolve().parents[1] / 'packaging'
sys.path.insert(0, str(PACKAGING))
import beta_release as release
import verify_package


def sha(data):
    return hashlib.sha256(data).hexdigest()


class ReleaseReceiptTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.inputs = self.root / 'input'
        self.inputs.mkdir()
        self.version = '0.1.0-beta.3'
        self.commit = 'a' * 40
        self.artifacts = []
        for index, (target, suffix) in enumerate(release.TARGETS.items()):
            directory = self.inputs / f'beta-{target}-1'
            directory.mkdir()
            name = f'SecureVault-{self.version}-{suffix}'
            data = b'synthetic package ' + target.encode()
            (directory / name).write_bytes(data)
            inv = dict(schema=1, target=target, tag='v' + self.version, commit_sha=self.commit, artifact=name, size=len(data), sha256=sha(data), unpacked_size=3, files=[dict(path='synthetic', size=3, sha256=sha(b'abc'), executable=True)], probe=dict(updater_protocol=1, product_line='r1', version=self.version, settings_schema=1, vault_format=None, target=target))
            (directory / f'{target}.inventory.json').write_text(json.dumps(inv))
            self.artifacts.append(dict(id=index + 1, name=directory.name, expired=False, workflow_run=dict(id=91, head_sha=self.commit)))
        directory = self.inputs / 'beta-source-1'
        directory.mkdir()
        name = f'SecureVault-{self.version}-source.tar.gz'
        (directory / name).write_bytes(b'committed source')
        manifest = dict(schema=1, version=self.version, tag='v' + self.version, commit_sha=self.commit, distribution_complete=False, missing_materials=['runtime'], archive=dict(name=name, size=16, sha256=sha(b'committed source')))
        (directory / f'SecureVault-{self.version}-source-manifest.json').write_text(json.dumps(manifest))
        self.artifacts.append(dict(id=4, name=directory.name, expired=False, workflow_run=dict(id=91, head_sha=self.commit)))
        self.jobs = [dict(id=index + 101, name='beta-source' if target == 'source' else 'beta-package-' + target, run_id=91, run_attempt=1, status='completed', conclusion='success') for index, target in enumerate([*release.TARGETS, 'source'])]

    def assemble(self, name='out'):
        return release.assemble(self.inputs, self.root / name, self.artifacts, self.commit, self.version, 91, 2, self.jobs)

    def test_complete_bundle_binds_exact_sha_hashes_and_lineage(self):
        receipt = self.assemble()
        self.assertEqual(receipt['commit_sha'], self.commit)
        self.assertEqual(receipt['lineage']['source']['artifact_id'], 4)
        self.assertEqual(receipt['lineage']['source']['job_id'], 104)
        source = json.loads((self.root / 'out' / f'SecureVault-{self.version}-source-manifest.json').read_text())
        self.assertEqual(source['release_lineage']['commit_sha'], self.commit)
        self.assertFalse(source['distribution_complete'])
        for target, entry in source['release_lineage']['targets'].items():
            self.assertEqual(entry['sha256'], receipt['assets'][entry['artifact']]['sha256'])
            self.assertEqual(entry['job_id'], receipt['lineage'][target]['job_id'])
        for name, expected in receipt['assets'].items():
            data = (self.root / 'out' / name).read_bytes()
            self.assertEqual((sha(data), len(data)), (expected['sha256'], expected['size']))
        self.assertEqual(len(receipt['assets']), 9)
        self.assertIn('source.tar.gz', (self.root / 'out/SHA256SUMS').read_text())

    def test_rerun_uses_new_target_id_but_preserves_successful_target_lineage(self):
        target = next(iter(release.TARGETS))
        new = dict(self.artifacts[0], id=15, name=f'beta-{target}-2')
        self.artifacts.append(new)
        result = release.select_artifacts(self.artifacts, 91, 2)
        self.assertEqual(result[target]['id'], 15)
        self.assertEqual(result['source']['id'], 4)

    def test_failed_wrong_attempt_or_foreign_source_job_blocks_bundle(self):
        for index, patch in enumerate((dict(conclusion='failure'), dict(run_attempt=2), dict(run_id=92))):
            original = dict(self.jobs[0])
            self.jobs[0].update(patch)
            with self.subTest(patch=patch), self.assertRaisesRegex(ValueError, 'source job'):
                self.assemble('job-' + str(index))
            self.jobs[0] = original

    def test_missing_expired_foreign_duplicate_or_future_artifact_is_rejected(self):
        cases = [self.artifacts[:-1]]
        for patch in (dict(expired=True), dict(workflow_run=dict(id=92)), dict(name=self.artifacts[0]['name'].rsplit('-', 1)[0] + '-3')):
            items = copy.deepcopy(self.artifacts)
            items[0].update(patch)
            cases.append(items)
        cases.append(self.artifacts + [dict(self.artifacts[0], id=99)])
        for items in cases:
            with self.subTest(items=items), self.assertRaises(ValueError):
                release.select_artifacts(items, 91, 2)

    def test_wrong_inventory_sha_probe_hash_size_or_extra_files_blocks_bundle(self):
        target = next(iter(release.TARGETS))
        directory = self.inputs / self.artifacts[0]['name']
        path = directory / f'{target}.inventory.json'
        original = json.loads(path.read_text())
        for index, patch in enumerate((dict(commit_sha='b' * 40), dict(sha256='b' * 64), dict(size=999), dict(probe=dict(original['probe'], version='0.1.0-beta.2')))):
            path.write_text(json.dumps(dict(original, **patch)))
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                self.assemble('bad' + str(index))
        path.write_text(json.dumps(original))
        (directory / 'unexpected').write_bytes(b'x')
        with self.assertRaises(ValueError):
            self.assemble('extra')

    def test_changed_source_archive_cannot_reuse_manifest(self):
        archive = self.inputs / 'beta-source-1' / f'SecureVault-{self.version}-source.tar.gz'
        archive.write_bytes(b'changed source archive')
        with self.assertRaisesRegex(ValueError, 'Source archive'):
            self.assemble('changed-source')

    def test_version_and_sha_reject_non_beta_or_mutable_source(self):
        for commit, version in (('HEAD', self.version), (self.commit, '1.0.0'), (self.commit, '1.0.0-beta.1/../../file')):
            with self.assertRaises(ValueError):
                release.identity(commit, version)


class ArchiveGateTests(unittest.TestCase):
    def test_bad_zip_entries_and_download_hash_fail_before_any_payload_runs(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            package = root / 'SecureVault-0.1.0-beta.3-windows-x64.zip'
            target = 'x86_64-pc-windows-msvc'
            for name in ('../outside', '/absolute', 'SecureVault/a:stream', 'SecureVault\\bad', 'SecureVault/../escape', 'SecureVault/nul\x00tail'):
                with self.subTest(name=name):
                    with zipfile.ZipFile(package, 'w') as archive:
                        entry = zipfile.ZipInfo('payload')
                        entry.filename = name
                        archive.writestr(entry, b'abc')
                    inv = dict(artifact=package.name, commit_sha='a' * 40, tag='v0.1.0-beta.3', target=target, size=package.stat().st_size, sha256=release.digest(package), unpacked_size=3)
                    (root / f'{target}.inventory.json').write_text(json.dumps(inv))
                    with patch('zipfile.os.sep', '\\'), self.assertRaises(ValueError):
                        verify_package.verify(root, target, '0.1.0-beta.3', 'a' * 40)
                    inv['sha256'] = '0' * 64
                    (root / f'{target}.inventory.json').write_text(json.dumps(inv))
                    with self.assertRaises(ValueError):
                        verify_package.verify(root, target, '0.1.0-beta.3', 'a' * 40)


if __name__ == '__main__':
    unittest.main()
