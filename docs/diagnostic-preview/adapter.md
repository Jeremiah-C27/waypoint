# Test the Waypoint MCP preview

Build both binaries with `cargo build --locked --no-default-features --bin waypoint-broker --bin waypoint-mcp`. Keep them together in an operator-controlled directory. Register the absolute path to `waypoint-mcp` as a local stdio server for one test conversation. Use a fresh process for each conversation and close stdin on teardown. This preview has no live providers or release installer.

1. Call `waypoint_list_sites` and select `fixture_north` or `fixture_south`.
2. Call `waypoint_request_access` with `site` and `check`. The checks are `site_health` and `service_health`.
3. Match the conversation number and requested scope in the two local windows. Enter the code in Waypoint and approve or deny. Keep the code out of the conversation.
4. Call `waypoint_session_status`. Only an active grant permits its corresponding `waypoint_site_health` or `waypoint_service_health` read. Neither takes arguments. The south fixture reports an unavailable service.
5. Revoke in Waypoint or call `waypoint_release_access`. A new request requires fresh consent.

The site list is fixed. Device, route and connection tools are withheld until supported. The adapter generates a local display number. It cannot authenticate a real chat or tenant. Never substitute a live broker or use with real customer data.
