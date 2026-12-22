use super::*;
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Compliance {
    checks: [Option<bool>; 6],
    evidence: [String; 6],
    baseline: Option<[Option<bool>; 6]>,
    #[serde(skip)]
    import: String,
    #[serde(skip)]
    message: String,
}
const ITEMS: [(&str, &str, &str); 6] = [
    (
        "wpa",
        "WPA policy",
        "Require WPA3 where supported; otherwise WPA2-AES only. Disable WEP, TKIP, and open access.",
    ),
    (
        "pmf",
        "Protected management frames",
        "Require PMF on WPA3 and enable it wherever clients support it.",
    ),
    (
        "guest",
        "Guest isolation",
        "Block guest-to-LAN access and verify client isolation where required.",
    ),
    (
        "vlan",
        "VLAN consistency",
        "Confirm SSID, AP, and switch port VLAN assignments match the approved design.",
    ),
    (
        "cert",
        "Enterprise certificate policy",
        "Validate server certificates and names; prohibit user bypass of trust warnings.",
    ),
    (
        "firmware",
        "Firmware lifecycle",
        "Use supported firmware and track security updates against a defined review cadence.",
    ),
];
#[derive(serde::Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    encryption: Option<String>,
    management_frames: Option<String>,
    guest_lan_blocked: Option<bool>,
    guest_peers_isolated: Option<bool>,
    vlan_ids: Option<[u16; 3]>,
    validate_ca: Option<bool>,
    validate_server_name: Option<bool>,
    supported_release: Option<bool>,
    updates_reviewed: Option<bool>,
}
fn paired(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}
fn settings(input: &str) -> Result<[Option<bool>; 6], ()> {
    let c: Settings = serde_json::from_str(input).map_err(|_| ())?;
    let wpa = match c.encryption.as_deref() {
        Some("wpa2-aes" | "wpa3") => Some(true),
        Some("open" | "wep" | "tkip") => Some(false),
        None => None,
        _ => return Err(()),
    };
    let pmf = match c.management_frames.as_deref() {
        Some("required") => Some(true),
        Some("disabled") => Some(false),
        Some("optional") => c.encryption.as_deref().map(|s| s == "wpa2-aes"),
        None => None,
        _ => return Err(()),
    };
    let vlan = c
        .vlan_ids
        .map(|[a, b, c]| (1..=4094).contains(&a) && a == b && b == c);
    Ok([
        wpa,
        pmf,
        paired(c.guest_lan_blocked, c.guest_peers_isolated),
        vlan,
        paired(c.validate_ca, c.validate_server_name),
        paired(c.supported_release, c.updates_reviewed),
    ])
}
#[derive(serde::Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Results {
    wpa: Option<bool>,
    pmf: Option<bool>,
    guest: Option<bool>,
    vlan: Option<bool>,
    cert: Option<bool>,
    firmware: Option<bool>,
}
fn import_policy(state: &mut Compliance, input: &str) -> Result<usize, ()> {
    if !input.trim_start().starts_with('{') || input.len() > 4096 {
        return Err(());
    }
    // Struct deserialization rejects repeated fields instead of taking the final value.
    let next = if let Ok(r) = serde_json::from_str::<Results>(input) {
        [r.wpa, r.pmf, r.guest, r.vlan, r.cert, r.firmware]
    } else {
        settings(input)?
    };
    let count = next.iter().flatten().count();
    if count == 0 {
        return Err(());
    }
    // Apply only after the complete document has been parsed and validated, so a
    // malformed import cannot leave a partially replaced assessment.
    state.checks = next;
    state.evidence = next.map(|v| {
        if v.is_some() {
            "Imported policy result".into()
        } else {
            String::new()
        }
    });
    Ok(count)
}
impl Compliance {
    pub(super) fn clear_import(&mut self) {
        use zeroize::Zeroize;
        self.import.zeroize();
        self.message.clear();
    }
    fn score(&self) -> String {
        let n = self.checks.iter().flatten().count();
        let good = self.checks.iter().flatten().filter(|v| **v).count();
        if n == 0 {
            return "Unassessed · 6 unknown".into();
        }
        format!(
            "{}% passed · {good} of {n} assessed · {} unknown",
            good * 100 / n,
            6 - n
        )
    }
    fn drift(&self) -> Vec<String> {
        let Some(base) = self.baseline else {
            return vec!["No baseline saved".into()];
        };
        let mut changes = vec![];
        for (i, old) in base.iter().enumerate() {
            if *old != self.checks[i] {
                changes.push(format!(
                    "{} changed from {} to {}",
                    ITEMS[i].1,
                    status(*old),
                    status(self.checks[i])
                ));
            }
        }
        if changes.is_empty() {
            changes.push("No changes to assessed controls".into());
        }
        changes
    }
    pub(super) fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            label(ui, text("Policy review", 15., Weight::Semibold, TEXT));
            description(ui, &self.score());
        });
        description(
            ui,
            "Use approved settings or import reviewed results. Unknowns are excluded.",
        );
        for (i, (_, title, remedy)) in ITEMS.iter().enumerate() {
            widgets::divider(ui);
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.available_width() > 490. {
                        ui.allocate_ui_with_layout(
                            vec2(224., 26.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(224.);
                                ui.label(*title);
                            },
                        );
                    } else {
                        ui.add_sized(
                            [ui.available_width(), 22.],
                            egui::Label::new(*title).halign(Align::Min),
                        );
                    }
                    for v in [None, Some(true), Some(false)] {
                        if ui
                            .selectable_value(&mut self.checks[i], v, status(v))
                            .changed()
                        {
                            self.evidence[i].clear();
                        }
                    }
                });
                if self.checks[i] == Some(false) {
                    description(ui, remedy);
                }
                if self.checks[i].is_some() {
                    ui.add(crate::widgets::edit(
                        egui::TextEdit::singleline(&mut self.evidence[i])
                            .char_limit(192)
                            .hint_text("Evidence reference")
                            .desired_width(f32::INFINITY),
                    ));
                }
            });
        }
        widgets::divider(ui);
        for s in self.drift() {
            description(ui, &s);
        }
        if ui
            .add_enabled(
                self.checks.iter().any(Option::is_some),
                egui::Button::new(if self.baseline.is_some() {
                    "Update baseline"
                } else {
                    "Set baseline"
                }),
            )
            .clicked()
        {
            self.baseline = Some(self.checks);
        }
        crate::widgets::collapsing(ui, "Import policy results", |ui| {
            description(
                ui,
                "Paste policy results or normalized settings. Replaces all results and evidence.",
            );
            ui.monospace(
                r#"{"wpa":true,"pmf":true,"guest":true,"vlan":true,"cert":true,"firmware":true}"#,
            );
            if ui.button("Copy settings template").clicked() {
                ui.ctx().copy_text(r#"{"encryption":null,"management_frames":null,"guest_lan_blocked":null,"guest_peers_isolated":null,"vlan_ids":null,"validate_ca":null,"validate_server_name":null,"supported_release":null,"updates_reviewed":null}"#.into());
            }
            description(
                ui,
                "Use wpa3 or wpa2-aes, required or optional, and [SSID, AP, port] VLAN IDs. Leave unknowns null.",
            );
            ui.add(crate::widgets::edit(
                egui::TextEdit::multiline(&mut self.import)
                    .char_limit(1024)
                    .desired_rows(2),
            ));
            if ui.button("Apply results").clicked() {
                let raw = zeroize::Zeroizing::new(std::mem::take(&mut self.import));
                self.message = match import_policy(self, &raw) {
                    Ok(n) => format!("Imported {n} controls"),
                    Err(()) => "Check field names and values".into(),
                };
            }
            description(ui, &self.message);
        });
    }
    pub(super) fn summary(&self) -> Vec<String> {
        let mut rows = vec![self.score()];
        for (i, (_, title, remedy)) in ITEMS.iter().enumerate() {
            let mut row = format!("{title} - {}", status(self.checks[i]).to_lowercase());
            if self.checks[i].is_some() && !self.evidence[i].is_empty() {
                row.push_str(&format!(" ({})", self.evidence[i]));
            }
            if self.checks[i] == Some(false) {
                row.push_str(&format!(" - {remedy}"));
            }
            rows.push(row);
        }
        rows.extend(self.drift());
        rows
    }
}
fn status(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "Pass",
        Some(false) => "Action needed",
        None => "Unknown",
    }
}
#[test]
fn baseline_detects_change_and_import_is_transient() {
    let mut c = Compliance::default();
    c.baseline = Some(c.checks);
    c.checks[0] = Some(true);
    c.import = "private".into();
    assert!(c.drift()[0].contains("WPA"));
    assert!(!serde_json::to_string(&c).unwrap().contains("private"));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_settings_keep_unknowns_and_flag_mismatches() {
        let values=settings(r#"{"encryption":"wpa3","management_frames":"optional","vlan_ids":[4,5,4],"validate_ca":true,"guest_lan_blocked":false}"#).unwrap();
        assert_eq!(
            values,
            [
                Some(true),
                Some(false),
                Some(false),
                Some(false),
                None,
                None
            ]
        );
        assert!(settings(r#"{"encryption":"wpa3","secret":"test"}"#).is_err());
    }
    #[test]
    fn unknown_and_score_summary_are_distinct() {
        let mut c = Compliance::default();
        assert!(c.summary()[1].contains("unknown"));
        import_policy(&mut c, r#"{"wpa":true,"pmf":false}"#).unwrap();
        assert!(c.summary()[1].contains("pass"));
        assert!(c.summary()[2].contains("action needed"));
        assert!(c.summary()[3].contains("unknown"));
    }
    #[test]
    fn import_rejects_unknown_or_secret_fields() {
        let mut c = Compliance::default();
        c.checks[0] = Some(true);
        assert!(import_policy(&mut c, r#"{"password":"secret"}"#).is_err());
        assert!(import_policy(&mut c, r#"{"wpa":"yes"}"#).is_err());
        assert!(import_policy(&mut c, r#"{"wpa":false,"wpa":true}"#).is_err());
        assert!(import_policy(&mut c, "[true,false,true,true,true,true]").is_err());
        assert_eq!(c.checks[0], Some(true));
    }
    #[test]
    fn settings_require_known_secure_cipher_and_consistent_vlan() {
        assert_eq!(
            settings(r#"{"encryption":"open"}"#).unwrap()[0],
            Some(false)
        );
        assert!(settings(r#"{"encryption":"wpa2-tkip"}"#).is_err());
        assert_eq!(settings(r#"{"vlan_ids":[0,0,0]}"#).unwrap()[3], Some(false));
        assert_eq!(
            settings(r#"{"vlan_ids":[4094,4094,4094]}"#).unwrap()[3],
            Some(true)
        );
    }
    #[test]
    fn drift_reports_assessment_changes_including_unknowns() {
        let mut c = Compliance {
            baseline: Some([Some(true); 6]),
            checks: [Some(true); 6],
            ..Default::default()
        };
        c.checks[0] = None;
        assert!(c.drift()[0].contains("WPA policy changed from Pass to Unknown"));
        c.checks[0] = Some(true);
        assert!(c.drift()[0].contains("No changes"));
    }
}
