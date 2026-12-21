# Waypoint 0.2.23 release review

> [!NOTE]
> Historical review for `0.2.23`. Current release is **`0.3.33`** — see [distribution/notes/0.3.33.txt](distribution/notes/0.3.33.txt) and [docs/0.3.26-review.md](docs/0.3.26-review.md).

**Recommendation — controlled testing.** Keep Windows host routing experimental. The build is unsigned. A successful test against a simulated Proxmox port or a Windows GUI running under Wine does not establish native Wintun operation.

## Routing findings

| Priority | Failure mode | Change and evidence |
| --- | --- | --- |
| High | A competing VPN or new LAN could claim a selected subnet after Direct connected. | Verify the interface owns each selected route after setup and during the connected loop. Stop Direct on overlap, route loss or table read failure. Isolated Linux tests added a competing /32, observed the worker exit, received the conflict reason and verified the competing route survived. |
| High | A local service shortcut could remain listed after its subnet was withdrawn. | Recheck every target against the embedded node's primary routes or peer IPs. Close affected listeners. Tests cover TCP, UDP and Windows link state, plus two isolated accounts using the same address. |
| High | A Windows host route could lose its adapter or conflict after creation. | Verify the exact /32 and interface LUID after adding it and during polling. Wait for adapter close before acknowledging removal. Native driver behavior remains a release gate. |
| High | An existing helper could continue serving after an identity change. | Pin the node, user and tailnet IDs on first running status. End the helper on mismatch. Accept a router change within the same account if the target remains routed. |
| Medium | Queued commands, latency values and old connectivity results could outlive the connection. | Stop queued writes on disconnect, cancel obsolete ping work and reset graphs. Invalidate the network revision when the set of Windows host routes changes. |
| Medium | A silent gateway test stopped before the handshake deadline. | Allow the 25-second handshake to expire before checking the worker's response. The isolated test received the timeout report and verified unchanged routes. |

### Remaining risks

- Direct checks on a 1.5-second timer and simultaneous accounts use a 2-second timer. OS queries, scheduling and cleanup extend detection time. These are not packet filters. Applications can follow other OS routes between checks or after teardown.
- Linux checks explicit private routes in all tables conservatively. A dormant policy table can prevent connection. The checks do not model every policy rule, packet mark, process namespace or default-route change.
- Windows uses temporary host routes only for TCP and ICMP. Validate native adapter cleanup after sleep, process termination, simultaneous route requests, Wi-Fi roaming and Ethernet failover before broader use. Verify DNS and default routes against a baseline.
- Test the intended cluster through its actual subnet router, including each node's HTTPS certificate and console session. Derive no conclusions about live ACLs or performance from loopback tests.
- Gate distribution on signed artifacts and a native Windows run. Keep experimental LBFO setup separate from routine testing. No live gateway, switch, BMC or production VPN configuration was changed in this review.

## Desktop experience

The sidebar stays in place. The right pane now uses a single page heading, responsive margins and up to 1,440 points of content width. Tailscale puts the mode switch and primary action in the header. Internet health and the number of connected embedded accounts share the footer. The count describes node state, not destination reachability.

At 800 points of available content width, simultaneous accounts changes from an inline account picker to a list next to one detail pane. Nonselected accounts keep running. Active Windows routes remain visible across selections. Device rows reserve space for actions and truncate long values with hover details. Search works across accounts. Account registration instructions appear during setup. Separate scroll positions are keyed by page, VPN identity and Tailscale mode.

The regression test renders synthetic connected accounts at seven widths from 470 to 1,440 points. It checks horizontal fit and stable height as rates and relay labels change. Offline packaged smoke tests use disposable accounts. Native display scaling, screen readers, long translated strings, real login prompts and large live inventories still need acceptance testing.

## Verification

- Release-feature Rust tests passed on Linux (231) and Windows under Wine (228). An additional 15 isolated Linux monitor tests and one Windows startup test passed. Other opt-in tests were not all run.
- The monitor fixtures cover failed VPN restoration, serialized connection changes, switch undo, stale check results, tailnet changes, interrupted throughput tests and slow profile reads.
- Linux and Windows-targeted Clippy ran with warnings denied. All four helper modules passed Linux Go tests, module verification and Linux/Windows vet.
- The offline Linux lab used a real TUN interface and WireGuard peers with simulated account and gateway services. It exercised sign-in, handshake, traffic, route takeover, worker shutdown, silent peers and cleanup. The lab supplied iproute2 from the host via a read-only mount.
- Extracted archives are checked against their internal SHA-256 manifests. Hashes detect file changes and do not prove publisher identity.
