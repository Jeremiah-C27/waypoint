# Windows x64 release check

Use a disposable Windows 11 VM with an interactive desktop and a fresh, standard local user called `WaypointTest`. Keep production networks, accounts, and shared profiles out of the VM. Snapshot it before the run. The script deliberately refuses existing Astra profiles, elevated sessions, and other running Waypoint processes. Redirecting APPDATA cannot isolate the Windows credential store.

Copy the original Windows ZIP and the script into the VM. In 64-bit Windows PowerShell, use the expected archive digest from a trusted release record.

```powershell
$env:WAYPOINT_DISPOSABLE_VM = '1'
.\validate-windows.ps1 -Archive .\Waypoint-1.0.0-windows-x64.zip -Sha256 $trustedDigest -RequireSigned -Runs 10 -EnforceTarget > report.json
```

Use the actual versioned filename. For local unsigned development builds only, omit `-RequireSigned`. Omit `-EnforceTarget` to collect a baseline. Keep the desktop visible and idle. Preserve the report and any error, then revert the VM snapshot. The script creates a disposable profile configuration and extracts the ZIP inside LocalAppData. It never deletes user profiles, changes routes, installs drivers, signs in, or opens VPNs. On failure it terminates only the process it started if still running.

The JSON separates the first launch from subsequent launches. Visible time measures process start through detection of the Waypoint window, sampled every 5 ms. Input idle measures message-loop readiness. Neither proves the first dashboard finished painting. The optional gate requires warm nearest-rank p95 below 300 ms. CPU is percent of one core after a three-second settling period. Memory, CPU, and handles cover the main process only. Route comparisons cover the active table before launch and after each exit. Background OS changes may also trigger a difference. Transient changes, live tunnel failover, Windows Hello, and driver behavior require separate tests.

## Repeated tray restores

After the timing run, use the extracted executable in the same disposable VM. The script disables **Close to tray** for timing, so turn it on in **Settings** before this check.

1. Note the app's process ID in Task Manager. Press **Ctrl+W** and verify the window disappears.
2. Launch the same executable with `--hidden`. The original process should stay hidden. Launch it normally and verify that the same process returns with one window.
3. Click the title-bar **Close** button. Verify the window disappears again. Repeat step 2, then hide with **Ctrl+W** once more.
4. Restore from the tray and quit with **Ctrl+Q**. Launch with `--hidden` from a stopped state and repeat steps 2 and 3. Quit before reverting the VM.
