# Waypoint operator guide

[Installation](#get-started) · [Home](#home) · [VPNs](#vpns) · [Teleport](#unifi-teleport) · [Tailscale](#tailscale-accounts) · [Teaming](#teaming) · [Switches](#switches) · [IPMI](#ipmi) · [Diagnostics](#diagnostics) · [Keyboard](#keyboard) · [Build](#build-on-a-dedicated-machine)

Waypoint is a desktop app for Windows and Linux. Check the route to a server, switch Tailscale accounts, find the switch port for a cable, watch port traffic and manage servers over IPMI.

## 0.3.1 preview

The separate 0.3.12 Windows preview adds Mark VII support. Its Wi-Fi page includes device health, interface traffic, host connection quality and local reports. See [Mark VII setup and monitoring](docs/mark-vii-usb.md) for pairing, saved-password reconnect and reporting limits.

- **Wi-Fi** follows the first connected radio. Leave the page to pause sampling. Windows uses English netsh output. Linux uses iw or cached NetworkManager data. Missing driver readings remain blank. The channel view uses cached Linux access-point counts where available or samples from your own connection. Gateway latency is shown only for recent checks matching the current adapter.
- **Monitoring** uses existing checks, traffic, switch and relay data. Optional history stores 24 hours of minute summaries and up to 256 events. A clean exit flushes pending measurements. A crash can still lose the last minute. Reachability counts completed checks, excluding gaps.
- **Ctrl+K** finds UniFi sites, devices and parallel accounts. **Diagnostics → Destination** shows VPN matches alongside the system route. An account advertising a subnet does not guarantee an OS route.
- **Settings → Repair Waypoint networking** stops temporary links across parallel accounts. It leaves other VPNs alone. An opted-in account can restart once after a helper crash. Temporary links require explicit reopening. An account or router change closes affected temporary links. A watchdog closes links after seven seconds without verified status. This guard applies to Waypoint helpers only. After an adapter closes, other programs continue to follow the OS route table.
- **Settings → Encrypt with OS keyring** migrates supported JSON profiles and inventory one way. Close other copies and back up data securely before enabling. Older builds cannot read migrated files. Keep the original OS keyring. The migration includes saved UniFi links. Version 0.3.0 installations with inventory protection enabled automatically upgrade the bookmark store on launch. General preferences remain outside this migration.
- **Ctrl+Shift+L** locks an enabled privacy screen. See the [lock setup guide](src/app/lock/README.md). Use the OS lock when leaving your desk. Monitoring and tunnels continue while Waypoint is locked.
- **Settings** offers a local credential review reminder and a copyable diagnostic summary with aggregate counts. The reminder does not rotate credentials.

## Get started

- **Windows x64** — Extract the whole ZIP or 7z archive to a new folder. Open the versioned Waypoint executable, such as `Waypoint-0.3.1.exe`. Keep all four helper executables and `wintun.dll` alongside it.
- **Linux x64** — Extract the tar.gz or tar.xz archive. Open `waypoint` in the versioned folder and keep `waypoint-tailnets`, `waypoint-ipmi` and `waypoint-teleport` alongside it.
- **Check which copy is running.** The version is beside Waypoint in the sidebar. Settings shows the full path. If another startup command is saved, choose **Use this copy** to start this build at sign-in. Existing startup settings stay unchanged until you choose to update them.
- **Open a tool.** Home opens **UniFi port map** and **VLANs & LACP** directly. Use **Teaming & VLANs** for local interfaces and **UniFi Teleport** to sign in and manage sites.
- Press **Ctrl+K** to search for an action. **Ctrl+9** opens IPMI. Close the app with **Ctrl+Q** before replacing or moving the folder.

| Feature | Windows | Linux |
| --- | --- | --- |
| Connection checks, destination diagnostics and saved targets | Yes | Yes |
| Tailscale installation, profiles and tray switching | WinGet or official installer | Official Linux installer |
| UniFi Teleport sites, connect, disconnect and tunnel checks | Direct with Wintun or optional WiFiman | Direct with Linux TUN or optional WiFiman |
| Automatic UniFi site and switch inventory | Direct, optional Site Manager keys | Direct, optional Site Manager keys |
| Switch port lookup, VLAN map and LACP state | SNMPv3 | SNMPv3 and LLDP |
| Tagged VLANs | LBFO team interfaces or one driver tag on a standalone adapter | NetworkManager 802.1Q on an Ethernet adapter or a bond |
| IPMI 2.0 server management | Included | Included |
| VPN profiles | Open Windows VPN settings and the connection phonebook | Control NetworkManager VPNs and WireGuard in Waypoint |
| Ethernet | Manage LBFO, inspect SET and switch teams, list adapters | Manage NetworkManager teams and read LLDP neighbors |
| Saved passwords | Windows Credential Manager | Secret Service |

These private builds are unsigned. The Windows x64 package has been exercised under Wine. Native Windows hardware and vendor-specific switch and server behavior still need qualification.

## Home

Home shows Online, Degraded or Offline. Checks run at launch, after network changes and on the interval chosen in Settings. The default interval is one minute.

- **Internet** tries TCP port 443 on `1.1.1.1`, `2606:4700:4700::1111` and `8.8.8.8` in order, skipping address families without a route. Diagnostics shows the responding endpoint. If all attempts fail, the status is Offline.
- **Gateway** sends four ICMP echo requests to the gateway. If a router ignores ICMP, that alone does not degrade the verdict. A link-local IPv6 gateway uses the interface on its route.
- **Resolver** times a system lookup of `example.com`, including caches and process startup.
- **Public IP** asks `api.ipify.org` through curl. Turning this off clears the address from current results and history. Internet and resolver checks still run.

Waypoint reads the route for each address family using [GetBestRoute2](https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getbestroute2) on Windows and `ip route get` on Linux. On Linux, NetworkManager supplies Wi-Fi details and sysfs supplies Ethernet link speed.

**Throughput** measures the main adapter’s local byte counters. Choose **100 ms**, **250 ms** (default), **500 ms** or **1 s** and a range of **15 s**, **1 min** or **5 min**. Use **Expand** for a larger chart and hover for precise values. Waypoint remembers the controls and keeps up to five minutes of readings in memory for the current adapter. Zooming in preserves the older samples. Gaps mark missed samples, resets and interval changes. The selected rate continues when another window has focus, on other pages and in the tray. Sampling faster does not increase switch polling or send more network checks.

**Diagnostics → Inter-site** compares one remote IP at a time. Enter the port of a known service and start a TCP watch for 5, 15 or 60 minutes. It runs in the background, records each connection time or failure, and stops on a local network change. Each check is scheduled five seconds apart and slow checks can extend the interval. The graph shows measurements in order. Failed connections can reflect a stopped service, a refused connection or a routing failure. They do not measure packet loss. Copy the report before starting another watch. Reports include IP addresses and UTC times.

For a Tailscale peer, enter its Tailscale IPv4 address. When the selected interface is Tailscale, Waypoint reads the local client's status for the exact active peer after the check. Direct, DERP, peer relay and unknown describe that observation. A subnet router, idle peer or different adapter name may prevent attribution.

To test throughput, install iPerf3 on the PATH and use an authorized iPerf3 receiver bound to the intended network on the other computer. The app runs a single 10-second TCP client in the selected direction with a target rate. Use a quiet period. Compare upload and download on the same path and repeat with the other address. The reported receiver rate includes the target-rate limit. Results stay in memory for the last ten runs. Stop ends a running test. Waypoint never starts a server or makes firewall changes.

## VPNs

On Windows, open **VPNs** to manage profiles in Windows Settings or the Windows connection phonebook. Use **Adapters** for link state, speed, addresses and switch port lookup. Tailscale switching is available directly in Waypoint.

On Linux, NetworkManager owns the profiles, secrets and routes. Waypoint lists WireGuard and VPN profiles by UUID. Activation may prompt through the desktop’s secret agent. Keyboard selection stays with the same profile when the active connections move to the top.

- **Connect** and **Disconnect** affect one profile. Use the toast or Ctrl+Z to undo a change while the active set still matches the result.
- **Switch to this VPN** checks the active set, disconnects other NetworkManager VPNs, and activates the chosen profile. Waypoint verifies each step. After a confirmed failure it tries to restore the previous connections. If only some return, Undo retries the remaining work. An unverified or externally changed state stops the operation and asks you to review the connections.
- The detail page shows the tunnel interface, addresses, gateway, DNS servers, endpoint, routes and byte counts. IPv4 and IPv6 are reported independently. A default route or a complementary pair of /1 routes describes the routes that NetworkManager reported. Use **Check destination** to see the path chosen for a specific server.
- **Connect automatically** controls WireGuard autoconnect. Configure activation of plugin VPNs on the base connection in NetworkManager.
- **Add VPN** opens nm-connection-editor. **Import** loads a WireGuard `.conf` through `nmcli connection import`.

If NetworkManager stops answering, Waypoint marks the last known list as out of date and keeps polling. A VPN that drops unexpectedly raises a notification when notifications are enabled.

## UniFi Teleport

Press **Ctrl+0** and choose **Direct** to use your UI Account without installing WiFiman.

### Direct connection

1. Enter your UI Account email or username and password in Waypoint. If prompted, enter a six-digit authenticator code or choose **Wait for push approval** and approve your own request in UniFi Verify. A challenge expires after two minutes.
2. Search your consoles by site name or network. **Online** means the console is connected to the cloud. The gateway must also have Teleport enabled and grant access to your account. Identical names have separate console IDs.
3. Choose **Review**. Leave checked only the private IPv4 networks you need. Waypoint excludes routes that overlap networks on this PC. It rechecks site identity and local routes before connecting.
4. Choose **Connect**. Administrator approval is for the adapter and routes. Windows uses the bundled Wintun library. Linux needs iproute2, `/dev/net/tun`, `pkexec` and a desktop polkit agent. Waypoint waits for a WireGuard handshake before adding the selected routes. DNS and the internet default route stay unchanged.
5. Use **Check destination** to verify the route to a server. **Disconnect** closes the tunnel. Choose **Sign out** from the site list to end the local session. Closing to the tray keeps Waypoint running. **Ctrl+Q** exits, disconnects and clears the session.

Direct is experimental. It implements an unofficial Teleport protocol using the public [telepy-cli](https://github.com/darki73/telepy-cli) project as a reference. Ubiquiti can change the service. This version supports one direct tunnel at a time and up to 128 selected LAN routes. It needs a working IPv4 UDP path and has no TURN relay. Waypoint tries up to three STUN endpoints supplied by UniFi within a single three-second window. Use the optional WiFiman tab for invitations, browser-only verification methods and gateways that require a different connection method.

The packaged Teleport helper signs in to Ubiquiti over HTTPS. It keeps the UI Account sign-in and session in memory, uses a separate adapter process, and saves a random device ID in the user configuration directory under `Waypoint/teleport-device-id`. The device ID lets the console recognize this Waypoint installation. Waypoint checks its bundled helper's SHA-256 digest before sending login data. Extract the complete folder again if the helper is missing or mismatched.

### Finding all your sites and switches

Sign in with your normal UI Account and MFA. Waypoint reads the VPN directory, account hosts and an additional remote console list using the same account grant. **Resync sites** reloads these sources. It requires no API key. The extra list is experimental and may be unavailable. **Copy counts** includes separate read status, page counts, records and additional consoles without names, addresses or credentials.

Only VPN entries supply online status. A named account gateway can be available for review even when no VPN networks were advertised. A bare console ID can produce a **Suggested default** entry. Shared servers need an exact site reference. A missing or inaccessible directory cannot establish how many sites you have.

#### Background inventory

Direct uses the current UI Account to read the VPN and console directories after sign-in. Waypoint checks the listed sites again five minutes after each pass while the session stays open, even with Teleport connected or the window in the tray. **Switches → UniFi switches → Refresh** checks now. **Resync sites** reloads membership and restores previously deleted locations.

Expand a site's inventory or open **Networks, VLANs and sync status by site** in Switches. Standalone and Fabric entries are matched by gateway and site reference. Waypoint never assigns a Fabric's other gateways by name. A directory can identify a console without supplying its networks or devices. An absent list is different from an explicit denial or a successful empty read. Review the UI Account or organization grant for access errors. A supplied VLAN or private subnet does not authorize routing. Only the connection review can change the requested routes.

Inventory is cached in memory by default. Turn on **Keep inventory on this PC** to store display labels, site identifiers, VLANs and private prefixes in a local JSON file under the Waypoint configuration directory. The file contains no sign-in details or API keys. After sign-in, Waypoint accepts only matching entries less than 24 hours old. Transient failures can show dated cached labels. Revoked or removed entries are discarded. Turn the option off to remove that account's file. Cached data never selects a route or supplies an SNMP target.

#### Optional inventory integration

**Optional API sync** is separate from Direct sign-in. Use it only if you want to supplement the account directory.

1. Choose **Open API Keys** or visit [Settings → API Keys](https://unifi.ui.com/settings/api-keys). Create a [read-only Site Manager key](https://developer.ui.com/site-manager/v1.0.0/gettingstarted) covering your sites. For sites managed by an organization, check the organization's permissions. Keep keys private.
2. Enter the key in Waypoint. To sync automatically after future Direct sign-ins, turn on **Sync after sign-in**. Choose **Sync sites and switches**. Waypoint saves the key only after a successful read, in Windows Credential Manager or Linux Secret Service. The settings file contains slot numbers under a hashed account identifier. Otherwise the key lasts until sign-out.
3. Open **Optional API sync** to see each key's site, console and switch counts and its Network connector access. You can add up to eight keys for different organizations. **Remove** drops a session key. **Forget** also removes its saved copy from this computer. Revoke keys separately in UniFi.
4. **Resync sites** reloads the directories while disconnected. **Copy counts** copies the version, source totals, exclusions and read status. It excludes names, IP addresses, identifiers and credentials.

The [UniFi devices list](https://developer.ui.com/site-manager/v1.0.0/openapi.json) covers consoles where the account is an owner or super admin. If UniFi explicitly grants the key Network connector access, Waypoint can also check the Network application for missing devices on consoles returned for that key. Rate limits, incomplete reads and unavailable permissions are shown separately. Listing a switch never initiates SNMP polling.

#### Standalone gateways and invited consoles

For an account console marked **Suggested default**, choose **Open in UniFi** to check the location. Choose **Review**, enter an optional name and select **Use this site** to review the private networks. If all visible suggestions are standalone gateways with the default site, **Set up … standalone gateways** lets you accept them together. Check the count and choose **Add … sites**. Shared servers and ambiguous groups still need an exact site path. Turn on **Remember links for this account** first to keep your choices. After adding a site, use **Open in UniFi** to identify it, then **Edit site** to give it a local label or correct the link type. A suggestion does not establish a site's name, online status, private networks or Teleport access.

Choose **Delete → Confirm deletion** to remove a site from Waypoint, including any matching saved link and associated switches. This does not change UniFi. **Resync sites** or a fresh sign-in restores only what UniFi returns. A manual-only URL or label must be entered again. Waypoint no longer applies old hidden-site preferences.

The site link type is independent of the Network site reference. For **Suggested default**, match **Console** to `/consoles/` or **Network server** to `/network-servers/` before choosing **Use this site**. Waypoint uses the reported server type when available. A console ID alone cannot identify the correct web address. If you already added the wrong type, choose **Edit site**, select the right type, and choose **Apply changes**. You can also paste the correct link over an existing entry. Enable saving to keep the correction across sign-ins. Waypoint drops dashboard paths, queries and fragments.

Direct uses the VPN directory's network list whenever present, even if all entries are excluded. If an online VPN site has no list, Waypoint can use an exact UI Account match for the same host and Network site. Database IDs must agree when present. An inferred default needs a matching database ID. Waypoint requires explicit routing permission, a private IPv4 subnet and a matching router address. It checks the source and selected routes again before connecting.

**Copy counts** breaks down decoded LAN entries from the VPN, account and remote console directories before merging. One subnet may appear in multiple records. A missing routing flag means UniFi did not supply an explicit decision. Other exclusions include Teleport, invalid subnet or router data, and non-private addresses. A site name or dashboard link alone contains no subnet details. For a linked site with no reported LANs, check Settings → Networks in UniFi and enter the private network in CIDR form before connecting.

#### Reading networks on Review

When a UI Account site has no usable subnet list, **Review** automatically asks the selected console for its Network configuration. This experimental read uses the signed-in connection and a fixed read-only Network request. It requires a matching console in the account directory and permission from UniFi. No VPN, browser window or Site Manager API key is needed for this request. After a successful configuration read, Waypoint requests device details for the same site. If network information is already available and devices or addresses are missing, Review requests devices separately. This request does not change the VPN policy. The basic device list is a fallback and may lack management IPs. Opening Review does not query all your consoles. Cached imports do not prevent the live check.

Only private IPv4 LAN and guest network prefixes from enabled routed networks are suggested. Choose the ones you recognize. Network settings alone cannot grant Teleport access. A gateway that returned a VPN policy keeps that policy. A console with no advertised VPN routes may show subnets for reference only.

**Refresh from console** retries a read. **Copy connection details** includes the result and count without subnet values. If the console refuses remote reads, times out or returns no usable networks, the manual options remain available where permitted. Automatic opening of a visible browser tab is a separate opt-in Windows fallback.

#### Importing private networks without an API key

For sites with manual routes, Review shows available private subnets from fresh inventory first. If needed, open Settings → Networks in your default browser. Check the site and sign in to UniFi there if necessary. Waypoint and the browser handle sign-in separately.

- **Windows** — Choose **Open and read Networks** or enable **Open and read Networks on Review when subnets are missing** for this session. Keep the matching tab visible in Chrome, Edge or Brave while Waypoint waits for the table. **Read open page** retries an existing tab. The experimental Windows accessibility reader checks the exact UniFi site URL before and after reading visible text. Only subnet candidates go back to Waypoint. Different URL layouts, hidden rows and browsers that do not expose the document address can prevent a read.
- **Windows and Linux** — Copy rows from the site's Networks table with the Subnet column visible. Choose **Paste rows**, paste into the field and choose **Review subnets**. Confirm the source yourself. A pasted table carries no verified site identity.

Select only the private LANs you need, choose **Use selected** or **Replace current list**, then review the field before clicking **Connect**. The importer recognizes IPv4 prefixes up to /30 and converts gateway addresses to network addresses. It can pick up other prefixes visible on the page. It cannot establish VPN permissions. Confirmed imports remain available as unchecked suggestions for the same account and site for up to 24 hours. Enable **Keep inventory on this PC** to retain them across sessions. **Forget imported networks** removes the suggestions. Importing does not initiate a connection. The helper checks local overlaps before connecting. A VPN list with excluded routes cannot be overridden here.

#### Adding Network links

For locations missing from the account list or shared Network servers, choose **Add Network links** and paste one exact address per line from UniFi Network. You can label each location, for example `Office | https://unifi.ui.com/consoles/CONSOLE_ID/network/default`.

Choose **Add sites** for this session. To restore these targets after sign-in, first turn on **Remember links for this account**. Waypoint saves up to 128 console IDs, site references and optional labels in a local JSON file scoped to this account. It discards the remaining path, query and fragment. To clear every manual link for this account, choose **Add Network links → Clear saved and session links** and confirm. These actions affect Waypoint only.

Adding links does not connect a VPN or import switches. The gateway must authorize Teleport. Use the WiFiman tab for Teleport invitations.

**Online** refers to VPN directory status. A console with no specific site reference is listed for identification only. If a VPN site has **No LANs reported**, sync a matching site with a key that permits Network reads, then choose **Review**. Waypoint automatically requests the LAN list for the matching online gateway. Use **Load LANs** to retry. Waypoint keeps the gateway's online status and checks the selected LANs again before connecting. An offline gateway or a network the VPN directory excluded cannot use this fallback. **No eligible LANs** means the directory did list networks but none were usable. Check the gateway's routing permissions. A route marked **Overlap** conflicts with this computer.

On imported targets, **Review → Load LANs** uses the [Network connector](https://developer.ui.com/network/v10.6.102/connectorget) when available. If no networks are listed for an imported target, you can enter private IPv4 networks you know belong to that site, such as `10.20.0.0/24`. The gateway must grant Teleport access to your signed-in UI Account before Waypoint can establish a tunnel.

Before starting WireGuard, Direct checks for an authenticated return packet from the gateway. A gateway can answer on one UDP port and send its own check from another. Waypoint acknowledges the check and uses that active endpoint for the tunnel. If only a reply arrives, Waypoint tries the verified reply endpoint after a short wait. Only a completed WireGuard handshake allows Waypoint to add LAN routes.

During startup Waypoint answers repeated authenticated gateway checks. If the WireGuard response comes from a different port on that gateway IP, WireGuard must verify it before the tunnel can use the new port. A failed handshake shows counts of requests sent, possible response packets received, port changes, repeated checks and socket errors. These counts exclude addresses and packet contents. A response packet alone does not establish a connection.

If both Direct and WiFiman fail, try the same gateway from a different network, such as a phone hotspot, with one client at a time. If that works, check the original network’s VPN policy. If both still fail, compare another authorized gateway or test WiFiman on a second device. [Ubiquiti’s Teleport guide](https://help.ui.com/hc/en-us/articles/5246403561495-UniFi-Gateway-Teleport-VPN) notes that some connections require IPv6 on the gateway WAN.

If Direct stops during setup, **Copy connection details** on the review screen copies the last step, the error and network counts without names, addresses or credentials. **Load WiFiman sites** opens the optional WiFiman picker. Choose the site there yourself. Waypoint never switches tunnels automatically.

### Optional WiFiman connection

Select **WiFiman**. Waypoint checks installed programs and common application folders, including `C:\Program Files\WiFiman Desktop\wifiman-desktop.exe`. On Windows you can also browse to the installed app. **Download WiFiman** saves Ubiquiti’s x64 1.3.3 installer to your Downloads folder and verifies its size and SHA-256 digest. Open the saved installer yourself. Linux uses the Debian package. The [official download page](https://ui.com/download/app/wifiman-desktop) lists other releases.

Open WiFiman and use either connection method.

- **UI Account** — Choose Log In in WiFiman and finish sign-in and any MFA challenge in your browser. Choose the console in Teleport and connect.
- **Invitation** — Open the invitation on this device or use **Add New** in WiFiman while disconnected. A gateway administrator can generate one in UniFi Network under **Settings → VPN → Teleport**. An [invitation](https://help.ui.com/hc/en-us/articles/5246403561495-UniFi-Gateway-Teleport-VPN) expires after 24 hours and works on one device.

Choose **Load sites** in Waypoint to read the Teleport picker. Search the listed sites and choose **Connect** on the intended row. **Disconnect** targets the active site. Waypoint waits up to three seconds for the picker to close and confirm the exact site before pressing Connect once. Keep WiFiman open and signed in. If the picker is hidden while connected, disconnect before reloading all sites. Resolve identical site names in WiFiman. Waypoint keeps site names in memory for the session.

In this mode WiFiman handles authentication, invitations, keys and the tunnel. Waypoint uses Windows UI Automation or the desktop accessibility bus on Linux (`python3-gi`, `gir1.2-atspi-2.0` and `at-spi2-core`). Use the same desktop session and privilege level for both applications. If a new client layout, a dialog or a language change hides the controls, open Teleport in WiFiman directly. Waypoint also reads the local adapters independently of the site picker. If the tunnel uses an unfamiliar name or there are several candidates, choose its adapter. The choice lasts for the app session. **Check destination** carries that adapter into Diagnostics. Enter a server IP to check its route without a DNS query or TCP connection. An optional TCP check runs only if the route matches.

## Tailscale accounts

### Simultaneous accounts

Open Tailscale → Simultaneous accounts. Enter a local label, choose **Add account**, then **Sign in**. Approve the new device if required. Repeat for each additional account. Check the displayed user and network after signing in. Each entry starts a separate embedded Tailscale node with a generated waypoint hostname. The installed system client can stay on its own account. No installed client is needed for this mode.

Select **Connect on startup** for individual accounts. Closing to the tray keeps nodes running. Disconnect stops that node and its shortcuts. Remove erases its local state after disconnect. Revoke the corresponding device separately in Tailscale. The account list is stored in tailnets.json. Treat the tailnets folder under Waypoint’s per-user local application data as private. Waypoint 0.2.25 encrypts embedded Tailscale state with AES-256-GCM using a random key per profile in Windows Credential Manager or Linux Secret Service. Run the new version as the same OS user with an unlocked persistent keyring. Connected accounts migrate before starting and disconnected accounts migrate in the background. If the keyring is unavailable, unlock it and relaunch. Failed migration can leave an earlier file unencrypted. Older Waypoint builds cannot read migrated state. A lost key requires removing the local profile and signing in again. Old backups are unchanged.

Local account labels, saved IPs, IPMI usernames, inventories and preferences are ordinary metadata. Treat the data directory as private. The desktop packages omit embedded Tailscale log uploads. OS-managed VPN profiles and the standalone Tailscale client retain their own storage policies.

Choose an account from the picker. Other accounts stay connected. **Devices** searches the selected account. **Use** fills in a peer address. **Ping** opens **Traffic**, which shows latency and the account’s send and receive rates.

**Private routes** shows the selected account’s advertised subnets. Select one and choose **Import IPs**. For a directly attached LAN, extract the router package on the Linux x64 subnet router with iproute2 and tailscale0. Choose **Copy Linux command**, run it in that folder, then choose **Read router**. Allow the selected Tailscale device to reach the router on TCP 47382. Sharing ends after ten minutes or Ctrl+C. The router provides its own LAN address and cached neighbors. Quiet hosts may be missing and cached entries can be stale.

Alternatively paste IPs, neighbor or DHCP records, or Proxmox JSON from `pvesh get /cluster/status --output-format json`. Check that each node IP is its management address. Nodes without IPs are skipped. Select the wanted addresses and choose **Save selected**, or type a private address and choose **Save IP**. No UniFi account is required.

Up to 256 saved IPs per account are kept locally in tailnets.json. **Use** fills in an address. **Forget** removes a bookmark. Neither action changes system routes. Use **Route in Windows** and confirm separately to create a temporary system route.

Choose a service and port, then **Create shortcut**. A shortcut reserves a temporary port on IPv4 loopback for that target. **Open** launches the client or prepares the local SNMP/IPMI form. SSH uses the local username and an account-specific host key alias. RDP uses mstsc or FreeRDP over TCP. Copy the endpoint for other clients. Keep the shortcut open while using it and stop monitoring before closing it. Avoid saving temporary endpoints. Other programs or users on the same PC can use the shortcut while it is open. Close unused shortcuts and only use this feature on a trusted, single-user PC.

Web shortcuts use a dedicated .localhost name. Some sites require their original host name or redirect outside the shortcut. Use separate browser profiles across accounts and never bypass certificate errors. Access depends on the selected tailnet’s policies, device approval and subnet routes. Exit nodes and system-wide additional adapters are outside this mode.

### Proxmox and routed hosts

Select an account and enter a private IPv4 host behind an approved subnet router. **Ping host** uses ICMP to that destination. The separate peer Ping measures the Tailscale peer path. For Proxmox choose the Proxmox preset with HTTPS port 8006, then Create shortcut → Open. Browser shortcuts change the host name. Use a trusted host name with a matching certificate instead if the browser reports a certificate error.

On Windows, run Waypoint as administrator and choose **Route in Windows → Add host route** to use the original address from other programs. This experimental option adds a temporary /32 through Wintun for one private IPv4 host. TCP is proxied through the selected account. Windows echo requests are answered only after a successful remote ICMP ping, with local packet sizes and TTL. Other protocols to that address are unavailable until you remove the route. Existing private routes are rejected. Avoid addresses used by this computer, its gateway or other VPNs. Use a separate host route per cluster node. Open Proxmox uses port 8006. For certificates issued to a DNS name use the trusted name if it resolves to that address. DNS stays unchanged. Remove route or disconnect to close the adapter.

**Active Windows routes** lists host routes across all simultaneous accounts. Use Remove route there to stop one host without closing the account. If a subnet disappears or another interface claims a conflicting private route, Waypoint closes the affected route on a subsequent check. A disconnected shortcut or route needs to be opened again. After a connection change, check which network owns the address before retrying.

Teleport Direct rechecks its selected networks while connected. It closes the tunnel if a route disappears, overlaps another private route or cannot be verified. On Linux this includes explicit private destinations in other routing tables, even if the current policy does not select them. These checks are periodic. The OS can choose a different path before detection or after removal. They do not provide a kill switch.

### System client

When the client is missing, choose **Install Tailscale** on the Tailscale page. On Windows, Waypoint starts an interactive WinGet installation of `Tailscale.Tailscale`. Use **Download .exe** for [Tailscale’s Windows installer](https://tailscale.com/docs/install/windows). On Linux, Waypoint opens a terminal and runs the [official stable installer](https://tailscale.com/docs/install/linux) after the HTTPS download completes. The installer can add a package repository, request administrator permission and start the service. If curl or a supported terminal is missing, the setup guide opens instead.

Waypoint checks for the client when you return and every three seconds for up to three minutes. **Stop checking** leaves the installer running. If setup takes longer, use **Refresh**.

If the Linux client reports that it needs [operator access](https://tailscale.com/docs/reference/troubleshooting/linux/linux-operator-permission) to list accounts, **Set this user as operator** requests separate administrator approval. This replaces any previous operator and lets this user manage Tailscale, including Serve and Funnel port targets. Leave this unchanged on a shared or managed computer unless authorized. Installing Tailscale alone does not assign the operator.

Open **Tailscale** with Ctrl+6. The page distinguishes the selected account from the client’s connection state and shows the active tailnet and addresses. Choose **Switch** in the app, use the command palette, or pick an account from the tray. Review the source and destination, then press Enter to confirm or Esc to cancel.

Waypoint uses the installed [Tailscale client](https://tailscale.com/docs/features/client/fast-user-switching). It needs `tailscale switch --list --json`, `tailscale status --json --peers=false` and permission to switch profiles. Waypoint checks the profile identities again before switching by ID and confirms the selected account afterward. One Tailscale account is selected at a time. Switching can change DNS and routes. Switching a Tailscale account leaves other VPN profiles alone.

**Add account** opens `tailscale login` in a terminal. **Sign in** and **Reconnect** open `tailscale up`. Tailscale handles sign-in. Use **Refresh** to check the result. If the CLI or service is missing, the other sections of Waypoint still work.

## Teaming

### Windows

Open **Teaming** with **Ctrl+3**. Waypoint checks local [Microsoft LBFO](https://learn.microsoft.com/en-us/powershell/module/netlbfo/) teams, driver, service, bindings, management commands and physical Ethernet adapters, including on Windows 11. Hyper-V Switch Embedded Teaming and NetSwitchTeam appear read-only. A command being installed does not establish whether a driver is present or Windows permits creation.

- **Existing installation** — Keep the current provider. Run Waypoint as administrator to create, edit or remove a team. **New team** (Ctrl+N) lets you choose physical Ethernet members, the mode and a balancing algorithm. Switch independent works without a configured port group. Configure the correct port group on your switch for LACP or static teaming. Review any Internet route on the affected adapters. A change can disconnect this PC.
- **Team members** — Choose **Add adapter**, **Detach**, **Make standby** or **Make active** on an existing LBFO team. Keep at least one active member. Waypoint rechecks the team and adapter identities before applying a change. Review tags already set on a physical adapter before joining it to a team.
- **Team VLANs** — Under **Team interfaces**, choose **Add VLAN**, enter an ID from 1 through 4094 and review the change. For several tagged networks, add one interface per VLAN. Choose **Remove VLAN** on a secondary interface to remove it. Waypoint protects the primary and default team interfaces. Removing the entire team removes all its interfaces.
- **Standalone Ethernet** — **Set VLAN** replaces the adapter’s single tag through [Set-NetAdapter](https://learn.microsoft.com/en-us/powershell/module/netadapter/set-netadapter). **Clear VLAN** returns it to untagged operation. This depends on the driver reporting and accepting a VLAN ID. Changing it may restart the adapter. A switch access port normally expects untagged traffic.
- **Missing driver** — Choose **Set up LBFO**. Use only media you are authorized to use. Choose **Get from Microsoft** for around 1.1 MB of specific byte ranges from Microsoft’s [English x64 Windows Server 2022 evaluation ISO](https://www.microsoft.com/en-us/evalcenter/download-windows-server-2022), or select that exact ISO or its `sources\install.wim` locally. Waypoint pins the 20348.587 image resources, checks the unpacked files, and asks Windows to verify the signed catalogs and membership of both files. If Microsoft changes the image, this build will reject different files.
- **Review before installation** — The driver is experimental on Windows 11. Microsoft does not support this configuration on Windows client. Use a local console with a recovery plan. **Install LBFO driver** requests administrator access, verifies the files again, registers two Microsoft catalogs and a kernel driver service, then asks Windows to install the `ms_lbfo` network component. No Server files ship with Waypoint. Windows policy can block the operation. Waypoint never initiates a restart or changes signing enforcement.
- **Check last LBFO failure** reads the most recent completed LBFO entry in the last 2 MiB of each local [Windows setup log](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/setupapi-device-installation-log-entries). It shows the recorded date and numeric result when available. This check makes no changes and requires no media. A confirmed rollback also shows the Windows network configuration error when available. A missing entry leaves the cause undetermined.
- **After setup** — Check the refreshed status and restart through Windows if requested. Confirm that physical Ethernet adapters appear before creating a team. If Windows reports a partial installation or setup cannot confirm the result, check Windows’ network and driver state first. Waypoint leaves a potentially active provider in place. Removing a team leaves the provider installed.

`scripts/teaming-probe.ps1` is an optional read-only report for comparing two PCs.

### Linux

On Linux, teaming combines Ethernet adapters into one NetworkManager bond, for more bandwidth or automatic failover. NetworkManager keeps teams across restarts.

- **New team** picks the adapters, a mode and the addressing (DHCP, manual or none). Modes are LACP (802.3ad), adaptive and transmit load balancing, failover (active-backup), static XOR, round robin and broadcast. Each mode says whether it works with any switch or needs LACP or a static group on the switch.
- Each team card shows its status, total capacity and per-adapter link, speed, role and link failures from `/proc/net/bonding`. Warnings call out adapters without link, adapters outside the LACP aggregate and LACP members at different speeds.
- The bond’s carrier state takes precedence over individual link speeds. A bond with no carrier shows **Down** and no usable capacity. Unknown carrier or speed leaves capacity unavailable.
- **Edit** changes the mode, LACP rate, hash policy, primary adapter, link check interval or addressing. Separate manual IPv4 addresses with commas and include the prefix length on each. A DNS-only edit preserves the full address list and gateway. If the saved settings changed while the editor was open, reopen it before saving. **Add adapter** and **Remove** change members while the team runs. **Delete** removes the team and returns its adapters to their own connections.
- Adapters carrying the default route are marked **Internet**; adding one to a team briefly interrupts the connection.
- Bonds created outside NetworkManager appear read-only.
- An LACP bond can have physical links without a negotiated partner. **Waiting** means no member has confirmed forwarding. Only synchronized links in the active aggregate that are collecting and distributing traffic count toward capacity.

### Tagged interfaces on Linux

Open **Teaming → VLANs → Add VLAN** (Ctrl+3) or search for **VLAN interfaces** with Ctrl+K. Choose a free Ethernet adapter or an active NetworkManager bond. Put the VLAN on the bond when using LACP. Enter a VLAN ID from 1 through 4094 and select **DHCP**, **Static** with one IPv4 address and prefix, or **Link only**.

Choose **Review changes** to check the parent, tag and interface name. New profiles use manual activation. **Activate after saving** starts the profile immediately on a connected parent. The new interface has IPv6 disabled and ignores automatic routes and DNS. The existing default route stays in place. A directly connected subnet can still affect local routing.

Use **Activate**, **Stop** or **Remove VLAN** on a saved profile. Waypoint checks the saved UUID and settings again before applying a change. Move or remove dependent VLANs before deleting their parent team or moving a standalone adapter into a team. Nested and controller-managed VLANs appear read-only.

## Switches

### UniFi switches

After signing in through **Ctrl+0 → Direct**, choose **Devices** above the site list or click a site’s device count. **Ctrl+7 → UniFi devices** opens the same inventory. Filter by switch, access point or gateway. A Dream Machine identified from console hardware may have no reported management address. Search by name, model, IP address, MAC address or firmware. Use the site selector and **Online only** to narrow results. A switch can appear with **Site unconfirmed** when its console has multiple sites and UniFi did not provide a unique match. Check **Optional API sync** if some locations have no devices. The [Site Manager devices API](https://developer.ui.com/site-manager/v1.0.0/openapi.json) can return fewer devices than the portal shows.

For a manual import, choose a site or use the active Direct site. Select **Open Devices** and display Model, IP Address and MAC Address in UniFi. On Windows, leave the tab visible and select **Read open page**. The reader can also match visible model and address cells aligned in a row when the browser omits table semantics. It shows progress and the number imported or an error. Check imported addresses before using them. On either platform, you can choose **Paste device rows** and paste one device per line. Select **Import devices**. Each row needs a recognizable model such as USW Pro 48 PoE, U7 Pro or UDM Pro and a single private IPv4 address. Rows split across lines, missing model labels and virtualized rows outside the visible page can be missed.

Verify each imported address before use. Waypoint matches MAC addresses within the selected console and site. Without a MAC it can match an exact, unique name in a separate column. An **Imported IP** label identifies the source. If you have only a model and IP, select **Match IP** on the named device to assign the correct imported address. **Clear imported** undoes the assignments. Matching never relies on row order or the model alone. Imports cannot override an address already reported by the console. A successful import replaces the previous imported rows. The rows clear on a site or connection change, an inventory reload or sign-out. No background scanning is involved.

**Use in SNMP** fills the selected device address. Choose **Save site login** once for a UniFi Network site. Devices on that same account, console and site can reuse the SNMPv3 login. The device address and selected port indices stay separate. Existing per-device logins remain available as a fallback. For a shared address without a matching tunnel, verify the target and choose **Load saved**. Check the site, device and MAC before any read. Waypoint sends an SNMP request only when you start a read. An account, tunnel or target change clears a pending selection. While connected to Direct, Waypoint refreshes cloud inventory and only offers targets on the active site and selected LANs. You can import Devices rows during the connection. Manual SNMP access remains available without a UI Account.

### Cable map

Open **Switches** with Ctrl+7. On Linux, Waypoint reads NetworkManager’s [LLDP neighbor cache](https://networkmanager.dev/docs/api/latest/nmcli.html) for the local Ethernet adapters. It shows the advertised switch name or chassis ID, port ID and description, including multiple neighbors when present. Teaming also shows available port labels. The cache refreshes every 15 seconds while either page is open.

If a neighbor is missing, check the cable, whether the switch advertises LLDP and whether NetworkManager receives LLDP on that connection. Waypoint leaves LLDP settings unchanged. The advertised port ID can differ from an SNMP interface index.

### Locate a cable with SNMPv3

On Windows, open **Adapters → Find switch port**. On Linux, choose **Find with SNMPv3** beside an adapter in **Switches**, even if LLDP already identifies its neighbor. Enter the switch address and a read-only SNMPv3 account as described below, then choose **Find switch port**. Waypoint looks up only the selected adapter’s MAC on that switch. Leave **Lookup VLAN** empty for the [bridge table](https://www.rfc-editor.org/rfc/rfc4188.html). For a particular VLAN, enter its ID to use the switch’s [VLAN forwarding database](https://www.rfc-editor.org/rfc/rfc4363.html). Multiple VLANs can share a database. Waypoint checks that the mapping stayed stable and rejects a match when complete membership data excludes the selected VLAN. Review the result and start monitoring to keep it updated.

If the monitor is already running, choose **Find cable**, select a local Ethernet adapter and optionally enter a VLAN. Click **Find switch port** to check that adapter on the current switch. The monitor keeps the same authenticated session, interface list and traffic history. **Show on map** opens the matching interface in **VLANs & LACP** and highlights the requested VLAN when the live port reports it. Each match is a snapshot and expires after 30 seconds. Changing the adapter or VLAN clears it.

The SNMP account needs read access to the forwarding table and bridge port mapping. A match can identify an uplink or a team. A missing entry may have aged out, be in a different VLAN context or be unavailable on this model. Waypoint leaves static and ambiguous entries unselected.

### SNMPv3 monitor

1. Open **Switches → SNMPv3 monitor** with Ctrl+7, or search for **UniFi switch port map** with Ctrl+K. Enter one device IP address, UDP port (default 161) and a read-only SNMPv3 username. The device must expose [IF-MIB](https://www.rfc-editor.org/rfc/rfc2863.html) and `sysUpTime`.
2. For **UniFi**, enable SNMPv3 under **Settings → CyberSecure → Traffic Logging** in UniFi Network. Use the switch’s own management address and its SNMP password. [Ubiquiti specifies](https://help.ui.com/hc/en-us/articles/33502980942615-SNMP-Monitoring-in-UniFi-Network) SHA authentication and AES-128 privacy using the same password. USW Flex and Ultra switches do not support SNMP. For **Standard**, use SHA-256 and AES-128 with separate authentication and privacy fields. The selected profile is explicit.
3. **Preview port map** reads up to 512 interfaces once. Inspect the squares, table and VLANs without starting a background monitor. Choose **Monitor all ports** for live rates, or expand **Choose up to 16 interfaces to monitor** for a smaller set. You can also enter comma-separated `ifIndex` values on the setup screen. Press **Ctrl+Enter** to start and **Ctrl+R** to refresh. Polling continues every 15 seconds in the tray.
4. Click a square to see its details and traffic graph. The overview groups physical connectors using the reported names and interface types. A gap separates trailing SFP uplinks when identified. Square labels use the numbered suffix of each interface name if unique, otherwise `ifIndex`. Colors show link speed, a slash marks disabled ports and an amber dot indicates new errors or drops. Verify the name and index before identifying a physical jack. Devices vary in how they number ports.
5. The sortable table also includes logical interfaces. Search by name, alias, port number, `ifIndex` or `VLAN 10`. Filter by state or choose **Issues**. Select a row for more detail. In and Out are from the switch’s perspective.

The switch reports its name, location, description and uptime when available. Hover over the device name for more information. Optional readings include model and firmware, aggregate PoE consumption and budget, PVID, duplex, MAC, MTU and time since the link changed. Waypoint joins bridge ports to interfaces by their reported IDs and does not attribute a power supply’s usage to an individual port. Support varies by device and firmware.

### Detecting trunks, access ports and LACP

Open **VLANs & LACP** above the map or search **Switch VLANs, trunks and LACP** with Ctrl+K. Select a VLAN by ID or name. The map distinguishes tagged ports, untagged ports and ports reporting only an ingress VLAN (PVID). Click a square to see the lists of tags and untagged VLANs, the PVID and any link aggregation evidence. A port can be both a trunk and a member of an LACP group.

- **Trunk** means the switch reported at least one tagged VLAN. **Access** requires complete membership data with one untagged VLAN matching the PVID. A PVID alone leaves the port mode unknown.
- **All reported** selects trunks carrying every VLAN in the complete table returned by the switch. A custom list can have the same membership as [UniFi Allow All](https://help.ui.com/hc/en-us/articles/26136855808919-Switch-Port-VLAN-Assignment-Trunk-Access-Ports). Check UniFi Network to confirm which policy applies to newly created VLANs.
- **LAG** requires two or more distinct physical ports assigned to the same logical aggregate. A 1 Gbps port can participate in a real group. Link speed, a label, an uplink to another switch, tagged VLANs and a selected aggregator ID alone never establish membership.
- **LACP** on a row means the link is up and the switch reports protocol activity, synchronization on both sides, and local collection and distribution. The **LACP** filter also includes **LACP waiting** and **LACP down**. When the switch reports VLANs through a confirmed aggregate, the port details identify that source.

Select a group below the map to isolate its ports. **1/2 up** means only one of the two links is up. **1/2 shown** means only one of two confirmed members is in the current view. Under **VLANs & LACP**, choose **LAG** to see verified groups and members. Search for `lag 66` to filter by group ifIndex. The front panel can use a different number.

- **Slots** lists logical aggregate interfaces without a confirmed pair. This includes single-member groups and spare entries. Select a row for details. On a UniFi switch such as the USW-Pro-48-PoE, Waypoint checks the interface stack, IEEE member list and FASTPATH group table in addition to attached aggregator IDs. Some firmware exposes only interfaces like `3/1` with description `Link Aggregate 1`.
- **Issues** identifies conflicting assignments. **Check peers** means synchronized members report different LACP partner systems. **Check keys** means the operational keys disagree on one side. **Check group** means a reported parent is unverified or sources disagree. Waypoint leaves the affected links out of the group. Check the local and remote port assignments before changing any settings.

For a private IPv4 switch using the UniFi profile, **Read LAGs from UniFi** compares against [UniFi Network device details](https://developer.ui.com/network/v10.6.102/getadopteddevicedetails). Paste the managing site's Network link and a read-only Site Manager key with Network access. Waypoint uses the connector to look up that switch by IP and checks the returned device ID and MAC against its details. It discards the key after this request. The configured port groups are shown separately for up to five minutes. Only unique physical jack numbers can be highlighted. This snapshot cannot confirm live LACP or VLAN forwarding.

For a tagged VLAN such as 300, check that the trunk or aggregate shows 300 as **tagged** before adding a VLAN interface in **Teaming**. If it is **untagged**, use the regular untagged connection for that network. The switch view is read-only. Waypoint reads BRIDGE-MIB, Q-BRIDGE-MIB and IEEE8023-LAG-MIB when available. It labels configured membership separately if the current table is unavailable. Missing tables leave the associated details unknown.

Rates require consecutive valid samples. Waypoint prefers 64-bit counters and skips unreliable intervals after resets, link changes or possible wraps. A dash means a measurement is unavailable. Normal idle ports in the full view do not trigger link-down alerts.

Only one switch is monitored at a time. A detected network change, denied access or three consecutive failed polls stop the session. Waypoint only reads the switch. The login stays in memory by default. **Save login** writes the form to the system keyring immediately and verifies it by reading it back. **Save after read** waits for a successful preview, cable lookup or monitoring read. A manual entry uses the original single slot, separate from inventory switches. **Load saved** fills the form for review. **Forget saved** removes the keyring entry. **Forget site login** removes the shared site entry and the selected device’s old entry if present. Switch passphrases stay out of ordinary settings and diagnostic summaries.

## IPMI

1. Open **IPMI** with **Ctrl+9**. Enter the management controller’s hostname or IP address, UDP port (default 623), username and password. Use the BMC address even when the server’s operating system is off.
2. Keep **Suite 17** (SHA-256 and AES-128) when supported. For older controllers, select **Suite 3** (SHA-1 and AES-128) explicitly. Waypoint requires encrypted IPMI 2.0 LAN sessions and never downgrades automatically.
3. Optionally choose **Save this server** and **Store password in system keyring**. Choose **Connect** or press **Ctrl+Enter**. Connecting reads the controller. Waypoint saves details only after a successful read.
4. Use **Overview**, **Sensors**, **Events** and **Inventory** (Alt+1 through Alt+4) for chassis power and faults, sensor readings, recent system events and board or product details. The controller determines which readings are available. Use **Ctrl+R** to refresh. Optional 30-second polling runs on Overview and Sensors while the page is active and focused.

**Power and identify** require operator access and a current chassis reading with a controller ID. Choose power on, graceful shutdown, force off, hard reset, power cycle or a 15-second identify light. Check the target in the confirmation dialog. Force off, reset and cycle also require typing the management address. These actions can interrupt service or lose unsaved data. The component rechecks controller identity and power state before sending the request. If the outcome is uncertain, verify the server state before acting again. Waypoint never automatically repeats a power action.

**Disconnect** ends the session. Waypoint also disconnects after 15 minutes without input on the IPMI page or a detected network change. Saved server names, addresses, usernames, cipher choices and controller IDs live in `ipmi-servers.json`. Use **Load password** or **Forget password** for a saved server. Passwords stay out of these files and process arguments. The included [IPMI client](https://pkg.go.dev/github.com/bougou/go-ipmi/pkg/client) runs on demand. No separate IPMI CLI is required.

## Diagnostics

**Connection** shows recent health checks and a manual speed test. The test uses Cloudflare’s speed endpoints, downloading up to 50 MB and uploading 20 MB. Waypoint rejects unsuccessful HTTP responses and discards a run if it detects a network change.

### Check a destination

Open **Diagnostics → Destination** with Ctrl+8. Enter one hostname or IP address. Supply a TCP port (default 443) to check the service or leave the port blank for a route-only check. Press Enter or **Check destination**. Ctrl+R reruns the check.

- The system resolver returns up to six distinct unicast addresses for testing. An IP literal skips DNS. For each address Waypoint asks the kernel for the selected route, interface, source address and gateway.
- An optional required Tailscale account is checked before name resolution and again before results are accepted. Selecting an account suggests `Tailscale` on Windows or `tailscale0` on Linux. The interface requirement applies to TCP. DNS uses the system resolver.
- If the path uses the wrong interface, Waypoint skips the TCP connection. With an interface requirement, it binds to that interface on Linux or the matching local source address on Windows. Windows routing policy can change after this check. The TCP timeout is three seconds. A successful result confirms a TCP handshake only. Waypoint sends no application data. A timeout cannot by itself identify a firewall or an offline host.
- Ctrl+S saves or removes a destination. Up to 32 saved entries appear in the tray. They include the host, port and optional interface and account details in `destinations.json` in the configuration directory. The last 20 results stay in memory. **What changed?** compares with the last success for the same target. Preview the summary before copying it. It omits hostnames, addresses, ports, interfaces and account names.

## Tray and notifications

Windows uses a native notification area icon. Linux uses a StatusNotifierItem. The tray shows connection status and can open Tailscale switch confirmations, run saved destination checks, start health checks and open or quit Waypoint. On Linux it also toggles NetworkManager VPNs. **Close to tray** keeps the app running when you close its window. Without an available tray, closing the window quits. On Wayland, hiding minimizes the window and the compositor controls whether Waypoint can restore it.

**Start at login** launches Waypoint with `--hidden`. Windows uses the current user’s Run registry key. Linux writes `~/.config/autostart/waypoint.desktop`. Turn this setting off before moving the app, then enable it from the new location.

## Keyboard

Ctrl+N opens the new team form on both platforms. VPN profile shortcuts and the team dialog’s adapter and mode shortcuts apply to Linux.

| Keys | Action |
| --- | --- |
| Ctrl K | Search and run commands |
| ? | Shortcut sheet |
| G then H, V, T or D / Ctrl 1–5 | Home, VPNs, Teaming, Diagnostics, Settings |
| Ctrl 6 / Ctrl 7 / Ctrl 8 | Tailscale, Switches, Check destination |
| Ctrl 9 | IPMI servers |
| Ctrl 0 | UniFi Teleport |
| Alt 1–4 | IPMI overview, sensors, events, inventory |
| Ctrl S | Save or remove the current destination |
| Ctrl Enter | Connect from the IPMI form or start monitoring from the SNMPv3 form |
| Ctrl , | Settings |
| / | Filter VPNs |
| J K or ↑ ↓ | Move through the VPN list |
| Enter | Open the selected VPN |
| Space | Connect or disconnect the selected VPN |
| Ctrl Z | Undo the last VPN change |
| Ctrl Shift D | Disconnect all VPNs |
| Ctrl N | New team (on Teaming) |
| J K, E, Delete | Select, edit or delete a Linux team |
| Alt 1–9, Alt ↑ ↓, Ctrl Enter | Pick adapters, change mode, create or save in the team dialog |
| R | Run checks |
| Ctrl R | Refresh the active page or rerun a destination check |
| Esc | Close an overlay, clear a filter or go back |
| Ctrl W | Hide to tray |
| Ctrl Q | Quit |

## Settings

Settings live in `settings.conf` under `%APPDATA%\Astra\Waypoint\config` on Windows or `~/.config/waypoint` on Linux. They cover start at login, close to tray, notifications, the check interval (manual, 30 seconds, 1 minute or 5 minutes) and the public IP lookup. The Integrations section reports which optional tools are installed.

## Runtime dependencies

**Windows** requires a graphical session with OpenGL support. Waypoint uses system ping and curl for optional checks. Install Tailscale for account switching. Windows handles its own VPN profiles.

**Linux** requires a graphical session with OpenGL and X11 or Wayland, D-Bus, iproute2, iputils-ping, getent and coreutils. NetworkManager with nmcli supplies VPNs, teaming, Wi-Fi details and the LLDP cache. The link graph and connection checks still work without NetworkManager.

Optional integrations include curl for the public IP lookup and speed test, nm-connection-editor, zenity or kdialog for picking files, a StatusNotifierItem tray host, the Tailscale CLI and daemon, and WiFiman Desktop for invitations and browser-based Teleport sign-in. SNMPv3 reads use the bundled Rust client. Saving switch credentials requires a working system keyring.

## Vault sandbox (developer only)

In a developer build with the `dev-vault` feature, start with `--dev-vault` or `WAYPOINT_DEV_VAULT=1` to show the vault sandbox at the bottom of the sidebar. It is an independent test area for the embedded Astra libraries and generates synthetic profiles only; it never receives NetworkManager credentials. Unlock with Enter, add a sample with Ctrl+N, search with Ctrl+F and lock with Esc or Ctrl+L. It locks after five minutes of inactivity.

The SQLite file lives in the per-user local data directory, `~/.local/share/waypoint/profiles.sqlite3` on Linux. The keyring entry uses service `waypoint.local.v1` and account `desktop`. Losing that entry makes existing ciphertext unrecoverable. An inaccessible vault fails closed. Deletion removes the database row and cannot revoke a remote session or erase backups.

The Rust library stores a profile in one atomic SQLite statement. Each field uses Astra's single-shot AES-256-GCM API with a fresh random nonce. The expected site ID, resource type, version label and field name are authenticated. A separately authenticated marker checks the OS key on reopen. IDs, row count and lengths remain visible. A full rollback, deletion, or compromise of the logged-in OS account is outside this protection. Secret wrappers redact Debug output and wipe their owned allocations on drop. This does not cover UI text, driver copies or memory dumps.

The private vendor directory contains unmodified source and manifests for astra-kms-core and astra-kms-streaming from AstraRMM/kms at a84b1b6a4d341f123e3cf5a58bd23d69a53dc5d6, the upstream Apache license and a workspace manifest reduced to those two members. Keep this build private and synthetic pending library qualification and release approval.

## Fonts

Inter 4.1 and JetBrains Mono 2.304 are bundled under `assets/fonts` with their SIL Open Font License texts. A system Noto Sans CJK or Droid Sans Fallback font is used for CJK profile names when present.

## Build on a dedicated machine

Use the pinned Rust toolchain, Go 1.27.4 or later, Python 3.9 or later and CMake. Run from the repository root. The packaging script builds the app and its platform helpers, includes dependency notices, checks the versioned archive and writes it and a SHA-256 file to `target/`. Override the output directory with `--out`. Use `--compact` for smaller archives. The compact Windows build needs 7-Zip on the build machine. Windows packaging verifies the official [Wintun](https://www.wintun.net/) 0.14.1 archive. Set `WAYPOINT_WINTUN_ZIP` to its local path for an offline build. The package binds the Tailscale and Teleport helpers by SHA-256. For development, build tools/waypoint-tailnets into the app folder and set WAYPOINT_TAILNETS_SHA256 to its hex digest before compiling Rust. To use Direct with a development build, build the helper in `tools/waypoint-teleport`, put it beside the debug binary and set `WAYPOINT_TELEPORT_SHA256` to its SHA-256 hex digest when compiling the Rust app.

- **Windows x64** — Install Visual Studio C++ Build Tools, a Windows SDK and NASM for a native MSVC build. Run `python scripts/build-desktop.py windows`. To cross-compile from Linux, install MinGW-w64 with windres and NASM, add the target with `rustup target add x86_64-pc-windows-gnu`, then run `python3 scripts/build-desktop.py windows`.
- **Linux x64** — Install a C compiler, pkg-config and D-Bus development headers. Run `python3 scripts/build-desktop.py linux`.
- **Development** — Use `cargo run --locked`. To use IPMI in a debug build, run `go build -mod=readonly -o ../../target/debug/waypoint-ipmi .` from `tools/waypoint-ipmi` first. Append `.exe` on Windows and adjust the destination if using a custom Cargo target directory. The helper must sit beside the app executable. For Windows LBFO installation, use the packaging script. It builds `tools/waypoint-lbfo` first and binds the helper SHA-256 to the Rust executable. Unpackaged builds without this digest keep installation disabled.

## Verification

Local development checks use `cargo fmt --check -p waypoint`, `cargo build --locked`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked`. In `tools/waypoint-tailnets`, `tools/waypoint-teleport`, `tools/waypoint-ipmi` and `tools/waypoint-lbfo` run `go test -mod=readonly ./...`, `go vet ./...` and `go mod verify`. The ignored integration cases need the dedicated fixtures below.

The Teleport tests use simulated sign-in and MFA responses, a local broker exchange, authenticated STUN and two real WireGuard peers. To include Linux adapter and cleanup checks, set `WAYPOINT_LAB_IMAGE` to a local Docker image with iproute2 and run `bash scripts/teleport-tun-check.sh`. The script requires Docker and a TUN device. Its container has a separate, offline network namespace. No UI Account or physical gateway is involved.

Run `scripts/windows-teaming-check.ps1` and `scripts/wifiman-check.ps1` with PowerShell for simulated Windows command and accessibility checks. These tests leave real adapters and tunnels alone. The LBFO helper tests use a fake host for installation and rollback. Optional media verification runs with `WAYPOINT_CHECK_MICROSOFT_MEDIA=1 go test -mod=readonly -count=1 .` in `tools/waypoint-lbfo`. Set `WAYPOINT_WIM` to the original ISO or WIM path to use a local image. This test reads media into a temporary directory without installing anything.

Run `bash verify.sh` **only on a disposable Ubuntu VM**. It installs packages and changes NetworkManager configuration on that VM. Use a clean machine without NetworkManager installed.

- `smoke.sh` drives an Xvfb desktop, private D-Bus session, temporary Secret Service, simulated NetworkManager and Tailscale profiles, and a loopback TCP service. It covers tray and keyboard operations, account confirmation and cancellation, saved destinations, teaming, compact layouts and the developer vault.
- `scripts/snmp-check.sh` starts three Net-SNMP agents on loopback. The checks exercise standard and UniFi authentication, real counter changes, missing indices and learned versus static bridge entries. `scripts/unifi-agent.py` supplies 48 simulated copper ports and four uplinks with tagged and untagged memberships, LACP states, link changes, errors and PoE readings. A second switch layout omits the IEEE attached aggregator column and exposes alternate member tables and logical group slots. Tests cover full and selected-port polls, VLAN-specific MAC lookups, single switch uplinks, conflicting LACP peers and keys, and a confirmed two-port 1 Gbps group.
- `scripts/ipmi-check.sh` uses an OpenIPMI simulator on loopback in a separate network namespace. It checks real encrypted status, sensor, event and inventory reads and switches the simulated chassis off and on. Its only attached process is a test sleep process.
- `scripts/monitor-check.sh` requires an isolated network namespace with only loopback. It injects command failures, delayed replies, route and profile changes and an HTTP 503 response.
- `teaming-nm-check.sh` uses real NetworkManager profiles and disposable virtual Ethernet pairs. It checks multiple addresses, DNS changes and MAC-bound ports. With the WireGuard and dummy kernel drivers it verifies switch failure, recovery and Undo using temporary profiles without peers. It checks tagged traffic on VLAN 300, stale VLAN edits and protection of parent devices. With kernel bonding available it exercises a full bond lifecycle, a no-carrier group and VLAN 300 over a negotiated two-link LACP pair. A separate unprivileged read checks aggregate status. Without bonding it checks creation rollback. When `lldpd` is installed and stopped, the script also sends a test announcement on the peer end of one virtual cable and checks the reported port.

## Release packages and updates

See [release instructions](distribution/README.md) for DEB, RPM and Windows Setup builds. In this checkout use `.` as the source directory. Portable and installer builds exclude the developer vault. With a release site configured at build time, Settings checks for updates every six hours, shows the changes and lets you defer the reminder. Signed channels require the release fingerprint at build time and GnuPG plus curl at runtime. Older announcements are rejected after accepting a newer signed version. Waypoint never installs updates itself. Local test builds skip online update checks. Waypoint's own code is [MIT licensed](LICENSE). Third-party files keep their respective terms.

## Release criteria

Keep 1.0 gated on native Windows and Linux install, upgrade, rollback and uninstall tests, real interface changes and sleep recovery, physical radio and switch validation, live route isolation between overlapping accounts, signing with release keys and independent review. Test a previous build only with a compatible pre-migration configuration. Schedule the 72-hour soak separately.

On a disposable Linux X11 session use scripts/measure-desktop.sh with WAYPOINT_DISPOSABLE_VM=1 and the extracted executable path. It measures window visibility and 10 seconds of idle application process CPU and memory with automatic checks disabled. Record renderer, hardware, and helper load separately. Goals are under 300 ms to visible, 16 ms interaction, 50 ms navigation and 10k search, 100 MiB idle RSS and 1% of one core. Track cold launches separately from repeated starts.
