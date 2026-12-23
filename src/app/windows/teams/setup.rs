use super::*;
use crate::system::lbfo::{self, Outcome, Prepared};

const MEDIA: &str = "https://www.microsoft.com/en-us/evalcenter/download-windows-server-2022";

enum Update {
    Files(Result<Option<Prepared>, String>),
    Installed(Result<Outcome, String>),
    Diagnosis(String),
}

#[derive(Default)]
pub(super) struct Setup {
    open: bool,
    authorized: bool,
    confirmed: bool,
    job: Job<Update>,
    installing: bool,
    reading: bool,
    staged: Option<Prepared>,
    message: Option<(String, Color32)>,
}

impl Setup {
    pub(super) fn busy(&self) -> bool {
        self.job.busy()
    }

    pub(super) fn poll(&mut self, ctx: &Context, m: &Monitor) -> bool {
        let Some(update) = self.job.poll() else {
            if self.busy() {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
            return false;
        };
        self.confirmed = false;
        match update {
            Update::Diagnosis(message) => {
                self.reading = false;
                self.message = Some((message, TEXT_2));
                false
            }
            Update::Files(result) => {
                match result {
                    Ok(files) => self.staged = files,
                    Err(e) => self.message = Some((e, WARNING)),
                }
                false
            }
            Update::Installed(result) => {
                self.installing = false;
                self.open = false;
                self.authorized = false;
                let (message, color, tone) = match result {
                    Ok(Outcome::Installed) => (
                        "Windows registered the LBFO provider. Check the updated status before creating a team.".to_owned(),
                        SUCCESS,
                        Tone::Success,
                    ),
                    Ok(Outcome::Restart) => (
                        "Windows requested a restart. Restart from Windows and check the LBFO status again.".to_owned(),
                        WARNING,
                        Tone::Info,
                    ),
                    Err(e) => (e, WARNING, Tone::Error),
                };
                self.message = Some((message.clone(), color));
                m.info(message, tone);
                true
            }
        }
    }

    fn prepare(&mut self, local: bool) {
        self.message = None;
        self.job.start(move || {
            let source = if local {
                match system::choose_file(
                    "Choose Windows Server 2022 media",
                    "Server ISO or install.wim",
                    "*.iso;*.wim",
                ) {
                    Ok(Some(path)) => Some(path),
                    other => return Update::Files(other.map(|_| None)),
                }
            } else {
                None
            };
            Update::Files(lbfo::prepare(source).map(Some))
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui, m: &Arc<Monitor>, inv: &Inventory, editable: bool) {
        if let Some((message, color)) = &self.message {
            ui.add_space(6.);
            banner(ui, *color, message);
        }
        if self.busy() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                let status = if self.reading {
                    "Reading recent LBFO setup entries…"
                } else if self.installing {
                    "Waiting for administrator approval and Windows network configuration…"
                } else {
                    "Preparing files and checking Microsoft signatures. No driver has been installed."
                };
                description(ui, status);
            });
            return;
        }
        match inv.provider {
            Provider::Missing => {}
            other => {
                self.staged = None;
                self.open = false;
                self.authorized = false;
                self.confirmed = false;
                match other {
                    Provider::Partial => description(
                        ui,
                        "Windows found part of an LBFO installation. Repair or finish the existing installation before using setup.",
                    ),
                    Provider::Unknown => description(
                        ui,
                        "Refresh with administrator access to check for an existing provider before setup.",
                    ),
                    _ => {}
                }
                if matches!(other, Provider::Partial | Provider::Unknown) {
                    self.check_last(ui);
                }
                return;
            }
        }
        ui.add_space(6.);
        if !self.open {
            ui.horizontal_wrapped(|ui| {
                if Button::new("Set up LBFO")
                    .icon(Icon::Import)
                    .enabled(editable)
                    .show(ui)
                    .clicked()
                {
                    self.open = true;
                    self.message = None;
                }
                self.check_last(ui);
            });
            return;
        }
        widgets::divider(ui);
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            label(ui, text("LBFO driver setup", 15., Weight::Semibold, TEXT));
            pill(ui, "Experimental", WARNING, false);
            if Button::ghost("Cancel").size(Size::Small).show(ui).clicked() {
                *self = Self::default();
            }
        });
        if !self.open {
            return;
        }
        description(
            ui,
            "Windows Server 2022 evaluation media · English x64 · build 20348.587",
        );
        ui.add_space(6.);
        if self.staged.is_some() {
            label(
                ui,
                text("Four files verified", 14., Weight::Semibold, SUCCESS),
            );
            description(
                ui,
                "Waypoint will register two Microsoft catalogs, install MsLbfoProvider.sys as a network driver and use mslbfoprovider.inf to register ms_lbfo.",
            );
            ui.add_space(6.);
            banner(
                ui,
                WARNING,
                "Setup may interrupt network access or require a restart. Work from the local console and save your work first. Windows may reject this Server driver.",
            );
            crate::widgets::checkbox(
                ui,
                &mut self.confirmed,
                "I understand the risk of losing network access.",
            );
            ui.add_space(6.);
            if Button::primary("Install LBFO driver")
                .icon(Icon::Shield)
                .enabled(editable && self.confirmed)
                .show(ui)
                .clicked()
                && let Some(permit) = m.begin_change(true)
                && let Some(files) = self.staged.take()
            {
                self.message = None;
                self.installing = self.job.start(move || {
                    let _permit = permit;
                    Update::Installed(files.install())
                });
            }
        } else {
            description(
                ui,
                "Microsoft does not support this driver on Windows client editions. Waypoint reads just the required files and verifies them before you choose whether to install.",
            );
            ui.add_space(4.);
            crate::widgets::checkbox(
                ui,
                &mut self.authorized,
                "I have permission to use this Windows Server media on this PC.",
            );
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui| {
                let enabled = self.authorized && editable;
                if Button::primary("Get from Microsoft · 1.1 MB")
                    .icon(Icon::Import)
                    .enabled(enabled)
                    .show(ui)
                    .clicked()
                {
                    self.prepare(false);
                }
                if Button::new("Choose ISO or WIM")
                    .enabled(enabled)
                    .show(ui)
                    .clicked()
                {
                    self.prepare(true);
                }
                if Button::ghost("Media details")
                    .icon(Icon::External)
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(MEDIA));
                }
            });
        }
    }

    fn check_last(&mut self, ui: &mut Ui) {
        if Button::ghost("Check last LBFO failure")
            .show(ui)
            .on_hover_text("Read recent Windows setup logs on this PC without installing anything.")
            .clicked()
        {
            self.message = None;
            self.reading = self.job.start(|| Update::Diagnosis(lbfo::last_setup()));
        }
    }
}
