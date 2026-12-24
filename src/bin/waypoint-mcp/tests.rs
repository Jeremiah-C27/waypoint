use super::*;
#[test]
fn initialize_then_only_offer_supported_tools() {
    let mut s = Server::default();
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    assert!(s.rpc(list.clone()).unwrap()["error"].is_object());
    s.rpc(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}));
    assert!(
        s.rpc(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .is_none()
    );
    let tools = s.rpc(list).unwrap();
    let entries = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(entries.len(), 4 + CHECKS.len());
    for check in CHECKS {
        assert!(
            entries
                .iter()
                .any(|entry| entry["name"] == format!("waypoint_{check}"))
        );
    }
    assert!(!tools.to_string().contains("route_change"));
}
#[test]
fn reject_destination_and_approval_overrides_before_launch() {
    let mut s = Server::default();
    for args in [
        json!({"site":"other","check":"service_health"}),
        json!({"site":"fixture_north","check":"site_health","approve":true}),
        json!({"site":"fixture_north","check":"site_health","url":"private"}),
    ] {
        assert_eq!(
            s.tool(&json!({"name":"waypoint_request_access","arguments":args})),
            Err("invalid_arguments")
        );
    }
    assert_eq!(
        s.tool(&json!({"name":"waypoint_site_health"})),
        Err("no_session")
    );
    assert!(s.broker.is_none());
}
