use super::*;
use crate::monitor::{QuitRequest, State};

#[derive(Debug, PartialEq)]
enum Exit {
    Continue,
    Hide,
    UpdateBlocked,
    Wait(&'static str),
    Review(Option<String>),
    Close,
}

fn decide(state: &mut State, close: bool, update: bool, unsaved: bool) -> Exit {
    if state.quitting {
        return Exit::Close;
    }
    if close && state.quit_request.is_none() {
        if state.tray && state.settings.close_to_tray {
            return Exit::Hide;
        }
        state.request_quit();
    }
    if update && state.quit_request.is_none() {
        if state.changing || unsaved {
            return Exit::UpdateBlocked;
        }
        state.request_quit();
    }
    let Some(request) = state.quit_request else {
        return Exit::Continue;
    };
    if state.changing {
        return Exit::Wait(if !state.busy.is_empty() {
            "Finishing the VPN change and any recovery…"
        } else {
            "Finishing the network change…"
        });
    }
    if request == QuitRequest::AfterChange {
        let mut message = state.vpn_outcome.clone().unwrap_or_else(|| {
            "The network change has finished. Cancel quitting to review the result.".into()
        });
        if state.vpn_outcome.is_some() && state.last_undo.as_ref().is_some_and(|undo| undo.recovery)
        {
            message.push_str(" Cancel quitting to retry recovery from VPNs.");
        }
        return Exit::Review(Some(message));
    }
    if unsaved {
        return Exit::Review(None);
    }
    state.quitting = true;
    Exit::Close
}

#[derive(Default)]
enum Choice {
    #[default]
    Pending,
    Cancel,
    Save,
    Quit,
}

impl Choice {
    fn apply(&self, state: &mut State) {
        state.quit_request = None;
        state.quitting = matches!(self, Self::Quit);
    }
}

impl Desktop {
    pub(super) fn handle_exit(&mut self, ctx: &Context) -> bool {
        let close = ctx.input(|i| i.viewport().close_requested());
        let unsaved = self.teleport.unsaved_pairing();
        let exit = {
            let mut state = self.m.lock();
            #[cfg(windows)]
            let update = self.update_request.as_ref().is_some_and(|r| r.take());
            #[cfg(not(windows))]
            let update = false;
            decide(&mut state, close, update, unsaved)
        };
        if close && exit != Exit::Close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        match exit {
            Exit::Continue => return false,
            Exit::Hide => {
                self.hide(ctx);
                return false;
            }
            Exit::UpdateBlocked => {
                self.m.info(
                    "Update paused. Finish network changes and save any pairing before quitting.",
                    Tone::Info,
                );
                return false;
            }
            Exit::Close => {
                self.m.refresh();
                if !close {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                return true;
            }
            _ => {}
        }
        let mut choice = Choice::Pending;
        let modal = egui::Modal::new(Id::new("quit-review"))
            .frame(
                Frame::new()
                    .fill(ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(R_XL)
                    .inner_margin(20.),
            )
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 72.).clamp(160., 420.));
                label(ui, text("Quit Waypoint?", 17., Weight::Semibold, TEXT));
                ui.add_space(8.);
                if self.showing_lock {
                    ui.label("Cancel and unlock Waypoint to review pending changes before quitting.");
                } else if let Exit::Wait(message) = &exit {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(*message);
                    });
                } else if let Exit::Review(result) = &exit {
                    if let Some(outcome) = result {
                        ScrollArea::vertical()
                            .max_height((ctx.screen_rect().height() * 0.35).min(180.))
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(outcome).wrap());
                            });
                    }
                    if unsaved {
                        ui.colored_label(
                            WARNING,
                            "Your Teleport pairing is unsaved. Discarding it may require a new invitation.",
                        );
                    }
                }
                ui.add_space(12.);
                ui.horizontal_wrapped(|ui| {
                    if Button::new("Cancel").show(ui).clicked() {
                        choice = Choice::Cancel;
                    }
                    if self.showing_lock || !matches!(exit, Exit::Review(_)) {
                        return;
                    }
                    if unsaved {
                        if Button::primary("Return to save").show(ui).clicked() {
                            choice = Choice::Save;
                        }
                        if Button::danger("Discard and quit").show(ui).clicked() {
                            choice = Choice::Quit;
                        }
                    } else if Button::primary("Quit").show(ui).clicked() {
                        choice = Choice::Quit;
                    }
                });
            });
        if modal.should_close() {
            choice = Choice::Cancel;
        }
        if !matches!(choice, Choice::Pending) {
            choice.apply(&mut self.m.lock());
            if matches!(choice, Choice::Save) {
                self.go(Page::Teleport);
                self.teleport.show_pairing();
            }
            ctx.request_repaint();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_keeps_exit_pending_through_recovery() {
        for window_close in [true, false] {
            let ctx = Context::default();
            let m = Monitor::without_workers(ctx.clone());
            let operation = m.begin_change(true).unwrap();
            if !window_close {
                tray::quit(&ctx, &m);
            }
            assert!(matches!(
                decide(&mut m.lock(), window_close, false, false),
                Exit::Wait(_)
            ));
            assert!(!m.lock().quitting);
            let message = "Activation failed. Previous VPNs restored.".to_string();
            m.lock().vpn_outcome = Some(message.clone());
            drop(operation);
            assert_eq!(
                decide(&mut m.lock(), false, false, false),
                Exit::Review(Some(message))
            );
            assert!(!m.lock().quitting);
            assert!(m.begin_change(true).is_none());
            Choice::Cancel.apply(&mut m.lock());
            assert!(m.begin_change(true).is_some());
        }
    }

    #[test]
    fn only_an_actual_exit_requires_a_pairing_decision() {
        let ctx = Context::default();
        let m = Monitor::without_workers(ctx.clone());
        m.set_tray(true);
        assert_eq!(decide(&mut m.lock(), true, false, true), Exit::Hide);
        assert!(m.lock().quit_request.is_none());
        tray::quit(&ctx, &m);
        assert_eq!(
            decide(&mut m.lock(), false, false, true),
            Exit::Review(None)
        );
        Choice::Save.apply(&mut m.lock());
        assert_eq!(decide(&mut m.lock(), false, false, true), Exit::Continue);
        m.lock().settings.close_to_tray = false;
        assert_eq!(decide(&mut m.lock(), true, false, true), Exit::Review(None));
        assert!(!m.lock().quitting);
        Choice::Cancel.apply(&mut m.lock());
        assert_eq!(decide(&mut m.lock(), false, false, true), Exit::Continue);
        tray::quit(&ctx, &m);
        assert_eq!(
            decide(&mut m.lock(), false, false, true),
            Exit::Review(None)
        );
        Choice::Quit.apply(&mut m.lock());
        assert_eq!(decide(&mut m.lock(), false, false, true), Exit::Close);
        assert!(m.lock().quitting);
        assert!(m.begin_change(true).is_none());
    }

    #[test]
    fn blocked_update_leaves_no_delayed_quit_after_cancel() {
        let m = Monitor::without_workers(Context::default());
        let change = m.begin_change(true).unwrap();
        assert_eq!(
            decide(&mut m.lock(), false, true, false),
            Exit::UpdateBlocked
        );
        drop(change);
        assert_eq!(decide(&mut m.lock(), false, false, false), Exit::Continue);
        assert_eq!(
            decide(&mut m.lock(), false, true, true),
            Exit::UpdateBlocked
        );
        assert_eq!(decide(&mut m.lock(), false, false, false), Exit::Continue);
        assert_eq!(decide(&mut m.lock(), false, true, false), Exit::Close);
    }
}
