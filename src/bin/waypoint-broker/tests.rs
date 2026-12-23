use super::{frame, session::*};
use std::time::{Duration, Instant};

#[test]
fn disconnect_revokes_and_only_allowlisted_results_leave_the_broker() {
    let now = Instant::now();
    let mut session = pending(now);
    session.decide(true, now);
    let shared = std::sync::Mutex::new(super::Preview {
        session,
        code: "00000000".into(),
        entered: String::new(),
        closed: false,
        writing_since: None,
    });
    let mut output = Vec::new();
    let input=b"{\"op\":\"read\",\"scope\":{\"site\":\"fixture_north\",\"check\":\"service_health\",\"conversation\":1}}\n";
    super::serve(&shared, input.as_slice(), &mut output).unwrap();
    let response: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(response.as_object().unwrap().len(), 5);
    assert_eq!(response["synthetic"], true);
    assert_eq!(response["health"], "healthy");
    assert_eq!(response["state"], "active");
    assert_eq!(response["version"], 1);
    assert!(response["seconds_left"].as_u64().unwrap() <= 900);
    let p = shared.into_inner().unwrap();
    assert!(p.closed);
    assert_eq!(p.session.state, State::Revoked);
}

const NORTH: Scope = Scope {
    site: Site::FixtureNorth,
    check: Check::ServiceHealth,
    conversation: 1,
};

#[test]
fn a_read_cannot_start_delivery_inside_the_write_budget_before_expiry() {
    let start = Instant::now();
    let mut session = pending(start);
    session.decide(true, start);
    let mut preview = super::Preview {
        session,
        code: String::new(),
        entered: String::new(),
        closed: false,
        writing_since: None,
    };
    assert!(
        preview
            .begin_delivery(start + Duration::from_millis(899990), true)
            .is_err()
    );
    assert!(preview.writing_since.is_none());
}

#[test]
fn late_health_replies_are_discarded_and_stalled_writes_have_a_deadline() {
    for expire in [false, true] {
        let now = Instant::now();
        let mut session = pending(now);
        session.decide(true, now);
        let reply = session.handle(Request::Read { scope: NORTH }, now);
        assert!(reply.health.is_some());
        let mut preview = super::Preview {
            session,
            code: String::new(),
            entered: String::new(),
            closed: false,
            writing_since: Some(now),
        };
        assert!(!preview.must_stop(now));
        assert!(preview.must_stop(now + Duration::from_secs(2)));
        if expire {
            preview.writing_since = Some(now + Duration::from_secs(899));
            assert!(preview.must_stop(now + Duration::from_secs(900)));
        } else {
            preview.session.revoke();
        }
        preview.writing_since = None;
        let shared = std::sync::Mutex::new(preview);
        let mut output = Vec::new();
        assert!(
            super::deliver(
                &shared,
                &mut output,
                &serde_json::to_vec(&reply).unwrap(),
                true
            )
            .is_err()
        );
        assert!(output.is_empty());
    }
}

fn pending(now: Instant) -> Session {
    let mut session = Session::new(now);
    assert_eq!(
        session
            .handle(
                Request::Pair {
                    version: 1,
                    scope: NORTH
                },
                now
            )
            .state,
        State::Pending
    );
    session
}

#[test]
fn grants_do_not_follow_a_conversation_or_cross_sessions() {
    let now = Instant::now();
    let mut a = pending(now);
    let mut b = pending(now);
    a.decide(true, now);
    assert_eq!(
        a.handle(Request::Read { scope: NORTH }, now).health,
        Some(Health::Healthy)
    );
    for scope in [
        Scope {
            conversation: 2,
            ..NORTH
        },
        Scope {
            site: Site::FixtureSouth,
            ..NORTH
        },
        Scope {
            check: Check::SiteHealth,
            ..NORTH
        },
    ] {
        assert!(a.handle(Request::Read { scope }, now).health.is_none());
    }
    assert!(
        b.handle(Request::Read { scope: NORTH }, now)
            .health
            .is_none()
    );
    assert_eq!((a.reads, a.rejected), (1, 3));
    b.decide(false, now);
    b.decide(true, now);
    assert_eq!(b.state, State::Denied);
    assert_eq!(a.state, State::Active);
}

#[test]
fn consent_is_single_use_even_after_release_or_restart() {
    let now = Instant::now();
    let mut revoked = pending(now);
    revoked.decide(true, now);
    revoked.revoke();
    let mut released = pending(now);
    released.decide(true, now);
    for _ in 0..2 {
        assert_eq!(
            released.handle(Request::Release {}, now).state,
            State::Released
        );
    }
    for mut session in [revoked, released, Session::new(now)] {
        session.decide(true, now);
        assert!(
            session
                .handle(Request::Read { scope: NORTH }, now)
                .health
                .is_none()
        );
    }
}

#[test]
fn status_cannot_extend_deadlines() {
    let now = Instant::now();
    let mut s = pending(now);
    s.decide(true, now + Duration::from_secs(60));
    assert_eq!(s.state, State::Expired);
    let mut s = pending(now);
    s.decide(true, now);
    assert_eq!(
        s.handle(Request::Status {}, now + Duration::from_secs(899))
            .seconds_left,
        1
    );
    assert!(
        s.handle(
            Request::Read { scope: NORTH },
            now + Duration::from_secs(900)
        )
        .health
        .is_none()
    );
    assert_eq!(s.state, State::Expired);
}

#[test]
fn protocol_rejects_control_fields_and_unbounded_frames() {
    for text in [
        "{\"op\":\"approve\"}\n",
        "{\"op\":\"status\",\"password\":\"fixture\"}\n",
        "{\"op\":\"release\"}",
    ] {
        assert!(frame(&mut text.as_bytes()).is_err());
    }
    assert!(frame(&mut vec![b'x'; 4097].as_slice()).is_err());
    let mut s = Session::new(Instant::now());
    assert_eq!(
        s.handle(
            Request::Pair {
                version: 2,
                scope: NORTH
            },
            Instant::now()
        )
        .state,
        State::Denied
    );
    assert!(s.scope.is_none());
}
