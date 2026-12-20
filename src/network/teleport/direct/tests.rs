use super::*;

#[test]
fn site_identity_must_be_unique_even_when_the_label_is_not() {
    let json = |id: &str| {
        format!(
            r#"{{"state":"sites","sites":[{{"id":"A","host":"A","reference":"default","name":"Office","online":true,"routes":["10.1.0.0/16"]}},{{"id":"{id}","host":"{id}","reference":"default","name":"Office","online":false,"routes":[]}}]}}"#
        )
    };
    assert!(
        matches!(parse(json("B").as_bytes()), Ok(Event::Sites { sites, .. }) if sites.len()==2)
    );
    assert!(parse(json("A").as_bytes()).is_err());
    assert!(parse(json("bad/target").as_bytes()).is_err());
    assert!(parse(json("B").replace("default", "../site").as_bytes()).is_err());
    assert!(parse(json("B").replace("default", "").as_bytes()).is_err());
}

#[test]
fn a_claimed_connection_needs_an_adapter_an_address_and_a_handshake() {
    let event = |adapter: &str, addr: &str, handshake: u64| {
        format!(
            r#"{{"state":"connected","id":"site-1","link":{{"adapter":"{adapter}","client":"{addr}","handshake":{handshake},"sent":80,"received":70}}}}"#
        )
    };
    assert!(parse(event("wp-tp-12345678", "192.168.4.2", 100).as_bytes()).is_ok());
    assert!(parse(event("Ethernet", "192.168.4.2", 100).as_bytes()).is_err());
    assert!(parse(event("wp-tp-12345678", "127.0.0.1", 100).as_bytes()).is_err());
    assert!(parse(event("wp-tp-12345678", "192.168.4.2", 0).as_bytes()).is_err());
}

#[test]
fn handshake_failures_explain_which_endpoint_was_used() {
    for (code, detail) in [
        ("handshake", "same UDP endpoint"),
        ("handshake_changed_endpoint", "different UDP endpoint"),
        ("handshake_reply_only", "no return check"),
    ] {
        let text = message(code);
        assert!(text.contains(detail) && text.contains("No LAN routes were added"));
    }
}

#[test]
fn prompts_only_show_known_status_messages() {
    assert!(!message("server content includes a private name").contains("private name"));
    assert!(!progress("sensitive").contains("sensitive"));
    assert!(parse(br#"{"state":"unknown","message":"ignored"}"#).is_err());
}

#[test]
fn cannot_launch_an_unpinned_or_replaced_helper() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("worker");
    std::fs::write(&target, b"abc").unwrap();
    let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(hold_helper(&target, "").is_err());
    assert!(hold_helper(&target, hash).is_ok());
    std::fs::write(&target, b"abcd").unwrap();
    assert!(hold_helper(&target, hash).is_err());
}

#[test]
fn restricted_routes_do_not_include_defaults_or_wider_networks() {
    for route in [
        "0.0.0.0/0",
        "::/0",
        "192.168.0.0/12",
        "10.0.0.5/24",
        "127.0.0.1/32",
        "192.0.2.0/24",
    ] {
        assert!(!valid_route(route), "{route}");
    }
    for route in ["10.12.0.0/16", "192.168.4.0/24", "172.16.0.1/32"] {
        assert!(valid_route(route), "{route}");
    }
}

#[test]
fn configured_groups_require_distinct_ports_on_the_selected_private_switch() {
    let good = r#"{"state":"groups","switch":{"address":"192.168.1.5","name":"Lab","model":"USW","groups":[[49,50],[51,52]]}}"#;
    assert!(parse(good.as_bytes()).is_ok());
    for bad in [
        good.replace("51", "49"),
        good.replace("49", "0"),
        good.replace("192.168.1.5", "127.0.0.1"),
        good.replace("51,52", ""),
    ] {
        assert!(parse(bad.as_bytes()).is_err());
    }
}

#[test]
fn discovered_inventory_is_scoped_and_diagnostics_are_counts_only() {
    let data = serde_json::json!({
        "state":"sites",
        "sites":[{"id":"secret-id","host":"secret-host","reference":"branch","name":"secret-location","source":"account","online":false,"routes":[]}],
        "inventory":{
            "subject":"abcdef01".repeat(8),"vpn":1,"account":6,"managed":3,
            "scopes":[{"slot":1,"kind":"organization","sites":3,"switches":1,"device_issue":"denied"}],
            "switches":[{"host":"secret-host","console":"secret-console","site":"secret-id","id":"001122334455","mac":"001122334455","address":"10.42.12.3","name":"secret-device","model":"USW-48","version":"7.2.2","status":"online"}]
        }
    });
    let Ok(Event::Sites {
        sites, inventory, ..
    }) = parse(data.to_string().as_bytes())
    else {
        panic!("valid inventory rejected")
    };
    assert!(sites[0].manual() && sites[0].reviewable() && !sites[0].online);
    assert!(inventory.notice().unwrap().contains("denied"));
    let counts = inventory.diagnostics(&sites);
    assert!(
        counts.contains("VPN directory 1")
            && counts.contains("Account directory 6")
            && counts.contains("Site Manager 3")
            && counts.contains("access denied")
    );
    for sensitive in [
        "secret", "abcdef01", "001122", "10.42", "USW", "7.2.2", "branch",
    ] {
        assert!(!counts.contains(sensitive));
    }
    let value = data.to_string();
    for invalid in [
        value.replace("10.42.12.3", "192.0.2.34"),
        value.replacen("secret-host", "wrong-host", 1),
        value.replacen("secret-id", "unknown", 1),
        value.replace("abcdef01", "../"),
        value.replace("secret-device", "invalid\\nname"),
        value.replace("\"slot\":1", "\"slot\":8"),
        value.replace("\"online\":false", "\"online\":true"),
        value.replace("\"online\"", "\"unrecognized\""),
    ] {
        assert!(parse(invalid.as_bytes()).is_err());
    }
    for key in ["switches", "scopes"] {
        let mut duplicate = data.clone();
        let rows = duplicate["inventory"][key].as_array_mut().unwrap();
        rows.push(rows[0].clone());
        assert!(parse(duplicate.to_string().as_bytes()).is_err());
    }
}

#[test]
fn import_and_remove_only_the_selected_scope() {
    let import = serde_json::to_value(Request::Import {
        slot: 4,
        links: "",
        key: "example",
        remember: false,
    })
    .unwrap();
    assert_eq!(import["op"], "import");
    assert_eq!(import["slot"], 4);
    assert_eq!(
        serde_json::to_value(Request::Forget { slot: 4 }).unwrap(),
        serde_json::json!({"op":"forget","slot":4})
    );
}

#[test]
fn a_single_online_site_without_lans_offers_inventory_and_explains_zero() {
    let mut data = serde_json::json!({
        "state":"sites",
        "sites":[{"host":"private-console","id":"private-console","name":"Private location","reference":"default","online":true,"routes":[],"missing_networks":true}],
        "inventory":{"vpn":1,"account":0,"account_rows":0,"managed":0,"scopes":[],"switches":[]}
    });
    let Ok(Event::Sites {
        sites, inventory, ..
    }) = parse(data.to_string().as_bytes())
    else {
        panic!("expected directory")
    };
    assert!(inventory.offer_sync(&sites));
    assert!(!inventory.summary().contains("Site Manager"));
    assert!(inventory.account_detail().unwrap().contains("no consoles"));
    assert!(sites[0].reviewable() && !sites[0].manual() && !sites[0].can_load_lans);
    let counts = inventory.diagnostics(&sites);
    assert!(counts.contains("Account records 0"));
    assert!(counts.contains("without advertised LANs 1"));
    assert!(!counts.contains("private-console") && !counts.contains("Private location"));
    data["inventory"]["account_rows"] = 5.into();
    data["inventory"]["unreadable"] = 2.into();
    data["inventory"]["blocked"] = 1.into();
    data["inventory"]["other"] = 2.into();
    data["inventory"]["managed"] = 1.into();
    data["inventory"]["scopes"] = serde_json::json!([{"kind":"organization","slot":0,"sites":1,"switches":0,"consoles":1,"network":true,"network_hosts":1}]);
    data["sites"][0]["can_load_lans"] = true.into();
    let Ok(Event::Sites {
        sites, inventory, ..
    }) = parse(data.to_string().as_bytes())
    else {
        panic!("matching site rejected")
    };
    assert!(sites[0].can_load_lans && !sites[0].manual());
    assert!(!inventory.offer_sync(&sites));
    let detail = inventory.account_detail().unwrap();
    assert!(
        detail.contains("2 unreadable")
            && detail.contains("1 blocked")
            && detail.contains("2 without Network details")
    );
    let counts = inventory.diagnostics(&sites);
    assert!(counts.contains("Network access on 1 console") && !counts.contains("private-console"));
    data["sites"][0]["routes"] = serde_json::json!(["10.77.16.0/24"]);
    assert!(parse(data.to_string().as_bytes()).is_ok());
    for (path, value) in [
        ("/inventory/blocked", serde_json::json!(2)),
        ("/inventory/account_rows", serde_json::json!(4097)),
        ("/inventory/scopes/0/network", serde_json::json!(false)),
        ("/inventory/scopes/0/consoles", serde_json::json!(2)),
        ("/sites/0/online", serde_json::json!(false)),
        ("/sites/0/can_load_lans", serde_json::json!(false)),
        ("/sites/0/missing_networks", serde_json::json!(false)),
    ] {
        let mut bad = data.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(parse(bad.to_string().as_bytes()).is_err(), "{path}");
    }
}

#[test]
fn connector_scope_and_cloud_device_result_are_independent() {
    let data = serde_json::json!({
        "state":"sites","sites":[],
        "inventory":{"vpn":0,"account":0,"account_issue":"denied","account_rows":0,"managed":0,"switches":[],
        "scopes":[{"slot":1,"sites":0,"switches":0,"network":true,"network_hosts":7,"device_issue":"denied"}]}
    });
    let Ok(Event::Sites {
        sites, inventory, ..
    }) = parse(data.to_string().as_bytes())
    else {
        panic!("result rejected")
    };
    assert!(inventory.account_detail().is_none());
    assert!(!inventory.offer_sync(&sites));
    assert!(
        inventory
            .summary()
            .contains("Account directory access denied")
    );
    assert!(
        inventory
            .diagnostics(&sites)
            .contains("Network access on 7 consoles")
    );
    assert!(inventory.notice().unwrap().contains("device list"));
}

#[test]
fn handshake_report_only_accepts_consistent_counts_on_a_timeout() {
    let mut data = serde_json::json!({"state":"sites","error":"handshake","wireguard":{
        "sent":3,"replies":0,"other_port":0,"checks":2,"read_errors":0,"write_errors":0}});
    let parse_report = |v: &serde_json::Value| parse(v.to_string().as_bytes());
    let Ok(Event::Sites {
        wireguard: Some(report),
        ..
    }) = parse_report(&data)
    else {
        panic!("counts rejected")
    };
    assert!(report.outcome().contains("no WireGuard response"));
    data["wireguard"]["other_port"] = serde_json::json!(1);
    assert!(parse_report(&data).is_err());
    data["wireguard"]["replies"] = serde_json::json!(1);
    assert!(parse_report(&data).is_ok());
    data["wireguard"]["address"] = serde_json::json!("private");
    assert!(parse_report(&data).is_err());
    data["wireguard"].as_object_mut().unwrap().remove("address");
    data["error"] = serde_json::json!("login");
    assert!(parse_report(&data).is_err());
}

#[test]
fn link_removal_requires_an_exact_target_and_keeps_diagnostics_private() {
    let mut data = serde_json::json!({
        "state":"sites",
        "sites":[{"host":"private-console","id":"target","name":"Branch","reference":"east","online":true,"routes":[]}],
        "inventory":{"vpn":1,"account":0,"managed":0,"scopes":[],"switches":[],"saved_links":1,
            "links":[{"host":"private-console","id":"target","reference":"east","saved":true}]}
    });
    let Ok(Event::Sites {
        sites, inventory, ..
    }) = parse(data.to_string().as_bytes())
    else {
        panic!("merged link missing")
    };
    let report = inventory.diagnostics(&sites);
    assert!(report.contains("Network links 1 · Saved 1"));
    assert!(!report.contains("private-console") && !report.contains("east"));
    let request = serde_json::to_value(Request::DeleteSite {
        id: &inventory.links[0].id,
    })
    .unwrap();
    assert_eq!(
        request,
        serde_json::json!({"op":"deletesite","id":"target"})
    );
    data["inventory"]["links"][0]["reference"] = "west".into();
    assert!(parse(data.to_string().as_bytes()).is_err());
}

#[test]
fn matching_account_lans_are_distinct_from_a_missing_or_denied_vpn_list() {
    let data = serde_json::json!({
        "state":"sites",
        "sites":[{"host":"private-console","id":"private-console","name":"Private location","reference":"default","online":true,"routes":["10.211.7.0/24"],"missing_networks":true,"account_networks":true}],
        "inventory":{"vpn":1,"account":1,"managed":0,"scopes":[],"switches":[],
          "remote_lans":{"eligible":1,"unscoped":2,"no_flag":3,"denied":4,"excluded":5}}
    });
    let Ok(Event::Sites {
        sites, inventory, ..
    }) = parse(data.to_string().as_bytes())
    else {
        panic!("valid account match rejected");
    };
    assert!(sites[0].reviewable() && !sites[0].manual());
    let counts = inventory.diagnostics(&sites);
    assert!(counts.contains("Remote LAN entries · Eligible 1 · No site reference 2 · No routing flag 3 · Routing disabled 4 · Other exclusions 5"));
    assert!(
        counts.contains("Matched to online VPN sites 1")
            && counts.contains("without advertised LANs 0")
    );
    for private in ["private-console", "Private location", "10.211"] {
        assert!(!counts.contains(private));
    }
    for (field, value) in [
        ("online", serde_json::json!(false)),
        ("missing_networks", serde_json::json!(false)),
        ("account_networks", serde_json::json!(false)),
        ("can_load_lans", serde_json::json!(true)),
        ("routes", serde_json::json!([])),
    ] {
        let mut bad = data.clone();
        bad["sites"][0][field] = value;
        assert!(parse(bad.to_string().as_bytes()).is_err(), "{field}");
    }
}

#[test]
fn console_suggestions_are_private_bound_to_the_account_and_never_override_policy() {
    let subject = "b".repeat(64);
    let mut site:Console=serde_json::from_str(r#"{"id":"a","host":"a","reference":"default","source":"account","name":"A","online":false,"routes":[]}"#).unwrap();
    let check = |status: &str, subnets: Vec<&str>| {
        parse(serde_json::to_string(&serde_json::json!({"state":"console_lans","console":{"id":"a","subject":subject,"status":status,"subnets":subnets}})).unwrap().as_bytes())
    };
    let Event::ConsoleLans { console } = check("read", vec!["10.1.0.0/24"]).unwrap() else {
        panic!()
    };
    assert!(console.matches(&subject, &site));
    assert!(!console.matches(&"a".repeat(64), &site));
    site.id = "b".to_owned();
    assert!(!console.matches(&subject, &site));
    site.id = "a".to_owned();
    site.account_networks = true;
    assert!(!site.needs_console_lans());
    assert!(!console.matches(&subject, &site));
    assert!(check("denied", vec![]).is_ok());
    assert!(check("denied", vec!["10.1.0.0/24"]).is_err());
    for rows in [
        vec![],
        vec!["8.8.8.0/24"],
        vec!["0.0.0.0/0"],
        vec!["10.1.2.3/32"],
        vec!["10.1.0.0/24"; 2],
    ] {
        assert!(check("read", rows).is_err());
    }
}

#[test]
fn pairing_uses_separate_helper_events_and_never_claims_a_tunnel() {
    let msg = serde_json::to_value(Request::Pair { links: "fixture" }).unwrap();
    assert_eq!(msg, serde_json::json!({"op":"pair","links":"fixture"}));
    let resume = serde_json::to_value(Request::Resume { key: "fixture" }).unwrap();
    assert_eq!(resume, serde_json::json!({"op":"resume","key":"fixture"}));
    assert!(matches!(
        parse(br#"{"state":"paired","pairing":"fixture"}"#),
        Ok(Event::Paired {
            pairing: Some(_),
            error: None,
            ..
        })
    ));
    assert!(matches!(
        parse(br#"{"state":"paired","error":"overlap"}"#),
        Ok(Event::Paired {
            pairing: None,
            error: Some(_),
            ..
        })
    ));
    assert!(parse(br#"{"state":"connected","id":"invitation"}"#).is_err());
}
