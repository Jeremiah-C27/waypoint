#!/usr/bin/env python3
"""Build and verify a portable Waypoint desktop package, including its platform helpers."""

import argparse
import base64
import gzip
import hashlib
import io
import json
import lzma
import os
from pathlib import Path
import re
import shutil
import sys
import subprocess
import tarfile
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
CLIENT = ROOT / "tools" / "waypoint-ipmi"
LBFO = ROOT / "tools" / "waypoint-lbfo"
TAILNETS = ROOT / "tools" / "waypoint-tailnets"
TELEPORT = ROOT / "tools" / "waypoint-teleport"
WINTUN_URL = "https://www.wintun.net/builds/wintun-0.14.1.zip"
WINTUN_SHA = "07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51"


def add_wintun(folder):
    local = os.environ.get("WAYPOINT_WINTUN_ZIP")
    if local:
        archive = Path(local).read_bytes()
    else:
        with urllib.request.urlopen(WINTUN_URL, timeout=35) as remote:
            archive = remote.read(4 * 1024 * 1024)
    if hashlib.sha256(archive).hexdigest() != WINTUN_SHA:
        raise SystemExit("Wintun archive does not match the pinned WireGuard release.")
    with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
        dll = bundle.read("wintun/bin/amd64/wintun.dll")
        if hashlib.sha256(dll).hexdigest() not in (TELEPORT / "adapter_windows.go").read_text():
            raise SystemExit("The Teleport helper expects a different Wintun library.")
        (folder / "wintun.dll").write_bytes(dll)
        (folder / "Wintun license.txt").write_bytes(bundle.read("wintun/LICENSE.txt"))


def output(*command, cwd=ROOT, env=None):
    return subprocess.check_output(command, cwd=cwd, env=env, text=True, encoding="utf-8")


def host_target():
    return next(line[6:] for line in output("rustc", "-vV").splitlines() if line.startswith("host: "))


def licenses(target, go_env, inventory_path):
    data = json.loads(output("cargo", "metadata", "--format-version", "1",
                             "--locked", "--no-default-features", "--filter-platform", target))
    notices = []
    inventory = []
    texts = set()

    def add(name, files):
        notices.append(name)
        hashes = []
        for path in sorted(files):
            if not path.is_file():
                continue
            contents = path.read_text(encoding="utf-8", errors="replace").strip()
            if contents:
                hashes.append(hashlib.sha256(contents.encode("utf-8")).hexdigest())
            if contents and contents not in texts:
                notices.append(contents)
                texts.add(contents)
        inventory.append({"dependency": name, "notice_sha256": sorted(set(hashes))})
        notices.append("")

    add("Inter and JetBrains Mono", (ROOT / "assets" / "fonts").glob("*.txt"))
    add("Go runtime", [Path(output("go", "env", "GOROOT", cwd=CLIENT).strip()) / "LICENSE"])
    template = '{{if .Module}}{{.Module.Path}} {{.Module.Version}}|{{.Module.Dir}}{{end}}'
    modules = set()
    add("telepy-cli protocol reference", [TELEPORT / "LICENSE-telepy"])
    for directory in ([CLIENT, TAILNETS, TELEPORT, LBFO] if go_env["GOOS"] == "windows" else [CLIENT, TAILNETS, TELEPORT]):
        modules.update(output("go", "list", "-mod=readonly", "-deps", "-f", template, ".",
                              cwd=directory, env=go_env).splitlines())
    for line in sorted(modules):
        if "|" in line:
            name, path = line.split("|", 1)
            if not name.startswith("waypoint.local/"):
                add(name, Path(path).glob("LICENSE*"))

    # Include dependency notices available in the locked crate distributions.
    for package in sorted(data["packages"], key=lambda p: (p["name"], p["version"])):
        if package["source"] is None:
            continue
        directory = Path(package["manifest_path"]).parent
        name = f'{package["name"]} {package["version"]} ({package["license"] or "see license file"})'
        files = [f for f in directory.iterdir()
                 if f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))]
        add(name, files)
    locks = [ROOT / "Cargo.lock"]
    for directory in [CLIENT, TELEPORT, TAILNETS] + ([LBFO] if go_env["GOOS"] == "windows" else []):
        locks.extend([directory / "go.mod", directory / "go.sum"])
    report = {"target": target, "dependencies": inventory,
              "rustc": output("rustc", "--version").strip(),
              "go": output("go", "version", cwd=TAILNETS).strip(),
              "inputs": {p.relative_to(ROOT).as_posix(): sha256(p) for p in locks}}
    if go_env["GOOS"] == "windows":
        report["inputs"][WINTUN_URL] = WINTUN_SHA
    inventory_path.write_bytes((json.dumps(report, sort_keys=True, indent=2) + "\n").encode())
    return "\n".join(notices)


def sha256(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def version():
    metadata = json.loads(output("cargo", "metadata", "--format-version", "1", "--locked", "--no-deps"))
    return next(p["version"] for p in metadata["packages"]
                if Path(p["manifest_path"]).resolve() == ROOT / "Cargo.toml")


def helper_digest(path, certificate):
    if certificate:
        from signing import sign
        sign(path, certificate)
    return sha256(path)


def normalize_member(member):
    member.uid = member.gid = member.mtime = 0
    member.uname = member.gname = ""
    member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
    return member


def pack(folder, archive):
    entries = {f"{folder.name}/{p.name}": p for p in sorted(folder.iterdir())}
    if archive.suffix == ".7z":
        compressor = shutil.which("7zz") or shutil.which("7z")
        if not compressor:
            raise SystemExit("Install 7-Zip for --compact or omit --compact to build a ZIP.")
        subprocess.run([compressor, "a", "-mx=9", "-mmt=2", "-ms=on", "-m0=LZMA2:d=48m",
                        "-mf=BCJ", str(archive), folder.name], cwd=folder.parent, check=True)
        with tempfile.TemporaryDirectory(dir=folder.parent) as check:
            subprocess.run([compressor, "x", "-o" + check, str(archive)], check=True)
            if any((Path(check) / name).read_bytes() != src.read_bytes() for name, src in entries.items()):
                raise SystemExit("7-Zip integrity check failed.")
    elif archive.suffix == ".zip":
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
            for name, path in entries.items():
                info = zipfile.ZipInfo(name)
                info.compress_type = zipfile.ZIP_DEFLATED
                info.create_system = 3
                info.external_attr = 0o100644 << 16
                with path.open("rb") as src, bundle.open(info, "w") as dest:
                    shutil.copyfileobj(src, dest)
        with zipfile.ZipFile(archive) as bundle:
            if any(bundle.read(name) != path.read_bytes() for name, path in entries.items()):
                raise SystemExit("ZIP integrity check failed.")
    else:
        if archive.suffix == ".xz":
            filters = [{"id": lzma.FILTER_X86},
                       {"id": lzma.FILTER_LZMA2, "preset": 9, "dict_size": 48 << 20}]
            with lzma.open(archive, "wb", filters=filters) as compressed:
                with tarfile.open(fileobj=compressed, mode="w|") as bundle:
                    bundle.add(folder, arcname=folder.name, filter=normalize_member)
        else:
            with archive.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as compressed:
                with tarfile.open(fileobj=compressed, mode="w|") as bundle:
                    bundle.add(folder, arcname=folder.name, filter=normalize_member)
        with tarfile.open(archive, "r:*") as bundle:
            for name, path in entries.items():
                member = bundle.getmember(name)
                if (bool(member.mode & 0o111) != bool(path.stat().st_mode & 0o111) or
                        bundle.extractfile(member).read() != path.read_bytes()):
                    raise SystemExit("Tar integrity check failed.")


def write_picture_guide(folder):
    """Embed the screenshots so the portable guide works offline in a flat archive."""
    source = (ROOT / "GUIDE.md").read_text(encoding="utf-8")
    # The final Markdown navigation links point to repository-only pages.
    body = source.split("\n[More screenshots]", 1)[0]
    body = re.sub(r"^# (.+)$", r"<h1>\1</h1>", body, flags=re.MULTILINE)
    body = re.sub(r"^## (.+)$", r"<h2>\1</h2>", body, flags=re.MULTILINE)

    def embed(match):
        image = (ROOT / match[1]).read_bytes()
        return 'src="data:image/png;base64,' + base64.b64encode(image).decode("ascii") + '"'

    body = re.sub(r'src="(docs/images/[a-z-]+\.png)"', embed, body)
    page = """<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Waypoint in pictures</title>
<style>
body{font:16px/1.55 system-ui;background:#101113;color:#eee;margin:auto;max-width:960px;padding:4vw}
h2{font-size:1.1rem;margin-top:2em;color:#babaff}
details{border-top:1px solid #36363a;padding:1em 0}
summary{cursor:pointer}summary:hover,a{color:#babaff}
img{display:block;width:100%;height:auto;border-radius:10px}
</style><body>"""
    (folder / "Guide.html").write_text(
        page + body + '<p><a href="README.md">Technical reference</a></p></body></html>',
        encoding="utf-8",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("system", choices=("linux", "windows"))
    parser.add_argument("--out", type=Path, default=ROOT / "target")
    parser.add_argument("--compact", action="store_true", help="Build a smaller .7z or .tar.xz archive")
    parser.add_argument("--certificate", help="CurrentUser/My code signing certificate thumbprint (native Windows)")
    args = parser.parse_args()
    if args.certificate is not None:
        if (args.system != "windows" or os.name != "nt" or
                not re.fullmatch("[0-9a-fA-F]{40}", args.certificate)):
            parser.error("Signing requires native Windows and a 40-digit hex certificate thumbprint")
        sys.path.insert(0, str(ROOT / "distribution/windows"))
    windows = args.system == "windows"
    native = host_target()
    target = native
    if windows and "-windows-" not in native:
        target = "x86_64-pc-windows-gnu"
    if (not target.startswith("x86_64-") or
            (not windows and target != "x86_64-unknown-linux-gnu")):
        parser.error("Use an x64 Windows or Linux host for Windows, or x64 Linux for Linux.")
    env = {**os.environ, "GOOS": args.system, "GOARCH": "amd64", "CGO_ENABLED": "0"}
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    suffix = ".exe" if windows else ""
    release = version()
    directory = f"Waypoint-{release}"
    executable = directory + ".exe" if windows else "waypoint"
    extension = (".7z" if windows else ".tar.xz") if args.compact else (".zip" if windows else ".tar.gz")
    archive = out / f"{directory}-{args.system}-x64{extension}"
    cargo = ["cargo", "build", "--locked", "--no-default-features", "--release", "--bin", "waypoint",
             "--message-format=json-render-diagnostics"]
    if target != native:
        cargo += ["--target", target]
    with tempfile.TemporaryDirectory(dir=out) as temp:
        folder = Path(temp) / directory
        folder.mkdir()
        cargo_env = os.environ.copy()
        helper = folder / ("waypoint-ipmi" + suffix)
        subprocess.run(["go", "build", "-mod=readonly", "-trimpath", "-buildvcs=false",
                        "-ldflags=-s -w", "-o", str(helper), "."],
                       cwd=CLIENT, env=env, check=True)
        cargo_env["WAYPOINT_IPMI_SHA256"] = helper_digest(helper, args.certificate)
        tailnets = folder / ("waypoint-tailnets" + suffix)
        subprocess.run(["go", "build", "-mod=readonly", "-trimpath", "-buildvcs=false",
                        "-ldflags=-s -w" + (" -H windowsgui" if windows else ""), "-tags=ts_omit_logtail", "-o", str(tailnets), "."],
                       cwd=TAILNETS, env=env, check=True)
        cargo_env["WAYPOINT_TAILNETS_SHA256"] = helper_digest(tailnets, args.certificate)
        teleport = folder / ("waypoint-teleport" + suffix)
        subprocess.run(["go", "build", "-mod=readonly", "-trimpath", "-buildvcs=false",
                        "-ldflags=-s -w" + (" -H windowsgui" if windows else ""), "-o", str(teleport), "."],
                       cwd=TELEPORT, env=env, check=True)
        cargo_env["WAYPOINT_TELEPORT_SHA256"] = helper_digest(teleport, args.certificate)
        extra = ("Ctrl+3 opens Teaming. Choose VLANs to add a tagged interface on Ethernet or a bond.\n"
                 "New VLAN profiles use manual activation and keep the existing default route and DNS.\n")
        if windows:
            add_wintun(folder)
            driver_tool = folder / "waypoint-lbfo.exe"
            subprocess.run(["go", "build", "-mod=readonly", "-trimpath", "-buildvcs=false",
                            "-ldflags=-s -w -H windowsgui", "-o", str(driver_tool), "."],
                           cwd=LBFO, env=env, check=True)
            cargo_env["WAYPOINT_LBFO_SHA256"] = helper_digest(driver_tool, args.certificate)
            extra = ("Keep wintun.dll and waypoint-lbfo.exe in this folder.\n"
                     "Ctrl+3 opens Windows Teaming. Existing teams appear automatically.\n"
                     "Add VLAN creates a tagged team interface. Set VLAN changes one standalone Ethernet tag.\n"
                     "Check the switch port before applying changes. An incorrect tag can disconnect this PC.\n"
                     "If the provider is missing, Set up LBFO lets you review Microsoft files first.\n"
                     "Check last LBFO failure reads setup logs without installing anything.\n"
                     "This is experimental on Windows 11 and can interrupt networking. Use a local console.\n")
        messages = (json.loads(line) for line in output(*cargo, env=cargo_env).splitlines())
        app = next(Path(msg["executable"]) for msg in messages
                   if msg.get("executable") and msg["target"]["name"] == "waypoint")
        helpers = [helper, tailnets, teleport] + ([driver_tool] if windows else [])
        app_bytes = app.read_bytes()
        for path in helpers:
            if sha256(path).encode() not in app_bytes:
                raise SystemExit(f"Waypoint did not include the matching {path.name} digest.")
        if f"Waypoint {release}".encode() not in app_bytes:
            raise SystemExit("The program does not contain the expected Waypoint version.")
        del app_bytes
        shutil.copy2(app, folder / executable)
        if windows:
            for binary in [app, *helpers]:
                with binary.open("rb") as stream:
                    if stream.read(2) != b"MZ":
                        raise SystemExit(f"Invalid Windows executable: {binary.name}")
            if args.certificate:
                from signing import sign
                sign(folder / executable, args.certificate)
        else:
            policy = ROOT / "src/app/lock/com.astra.waypoint.unlock.policy"
            shutil.copy2(policy, folder / policy.name)
            shutil.copy2(policy.with_name("README.md"), folder / "App lock.md")
        write_picture_guide(folder)
        # The portable archive has a flat checksum manifest. Inline the setup guides.
        guide = (ROOT / "REFERENCE.md").read_text(encoding="utf-8")
        for source, anchor in (("docs/mark-vii-usb.md", "mark-vii-health-on-windows"),
                               ("src/app/lock/README.md", "waypoint-app-lock")):
            guide = guide.replace(f"]({source})", f"](#{anchor})")
            guide += "\n" + (ROOT / source).read_text(encoding="utf-8")
        guide = guide.replace("[release instructions](distribution/README.md)",
                              "distribution/README.md in the source repository")
        (folder / "README.md").write_text(guide, encoding="utf-8")
        shutil.copy2(ROOT / "LICENSE", folder / "LICENSE")
        (folder / "Third-party notices.txt").write_text(licenses(target, env, folder / "dependencies.json"), encoding="utf-8")
        (folder / "Start here.txt").write_text(
            f"Waypoint {release} for {args.system.title()} x64\n\n"
            f"Quit any older copy with Ctrl+Q. Extract the whole archive and open {executable}.\n"
            f"Check for v{release} beside Waypoint in the sidebar. Settings shows the running file.\n"
            "If the login command points elsewhere, choose Use this copy in Settings to change it.\n"
            "Open Guide.html for illustrated steps. README.md contains the technical reference.\n"
            "Home includes shortcuts to the UniFi port map and VLANs & LACP.\n"
            f"Keep waypoint-tailnets{suffix} beside Waypoint for concurrent Tailscale connections.\n"
            f"Keep waypoint-ipmi{suffix} in this folder. Waypoint starts it when needed.\n{extra}\n"
            "Press Ctrl+9 for IPMI. Enter the BMC address, username and password, then Connect.\n"
            "Ctrl+6 opens Tailscale. Choose Install Tailscale if the client is missing.\n"
            "Ctrl+0 opens UniFi Teleport. Choose Direct and sign in to your UI Account.\n"
            "When prompted, enter an authenticator code or wait for push approval. WiFiman is optional.\n"
            "Your sites shows separate VPN and account counts. Copy counts omits private details.\n"
            "If only one site or no switches appear, use Site Manager key > Open API Keys.\n"
            "Enter a read-only key covering your sites. For automatic sync, turn on Sync after\n"
            "sign-in before choosing Sync sites and switches. Waypoint stores saved keys in the\n"
            "system keyring. Sync Site Manager shows each key's access and lets you add another.\n"
            "Network links add individual Teleport targets only. If a gateway reports no LANs,\n"
            "sync that site with Network read access, then choose Review to load its LANs.\n"
            "If Direct stops, use Copy connection details on the review screen for a summary\n"
            "without names or addresses. Load WiFiman sites opens the optional site picker.\n"
            f"Keep waypoint-teleport{suffix} in the application folder. Review a site and its private\n"
            "IPv4 networks before connecting. Administrator approval creates the temporary adapter.\n"
            "Direct is experimental. Use the WiFiman tab for invitations or browser sign-in.\n"
            "Ctrl+7 opens Switches. After signing in, choose UniFi switches and Use in SNMP.\n"
            "Verify the address and use the switch's SNMPv3 login. Choose Preview port map for a snapshot.\n"
            "Use Monitor all ports for live traffic and history. A preview never starts polling.\n"
            "Select VLANs & LACP to see trunks and access ports. Pick a VLAN to highlight its ports.\n"
            "Choose LAG for groups with two or more physical members. Select a group to see its ports.\n"
            "Slots shows unconfirmed interfaces. Issues flags conflicting groups, peers or keys.\n"
            "If SNMP omits members, Read LAGs from UniFi can show the configured groups separately.\n"
            "All reported covers the VLANs the switch lists. Check Allow All in UniFi Network.\n"
            "Choose Find cable for an adapter lookup on the current switch. You can specify a VLAN.\n"
            "Ctrl+8 checks a destination. On Home, use Expand and 100 ms for fine traffic detail.\n"
            "Ctrl+Q quits Waypoint, including its tray icon. See README.md for details.\n",
            encoding="utf-8")
        manifest = "".join(f"{sha256(p)}  {p.name}\n" for p in sorted(folder.iterdir()))
        (folder / "SHA256SUMS").write_bytes(manifest.encode("utf-8"))
        packed = Path(temp) / archive.name
        pack(folder, packed)
        packed.replace(archive)

    checksum = f"{sha256(archive)}  {archive.name}\n"
    Path(str(archive) + ".sha256").write_bytes(checksum.encode("utf-8"))
    print(f"Built {archive}\n{checksum}", end="")


if __name__ == "__main__":
    main()
