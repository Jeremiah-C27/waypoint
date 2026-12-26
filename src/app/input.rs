use super::{Cmd, ImportDialog, Page, PaletteState, shortcut};
use eframe::egui::{self, Context, Event, Key, KeyboardShortcut, Modifiers};

// egui's consume_shortcut accepts extra Shift and Alt modifiers and held keys.
// A repeat or a different chord must never start a second network operation.
pub(super) fn consume_exact(ctx: &Context, shortcut: KeyboardShortcut) -> bool {
    ctx.input_mut(|input| {
        let mut pressed = false;
        input.events.retain(|event| {
            if let Event::Key {
                key,
                pressed: true,
                modifiers,
                repeat,
                ..
            } = event
                && *key == shortcut.logical_key
                && modifiers.matches_exact(shortcut.modifiers)
            {
                pressed |= !repeat;
                return false;
            }
            true
        });
        pressed
    })
}

pub(super) fn section_shortcut(ctx: &Context) -> Option<Page> {
    // On layouts such as French AZERTY, typing a digit requires Shift.
    let cmd = Modifiers::COMMAND;
    [
        (Key::Num1, Page::Home),
        (Key::Num2, Page::Vpns),
        (Key::Num3, Page::Teaming),
        (Key::Num4, Page::Diagnostics),
        (Key::Num5, Page::Settings),
        (Key::Num6, Page::Tailscale),
        (Key::Num7, Page::Switches),
        (Key::Num8, Page::Destination),
        (Key::Num9, Page::Ipmi),
        (Key::Num0, Page::Teleport),
    ]
    .into_iter()
    .find_map(|(key, page)| {
        (consume_exact(ctx, shortcut(cmd, key))
            || consume_exact(ctx, shortcut(cmd | Modifiers::SHIFT, key)))
        .then_some(page)
    })
}

pub(super) fn popup_open(ctx: &Context) -> bool {
    ctx.memory_mut(|m| {
        if !m.any_popup_open() {
            return false;
        }
        // Sidebar navigation can remove a combo box before it handles the outside
        // click. egui then remembers its popup even after the popup area is gone.
        if m.layer_ids()
            .any(|layer| m.is_popup_open(layer.id) && m.areas().is_visible(&layer))
        {
            return true;
        }
        m.close_popup();
        false
    })
}

pub(super) fn palette_shortcut(
    ctx: &Context,
    palette: &mut Option<PaletteState>,
    blocked: bool,
) -> bool {
    if blocked {
        return true;
    }
    if consume_exact(ctx, shortcut(Modifiers::COMMAND, Key::K)) {
        if palette.take().is_none() {
            *palette = Some(PaletteState::new());
        }
        return true;
    }
    palette.is_some()
}

pub(super) fn vpn_shortcut(ctx: &Context, windows: bool) -> Option<Cmd> {
    if ctx.wants_keyboard_input() {
        return None;
    }
    if consume_exact(ctx, shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::D)) {
        return Some(if windows {
            Cmd::AddVpn
        } else {
            Cmd::DisconnectAll
        });
    }
    (!windows && consume_exact(ctx, shortcut(Modifiers::COMMAND, Key::Z))).then_some(Cmd::Undo)
}

impl PaletteState {
    pub(super) fn new() -> Self {
        Self {
            query: String::new(),
            selected: None,
            selected_index: None,
            focus: true,
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        matches: impl FnOnce(&str) -> Vec<super::Item>,
    ) -> egui::ModalResponse<Option<Cmd>> {
        use crate::{
            palette,
            theme::*,
            widgets::{self, Icon, kbd, text},
        };
        use egui::{Align2, Color32, Frame, Id, Margin, Stroke, vec2};

        let screen = ctx.screen_rect();
        let top = ((screen.height() - 500.) / 2.).clamp(6., 88.);
        let id = Id::new("palette");
        let input = Id::new(super::PALETTE_ID);
        egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0., top)))
            .backdrop_color(Color32::from_black_alpha(120))
            .frame(
                Frame::new()
                    .fill(ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(R_XL)
                    .shadow(ctx.style().visuals.window_shadow),
            )
            .show(ctx, |ui| {
                ui.set_width((screen.width() - 24.).clamp(160., 580.));
                ui.spacing_mut().item_spacing.y = 0.;
                let active = !self.focus
                    && ctx.memory(|m| {
                        !m.any_popup_open()
                            && m.allows_interaction(ui.layer_id())
                            && m.focused().is_none_or(|id| id == input)
                    })
                    && !ctx
                        .read_response(input)
                        .is_some_and(|r| r.context_menu_opened());
                let pressed = |key| active && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
                let movement =
                    i32::from(pressed(Key::ArrowDown)) - i32::from(pressed(Key::ArrowUp));
                let enter = active && consume_exact(ctx, shortcut(Modifiers::NONE, Key::Enter));
                Frame::new()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (icon, _) =
                                ui.allocate_exact_size(vec2(16., 16.), egui::Sense::hover());
                            widgets::icon_at(ui, icon.center(), Icon::Search, 15., TEXT_3);
                            let field = ui.add(widgets::edit(
                                egui::TextEdit::singleline(&mut self.query)
                                    .id(input)
                                    .return_key(None)
                                    .hint_text(
                                        egui::RichText::new("Search commands, sites and VPNs…")
                                            .color(TEXT_3),
                                    )
                                    .font(font(15., Weight::Regular))
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .margin(Margin::symmetric(0, 4)),
                            ));
                            if std::mem::take(&mut self.focus)
                                || (active && !ctx.wants_keyboard_input())
                            {
                                field.request_focus();
                            }
                            if field.changed() {
                                self.selected = None;
                                self.selected_index = None;
                            }
                        });
                    });
                let query = self.query.trim();
                let items = matches(query);
                let selected = palette::selection(&items, &mut self.selected, movement);
                let reveal = selected != self.selected_index || movement != 0 || enter;
                self.selected_index = selected;
                let mut run = None;
                widgets::divider(ui);
                if selected.is_none() && !items.is_empty() {
                    super::description(ui, "That action changed. Select a command to continue.");
                }
                // Reserve space for the footer, its divider and the bottom edge.
                let height = (screen.bottom() - ui.next_widget_position().y - 56.).clamp(36., 380.);
                egui::ScrollArea::vertical()
                    .animated(!enter)
                    .max_height(height)
                    .min_scrolled_height(36.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
                            let rows = palette::results(
                                ui,
                                input,
                                &items,
                                selected,
                                query.is_empty(),
                                reveal,
                            );
                            // After manual scrolling, Enter first reveals a hidden
                            // selection. Only a visible command can be run.
                            if enter && rows.selection_visible && ctx.memory(|m| m.has_focus(input))
                            {
                                run = self.selected.clone();
                            }
                            if let Some((index, clicked)) = rows.pick
                                && (!enter || clicked)
                            {
                                self.selected = Some(items[index].cmd.clone());
                                self.selected_index = Some(index);
                                if clicked {
                                    run = self.selected.clone();
                                }
                            }
                        });
                    });
                widgets::divider(ui);
                Frame::new()
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.;
                            for (k, what) in [("↑↓", "navigate"), ("↵", "run"), ("Esc", "close")]
                            {
                                kbd(ui, k);
                                ui.add(
                                    egui::Label::new(text(what, 11., Weight::Regular, TEXT_3))
                                        .selectable(false),
                                );
                            }
                        });
                    });
                run
            })
    }
}

impl ImportDialog {
    pub(super) fn show(
        &mut self,
        ctx: &Context,
        picker: bool,
        submit: impl FnOnce(&str) -> bool,
    ) -> bool {
        use crate::{
            system,
            theme::*,
            widgets::{self, Button, text},
        };
        use egui::{Align, Color32, Frame, Id, Layout, Margin, Stroke, vec2};

        let mut cancel = false;
        let mut import = false;
        let modal = egui::Modal::new(Id::new("import"))
            .backdrop_color(Color32::from_black_alpha(120))
            .frame(
                Frame::new()
                    .fill(ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(R_XL)
                    .inner_margin(Margin::same(20))
                    .shadow(ctx.style().visuals.window_shadow),
            )
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 64.).clamp(160., 460.));
                ui.label(text(
                    "Import WireGuard configuration",
                    16.,
                    Weight::Semibold,
                    TEXT,
                ));
                super::description(
                    ui,
                    "NetworkManager stores the keys. Waypoint never reads them.",
                );
                ui.add_space(12.);
                if let Some(Some(p)) = self.picking.poll() {
                    self.path = p.display().to_string();
                }
                ui.horizontal(|ui| {
                    let w = ui.available_width() - if picker { 92. } else { 0. };
                    let path = ui.add_sized(
                        vec2(w, 30.),
                        widgets::edit(
                            egui::TextEdit::singleline(&mut self.path)
                                .hint_text(egui::RichText::new("/path/to/wg0.conf").color(TEXT_3))
                                .return_key(None)
                                .font(mono(12.5))
                                .margin(Margin::symmetric(8, 7)),
                        ),
                    );
                    ctx.accesskit_node_builder(path.id, |node| {
                        node.set_label("WireGuard file path")
                    });
                    import = path.has_focus()
                        && consume_exact(ctx, shortcut(Modifiers::NONE, Key::Enter));
                    if picker
                        && Button::new("Browse…")
                            .busy(self.picking.busy())
                            .show(ui)
                            .clicked()
                    {
                        self.picking.start(system::pick_file);
                    }
                });
                ui.add_space(16.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let enabled = !self.path.trim().is_empty() && !self.picking.busy();
                    import = (Button::primary("Import")
                        .enabled(enabled)
                        .show(ui)
                        .clicked()
                        || import)
                        && enabled;
                    cancel = Button::new("Cancel").show(ui).clicked();
                });
            });
        cancel || modal.should_close() || (import && submit(self.path.trim()))
    }
}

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
    use egui::accesskit::{Action, ActionRequest, Live, Role};

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn frame(events: Vec<Event>) -> egui::RawInput {
        egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(380., 270.),
            )),
            ..Default::default()
        }
    }

    #[test]
    fn section_shortcuts_accept_shifted_logical_digits_only() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        for (key, modifiers, page) in [
            (Key::Num4, ctrl, Some(Page::Diagnostics)),
            (Key::Num4, ctrl | Modifiers::SHIFT, Some(Page::Diagnostics)),
            (Key::Num6, ctrl | Modifiers::SHIFT, Some(Page::Tailscale)),
            (Key::Num6, ctrl | Modifiers::ALT, None),
            (Key::Num6, Modifiers::SHIFT, None),
            (Key::Minus, ctrl, None),
        ] {
            let ctx = Context::default();
            let _ = ctx.run(frame(vec![press(key, modifiers)]), |ctx| {
                assert_eq!(section_shortcut(ctx), page);
                assert_eq!(ctx.input(|i| i.key_pressed(key)), page.is_none());
            });
        }
    }

    #[test]
    fn leaving_a_page_with_a_dropdown_open_restores_shortcuts() {
        let ctx = Context::default();
        let _ = ctx.run(frame(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let anchor = ui.button("Required account");
                let id = ui.make_persistent_id("accounts");
                ui.memory_mut(|m| m.open_popup(id));
                egui::popup_below_widget(
                    ui,
                    id,
                    &anchor,
                    egui::PopupCloseBehavior::CloseOnClick,
                    |ui| ui.label("Any network"),
                );
            });
        });
        let _ = ctx.run(frame(vec![]), |ctx| {
            assert!(popup_open(ctx));
            egui::CentralPanel::default().show(ctx, |ui| ui.label("Home"));
        });
        let mut palette = None;
        let _ = ctx.run(frame(vec![press(Key::K, Modifiers::COMMAND)]), |ctx| {
            assert!(palette_shortcut(ctx, &mut palette, popup_open(ctx)));
            assert!(palette.is_some());
            assert!(!ctx.memory(|m| m.any_popup_open()));
        });
    }

    #[test]
    fn network_shortcuts_require_exact_modifiers_and_no_focused_editor() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        for (key, modifiers, windows, expected) in [
            (Key::Z, ctrl, false, Some(Cmd::Undo)),
            (Key::Z, ctrl | Modifiers::SHIFT, false, None),
            (Key::Z, ctrl | Modifiers::ALT, false, None),
            (
                Key::D,
                ctrl | Modifiers::SHIFT,
                false,
                Some(Cmd::DisconnectAll),
            ),
            (Key::D, ctrl | Modifiers::SHIFT, true, Some(Cmd::AddVpn)),
            (
                Key::D,
                ctrl | Modifiers::SHIFT | Modifiers::ALT,
                false,
                None,
            ),
        ] {
            for editing in [false, true] {
                let ctx = Context::default();
                let _ = ctx.run(frame(vec![press(key, modifiers)]), |ctx| {
                    if editing {
                        ctx.memory_mut(|m| m.request_focus(egui::Id::new("editor")));
                    }
                    let action = vpn_shortcut(ctx, windows);
                    assert_eq!(action.as_ref(), expected.as_ref().filter(|_| !editing));
                    assert_eq!(ctx.input(|i| i.key_pressed(key)), action.is_none());
                });
            }
        }
    }

    #[test]
    fn another_dialog_blocks_the_palette() {
        let ctx = Context::default();
        let mut palette = None;
        let _ = ctx.run(frame(vec![press(Key::K, Modifiers::COMMAND)]), |ctx| {
            assert!(palette_shortcut(ctx, &mut palette, true));
            assert!(palette.is_none());
        });
    }

    #[test]
    fn wireguard_dialog_respects_focus_cancel_and_rejected_submissions() {
        for (label, key, accepted, calls, close) in [
            ("Cancel", Key::Enter, true, 0, true),
            ("WireGuard file path", Key::Escape, true, 0, true),
            ("WireGuard file path", Key::Enter, true, 1, true),
            ("Import", Key::Enter, true, 1, true),
            ("Import", Key::Enter, false, 1, false),
        ] {
            let ctx = Context::default();
            crate::theme::install(&ctx);
            ctx.enable_accesskit();
            let mut dialog = ImportDialog {
                path: " demo.conf ".to_owned(),
                picking: Default::default(),
            };
            let mut received = Vec::new();
            let mut closed = false;
            let mut draw = |events| {
                ctx.run(frame(events), |ctx| {
                    closed = dialog.show(ctx, false, |path| {
                        received.push(path.to_owned());
                        accepted
                    });
                })
                .platform_output
                .accesskit_update
                .unwrap()
            };
            draw(vec![]);
            let tree = draw(vec![]);
            let target = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap()
                .0;
            let focused = draw(vec![Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target,
                data: None,
            })]);
            assert_eq!(focused.focus, target, "{label}");
            draw(vec![press(key, Modifiers::NONE)]);
            assert_eq!(received, vec!["demo.conf"; calls], "{label} {key:?}");
            assert_eq!(closed, close, "{label} {key:?}");
            assert_eq!(dialog.path, " demo.conf ");
        }
    }

    #[test]
    fn palette_restores_search_focus_after_an_interruption() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut palette = PaletteState::new();
        let input = egui::Id::new(super::super::PALETTE_ID);
        let mut draw = |events| {
            let _ = ctx.run(frame(events), |ctx| {
                palette.show(ctx, |_| Vec::new());
            });
        };
        draw(vec![]);
        draw(vec![]);
        assert!(ctx.memory(|m| m.has_focus(input)));
        let _ = ctx.run(frame(vec![]), |_| {});
        assert!(!ctx.wants_keyboard_input());
        draw(vec![]);
        assert!(ctx.memory(|m| m.has_focus(input)));
        draw(vec![Event::Text("VPN".into())]);
        assert_eq!(palette.query, "VPN");
    }

    fn vpn_item(title: String, cmd: Cmd) -> crate::palette::Item {
        crate::palette::Item {
            icon: crate::widgets::Icon::Shield,
            title,
            subtitle: "VPN".into(),
            group: "VPNs",
            hint: None,
            cmd,
        }
    }

    fn disconnect_items() -> Vec<crate::palette::Item> {
        (0..20)
            .map(|n| {
                vpn_item(
                    format!("Disconnect VPN {n}"),
                    Cmd::Disconnect(n.to_string()),
                )
            })
            .collect()
    }

    #[test]
    fn accesskit_click_follows_the_command_and_rejects_changed_actions() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        let mut palette = PaletteState::new();
        let mut draw = |events, items: &[crate::palette::Item]| {
            let mut run = None;
            let output = ctx.run(frame(events), |ctx| {
                run = palette.show(ctx, |_| items.to_vec()).inner;
            });
            (output.platform_output.accesskit_update.unwrap(), run)
        };
        let connect = vpn_item("Connect Office".into(), Cmd::Connect("office".into()));
        let disconnect = vpn_item("Disconnect Office".into(), Cmd::Disconnect("office".into()));
        let other = vpn_item("Connect Office".into(), Cmd::Connect("other".into()));
        let original = std::slice::from_ref(&connect);
        draw(vec![], original);
        let (tree, _) = draw(vec![], original);
        let target = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::ListBoxOption)
            .unwrap()
            .0;
        let click = || {
            vec![Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target,
                data: None,
            })]
        };
        assert_eq!(draw(click(), &[disconnect]).1, None);
        assert_eq!(draw(click(), std::slice::from_ref(&other)).1, None);
        assert_eq!(
            draw(click(), &[other, connect]).1,
            Some(Cmd::Connect("office".into()))
        );
    }

    #[test]
    fn inventory_reordering_reveals_the_same_selected_command() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut palette = PaletteState::new();
        let mut rows = disconnect_items();
        let mut time = 0.;
        let mut draw = |events, items: &[crate::palette::Item]| {
            let mut raw = frame(events);
            time += 1.;
            raw.time = Some(time);
            let mut run = None;
            let _ = ctx.run(raw, |ctx| {
                run = palette.show(ctx, |_| items.to_vec()).inner;
            });
            run
        };
        draw(vec![], &rows);
        draw(vec![], &rows);
        rows.rotate_left(1);
        // Let the scroll animation settle without any keyboard input.
        for _ in 0..3 {
            draw(vec![], &rows);
        }
        assert_eq!(
            draw(vec![press(Key::Enter, Modifiers::NONE)], &rows),
            Some(Cmd::Disconnect("0".into()))
        );
    }

    #[test]
    fn enter_reveals_a_scrolled_away_command_before_running_it() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut palette = PaletteState {
            query: "VPN".into(),
            ..PaletteState::new()
        };
        let mut draw = |events, scroll| {
            let mut run = None;
            let _ = ctx.run(frame(events), |ctx| {
                ctx.input_mut(|i| i.smooth_scroll_delta.y = scroll);
                run = palette.show(ctx, |_| disconnect_items()).inner;
            });
            run
        };
        draw(vec![], 0.);
        draw(vec![], 0.);
        let field = ctx
            .read_response(egui::Id::new(super::super::PALETTE_ID))
            .unwrap();
        let pointer = field.rect.center_bottom() + egui::vec2(0., 35.);
        draw(vec![Event::PointerMoved(pointer)], -320.);
        draw(vec![], 0.);
        let enter = press(Key::Enter, Modifiers::NONE);
        assert_eq!(draw(vec![enter.clone()], 0.), None);
        let mut release = enter.clone();
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        draw(vec![release], 0.);
        assert_eq!(draw(vec![enter], 0.), Some(Cmd::Disconnect("0".into())));
    }

    #[test]
    fn zoomed_palette_names_and_announces_the_command_that_enter_runs() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        let mut palette = PaletteState::new();
        let title = format!("Disconnect {} Amsterdam", "long profile name ".repeat(4));
        let target = Cmd::Disconnect("ams".into());
        let mut run = None;
        let mut draw = |events| {
            ctx.run(frame(events), |ctx| {
                let modal = palette.show(ctx, |q| {
                    let items = [
                        ("Open VPN".to_owned(), Cmd::Vpns),
                        (title.clone(), target.clone()),
                        (
                            "Disconnect Berlin".to_owned(),
                            Cmd::Disconnect("ber".into()),
                        ),
                        (
                            "Disconnect London".to_owned(),
                            Cmd::Disconnect("lon".into()),
                        ),
                    ]
                    .into_iter()
                    .map(|(title, cmd)| vpn_item(title, cmd))
                    .collect();
                    crate::palette::rank(q, items)
                });
                assert!(
                    ctx.screen_rect().contains_rect(modal.response.rect),
                    "{:?}",
                    modal.response.rect
                );
                run = modal.inner;
            })
            .platform_output
            .accesskit_update
            .unwrap()
        };
        draw(vec![]);
        draw(vec![]);
        let tree = draw(vec![press(Key::ArrowDown, Modifiers::NONE)]);
        let field = &tree
            .nodes
            .iter()
            .find(|(id, _)| id == &tree.focus)
            .unwrap()
            .1;
        let selected = &tree
            .nodes
            .iter()
            .find(|(id, _)| Some(*id) == field.active_descendant())
            .unwrap()
            .1;
        assert_eq!(selected.role(), Role::ListBoxOption);
        assert_eq!(selected.is_selected(), Some(true));
        assert_eq!(selected.label(), Some(format!("{title} · VPN").as_str()));
        assert!(tree.nodes.iter().any(|(_, n)| {
            n.live() == Some(Live::Polite) && n.label().is_some_and(|s| s.contains(&title))
        }));
        let filtered = draw(vec![Event::Text("Amsterdam".into())]);
        assert_eq!(
            filtered
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::ListBoxOption)
                .count(),
            1
        );
        draw(vec![press(Key::Enter, Modifiers::NONE)]);
        assert_eq!(run, Some(target));
    }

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
