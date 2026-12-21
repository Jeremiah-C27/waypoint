# Windows x64

Run the newer checkout's `scripts/build-desktop.py windows` without `--compact` in its public, vault-free configuration. Use a trusted build ZIP, never an arbitrary download. Check the pinned helper digests before packaging. Keep the app, helpers, Wintun DLL and notices together.

For a local, **unsigned** installer test, install Python 3.11+ and NSIS 3, put `makensis` on PATH and run from the release tooling root.

```sh
python3 distribution/windows/test_build.py
python3 distribution/windows/build.py Waypoint-0.3.32-windows-x64.zip changes.txt target/windows-test
```

For a signed release, use a Windows signing machine with Windows SDK SignTool, NSIS 3, Python and WinGet on PATH. Supply a trusted code signing certificate already in CurrentUser/My, its SHA-1 thumbprint as 40 hexadecimal digits, the approved app license name, and the HTTPS site root without a trailing slash. The thumbprint selects the certificate. Signatures and RFC 3161 timestamps use SHA-256. For release notifications also set WAYPOINT_RELEASE_FINGERPRINT to the OpenPGP primary fingerprint used by the Linux staging job before compiling. This is separate from the Authenticode certificate thumbprint.

```powershell
python scripts/build-desktop.py windows --out target/signed --certificate $env:WAYPOINT_CERT_THUMBPRINT
if ($LASTEXITCODE) { throw "Desktop signing failed" }
python distribution/windows/build.py target/signed/Waypoint-0.3.32-windows-x64.zip distribution/notes/0.3.32.txt target/windows-release --certificate $env:WAYPOINT_CERT_THUMBPRINT --base-url $env:WAYPOINT_RELEASE_URL --license $env:WAYPOINT_LICENSE
```

The desktop builder signs all five helpers before Rust embeds their hashes, then signs the staged application. The setup builder checks each hash and verifies the trusted signature, timestamp and selected publisher on all six executables. It signs the uninstaller and final installer while leaving the application, helpers and vendor Wintun DLL unchanged. The script stops if verification or local WinGet validation fails. It never uploads files.

Before publication, test install, upgrade and uninstall in a disposable Windows x64 VM. Confirm interactive setup shows the notes, Cancel preserves the old build, Ctrl+Q releases open files, and Settings shows the stable per-user path under LocalAppData. With 0.3.19 or later running, verify declining leaves the process intact and approving from the tray closes it before file replacement. Verify an existing Waypoint sign-in entry follows the running copy while unrelated commands stay untouched. Silent setup never prompts to stop the running process. Disable sign-in before removing Waypoint. Uninstall leaves user data intact. WinGet silent installation skips interactive pages. Users can review notes via `winget show --id AstraRMM.Waypoint --exact` before upgrading.

Publish the final EXE and checksum under `windows/` at the site root. Keep versioned URLs immutable. Verify downloaded bytes against the manifest, then submit the generated `winget/manifests/a/AstraRMM/Waypoint/VERSION/` directory through [Microsoft's catalog workflow](https://learn.microsoft.com/en-us/windows/package-manager/package/). Submission and approval are separate from building or serving an installer.
