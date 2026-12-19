use super::*;

fn profile() -> Profile {
    Profile::new("Rack A", "192.0.2.5", "623", "tech", 17).unwrap()
}

#[test]
fn only_one_named_controller_and_encrypted_suite_are_accepted() {
    for bad in [
        "0.0.0.0",
        "224.0.0.1",
        "office/24",
        "https://host/",
        "a b",
        "1.2.3.4:623",
    ] {
        assert!(
            Profile::new("Lab", bad, "623", "tech", 17).is_err(),
            "{bad}"
        );
    }
    for cipher in [0, 1, 2, 4, 15] {
        assert!(Profile::new("Lab", "office", "623", "tech", cipher).is_err());
    }
    let profile = Profile::new("", "BMC.office.test", "623", "User", 3).unwrap();
    assert_eq!(profile.name, "bmc.office.test");
    assert!(profile.validate().is_ok());
    assert!(Profile::new("Lab", "::1", "0", "tech", 17).is_err());
    assert!(Profile::new("Lab", "::1", "623", &"x".repeat(17), 17).is_err());
    assert!(invalid_password(""));
    assert!(invalid_password("ab\ncd"));
    assert!(invalid_password(&"x".repeat(21)));
    assert!(!invalid_password("a sample password"));
}

#[test]
fn saved_profiles_cannot_retarget_a_keyring_entry() {
    let first = profile();
    for other in [
        Profile {
            host: "192.0.2.6".into(),
            ..first.clone()
        },
        Profile {
            port: 624,
            ..first.clone()
        },
        Profile {
            user: "other".into(),
            ..first.clone()
        },
        Profile {
            cipher: 3,
            ..first.clone()
        },
    ] {
        assert_ne!(first.account(), other.account());
    }
    let login = Login::new(first, Zeroizing::new("fixture-only".into())).unwrap();
    let stored = serde_json::to_string(&login.profile).unwrap();
    assert!(!stored.contains("fixture-only") && !stored.contains("password"));
    assert!(
        serde_json::from_str::<Profile>(&stored.replace("{", "{\"password\":\"invalid\","))
            .is_err()
    );
}

#[test]
fn stale_or_invalid_power_requests_never_reach_the_client() {
    let info = Summary {
        on: true,
        id: "00112233445566778899aabbccddeeff".into(),
        ..Default::default()
    };
    assert!(!Action::On.allowed(&info));
    assert!(Action::Cycle.allowed(&info));
    assert!(!Action::Off.allowed(&Summary::default()));
    for id in ["", "0", &"0".repeat(32), &"f".repeat(32), &"z".repeat(32)] {
        assert!(!Action::Off.allowed(&Summary {
            id: id.into(),
            on: true,
            ..Default::default()
        }));
    }
    assert!(matches!(
        Reply::parse(b"not json", false, Operation::Read(Tab::Overview)),
        Err(Problem::InvalidResponse)
    ));
    assert!(matches!(
        Reply::parse(b"not json", true, Operation::Control(Action::Reset)),
        Err(Problem::Uncertain)
    ));
    assert!(matches!(
        Reply::parse(br#"{"accepted":true}"#, false, Operation::Read(Tab::Events)),
        Err(Problem::InvalidResponse)
    ));
}

#[test]
fn confirmation_never_uses_an_outdated_server_state() {
    let mut info = Summary {
        on: true,
        id: "00112233445566778899aabbccddeeff".into(),
        ..Default::default()
    };
    let target = profile();
    let confirmation = Confirmation::new(Action::Cycle, &target, &info);
    assert!(!confirmation.matches(&target, &info, "Rack A"));
    assert!(confirmation.matches(&target, &info, "192.0.2.5"));
    assert!(!confirmation.matches(
        &Profile {
            user: "other".into(),
            ..target.clone()
        },
        &info,
        "192.0.2.5"
    ));
    info.on = false;
    assert!(!confirmation.matches(&target, &info, "192.0.2.5"));
    info.on = true;
    info.id = "10112233445566778899aabbccddeeff".into();
    assert!(!confirmation.matches(&target, &info, "192.0.2.5"));
}

#[test]
fn malformed_and_wrong_view_replies_cannot_look_like_empty_logs() {
    for response in [
        r#"{}"#,
        r#"{"view":"inventory"}"#,
        r#"{"view":"overview","summary":{"id":"","faults":[],"fields":[],"on":true}}"#,
    ] {
        assert!(matches!(
            Reply::parse(response.as_bytes(), false, Operation::Read(Tab::Events)),
            Err(Problem::InvalidResponse)
        ));
    }
    assert!(
        Reply::parse(br#"{"view":"events"}"#, false, Operation::Read(Tab::Events))
            .unwrap()
            .events
            .is_empty()
    );
    assert!(matches!(
        Reply::parse(
            br#"{"error":"timeout"}"#,
            true,
            Operation::Control(Action::Reset)
        ),
        Err(Problem::Uncertain)
    ));
}

#[test]
#[ignore = "uses the current disposable OS keyring"]
fn ipmi_keyring_roundtrip() {
    let profile = Profile::new(
        "Test",
        &format!("check-{}.invalid", std::process::id()),
        "623",
        "lab",
        17,
    )
    .unwrap();
    let login = Login::new(profile.clone(), Zeroizing::new("fixture-only".into())).unwrap();
    login.save_password().unwrap();
    assert_eq!(load_password(&profile).unwrap().as_str(), "fixture-only");
    assert!(
        load_password(&Profile {
            user: "LAB".to_owned(),
            ..profile.clone()
        })
        .is_err()
    );
    forget_password(&profile).unwrap();
    assert!(load_password(&profile).is_err());
    forget_password(&profile).unwrap();
}

#[test]
#[ignore = "requires the isolated OpenIPMI fixture and the packaged helper"]
fn read_simulated_ipmi_controller() {
    assert_eq!(std::env::var("WAYPOINT_DISPOSABLE_VM").as_deref(), Ok("1"));
    assert_eq!(
        std::env::var("WAYPOINT_IPMI_TEST").as_deref(),
        Ok("loopback")
    );
    let profile = Profile::new("Rack A", "127.0.0.1", "1623", "tech", 3).unwrap();
    let login = Login::new(profile, Zeroizing::new("example-lab-only".into())).unwrap();
    let addr = resolve(&login.profile.host).unwrap();
    let read = |tab, id: &str| request(&login, addr, Operation::Read(tab), id, None, || true);
    let summary = read(Tab::Overview, "").unwrap().summary.unwrap();
    assert_eq!(summary.id, "00112233445566778899aabbccddeeff");
    assert!(summary.on);
    assert!(matches!(
        read(Tab::Overview, "10112233445566778899aabbccddeeff"),
        Err(Problem::Changed)
    ));
    let sensors = read(Tab::Sensors, &summary.id).unwrap();
    assert_eq!(sensors.sensors.len(), 4);
    assert_eq!(sensors.sensors.iter().filter(|s| s.attention()).count(), 1);
    assert!(
        sensors
            .sensors
            .iter()
            .any(|s| s.name == "System fan" && s.value == "3750 RPM")
    );
    let log = read(Tab::Events, &summary.id).unwrap();
    assert_eq!(log.events.len(), 1);
    assert!(log.events[0].source.contains("Temperature"));
    let fru = read(Tab::Inventory, &summary.id).unwrap();
    assert!(
        fru.inventory
            .iter()
            .any(|f| f.name == "Serial number" && f.value == "LAB-0001")
    );
    assert!(matches!(
        request(
            &login,
            addr,
            Operation::Control(Action::Off),
            &summary.id,
            Some(false),
            || true
        ),
        Err(Problem::Changed)
    ));
    assert!(matches!(
        request(
            &login,
            addr,
            Operation::Control(Action::Off),
            &summary.id,
            Some(true),
            || false
        ),
        Err(Problem::Network)
    ));
    assert!(
        read(Tab::Overview, &summary.id)
            .unwrap()
            .summary
            .unwrap()
            .on
    );

    // The only controlled process is the sleep command in the isolated simulator.
    for (action, was_on) in [(Action::Off, true), (Action::On, false)] {
        let ack = request(
            &login,
            addr,
            Operation::Control(action),
            &summary.id,
            Some(was_on),
            || true,
        )
        .unwrap();
        assert!(ack.accepted);
        let start = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let now = read(Tab::Overview, &summary.id).unwrap().summary.unwrap();
            if now.on != was_on {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(12),
                "simulator did not apply the power command"
            );
        }
    }
}
