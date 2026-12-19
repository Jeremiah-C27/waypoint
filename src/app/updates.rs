use super::*;
use serde::Deserialize;

const INTERVAL: Duration = Duration::from_secs(6 * 3600);

fn base() -> Option<&'static str> {
    option_env!("WAYPOINT_RELEASE_URL").filter(|url| url.starts_with("https://"))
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
        if !part.bytes().all(|b| b.is_ascii_digit()) {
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
    let newer = version(&release.version).ok_or(())? > version(installed).ok_or(())?;
    Ok(newer.then_some(release))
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
            available(&json, env!("CARGO_PKG_VERSION"))
        }) {
            self.next_check = Some(Instant::now() + INTERVAL);
        }
    }

    pub(super) fn tick(&mut self, ctx: &Context) {
        let Some(url) = base() else { return };
        if let Some(result) = self.job.poll() {
            self.failed = result.is_err();
            if let Ok(release) = result {
                if release != self.release {
                    self.deferred = None;
                }
                self.release = release;
            }
        }
        if self
            .next_check
            .is_none_or(|deadline| deadline <= Instant::now())
        {
            self.check(url);
        }
        ctx.request_repaint_after(if self.job.busy() {
            Duration::from_millis(500)
        } else {
            self.next_check.map_or(INTERVAL, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            })
        });
    }

    pub(super) fn badge(&self) -> Option<(&'static str, Color32)> {
        (self.release.is_some() && self.deferred.is_none_or(|t| t.elapsed() >= INTERVAL))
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
                    "Could not refresh release notes. Check your connection and curl installation.",
                );
            }
            if let Some(release) = &self.release {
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
                ui.label("Installed with APT or DNF? Use your system package manager. For other copies, visit Downloads.");
                ui.label("Quit Waypoint before upgrading. Waypoint never installs updates automatically.");
                ui.horizontal(|ui| {
                    if Button::primary("Open downloads").show(ui).clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(format!("{url}/index.html")));
                    }
                    if self.badge().is_some() && Button::ghost("Remind me later").show(ui).clicked()
                    {
                        self.deferred = Some(Instant::now());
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
    fn numeric_versions_and_plain_notes() {
        let feed = r#"{"version":"0.2.10","notes":"Fixes","url":"https://untrusted.invalid"}"#;
        assert_eq!(available(feed, "0.2.9").unwrap().unwrap().notes, "Fixes");
        for version in ["0.2.10", "0.3.0", "1.0.0"] {
            assert_eq!(available(feed, version), Ok(None));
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
