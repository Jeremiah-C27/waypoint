"""Release checks run without building the application or accessing production keys."""
import hashlib
import json
from importlib.util import spec_from_file_location, module_from_spec
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

DIST = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(DIST), str(DIST / "windows")]
import stage
import signing

spec = spec_from_file_location("desktop", DIST.parent / "scripts/build-desktop.py")
desktop = module_from_spec(spec)
spec.loader.exec_module(desktop)


class ReleaseChecks(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.site = self.root / "site"
        self.site.mkdir()
        self.feed = self.site / "latest.json"
        self.feed.write_bytes(b'{"version":"1.2.3"}')
        self.key = "A" * 40
        (self.site / "SHA256SUMS").write_bytes(stage.manifest(self.site).encode())

    def test_packaging_ignores_build_time(self):
        for suffix in ["zip", "tar.gz", "tar.xz"]:
            archive = self.root / f"archive.{suffix}"
            desktop.pack(self.site, archive)
            original = archive.read_bytes()
            os.utime(self.feed, (1, 1))
            desktop.pack(self.site, archive)
            self.assertEqual(original, archive.read_bytes())

    def test_inventory_matches_target(self):
        def metadata(*command, **kwargs):
            if command[0] == "cargo":
                return '{"packages":[]}'
            if command[:2] == ("go", "env"):
                return str(self.root)
            if command[:2] == ("go", "list"):
                return f"example.org/lib v1.0.0|{self.root}"
            return "fixture"

        (self.root / "LICENSE").write_text("sample")
        for system in ["linux", "windows"]:
            with patch.object(desktop, "output", side_effect=metadata):
                report = self.root / "report.json"
                desktop.licenses("target", {"GOOS": system}, report)
                self.assertNotIn(str(self.root), report.read_text())
                data = json.loads(report.read_bytes())
                self.assertEqual(desktop.WINTUN_URL in data["inputs"], system == "windows")
                self.assertEqual("tools/waypoint-lbfo/go.sum" in data["inputs"], system == "windows")
                self.assertTrue(any(entry["dependency"] == "example.org/lib v1.0.0"
                                    and entry["notice_sha256"] for entry in data["dependencies"]))

    def test_signed_bytes_get_pinned(self):
        with patch.object(signing, "sign", side_effect=lambda path, cert: path.write_bytes(b"signed")):
            digest = desktop.helper_digest(self.feed, self.key)
        self.assertEqual(digest, hashlib.sha256(b"signed").hexdigest())

    @patch("stage.subprocess.check_output")
    def test_primary_key_and_subkey(self, check):
        check.return_value = f"[GNUPG:] VALIDSIG {'D'*40} ... {self.key}\n"
        stage.verify_site(self.site, self.key)
        with self.assertRaisesRegex(ValueError, "signing key"):
            stage.verify_site(self.site, "B" * 40)
        self.feed.write_bytes(b"modified")
        with self.assertRaisesRegex(ValueError, "signed manifest"):
            stage.verify_site(self.site, self.key)

    @patch("stage.verify_signature")
    def test_reject_new_unlisted_files(self, verify):
        (self.site / "extra.exe").write_bytes(b"MZ")
        with self.assertRaisesRegex(ValueError, "signed manifest"):
            stage.verify_site(self.site, self.key)

    @patch("stage.verify_signature")
    def test_reject_rollback(self, verify):
        build = self.root / "build"
        build.mkdir()
        (build / "base-url").write_text("")
        (build / "notes.txt").write_text("test")
        for version in ["1.2.3", "1.2.1"]:
            (build / "version").write_text(version)
            with self.assertRaisesRegex(ValueError, "Increase the version"):
                stage.assemble(build, self.root / "fresh", self.key, self.site)

    @patch("stage.run")
    def test_local_installer_staging_requires_matching_checksum(self, run):
        build = self.root / "build"
        (build / "windows").mkdir(parents=True)
        for name, text in [("base-url", ""), ("notes.txt", "test"), ("version", "1.2.3"),
                           ("astra-waypoint_1.2.3-1_amd64.deb", ""), ("astra-waypoint-1.2.3-1.x86_64.rpm", "")]:
            (build / name).write_text(text)
        setup = build / "windows" / "Waypoint-1.2.3-x64-setup.exe"
        setup.write_bytes(b"MZ")
        with self.assertRaises(FileNotFoundError):
            stage.assemble(build, self.site, self.key, None)
        Path(str(setup) + ".sha256").write_text("bad")
        with self.assertRaisesRegex(ValueError, "checksum"):
            stage.assemble(build, self.site, self.key, None)
        self.assertFalse(any(call.args[0] == "osslsigncode" for call in run.call_args_list))

    @patch("stage.run")
    def test_windows_checksum_before_signature(self, run):
        exe = self.root / "setup.exe"
        exe.write_bytes(b"MZ")
        sums = self.root / "setup.exe.sha256"
        sums.write_text("bad")
        with self.assertRaisesRegex(ValueError, "checksum"):
            stage.verify_installer(exe)
        run.assert_not_called()
        sums.write_text(f"{stage.checksum(exe).upper()}  setup.exe\n")
        stage.verify_installer(exe)
        run.assert_called_once_with("osslsigncode", "verify", "-in", exe)


if __name__ == "__main__":
    unittest.main()
