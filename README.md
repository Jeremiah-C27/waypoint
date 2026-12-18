# Waypoint

Waypoint is a Linux desktop network monitor, NetworkManager VPN switcher and NIC teaming tool. It runs in the system tray, tells you at a glance whether your connection is healthy, switches VPN profiles from the keyboard and combines Ethernet adapters into teams.

## Home

Home leads with a verdict: Online, Degraded or Offline. Checks run at launch, whenever the default route changes and on the interval chosen in Settings (default one minute).

- **Internet** opens a TCP connection to 1.1.1.1:443, falling back to 8.8.8.8:443. A failure here means Offline.
- **Gateway** sends four ICMP echo requests to the default gateway. Some routers drop ICMP, so a gateway failure alone does not degrade the verdict. A ping that cannot run reports its error instead of "No reply".
- **Resolver** times a system resolver lookup of example.com. It includes local caches and process start-up, so it measures the resolver path rather than a DNS server.
- **Public IP** asks api.ipify.org through curl. Turn it off in Settings to keep checks local.

The default route comes from `ip route get`, which follows policy routing, so a full-tunnel WireGuard profile shows the tunnel interface. Wi-Fi details (network name, band, channel, signal and link rate) come from NetworkManager. Ethernet link speed comes from sysfs.

The throughput graph shows the default interface's kernel byte counters for the last 60 seconds, scaled to a rounded ceiling with labelled gridlines. It shows traffic the computer is already handling. Use the speed test in Diagnostics to measure capacity.

## VPNs

NetworkManager owns saved connections, credentials and routing. Waypoint lists WireGuard and VPN profiles, connects and disconnects them by UUID, and never receives passwords or keys. Activation may prompt through the desktop's own secret agent.

- **Connect** is one click. **Disconnect** is one click with an Undo toast; Ctrl+Z also undoes the last VPN change.
- **Switch to this VPN** disconnects the other active VPNs first. Undo restores the previous set.
- The detail page shows the tunnel interface, addresses, gateway, DNS servers, endpoint, full or split routing and bytes transferred.
- **Connect automatically** toggles NetworkManager's autoconnect flag.
- **Add VPN** opens nm-connection-editor. **Import** loads a WireGuard `.conf` through `nmcli connection import`.

If NetworkManager stops answering, Waypoint keeps the last known list, marks it out of date and keeps polling. A VPN that drops without a request from Waypoint raises a notification.

## Teaming

Teaming combines Ethernet adapters into one NetworkManager bond, for more bandwidth or automatic failover. NetworkManager keeps teams across restarts.

- **New team** picks the adapters, a mode and the addressing (DHCP, manual or none). Modes are LACP (802.3ad), adaptive and transmit load balancing, failover (active-backup), static XOR, round robin and broadcast. Each mode says whether it works with any switch or needs LACP or a static group on the switch.
- Each team card shows its status, total capacity and per-adapter link, speed, role and link failures from `/proc/net/bonding`. Warnings call out adapters without link, adapters outside the LACP aggregate and LACP members at different speeds.
- **Edit** changes the mode, LACP rate, hash policy, primary adapter, link check interval or addressing, then restarts the team. **Add adapter** and **Remove** change members while the team runs. **Delete** removes the team and returns its adapters to their own connections.
- Adapters carrying the default route are marked **Internet**; adding one to a team briefly interrupts the connection.
- Bonds created outside NetworkManager appear read-only.

On Windows 11, teaming support depends on which stack the PC uses. `scripts/teaming-probe.ps1` is a read-only PowerShell report of LBFO, Hyper-V Switch Embedded Teaming, `NetSwitchTeam` and vendor teaming software on a machine.

## Diagnostics

Diagnostics shows each check with what it measured, a speed test and a history of recent checks. The speed test uses curl against Cloudflare's speed endpoints, downloading about 50 MB and uploading 20 MB.

## Tray and notifications

Waypoint registers a StatusNotifierItem. The tray menu shows the current status, toggles each VPN, runs checks and opens or quits the app. With **Close to tray** on, closing the window keeps Waypoint running. Desktop notifications report lost and restored internet and unexpected VPN drops. **Start at login** writes `~/.config/autostart/waypoint.desktop`, which launches Waypoint with `--hidden`. Without a tray host, closing the window quits. On Wayland, hiding minimizes the window instead, because compositors don't let an app unmap and later raise its own window; choosing **Open Waypoint** from the tray restores it only where the compositor honors that request.

## Keyboard

| Keys | Action |
| --- | --- |
| Ctrl K | Search VPNs and run any command |
| ? | Shortcut sheet |
| G then H, V, T or D / Ctrl 1–5 | Home, VPNs, Teaming, Diagnostics, Settings |
| Ctrl , | Settings |
| / | Filter VPNs |
| J K or ↑ ↓ | Move through the VPN list |
| Enter | Open the selected VPN |
| Space | Connect or disconnect the selected VPN |
| Ctrl Z | Undo the last VPN change |
| Ctrl Shift D | Disconnect all VPNs |
| Ctrl N | New team (on Teaming) |
| J K, E, Delete | Select, edit or delete a team |
| Alt 1–9, Alt ↑ ↓, Ctrl Enter | Pick adapters, change mode, create or save in the team dialog |
| R | Run checks |
| Ctrl R | Reload VPNs and link details |
| Esc | Close an overlay, clear a filter or go back |
| Ctrl W | Hide to tray |
| Ctrl Q | Quit |

## Settings

Settings live in `~/.config/waypoint/settings.conf`. They cover start at login, close to tray, notifications, the check interval (manual, 30 seconds, 1 minute or 5 minutes) and the public IP lookup. The Integrations section reports which optional tools are installed.

## Runtime dependencies

A graphical session with OpenGL and X11 or Wayland, D-Bus, iproute2, iputils-ping, getent, coreutils and NetworkManager with nmcli. Optional: curl (public IP and speed test), nm-connection-editor, zenity or kdialog (file picker), a StatusNotifierItem host, and WiFiman Desktop for Teleport. On a system without NetworkManager the link details, graph and checks still work.

## Vault sandbox (developer only)

Start with `--dev-vault` or `WAYPOINT_DEV_VAULT=1` to show the vault sandbox at the bottom of the sidebar. It is an independent test area for the embedded Astra libraries and generates synthetic profiles only; it never receives NetworkManager credentials. Unlock with Enter, add a sample with Ctrl+N, search with Ctrl+F and lock with Esc or Ctrl+L. It locks after five minutes of inactivity.

The SQLite file lives in the per-user local data directory, `~/.local/share/waypoint/profiles.sqlite3` on Linux. The keyring entry uses service `waypoint.local.v1` and account `desktop`. Losing that entry makes existing ciphertext unrecoverable. An inaccessible vault fails closed. Deletion removes the database row and cannot revoke a remote session or erase backups.

The Rust library stores a profile in one atomic SQLite statement. Each field uses Astra's single-shot AES-256-GCM API with a fresh random nonce. The expected site ID, resource type, version label and field name are authenticated. A separately authenticated marker checks the OS key on reopen. IDs, row count and lengths remain visible. A full rollback, deletion, or compromise of the logged-in OS account is outside this protection. Secret wrappers redact Debug output and wipe their owned allocations on drop. This does not cover UI text, driver copies or memory dumps.

The private vendor directory contains unmodified source and manifests for astra-kms-core and astra-kms-streaming from AstraRMM/kms at a84b1b6a4d341f123e3cf5a58bd23d69a53dc5d6, the upstream Apache license and a workspace manifest reduced to those two members. Keep this build private and synthetic pending library qualification and release approval.

## Fonts

Inter 4.1 and JetBrains Mono 2.304 are bundled under `assets/fonts` with their SIL Open Font License texts. A system Noto Sans CJK or Droid Sans Fallback font is used for CJK profile names when present.

## Build on a dedicated machine

Use the pinned Rust toolchain. Linux needs a C compiler, CMake, pkg-config, D-Bus development headers, a running Secret Service, and a desktop with OpenGL and X11 or Wayland. Use `cargo run --locked` for a development build. Windows and macOS backends are configured but unverified. The verification scripts install packages and create a disposable session on a fresh Ubuntu check VM only.

## Verification

`verify.sh` runs formatting, a locked build, Clippy, the unit tests and the desktop smoke test. The smoke test runs in Xvfb with a disposable Secret Service instance and a private nmcli test double, so it never changes the VM's routes. It drives the app entirely from the keyboard: onboarding, the command palette, connect and undo, list navigation, the VPN detail page, every section, the shortcut sheet, a compact window and the vault sandbox. It saves a screenshot of each screen. It also creates, edits and deletes a team through the test double. `teaming-nm-check.sh` then installs a real NetworkManager on the disposable VM, limited to its own veth pairs, and checks team profiles, edits, member removal, delete and create rollback against it. The bonded lifecycle (create, switch to LACP, add and remove an adapter, delete) runs only when the kernel can load `bonding`; otherwise the script prints SKIPPED for it.
