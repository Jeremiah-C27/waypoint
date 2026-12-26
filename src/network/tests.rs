use super::*;

const A: &str = "01234567-89ab-cdef-0123-456789abcdef";
const B: &str = "11111111-2222-3333-4444-555555555555";

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[test]
fn child_timeout_is_reported_consistently_to_clients() {
    let result = finish("tailscale", Err(io::ErrorKind::TimedOut.into())).unwrap();
    assert_eq!(result.code, Some(124));
    assert_eq!(
        result.success("tailscale"),
        Err(RunError::Failed("tailscale timed out".to_owned()))
    );
}

#[test]
fn uuid_validation_rejects_bad_ids() {
    assert!(valid_uuid(A));
    assert!(valid_uuid("01234567-89AB-CDEF-0123-456789ABCDEF"));
    for bad in [
        "",
        "01234567-89ab-cdef-0123-456789abcde",
        "01234567-89ab-cdef-0123-456789abcdeff",
        "0123456789ab-cdef-0123-456789abcdef-",
        "g1234567-89ab-cdef-0123-456789abcdef",
        "-w 1 connection delete 0123-4567-89ab",
        "01234567-89ab-cdef-0123 456789abcdef",
    ] {
        assert!(!valid_uuid(bad), "{bad}");
    }
}

#[test]
fn commands_refuse_invalid_ids_before_running() {
    let invalid = Outcome::Failed("Invalid profile id".into());
    for op in [
        vpn::Op::Connect("Office".into()),
        vpn::Op::Disconnect("--help".into()),
        vpn::Op::Switch("../x".into()),
    ] {
        assert_eq!(vpn::execute(op, |_| {}).0, invalid);
    }
    assert_eq!(set_autoconnect("", true), invalid);
    assert_eq!(tunnel("Office"), None);
}

#[test]
fn interface_names_are_validated() {
    assert!(valid_ifname("wlp2s0"));
    assert!(valid_ifname("wg-office"));
    for bad in [
        "",
        ".",
        "..",
        "../etc",
        "a/b",
        "-x",
        "eth0:1",
        "a b",
        "sixteen-chars-xx",
    ] {
        assert!(!valid_ifname(bad), "{bad}");
    }
}

#[test]
fn escaped_fields_split_on_unescaped_colons() {
    assert_eq!(
        split_escaped(r"a\:b:c\\d:"),
        vec!["a:b".to_owned(), r"c\d".into(), String::new()]
    );
    assert_eq!(split_escaped(""), vec![String::new()]);
}

#[test]
fn sites_parse_vpn_profiles_with_autoconnect_and_device() {
    let text = format!(
        "{A}:wireguard:yes:yes:wg0:Lab\\: west\n\
         {B}:vpn:no:no::alpha\n\
         ffffffff-ffff-ffff-ffff-ffffffffffff:802-11-wireless:yes:yes:wlan0:Home\n\
         not-a-uuid:vpn:no:no::bad\n\
         {A}:vpn:no:no\n"
    );
    let sites = parse_sites(&text);
    assert_eq!(
        sites,
        vec![
            Site {
                uuid: B.into(),
                name: "alpha".into(),
                kind: VpnKind::Vpn,
                active: false,
                autoconnect: false,
                device: None,
            },
            Site {
                uuid: A.into(),
                name: "Lab: west".into(),
                kind: VpnKind::WireGuard,
                active: true,
                autoconnect: true,
                device: Some("wg0".into()),
            },
        ]
    );
    assert_eq!(VpnKind::WireGuard.to_string(), "WireGuard");
    assert_eq!(VpnKind::Vpn.to_string(), "VPN");
}

#[test]
fn command_results_distinguish_missing_from_failed() {
    let out = |code, stderr: &str| Output {
        code,
        stdout: "ok\n".into(),
        stderr: stderr.into(),
    };
    assert_eq!(out(Some(0), "").success("nmcli"), Ok("ok\n".into()));
    assert_eq!(
        out(
            Some(4),
            "\nError: Connection activation failed: no secrets\nmore"
        )
        .success("nmcli"),
        Err(RunError::Failed(
            "Error: Connection activation failed: no secrets".into()
        ))
    );
    assert_eq!(
        out(Some(124), "").success("nmcli"),
        Err(RunError::Failed("nmcli timed out".into()))
    );
    assert_eq!(
        out(Some(8), "").success("nmcli"),
        Err(RunError::Failed("nmcli exited with status 8".into()))
    );
    assert_eq!(NmError::from(RunError::Missing), NmError::NotInstalled);
    assert_eq!(
        NmError::from(RunError::Failed(
            "Error: NetworkManager is not running.".into()
        ))
        .message(),
        "Error: NetworkManager is not running."
    );
    assert!(NmError::NotInstalled.message().contains("not installed"));
    assert_eq!(RunError::Missing.text("curl"), "curl not installed");
}

#[test]
fn route_get_parses_gateway_device_and_source() {
    assert_eq!(
        parse_route_get(
            "1.1.1.1 via 192.168.1.1 dev wlp2s0 src 192.168.1.50 uid 1000 \n    cache \n"
        ),
        Some(Route {
            device: "wlp2s0".into(),
            gateway: Some(ip("192.168.1.1")),
            src: Some(ip("192.168.1.50")),
        })
    );
    assert_eq!(
        parse_route_get("1.1.1.1 dev wg0 table 51820 src 10.8.0.2 uid 1000 \n    cache \n"),
        Some(Route {
            device: "wg0".into(),
            gateway: None,
            src: Some(ip("10.8.0.2")),
        })
    );
    assert_eq!(
        parse_route_get(
            "2606:4700:4700::1111 from :: via fe80::1 dev wlp2s0 proto ra src 2001:db8::5 metric 100 pref medium\n"
        ),
        Some(Route {
            device: "wlp2s0".into(),
            gateway: Some(ip("fe80::1")),
            src: Some(ip("2001:db8::5")),
        })
    );
    assert_eq!(
        parse_route_get("1.1.1.1 via inet6 fe80::1 dev eth0 src 10.0.0.2 uid 0\n")
            .and_then(|r| r.gateway),
        Some(ip("fe80::1"))
    );
    assert_eq!(parse_route_get("unreachable 1.1.1.1 uid 1000\n"), None);
    assert_eq!(
        parse_route_get("local 1.1.1.1 dev lo table local src 1.1.1.1\n"),
        None
    );
    assert_eq!(parse_route_get(""), None);
}

#[test]
fn proc_route_fallback_skips_reject_and_unset_routes() {
    let table = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
        eth1\t00000000\t00000000\t0201\t0\t0\t1\t00000000\t0\t0\t0\n\
        *\t00000000\t00000000\t0201\t0\t0\t0\t00000000\t0\t0\t0\n\
        wlan0\t00000000\t0100000A\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
        eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
        eth2\t00000000\t0102A8C0\t0002\t0\t0\t5\t00000000\t0\t0\t0\n\
        eth0\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n";
    assert_eq!(
        parse_proc_route(table),
        Some(Route {
            device: "eth0".into(),
            gateway: Some(ip("192.168.1.1")),
            src: None,
        })
    );
    assert_eq!(
        parse_proc_route("wg0\t00000000\t00000000\t0001\t0\t0\t0\t00000000\t0\t0\t0\n")
            .map(|r| (r.device, r.gateway)),
        Some(("wg0".into(), None))
    );
    assert_eq!(parse_proc_route(""), None);
}

#[test]
fn addresses_prefer_route_source_then_global() {
    let addrs = parse_addrs(
        "3: wlp2s0    inet 192.168.1.50/24 brd 192.168.1.255 scope global dynamic noprefixroute wlp2s0\\       valid_lft 85000sec preferred_lft 85000sec\n\
         3: wlp2s0    inet6 2001:db8::aaaa/64 scope global deprecated dynamic \\       valid_lft 100sec preferred_lft 0sec\n\
         3: wlp2s0    inet6 2001:db8::5/64 scope global dynamic noprefixroute \\       valid_lft 86000sec preferred_lft 14000sec\n\
         3: wlp2s0    inet6 fe80::1234/64 scope link noprefixroute \\       valid_lft forever preferred_lft forever\n",
    );
    assert_eq!(addrs.len(), 4);
    assert_eq!(
        pick_addr(&addrs, false, Some(ip("192.168.1.50"))).as_deref(),
        Some("192.168.1.50/24")
    );
    assert_eq!(
        pick_addr(&addrs, true, None).as_deref(),
        Some("2001:db8::5/64")
    );
    assert_eq!(
        pick_addr(&addrs, true, Some(ip("2001:db8::aaaa"))).as_deref(),
        Some("2001:db8::aaaa/64")
    );
    let local = parse_addrs("4: eth0    inet6 fe80::1/64 scope link \\ valid_lft forever\n");
    assert_eq!(pick_addr(&local, true, None), None);
}

#[test]
fn link_kind_and_wireless_level() {
    let proc = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n \
        face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n\
        wlp2s0: 0000   58.  -52.  -256        0      0      0      0     12        0\n";
    assert_eq!(proc_wireless(proc, "wlp2s0"), (true, Some(-52)));
    assert_eq!(proc_wireless(proc, "eth0"), (false, None));
    assert_eq!(link_kind(true, Some(1)), LinkKind::Wifi);
    assert_eq!(link_kind(false, Some(1)), LinkKind::Ethernet);
    assert_eq!(link_kind(false, Some(65534)), LinkKind::Other);
    assert_eq!(link_kind(false, None), LinkKind::Other);
    assert_eq!(LinkKind::default(), LinkKind::Other);
}

#[test]
fn wifi_list_uses_active_row_and_escaped_bssid() {
    let text = "no:Neighbor:11\\:22\\:33\\:44\\:55\\:66:2437 MHz:6:130 Mbit/s:40:WPA2\n\
        yes:Home\\:Net:AA\\:BB\\:CC\\:DD\\:EE\\:FF:5180 MHz:36:866 Mbit/s:82:WPA2 WPA3\n";
    assert_eq!(
        parse_wifi(text),
        Some(Wifi {
            ssid: "Home:Net".into(),
            bssid: "AA:BB:CC:DD:EE:FF".into(),
            freq_mhz: Some(5180),
            channel: Some(36),
            band: Some("5 GHz"),
            rate_mbps: Some(866),
            signal_pct: Some(82),
            dbm: None,
            security: "WPA2 WPA3".into(),
        })
    );
    let open =
        parse_wifi("yes:Cafe:00\\:11\\:22\\:33\\:44\\:55:2412 MHz:1:54 Mbit/s:30:\n").unwrap();
    assert_eq!(open.band, Some("2.4 GHz"));
    assert_eq!(open.security, "");
    assert_eq!(parse_wifi("no:x:y:2412 MHz:1:54 Mbit/s:30:\n"), None);
    assert_eq!(band(5955), Some("6 GHz"));
    assert_eq!(band(5925), Some("6 GHz"));
    assert_eq!(band(5885), Some("5 GHz"));
    assert_eq!(band(60480), None);
}

#[test]
fn tunnel_details_from_connection_dump() {
    let dump = "connection.id:Office\n\
        connection.uuid:01234567-89ab-cdef-0123-456789abcdef\n\
        connection.type:vpn\n\
        ipv4.never-default:no\n\
        vpn.data:ca = /home/u/ca.crt, connection-type = tls, remote = vpn.example.com\\:1194, dev = tun\n\
        GENERAL.NAME:Office\n\
        GENERAL.DEVICES:wlp2s0\n\
        GENERAL.IP-IFACE:tun0\n\
        GENERAL.DEFAULT:no\n\
        IP4.ADDRESS[1]:10.8.0.6/24\n\
        IP4.GATEWAY:10.8.0.1\n\
        IP4.ROUTE[1]:dst = 0.0.0.0/0, nh = 10.8.0.1, mt = 50\n\
        IP4.DNS[1]:10.8.0.1\n\
        IP4.DNS[2]:1.1.1.1\n\
        IP6.ADDRESS[1]:fd00\\:\\:6/64\n\
        IP6.GATEWAY:\n";
    assert_eq!(
        parse_tunnel(dump),
        Tunnel {
            device: Some("tun0".into()),
            address4: Some("10.8.0.6/24".into()),
            address6: Some("fd00::6/64".into()),
            gateway: Some("10.8.0.1".into()),
            dns: vec!["10.8.0.1".into(), "1.1.1.1".into()],
            endpoint: Some("vpn.example.com:1194".into()),
            routes4: Routes::Default,
            routes6: Routes::Unknown,
            rx_bytes: None,
            tx_bytes: None,
        }
    );
    let split = parse_tunnel(
        "connection.type:wireguard\n\
         ipv4.never-default:no\n\
         wireguard-peer.abc.endpoint:203.0.113.4\\:51820\n\
         GENERAL.DEVICES:wg0\n\
         IP4.ADDRESS[1]:10.0.0.2/32\n\
         IP4.GATEWAY:\n\
         IP4.ROUTE[1]:dst = 10.0.0.0/24, nh = 0.0.0.0, mt = 50\n",
    );
    assert_eq!(split.device.as_deref(), Some("wg0"));
    assert_eq!(split.gateway, None);
    assert_eq!(split.endpoint.as_deref(), Some("203.0.113.4:51820"));
    assert_eq!(split.routes4, Routes::Specific);
    let idle = "connection.type:wireguard\nipv4.never-default:no\n";
    assert_eq!(parse_tunnel(idle).routes4, Routes::Unknown);
    assert_eq!(parse_tunnel(idle).device, None);
    let pinned = "connection.type:vpn\nipv4.never-default:yes\n";
    assert_eq!(parse_tunnel(pinned).routes4, Routes::Unknown);
    let plugin = "connection.type:vpn\nipv4.never-default:no\nvpn.data:gateway = gw.example.org\n";
    assert_eq!(parse_tunnel(plugin).routes4, Routes::Unknown);
    assert_eq!(
        parse_tunnel(plugin).endpoint.as_deref(),
        Some("gw.example.org")
    );
}

#[test]
fn ping_parses_iputils_output() {
    let out = "PING 192.168.1.1 (192.168.1.1) 56(84) bytes of data.\n\
        64 bytes from 192.168.1.1: icmp_seq=1 ttl=64 time=1.12 ms\n\
        \n--- 192.168.1.1 ping statistics ---\n\
        4 packets transmitted, 4 received, 0% packet loss, time 3005ms\n\
        rtt min/avg/max/mdev = 1.120/2.500/4.000/1.000 ms\n";
    assert_eq!(
        parse_ping(out, ""),
        Probe::Ok(Ping {
            jitter_ms: None,
            avg_ms: Some(2.5),
            loss_pct: 0.,
        })
    );
}

#[test]
fn ping_rounds_fractional_loss() {
    let out = "3 packets transmitted, 2 received, 33.3333% packet loss, time 2003ms\n\
        rtt min/avg/max/mdev = 1.0/1.5/2.0/0.5 ms\n";
    let Probe::Ok(p) = parse_ping(out, "") else {
        panic!("expected a reply");
    };
    assert!(close(p.loss_pct, 33.3));
    assert_eq!(p.avg_ms, Some(1.5));
    assert_eq!(format_pct(p.loss_pct), "33.3%");
}

#[test]
fn ping_without_replies_or_output() {
    assert_eq!(
        parse_ping(
            "4 packets transmitted, 0 received, 100% packet loss, time 3060ms\n",
            ""
        ),
        Probe::Ok(Ping::NO_REPLIES)
    );
    assert_eq!(
        parse_ping(
            "4 packets transmitted, 0 received, +4 errors, 100% packet loss, time 3060ms\n",
            ""
        ),
        Probe::Ok(Ping::NO_REPLIES)
    );
    assert_eq!(
        parse_ping("", "ping: socket: Operation not permitted\n"),
        Probe::Failed("ping: socket: Operation not permitted".into())
    );
    assert_eq!(parse_ping("", ""), Probe::Failed("Ping unavailable".into()));
}

#[test]
fn local_send_errors_override_ping_packet_counts() {
    let summary = "4 packets transmitted, 0 received, +4 errors, 100% packet loss\n";
    for error in [
        "ping: sendmsg: Operation not permitted",
        "ping: sendto: Network is unreachable",
        "ping6: sendto failed: Permission denied",
        "ping: local error: message too long, mtu=1280",
    ] {
        let errors = format!("{error}\n").repeat(4);
        assert_eq!(parse_ping(summary, &errors), Probe::Failed(error.into()));
        assert_eq!(
            parse_ping(&format!("{errors}{summary}"), ""),
            Probe::Failed(error.into())
        );
    }
    let unreachable = format!("From 192.0.2.1 icmp_seq=1 Destination Host Unreachable\n{summary}");
    assert_eq!(parse_ping(&unreachable, ""), Probe::Ok(Ping::NO_REPLIES));
}

#[test]
fn windows_local_errors_and_timeouts_have_the_same_packet_counts() {
    let summary = "Packets: Sent = 4, Received = 0, Lost = 4 (100% loss),";
    for error in [
        "PING: transmit failed. General failure.",
        "PING: transmit failed. Error code 1231.",
        "PING: Fehler bei der Übertragung. Allgemeiner Fehler.",
        "General failure.",
    ] {
        let errors = format!("{error}\r\n").repeat(4);
        assert_eq!(
            parse_windows_ping(&format!("{errors}{summary}")),
            Probe::Failed(error.into())
        );
    }
    let timeouts = "Request timed out.\r\n".repeat(4);
    assert_eq!(
        parse_windows_ping(&format!("{timeouts}{summary}")),
        Probe::Ok(Ping::NO_REPLIES)
    );
}

#[test]
fn does_not_count_unreachable_or_summary_as_echo_replies() {
    let Probe::Ok(p) = parse_windows_ping(
        "Reply from 192.0.2.1: bytes=32 time<1ms TTL=128\r\nAntwort von 192.0.2.1: Bytes=32 Zeit=3ms TTL=128\r\nRequest timed out.\r\nReply from 192.0.2.2: Destination host unreachable.\r\nMinimum = 0ms, Maximum = 3ms, Average = 1ms",
    ) else {
        panic!()
    };
    assert_eq!(p.loss_pct, 50.);
    assert_eq!(p.avg_ms, Some(1.75));
    assert!(matches!(parse_windows_ping("No answer."), Probe::Failed(_)));
}

#[test]
fn no_replies_and_missing_measurements_are_distinct() {
    assert_eq!(
        parse_windows_ping("Packets: Sent = 4, Received = 0, Lost = 4 (100% loss),"),
        Probe::Ok(Ping::NO_REPLIES)
    );
    assert_eq!(
        parse_windows_ping("Pakete: Gesendet = 4, Empfangen = 0, Verloren = 4\r\n(100% Verlust),"),
        Probe::Ok(Ping::NO_REPLIES)
    );
    assert!(matches!(
        parse_windows_ping("General failure."),
        Probe::Failed(_)
    ));
    assert!(matches!(
        parse_ping("0 packets transmitted, 0 received, 100% packet loss", ""),
        Probe::Failed(_)
    ));
    assert_eq!(
        parse_ping("4 packets transmitted, 2 received, 50% packet loss", ""),
        Probe::Ok(Ping {
            avg_ms: None,
            jitter_ms: None,
            loss_pct: 50.
        })
    );
}

#[test]
fn ping_parses_busybox_output() {
    let out = "PING 10.0.0.1 (10.0.0.1): 56 data bytes\n\
        64 bytes from 10.0.0.1: seq=0 ttl=64 time=0.500 ms\n\
        \n--- 10.0.0.1 ping statistics ---\n\
        4 packets transmitted, 4 packets received, 0% packet loss\n\
        round-trip min/avg/max = 0.500/0.750/1.000 ms\n";
    assert_eq!(
        parse_ping(out, ""),
        Probe::Ok(Ping {
            jitter_ms: None,
            avg_ms: Some(0.75),
            loss_pct: 0.,
        })
    );
}

fn secs(t0: Instant, s: f32) -> Instant {
    t0 + Duration::from_secs_f32(s)
}

#[test]
fn traffic_rates_and_spacing() {
    let t0 = Instant::now();
    let mut t = Traffic::default();
    t.push(t0, "eth0", Some([0, 0]));
    assert!(t.series().is_empty());
    t.push(secs(t0, 1.), "eth0", Some([1_000_000, 500_000]));
    let s = *t.latest().unwrap();
    assert!(close(s.down_mbps, 8.) && close(s.up_mbps, 4.));
    assert!(!s.gap_before);
    t.push(secs(t0, 1.5), "eth0", Some([9_000_000, 9_000_000]));
    assert_eq!(t.series().len(), 1);
    t.push(secs(t0, 2.), "eth0", Some([2_000_000, 1_000_000]));
    assert_eq!(t.series().len(), 2);
    assert!(close(t.latest().unwrap().down_mbps, 8.));
    t.push(secs(t0, 4.), "eth0", Some([4_500_000, 1_000_000]));
    assert!(close(t.latest().unwrap().down_mbps, 10.));
    assert!(close(t.latest().unwrap().up_mbps, 0.));
}

#[test]
fn traffic_counter_reset_has_no_spike() {
    let t0 = Instant::now();
    let mut t = Traffic::default();
    t.push(t0, "eth0", Some([5_000_000, 5_000_000]));
    t.push(secs(t0, 1.), "eth0", Some([6_000_000, 5_000_000]));
    t.push(secs(t0, 2.), "eth0", Some([10, 10]));
    assert_eq!(t.series().len(), 1);
    t.push(secs(t0, 3.), "eth0", Some([1_000_010, 10]));
    assert_eq!(t.series().len(), 2);
    let s = t.latest().unwrap();
    assert!(close(s.down_mbps, 8.) && close(s.up_mbps, 0.));
    assert!(s.gap_before);
    assert!(t.series().iter().all(|s| s.down_mbps < 9.));
}

#[test]
fn traffic_device_change_resets() {
    let t0 = Instant::now();
    let mut t = Traffic::default();
    t.push(t0, "eth0", Some([0, 0]));
    t.push(secs(t0, 1.), "eth0", Some([1_000_000, 0]));
    assert_eq!(t.series().len(), 1);
    t.push(secs(t0, 2.), "wg0", Some([100, 100]));
    assert!(t.series().is_empty());
    t.push(secs(t0, 3.), "wg0", Some([125_100, 100]));
    assert!(close(t.latest().unwrap().down_mbps, 1.));
    assert!(!t.latest().unwrap().gap_before);
}

#[test]
fn traffic_gap_keeps_history_and_marks_break() {
    let t0 = Instant::now();
    let mut t = Traffic::default();
    t.push(t0, "eth0", Some([0, 0]));
    t.push(secs(t0, 1.), "eth0", Some([1_000_000, 0]));
    t.push(secs(t0, 2.), "eth0", Some([2_000_000, 0]));
    t.push(secs(t0, 9.), "eth0", Some([9_000_000, 0]));
    assert_eq!(t.series().len(), 2);
    t.push(secs(t0, 10.), "eth0", Some([10_000_000, 0]));
    assert_eq!(t.series().len(), 3);
    assert!(t.latest().unwrap().gap_before);
    assert!(close(t.latest().unwrap().down_mbps, 8.));
    t.push(secs(t0, 11.), "eth0", None);
    t.push(secs(t0, 12.), "eth0", Some([12_000_000, 0]));
    t.push(secs(t0, 13.), "eth0", Some([13_000_000, 0]));
    assert_eq!(t.series().len(), 4);
    assert!(t.latest().unwrap().gap_before);
}

#[test]
fn traffic_keeps_sixty_second_window() {
    let t0 = Instant::now();
    let mut t = Traffic::default();
    for i in 0..=90u64 {
        t.push(
            t0 + Duration::from_secs(i),
            "eth0",
            Some([i * 1000, i * 1000]),
        );
    }
    let now = t0 + Duration::from_secs(90);
    assert!(t.series().len() <= 61);
    assert!(t.series().len() >= 59);
    assert!(
        t.series()
            .iter()
            .all(|s| now.duration_since(s.at) <= Duration::from_secs(60))
    );
    assert!(!t.series().front().unwrap().gap_before);
}

#[test]
fn nice_ceiling_rounds_to_one_two_five() {
    for (v, want) in [
        (0., 1.),
        (-3., 1.),
        (f32::NAN, 1.),
        (0.3, 1.),
        (1., 1.),
        (1.2, 2.),
        (2., 2.),
        (3., 5.),
        (7., 10.),
        (10., 10.),
        (45., 50.),
        (101., 200.),
        (999., 1000.),
        (2500., 5000.),
    ] {
        assert!(close(nice_ceiling(v), want), "{v} -> {}", nice_ceiling(v));
    }
}

#[test]
fn formats() {
    assert_eq!(format_rate(0.), "0 kbps");
    assert_eq!(format_rate(-1.), "0 kbps");
    assert_eq!(format_rate(0.85), "850 kbps");
    assert_eq!(format_rate(0.9996), "1.0 Mbps");
    assert_eq!(format_rate(12.44), "12.4 Mbps");
    assert_eq!(format_rate(2500.), "2.50 Gbps");
    assert_eq!(format_ago(Duration::from_secs(0)), "just now");
    assert_eq!(format_ago(Duration::from_millis(4900)), "just now");
    assert_eq!(format_ago(Duration::from_secs(12)), "12s ago");
    assert_eq!(format_ago(Duration::from_secs(185)), "3m ago");
    assert_eq!(format_ago(Duration::from_secs(7300)), "2h ago");
    assert_eq!(format_pct(0.), "0%");
    assert_eq!(format_pct(25.), "25%");
    assert_eq!(format_pct(100. / 3.), "33.3%");
    assert_eq!(format_pct(99.96), "100%");
}

fn checks_with(gateway: Probe<Ping>, dns: Probe<f32>, internet: Probe<f32>) -> Checks {
    Checks {
        gateway,
        dns_ms: dns,
        internet_ms: internet,
        internet_target: None,
        public_ip: None,
        at: Instant::now(),
    }
}

#[test]
fn verdict_cases() {
    let good = Ping {
        jitter_ms: None,
        avg_ms: Some(3.),
        loss_pct: 0.,
    };
    let wired = Link {
        device: "eth0".into(),
        kind: LinkKind::Ethernet,
        ..Link::default()
    };
    let wifi = Link {
        device: "wlan0".into(),
        kind: LinkKind::Wifi,
        wifi: Some(Wifi {
            ssid: "Home".into(),
            ..Wifi::default()
        }),
        ..Link::default()
    };
    let ok = || checks_with(Probe::Ok(good), Probe::Ok(20.), Probe::Ok(30.));
    assert_eq!(
        verdict(&Link::default(), &ok()),
        Verdict::Offline("No network connection".into())
    );
    let offline = checks_with(
        Probe::Ok(good),
        Probe::Ok(20.),
        Probe::Failed("Connection timed out".into()),
    );
    assert_eq!(
        verdict(&wifi, &offline),
        Verdict::Offline("Connected to Home but no internet".into())
    );
    assert_eq!(
        verdict(&wired, &offline),
        Verdict::Offline("Connected to eth0 but no internet".into())
    );
    assert_eq!(verdict(&wired, &ok()), Verdict::Online);
    let icmp_dropped = checks_with(Probe::Ok(Ping::NO_REPLIES), Probe::Ok(20.), Probe::Ok(30.));
    assert_eq!(verdict(&wired, &icmp_dropped), Verdict::Online);
    let lossy = checks_with(
        Probe::Ok(Ping {
            jitter_ms: None,
            avg_ms: Some(3.),
            loss_pct: 25.,
        }),
        Probe::Ok(20.),
        Probe::Ok(30.),
    );
    assert!(matches!(verdict(&wired, &lossy), Verdict::Degraded(r) if r.contains("25%")));
    let slow_router = checks_with(
        Probe::Ok(Ping {
            jitter_ms: None,
            avg_ms: Some(150.),
            loss_pct: 0.,
        }),
        Probe::Ok(20.),
        Probe::Ok(30.),
    );
    assert!(matches!(
        verdict(&wired, &slow_router),
        Verdict::Degraded(_)
    ));
    let no_dns = checks_with(
        Probe::Ok(good),
        Probe::Failed("No answer for example.com".into()),
        Probe::Ok(30.),
    );
    assert!(matches!(verdict(&wired, &no_dns), Verdict::Degraded(_)));
    let slow = checks_with(Probe::Ok(good), Probe::Ok(20.), Probe::Ok(450.));
    assert!(matches!(verdict(&wired, &slow), Verdict::Degraded(r) if r.contains("450 ms")));
}

#[test]
fn speed_and_public_ip_parsing() {
    assert!(close(
        latency_sample("0.120000 0.080000").unwrap() as f32,
        40.
    ));
    assert_eq!(latency_sample("0.1"), None);
    assert_eq!(latency_sample("0.05 0.08"), None);
    assert_eq!(median(vec![3., 1., 2.]), Some(2.));
    assert_eq!(median(vec![4., 1., 3., 2.]), Some(2.5));
    assert_eq!(median(Vec::new()), None);
    assert!(close(
        throughput("12500000.000 50000000", "Download").unwrap(),
        100.
    ));
    assert!(close(
        throughput("12500000 20000000", "Download").unwrap(),
        100.
    ));
    assert_eq!(
        throughput("0.000 0", "Upload"),
        Err("Upload test received no data".into())
    );
    assert_eq!(
        parse_public_ip("203.0.113.7\n"),
        Probe::Ok("203.0.113.7".into())
    );
    assert_eq!(
        parse_public_ip("2001:db8::1"),
        Probe::Ok("2001:db8::1".into())
    );
    assert!(matches!(parse_public_ip("<html>"), Probe::Failed(_)));
    let out = |code, stdout: &str| {
        Ok(Output {
            code,
            stdout: stdout.into(),
            stderr: "curl: (28) Operation timed out after 15000 milliseconds\n".into(),
        })
    };
    assert_eq!(
        curl_output(out(Some(28), "200 1234.5"), true),
        Ok("1234.5".into())
    );
    assert_eq!(
        curl_output(out(Some(28), "1234.5"), false),
        Err("curl: (28) Operation timed out after 15000 milliseconds".into())
    );
    assert_eq!(curl_output(out(Some(28), ""), true).ok(), None);
    for payload in [
        "503 100000 1024",
        "302 10000 120",
        "000 2000 20",
        "not timings",
    ] {
        assert!(curl_output(out(Some(0), payload), true).is_err());
        assert!(curl_output(out(Some(28), payload), true).is_err());
    }
    assert!(throughput("100000 0", "Download").is_err());
    assert!(throughput("NaN 100", "Download").is_err());
    assert_eq!(
        curl_output(Err(RunError::Missing), false),
        Err("curl not installed".into())
    );
}

#[test]
fn job_runs_once_at_a_time() {
    let mut job = Job::default();
    let (tx, rx) = mpsc::channel::<()>();
    assert!(job.start(move || {
        let _ = rx.recv();
        7
    }));
    assert!(job.busy());
    assert!(!job.start(|| 8));
    assert_eq!(job.poll(), None);
    tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let value = loop {
        if let Some(v) = job.poll() {
            break Some(v);
        }
        if Instant::now() > deadline {
            break None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(value, Some(7));
    assert!(!job.busy());
}

#[test]
fn lone_half_route_is_not_a_default() {
    for prefix in ["0.0.0.0/1", "128.0.0.0/1", "::/1", "8000::/1"] {
        let family = if prefix.contains(':') { 6 } else { 4 };
        let t = parse_tunnel(&format!("IP{family}.ROUTE[1]:dst = {prefix}, mt = 40\n"));
        assert_eq!(
            if family == 6 { t.routes6 } else { t.routes4 },
            Routes::Specific,
            "one {prefix} route"
        );
    }
}

#[test]
fn allowed_default_is_not_an_installed_route() {
    let t = parse_tunnel("connection.type:vpn\nipv4.never-default:no\n");
    assert_eq!((t.routes4, t.routes6), (Routes::Unknown, Routes::Unknown));
}

#[test]
fn ipv4_default_and_ipv6_split_do_not_cover_all_traffic() {
    let t = parse_tunnel(
        "IP4.ROUTE[1]:dst = 0.0.0.0/0, mt = 40\nIP6.ROUTE[1]:dst = 2001:db8::/64, mt = 40\n",
    );
    assert_eq!((t.routes4, t.routes6), (Routes::Default, Routes::Specific));
}

#[test]
fn route_halves_cannot_cross_families_or_count_twice() {
    let mixed =
        "IP4.ROUTE[1]:dst = 0.0.0.0/1\nIP4.ROUTE[2]:dst = 0.0.0.0/1\nIP6.ROUTE[1]:dst = 8000::/1\n";
    let t = parse_tunnel(mixed);
    assert_eq!((t.routes4, t.routes6), (Routes::Specific, Routes::Specific));
    let t = parse_tunnel(&format!(
        "{mixed}IP6.ROUTE[2]:dst = ::/1\nIP4.ROUTE[3]:dst = 128.0.0.0/1\n"
    ));
    assert_eq!(
        (t.routes4, t.routes6),
        (Routes::BothHalves, Routes::BothHalves)
    );
    let t = parse_tunnel("GENERAL.DEFAULT6:yes\nipv4.never-default:no\n");
    assert_eq!((t.routes4, t.routes6), (Routes::Unknown, Routes::Default));
}

#[test]
fn internet_uses_the_working_family_and_scopes_link_local_gateways() {
    let mut link = Link {
        device: "wg0".into(),
        has_ipv4: true,
        route6: parse_path("2606:4700:4700::1111 via fe80::1 dev eno1 src 2001:db8::3"),
        ..Link::default()
    };
    assert_eq!(link.gateway_target().as_deref(), Some("fe80::1%eno1"));
    let mut tried = Vec::new();
    let (result, target) = internet_with(&link, |addr| {
        tried.push(addr);
        if addr.is_ipv6() {
            Ok(12.)
        } else {
            Err("Unreachable".into())
        }
    });
    assert_eq!(result, Probe::Ok(12.));
    assert_eq!(
        target.unwrap().ip(),
        "2606:4700:4700::1111".parse::<IpAddr>().unwrap()
    );
    assert!(tried[0].is_ipv4());
    link.has_ipv4 = false;
    let (result, target) = internet_with(&link, |addr| {
        assert!(addr.is_ipv6());
        Ok(2.)
    });
    assert_eq!(result, Probe::Ok(2.));
    assert!(target.unwrap().is_ipv6());
    link.has_ipv4 = true;
    link.route6 = None;
    let (result, target) = internet_with(&link, |addr| {
        assert!(addr.is_ipv4());
        if addr.ip().to_string() == "8.8.8.8" {
            Ok(17.)
        } else {
            Err("Timeout".into())
        }
    });
    assert_eq!(result, Probe::Ok(17.));
    assert_eq!(target.unwrap().to_string(), "8.8.8.8:443");
}

#[test]
fn traffic_gap_keeps_the_graph_but_hides_the_old_live_number() {
    let now = Instant::now();
    let mut t = Traffic::default();
    t.push(now, "eth0", Some([0, 0]));
    t.push(secs(now, 1.), "eth0", Some([500, 500]));
    assert!(t.latest().is_some());
    t.push(secs(now, 2.), "eth0", None);
    assert!(t.latest().is_none());
    assert_eq!(t.series().len(), 1);
}

#[test]
fn zooming_in_keeps_the_dashboard_history_for_zooming_out() {
    use crate::config::History;
    let mut t = Traffic::dashboard();
    let at = Instant::now();
    for i in 0..=325u64 {
        t.push(at + Duration::from_secs(i), "eth0", Some([i * 125_000, 0]));
    }
    let now = at + Duration::from_secs(325);
    assert_eq!(t.window(now, History::Short).len(), 16);
    assert_eq!(t.window(now, History::Minute).len(), 61);
    let long = t.window(now, History::Long);
    assert_eq!(long.len(), 301);
    assert_eq!(long.first().unwrap().at, at + Duration::from_secs(25));
    assert_eq!(long.last().unwrap().at, now);
    assert_eq!(
        t.window(now + Duration::from_secs(16), History::Short),
        vec![]
    );
}

#[test]
fn graph_retains_short_bursts_with_fine_sampling() {
    let mut traffic = Traffic::default();
    traffic.set_rate(crate::config::SampleRate::Quarter);
    let start = Instant::now();
    traffic.push(start, "eth0", Some([0, 0]));
    traffic.push(
        start + Duration::from_millis(250),
        "eth0",
        Some([250_000, 125_000]),
    );
    let burst = traffic.latest().expect("a 250 ms burst should be visible");
    assert!(close(burst.down_mbps, 8.) && close(burst.up_mbps, 4.));
}

#[test]
fn graph_sampling_change_and_stalled_sampler_leave_honest_gaps() {
    use crate::config::{History, SampleRate};
    let mut t = Traffic::dashboard();
    let at = Instant::now();
    t.set_rate(SampleRate::Fast);
    for i in 0..=3100u64 {
        t.push(
            at + Duration::from_millis(i * 100),
            "eth0",
            Some([i * 1000, i * 2000]),
        );
    }
    assert_eq!(t.series().len(), 3001);
    t.push(
        at + Duration::from_millis(310400),
        "eth0",
        Some([3104000, 6208000]),
    );
    assert!(t.latest().is_none());
    t.push(
        at + Duration::from_millis(310500),
        "eth0",
        Some([3105000, 6210000]),
    );
    assert!(t.latest().unwrap().gap_before);
    t.set_rate(SampleRate::Half);
    t.push(
        at + Duration::from_secs(311),
        "eth0",
        Some([3110000, 6220000]),
    );
    assert!(t.latest().is_none());
    assert!(t.series().len() <= 3001);
    assert!(
        t.window(at + Duration::from_secs(311), History::Short)
            .len()
            <= 151
    );
    t.push(
        at + Duration::from_millis(311500),
        "eth0",
        Some([3115000, 6230000]),
    );
    assert!(t.latest().unwrap().gap_before);
    assert!(close(t.latest().unwrap().down_mbps, 0.08));
}

#[test]
fn vlan_ids_use_the_same_strict_range_on_windows_and_linux() {
    for (s, tag) in [("1", 1), (" 300 ", 300), ("4094", 4094)] {
        assert_eq!(vlan_id(s), Some(tag));
    }
    for s in [
        "", "-1", "+2", "0", "4095", "99,100", "3.1", "3 4", "65536", "0x21",
    ] {
        assert_eq!(vlan_id(s), None, "{s}");
    }
}

#[test]
fn jitter_is_per_check_and_requires_two_real_replies() {
    assert_eq!(reply_jitter(&[]), None);
    assert_eq!(reply_jitter(&[2.]), None);
    assert_eq!(reply_jitter(&[2., 5., 4.]), Some(2.));
    let result = parse_ping(
        "reply time=2 ms\nreply time=5 ms\nreply time=4 ms\n4 packets transmitted, 3 received, 25% packet loss\nrtt min/avg/max/mdev = 2/3.667/5/1 ms\n",
        "",
    );
    assert!(matches!(
        result,
        Probe::Ok(Ping {
            jitter_ms: Some(2.),
            ..
        })
    ));
}
