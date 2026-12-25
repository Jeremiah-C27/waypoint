import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import build


class WindowsPackaging(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.archive = self.root / "Waypoint-1.2.3-windows-x64.zip"
        self.notes = self.root / "notes"
        self.notes.write_text("New UI — details", encoding="utf-8")
        self.out = self.root / "out"

    def fixture(self, mismatch=None):
        with zipfile.ZipFile(self.archive, "w") as bundle:
            app = b"MZWaypoint 1.2.3"
            for name in (*build.HELPERS, *build.RESOURCES):
                data = b"MZ" + name.encode()
                if name != mismatch:
                    app += hashlib.sha256(data).hexdigest().encode()
                bundle.writestr("Waypoint-1.2.3/" + name, data)
            bundle.writestr("Waypoint-1.2.3/Waypoint-1.2.3.exe", app)

    def test_helper_lifecycle(self):
        self.assertIn("waypoint-health.exe", build.HELPERS)
        script = Path(build.__file__).with_name("waypoint.nsi").read_text()
        for helper in build.HELPERS:
            self.assertIn(f'CheckClosed "{helper}"', script)
            self.assertIn(f'Delete "$INSTDIR\\{helper}"', script)

    def test_default_windows_setup_never_bundles_or_auto_installs_mcp_preview(self):
        self.fixture()
        with zipfile.ZipFile(self.archive, "a") as bundle:
            bundle.writestr("Waypoint-1.2.3/waypoint-mcp.exe", b"MZmcp")
            bundle.writestr("Waypoint-1.2.3/waypoint-broker.exe", b"MZbroker")
        payload = self.root / "payload-default"
        build.extract(self.archive, payload, "1.2.3")
        self.assertFalse((payload / "waypoint-mcp.exe").exists())
        self.assertFalse((payload / "waypoint-broker.exe").exists())
        script = Path(build.__file__).with_name("waypoint.nsi").read_text(encoding="utf-8")
        self.assertNotIn("waypoint-mcp", script)
        self.assertNotIn("waypoint-broker", script)
        self.assertNotIn("waypoint-mcp.exe", build.HELPERS)
        self.assertNotIn("waypoint-broker.exe", build.HELPERS)

    def test_duplicate_payload_rejected(self):
        self.fixture()
        with zipfile.ZipFile(self.archive, "a") as bundle:
            bundle.writestr("Waypoint-1.2.3/WAYPOINT-HEALTH.EXE", b"MZ")
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            build.extract(self.archive, self.root / "dup", "1.2.3")

    def test_mismatched_helper(self):
        for name in build.HELPERS:
            self.fixture(mismatch=name)
            with self.assertRaisesRegex(ValueError, "different " + name):
                build.extract(self.archive, self.root / ("payload-" + name), "1.2.3")

    @patch("build.sign")
    @patch("build.verify")
    @patch("build.subprocess.run")
    def test_signed_setup_never_rewrites_pinned_helpers(self, run, verify, sign):
        self.fixture()
        cert = "A" * 40

        def compile_setup(cmd, **kwargs):
            if cmd[0] == "makensis":
                (kwargs["cwd"] / "waypoint-package.exe").write_bytes(b"MZ")

        run.side_effect = compile_setup
        with patch.object(sys, "argv", ["build.py", str(self.archive), str(self.notes), str(self.out),
                                        "--certificate", cert, "--license", "MIT",
                                        "--base-url", "https://example.org"]):
            build.main()
        self.assertEqual([c.args[0].name for c in verify.call_args_list],
                         ["Waypoint.exe", *build.HELPERS])
        self.assertEqual([c.args[0].name for c in sign.call_args_list], ["waypoint-package.exe"])

    @unittest.skipUnless(shutil.which("makensis"), "NSIS required")
    def test_unsigned_has_no_manifest(self):
        self.fixture()
        subprocess.run([sys.executable, build.__file__, self.archive, self.notes, self.out], check=True)
        installer, = self.out.glob("*.exe")
        self.assertEqual(hashlib.sha256(installer.read_bytes()).hexdigest().upper(),
                         next(self.out.glob("*.sha256")).read_text().split()[0])
        self.assertFalse((self.out / "winget").exists())

    @patch("build.subprocess.run")
    def test_manifest(self, run):
        url = "https://example.org/windows/Waypoint-1.2.3-x64-setup.exe"
        build.manifests(self.out, "1.2.3", url, "A"*64, 'Notes: "ok"\nNew', "MIT")
        directory = self.out / "winget/manifests/a/AstraRMM/Waypoint/1.2.3"
        run.assert_called_once_with(["winget", "validate", "--manifest", directory], check=True)
        self.assertEqual(len(list(directory.glob("*.yaml"))), 3)
        installer = next(directory.glob("*.installer.yaml")).read_text()
        self.assertIn(url, installer)
        self.assertIn("A"*64, installer)


if __name__ == "__main__":
    unittest.main()
