import argparse
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest
import subprocess
import zipfile

spec = importlib.util.spec_from_file_location("inventory", Path(__file__).parents[1] / "packaging/inventory.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class InventoryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / "payload"
        self.exe = self.root / "SecureVault.app/Contents/MacOS/SecureVault"
        self.helper = self.root / "SecureVault.app/Contents/Helpers/securevault-update"
        for path in (self.exe, self.helper):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"helper")
            path.chmod(0o755)
        self.probe = dict(updater_protocol=1, product_line="r1", version="0.1.0-beta.2", settings_schema=1, vault_format=None, target="aarch64-apple-darwin")
        self.write_probe(json.dumps(self.probe))
        self.package = self.base / "SecureVault-0.1.0-beta.2-macos-arm64.dmg"
        self.package.write_bytes(b"synthetic container")
        self.args = argparse.Namespace(package=str(self.package), root=str(self.root), executable=str(self.exe), target=self.probe["target"], version=self.probe["version"], source_sha="a" * 40)

    def write_probe(self, text):
        self.exe.write_text(f"#!{sys.executable}\nimport sys\nassert sys.argv[1:] == ['--update-probe']\nprint({text!r})\n")

    def test_actual_bytes_modes_and_probe(self):
        value = module.inventory(self.args)
        self.assertEqual(value["probe"], self.probe)
        entry = next(item for item in value["files"] if item["path"].endswith("securevault-update"))
        self.assertEqual(entry["sha256"], module.digest(self.helper))
        self.assertTrue(entry["executable"])
        self.helper.write_bytes(b"changed helper")
        self.assertNotEqual(module.inventory(self.args)["files"], value["files"])

    def test_reject_missing_helper(self):
        self.helper.unlink()
        with self.assertRaises(ValueError):
            module.inventory(self.args)

    def test_reject_probe_identity_and_malformed(self):
        for text in ('{}', '[]', 'not-json', json.dumps(dict(self.probe, version="0.1.0-beta.3")), json.dumps(dict(self.probe, updater_protocol=True)), '{"version":"x","version":"y"}'):
            with self.subTest(text=text):
                self.write_probe(text)
                with self.assertRaises(ValueError):
                    module.inventory(self.args)

    def test_r2_requires_a_real_declared_vault_format(self):
        for value in (None, 0, True, "1"):
            self.write_probe(json.dumps(dict(self.probe, product_line="r2", vault_format=value)))
            with self.subTest(value=value), self.assertRaises(ValueError):
                module.inventory(self.args)
        self.probe.update(product_line="r2", vault_format=1)
        self.write_probe(json.dumps(self.probe))
        self.assertEqual(module.inventory(self.args)["probe"], self.probe)

    def test_reject_unsafe_entries(self):
        for name in ('bad:name', 'nonascii-é', 'trailing.', 'SecureVault.app-link'):
            path = self.root / name
            if name.endswith('link'):
                path.symlink_to(self.helper)
            else:
                path.write_bytes(b'x')
            with self.subTest(name=name), self.assertRaises(ValueError):
                module.inventory(self.args)
            path.unlink()

    def test_linux_lists_outer_image_not_extracted_tree(self):
        self.args.target = "x86_64-unknown-linux-gnu"
        self.probe["target"] = self.args.target
        self.exe = self.root / "AppRun"
        self.exe.touch()
        self.exe.chmod(0o755)
        self.write_probe(json.dumps(self.probe))
        self.args.executable = str(self.exe)
        (self.root / "securevault-update").write_bytes(b"linux helper")
        (self.root / "securevault-update").chmod(0o755)
        (self.root / "securevault.png").write_bytes(b"synthetic icon")
        (self.root / ".DirIcon").symlink_to("securevault.png")
        self.package.chmod(0o755)
        renamed = self.package.with_name("SecureVault-0.1.0-beta.2-linux-x64.AppImage")
        self.package.rename(renamed)
        self.package = renamed
        self.args.package = str(renamed)
        value = module.inventory(self.args)
        self.assertEqual(value["files"], [dict(path=self.package.name, size=self.package.stat().st_size, sha256=module.digest(self.package), executable=True)])
        self.assertEqual(value["unpacked_size"], self.package.stat().st_size)

    def test_reject_probe_outside_payload(self):
        other = self.base / 'other'
        other.write_bytes(self.exe.read_bytes())
        other.chmod(0o755)
        self.args.executable = str(other)
        with self.assertRaises(ValueError):
            module.inventory(self.args)

    def test_windows_archive_uses_portable_names_and_preserves_payload(self):
        stage = self.base / "windows-stage"
        payload = stage / "SecureVault"
        payload.mkdir(parents=True)
        (payload / "SecureVault.exe").write_bytes(b"synthetic executable")
        (payload / "securevault-update.exe").write_bytes(b"synthetic helper")
        script = (Path(__file__).parents[1] / "packaging/package.sh").read_text()
        producer = script.split("<<'WINDOWS_ARCHIVE'\n", 1)[1].split("\nWINDOWS_ARCHIVE", 1)[0]
        subprocess.run([sys.executable, "-", str(stage)], input=producer, text=True, check=True, capture_output=True)
        with zipfile.ZipFile(stage / "package.zip") as archive:
            self.assertEqual(set(archive.namelist()), {"SecureVault/SecureVault.exe", "SecureVault/securevault-update.exe"})
            self.assertEqual(archive.read("SecureVault/securevault-update.exe"), b"synthetic helper")
        self.assertEqual((stage / "check/SecureVault/SecureVault.exe").read_bytes(), b"synthetic executable")

if __name__ == '__main__':
    unittest.main()
