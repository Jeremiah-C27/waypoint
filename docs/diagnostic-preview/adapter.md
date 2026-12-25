# Test the Waypoint MCP preview

Build both binaries with `cargo build --locked --no-default-features --bin waypoint-broker --bin waypoint-mcp`. Keep them together in an operator-controlled directory. Register the absolute path to `waypoint-mcp` as a local stdio server for one test conversation. Use a fresh process for each conversation and close stdin on teardown. This preview has no live providers or release installer.

1. Call `waypoint_list_sites` and select `fixture_north` or `fixture_south`.
2. Call `waypoint_request_access` with `site` and `check`. The checks are `site_health`, `gateway_health`, `device_health`, `service_health`, `connection_health` and `route_status`.
3. Match the conversation number and requested scope in the two local windows. Enter the code in Waypoint and approve or deny. Keep the code out of the conversation.
4. Call `waypoint_session_status`. Only the approved read is allowed. Prefix its check name with `waypoint_` and pass no arguments. The south fixture reports an unavailable service.
5. Revoke in Waypoint or call `waypoint_release_access`. A new request requires fresh consent.

The site list is fixed. UniFi checks read synthetic cloud snapshots and do not establish LAN reachability. Tailscale results use overlapping test networks in memory. They never query the workstation or change its routes. The adapter generates a local display number. It cannot authenticate a real chat or tenant. Never substitute a live broker or use with real customer data.

## Packaging the optional diagnostic preview

Build from a trusted checkout on the target platform. The preview stays outside the normal installer and release feeds. Use the version printed by the build in place of the example below.

A checksum beside an archive can detect corruption but cannot authenticate its publisher. Obtain both from a trusted build. On Windows, use the expected signing certificate with `--certificate` when building, verifying and staging signed packages. Staging creates a new directory and leaves GBB, PATH and MCP configuration unchanged.

```bash
# Linux opt-in archive + .sha256
python3 distribution/mcp_preview.py build linux --out target/mcp-preview

# Verify archive checksum, allowlisted members, ELF64 x86-64 siblings and SHA256SUMS, then stage into a fresh directory
python3 distribution/mcp_preview.py verify target/mcp-preview/Waypoint-MCP-Preview-0.3.33-linux-x64.tar.gz
python3 distribution/mcp_preview.py stage target/mcp-preview/Waypoint-MCP-Preview-0.3.33-linux-x64.tar.gz /path/to/fresh-operator-dir
```

```powershell
# Windows opt-in archive + .sha256 (add --certificate $env:WAYPOINT_CERT_THUMBPRINT on a native signing host)
python distribution/mcp_preview.py build windows --out target/mcp-preview

# Verify and stage sibling waypoint-mcp.exe and waypoint-broker.exe into a fresh directory
python distribution/mcp_preview.py stage target/mcp-preview/Waypoint-MCP-Preview-0.3.33-windows-x64.zip C:\path\to\fresh-operator-dir
```

Staging fails closed on missing or mismatched `.sha256`, missing or duplicate siblings, wrong executable architecture/format, symlinks, path traversal, extra files, tampered `SHA256SUMS` or `dependencies.json`, `astra-kms-` crates, or failed Windows signatures when required. It refuses existing destinations and performs no auto-install, PATH/registry/MCP-client edits, process launch or live access.
