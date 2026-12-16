# Waypoint

Waypoint is a standalone Linux desktop network monitor and VPN profile switcher. The network tools run without opening a credential vault.

## Overview

Traffic comes from the default IPv4 interface's kernel byte counters. The graph shows up to 60 recent samples in megabits per second. It measures traffic the computer is already handling. It does not benchmark available bandwidth. The selected interface comes from the lowest-metric active default route in the main IPv4 table. VPN policy routing and split tunnels may route particular applications differently. A route alone cannot prove internet access.

Run checks sends four ICMP echo requests to that route's gateway and resolves example.com through the system resolver. DNS timing includes local cache and process startup. A gateway can decline ICMP while forwarding traffic normally. The app clears the results when the interface or gateway changes. These checks are local network diagnostics even when a VPN profile is selected.

## VPN sites

NetworkManager owns the saved connections and authentication. Waypoint lists WireGuard and VPN profiles, requests activation or deactivation by UUID after confirmation and rechecks OS state. Active means NetworkManager activated the profile. A remote peer may still be unreachable. No password or private key is requested by Waypoint. Activation may prompt through the desktop's own secret agent. Use the plus button to open the connection editor. Configured routes, DNS and automatic reconnection remain under NetworkManager control.

Use Ctrl+K to find a site, the arrow keys to change selection and Enter to select a result. Active VPNs filters the sidebar. Overview resets the filter. Use Open WiFiman to launch an installed WiFiman Desktop for Teleport. WiFiman handles sign-in, invitations and tunnels separately.

Linux runtime dependencies include a graphical login with OpenGL and X11 or Wayland, coreutils, iproute2, iputils-ping, getent, D-Bus and NetworkManager with nmcli. Optional launchers use nm-connection-editor and gtk-launch. On a system without NetworkManager the interface graph and connection checks still work.

## Vault sandbox

Only the vault sandbox uses the embedded Astra libraries. This independent test area generates synthetic profiles. It never receives NetworkManager credentials. Open it with an unlocked OS Secret Service collection, add a sample site and choose Verify. Regenerate replaces its credentials. Ctrl+K searches the sample list and Ctrl+N adds a sample. Escape locks the vault. Returning to the network overview drops the vault handle, as does five minutes of inactivity. Opening it again relies on the OS session and may not require a password.

The SQLite file lives in the per-user local data directory for Waypoint. On Linux this defaults to ~/.local/share/waypoint/profiles.sqlite3. The keyring entry uses service waypoint.local.v1 and account desktop. Losing that entry makes existing ciphertext unrecoverable. An inaccessible vault fails closed. Deletion removes the database row and cannot revoke a remote session or erase backups.

## Build on a dedicated machine

Use the pinned Rust toolchain. Linux needs a C compiler, CMake, pkg-config, D-Bus development headers, a running Secret Service, and a desktop with OpenGL and X11 or Wayland. Use `cargo run --locked` for a development build. Windows and macOS backends are configured but unverified. The verification scripts install packages and create a disposable session on a fresh Ubuntu check VM only.

## Scope

The Rust library stores a profile in one atomic SQLite statement. Each field uses Astra's single-shot AES-256-GCM API with a fresh random nonce. The expected site ID, resource type, version label and field name are authenticated. A separately authenticated marker checks the OS key on reopen. IDs, row count and lengths remain visible. A full rollback, deletion, or compromise of the logged-in OS account is outside this protection. Secret wrappers redact Debug output and wipe their owned allocations on drop. This does not cover UI text, driver copies or memory dumps.

The private vendor directory contains unmodified source and manifests for astra-kms-core and astra-kms-streaming from AstraRMM/kms at a84b1b6a4d341f123e3cf5a58bd23d69a53dc5d6, the upstream Apache license and a workspace manifest reduced to those two members. The app uses the core secret types and the streaming ASTENV02 format. Keep this build private and synthetic pending library qualification and release approval.

## Verification

The desktop smoke test runs in Xvfb with a disposable Secret Service instance. It measures the VM's network, substitutes a private nmcli test double to avoid changing VM routes, checks both activation and deactivation, captures compact and regular layouts, and exercises the synthetic vault. The simulated profiles are only loaded in the test process.
