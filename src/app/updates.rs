use super::*;
use serde::Deserialize;

const INTERVAL: Duration = Duration::from_secs(6 * 3600);

fn base() -> Option<&'static str> {
    option_env!("WAYPOINT_RELEASE_URL")
        .map(|url| url.trim_end_matches('/'))
        .filter(|url| url.starts_with("https://"))
}

#[derive(Deserialize, Debug, PartialEq)]
struct Release {
    version: String,
    notes: String,
}

fn version(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next()?;
        if (part.starts_with('0') && part.len() > 1) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn available(json: &str, installed: &str) -> Result<Option<Release>, ()> {
    let release: Release = serde_json::from_str(json).map_err(|_| ())?;
    if release.notes.trim().is_empty() || json.len() > 65536 {
        return Err(());
    }
    let candidate = version(&release.version).ok_or(())?;
    let current = version(installed).ok_or(())?;
    if candidate < current {
        return Err(());
    }
    Ok((candidate > current).then_some(release))
}

// Keep the highest verified version across launches. A separate lock file
// serializes checks from overlapping portable and installed copies.
fn record_version(dir: &std::path::Path, candidate: &str) -> Result<(), ()> {
    use std::fs;
    let number = version(candidate).ok_or(())?;
    crate::config::create_private_dir(dir).map_err(|_| ())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("release.lock"))
        .map_err(|_| ())?;
    lock.try_lock().map_err(|_| ())?;
    // A concurrently spawned child can briefly inherit the locked file on Unix.
    // Release it explicitly before returning, including on early exits.
    let result = persist_version(dir, candidate, number);
    lock.unlock().map_err(|_| ())?;
    result
}

fn persist_version(dir: &std::path::Path, candidate: &str, number: [u32; 3]) -> Result<(), ()> {
    use std::{fs, io::Write};
    let path = dir.join("release.version");
    match fs::read_to_string(&path) {
        Ok(previous) => match number.cmp(&version(previous.trim()).ok_or(())?) {
            std::cmp::Ordering::Less => return Err(()),
            std::cmp::Ordering::Equal => return Ok(()),
            std::cmp::Ordering::Greater => {}
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(()),
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| ())?;
    tmp.write_all(candidate.as_bytes()).map_err(|_| ())?;
    tmp.as_file().sync_all().map_err(|_| ())?;
    tmp.persist(path).map_err(|_| ())?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Updates {
    job: Job<Result<Option<Release>, ()>>,
    next_check: Option<Instant>,
    release: Option<Release>,
    deferred: Option<Instant>,
    failed: bool,
}

impl Updates {
    fn check(&mut self, url: &'static str) {
        if self.job.start(move || {
            let json = crate::network::release_feed(url).ok_or(())?;
            let installed = env!("CARGO_PKG_VERSION");
            let release = available(&json, installed)?;
            let dirs = directories::ProjectDirs::from("com", "Astra", "Waypoint").ok_or(())?;
            record_version(
                dirs.config_dir(),
                release.as_ref().map_or(installed, |r| r.version.as_str()),
            )?;
            Ok(release)
        }) {
            self.next_check = Some(Instant::now() + INTERVAL);
        }
    }

    pub(super) fn tick(&mut self, ctx: &Context) {
        let Some(url) = base() else { return };
        if let Some(result) = self.job.poll() {
            self.apply_result(result);
        }
        if self
            .next_check
            .is_none_or(|deadline| deadline <= Instant::now())
        {
            self.check(url);
        }
        ctx.request_repaint_after(self.next_wake(Instant::now()));
    }

    fn apply_result(&mut self, result: Result<Option<Release>, ()>) {
        self.failed = result.is_err();
        if let Ok(release) = result {
            if self.release.as_ref().map(|r| &r.version) != release.as_ref().map(|r| &r.version) {
                self.deferred = None;
            }
            self.release = release;
        }
    }

    fn next_wake(&self, now: Instant) -> Duration {
        let check = if self.job.busy() {
            Duration::from_millis(500)
        } else {
            self.next_check
                .map_or(INTERVAL, |deadline| deadline.saturating_duration_since(now))
        };
        match self.deferred.map(|t| now.saturating_duration_since(t)) {
            Some(age) if age < INTERVAL => check.min(INTERVAL - age),
            _ => check,
        }
    }

    pub(super) fn badge(&self) -> Option<(&'static str, Color32)> {
        (!self.failed
            && self.release.is_some()
            && self.deferred.is_none_or(|t| t.elapsed() >= INTERVAL))
        .then_some(("Update", ACCENT_TEXT))
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        let Some(url) = base() else { return };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                label(ui, text("Software updates", 14., Weight::Semibold, TEXT));
                if Button::ghost(if self.job.busy() {
                    "Checking…"
                } else {
                    "Check now"
                })
                .enabled(!self.job.busy())
                .show(ui)
                .clicked()
                {
                    self.check(url);
                }
            });
            if self.failed {
                ui.label(
                    "Could not verify the update feed. Check your connection, curl, GnuPG and the configured publisher. Older releases are rejected.",
                );
            }
            if !self.failed
                && let Some(release) = &self.release
            {
                label(
                    ui,
                    text(
                        format!("Waypoint {} is available", release.version),
                        13.,
                        Weight::Medium,
                        ACCENT_TEXT,
                    ),
                );
                ui.add(egui::Label::new(&release.notes).wrap().selectable(true));
                ui.add_space(6.);
                #[cfg(target_os = "linux")]
                ui.add(egui::Label::new("Added the Waypoint repository? Update with APT or DNF. For a standalone install, choose Open downloads and get the matching DEB, RPM or archive.").wrap());
                #[cfg(windows)]
                ui.label("Run Setup to upgrade. Closing Waypoint stops its tunnels.");
                #[cfg(not(windows))]
                ui.label("Quit Waypoint before upgrading. Waypoint never installs updates automatically.");
                ui.horizontal(|ui| {
                    if Button::primary("Open downloads").show(ui).clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(format!("{url}/index.html")));
                    }
                    if self.badge().is_some() && Button::ghost("Remind me later").show(ui).clicked()
                    {
                        self.deferred = Some(Instant::now());
                        ui.ctx().request_repaint();
                    }
                });
            } else if !self.failed && !self.job.busy() {
                ui.label("Waypoint is up to date.");
            }
        });
        ui.add_space(12.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_and_edited_notes_do_not_break_reminder() {
        let mut updates = Updates::default();
        let release = |v: &str, n: &str| {
            Ok(Some(Release {
                version: v.into(),
                notes: n.into(),
            }))
        };
        updates.apply_result(release("1.1.0", "original"));
        updates.deferred = Some(Instant::now());
        updates.apply_result(Err(()));
        assert!(updates.failed && updates.badge().is_none());
        updates.apply_result(release("1.1.0", "updated"));
        assert!(!updates.failed && updates.badge().is_none());
        updates.apply_result(release("1.2.0", "new"));
        assert!(updates.badge().is_some());
        updates.apply_result(Err(()));
        assert!(updates.badge().is_none());
    }
    #[test]
    fn defer_preserves_notes_and_restores_the_badge() {
        let mut updates = Updates {
            release: Some(Release {
                version: "1.0.0".into(),
                notes: "Changes".into(),
            }),
            ..Default::default()
        };
        assert!(updates.badge().is_some());
        updates.deferred = Some(Instant::now());
        assert!(updates.badge().is_none());
        assert_eq!(updates.release.as_ref().unwrap().notes, "Changes");
        updates.deferred = Some(Instant::now() - INTERVAL);
        assert!(updates.badge().is_some());
    }

    #[test]
    fn manual_checks_do_not_delay_a_deferred_reminder_or_spin_after_it_expires() {
        let now = Instant::now();
        let updates = Updates {
            deferred: Some(now),
            next_check: Some(now + INTERVAL + Duration::from_secs(90)),
            ..Default::default()
        };
        assert_eq!(updates.next_wake(now), INTERVAL);
        assert_eq!(updates.next_wake(now + INTERVAL), Duration::from_secs(90));
    }

    #[test]
    fn version_floor_retains_previous_value_during_lock_contention() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        record_version(dir, "0.2.9").unwrap();
        let other = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("release.lock"))
            .unwrap();
        other.try_lock().unwrap();
        assert!(record_version(dir, "0.2.10").is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("release.version")).unwrap(),
            "0.2.9"
        );
        other.unlock().unwrap();
        record_version(dir, "0.2.10").unwrap();
    }

    #[test]
    fn signed_version_floor_survives_restarts_and_corruption_fails_closed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(record_version(dir, "0.2.9").is_ok());
        assert!(record_version(dir, "0.2.10").is_ok());
        assert!(record_version(dir, "0.2.9").is_err());
        assert!(record_version(dir, "0.2.10").is_ok());
        std::fs::write(dir.join("release.version"), "damaged").unwrap();
        assert!(record_version(dir, "1.0.0").is_err());
    }

    #[test]
    fn numeric_versions_and_plain_notes() {
        let feed = r#"{"version":"0.2.10","notes":"Fixes","url":"https://untrusted.invalid"}"#;
        assert_eq!(available(feed, "0.2.9").unwrap().unwrap().notes, "Fixes");
        assert_eq!(available(feed, "0.2.10"), Ok(None));
        for version in ["0.3.0", "1.0.0"] {
            assert_eq!(available(feed, version), Err(()));
        }
        for invalid in [
            "{}",
            &feed.replace("0.2.10", "0.2.10-beta"),
            &feed.replace("Fixes", " "),
        ] {
            assert_eq!(available(invalid, "0.2.9"), Err(()));
        }
    }
}
