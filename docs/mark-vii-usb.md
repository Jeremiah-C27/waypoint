# Mark VII health on Windows

1. Extract the entire ZIP. Quit older versions and open Waypoint.
2. Connect USB. In Wi-Fi, choose Pair device if prompted.
3. Verify the device fingerprint before approval. If your existing SSH key works, the panel connects automatically.
4. Otherwise enter the device password, optionally check Remember on this PC, and click Connect.
5. Next time, choose Use saved. Forget saved removes this device’s password from Windows Credential Manager.

Password mode uses a single connection with roughly one second between readings. Key mode checks every three seconds. Disconnect stops monitoring. No terminal is required.

Available readings depend on firmware. Idle radios and access points have no client link signal. Memory, load and temperature appear when reported.

## Radio health

Each row represents a wireless interface. AP and Monitor describe the interface role. Only a connected client link supplies a signal graph. The state comes from the device driver. Unknown means that the driver did not provide a recognized state.

Errors and drops are cumulative receive and transmit totals for that interface. They can reset on restart. Missing counters are omitted.

Expand the interface history and hover over a point for signal, time relative to the latest sample, channel and link rates when available. RX and TX are link speeds, not measured throughput.

## Monitoring in 0.3.13

Overview shows the past five minutes of CPU, memory, system load, and temperature, plus firmware, storage and USB peripheral IDs as available. The firmware badge compares reported stable versions with 2.1.3. Check Hak5 releases for the latest version. No firmware is downloaded or installed.

Interfaces shows measured RX and TX throughput from device byte counters, in addition to the negotiated link speed. Expand a row for errors and drops per second, packet totals and signal history. A new baseline requires two readings. Gaps and counter resets are omitted.

Connection quality uses this PC’s existing checks. Gateway jitter is the mean absolute difference between successive replies in a check. TCP success is the share of attempted Internet checks that succeeded. Timing and event history reset when the route changes. This tab does not test from the Mark VII.

In Diagnostics, open Device name and alerts, edit the thresholds and click Save. Optional Windows reconnect requires an already successful password connection and a saved password. After a lost connection Waypoint waits for USB and makes one saved-password attempt for that same verified device. Disconnect, Cancel or locking Waypoint stops pending reconnect. This option does not sign in automatically at launch.

Diagnostics also shows the device’s IPv4 addresses, routes and DNS servers when supplied. The persistent connection refreshes hardware and network inventory approximately every 30 seconds. Lease expiry is not collected.

Export CSV readings, a one-page PDF summary or support JSON to Downloads. Reports contain aggregate health measurements and allowlisted events. Waypoint keeps ten-second readings for up to 24 hours and up to 128 events in memory. Choose 15 minutes, one hour or 24 hours to filter the view and export. You can switch back to a longer range. Disconnect preserves reports. **Clear all**, switching devices or exiting removes them. If Windows suspends rendering, up to five minutes of pending readings are retained. A suspended PC cannot collect samples.

Interfaces are grouped only when the device reports a shared physical radio index. Each row uses its own counters. A dash means unavailable, 0 kbps means no change, and <1 kbps means light traffic. Disabled means the interface is administratively off. Disconnected requires an explicit client disconnect report. A failed status read does not establish a disconnect.

## Wi-Fi workspace in 0.3.14

Under Radios, check the 5 GHz summary first. Supported bands and radio widths reflect driver capabilities across bands. Tuned frequency and channel width describe the current interface. A radio may support 5 GHz while using 2.4 GHz. Missing driver details are inconclusive. This view does not change channels or enable radios. Diagnostics and alerts are under Radios.

Performance compares gateway latency from this PC across the last hour of Ethernet and Wi-Fi observations, with up to 128 checks. The connection graphs reset on a route change. Floor plan uses the PC's current connected signal. Select a location, draw walls, add room labels and click to measure. Click an existing point to replace or remove it. With the keyboard, Tab to the plan, move with the arrow keys and press Enter to place a point. Hold Shift for 1% steps. Save workspace before leaving Waypoint.

Security accepts manual evidence, reviewed boolean results or a normalized JSON settings object. Use the template under Import policy results. Encryption accepts wpa3, wpa2-aes, open, wep or tkip. Management frames accepts required, optional or disabled. VLAN IDs are three integers in SSID, AP and switch port order. The remaining fields are booleans. Omit unknowns. Imported results replace current evidence. Set a baseline to track changes in control outcomes. This checklist does not independently verify controller configuration, test connectivity or certify a site.

Use Reports to add notes and redacted text evidence, record a visit and export the current review as a PDF. The location history keeps the last 40 summaries. PC summaries are optional. Check the selected location and PC connection before including one. Workspace files use Waypoint's inventory protection setting. Exported PDFs are ordinary unencrypted files in Downloads. PDF text uses a basic Latin font and unsupported characters are replaced.
