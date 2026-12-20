use eframe::egui::{self, Event, Key};

#[derive(Default)]
pub(super) struct FormInput {
    pending: Vec<Event>,
    wheel_delta: egui::Vec2,
}

// Some Win32 layouts report Ctrl+W as logical F17 with scan code W.
// Keep actual function keys and layout-dependent letter shortcuts intact.
#[cfg(any(windows, test))]
fn windows_shortcut(event: &mut Event) {
    if let Event::Key {
        key,
        physical_key: Some(Key::W),
        modifiers,
        ..
    } = event
        && *key == Key::F17
        && modifiers.ctrl
        && !modifiers.alt
        && !modifiers.shift
    {
        *key = Key::W;
    }
}

impl Drop for FormInput {
    fn drop(&mut self) {
        self.discard_pending();
    }
}

impl FormInput {
    fn discard_pending(&mut self) {
        use zeroize::Zeroize;
        for event in self.pending.drain(..) {
            match event {
                Event::Text(mut text)
                | Event::Paste(mut text)
                | Event::Ime(
                    egui::ImeEvent::Preedit(mut text) | egui::ImeEvent::Commit(mut text),
                ) => text.zeroize(),
                _ => {}
            }
        }
    }

    // Apply physical wheel detents immediately. Keep native precision and zoom events.
    pub(super) fn wheel(&mut self, input: &mut egui::RawInput) {
        self.wheel_delta = egui::Vec2::ZERO;
        input.events.retain(|event| {
            if let Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta,
                modifiers,
            } = event
                && !modifiers.ctrl
                && !modifiers.command
                && !modifiers.mac_cmd
            {
                let movement = if modifiers.shift {
                    egui::vec2(delta.x + delta.y, 0.)
                } else {
                    *delta
                };
                self.wheel_delta += movement * 64.;
                false
            } else {
                true
            }
        });
    }

    pub(super) fn apply_wheel(&mut self, ctx: &egui::Context) {
        let delta = std::mem::take(&mut self.wheel_delta);
        if delta != egui::Vec2::ZERO {
            ctx.input_mut(|i| {
                i.raw_scroll_delta += delta;
                i.smooth_scroll_delta += delta;
            });
        }
    }

    // egui moves focus before delivering the frame's text events. If a
    // password and Tab arrive together, give the original field its edits
    // before advancing focus. Keep the remaining events in their input order.
    pub(super) fn order(&mut self, input: &mut egui::RawInput) -> bool {
        if !input.focused {
            self.discard_pending();
            return false;
        }
        #[cfg(windows)]
        input.events.iter_mut().for_each(windows_shortcut);
        if !self.pending.is_empty() {
            self.pending.append(&mut input.events);
            input.events = std::mem::take(&mut self.pending);
        }
        let mut edited = false;
        let mut tab = false;
        let mut back_tab = false;
        for (i, event) in input.events.iter().enumerate() {
            match event {
                Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if !edited && !tab {
                        tab = true;
                        back_tab = modifiers.shift;
                        continue;
                    }
                }
                Event::Text(_)
                | Event::Paste(_)
                | Event::Cut
                | Event::Ime(_)
                | Event::Key {
                    key: Key::Backspace | Key::Delete,
                    pressed: true,
                    ..
                } => {
                    // Shift+Tab assigns focus on the next pass.
                    if !back_tab {
                        edited = true;
                        continue;
                    }
                }
                _ => continue,
            }
            self.pending = input.events.split_off(i);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_moves_once_and_preserves_trackpad_and_zoom() {
        use egui::{Modifiers, MouseWheelUnit::*};
        let wheel = |unit, modifiers| Event::MouseWheel {
            unit,
            modifiers,
            delta: egui::vec2(0., -1.),
        };
        let mut raw = egui::RawInput {
            events: vec![
                wheel(Line, Modifiers::NONE),
                wheel(Line, Modifiers::SHIFT),
                wheel(Point, Modifiers::NONE),
                wheel(Line, Modifiers::CTRL),
            ],
            ..Default::default()
        };
        let mut form = FormInput::default();
        form.wheel(&mut raw);
        assert_eq!(raw.events.len(), 2);
        let ctx = egui::Context::default();
        form.apply_wheel(&ctx);
        form.apply_wheel(&ctx);
        assert_eq!(ctx.input(|i| i.smooth_scroll_delta), egui::vec2(-64., -64.));
    }

    fn tab() -> Event {
        Event::Key {
            key: Key::Tab,
            physical_key: Some(Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn hide_shortcut_preserves_function_keys_and_other_layouts() {
        let key = |logical, physical, modifiers| {
            let mut event = Event::Key {
                key: logical,
                physical_key: Some(physical),
                modifiers,
                pressed: true,
                repeat: false,
            };
            windows_shortcut(&mut event);
            let Event::Key { key, .. } = event else {
                unreachable!()
            };
            key
        };
        let ctrl = egui::Modifiers::CTRL;
        assert_eq!(key(Key::F17, Key::W, ctrl), Key::W);
        assert_eq!(key(Key::F17, Key::F17, ctrl), Key::F17);
        assert_eq!(key(Key::Z, Key::W, ctrl), Key::Z);
        assert_eq!(key(Key::F17, Key::W, egui::Modifiers::NONE), Key::F17);
    }

    #[test]
    fn a_focus_loss_discards_queued_edits() {
        let mut form = FormInput::default();
        let mut frame = egui::RawInput {
            events: vec![
                Event::Paste("first".into()),
                tab(),
                Event::Text("second".into()),
            ],
            ..Default::default()
        };
        assert!(form.order(&mut frame));
        assert_eq!(frame.events.len(), 1);
        frame.focused = false;
        frame.events.clear();
        assert!(!form.order(&mut frame));
        frame.focused = true;
        assert!(!form.order(&mut frame));
        assert!(frame.events.is_empty());
    }

    #[test]
    fn text_batched_with_tab_stays_in_its_original_field() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("passphrase");
        let mut password = String::new();
        let mut index = String::new();
        let mut form = FormInput::default();
        for (i, events) in [
            vec![],
            vec![
                Event::Text("fixture".into()),
                tab(),
                Event::Text("1".into()),
            ],
            vec![],
            vec![],
        ]
        .into_iter()
        .enumerate()
        {
            let mut frame = egui::RawInput {
                events,
                ..Default::default()
            };
            form.order(&mut frame);
            let _ = ctx.run(frame, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut password)
                            .id(id)
                            .password(true),
                    );
                    if i == 0 {
                        field.request_focus();
                    }
                    ui.text_edit_singleline(&mut index);
                });
            });
        }
        assert_eq!(index, "1");
        assert_eq!(password, "fixture");
    }
}
