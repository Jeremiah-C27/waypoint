use super::{frame, session::*};
use std::{
    io,
    sync::Mutex,
    time::{Duration, Instant},
};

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

const SOUTH: Scope = Scope {
    site: Site::FixtureSouth,
    ..NORTH
};
const CODE: &str = "0A1B2C3D";

fn active(now: Instant) -> Session {
    let mut session = pending(now);
    session.decide(true, now);
    session
}

fn preview(session: Session) -> super::Preview {
    super::Preview {
        session,
        code: CODE.into(),
        entered: String::new(),
        closed: false,
        writing_since: None,
    }
}

fn audit(session: &Session) -> Vec<Event> {
    session.events.iter().map(|(_, event)| *event).collect()
}

fn read_line(scope: Scope) -> String {
    format!("{}\n", serde_json::json!({"op": "read", "scope": scope}))
}

fn replies(output: &[u8]) -> Vec<serde_json::Value> {
    output
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

#[test]
fn refusals_share_one_wire_shape_and_keep_the_reason_local() {
    let now = Instant::now();
    let mut session = active(now);
    let refused: Vec<_> = [
        Scope {
            conversation: 2,
            ..NORTH
        },
        SOUTH,
        Scope {
            check: Check::RouteStatus,
            ..NORTH
        },
    ]
    .into_iter()
    .map(|scope| serde_json::to_value(session.handle(Request::Read { scope }, now)).unwrap())
    .collect();
    assert_eq!(
        refused[0],
        serde_json::json!({
            "version": 1,
            "synthetic": true,
            "state": "denied",
            "seconds_left": 900
        })
    );
    assert!(refused.iter().all(|reply| *reply == refused[0]));
    assert_eq!(
        audit(&session),
        [
            Event::Requested,
            Event::Allowed,
            Event::Refused(Refusal::Caller),
            Event::Refused(Refusal::Tenant),
            Event::Refused(Refusal::Check),
        ]
    );
    assert_eq!((session.reads, session.rejected), (0, 3));
}

#[test]
fn equal_conversation_numbers_do_not_join_tenants() {
    let now = Instant::now();
    let mut north = active(now);
    let mut south = Session::new(now);
    south.handle(
        Request::Pair {
            version: 1,
            scope: SOUTH,
        },
        now,
    );
    south.decide(true, now);
    assert!(
        north
            .handle(Request::Read { scope: SOUTH }, now)
            .health
            .is_none()
    );
    assert!(
        south
            .handle(Request::Read { scope: NORTH }, now)
            .health
            .is_none()
    );
    assert_eq!(
        north.handle(Request::Read { scope: NORTH }, now).health,
        Some(Health::Healthy)
    );
    north.revoke();
    assert!(
        north
            .handle(Request::Read { scope: NORTH }, now)
            .health
            .is_none()
    );
    assert_eq!(
        south.handle(Request::Read { scope: SOUTH }, now).health,
        Some(Health::Unavailable)
    );
    assert_eq!(south.state, State::Active);
}

#[test]
fn a_second_pairing_cannot_rebind_a_caller_or_reveal_the_code() {
    let now = Instant::now();
    let shared = Mutex::new(preview(Session::new(now)));
    let pair = |scope: Scope| {
        format!(
            "{}\n",
            serde_json::json!({"op": "pair", "version": 1, "scope": scope})
        )
    };
    let other = Scope {
        conversation: 2,
        ..SOUTH
    };
    let mut output = Vec::new();
    let input = pair(NORTH) + &pair(other);
    super::serve(&shared, input.as_bytes(), &mut output).unwrap();
    let replies = replies(&output);
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["pairing"], CODE);
    assert_eq!(replies[1]["state"], "denied");
    assert!(replies[1].get("pairing").is_none());
    assert_eq!(shared.into_inner().unwrap().session.scope, Some(NORTH));

    let mut session = active(now);
    let reply = session.handle(
        Request::Pair {
            version: 1,
            scope: other,
        },
        now,
    );
    assert_eq!(reply.state, State::Denied);
    assert_eq!((session.scope, session.state), (Some(NORTH), State::Active));
    assert!(
        session
            .handle(Request::Read { scope: other }, now)
            .health
            .is_none()
    );
}

#[test]
fn approval_requires_the_matching_code() {
    let now = Instant::now();
    let mut p = preview(pending(now));
    for entered in ["", "0A1B2C3", "0A1B2C3E", "0A1B2C3D0"] {
        p.entered = entered.into();
        p.decide(true, now);
        assert_eq!(p.session.state, State::Pending);
    }
    p.entered = CODE.to_ascii_lowercase();
    p.decide(true, now);
    assert_eq!(p.session.state, State::Active);
    assert!(p.code.is_empty() && p.entered.is_empty());

    let mut blank = preview(pending(now));
    blank.code.clear();
    blank.decide(true, now);
    assert_eq!(blank.session.state, State::Pending);
    blank.decide(false, now);
    assert_eq!(blank.session.state, State::Denied);
}

#[test]
fn expiry_discards_the_code_and_a_late_approval() {
    let start = Instant::now();
    let late = start + Duration::from_secs(60);
    for session in [Session::new(start), pending(start)] {
        let mut p = preview(session);
        p.entered = CODE.into();
        assert!(!p.must_stop(late));
        assert_eq!(p.session.state, State::Expired);
        assert!(p.code.is_empty() && p.entered.is_empty());
        p.entered = CODE.into();
        p.decide(true, late);
        assert_eq!(p.session.state, State::Expired);
    }
}

#[test]
fn expiry_is_audited_once_and_later_reads_are_refused() {
    let start = Instant::now();
    let end = start + Duration::from_secs(900);
    let mut session = active(start);
    for _ in 0..3 {
        assert_eq!(
            session.handle(Request::Status {}, end).state,
            State::Expired
        );
    }
    session.revoke();
    let reply = session.handle(Request::Read { scope: NORTH }, end);
    assert!(reply.health.is_none() && reply.observed_at.is_none());
    assert_eq!(
        audit(&session),
        [
            Event::Requested,
            Event::Allowed,
            Event::Expired,
            Event::Refused(Refusal::Inactive),
        ]
    );
}

#[test]
fn an_expired_status_can_be_delivered_within_the_write_budget() {
    let start = Instant::now();
    let end = start + Duration::from_secs(900);
    let mut p = preview(active(start));
    assert!(!p.must_stop(end));
    p.begin_delivery(end, false).unwrap();
    assert!(!p.must_stop(end));
    assert!(p.must_stop(end + Duration::from_secs(2)));
}

#[test]
fn closing_the_window_scrubs_pending_input_even_if_the_reader_is_blocked() {
    let mut p = preview(pending(Instant::now()));
    p.entered = CODE.into();
    let shared = std::sync::Arc::new(Mutex::new(p));
    drop(super::Window(shared.clone()));
    let p = shared.lock().unwrap();
    assert!(p.closed && p.code.is_empty() && p.entered.is_empty());
    assert_eq!(p.session.state, State::Revoked);
}

#[test]
fn expiry_precedes_malformed_input_at_the_deadline() {
    let start = Instant::now();
    let mut p = preview(active(start));
    let deadline = start + Duration::from_secs(900);
    p.finish(deadline, true);
    assert_eq!(p.session.state, State::Expired);
    assert_eq!(
        &audit(&p.session)[2..],
        &[Event::Expired, Event::Refused(Refusal::Malformed)]
    );
    assert!(
        p.session
            .events
            .iter()
            .skip(2)
            .all(|(at, _)| *at == deadline)
    );
}

#[test]
fn release_closes_the_pipe_without_replacing_a_terminal_reason() {
    let now = Instant::now();
    let mut denied = pending(now);
    denied.decide(false, now);
    let mut revoked = active(now);
    revoked.revoke();
    let mut expired = active(now);
    expired.tick(now + Duration::from_secs(900));
    for session in [denied, revoked, expired] {
        let state = session.state;
        let events = audit(&session);
        let shared = Mutex::new(preview(session));
        let mut output = Vec::new();
        let input = b"{\"op\":\"release\"}\n{\"op\":\"status\"}\n";
        super::serve(&shared, &input[..], &mut output).unwrap();
        assert_eq!(replies(&output).len(), 1);
        let p = shared.into_inner().unwrap();
        assert!(p.closed);
        assert_eq!(p.session.state, state);
        assert_eq!(audit(&p.session), events);
    }
}

#[test]
fn a_cancelled_request_cannot_be_approved_later() {
    for (input, state, last) in [
        ("{\"op\":\"release\"}\n", State::Released, Event::Released),
        ("", State::Revoked, Event::Disconnected),
    ] {
        let now = Instant::now();
        let shared = Mutex::new(preview(pending(now)));
        super::serve(&shared, input.as_bytes(), io::sink()).unwrap();
        let mut p = shared.into_inner().unwrap();
        assert!(p.closed && p.code.is_empty());
        p.code = CODE.into();
        p.entered = CODE.into();
        p.decide(true, now);
        assert_eq!(p.session.state, state);
        assert_eq!(audit(&p.session), [Event::Requested, last]);
        assert!(p.begin_delivery(now, false).is_err());
    }
}

#[test]
fn claimed_identity_or_approval_fields_end_the_grant() {
    for input in [
        "{\"op\":\"read\",\"tenant\":\"fixture_south\",\"scope\":{\"site\":\"fixture_north\",\"check\":\"service_health\",\"conversation\":1}}\n",
        "{\"op\":\"read\",\"scope\":{\"site\":\"fixture_north\",\"check\":\"service_health\",\"conversation\":1,\"caller\":\"operator\"}}\n",
        "{\"op\":\"read\",\"scope\":{\"site\":\"office\",\"check\":\"service_health\",\"conversation\":1}}\n",
        "{\"op\":\"approve\"}\n",
    ] {
        let shared = Mutex::new(preview(active(Instant::now())));
        let mut output = Vec::new();
        let input = input.to_owned() + &read_line(NORTH);
        assert!(super::serve(&shared, input.as_bytes(), &mut output).is_err());
        assert!(output.is_empty());
        let p = shared.into_inner().unwrap();
        assert_eq!((p.session.state, p.session.reads), (State::Revoked, 0));
        assert_eq!(
            audit(&p.session),
            [
                Event::Requested,
                Event::Allowed,
                Event::Refused(Refusal::Malformed),
                Event::Disconnected,
            ]
        );
    }
}

struct Broken;

impl io::Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
}

#[test]
fn undelivered_results_are_audited_and_end_the_grant() {
    let shared = Mutex::new(preview(active(Instant::now())));
    assert!(super::serve(&shared, read_line(NORTH).as_bytes(), Broken).is_err());
    let p = shared.into_inner().unwrap();
    assert_eq!(p.session.state, State::Revoked);
    assert_eq!(
        audit(&p.session),
        [
            Event::Requested,
            Event::Allowed,
            Event::Read,
            Event::Undelivered,
            Event::Disconnected,
        ]
    );

    let now = Instant::now();
    let mut p = preview(active(now));
    p.session.handle(Request::Read { scope: NORTH }, now);
    p.session.revoke();
    assert!(p.begin_delivery(now, true).is_err());
    assert_eq!(
        audit(&p.session)[2..],
        [Event::Read, Event::Revoked, Event::Undelivered]
    );
}

#[test]
fn repeated_checks_cannot_push_decisions_out_of_the_audit() {
    let now = Instant::now();
    let mut session = active(now);
    for _ in 0..100 {
        session.handle(Request::Read { scope: NORTH }, now);
        session.handle(Request::Read { scope: SOUTH }, now);
    }
    session.revoke();
    let events = audit(&session);
    assert_eq!(events.len(), 64);
    assert_eq!(events[..2], [Event::Requested, Event::Allowed]);
    assert_eq!(events[63], Event::Revoked);
    assert_eq!(session.dropped, 139);
    assert_eq!((session.reads, session.rejected), (100, 100));
}
