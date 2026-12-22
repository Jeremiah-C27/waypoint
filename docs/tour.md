# A visual tour of Waypoint

[Quick start](../README.md) · [Operator guide](../GUIDE.md) · [Troubleshooting](troubleshooting.md)

These screenshots show an earlier Waypoint Windows build running under Wine in an isolated lab (current version: **0.3.33**). The switch uses synthetic data. Offline indicators, missing adapters and empty account lists reflect the lab environment. Select any image for a larger view.

[Home](#home-and-search) · [VPNs](#vpn-access) · [Ethernet](#ethernet) · [Switches](#switches) · [IPMI](#ipmi) · [Wi-Fi](#wi-fi-and-monitoring) · [Diagnostics](#diagnostics-and-settings)

## Home and search

**Home** separates Internet reachability, gateway replies and DNS resolution. The throughput chart measures traffic already passing through the interface. Choose a shorter sample interval to see brief bursts or a longer range to see trends.

![Home with separate reachability checks and throughput sampling controls](images/home.png)

Press **Ctrl+K**, type part of a command and press **Enter**. Use **Esc** to return without running it.

![Command palette with Run checks selected and shortcuts along the right edge](images/search.png)

## VPN access

**VPNs** groups access methods. Windows opens its own VPN settings for saved profiles. On Linux, Waypoint can activate NetworkManager profiles directly.

![VPNs with Windows settings, Tailscale, Teleport and destination actions](images/vpn.png)

**Tailscale → Simultaneous accounts** keeps separate accounts active. Give each a recognizable label, choose **Add account**, then **Sign in**. Verify the displayed network before opening a private host. Use **System client** to manage the installed client instead.

![Simultaneous accounts with an account label field and Add account button](images/parallel.png)

**UniFi Teleport** supports Direct sign-in via your UI Account or a Teleport invitation link. After signing in, review the site and the private networks you intend to reach. Check for local subnet overlap before connecting.

![UniFi Teleport Direct sign-in view](images/teleport.png)

[VPN profiles](../GUIDE.md#vpns) · [Tailscale routing](../GUIDE.md#proxmox-and-routed-hosts) · [UniFi discovery](../GUIDE.md#finding-all-your-sites-and-switches)

## Ethernet

Use **Adapters** to identify the link, speed and addresses of the physical interface before changing its configuration. An empty list means Waypoint has no adapters to display in this session.

![Adapters showing the empty state and Windows Network Connections shortcut](images/adapters.png)

**Teaming & VLANs** reads the current operating system configuration. If the read fails, resolve that first. Verify the matching switch configuration and arrange local console access before any change that could interrupt the management link.

![Teaming showing the Windows configuration read failure and Try again action](images/teaming.png)

[Windows teaming](../GUIDE.md#windows) · [Linux VLANs](../GUIDE.md#tagged-interfaces-on-linux)

## Switches

Choose the correct SNMPv3 profile, enter the switch management address and use a read-only account. **Preview port map** gives a snapshot. **Monitor all ports** gathers successive readings for rates.

![Switch monitor showing the Standard and UniFi profiles and preview action](images/switches.png)

Start with the amber dot on **port 7**. The Front desk link is up at 1 Gb/s, yet its counters show errors. Watch whether the count increases. A historical total alone cannot tell you whether the fault is ongoing.

![Traffic view with port 7 highlighted in the table and ports 49 and 50 grouped](images/ports.png)

Switch to **VLANs & LACP**. Compare the tagged membership of **Lobby AP** with **Reception**. Both have PVID 10. Only the first carries the additional tagged networks. The uplink group on ports 49 and 50 is a separate property.

![Lobby AP shown as a trunk with tagged VLANs 20 and 300 and Reception as an access port](images/vlans.png)

[Port monitoring](../GUIDE.md#snmpv3-monitor) · [Cable lookup](../GUIDE.md#locate-a-cable-with-snmpv3)

## IPMI

Use the server's management controller address. Connect to read sensors, events and inventory. Confirm the identity of the machine before using any power action. **Alt+1** through **Alt+4** switch between views.

![IPMI management address, authentication and optional saved server settings](images/ipmi.png)

[IPMI reference](../GUIDE.md#ipmi)

## Wi-Fi and Monitoring

**Wi-Fi** displays local wireless measurements when the driver provides them. The optional Mark VII panel has separate Overview, Interfaces, Connection quality and Diagnostics tabs. Connection quality reflects checks from the PC. [Learn how to interpret the readings](mark-vii-usb.md).

![Wi-Fi tabs and the waiting state for a USB Ethernet connection](images/wifi.png)

Use **Monitoring** to compare an outage with recent traffic and health checks. Choose a time range and review the event times, shown in local time. A gap means there was no completed measurement. Enable **Save locally** if you need history after quitting.

![Monitoring with one, six and twenty-four hour ranges and an outage event](images/monitoring.png)

## Diagnostics and Settings

**Diagnostics → Connection** shows the individual results behind the Home verdict. Use **Destination** for the route to one server. A manual speed test transfers data, so check the connection cost before running it.

![Connection checks, speed test controls and timestamped diagnostic history](images/diagnostics.png)

**Settings** shows the exact executable path, sign-in behavior and tray preferences. Review [local data protection](troubleshooting.md#protect-local-data) before migrating inventory.

![Settings with app lock, inventory protection, recovery and running version](images/settings.png)

[Destination checks](../GUIDE.md#check-a-destination) · [Keyboard reference](../GUIDE.md#keyboard)
