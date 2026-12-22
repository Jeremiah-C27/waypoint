use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const PROFILES: &str = "pineapple-alerts.json";
const COOLDOWN: Duration = Duration::from_secs(60);
type Profiles = BTreeMap<String, Profile>;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    name: String,
    enabled: bool,
    cpu: u8,
    ram: u8,
    temp: u8,
    reboot: bool,
    disconnect: bool,
    reconnect: bool,
    interface: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            cpu: 90,
            ram: 90,
            temp: 80,
            reboot: true,
            disconnect: true,
            reconnect: false,
            interface: true,
        }
    }
}

impl Profile {
    fn normalize(&mut self) {
        self.name = self
            .name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(48)
            .collect();
        self.cpu = self.cpu.clamp(5, 100);
        self.ram = self.ram.clamp(5, 100);
        self.temp = self.temp.clamp(30, 150);
    }
}

#[derive(Default)]
struct Alarm {
    active: bool,
    sent: Option<Instant>,
}

impl Alarm {
    fn fire(&mut self, now: Instant) -> bool {
        if self
            .sent
            .is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN)
        {
            return false;
        }
        self.sent = Some(now);
        true
    }

    fn high(&mut self, now: Instant, sample: Option<f32>, threshold: u8) -> bool {
        let Some(value) = sample.filter(|n| n.is_finite()) else {
            return false;
        };
        let limit = f32::from(threshold);
        if value <= limit - 5. {
            self.active = false;
        }
        if value >= limit && !self.active {
            self.active = true;
            return self.fire(now);
        }
        false
    }
}

#[derive(Default)]
pub(super) struct Alerts {
    key: String,
    profile: Profile,
    draft: Profile,
    error: Option<String>,
    uptime: Option<u64>,
    connected: bool,
    firmware_notified: bool,
    up: HashSet<String>,
    limits: [Alarm; 3],
    disconnected: Alarm,
    rebooted: Alarm,
    down: Alarm,
}

impl Alerts {
    pub(super) fn select(&mut self, identity: &str) {
        if identity.is_empty() {
            *self = Self::default();
            return;
        }
        let key = format!("{:x}", Sha256::digest(identity.as_bytes()));
        if key == self.key {
            return;
        }
        *self = Self {
            key,
            ..Default::default()
        };
        match config::load_json::<Profiles>(PROFILES) {
            Ok(mut profiles) => {
                self.profile = profiles.remove(&self.key).unwrap_or_default();
                self.profile.normalize();
                self.draft = self.profile.clone();
            }
            Err(error) => self.error = Some(error),
        }
    }

    #[cfg(windows)]
    pub(super) fn reconnect(&self) -> bool {
        !self.key.is_empty() && self.profile.reconnect
    }

    pub(super) fn name(&self) -> &str {
        &self.profile.name
    }

    fn save(&mut self) -> Result<(), String> {
        self.draft.normalize();
        let mut profiles = config::load_json::<Profiles>(PROFILES)?;
        if self.draft == Profile::default() {
            profiles.remove(&self.key);
        } else {
            profiles.insert(self.key.clone(), self.draft.clone());
        }
        config::save_json(PROFILES, &profiles)?;
        self.profile = self.draft.clone();
        self.limits = Default::default();
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        now: Instant,
        r: Option<&Reading>,
        cpu: Option<f32>,
    ) -> Vec<&'static str> {
        let mut events = Vec::new();
        let p = &self.profile;
        if self.key.is_empty() || !p.enabled {
            self.connected = false;
            self.uptime = None;
            self.up.clear();
            return events;
        }
        let Some(r) = r else {
            if self.connected && p.disconnect && self.disconnected.fire(now) {
                events.push("Device disconnected");
            }
            self.connected = false;
            self.up.clear();
            return events;
        };
        self.connected = true;
        if !self.firmware_notified && inventory::newer_firmware(r.health.firmware.as_deref()) {
            self.firmware_notified = true;
            events.push("Newer Mark VII firmware available");
        }
        if self
            .uptime
            .replace(r.uptime)
            .is_some_and(|old| old > r.uptime)
        {
            self.up.clear();
            for alarm in &mut self.limits {
                alarm.active = false;
            }
            if p.reboot && self.rebooted.fire(now) {
                events.push("Device restarted");
            }
        }
        for (alarm, (value, threshold, message)) in self.limits.iter_mut().zip([
            (cpu, p.cpu, "High CPU usage"),
            (
                r.health.ram.map(|ram| ram as f32),
                p.ram,
                "High memory usage",
            ),
            (r.health.temperature, p.temp, "High temperature"),
        ]) {
            if alarm.high(now, value, threshold) {
                events.push(message);
            }
        }
        self.up
            .retain(|name| r.health.interfaces.contains_key(name));
        for (name, status) in &r.health.interfaces {
            match status.state {
                "Up" if !self.up.contains(name) => {
                    self.up.insert(name.clone());
                }
                "Down" | "Link down" | "Disabled"
                    if self.up.remove(name) && p.interface && self.down.fire(now) =>
                {
                    events.push("Wireless interface down");
                }
                _ => {}
            }
        }
        events
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if self.key.is_empty() {
            description(ui, "Connect a verified device to customize alerts.");
            return;
        }
        crate::widgets::collapsing(ui, "Device name and alerts", |ui| {
            let p = &mut self.draft;
            ui.add(widgets::edit(
                egui::TextEdit::singleline(&mut p.name)
                    .hint_text("Device name")
                    .desired_width(240.)
                    .char_limit(48),
            ));
            #[cfg(windows)]
            crate::widgets::checkbox(
                ui,
                &mut p.reconnect,
                "Reconnect using saved password on USB return",
            );
            crate::widgets::checkbox(ui, &mut p.enabled, "Health alerts");
            ui.add_enabled_ui(p.enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (label, limit, range, unit) in [
                        ("CPU", &mut p.cpu, 5..=100, "%"),
                        ("RAM", &mut p.ram, 5..=100, "%"),
                        ("Temp", &mut p.temp, 30..=150, " °C"),
                    ] {
                        ui.label(label);
                        ui.add(egui::DragValue::new(limit).range(range).suffix(unit));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    crate::widgets::checkbox(ui, &mut p.reboot, "Restart");
                    crate::widgets::checkbox(ui, &mut p.disconnect, "Disconnect");
                    crate::widgets::checkbox(ui, &mut p.interface, "Interface down");
                });
            });
            if let Some(error) = &self.error {
                description(ui, error);
            }
            ui.horizontal_wrapped(|ui| {
                if Button::primary("Save")
                    .size(Size::Small)
                    .enabled(self.profile != self.draft || self.error.is_some())
                    .show(ui)
                    .clicked()
                {
                    self.error = self.save().err();
                }
                if Button::ghost("Reset").size(Size::Small).show(ui).clicked() {
                    self.draft = Profile::default();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn alerts() -> Alerts {
        Alerts {
            key: "fixture".into(),
            ..Default::default()
        }
    }

    #[test]
    fn alerts_rearm_after_recovery_and_never_repeat_while_high() {
        let mut alarm = Alarm::default();
        let t = Instant::now();
        assert!(alarm.high(t, Some(90.), 90));
        assert!(!alarm.high(t, Some(85.), 90));
        assert!(!alarm.high(t, Some(99.), 90));
        let later = t + COOLDOWN;
        assert!(!alarm.high(later, None, 90));
        assert!(!alarm.high(later, Some(88.), 90));
        assert!(!alarm.high(later, Some(91.), 90));
        assert!(!alarm.high(later, Some(84.), 90));
        assert!(alarm.high(later, Some(97.), 90));
    }

    #[test]
    fn reports_only_confirmed_interface_failures() {
        let mut a = alerts();
        let now = Instant::now();
        let mut r = Reading {
            identity: None,
            uptime: 1,
            health: Default::default(),
            links: vec![],
        };
        for (state, expected) in [
            ("Down", false),
            ("Up", false),
            ("State unknown", false),
            ("Link down", true),
            ("Down", false),
        ] {
            r.health.interfaces.insert(
                "wlan2".into(),
                pineapple::InterfaceHealth {
                    bytes: None,
                    packets: None,
                    channel: None,
                    state,
                    totals: None,
                },
            );
            assert_eq!(
                a.record(now, Some(&r), None)
                    .contains(&"Wireless interface down"),
                expected
            );
        }
    }

    #[test]
    fn settings_do_not_opt_in_to_reconnect_and_respect_bounds() {
        let mut profile: Profile =
            serde_json::from_str(r#"{"name":"  Office  ","cpu":255,"temp":0}"#).unwrap();
        profile.normalize();
        assert_eq!(profile.name, "Office");
        assert_eq!(profile.cpu, 100);
        assert_eq!(profile.temp, 30);
        assert!(!profile.reconnect);
    }

    #[test]
    fn detects_single_disconnect_and_restart_without_leaking_previous_identity() {
        let mut alerts = alerts();
        let t = Instant::now();
        let mut r = Reading {
            identity: None,
            uptime: 50,
            health: Default::default(),
            links: vec![],
        };
        assert!(alerts.record(t, None, None).is_empty());
        assert_eq!(alerts.record(t, Some(&r), Some(91.)), ["High CPU usage"]);
        assert_eq!(alerts.record(t, None, None), ["Device disconnected"]);
        assert!(alerts.record(t, None, None).is_empty());
        r.uptime = 1;
        assert_eq!(alerts.record(t, Some(&r), None), ["Device restarted"]);
        alerts.select("");
        assert!(alerts.record(t + COOLDOWN, None, None).is_empty());
    }
}
