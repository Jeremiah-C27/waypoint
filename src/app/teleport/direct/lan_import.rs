use super::*;
use direct::page;

#[derive(Default)]
pub(super) enum Import {
    #[default]
    Closed,
    Paste(Zeroizing<String>),
    #[cfg(windows)]
    Reading(std::sync::mpsc::Receiver<Option<Result<Vec<String>, &'static str>>>),
    Review(Vec<(String, bool)>),
    Failed(&'static str),
}

impl Import {
    fn result(rows: Result<Vec<String>, &'static str>) -> Self {
        match rows {
            Ok(values) => Self::Review(values.into_iter().map(|r| (r, false)).collect()),
            Err(problem) => Self::Failed(problem),
        }
    }

    #[cfg(windows)]
    fn read(target: String, wait_for_page: bool) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let start = Instant::now();
            let mut last = None;
            for delay in [700, 1000, 1800, 2500, 3500] {
                if wait_for_page {
                    std::thread::sleep(Duration::from_millis(delay));
                }
                if tx.send(None).is_err() {
                    return;
                }
                let result =
                    page::read_cells(&target).and_then(|cells| page::candidates(&cells.join("\n")));
                if result.is_ok() || !wait_for_page || start.elapsed() >= Duration::from_secs(15) {
                    let _ = tx.send(Some(result));
                    return;
                }
                last = Some(result);
            }
            let _ = tx.send(last);
        });
        Self::Reading(rx)
    }

    #[cfg(windows)]
    pub(super) fn launch(&mut self, ui: &Ui, target: String) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(&target));
        *self = Self::read(target, true);
    }

    pub(super) fn open(&self) -> bool {
        !matches!(self, Self::Closed | Self::Failed(_))
    }

    pub(super) fn show(&mut self, ui: &mut Ui, target: String, manual: &mut String) -> bool {
        let mut applied = false;
        #[cfg(windows)]
        if let Self::Reading(rx) = self {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Ok(Some(result)) => *self = Self::result(result),
                Ok(None) => ui.ctx().request_repaint_after(Duration::from_millis(120)),
                Err(TryRecvError::Disconnected) => {
                    *self = Self::Failed("Page reader closed. Try pasting rows.")
                }
                Err(TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(150))
                }
            }
        }
        let mut start_paste = false;
        ui.horizontal_wrapped(|ui| {
            if !self.open() && Button::new(if cfg!(windows){"Open and read Networks"}else{"Open Networks"}).size(Size::Small).icon(Icon::External).show(ui).clicked() {
                #[cfg(windows)]
                self.launch(ui,target.clone());
                #[cfg(not(windows))]
                ui.ctx().open_url(egui::OpenUrl::new_tab(&target));
            }
            if self.open() {
                if Button::ghost("Cancel import").size(Size::Small).show(ui).clicked() {
                    *self = Self::Closed;
                }
            } else {
                #[cfg(windows)]
                if Button::new("Read open page").size(Size::Small)
                    .tooltip("Read visible subnet text from this site's UniFi Networks tab in Chrome, Edge or Brave.")
                    .show(ui).clicked() {
                    *self = Self::read(target,false);
                }
                if Button::new("Paste rows").size(Size::Small).show(ui).clicked() {
                    start_paste = true;
                    *self = Self::Paste(Default::default());
                }
            }
        });
        match self {
            Self::Closed => (),
            Self::Failed(reason) => description(ui, reason),
            #[cfg(windows)]
            Self::Reading(_) => description(ui, "Checking for this site's visible Networks tab…"),
            Self::Paste(text) => {
                description(
                    ui,
                    "Paste the Networks table for this site, including the Subnet column. Waypoint can’t verify the source of pasted rows.",
                );
                let response = ui.add(crate::widgets::edit(
                    egui::TextEdit::multiline(&mut **text)
                        .desired_width(500.)
                        .desired_rows(3)
                        .char_limit(262145)
                        .hint_text("Paste rows here to find private IPv4 subnets"),
                ));
                // Keep the table out of egui's undo history across reviews.
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                    state.clear_undoer();
                    state.store(ui.ctx(), response.id);
                }
                if start_paste {
                    response.request_focus();
                }
                if Button::new("Review subnets")
                    .size(Size::Small)
                    .enabled(!text.is_empty())
                    .show(ui)
                    .clicked()
                {
                    *self = Self::result(page::candidates(text));
                }
            }
            Self::Review(rows) => {
                let count = rows.len();
                let hint = if count > 6 { " Scroll for more." } else { "" };
                description(
                    ui,
                    &format!(
                        "{count} found. Select only LANs you recognize for this site.{hint} Teleport access is unverified."
                    ),
                );
                egui::ScrollArea::vertical()
                    .id_salt("subnet_preview")
                    // The outer card otherwise gives the list only two visible rows.
                    .min_scrolled_height(204.)
                    .max_height(204.)
                    .show(ui, |ui| {
                        for (route, selected) in rows.iter_mut() {
                            crate::widgets::checkbox(ui, selected, route.as_str());
                        }
                    });
                let selection = rows
                    .iter()
                    .filter(|(_, checked)| *checked)
                    .map(|(route, _)| route.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let valid = super::directory::manual_lans(&selection).is_some();
                if !selection.is_empty() && !valid {
                    description(
                        ui,
                        "Selected networks overlap. Keep only one of each overlapping pair.",
                    );
                }
                let label = if manual.is_empty() {
                    "Use selected"
                } else {
                    "Replace current list"
                };
                if Button::new(label)
                    .size(Size::Small)
                    .enabled(valid)
                    .show(ui)
                    .clicked()
                {
                    *manual = selection;
                    applied = true;
                    *self = Self::Closed;
                }
            }
        }
        applied
    }
}
