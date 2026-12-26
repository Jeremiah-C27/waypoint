# Waypoint Guide

Network diagnostics, multi-account VPNs, switch/SNMP tools, and IPMI for **Windows x64** and **Linux x64**.

[Quick start](#get-started) · [Tailscale](#tailscale-accounts) · [Teleport](#unifi-teleport) · [Switches](#switches) · [IPMI](#ipmi) · [Teaming](#teaming) · [Shortcuts](#keyboard) · [Build](#build-on-a-dedicated-machine)

## 0.3.33

- **Single unified header bar** on Windows with integrated minimize, maximize, and close buttons.
- **Improved dark-theme contrast** across text, placeholders, checkboxes, and borders.
- **Cleaner Tailscale workspace** with compact flat rows, account filtering (4+ accounts), inline controls, and live simultaneous-account status on the Home VPN card.
- **Privacy & stability fixes** across monitoring boot timing, keyring encryption startup, single-instance update handoff, SNMP walks, and bond member MAC restoration.

See [release notes](distribution/notes/0.3.33.txt) and [troubleshooting](docs/troubleshooting.md).

## Get started

1. **Install or extract.**
   - **Windows Setup:** Run `Waypoint-0.3.33-x64-setup.exe`, click **Install**, and approve closing any running copy. If prompted to quit manually, use **Ctrl+Q** or **Quit** in the tray, then choose **Retry** in Setup. If files are still in use, click **OK**, close the remaining Waypoint helpers and rerun Setup.
   - **Windows portable:** Extract the entire ZIP to a new folder and run `Waypoint-0.3.33.exe`. Keep all 5 helper executables and `wintun.dll` alongside it.
   - **Linux:** Extract the tarball and run `./waypoint` (or install the DEB/RPM package).
2. **Baseline your connection.** On **Home**, click **Run checks** to separate Internet, Gateway, and Resolver health.
3. **Navigate fast.** Press **Ctrl+K** for the command palette, or **?** for shortcuts.

## Home

- Shows **Internet**, **Gateway** and **Resolver** checks. To include your public address, enable **Look up public IP** during setup or in **Settings**.
- Displays your active adapter details, IPv4/IPv6 addresses, link speed/Wi-Fi signal, and real-time throughput graph.
- **VPN card** displays active VPNs, the system Tailscale client, and connected **simultaneous Tailscale accounts** with one-click **Open** links.

## VPNs

- **Linux:** Activate, switch, disconnect, add, or import NetworkManager WireGuard/VPN profiles directly.
- **Windows:** Opens native Windows VPN settings for OS-managed profiles.
- **Undo:** Press **Ctrl+Z** outside a text field to restore the previous set of active Linux VPN connections. Imports and autoconnect settings stay unchanged. Undo survives the notification. It expires if a required profile disappears, the active VPNs change, or you start another NetworkManager connection change.

## UniFi Teleport

Press **Ctrl+0** to connect to UniFi gateways without installing WiFiman.

### Direct connection

After saved profiles load, sign in with your **UI Account** (supports MFA). Review the LAN subnets and check for local overlap. **Refresh LANs** keeps eligible selections and leaves newly discovered networks unchecked.

### Finding all your sites and switches

#### Background inventory

Waypoint caches site and switch lists per session so you can jump straight into **Switches** or **Diagnostics**.

- Optionally paste a UniFi API key in session-scoped inventory settings, or import private networks/tables manually without an API key.
- Bookmarks can be protected with **Settings → Encrypt with OS keyring**.

### Pair a Teleport invitation

Choose **Invitation** to connect using a one-time Teleport invite link without storing your UI Account password.

## Tailscale accounts

Use the header toggle to switch between **System client** (your OS-installed `tailscaled`) and **Simultaneous accounts** (multiple isolated accounts running side by side).

### Parallel accounts

1. Click **+ Add account** in the header bar, enter a label, and click **Sign in**.
2. Toggle **Connect on startup** to reconnect automatically when Waypoint launches.
3. With **4+ accounts**, use the **Filter accounts…** bar to find any account instantly.
4. Each account's embedded state is encrypted with AES-256-GCM using a key stored in Windows Credential Manager or Linux Secret Service.

### Proxmox and routed hosts

1. Expand a connected account and stay on **Private routes**.
2. Enter a private IP (e.g. `10.30.0.50`) or peer hostname, choose a service (`Proxmox`, `HTTPS`, `HTTP`, `SSH`, `RDP`, `VNC`, `IPMI`, `SNMP`), and click **Create shortcut**.
3. Click **Open** to launch the localhost endpoint, or **Save IP** to pin it under **Saved hosts**.
4. Use **Import IPs** to bulk-import routed private addresses or read a Linux subnet router's neighbor cache (`./waypoint-tailnets --share-neighbors <client-ip> <cidr>`).

### Windows host routes

Use **Route in Windows** only if a program needs the original private IP. Restart Waypoint as administrator, select **Route in Windows**, then confirm **Add host route** to route that one address (`/32`) through the selected account for **every program on this PC**. An overlapping private route can prevent setup.

Only **TCP and ping** work through this route. Choose **Remove route** when finished or before using UDP at that address. For SNMP or IPMI, use the account’s isolated service shortcut instead.

### System client

View and switch accounts on the OS-installed Tailscale client, inspect peers, and see live connection state.

## Teaming

### Windows

Manage LBFO NIC teams and VLAN interfaces via the bundled `waypoint-lbfo.exe` helper. Requires running Waypoint as **Administrator** to apply changes.

### Linux

Inspect and manage NetworkManager bonds (`802.3ad`, `active-backup`, etc.) and member interfaces. Detaching or deleting a bond restores permanent hardware MACs for standalone profiles.

### Tagged interfaces on Linux

Create, inspect, and remove 802.1Q VLAN interfaces attached to physical NICs or bonds. Always keep local console access before changing a management link.

## Switches

### UniFi switches

When signed in to UniFi, pick a site and switch to inspect port status, VLANs, and live counters.

### Cable map

Linux uses LLDP neighbor discovery to show the connected switch, port, and VLAN for local adapters. Caches automatically invalidate on network changes.

### Locate a cable with SNMPv3

Enter the switch address, SNMPv3 username, and auth/privacy settings. Waypoint walks bridge/FDB tables to pinpoint the switch port for a MAC address.

### SNMPv3 monitor

Watch live per-port link state, speed, utilization, and error counters across a switch faceplate and table. Credentials stay in memory (zeroized on lock/exit) or in your OS keyring.

### Detecting trunks, access ports and LACP

Waypoint reads `dot1q` VLAN tables and `ifStackTable` / LACP state to distinguish access ports, trunks, and aggregated uplinks.

## IPMI

Manage out-of-band BMCs (overview, sensors, event log, FRU inventory) via `waypoint-ipmi`. Passwords are sent only over a private stdin pipe (never CLI args or logs). Power actions require two-phase confirmation with BMC GUID verification.

## Diagnostics

Run gateway, DNS, and Internet checks, or launch an iPerf3/throughput test from **Diagnostics**.

### Check a destination

Press **Ctrl+8**, enter a hostname or IP (and optional TCP port), and press **Enter** to inspect the exact egress adapter, source IP, route, and TCP reachability. Press **Ctrl+S** to save (repeating **Ctrl+S** keeps it saved; click **Remove saved** to delete).

## Tray and notifications

- Closing the window keeps Waypoint monitoring in the tray when **Close to tray** is enabled.
- On Windows, Waypoint checks the connected Wi-Fi name in the background after setup. If Windows denies location access or the name is unavailable, use **Run checks** after changing networks.
- Desktop notifications alert on unexpected Internet or VPN drops (suppressed when App Lock is enabled).

## Keyboard

| Shortcut | Action |
| --- | --- |
| `Ctrl+K` | Command palette |
| `Ctrl+R` | Refresh current view / run checks |
| `Ctrl+1` – `Ctrl+0` | Switch pages (`Home`, `VPNs`, `Teaming`, `Diagnostics`, `Settings`, `Tailscale`, `Switches`, `Destination`, `IPMI`, `Teleport`) |
| `Ctrl+S` | Save destination |
| `Ctrl+Z` | Undo the last Linux VPN change outside text fields |
| `Ctrl+Shift+D` | Disconnect NetworkManager VPNs on Linux or open VPN settings on Windows |
| `Ctrl+Shift+L` | Lock privacy screen (when App Lock is enabled) |
| `Ctrl+W` | Hide to tray (when not typing) |
| `Ctrl+Q` | Quit Waypoint |
| `?` | Keyboard shortcuts |

## Settings

- **Start at login** — Launch minimized to tray at sign-in.
- **Close to tray** — Keep monitoring and tunnels running when the window closes.
- **Notifications** — Desktop alerts on connectivity/VPN drops (suppressed while App Lock is enabled).
- **Encrypt with OS keyring** — One-way AES-256-GCM migration for local profiles, history, and bookmarks.
- **App Lock** — Require OS authentication after inactivity (`src/app/lock/README.md`).

## Runtime dependencies

- **Windows x64:** No extra installs required (all 5 helpers and `wintun.dll` are bundled).
- **Linux x64:** `curl`, `gnupg`, `iproute2`, `iputils-ping`, OpenGL/EGL/X11/Wayland libs (`network-manager` recommended; `iperf3` optional).

## Build on a dedicated machine

Requirements: pinned Rust toolchain (`rust-toolchain.toml`), **Go 1.27.4+**, **Python 3.11+**, and CMake.

```bash
# Linux portable archive
python3 scripts/build-desktop.py linux --out target/release-out

# Windows portable archive (verifies Wintun 0.14.1 SHA-256 and embeds helper digests)
python3 scripts/build-desktop.py windows --out target/release-out

# Optional signed Windows installer (NSIS 3 + SignTool)
python3 distribution/windows/build.py target/release-out/Waypoint-0.3.33-windows-x64.zip \
  distribution/notes/0.3.33.txt target/windows-release \
  --certificate "$WAYPOINT_CERT_THUMBPRINT" --base-url "$WAYPOINT_RELEASE_URL"
```

Builds use `--locked --no-default-features` to exclude the developer vault.

## Verification

Run the full check suite before releasing:

```bash
bash verify.sh                                                             # Full Linux CI check
python3 -m unittest distribution/tests/test_release.py distribution/windows/test_build.py
```

## Release criteria

Before public distribution:
1. Build from a clean tagged commit with `--locked --no-default-features`.
2. Sign all Windows executables, uninstaller, and NSIS setup with your Authenticode certificate.
3. Verify install, in-place upgrade, uninstall, and live tunnels on native Windows x64.
4. Confirm DEB/RPM install and signed updates on Ubuntu 24.04 / Fedora.

*(See [distribution/README.md](distribution/README.md) and [docs/0.3.26-review.md](docs/0.3.26-review.md) for details.)*
