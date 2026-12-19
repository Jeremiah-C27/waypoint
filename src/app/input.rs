use eframe::egui::{self, Event, Key};

#[derive(Default)]
pub(super) struct FormInput {
    pending: Vec<Event>,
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

impl FormInput {
    // egui moves focus before delivering the frame's text events. If a
    // password and Tab arrive together, give the original field its edits
    // before advancing focus. Keep the remaining events in their input order.
    pub(super) fn order(&mut self, input: &mut egui::RawInput) -> bool {
        if !input.focused {
            self.pending.clear();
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
