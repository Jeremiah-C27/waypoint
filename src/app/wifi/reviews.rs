use super::*;
use serde::{Deserialize, Serialize};
use std::io::Write;
const FILE: &str = "wifi-reviews.json";
type Sections = Vec<(String, Vec<String>)>;
#[derive(Default, Serialize, Deserialize)]
struct Visit {
    when: String,
    sections: Sections,
}
#[derive(Default, Serialize, Deserialize)]
struct Site {
    client: String,
    location: String,
    notes: String,
    evidence: String,
    policy: compliance::Compliance,
    map: coverage::Coverage,
    history: Vec<Visit>,
}
#[derive(Default, Serialize, Deserialize)]
struct Book {
    brand: String,
    sites: Vec<Site>,
    active: usize,
}
#[derive(Default)]
pub(super) struct Workspace {
    book: Option<Book>,
    message: String,
    failure: bool,
    selected: usize,
    include_host: bool,
    confirm: bool,
    pending: Option<String>,
    revision: config::privacy::Revision,
    reload: bool,
    generation: u64,
    compare_pdf: bool,
    forget_history: bool,
}
fn stamp() -> String {
    let t = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Civil date from days since the Unix epoch (Gregorian 400-year eras).
    let z = t / 86400 + 719468;
    let era = z / 146097;
    let d = z % 146097;
    let y = (d - d / 1460 + d / 36524 - d / 146096) / 365;
    let day = d - (365 * y + y / 4 - y / 100);
    let m = (5 * day + 2) / 153;
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        y + era * 400 + u64::from(m >= 10),
        (m + 2) % 12 + 1,
        day - (153 * m + 2) / 5 + 1,
        t / 3600 % 24,
        t / 60 % 60
    )
}
impl Site {
    fn sections(&self, host: Option<&quality::Quality>) -> Sections {
        let mut sections = vec![
            ("Configuration review".into(), self.policy.summary()),
            ("Coverage".into(), self.map.summary()),
        ];
        if let Some(host) = host {
            sections.push(("PC measurements".into(), host.summary()));
        }
        for (heading, body) in [
            ("Technician notes", &self.notes),
            ("Evidence references", &self.evidence),
        ] {
            if !body.trim().is_empty() {
                sections.push((heading.into(), body.lines().map(str::to_owned).collect()));
            }
        }
        sections
    }
    fn export_sections(&self, sections: &Sections, index: usize, compare: bool) -> Sections {
        let mut report = sections.clone();
        if compare && let Some(visit) = self.history.get(index) {
            // Never reintroduce removed evidence, notes or host data into new PDFs.
            let mut changes = Vec::new();
            for (name, rows) in sections {
                if let Some((_, old)) = visit.sections.iter().find(|(title, _)| title == name)
                    && old != rows
                {
                    changes.push(format!("{name} changed"));
                }
            }
            if !changes.is_empty() {
                report.push((format!("Changes since {}", visit.when), changes));
            }
        }
        report
    }
    fn difference(&self, now: &Sections, index: usize) -> Vec<String> {
        let Some(previous) = self.history.get(index) else {
            return vec![];
        };
        let mut changes = vec![];
        for (title, rows) in now {
            let old = previous
                .sections
                .iter()
                .find(|(t, _)| t == title)
                .map(|(_, v)| v.as_slice())
                .unwrap_or_default();
            if rows.as_slice() != old {
                changes.push(format!("{title} compared with {}", previous.when));
                for row in old.iter().filter(|r| !rows.contains(r)) {
                    changes.push(format!("Before - {row}"));
                }
                for row in rows.iter().filter(|r| !old.contains(r)) {
                    changes.push(format!("Now - {row}"));
                }
            }
        }
        for (title, _) in &previous.sections {
            if !now.iter().any(|(t, _)| t == title) {
                changes.push(format!("{title} removed"));
            }
        }
        if changes.is_empty() {
            changes.push("No changes since this assessment.".into());
        }
        changes
    }
}
fn export(brand: &str, site: &Site, sections: &Sections) -> Result<String, String> {
    let data = pdf::render(
        if brand.trim().is_empty() {
            "Waypoint"
        } else {
            brand
        },
        &site.client,
        &site.location,
        sections,
        site.map.pdf_page(),
    );
    let user = directories::UserDirs::new().ok_or("Downloads folder unavailable")?;
    let dir = user
        .download_dir()
        .filter(|p| p.is_absolute() && *p != user.home_dir())
        .map_or_else(|| user.home_dir().join("Downloads"), ToOwned::to_owned);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix("Waypoint-review-")
        .suffix(".pdf")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    file.write_all(&data)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    let (_, path) = file.keep().map_err(|e| e.to_string())?;
    Ok(format!("Saved {}", path.display()))
}
fn action(ui: &mut Ui, title: &str) -> bool {
    Button::ghost(title).size(Size::Small).show(ui).clicked()
}
impl Workspace {
    pub(super) fn clear_transient(&mut self) {
        self.pending = None;
        self.include_host = false;
        self.compare_pdf = false;
        self.confirm = false;
        self.forget_history = false;
        self.reload = false;
        self.message.clear();
        self.failure = false;
        self.generation = self.generation.wrapping_add(1);
        if let Some(b) = &mut self.book {
            for site in &mut b.sites {
                site.policy.clear_import();
            }
        }
    }
    #[cfg(test)]
    pub(super) fn init_fixture(&mut self) {
        self.book = Some(Book::default());
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        tab: Tab,
        quality: &quality::Quality,
        radio: Option<&Radio>,
    ) {
        if self.book.is_none() {
            match config::privacy::load_versioned::<Book>(FILE) {
                Ok((b, rev)) => {
                    self.book = Some(b);
                    self.revision = rev;
                }
                Err(e) => {
                    banner(ui, WARNING, &e);
                    return;
                }
            }
        }
        if self.reload {
            let mut discard = false;
            ui.horizontal_wrapped(|ui| {
                description(ui, "Discard all unsaved edits and reload?");
                discard = action(ui, "Discard edits");
                if action(ui, "Cancel") {
                    self.reload = false;
                }
            });
            if discard {
                *self = Self {
                    generation: self.generation.wrapping_add(1),
                    ..Default::default()
                };
                ui.ctx().request_repaint();
                return;
            }
        }
        let b = self.book.as_mut().unwrap();
        if b.sites.is_empty() {
            b.sites.push(Site::default());
        }
        b.active = b.active.min(b.sites.len() - 1);
        let mut save = false;
        let old = b.active;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("client-site")
                .icon(crate::widgets::dropdown_icon)
                .width(185.)
                .selected_text(site_name(&b.sites[old], old))
                .show_ui(ui, |ui| {
                    for (i, s) in b.sites.iter().enumerate() {
                        ui.selectable_value(&mut b.active, i, site_name(s, i));
                    }
                });
            if b.sites.len() < 128 && action(ui, "+ Location") {
                b.active = b.sites.len();
                b.sites.push(Site::default());
            }
            save = action(ui, "Save workspace");
            if action(ui, "Reload") {
                self.reload = true;
            }
            if action(ui, "Delete location") {
                self.confirm = true;
            }
        });
        if old != b.active {
            b.sites[old].policy.clear_import();
            self.generation = self.generation.wrapping_add(1);
            self.forget_history = false;
            self.compare_pdf = false;
            self.failure = false;
            self.reload = false;
            self.selected = 0;
            self.include_host = false;
            self.confirm = false;
            self.message.clear();
            self.pending = None;
        }
        if self.confirm {
            ui.horizontal_wrapped(|ui| {
                description(ui, "Delete this location and all its assessments?");
                if action(ui, "Delete") {
                    b.sites.remove(b.active);
                    self.generation = self.generation.wrapping_add(1);
                    self.forget_history = false;
                    self.compare_pdf = false;
                    self.pending = None;
                    b.active = 0;
                    self.selected = 0;
                    self.include_host = false;
                    self.confirm = false;
                    save = true;
                }
                if action(ui, "Cancel") {
                    self.confirm = false;
                }
            });
        }
        ui.push_id(("workspace-editor", self.generation, tab as u8), |ui| {
            if let Some(s) = b.sites.get_mut(b.active) {
                ui.horizontal_wrapped(|ui| {
                    for (label, value) in [("Client", &mut s.client), ("Location", &mut s.location)]
                    {
                        ui.add(crate::widgets::edit(
                            egui::TextEdit::singleline(value)
                                .hint_text(label)
                                .margin(egui::Margin::symmetric(8, 6))
                                .desired_width(172.)
                                .char_limit(48),
                        ));
                    }
                });
                ui.add_space(8.);
                card(ui, |ui| match tab {
                    Tab::Security => s.policy.show(ui),
                    Tab::Quality => s.map.show(ui, radio),
                    _ => {
                        label(ui, text("Client assessment", 15., Weight::Semibold, TEXT));
                        ui.add(crate::widgets::edit(
                            egui::TextEdit::singleline(&mut b.brand)
                                .margin(egui::Margin::symmetric(8, 6))
                                .hint_text("Company name on PDF")
                                .char_limit(42),
                        ));
                        for (title, value) in [
                            ("Technician notes", &mut s.notes),
                            ("Evidence references · No secrets", &mut s.evidence),
                        ] {
                            ui.add(crate::widgets::edit(
                                egui::TextEdit::multiline(value)
                                    .margin(egui::Margin::symmetric(8, 6))
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(title)
                                    .char_limit(2048),
                            ));
                        }
                        crate::widgets::collapsing(ui, "Attach text evidence", |ui| {
                            description(
                                ui,
                                "Drop a redacted .txt here. Review before adding to the report.",
                            );
                            if let Some(path) = ui
                                .input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
                            {
                                self.pending = None;
                                match evidence(&path) {
                                    Ok(body) => self.pending = Some(body),
                                    Err(()) => {
                                        self.failure = true;
                                        self.message =
                                            "Use a local UTF-8 text file up to 2 KB.".into();
                                    }
                                }
                            }
                            if let Some(body) = &self.pending {
                                egui::ScrollArea::vertical()
                                    .max_height(110.)
                                    .show(ui, |ui| {
                                        ui.label(body);
                                    });
                                if action(ui, "Replace evidence with this text") {
                                    s.evidence = body.clone();
                                    self.pending = None;
                                }
                                if action(ui, "Discard") {
                                    self.pending = None;
                                }
                            }
                        });
                        crate::widgets::checkbox(
                            ui,
                            &mut self.include_host,
                            "Include current PC connection summary",
                        );
                        let sections = s.sections(self.include_host.then_some(quality));
                        let diff = s.difference(&sections, self.selected);
                        ui.add_enabled_ui(!s.history.is_empty(), |ui| {
                            crate::widgets::checkbox(
                                ui,
                                &mut self.compare_pdf,
                                "Include changed section names in PDF",
                            );
                        });
                        if s.client.trim().is_empty() || s.location.trim().is_empty() {
                            description(ui, "Enter a client and location to record a visit.");
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                if action(ui, "Record assessment") {
                                    s.history.insert(
                                        0,
                                        Visit {
                                            when: stamp(),
                                            sections: sections.clone(),
                                        },
                                    );
                                    s.history.truncate(40);
                                    self.selected = usize::from(s.history.len() > 1);
                                    save = true;
                                }
                                if action(ui, "Export PDF") {
                                    let mut report = s.export_sections(
                                        &sections,
                                        self.selected,
                                        self.compare_pdf,
                                    );
                                    report.insert(0, ("Assessment date".into(), vec![stamp()]));
                                    match export(&b.brand, s, &report) {
                                        Ok(msg) => {
                                            self.message = msg;
                                            self.failure = false;
                                        }
                                        Err(msg) => {
                                            self.message = msg;
                                            self.failure = true;
                                        }
                                    }
                                }
                            });
                        }
                        if !s.history.is_empty() {
                            widgets::divider(ui);
                            egui::ComboBox::from_id_salt("previous-visit")
                                .icon(crate::widgets::dropdown_icon)
                                .selected_text(format!(
                                    "Compare with {}",
                                    s.history[self.selected].when
                                ))
                                .show_ui(ui, |ui| {
                                    for (i, v) in s.history.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.selected,
                                            i,
                                            format!("{} · #{}", v.when, s.history.len() - i),
                                        );
                                    }
                                });
                            for line in diff {
                                description(ui, &line);
                            }
                            crate::widgets::collapsing(ui, "Previous assessment", |ui| {
                                let past = &s.history[self.selected];
                                for (title, rows) in &past.sections {
                                    ui.strong(title);
                                    for line in rows {
                                        description(ui, line);
                                    }
                                }
                            });
                        }
                        if !s.history.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                if !self.forget_history {
                                    if action(ui, "Remove selected visit") {
                                        self.forget_history = true;
                                    }
                                } else {
                                    description(ui, "Remove this saved visit?");
                                    if action(ui, "Remove visit") {
                                        s.history.remove(self.selected);
                                        self.selected = 0;
                                        self.forget_history = false;
                                        self.compare_pdf = false;
                                        save = true;
                                    }
                                    if action(ui, "Cancel") {
                                        self.forget_history = false;
                                    }
                                }
                            });
                        }
                        description(
                            ui,
                            "Last 40 visits per location. PDFs are unencrypted in Downloads.",
                        );
                    }
                });
            }
        });
        if save {
            match config::privacy::save_versioned(FILE, b, self.revision) {
                Ok(rev) => {
                    self.revision = rev;
                    self.message = "Workspace saved".into();
                    self.failure = false;
                }
                Err(e) => {
                    self.message = e;
                    self.failure = true;
                }
            }
        }
        if !config::privacy::inventory_protected() {
            description(
                ui,
                "Local encryption unconfirmed · Check Settings → Local inventory before saving client data.",
            );
        }
        if self.failure {
            banner(ui, WARNING, &self.message);
        } else if !self.message.is_empty() {
            description(ui, &self.message);
        }
    }
}
fn site_name(s: &Site, i: usize) -> String {
    if s.client.is_empty() && s.location.is_empty() {
        format!("Location {}", i + 1)
    } else {
        format!("#{}  {} · {}", i + 1, s.client, s.location)
            .chars()
            .take(28)
            .collect()
    }
}
#[test]
fn compare_saved_assessment() {
    let mut site = Site::default();
    let sections = site.sections(None);
    site.history.push(Visit {
        when: stamp(),
        sections,
    });
    site.notes = "Router replaced".into();
    let changed = site.difference(&site.sections(None), 0);
    assert!(changed.iter().any(|s| s.contains("Router replaced")));
}

fn evidence(path: &std::path::Path) -> Result<String, ()> {
    use std::io::Read;
    if path.extension().and_then(|s| s.to_str()) != Some("txt")
        || !path.is_absolute()
        || path.to_string_lossy().starts_with(r"\")
    {
        return Err(());
    }
    let meta = path.symlink_metadata().map_err(|_| ())?;
    if !meta.is_file() || meta.len() > 2048 {
        return Err(());
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(|_| ())?
        .take(2049)
        .read_to_string(&mut text)
        .map_err(|_| ())?;
    if text.len() > 2048
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(());
    }
    Ok(text)
}
#[test]
fn evidence_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.txt");
    std::fs::write(&path, "approved text").unwrap();
    assert_eq!(evidence(&path).unwrap(), "approved text");
    std::fs::write(&path, "a".repeat(2049)).unwrap();
    assert!(evidence(&path).is_err());
}

#[test]
fn export_does_not_reintroduce_redacted_data() {
    let mut site = Site {
        notes: "deleted note".into(),
        evidence: "old evidence".into(),
        ..Default::default()
    };
    site.history.push(Visit {
        when: stamp(),
        sections: site.sections(None),
    });
    site.notes.clear();
    site.evidence = "approved".into();
    for enabled in [false, true] {
        let report = site.export_sections(&site.sections(None), 0, enabled);
        let text = serde_json::to_string(&report).unwrap();
        assert!(!text.contains("deleted note") && !text.contains("old evidence"));
        assert!(text.contains("approved"));
    }
}

#[test]
fn lock_clears_pending_imports_and_export_choices_without_losing_drafts() {
    let mut w = Workspace {
        include_host: true,
        compare_pdf: true,
        confirm: true,
        forget_history: true,
        pending: Some("preview".into()),
        ..Default::default()
    };
    w.book = Some(Book {
        sites: vec![Site {
            notes: "draft".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    w.clear_transient();
    assert!(
        !w.include_host && !w.compare_pdf && !w.confirm && !w.forget_history && w.pending.is_none()
    );
    assert_eq!(w.book.unwrap().sites[0].notes, "draft");
}
