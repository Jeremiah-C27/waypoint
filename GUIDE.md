# Waypoint in pictures

<p>Extract the whole archive. Open Waypoint. Pick a task below or press <kbd>Ctrl</kbd> + <kbd>K</kbd> in the app to find a command.</p>

<p><em>Windows 0.3.12 preview · Offline lab with a simulated switch · Linux controls may differ</em></p>

## Check a connection

<details open>
<summary><strong>Which route does my server use?</strong></summary>
<ol>
<li>Press <kbd>Ctrl</kbd> + <kbd>8</kbd>. Enter the server name or IP.</li>
<li>Clear <strong>TCP port</strong> for the route alone. Enter a port to test the service too.</li>
<li>Choose <strong>Check destination</strong>. Look for the outgoing interface and gateway.</li>
</ol>
<img src="docs/images/destination.png" alt="Destination form with the server field on the left and TCP port on the right">
</details>

<details>
<summary><strong>Is my internet down?</strong></summary>
<p>On <strong>Home</strong>, click <strong>Run checks</strong>. If Internet passes but Resolver fails, check DNS. Some gateways ignore ping.</p>
<img src="docs/images/home.png" alt="Home showing separate Internet, Gateway and Resolver results">
</details>

<details>
<summary><strong>When did the connection drop?</strong></summary>
<p>Open <strong>Monitoring</strong>. Pick a time range and check <strong>Events</strong> for the outage and recovery times in UTC.</p>
<img src="docs/images/monitoring.png" alt="Monitoring time ranges above an Internet offline event">
</details>

<details>
<summary><strong>Check Wi-Fi signal</strong></summary>
<p>Open <strong>Wi-Fi → Overview</strong>. Stay on the page to collect samples. For the optional Mark VII preview, connect USB and choose <strong>Pair device</strong>.</p>
<img src="docs/images/wifi.png" alt="Wi-Fi Overview waiting for a USB adapter and a connected radio">
</details>

## Remote access

<details>
<summary><strong>Reach Proxmox through Tailscale</strong></summary>
<ol>
<li>Open <strong>Tailscale → Simultaneous accounts</strong>. Enter a label, choose <strong>Add account</strong>, then <strong>Sign in</strong>.</li>
<li>Select the account that routes the private subnet. Enter the node IP and choose <strong>Ping host</strong>.</li>
<li>Choose <strong>Proxmox</strong> on port 8006, then <strong>Create shortcut → Open</strong>.</li>
</ol>
<img src="docs/images/parallel.png" alt="Simultaneous accounts with the account label and Add account controls">
</details>

<details>
<summary><strong>Connect to a UniFi site</strong></summary>
<p>Open <strong>UniFi Teleport → Direct</strong>. Sign in, choose <strong>Review</strong> beside your site, then select its private networks and <strong>Connect</strong>. Skip overlapping networks.</p>
<img src="docs/images/teleport.png" alt="Direct sign-in and the optional WiFiman tab">
</details>

<details>
<summary><strong>Use a saved VPN</strong></summary>
<p>Open <strong>VPNs</strong>. On Windows choose <strong>Open VPN settings</strong>. On Linux select a NetworkManager profile and connect.</p>
<img src="docs/images/vpn.png" alt="VPN page with the Windows settings button above Tailscale and Teleport">
</details>

<details>
<summary><strong>Read server sensors</strong></summary>
<p>Press <kbd>Ctrl</kbd> + <kbd>9</kbd>. Enter the management controller address and login. Choose <strong>Connect</strong>, then <strong>Sensors</strong>.</p>
<img src="docs/images/ipmi.png" alt="IPMI connection form for the server management controller">
</details>

## Switches and cables

<details>
<summary><strong>Load the port map</strong></summary>
<p>Open <strong>Switches</strong>. Choose <strong>Standard</strong> or <strong>UniFi</strong>. Enter the switch IP and read-only SNMPv3 credentials. Choose <strong>Preview port map</strong> for a snapshot or <strong>Monitor all ports</strong> for live rates.</p>
<img src="docs/images/switches.png" alt="SNMPv3 form with Preview port map and Monitor all ports">
</details>

<details>
<summary><strong>Find my cable or inspect a port</strong></summary>
<p>While monitoring, choose <strong>Find cable</strong>, select your Ethernet adapter and click <strong>Find switch port</strong>. Click a port square to inspect it. The amber dot on port 7 marks new errors or drops.</p>
<img src="docs/images/ports.png" alt="Find cable above the port map and an amber warning on port 7">
</details>

<details>
<summary><strong>Check VLANs and aggregated links</strong></summary>
<p>Choose <strong>VLANs &amp; LACP</strong>. Pick a VLAN to highlight its ports or choose <strong>LAG</strong> to see grouped links. Here, port 1 carries tagged VLANs 20 and 300.</p>
<img src="docs/images/vlans.png" alt="VLAN table showing tagged networks and trunk membership">
</details>

<details>
<summary><strong>Review an Ethernet team</strong></summary>
<p>Open <strong>Teaming &amp; VLANs → Refresh</strong>. Check the adapters and switch configuration before choosing <strong>New team</strong>. Work locally because changes can disconnect you.</p>
<img src="docs/images/teaming.png" alt="Teaming page with New team and a retry option when Windows configuration is unavailable">
</details>

## Settings

<details>
<summary><strong>Make the right version open at sign-in</strong></summary>
<p>Open <strong>Settings → General</strong>. Check the running file path. Enable <strong>Start at login</strong> or choose <strong>Use this copy</strong> if another version is registered.</p>
<img src="docs/images/settings.png" alt="General settings with the running version, file path and startup switch">
</details>

[More screenshots](docs/tour.md) · [Troubleshooting](docs/troubleshooting.md) · [Technical reference](REFERENCE.md)
