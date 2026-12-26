use super::{Duration, Instant, State};
use crate::network::{Job, LinkKind};

#[derive(Default)]
pub(super) struct Poll {
    job: Job<(u64, Option<String>)>,
    next: Option<Instant>,
}

impl Poll {
    pub(super) fn reset(&mut self) {
        // Keep an older worker until it finishes. Its revision prevents reuse.
        self.next = None;
    }
}

impl State {
    pub(super) fn record_wifi(&mut self, ssid: &str, now: Instant) -> bool {
        if ssid.is_empty() {
            return false;
        }
        self.wifi_poll.next = Some(now + Duration::from_secs(15));
        if !self.observe_ssid(ssid) {
            return false;
        }
        self.invalidate_checks();
        true
    }

    pub(super) fn poll_wifi(
        &mut self,
        now: Instant,
        read: impl FnOnce(&str) -> Option<String> + Send + 'static,
    ) -> bool {
        let result = self.wifi_poll.job.poll();
        if !self.settings.onboarded
            || self.routes_changing
            || self.link.kind != LinkKind::Wifi
            || self.link.device.is_empty()
            || self.wifi_poll.next.is_some_and(|next| now < next)
        {
            return false;
        }
        if let Some((revision, ssid)) = result
            && revision == self.revision
        {
            if let Some(name) = ssid.filter(|s| !s.is_empty()) {
                return self.record_wifi(&name, now);
            }
            // Permission failures and incomplete reports are not a disconnect.
            self.wifi_poll.next = Some(now + Duration::from_secs(60));
        } else if !self.wifi_poll.job.busy() {
            let device = self.link.device.clone();
            let revision = self.revision;
            self.wifi_poll.job.start(move || (revision, read(&device)));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::Interval,
        monitor::Monitor,
        network::{Link, Verdict},
    };
    use std::{sync::mpsc, thread};

    fn wifi(adapter: &str) -> Link {
        Link {
            device: adapter.into(),
            kind: LinkKind::Wifi,
            address4: Some("192.0.2.7".into()),
            gateway4: Some("192.0.2.1".parse().unwrap()),
            has_ipv4: true,
            ..Default::default()
        }
    }

    fn settle(state: &mut State, now: Instant) -> bool {
        let mut changed = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while state.wifi_poll.job.busy() {
            assert!(Instant::now() < deadline);
            changed |= state.poll_wifi(now, |_| None);
            thread::yield_now();
        }
        changed
    }

    fn sample(state: &mut State, now: Instant, ssid: Option<&'static str>) -> bool {
        let (tx, rx) = mpsc::channel();
        assert!(!state.poll_wifi(now, move |device| {
            tx.send((thread::current().id(), device.to_owned()))
                .unwrap();
            ssid.map(str::to_owned)
        }));
        let (worker, adapter) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_ne!(worker, thread::current().id());
        assert_eq!(adapter, state.link.device);
        settle(state, now)
    }

    fn skipped(state: &mut State, now: Instant) {
        assert!(!state.poll_wifi(now, |_| None));
        assert!(!state.wifi_poll.job.busy());
    }

    #[test]
    fn hidden_manual_monitor_rechecks_only_on_a_confirmed_ssid_switch() {
        let m = Monitor::without_workers(Default::default());
        let mut state = m.lock();
        state.dashboard_visible = false;
        state.settings.interval = Interval::Manual;
        state.update_link(wifi("Wi-Fi"));
        state.verdict = Some(Verdict::Online);
        let revision = state.revision;
        let now = Instant::now();
        skipped(&mut state, now);
        state.settings.onboarded = true;
        assert!(!sample(&mut state, now, Some("Office")));
        skipped(&mut state, now + Duration::from_secs(14));
        assert!(!sample(&mut state, now + Duration::from_secs(15), None));
        skipped(&mut state, now + Duration::from_secs(74));
        assert!(!sample(
            &mut state,
            now + Duration::from_secs(75),
            Some("Office")
        ));
        assert_eq!(state.revision, revision);
        assert_eq!(state.verdict, Some(Verdict::Online));
        assert!(sample(
            &mut state,
            now + Duration::from_secs(90),
            Some("Guest")
        ));
        assert_eq!(state.revision, revision + 1);
        assert!(state.verdict.is_none());
        assert_eq!(state.settings.interval, Interval::Manual);
        assert!(!state.public_lookup());
    }

    #[test]
    fn newer_page_readings_and_adapter_changes_supersede_background_work() {
        let m = Monitor::without_workers(Default::default());
        let mut state = m.lock();
        let now = Instant::now();
        state.settings.onboarded = true;
        skipped(&mut state, now);
        state.update_link(wifi("Wi-Fi"));
        assert!(!state.poll_wifi(now, |_| Some("Old".into())));
        assert!(!state.record_wifi("New", now));
        assert!(!settle(&mut state, now));
        assert_eq!(state.last_ssid.as_deref(), Some("New"));
        skipped(&mut state, now + Duration::from_secs(10));
        state.update_link(wifi("USB Wi-Fi"));
        assert!(!sample(
            &mut state,
            now + Duration::from_secs(10),
            Some("Other")
        ));
        assert_eq!(state.last_ssid.as_deref(), Some("Other"));
    }
}
