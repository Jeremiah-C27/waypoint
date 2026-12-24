# Test the Waypoint MCP preview

Build both binaries with `cargo build --locked --no-default-features --bin waypoint-broker --bin waypoint-mcp`. Keep them together in an operator-controlled directory. Register the absolute path to `waypoint-mcp` as a local stdio server for one test conversation. Use a fresh process for each conversation and close stdin on teardown. This preview has no live providers or release installer.

1. Call `waypoint_list_sites` and select `fixture_north` or `fixture_south`.
2. Call `waypoint_request_access` with `site` and `check`. The checks are `site_health`, `gateway_health`, `device_health`, `service_health`, `connection_health` and `route_status`.
3. Match the conversation number and requested scope in the two local windows. Enter the code in Waypoint and approve or deny. Keep the code out of the conversation.
4. Call `waypoint_session_status`. Only the approved read is allowed. Prefix its check name with `waypoint_` and pass no arguments. The south fixture reports an unavailable service.
5. Revoke in Waypoint or call `waypoint_release_access`. A new request requires fresh consent.

The site list is fixed. UniFi checks read synthetic cloud snapshots and do not establish LAN reachability. Tailscale results use overlapping test networks in memory. They never query the workstation or change its routes. The adapter generates a local display number. It cannot authenticate a real chat or tenant. Never substitute a live broker or use with real customer data.
