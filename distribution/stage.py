#!/usr/bin/env python3
"""Assemble a local web root. No network requests, uploads or secret-key exports."""

import argparse
import hashlib
import html
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def semver(value):
    if not re.fullmatch(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}", value):
        raise ValueError("Expected a numeric major.minor.patch release")
    return tuple(map(int, value.split(".")))


def run(*args):
    subprocess.run(args, check=True)


def checksum(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def manifest(site):
    lines = []
    for path in sorted(site.rglob("*")):
        if path.is_symlink():
            raise ValueError("Unexpected link in staging tree")
        name = path.relative_to(site).as_posix()
        if path.is_file() and name not in {"SHA256SUMS", "SHA256SUMS.asc"}:
            if any(c in name for c in "\r\n\\"):
                raise ValueError("Unexpected filename in staging tree")
            lines.append(f"{checksum(path)}  {name}\n")
    return "".join(lines)


def verify_signature(path, key):
    status = subprocess.check_output(["gpg", "--batch", "--status-fd=1", "--verify",
                                      f"{path}.asc", path], text=True)
    valid = [line.split() for line in status.splitlines() if line.startswith("[GNUPG:] VALIDSIG ")]
    # GnuPG reports the actual signing key first and the primary key last for subkeys.
    if len(valid) != 1 or key not in (valid[0][2], valid[0][-1]):
        raise ValueError("Unexpected release signing key")


def verify_site(site, key):
    sums = site / "SHA256SUMS"
    verify_signature(sums, key)
    if sums.read_bytes() != manifest(site).encode():
        raise ValueError("Staged files differ from the signed manifest")


def verify_installer(path, *, require_signature=True):
    expected = f"{checksum(path).upper()}  {path.name}"
    if Path(str(path) + ".sha256").read_text(encoding="ascii").strip() != expected:
        raise ValueError("Windows installer checksum mismatch")
    if require_signature:
        run("osslsigncode", "verify", "-in", path)


def assemble(build, site, key, previous):
    version = (build / "version").read_text().strip()
    current = semver(version)
    notes = (build / "notes.txt").read_text().strip()
    base = (build / "base-url").read_text().strip()
    if base and not re.fullmatch(r"https://[A-Za-z0-9.-]+(?::[0-9]+)?(?:/[A-Za-z0-9._~-]+)*", base):
        raise ValueError("Use an HTTPS origin and optional path without a trailing slash")
    if not notes or len(notes) > 10000:
        raise ValueError("Expected 1–10000 characters of release notes")
    if not re.fullmatch("[0-9A-F]{40}", key):
        raise ValueError("Expected the primary signing fingerprint")
    if base and (build / "fingerprint").read_text().strip().upper() != key:
        raise ValueError("Release signing key differs from the desktop publisher pin")
    deb = f"astra-waypoint_{version}-1_amd64.deb"
    rpm = f"astra-waypoint-{version}-1.x86_64.rpm"
    with tempfile.TemporaryDirectory(dir=site.parent) as tmp:
        packages = Path(tmp)
        if previous:
            verify_site(previous, key)
            prior = json.loads((previous / "latest.json").read_text())
            if semver(prior["version"]) >= current:
                raise ValueError("Increase the version before replacing an existing release")
            for path in [*previous.glob("apt/*.deb"), *previous.glob("rpm/*.rpm")]:
                shutil.copy2(path, packages)
            for folder in ["windows", "changes"]:
                if (previous / folder).exists():
                    shutil.copytree(previous / folder, site / folder)
        for name in [deb, rpm]:
            if (packages / name).exists():
                raise ValueError(f"Cannot replace published {name}")
            shutil.copy2(build / name, packages)
        run(HERE / "repository/build.sh", packages, site, key)

    if previous and (site / "waypoint.asc").read_bytes() != (previous / "waypoint.asc").read_bytes():
        raise ValueError("Signing key changed. Plan a key rollover first.")
    downloads = [(f"apt/{deb}", "Ubuntu / Debian · DEB"), (f"rpm/{rpm}", "Fedora · RPM")]
    setup = f"Waypoint-{version}-x64-setup.exe"
    if (build / "windows" / setup).is_file():
        (site / "windows").mkdir(exist_ok=True)
        source = build / "windows" / setup
        staged = site / "windows" / setup
        shutil.copy2(source, staged)
        shutil.copy2(str(source) + ".sha256", str(staged) + ".sha256")
        verify_installer(staged, require_signature=bool(base))
        downloads.append((f"windows/{setup}", "Windows · Setup"))
    elif base:
        raise ValueError(f"Missing Windows installer: {build / 'windows' / setup}")
    (site / "changes").mkdir(exist_ok=True)
    (site / "changes" / f"{version}.txt").write_text(notes + "\n")
    feed = json.dumps(dict(version=version, notes=notes), ensure_ascii=False) + "\n"
    if len(feed.encode()) > 65536:
        raise ValueError("Release feed exceeds client size limit")
    (site / "latest.json").write_text(feed)
    bootstrap = (HERE / "install.sh").read_text()
    (site / "install.sh").write_text(bootstrap.replace("@BASE_URL@", base or "https://waypoint.invalid")
                                    .replace("@FINGERPRINT@", key))
    links = "".join(f'<a class="button" href="{path}">{label}</a>' for path, label in downloads)
    intro = (f'<p>Install on Linux with package manager updates</p><pre>curl -fsSL --proto '
             f"'=https' {base}/install.sh | sh</pre>" if base else
             '<p class="warning">Local test build · No update server configured. Windows Setup is unsigned.</p>')
    page = (HERE / "index.html").read_text()
    for name, content in [("VERSION", version), ("KEY", key), ("DOWNLOADS", links),
                          ("INSTALL", intro), ("NOTES", html.escape(notes))]:
        page = page.replace(f"@{name}@", content)
    (site / "index.html").write_text(page)
    shutil.copyfile(HERE.parent / "LICENSE", site / "LICENSE")
    latest = site / "latest.json"
    run("gpg", "--batch", "--local-user", key, "--armor", "--detach-sign", latest)
    verify_signature(latest, key)
    if (site / "waypoint.asc").stat().st_size > 65536 or (site / "latest.json.asc").stat().st_size > 65536:
        raise ValueError("Release verification data exceeds the client limit")
    sums = site / "SHA256SUMS"
    sums.write_bytes(manifest(site).encode())
    run("gpg", "--batch", "--local-user", key, "--armor", "--detach-sign", sums)
    verify_site(site, key)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    parser.add_argument("site", type=Path)
    parser.add_argument("fingerprint")
    parser.add_argument("--previous", type=Path)
    args = parser.parse_args()
    if args.site.exists():
        parser.error("Use a fresh destination")
    args.site.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.site.parent) as temp:
        site = Path(temp) / "site"
        site.mkdir()
        assemble(args.build, site, args.fingerprint.upper(), args.previous)
        site.rename(args.site)


if __name__ == "__main__":
    main()
