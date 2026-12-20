#!/usr/bin/env python3
"""Turn the x64 desktop ZIP into a per-user NSIS setup, optionally signed for WinGet."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

from signing import sign, verify

HELPERS = ("waypoint-health.exe", "waypoint-ipmi.exe", "waypoint-lbfo.exe", "waypoint-tailnets.exe", "waypoint-teleport.exe")
RESOURCES = ("wintun.dll", "Wintun license.txt", "Third-party notices.txt", "dependencies.json")


def extract(archive, payload, version):
    payload.mkdir()
    with zipfile.ZipFile(archive) as source:
        names = [n.casefold() for n in source.namelist()]
        if len(names) != len(set(names)):
            raise ValueError("Duplicate archive member")
        for name in (f"Waypoint-{version}.exe", *HELPERS, *RESOURCES):
            key = f"Waypoint-{version}/{name}"
            data = source.read(key)
            if not data or (name.endswith((".exe", ".dll")) and not data.startswith(b"MZ")):
                raise ValueError(f"Invalid Windows payload: {key}")
            dest = "Waypoint.exe" if name.startswith("Waypoint-") else name
            (payload / dest).write_bytes(data)
    app = (payload / "Waypoint.exe").read_bytes()
    if f"Waypoint {version}".encode() not in app:
        raise ValueError("Unexpected app version")
    for name in HELPERS:
        if hashlib.sha256((payload / name).read_bytes()).hexdigest().encode() not in app:
            raise ValueError(f"App was built for a different {name}")


def manifests(out, version, url, digest, notes, license_name):
    directory = out / "winget/manifests/a/AstraRMM/Waypoint" / version
    directory.mkdir(parents=True)
    common = f'PackageIdentifier: AstraRMM.Waypoint\nPackageVersion: "{version}"\n'

    def write(suffix, kind, body):
        text = f"{common}{body}ManifestType: {kind}\nManifestVersion: 1.10.0\n"
        (directory / f"AstraRMM.Waypoint{suffix}.yaml").write_text(text, encoding="utf-8")

    write("", "version", "DefaultLocale: en-US\n")
    write(".locale.en-US", "defaultLocale", f"""PackageLocale: en-US
Publisher: AstraRMM
PackageName: Waypoint
License: {json.dumps(license_name)}
ShortDescription: Desktop network monitor and VPN profile manager.
ReleaseNotes: {json.dumps(notes, ensure_ascii=False)}
""")
    write(".installer", "installer", f"""InstallerType: nullsoft
Scope: user
UpgradeBehavior: install
AppsAndFeaturesEntries:
  - DisplayName: Waypoint
    Publisher: AstraRMM
    ProductCode: AstraRMM.Waypoint
Installers:
  - Architecture: x64
    InstallerUrl: {json.dumps(url)}
    InstallerSha256: {digest}
""")
    subprocess.run(["winget", "validate", "--manifest", directory], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("zip", type=Path)
    parser.add_argument("notes", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--certificate", help="Windows CurrentUser/My code signing certificate thumbprint")
    parser.add_argument("--base-url", help="HTTPS site root without /windows")
    parser.add_argument("--license", help="Approved Waypoint license name for the WinGet manifest")
    args = parser.parse_args()
    match = re.fullmatch(r"Waypoint-([0-9]+\.[0-9]+\.[0-9]+)-windows-x64\.zip", args.zip.name, re.IGNORECASE)
    if not match:
        parser.error("Expected Waypoint-VERSION-windows-x64.zip")
    version = match[1]
    cert = args.certificate
    if cert or args.base_url or args.license:
        if not (re.fullmatch("[0-9A-Fa-f]{40}", cert or "") and args.license and
                re.fullmatch(r"https://[A-Za-z0-9.-]+(?:/[A-Za-z0-9._~-]+)*", args.base_url or "")):
            parser.error("Signing requires --certificate, --license and an HTTPS --base-url without trailing slash")
    notes = args.notes.read_text(encoding="utf-8").strip()
    if not 1 <= len(notes) <= 10000:
        parser.error("Supply 1 to 10000 characters of release notes")
    args.out.mkdir(parents=True, exist_ok=True)
    name = f"Waypoint-{version}-x64-setup.exe"
    if (args.out / name).exists():
        parser.error("Refusing to replace an existing installer")
    with tempfile.TemporaryDirectory(dir=args.out) as build:
        work = Path(build).resolve()
        extract(args.zip, work / "payload", version)
        shutil.copyfile(Path(__file__).resolve().parents[2] / "LICENSE", work / "payload/LICENSE.txt")
        (work / "notes.txt").write_text(notes.replace("\n", "\r\n"), encoding="utf-16", newline="")
        shutil.copyfile(Path(__file__).with_name("waypoint.nsi"), work / "waypoint.nsi")
        flag = "/D" if os.name == "nt" else "-D"
        cmd = ["makensis", flag + "VERSION=" + version]
        if cert:
            # Signing helpers here would invalidate the digests compiled into Waypoint.
            for binary in ("Waypoint.exe", *HELPERS):
                verify(work / "payload" / binary, cert)
            cmd.append(flag + "CERT=" + cert)
        subprocess.run([*cmd, "waypoint.nsi"], cwd=work, check=True)
        installer = work / "waypoint-package.exe"
        if cert:
            sign(installer, cert)
        digest = hashlib.sha256(installer.read_bytes()).hexdigest().upper()
        if cert:
            manifests(work, version, f"{args.base_url}/windows/{name}", digest, notes, args.license)
            shutil.copytree(work / "winget", args.out / "winget", dirs_exist_ok=True)
        installer.rename(args.out / name)
        (args.out / (name + ".sha256")).write_text(f"{digest}  {name}\n", encoding="ascii")


if __name__ == "__main__":
    main()
