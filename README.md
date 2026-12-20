# Waypoint

**Network diagnostics and remote access for Windows and Linux.** Check which route a server uses, follow a cable to its switch port, or reach a Proxmox node through a specific Tailscale account.

[Quick start](#quick-start) · [Visual tour](docs/tour.md) · [Picture guide](GUIDE.md) · [Troubleshooting](docs/troubleshooting.md) · [Build from source](REFERENCE.md#build-on-a-dedicated-machine)

![Waypoint showing the Studio-48 switch, a warning on port 7, two aggregated uplinks and live interface counters](docs/images/ports.png)

*Switches · 52 physical ports on a simulated switch. The amber dot on port 7 flags a change in its counters. Select the port to inspect its traffic.*

> [!IMPORTANT]
> **Preview software** · Windows x64 and Linux x64. The source on this branch is 0.3.1. Screenshots show the 0.3.12 preview, which adds Mark VII monitoring. Preview builds are unsigned.

## Quick start

1. **Extract the complete package** into a new folder. Quit any running copy with **Ctrl+Q** first. Keep the helpers beside the application.
2. **Launch Waypoint.** On Windows, open the versioned Waypoint executable. On Linux, run `./waypoint` from the extracted folder in a graphical session. Check the [runtime requirements](REFERENCE.md#runtime-dependencies) if it fails to open.
3. **Establish a baseline.** On **Home**, choose **Run checks**. Look at Internet, Gateway and Resolver separately. No VPN account or switch login is required.
4. **Check a server.** Press **Ctrl+8**, enter a hostname or IP you manage and leave the port blank to inspect the route. Add the service port to test whether it accepts TCP connections.

Press **Ctrl+K** to find a page, site or command. Press **?** for [keyboard shortcuts](REFERENCE.md#keyboard).

## Choose a workflow

| I want to… | Start here | What to look for |
| --- | --- | --- |
| Reach a private server | [Tailscale](GUIDE.md#remote-access) | Account, subnet router and service port |
| Connect to a UniFi site | [Teleport](GUIDE.md#remote-access) | Site identity, advertised LANs and local overlaps |
| Find a cable | [Switches](GUIDE.md#switches-and-cables) | Port, interface alias and VLAN membership |
| Check a bond or trunk | [Teaming & VLANs](GUIDE.md#switches-and-cables) | Local members and switch-side aggregation |
| Investigate a dropout | [Wi-Fi and Monitoring](GUIDE.md#check-a-connection) | Signal changes, gateway replies and outage times |
| Inspect server hardware | [IPMI](GUIDE.md#remote-access) | Sensors, event log and power state |
| Manage saved connections | [VPNs](GUIDE.md#remote-access) | OS profile, active connection and destination route |

## Operations and development

- [Platform support](REFERENCE.md#get-started) · [Credential storage and app lock](docs/troubleshooting.md#protect-local-data) · [Mark VII health](docs/mark-vii-usb.md)
- [Build instructions](REFERENCE.md#build-on-a-dedicated-machine) · [Verification](REFERENCE.md#verification) · [Packaging and updates](distribution/README.md)

Waypoint code is available under the [MIT license](LICENSE). Bundled dependencies retain their own licenses.
