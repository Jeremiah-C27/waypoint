# Troubleshooting Waypoint

[Quick start](../README.md) · [Visual tour](tour.md) · [Picture guide](../GUIDE.md)

## The wrong version opens

Quit with **Ctrl+Q**. Closing the window can leave a copy running in the tray. Extract the entire archive into a fresh folder and launch the versioned executable. Compare the sidebar version and the path under **Settings → General**. Select **Use this copy** if the sign-in command points to a different folder.

## A private server works in Waypoint but fails in another app

1. In **Tailscale → Simultaneous accounts**, check the selected account and subnet. **Ping host** checks the destination. A peer ping only checks the path to the Tailscale peer.
2. Press **Ctrl+8**. Check the same IP with the port blank. Compare the selected interface and gateway with the expected route. Overlapping office and home subnets can send traffic to different machines.
3. Test the actual service port. ICMP can be blocked even when TCP works. For Proxmox, try the account's HTTPS shortcut on port 8006. If the certificate name differs, use the trusted hostname that matches the certificate.
4. If another Windows program needs the original address, review the [experimental single-host route limits](../REFERENCE.md#proxmox-and-routed-hosts) first. A route applies to one node. Remove it when finished.

**Settings → Repair Waypoint networking** closes temporary links across accounts. This can interrupt other work. Use it only after checking which links are active.

## A UniFi site has no networks or switches

Compare the VPN and account directory counts. A console name can arrive without its LAN list. Verify the exact site in UniFi Network, including the server type and site path. Use the [inventory guide](../REFERENCE.md#background-inventory) to check available sources. Only enter a subnet you have confirmed belongs to that site.

## A switch shows blanks or a surprising port count

**Preview port map** takes one reading. Use **Monitor all ports** and wait for another sample to calculate rates. The table can include logical interfaces alongside physical ports. Missing VLAN or LACP fields mean the switch supplied insufficient evidence. Check [how membership is determined](../REFERENCE.md#detecting-trunks-access-ports-and-lacp) before changing a team.

## Only one radio shows signal

> Mark VII monitoring requires the 0.3.12 Windows preview. The 0.3.1 source build does not include it.

A connected client interface can report its link signal. An idle radio or access point may still have useful packet and byte counters. In **Wi-Fi → Interfaces**, wait for two samples. See [Mark VII health](mark-vii-usb.md) for gaps, resets and reporting intervals.

## Protect local data

- Saved credentials rely on Windows Credential Manager or Linux Secret Service. Use the same OS account and unlock the keyring before retrying a saved login.
- **Encrypt with OS keyring** migrates supported local inventory and profile files. Back up data securely and close other copies first. Migration is one-way. Preserve the original keyring and avoid opening migrated files with older builds.
- [App lock](../src/app/lock/README.md) hides the interface while monitoring and tunnels continue. Lock the OS session when leaving the computer.

## Report a problem

Include the sidebar version, OS, page, last successful action, expected result and exact error. Say whether the problem follows a network change, sleep or a restart. Review **Settings → Copy diagnostic summary** before sharing. Remove customer identifiers, addresses and account details from screenshots. Keep passwords, keys, tokens and profile folders private.
