# Waypoint

**Network diagnostics and remote access for Windows and Linux.** Check which route a server uses, follow a cable to its switch port, or reach a Proxmox node through a specific Tailscale account.

[Quick start](#quick-start) · [Visual tour](docs/tour.md) · [Operator guide](GUIDE.md) · [Troubleshooting](docs/troubleshooting.md) · [Build from source](GUIDE.md#build-on-a-dedicated-machine)

![Waypoint showing the Studio-48 switch, a warning on port 7, two aggregated uplinks and live interface counters](docs/images/ports.png)

*Switches · 52 physical ports on a simulated switch. The amber dot on port 7 flags a change in its counters. Select the port to inspect its traffic.*

> [!IMPORTANT]
> **0.3.33** · Windows x64 and Linux x64. See [release notes](distribution/notes/0.3.33.txt), [release checks](GUIDE.md#release-criteria) and [0.3.26 review notes](docs/0.3.26-review.md).

## Quick start

1. **On Windows, run Setup** to install or update your Start menu copy. Approve closing Waypoint when prompted. If Setup asks you to quit manually, use **Ctrl+Q** or **Quit** in the tray, then choose **Retry**. If Setup reports files still in use, click **OK**, close the helpers and run Setup again. For portable builds, extract the complete package to a new folder and keep the helpers beside the app. Quit the old copy first on Linux.
2. **Launch Waypoint.** On Windows, open `Waypoint.exe` from the Start menu (or `Waypoint-0.3.33.exe` for portable builds). On Linux, run `./waypoint` from the extracted folder in a graphical session. Check the [runtime requirements](GUIDE.md#runtime-dependencies) if it fails to open.
3. **Establish a baseline.** On **Home**, choose **Run checks**. Look at Internet, Gateway and Resolver separately. No VPN account or switch login is required.
4. **Check a server.** Press **Ctrl+8**, enter a hostname or IP you manage and leave the port blank to inspect the route. Add the service port to test whether it accepts TCP connections.

Press **Ctrl+K** to find a page, site or command. Press **?** for [keyboard shortcuts](GUIDE.md#keyboard).

## Choose a workflow

| I want to… | Start here | What to look for |
| --- | --- | --- |
| Reach a private server | [Tailscale](GUIDE.md#proxmox-and-routed-hosts) | Account, subnet router and service port |
| Connect to a UniFi site | [Teleport](GUIDE.md#unifi-teleport) | Site identity, advertised LANs and local overlaps |
| Find a cable | [Switches](GUIDE.md#locate-a-cable-with-snmpv3) | Port, interface alias and VLAN membership |
| Check a bond or trunk | [Teaming & VLANs](GUIDE.md#teaming) | Local members and switch-side aggregation |
| Investigate a dropout | [Wi-Fi and Monitoring](docs/tour.md#wi-fi-and-monitoring) | Signal changes, gateway replies and outage times |
| Inspect server hardware | [IPMI](GUIDE.md#ipmi) | Sensors, event log and power state |
| Manage saved connections | [VPNs](GUIDE.md#vpns) | OS profile, active connection and destination route |

### Which path will my application use?

A Tailscale account can reach a private host while your browser still uses the ordinary system route. For a Proxmox node, select the account in **Simultaneous accounts**, enter the node's private address and choose **Ping host**. Then try the **Proxmox** shortcut on TCP 8006. Use **Diagnostics → Destination** to compare the OS route.

[Account-specific access and Windows host routes →](GUIDE.md#proxmox-and-routed-hosts)

### What changed on the switch?

![VLAN and LACP view showing four trunks, three VLANs and one forwarding LACP group](docs/images/vlans.png)

The same switch reports four trunks and one forwarding LACP group. Port 1 carries tagged VLANs 20 and 300 with PVID 10. Choose **VLANs & LACP** to compare other ports, then return to **Traffic** to check for rising errors.

[How Waypoint interprets VLAN and aggregation data →](GUIDE.md#detecting-trunks-access-ports-and-lacp)

## Operations and development

- [Platform support](GUIDE.md#get-started) · [Credential storage and app lock](docs/troubleshooting.md#protect-local-data) · [Mark VII health](docs/mark-vii-usb.md)
- [Build instructions](GUIDE.md#build-on-a-dedicated-machine) · [Verification](GUIDE.md#verification) · [Packaging and updates](distribution/README.md)

Waypoint code is available under the [MIT license](LICENSE). Bundled dependencies retain their own licenses.
