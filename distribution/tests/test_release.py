"""Release checks run without building the application or accessing production keys."""
from contextlib import redirect_stdout
import gzip
import hashlib
from importlib.util import spec_from_file_location, module_from_spec
import io
import json
import os
from pathlib import Path
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

DIST = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(DIST), str(DIST / "windows")]
import mcp_preview
import stage
import signing

spec = spec_from_file_location("desktop", DIST.parent / "scripts/build-desktop.py")
desktop = module_from_spec(spec)
spec.loader.exec_module(desktop)


def fake_elf64_x86_64(tag):
    return b"\x7fELF\x02\x01\x01" + (b"\x00" * 9) + struct.pack("<HH", 3, 62) + tag


def fake_pe64_x86_64(tag):
    return b"MZ" + (b"\x00" * 58) + struct.pack("<I", 64) + b"PE\x00\x00" + struct.pack("<H", 0x8664) + tag


def write_synthetic_tar_gz(archive, entries):
    with archive.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w|") as bundle:
            for item in entries:
                info = tarfile.TarInfo(item["name"])
                info.uid = info.gid = info.mtime = 0
                info.uname = info.gname = ""
                info.mode = item.get("mode", 0o644)
                info.type = item.get("type", tarfile.REGTYPE)
                if info.type in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                    info.linkname = item.get("linkname", "target")
                    bundle.addfile(info)
                elif info.type == tarfile.DIRTYPE:
                    bundle.addfile(info)
                else:
                    data = item["data"]
                    info.size = len(data)
                    bundle.addfile(info, io.BytesIO(data))
    digest = mcp_preview.sha256_file(archive)
    Path(str(archive) + ".sha256").write_bytes(f"{digest}  {archive.name}\n".encode("ascii"))


def write_synthetic_zip(archive, entries):
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
        for item in entries:
            info = zipfile.ZipInfo(item["name"], date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3
            info.external_attr = item.get("external_attr", 0o100644 << 16)
            bundle.writestr(info, item.get("data", b""))
    digest = mcp_preview.sha256_file(archive)
    Path(str(archive) + ".sha256").write_bytes(f"{digest}  {archive.name}\n".encode("ascii"))


def package_synthetic_preview(work_root, system, out_dir, version="1.2.3", *, certificate=None):
    inputs = work_root / f"inputs-{system}-{version}-{len(list(work_root.iterdir()))}"
    inputs.mkdir(parents=True)
    mcp_name, broker_name = mcp_preview.binary_names(system)
    make_bin = fake_elf64_x86_64 if system == "linux" else fake_pe64_x86_64
    mcp = inputs / mcp_name
    broker = inputs / broker_name
    mcp.write_bytes(make_bin(f"waypoint-preview waypoint-broker {version}".encode("ascii")))
    broker.write_bytes(make_bin(b"Waypoint diagnostic preview"))
    readme = inputs / "README.md"
    readme.write_bytes(b"# Synthetic MCP Preview\n")
    license_file = inputs / "LICENSE"
    license_file.write_bytes(b"MIT License\n")
    report = {
        "dependencies": [{"dependency": "serde 1.0.0 (MIT)", "notice_sha256": ["a" * 64]}],
        "rustc": "rustc 1.85.0",
        "inputs": {"Cargo.lock": "b" * 64},
    }
    return mcp_preview.package_binaries(
        system,
        version,
        mcp,
        broker,
        out_dir,
        notices_text="Synthetic third-party notices\n",
        dependencies_report=report,
        readme_path=readme,
        license_path=license_file,
        certificate=certificate,
    )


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


class McpPreviewPackagingChecks(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def _valid_files(self, system, version="1.2.3"):
        with tempfile.TemporaryDirectory(dir=self.root) as folder:
            result = package_synthetic_preview(self.root, system, Path(folder), version)
            return mcp_preview.verify_archive(result["archive"])["files"]

    def test_preview_archive_names_require_a_complete_release_version(self):
        for system in ("linux", "windows"):
            for version in ("0.3.33", "1.2.3", "20.10.0"):
                name = mcp_preview.archive_name(version, system)
                self.assertEqual(mcp_preview.parse_archive_name(name), (version, system))
            for invalid in ("1.22", "1.2", "1.02.3", "1.2.3.4", "1.2.3-beta"):
                name = mcp_preview.archive_name("1.2.3", system).replace("1.2.3", invalid)
                with self.subTest(name=name), self.assertRaises(ValueError):
                    mcp_preview.parse_archive_name(name)

    def _repack(self, system, files, archive_path, version="1.2.3", *, recompute_sums=True, extra_entries=()):
        prefix = mcp_preview.bundle_dir_name(version)
        data_map = dict(files)
        if recompute_sums and "SHA256SUMS" in data_map:
            data_map["SHA256SUMS"] = mcp_preview.format_manifest(data_map)
        executables = set(mcp_preview.binary_names(system))
        if system == "linux":
            entries = [{"name": prefix, "type": tarfile.DIRTYPE, "mode": 0o755}]
            for name in sorted(data_map):
                entries.append(
                    {
                        "name": f"{prefix}/{name}",
                        "data": data_map[name],
                        "mode": 0o755 if name in executables else 0o644,
                    }
                )
            entries.extend(extra_entries)
            write_synthetic_tar_gz(archive_path, entries)
        else:
            entries = [
                {"name": f"{prefix}/{name}", "data": data_map[name]} for name in sorted(data_map)
            ]
            entries.extend(extra_entries)
            write_synthetic_zip(archive_path, entries)

    def test_package_verify_and_stage_linux_and_windows(self):
        for system in ("linux", "windows"):
            first = package_synthetic_preview(self.root, system, self.root / f"out-a-{system}")
            second = package_synthetic_preview(self.root, system, self.root / f"out-b-{system}")
            self.assertEqual(first["archive"].read_bytes(), second["archive"].read_bytes())
            self.assertEqual(first["checksum_file"].read_bytes(), second["checksum_file"].read_bytes())

            verified = mcp_preview.verify_archive(
                first["archive"], expected_version="1.2.3", expected_system=system
            )
            self.assertEqual(set(verified["binaries"]), set(mcp_preview.binary_names(system)))

            dest = self.root / f"staged-{system}"
            staged = mcp_preview.stage_archive(
                first["archive"], dest, expected_version="1.2.3", expected_system=system
            )
            self.assertEqual(staged["mcp"].parent, dest.resolve())
            self.assertEqual(staged["broker"].parent, dest.resolve())
            self.assertTrue(staged["mcp"].is_file())
            self.assertTrue(staged["broker"].is_file())
            self.assertNotEqual(staged["mcp"].read_bytes(), staged["broker"].read_bytes())
            if os.name != "nt" and system == "linux":
                self.assertEqual(staged["mcp"].stat().st_mode & 0o777, 0o755)
                self.assertEqual(staged["broker"].stat().st_mode & 0o777, 0o755)
                self.assertEqual((dest / "README.md").stat().st_mode & 0o111, 0)

            with self.assertRaisesRegex(ValueError, "fresh staging destination"):
                mcp_preview.stage_archive(first["archive"], dest)
            with self.assertRaisesRegex(ValueError, "Refusing to replace"):
                package_synthetic_preview(self.root, system, self.root / f"out-a-{system}")

    def test_fail_closed_on_missing_or_mismatched_archive_checksum(self):
        for system in ("linux", "windows"):
            built = package_synthetic_preview(self.root, system, self.root / f"sum-{system}")
            archive = built["archive"]
            sum_file = built["checksum_file"]
            original_sum = sum_file.read_bytes()
            dest = self.root / f"dest-sum-{system}"

            sum_file.write_bytes(b"0" * 64 + f"  {archive.name}\n".encode("ascii"))
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                mcp_preview.stage_archive(archive, dest)
            self.assertFalse(dest.exists())

            sum_file.write_bytes(f"{built['archive_sha256']}  other.bin\n".encode("ascii"))
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                mcp_preview.verify_archive(archive)

            sum_file.unlink()
            with self.assertRaisesRegex(ValueError, "Missing preview archive checksum"):
                mcp_preview.stage_archive(archive, dest)
            self.assertFalse(dest.exists())

            sum_file.write_bytes(original_sum)
            archive.write_bytes(archive.read_bytes() + b"\x00")
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                mcp_preview.verify_archive(archive)

    def test_fail_closed_on_missing_swapped_or_wrong_format_siblings(self):
        readme = self.root / "README.md"
        readme.write_bytes(b"Preview readme\n")
        lic = self.root / "LICENSE"
        lic.write_bytes(b"MIT\n")

        dup_a = self.root / "dup-a"
        dup_b = self.root / "dup-b"
        dup_a.write_bytes(fake_elf64_x86_64(b"same"))
        dup_b.write_bytes(fake_elf64_x86_64(b"same"))
        with self.assertRaisesRegex(ValueError, "distinct"):
            mcp_preview.package_binaries(
                "linux", "1.2.3", dup_a, dup_b, self.root / "dup-out", readme_path=readme, license_path=lic
            )

        bad_linux = [
            fake_pe64_x86_64(b"windows-pe"),
            b"\x7fELF\x02\x01\x01" + (b"\x00" * 9) + struct.pack("<HH", 3, 183) + b"arm64",
            b"#!/bin/sh\nexit 0\n",
        ]
        good_linux = self.root / "good-linux-broker"
        good_linux.write_bytes(fake_elf64_x86_64(b"broker"))
        for idx, bad_bytes in enumerate(bad_linux):
            bad_file = self.root / f"bad-linux-{idx}"
            bad_file.write_bytes(bad_bytes)
            with self.assertRaisesRegex(ValueError, "ELF"):
                mcp_preview.package_binaries(
                    "linux",
                    "1.2.3",
                    bad_file,
                    good_linux,
                    self.root / f"bad-linux-out-{idx}",
                    readme_path=readme,
                    license_path=lic,
                )

        bad_windows = [
            fake_elf64_x86_64(b"linux-elf"),
            b"MZ" + (b"\x00" * 58) + struct.pack("<I", 64) + b"PE\x00\x00" + struct.pack("<H", 0x014C) + b"x86",
            b"MZtruncated",
        ]
        good_win = self.root / "good-win-broker.exe"
        good_win.write_bytes(fake_pe64_x86_64(b"broker"))
        for idx, bad_bytes in enumerate(bad_windows):
            bad_file = self.root / f"bad-win-{idx}.exe"
            bad_file.write_bytes(bad_bytes)
            with self.assertRaisesRegex(ValueError, "Windows PE"):
                mcp_preview.package_binaries(
                    "windows",
                    "1.2.3",
                    bad_file,
                    good_win,
                    self.root / f"bad-win-out-{idx}",
                    readme_path=readme,
                    license_path=lic,
                )

        for system in ("linux", "windows"):
            files = self._valid_files(system)
            mcp_name, broker_name = mcp_preview.binary_names(system)
            swapped = dict(files)
            swapped[mcp_name], swapped[broker_name] = files[broker_name], files[mcp_name]
            with self.assertRaisesRegex(ValueError, "binary role"):
                mcp_preview.validate_bundle_contents(swapped, "1.2.3", system)
            del files[broker_name]
            bad_archive = self.root / f"missing-broker-{system}" / mcp_preview.archive_name("1.2.3", system)
            bad_archive.parent.mkdir()
            self._repack(system, files, bad_archive, recompute_sums=False)
            dest = self.root / f"dest-missing-{system}"
            with self.assertRaisesRegex(ValueError, "Missing required archive members"):
                mcp_preview.stage_archive(bad_archive, dest)
            self.assertFalse(dest.exists())

        linux_files = self._valid_files("linux")
        prefix = mcp_preview.bundle_dir_name("1.2.3")
        for label, override_name, bad_mode, pattern in [
            ("nonexec-bin", "waypoint-broker", 0o644, "Missing execute permission"),
            ("setuid-bin", "waypoint-mcp", 0o4755, "Unsafe permissions"),
            ("exec-text", "README.md", 0o755, "Unexpected execute permission"),
        ]:
            archive = self.root / f"perm-{label}" / mcp_preview.archive_name("1.2.3", "linux")
            archive.parent.mkdir()
            entries = [{"name": prefix, "type": tarfile.DIRTYPE, "mode": 0o755}]
            for name in sorted(linux_files):
                mode = 0o755 if name in mcp_preview.binary_names("linux") else 0o644
                if name == override_name:
                    mode = bad_mode
                entries.append({"name": f"{prefix}/{name}", "data": linux_files[name], "mode": mode})
            write_synthetic_tar_gz(archive, entries)
            with self.assertRaisesRegex(ValueError, pattern):
                mcp_preview.verify_archive(archive)

    def test_fail_closed_on_traversal_symlinks_dups_extra_and_tampered_manifests(self):
        prefix = mcp_preview.bundle_dir_name("1.2.3")
        for system in ("linux", "windows"):
            base_files = self._valid_files(system)
            aname = mcp_preview.archive_name("1.2.3", system)

            extra_archive = self.root / f"extra-{system}" / aname
            extra_archive.parent.mkdir()
            self._repack(
                system,
                base_files,
                extra_archive,
                extra_entries=({"name": f"{prefix}/unexpected.txt", "data": b"x"},),
            )
            with self.assertRaisesRegex(ValueError, "Unexpected archive member"):
                mcp_preview.stage_archive(extra_archive, self.root / f"dest-extra-{system}")
            self.assertFalse((self.root / f"dest-extra-{system}").exists())

            trav_archive = self.root / f"trav-{system}" / aname
            trav_archive.parent.mkdir()
            self._repack(
                system,
                base_files,
                trav_archive,
                extra_entries=({"name": f"{prefix}/../escape.txt", "data": b"x"},),
            )
            with self.assertRaisesRegex(ValueError, "Unexpected archive member path"):
                mcp_preview.verify_archive(trav_archive)

            sym_archive = self.root / f"sym-{system}" / aname
            sym_archive.parent.mkdir()
            sym_entry = (
                {"name": f"{prefix}/link", "type": tarfile.SYMTYPE, "linkname": "/etc/passwd"}
                if system == "linux"
                else {"name": f"{prefix}/link", "data": b"target", "external_attr": (stat.S_IFLNK | 0o777) << 16}
            )
            self._repack(system, base_files, sym_archive, extra_entries=(sym_entry,))
            with self.assertRaisesRegex(ValueError, "Unsupported archive entry type"):
                mcp_preview.verify_archive(sym_archive)

            tampered_sums = dict(base_files)
            tampered_sums["SHA256SUMS"] = tampered_sums["SHA256SUMS"].replace(b"README.md", b"TAMPER.md")
            sums_archive = self.root / f"badsums-{system}" / aname
            sums_archive.parent.mkdir()
            self._repack(system, tampered_sums, sums_archive, recompute_sums=False)
            with self.assertRaisesRegex(ValueError, "SHA256SUMS"):
                mcp_preview.verify_archive(sums_archive)

            for tag, mutate, pattern in [
                (
                    "vault-dep",
                    lambda r: r["dependencies"].append({"dependency": "astra-kms-core 0.1.0 (MIT)", "notice_sha256": []}),
                    "Disallowed",
                ),
                (
                    "wintun-input",
                    lambda r: r["inputs"].__setitem__(desktop.WINTUN_URL, "c" * 64),
                    "Disallowed",
                ),
                ("version-mismatch", lambda r: r.__setitem__("version", "9.9.9"), "Version mismatch"),
                (
                    "binary-hash-mismatch",
                    lambda r: r["binaries"].__setitem__(mcp_preview.binary_names(system)[0], "0" * 64),
                    "Digest mismatch",
                ),
            ]:
                mutated = dict(base_files)
                report = json.loads(mutated["dependencies.json"].decode("utf-8"))
                mutate(report)
                mutated["dependencies.json"] = (json.dumps(report, sort_keys=True, indent=2) + "\n").encode("utf-8")
                bad_dep_archive = self.root / f"baddep-{system}-{tag}" / aname
                bad_dep_archive.parent.mkdir()
                self._repack(system, mutated, bad_dep_archive, recompute_sums=True)
                with self.assertRaisesRegex(ValueError, pattern):
                    mcp_preview.verify_archive(bad_dep_archive)

        win_files = self._valid_files("windows")
        dup_zip = self.root / "dup-zip" / mcp_preview.archive_name("1.2.3", "windows")
        dup_zip.parent.mkdir()
        self._repack(
            "windows",
            win_files,
            dup_zip,
            extra_entries=({"name": f"{prefix}/WAYPOINT-BROKER.EXE", "data": win_files["waypoint-broker.exe"]},),
        )
        with self.assertRaisesRegex(ValueError, "Duplicate archive member"):
            mcp_preview.verify_archive(dup_zip)

    def test_windows_signing_signs_both_siblings_before_manifest_and_verifies(self):
        cert = "A" * 40
        signed = []
        verified = []

        def fake_sign(path, thumbprint):
            self.assertEqual(thumbprint, cert)
            signed.append(path.name)
            path.write_bytes(path.read_bytes() + b"SIGNED-AUTH")

        def fake_verify(path, thumbprint):
            self.assertEqual(thumbprint, cert)
            self.assertTrue(path.read_bytes().endswith(b"SIGNED-AUTH"))
            verified.append(path.name)

        with (
            patch.object(mcp_preview, "is_native_windows", return_value=True),
            patch.object(mcp_preview, "sign_windows_binary", side_effect=fake_sign),
            patch.object(mcp_preview, "verify_windows_certificate", side_effect=fake_verify),
        ):
            built = package_synthetic_preview(
                self.root, "windows", self.root / "signed-win", certificate=cert
            )
            self.assertEqual(signed, ["waypoint-mcp.exe", "waypoint-broker.exe"])
            self.assertEqual(verified, ["waypoint-mcp.exe", "waypoint-broker.exe"])

            verified.clear()
            dest = self.root / "staged-signed-win"
            staged = mcp_preview.stage_archive(built["archive"], dest, certificate=cert)
            self.assertEqual(
                verified,
                ["waypoint-mcp.exe", "waypoint-broker.exe", "waypoint-mcp.exe", "waypoint-broker.exe"],
            )
            self.assertTrue(staged["mcp"].read_bytes().endswith(b"SIGNED-AUTH"))
            self.assertTrue(staged["broker"].read_bytes().endswith(b"SIGNED-AUTH"))

        linux_built = package_synthetic_preview(self.root, "linux", self.root / "linux-cert-check")
        with self.assertRaisesRegex(ValueError, "only valid for windows"):
            mcp_preview.verify_archive(linux_built["archive"], certificate=cert)
        with self.assertRaisesRegex(ValueError, "only valid for windows"):
            mcp_preview.verify_archive(linux_built["archive"], require_signature=True)

    def test_authenticode_tool_failures_are_reported_as_validation_errors(self):
        built = package_synthetic_preview(self.root, "windows", self.root / "ossl-win")
        dest = self.root / "ossl-staged"
        for failure, pattern in [
            (FileNotFoundError("osslsigncode"), "Install osslsigncode"),
            (subprocess.CalledProcessError(1, "osslsigncode"), "failed for waypoint-mcp.exe"),
        ]:
            with patch("subprocess.run", side_effect=failure):
                with self.assertRaisesRegex(ValueError, pattern):
                    mcp_preview.stage_archive(built["archive"], dest, require_signature=True)
            self.assertFalse(dest.exists())

    def test_staging_uses_a_direct_sibling_and_removes_it_on_failure(self):
        built = package_synthetic_preview(self.root, "windows", self.root / "sibling-win")
        parent = self.root / "operator"
        dest = parent / "preview"

        def reject_staged_copy(path):
            if path.parent.parent == parent:
                raise ValueError("rejected staged copy")

        with self.assertRaisesRegex(ValueError, "rejected staged copy"):
            mcp_preview.stage_archive(
                built["archive"], dest, require_signature=True, signature_verifier=reject_staged_copy
            )
        self.assertEqual(list(parent.iterdir()), [])
        mcp_preview.stage_archive(built["archive"], dest)
        self.assertEqual(list(parent.iterdir()), [dest])

    def test_cli_verify_and_stage_never_launch_subprocesses(self):
        for system in ("linux", "windows"):
            built = package_synthetic_preview(self.root, system, self.root / f"cli-{system}")
            dest = self.root / f"cli-staged-{system}"
            with (
                patch("subprocess.run", side_effect=AssertionError("unexpected subprocess.run")),
                patch("subprocess.Popen", side_effect=AssertionError("unexpected subprocess.Popen")),
                patch("subprocess.check_output", side_effect=AssertionError("unexpected check_output")),
            ):
                verify_out = io.StringIO()
                with redirect_stdout(verify_out):
                    mcp_preview.main(["verify", str(built["archive"])])
                self.assertIn("Verified", verify_out.getvalue())

                stage_out = io.StringIO()
                with redirect_stdout(stage_out):
                    mcp_preview.main(["stage", str(built["archive"]), str(dest)])
                self.assertIn("waypoint-mcp:", stage_out.getvalue())
                self.assertIn("waypoint-broker:", stage_out.getvalue())
            mcp_name, broker_name = mcp_preview.binary_names(system)
            self.assertTrue((dest / mcp_name).is_file())
            self.assertTrue((dest / broker_name).is_file())


if __name__ == "__main__":
    unittest.main()
