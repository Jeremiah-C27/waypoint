#!/usr/bin/env python3
"""Optional opt-in packaging, validation and staging for sibling waypoint-mcp and waypoint-broker."""

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
BUNDLE_ID = "waypoint-mcp-preview"
PREFIX = "Waypoint-MCP-Preview"
SEMVER_RE = re.compile(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}")
ARCHIVE_RE = re.compile(
    rf"{re.escape(PREFIX)}-({SEMVER_RE.pattern})-(linux-x64\.tar\.gz|windows-x64\.zip)"
)
SHA256_RE = re.compile(r"[0-9a-f]{64}")
THUMBPRINT_RE = re.compile(r"[0-9A-Fa-f]{40}")
MAX_ARCHIVE_BYTES = 256 * 1024 * 1024
MAX_MEMBER_BYTES = 128 * 1024 * 1024
MAX_TEXT_BYTES = 8 * 1024 * 1024
COMMON_FILES = (
    "LICENSE",
    "README.md",
    "SHA256SUMS",
    "Third-party notices.txt",
    "dependencies.json",
)
TEXT_FILES = ("LICENSE", "README.md", "Third-party notices.txt")
REPORT_KEYS = frozenset(
    ("bundle", "version", "system", "target", "binaries", "dependencies", "rustc", "inputs")
)


def is_native_windows():
    return os.name == "nt"


def validate_semver(value):
    if not isinstance(value, str) or not SEMVER_RE.fullmatch(value):
        raise ValueError("Expected a numeric major.minor.patch release version")
    return value


def validate_thumbprint(value):
    if not isinstance(value, str) or not THUMBPRINT_RE.fullmatch(value):
        raise ValueError("Expected a 40-digit hexadecimal certificate thumbprint")
    return value


def binary_names(system):
    if system == "linux":
        return ("waypoint-mcp", "waypoint-broker")
    if system == "windows":
        return ("waypoint-mcp.exe", "waypoint-broker.exe")
    raise ValueError(f"Unsupported MCP preview system: {system}")


def archive_name(version, system):
    validate_semver(version)
    if system == "linux":
        return f"{PREFIX}-{version}-linux-x64.tar.gz"
    if system == "windows":
        return f"{PREFIX}-{version}-windows-x64.zip"
    raise ValueError(f"Unsupported MCP preview system: {system}")


def bundle_dir_name(version):
    validate_semver(version)
    return f"{PREFIX}-{version}"


def parse_archive_name(name):
    match = ARCHIVE_RE.fullmatch(name)
    if not match:
        raise ValueError(
            f"Expected {PREFIX}-VERSION-linux-x64.tar.gz or {PREFIX}-VERSION-windows-x64.zip"
        )
    system = "linux" if match.group(2).startswith("linux-") else "windows"
    return match.group(1), system


def expected_members(system):
    return frozenset((*binary_names(system), *COMMON_FILES))


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def format_manifest(files_by_name):
    lines = []
    for name in sorted(files_by_name):
        if name == "SHA256SUMS":
            continue
        lines.append(f"{sha256_bytes(files_by_name[name])}  {name}\n")
    return "".join(lines).encode("ascii")


def validate_binary_bytes(data, system, name):
    if not data or len(data) > MAX_MEMBER_BYTES:
        raise ValueError(f"Invalid binary size for {name}")
    if system == "linux":
        if len(data) < 20 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
            raise ValueError(f"Expected 64-bit little-endian ELF binary for {name}")
        e_type, e_machine = struct.unpack_from("<HH", data, 16)
        if e_type not in (2, 3) or e_machine != 62:
            raise ValueError(f"Expected x86-64 ELF executable for {name}")
    elif system == "windows":
        if len(data) < 64 or data[:2] != b"MZ":
            raise ValueError(f"Expected Windows PE executable for {name}")
        pe_offset = struct.unpack_from("<I", data, 0x3C)[0]
        if (
            pe_offset < 64
            or pe_offset + 6 > len(data)
            or data[pe_offset : pe_offset + 4] != b"PE\x00\x00"
        ):
            raise ValueError(f"Invalid Windows PE header for {name}")
        machine = struct.unpack_from("<H", data, pe_offset + 4)[0]
        if machine != 0x8664:
            raise ValueError(f"Expected x64 Windows PE executable for {name}")
    else:
        raise ValueError(f"Unsupported MCP preview system: {system}")


def validate_target_for_system(target, system):
    if not isinstance(target, str):
        raise ValueError("Invalid target triple")
    if system == "linux" and target == "x86_64-unknown-linux-gnu":
        return target
    if system == "windows" and target.startswith("x86_64-pc-windows-"):
        return target
    raise ValueError(f"Incompatible target {target!r} for {system}")


def validate_dependencies_json(raw_bytes, files_by_name, version, system):
    if not raw_bytes or len(raw_bytes) > MAX_TEXT_BYTES:
        raise ValueError("Invalid dependencies.json size")
    try:
        report = json.loads(raw_bytes.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ValueError(f"Invalid dependencies.json: {exc}") from exc
    if not isinstance(report, dict) or set(report.keys()) != REPORT_KEYS:
        raise ValueError("Unexpected dependencies.json schema")
    if report["bundle"] != BUNDLE_ID:
        raise ValueError("Unexpected bundle identifier in dependencies.json")
    if report["version"] != version:
        raise ValueError("Version mismatch in dependencies.json")
    if report["system"] != system:
        raise ValueError("System mismatch in dependencies.json")
    validate_target_for_system(report["target"], system)
    if not isinstance(report["rustc"], str) or not report["rustc"].strip():
        raise ValueError("Missing rustc version in dependencies.json")

    expected_bins = binary_names(system)
    binaries = report["binaries"]
    if not isinstance(binaries, dict) or set(binaries.keys()) != set(expected_bins):
        raise ValueError("Sibling binary inventory mismatch in dependencies.json")
    digests = []
    for name in expected_bins:
        digest = binaries[name]
        if not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
            raise ValueError(f"Invalid digest for {name} in dependencies.json")
        if digest != sha256_bytes(files_by_name[name]):
            raise ValueError(f"Digest mismatch for {name} in dependencies.json")
        digests.append(digest)
    if digests[0] == digests[1]:
        raise ValueError("waypoint-mcp and waypoint-broker binaries must be distinct")

    inputs = report["inputs"]
    if not isinstance(inputs, dict) or "Cargo.lock" not in inputs:
        raise ValueError("Missing Cargo.lock digest in dependencies.json")
    for key, digest in inputs.items():
        if not isinstance(key, str) or not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
            raise ValueError("Invalid input digest in dependencies.json")
        lowered = key.lower()
        if "wintun" in lowered or "tools/waypoint-" in lowered or "astra-kms-" in lowered:
            raise ValueError(f"Disallowed input in MCP preview dependencies.json: {key}")

    dependencies = report["dependencies"]
    if not isinstance(dependencies, list):
        raise ValueError("Invalid dependencies list in dependencies.json")
    for entry in dependencies:
        if not isinstance(entry, dict) or set(entry.keys()) != {"dependency", "notice_sha256"}:
            raise ValueError("Invalid dependency entry in dependencies.json")
        dep = entry["dependency"]
        hashes = entry["notice_sha256"]
        if not isinstance(dep, str) or not dep.strip() or "astra-kms-" in dep.lower():
            raise ValueError("Disallowed or invalid dependency in dependencies.json")
        if not isinstance(hashes, list) or any(
            not isinstance(item, str) or not SHA256_RE.fullmatch(item) for item in hashes
        ):
            raise ValueError("Invalid notice digest in dependencies.json")
    return {name: binaries[name] for name in expected_bins}


def validate_checksum_file(archive):
    if archive.is_symlink() or not archive.is_file():
        raise ValueError(f"Missing or invalid preview archive: {archive}")
    size = archive.stat().st_size
    if size == 0 or size > MAX_ARCHIVE_BYTES:
        raise ValueError(f"Invalid preview archive size: {archive.name}")
    sum_path = Path(str(archive) + ".sha256")
    if sum_path.is_symlink() or not sum_path.is_file():
        raise ValueError(f"Missing preview archive checksum file: {sum_path.name}")
    if sum_path.stat().st_size == 0 or sum_path.stat().st_size > 4096:
        raise ValueError(f"Invalid preview archive checksum file: {sum_path.name}")
    try:
        lines = sum_path.read_bytes().decode("ascii").splitlines()
    except UnicodeDecodeError as exc:
        raise ValueError("Preview archive checksum file must be ASCII") from exc
    actual = sha256_file(archive)
    if len(lines) != 1 or lines[0] != f"{actual}  {archive.name}":
        raise ValueError(f"Preview archive checksum mismatch for {archive.name}")
    return actual


def validate_member_path(raw_name, prefix, allowed_names, seen_casefold):
    if "\\" in raw_name or any(ord(ch) < 32 or ord(ch) == 127 for ch in raw_name):
        raise ValueError(f"Invalid archive member path: {raw_name!r}")
    if raw_name.startswith("/") or raw_name.endswith("/"):
        raise ValueError(f"Invalid archive member path: {raw_name!r}")
    parts = raw_name.split("/")
    if len(parts) != 2 or any(part in ("", ".", "..") for part in parts) or parts[0] != prefix:
        raise ValueError(f"Unexpected archive member path: {raw_name!r}")
    folded = raw_name.casefold()
    if folded in seen_casefold:
        raise ValueError(f"Duplicate archive member: {raw_name}")
    seen_casefold.add(folded)
    filename = parts[1]
    if filename not in allowed_names:
        raise ValueError(f"Unexpected archive member: {raw_name}")
    return filename


def read_tar_gz(archive, prefix, system):
    allowed = expected_members(system)
    executables = set(binary_names(system))
    files = {}
    seen_casefold = set()
    seen_root = False
    total_bytes = 0
    try:
        with tarfile.open(archive, "r:gz") as bundle:
            for member in bundle:
                if member.issym() or member.islnk() or member.isdev() or member.isfifo():
                    raise ValueError(f"Unsupported archive entry type: {member.name}")
                if member.isdir():
                    mode = member.mode & 0o7777
                    if (mode & 0o7000) != 0 or (mode & 0o002) != 0:
                        raise ValueError(f"Unsafe permissions in archive for {member.name}")
                    if member.name not in (prefix, f"{prefix}/") or seen_root:
                        raise ValueError(f"Unexpected directory in archive: {member.name}")
                    seen_root = True
                    continue
                if not member.isreg():
                    raise ValueError(f"Unsupported archive entry type: {member.name}")
                filename = validate_member_path(member.name, prefix, allowed, seen_casefold)
                mode = member.mode & 0o7777
                if (mode & 0o7000) != 0 or (mode & 0o002) != 0:
                    raise ValueError(f"Unsafe permissions in archive for {member.name}")
                if filename in executables:
                    if (mode & 0o111) == 0:
                        raise ValueError(f"Missing execute permission for {member.name}")
                elif (mode & 0o111) != 0:
                    raise ValueError(f"Unexpected execute permission for {member.name}")
                limit = MAX_MEMBER_BYTES if filename in executables else MAX_TEXT_BYTES
                if member.size <= 0 or member.size > limit:
                    raise ValueError(f"Invalid member size for {member.name}")
                extracted = bundle.extractfile(member)
                if extracted is None:
                    raise ValueError(f"Unreadable archive member: {member.name}")
                with extracted:
                    data = extracted.read(limit + 1)
                if len(data) != member.size or len(data) > limit:
                    raise ValueError(f"Truncated or oversized member: {member.name}")
                total_bytes += len(data)
                if total_bytes > MAX_ARCHIVE_BYTES:
                    raise ValueError("Archive exceeds maximum extracted size")
                files[filename] = data
    except (tarfile.TarError, EOFError, OSError) as exc:
        raise ValueError(f"Invalid tar.gz archive: {exc}") from exc
    missing = allowed - set(files.keys())
    if missing:
        raise ValueError(f"Missing required archive members: {', '.join(sorted(missing))}")
    return files


def read_zip(archive, prefix, system):
    allowed = expected_members(system)
    executables = set(binary_names(system))
    files = {}
    seen_casefold = set()
    seen_root = False
    total_bytes = 0
    try:
        with zipfile.ZipFile(archive, "r") as bundle:
            for info in bundle.infolist():
                if info.flag_bits & 0x1:
                    raise ValueError(f"Encrypted archive member not allowed: {info.filename}")
                unix_mode = info.external_attr >> 16
                file_type = stat.S_IFMT(unix_mode)
                if file_type not in (0, stat.S_IFREG, stat.S_IFDIR):
                    raise ValueError(f"Unsupported archive entry type: {info.filename}")
                if info.is_dir():
                    if info.filename != f"{prefix}/" or seen_root:
                        raise ValueError(f"Unexpected directory in archive: {info.filename}")
                    seen_root = True
                    continue
                if file_type == stat.S_IFDIR:
                    raise ValueError(f"Unexpected directory entry: {info.filename}")
                filename = validate_member_path(info.filename, prefix, allowed, seen_casefold)
                limit = MAX_MEMBER_BYTES if filename in executables else MAX_TEXT_BYTES
                if info.file_size <= 0 or info.file_size > limit:
                    raise ValueError(f"Invalid member size for {info.filename}")
                with bundle.open(info, "r") as stream:
                    data = stream.read(limit + 1)
                if not data or len(data) > limit:
                    raise ValueError(f"Invalid extracted size for {info.filename}")
                total_bytes += len(data)
                if total_bytes > MAX_ARCHIVE_BYTES:
                    raise ValueError("Archive exceeds maximum extracted size")
                files[filename] = data
    except (zipfile.BadZipFile, zipfile.LargeZipFile, RuntimeError, EOFError, OSError) as exc:
        raise ValueError(f"Invalid ZIP archive: {exc}") from exc
    missing = allowed - set(files.keys())
    if missing:
        raise ValueError(f"Missing required archive members: {', '.join(sorted(missing))}")
    return files


def validate_bundle_contents(files, version, system):
    allowed = expected_members(system)
    if set(files.keys()) != allowed:
        missing = allowed - set(files.keys())
        extra = set(files.keys()) - allowed
        if missing:
            raise ValueError(f"Missing required archive members: {', '.join(sorted(missing))}")
        raise ValueError(f"Unexpected archive members: {', '.join(sorted(extra))}")
    for text_name in TEXT_FILES:
        raw = files[text_name]
        if not raw or len(raw) > MAX_TEXT_BYTES:
            raise ValueError(f"Invalid text file size: {text_name}")
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise ValueError(f"Non-UTF-8 text file: {text_name}") from exc
        if not text.strip():
            raise ValueError(f"Empty text file: {text_name}")
    mcp_name, broker_name = binary_names(system)
    validate_binary_bytes(files[mcp_name], system, mcp_name)
    validate_binary_bytes(files[broker_name], system, broker_name)
    if files[mcp_name] == files[broker_name]:
        raise ValueError("waypoint-mcp and waypoint-broker binaries must be distinct")
    if (b"waypoint-preview" not in files[mcp_name]
            or b"waypoint-broker" not in files[mcp_name]
            or version.encode("ascii") not in files[mcp_name]
            or b"Waypoint diagnostic preview" not in files[broker_name]):
        raise ValueError("Unexpected preview binary role or version")
    binary_digests = validate_dependencies_json(files["dependencies.json"], files, version, system)
    if files["SHA256SUMS"] != format_manifest(files):
        raise ValueError("Archive contents differ from SHA256SUMS")
    return binary_digests


def _signing_module():
    windows_dir = str(ROOT / "distribution" / "windows")
    if windows_dir not in sys.path:
        sys.path.insert(0, windows_dir)
    import signing

    return signing


def sign_windows_binary(path, certificate):
    if not is_native_windows():
        raise ValueError("Windows code signing requires native Windows")
    validate_thumbprint(certificate)
    _signing_module().sign(path, certificate)


def verify_windows_certificate(path, certificate):
    if not is_native_windows():
        raise ValueError("Windows certificate verification requires native Windows")
    validate_thumbprint(certificate)
    _signing_module().verify(path, certificate)


def verify_authenticode_ossl(path):
    try:
        subprocess.run(["osslsigncode", "verify", "-in", str(path)], check=True)
    except FileNotFoundError as exc:
        raise ValueError("Install osslsigncode to verify Authenticode signatures") from exc
    except subprocess.CalledProcessError as exc:
        raise ValueError(f"Authenticode signature verification failed for {Path(path).name}") from exc


def verify_windows_binary_paths(paths, *, certificate=None, require_signature=False, signature_verifier=None):
    for path in paths:
        if certificate is not None:
            verify_windows_certificate(path, certificate)
        elif require_signature:
            if signature_verifier is not None:
                signature_verifier(path)
            else:
                verify_authenticode_ossl(path)


def verify_archive(
    archive,
    *,
    expected_version=None,
    expected_system=None,
    certificate=None,
    require_signature=False,
    signature_verifier=None,
):
    archive = Path(archive)
    version, system = parse_archive_name(archive.name)
    if expected_version is not None and version != expected_version:
        raise ValueError(f"Expected MCP preview version {expected_version}, got {version}")
    if expected_system is not None and system != expected_system:
        raise ValueError(f"Expected MCP preview system {expected_system}, got {system}")
    if certificate is not None:
        if system != "windows":
            raise ValueError("Windows code signing certificate is only valid for windows bundles")
        validate_thumbprint(certificate)
    if require_signature and system != "windows":
        raise ValueError("Authenticode signature verification is only valid for windows bundles")
    archive_sha = validate_checksum_file(archive)
    prefix = bundle_dir_name(version)
    files = read_tar_gz(archive, prefix, system) if system == "linux" else read_zip(archive, prefix, system)
    binary_digests = validate_bundle_contents(files, version, system)
    if system == "windows" and (certificate is not None or require_signature):
        with tempfile.TemporaryDirectory() as tmp:
            temp_dir = Path(tmp)
            paths = []
            for name in binary_names("windows"):
                binary_path = temp_dir / name
                binary_path.write_bytes(files[name])
                paths.append(binary_path)
            verify_windows_binary_paths(
                paths,
                certificate=certificate,
                require_signature=require_signature,
                signature_verifier=signature_verifier,
            )
    return {
        "version": version,
        "system": system,
        "archive_sha256": archive_sha,
        "binaries": binary_digests,
        "files": files,
    }


def verify_staged_dir(
    directory,
    *,
    version,
    system,
    certificate=None,
    require_signature=False,
    signature_verifier=None,
):
    directory = Path(directory)
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError(f"Invalid staged directory: {directory}")
    allowed = expected_members(system)
    executables = set(binary_names(system))
    files = {}
    seen_casefold = set()
    for entry in sorted(directory.iterdir()):
        if entry.is_symlink() or not entry.is_file():
            raise ValueError(f"Unexpected entry in staged directory: {entry.name}")
        folded = entry.name.casefold()
        if folded in seen_casefold:
            raise ValueError(f"Duplicate staged file: {entry.name}")
        seen_casefold.add(folded)
        if entry.name not in allowed:
            raise ValueError(f"Unexpected staged file: {entry.name}")
        if os.name != "nt" and system == "linux":
            mode = entry.stat().st_mode & 0o7777
            if (mode & 0o7000) != 0 or (mode & 0o002) != 0:
                raise ValueError(f"Unsafe staged file permissions: {entry.name}")
            if entry.name in executables and (mode & 0o777) != 0o755:
                raise ValueError(f"Expected 0755 permissions for staged binary {entry.name}")
            if entry.name not in executables and (mode & 0o111) != 0:
                raise ValueError(f"Unexpected execute bit on staged file {entry.name}")
        limit = MAX_MEMBER_BYTES if entry.name in executables else MAX_TEXT_BYTES
        size = entry.stat().st_size
        if size <= 0 or size > limit:
            raise ValueError(f"Invalid staged file size: {entry.name}")
        files[entry.name] = entry.read_bytes()
    binary_digests = validate_bundle_contents(files, version, system)
    if system == "windows" and (certificate is not None or require_signature):
        verify_windows_binary_paths(
            [directory / name for name in binary_names("windows")],
            certificate=certificate,
            require_signature=require_signature,
            signature_verifier=signature_verifier,
        )
    return binary_digests


def stage_archive(
    archive,
    dest,
    *,
    expected_version=None,
    expected_system=None,
    certificate=None,
    require_signature=False,
    signature_verifier=None,
):
    dest = Path(dest)
    if dest.exists() or dest.is_symlink():
        raise ValueError("Use a fresh staging destination")
    if dest.parent.exists() and not dest.parent.is_dir():
        raise ValueError("Staging destination parent is not a directory")
    verified = verify_archive(
        archive,
        expected_version=expected_version,
        expected_system=expected_system,
        certificate=certificate,
        require_signature=require_signature,
        signature_verifier=signature_verifier,
    )
    system = verified["system"]
    version = verified["version"]
    executables = set(binary_names(system))
    dest.parent.mkdir(parents=True, exist_ok=True)
    # A directory renamed out of TemporaryDirectory keeps its owner-only ACL on Windows.
    staged = dest.parent / f".{BUNDLE_ID}-{secrets.token_hex(8)}"
    staged.mkdir(mode=0o755)
    try:
        for name in sorted(verified["files"]):
            target_path = staged / name
            target_path.write_bytes(verified["files"][name])
            if os.name != "nt":
                os.chmod(target_path, 0o755 if name in executables else 0o644)
        verify_staged_dir(
            staged,
            version=version,
            system=system,
            certificate=certificate,
            require_signature=require_signature,
            signature_verifier=signature_verifier,
        )
        staged.rename(dest)
    except BaseException:
        shutil.rmtree(staged, ignore_errors=True)
        raise
    mcp_name, broker_name = binary_names(system)
    return {
        "version": version,
        "system": system,
        "dest": dest.resolve(),
        "mcp": (dest / mcp_name).resolve(),
        "broker": (dest / broker_name).resolve(),
        "binaries": verified["binaries"],
        "archive_sha256": verified["archive_sha256"],
    }


def pack_bundle(folder, archive, system):
    executables = set(binary_names(system))
    if system == "windows":
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
            for path in sorted(folder.iterdir()):
                info = zipfile.ZipInfo(
                    f"{folder.name}/{path.name}", date_time=(1980, 1, 1, 0, 0, 0)
                )
                info.compress_type = zipfile.ZIP_DEFLATED
                info.create_system = 3
                info.external_attr = 0o100644 << 16
                bundle.writestr(info, path.read_bytes())
    elif system == "linux":
        def normalize(member):
            member.uid = member.gid = member.mtime = 0
            member.uname = member.gname = ""
            base = Path(member.name).name
            member.mode = 0o755 if member.isdir() or base in executables else 0o644
            return member

        with archive.open("wb") as raw, gzip.GzipFile(
            filename="", fileobj=raw, mode="wb", mtime=0
        ) as compressed:
            with tarfile.open(fileobj=compressed, mode="w|") as bundle:
                bundle.add(folder, arcname=folder.name, recursive=False, filter=normalize)
                for path in sorted(folder.iterdir()):
                    bundle.add(
                        path,
                        arcname=f"{folder.name}/{path.name}",
                        recursive=False,
                        filter=normalize,
                    )
    else:
        raise ValueError(f"Unsupported MCP preview system: {system}")


def _read_regular_file(path, label, max_bytes):
    path = Path(path)
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Missing or invalid {label}: {path}")
    size = path.stat().st_size
    if size == 0 or size > max_bytes:
        raise ValueError(f"Invalid size for {label}: {path}")
    return path.read_bytes()


def package_binaries(
    system,
    version,
    mcp_path,
    broker_path,
    out_dir,
    *,
    target=None,
    notices_text=None,
    dependencies_report=None,
    readme_path=None,
    license_path=None,
    certificate=None,
):
    validate_semver(version)
    mcp_name, broker_name = binary_names(system)
    if certificate is not None:
        if system != "windows" or not is_native_windows():
            raise ValueError("Windows code signing requires windows target on native Windows")
        validate_thumbprint(certificate)
    default_target = "x86_64-unknown-linux-gnu" if system == "linux" else "x86_64-pc-windows-gnu"
    resolved_target = validate_target_for_system(target or default_target, system)

    mcp_bytes = _read_regular_file(mcp_path, mcp_name, MAX_MEMBER_BYTES)
    broker_bytes = _read_regular_file(broker_path, broker_name, MAX_MEMBER_BYTES)
    validate_binary_bytes(mcp_bytes, system, mcp_name)
    validate_binary_bytes(broker_bytes, system, broker_name)
    if mcp_bytes == broker_bytes:
        raise ValueError("waypoint-mcp and waypoint-broker binaries must be distinct")

    readme_bytes = _read_regular_file(
        readme_path or (ROOT / "docs/diagnostic-preview/adapter.md"), "README.md", MAX_TEXT_BYTES
    )
    license_bytes = _read_regular_file(license_path or (ROOT / "LICENSE"), "LICENSE", MAX_TEXT_BYTES)
    if notices_text is None:
        notices_text = "Waypoint MCP Preview (synthetic preview only)\n"
    if not isinstance(notices_text, str) or not notices_text.strip():
        raise ValueError("Third-party notices must be non-empty")
    notices_bytes = notices_text.encode("utf-8")

    if dependencies_report is None:
        lock_path = ROOT / "Cargo.lock"
        lock_digest = sha256_file(lock_path) if lock_path.is_file() else sha256_bytes(b"")
        base_report = {
            "dependencies": [],
            "rustc": "prebuilt",
            "inputs": {"Cargo.lock": lock_digest},
        }
    else:
        if not isinstance(dependencies_report, dict):
            raise ValueError("dependencies_report must be a dict")
        base_report = dependencies_report

    out = Path(out_dir).resolve()
    out.mkdir(parents=True, exist_ok=True)
    archive = out / archive_name(version, system)
    checksum_file = Path(str(archive) + ".sha256")
    if archive.exists() or archive.is_symlink() or checksum_file.exists() or checksum_file.is_symlink():
        raise ValueError(f"Refusing to replace existing preview archive: {archive.name}")

    with tempfile.TemporaryDirectory(dir=out) as tmp:
        work = Path(tmp)
        folder = work / bundle_dir_name(version)
        folder.mkdir()
        staged_mcp = folder / mcp_name
        staged_broker = folder / broker_name
        staged_mcp.write_bytes(mcp_bytes)
        staged_broker.write_bytes(broker_bytes)
        if os.name != "nt" and system == "linux":
            os.chmod(staged_mcp, 0o755)
            os.chmod(staged_broker, 0o755)
        if certificate is not None:
            sign_windows_binary(staged_mcp, certificate)
            sign_windows_binary(staged_broker, certificate)
            mcp_bytes = staged_mcp.read_bytes()
            broker_bytes = staged_broker.read_bytes()
            validate_binary_bytes(mcp_bytes, system, mcp_name)
            validate_binary_bytes(broker_bytes, system, broker_name)
            if mcp_bytes == broker_bytes:
                raise ValueError("Signed waypoint-mcp and waypoint-broker binaries must be distinct")

        report = {
            "bundle": BUNDLE_ID,
            "version": version,
            "system": system,
            "target": resolved_target,
            "binaries": {
                mcp_name: sha256_bytes(mcp_bytes),
                broker_name: sha256_bytes(broker_bytes),
            },
            "dependencies": base_report.get("dependencies", []),
            "rustc": base_report.get("rustc", ""),
            "inputs": base_report.get("inputs", {}),
        }
        deps_bytes = (json.dumps(report, sort_keys=True, indent=2) + "\n").encode("utf-8")

        files = {
            mcp_name: mcp_bytes,
            broker_name: broker_bytes,
            "README.md": readme_bytes,
            "LICENSE": license_bytes,
            "Third-party notices.txt": notices_bytes,
            "dependencies.json": deps_bytes,
        }
        files["SHA256SUMS"] = format_manifest(files)
        validate_bundle_contents(files, version, system)

        for name, data in files.items():
            if name in (mcp_name, broker_name):
                continue
            target_path = folder / name
            target_path.write_bytes(data)
            if os.name != "nt":
                os.chmod(target_path, 0o644)

        packed = work / archive.name
        pack_bundle(folder, packed, system)
        packed_sha = sha256_file(packed)
        packed_sum = Path(str(packed) + ".sha256")
        packed_sum.write_bytes(f"{packed_sha}  {archive.name}\n".encode("ascii"))

        verified = verify_archive(
            packed,
            expected_version=version,
            expected_system=system,
            certificate=certificate,
        )
        packed.replace(archive)
        try:
            packed_sum.replace(checksum_file)
        except Exception:
            archive.unlink(missing_ok=True)
            raise

    return {
        "archive": archive,
        "checksum_file": checksum_file,
        "archive_sha256": verified["archive_sha256"],
        "binaries": verified["binaries"],
        "version": version,
        "system": system,
    }


def _output(*command, cwd):
    return subprocess.check_output(command, cwd=cwd, text=True, encoding="utf-8")


def _host_target(source_dir):
    return next(
        line[6:]
        for line in _output("rustc", "-vV", cwd=source_dir).splitlines()
        if line.startswith("host: ")
    )


def _workspace_version(source_dir):
    metadata = json.loads(
        _output("cargo", "metadata", "--format-version", "1", "--locked", "--no-deps", cwd=source_dir)
    )
    manifest_path = (source_dir / "Cargo.toml").resolve()
    return next(
        pkg["version"]
        for pkg in metadata["packages"]
        if Path(pkg["manifest_path"]).resolve() == manifest_path
    )


def collect_licenses(source_dir, target):
    data = json.loads(
        _output(
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--no-default-features",
            "--filter-platform",
            target,
            cwd=source_dir,
        )
    )
    notices = []
    inventory = []
    seen_texts = set()

    def add(name, paths):
        notices.append(name)
        hashes = []
        for path in sorted(paths):
            if not path.is_file():
                continue
            contents = path.read_text(encoding="utf-8", errors="replace").strip()
            if contents:
                hashes.append(sha256_bytes(contents.encode("utf-8")))
            if contents and contents not in seen_texts:
                notices.append(contents)
                seen_texts.add(contents)
        inventory.append({"dependency": name, "notice_sha256": sorted(set(hashes))})
        notices.append("")

    add("Inter and JetBrains Mono", (source_dir / "assets" / "fonts").glob("*.txt"))
    for package in sorted(data["packages"], key=lambda pkg: (pkg["name"], pkg["version"])):
        if "astra-kms-" in package["name"].lower():
            raise ValueError("Private vault crate present in MCP preview metadata")
        if package["source"] is None:
            continue
        directory = Path(package["manifest_path"]).parent
        label = f'{package["name"]} {package["version"]} ({package["license"] or "see license file"})'
        files = [
            entry
            for entry in directory.iterdir()
            if entry.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))
        ]
        add(label, files)

    report = {
        "dependencies": inventory,
        "rustc": _output("rustc", "--version", cwd=source_dir).strip(),
        "inputs": {"Cargo.lock": sha256_file(source_dir / "Cargo.lock")},
    }
    return "\n".join(notices), report


def build_from_source(system, out_dir, *, source_dir=ROOT, certificate=None):
    source_dir = Path(source_dir).resolve()
    for required in (
        "Cargo.toml",
        "Cargo.lock",
        "LICENSE",
        "docs/diagnostic-preview/adapter.md",
        "src/bin/waypoint-mcp/main.rs",
        "src/bin/waypoint-broker/main.rs",
    ):
        if not (source_dir / required).is_file():
            raise ValueError(f"Missing required source file: {required}")
    if certificate is not None:
        if system != "windows" or not is_native_windows():
            raise ValueError("Windows code signing requires windows target on native Windows")
        validate_thumbprint(certificate)

    native = _host_target(source_dir)
    target = "x86_64-pc-windows-gnu" if system == "windows" and "-windows-" not in native else native
    validate_target_for_system(target, system)

    tree = _output("cargo", "tree", "--locked", "--no-default-features", "-e", "normal", cwd=source_dir)
    if "astra-kms-" in tree:
        raise ValueError("Private vault crate present in dependency tree")

    release = validate_semver(_workspace_version(source_dir))
    cargo = [
        "cargo",
        "build",
        "--locked",
        "--no-default-features",
        "--release",
        "--bin",
        "waypoint-mcp",
        "--bin",
        "waypoint-broker",
        "--message-format=json-render-diagnostics",
    ]
    if target != native:
        cargo += ["--target", target]
    built = {}
    for line in _output(*cargo, cwd=source_dir).splitlines():
        msg = json.loads(line)
        target_info = msg.get("target")
        name = target_info.get("name") if isinstance(target_info, dict) else None
        if msg.get("reason") == "compiler-artifact" and msg.get("executable") and name in (
            "waypoint-mcp",
            "waypoint-broker",
        ):
            built[name] = Path(msg["executable"])
    if set(built.keys()) != {"waypoint-mcp", "waypoint-broker"}:
        raise ValueError("Cargo build did not produce both waypoint-mcp and waypoint-broker")

    notices_text, report = collect_licenses(source_dir, target)
    return package_binaries(
        system,
        release,
        built["waypoint-mcp"],
        built["waypoint-broker"],
        out_dir,
        target=target,
        notices_text=notices_text,
        dependencies_report=report,
        readme_path=source_dir / "docs/diagnostic-preview/adapter.md",
        license_path=source_dir / "LICENSE",
        certificate=certificate,
    )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    build_cmd = subparsers.add_parser("build", help="Compile and package opt-in sibling preview binaries")
    build_cmd.add_argument("system", choices=("linux", "windows"))
    build_cmd.add_argument("--out", type=Path, required=True)
    build_cmd.add_argument("--source", type=Path, default=ROOT)
    build_cmd.add_argument("--certificate", help="CurrentUser/My code signing certificate thumbprint (native Windows)")

    verify_cmd = subparsers.add_parser("verify", help="Verify an opt-in MCP preview archive and checksum")
    verify_cmd.add_argument("archive", type=Path)
    verify_cmd.add_argument("--version")
    verify_cmd.add_argument("--system", choices=("linux", "windows"))
    verify_cmd.add_argument("--certificate")
    verify_cmd.add_argument("--require-signature", action="store_true")

    stage_cmd = subparsers.add_parser("stage", help="Verify and stage sibling binaries into a fresh operator directory")
    stage_cmd.add_argument("archive", type=Path)
    stage_cmd.add_argument("dest", type=Path)
    stage_cmd.add_argument("--version")
    stage_cmd.add_argument("--system", choices=("linux", "windows"))
    stage_cmd.add_argument("--certificate")
    stage_cmd.add_argument("--require-signature", action="store_true")

    args = parser.parse_args(argv)
    try:
        if args.command == "build":
            result = build_from_source(
                args.system, args.out, source_dir=args.source, certificate=args.certificate
            )
            print(f"Built {result['archive']}\n{result['archive_sha256']}  {result['archive'].name}")
        elif args.command == "verify":
            result = verify_archive(
                args.archive,
                expected_version=args.version,
                expected_system=args.system,
                certificate=args.certificate,
                require_signature=args.require_signature,
            )
            print(f"Verified {args.archive.name} ({result['system']} {result['version']})")
        elif args.command == "stage":
            result = stage_archive(
                args.archive,
                args.dest,
                expected_version=args.version,
                expected_system=args.system,
                certificate=args.certificate,
                require_signature=args.require_signature,
            )
            print(f"Staged MCP preview ({result['system']} {result['version']}) to {result['dest']}")
            print(f"waypoint-mcp: {result['mcp']}")
            print(f"waypoint-broker: {result['broker']}")
    except ValueError as exc:
        raise SystemExit(str(exc)) from exc


if __name__ == "__main__":
    main()
