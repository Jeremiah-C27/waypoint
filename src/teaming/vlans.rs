use super::*;
use crate::network::teaming::vlans::{self, Change, Inventory, Parent, Profile, Spec};

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    job: Job<Result<Inventory, String>>,
    state: Option<Result<Inventory, String>>,
    draft: Option<Draft>,
    review: Option<Change>,
    confirmed: bool,
}

struct Draft {
    parent: Option<Parent>,
    tag: String,
    ip: IpChoice,
    address: String,
    activate: bool,
}

fn note(ui: &mut Ui, s: impl Into<String>) {
    ui.add(egui::Label::new(text(s, 13., Weight::Regular, TEXT_2)).wrap());
}

fn parent_title(n: &Parent) -> String {
    let kind = if n.bond { "Bond" } else { "Ethernet" };
    if n.active {
        format!("{}  ·  {kind}", n.name)
    } else {
        format!("{}  ·  {kind}  ·  Offline", n.name)
    }
}

impl Draft {
    fn new(inv: &Inventory) -> Self {
        Self {
            parent: inv.parents.first().cloned(),
            tag: String::new(),
            ip: IpChoice::Auto,
            address: String::new(),
            activate: false,
        }
    }

    fn spec(&self, inv: &Inventory) -> Result<Spec, String> {
        let parent = self
            .parent
            .clone()
            .ok_or("Choose a free Ethernet adapter or an active bond.")?;
        let tag =
            crate::network::vlan_id(&self.tag).ok_or("Enter a VLAN ID from 1 through 4094.")?;
        let interface = inv.suggest(&parent, tag);
        let address = match self.ip {
            IpChoice::Auto => Ipv4::Auto,
            IpChoice::Manual => Ipv4::Manual {
                addresses: vec![self.address.trim().into()],
                gateway: None,
                dns: vec![],
            },
            _ => Ipv4::Disabled,
        };
        let spec = Spec {
            parent,
            tag,
            interface,
            address,
            activate: self.activate,
        };
        inv.validate(&spec)?;
        Ok(spec)
    }

    fn show(&mut self, ui: &mut Ui, inv: &Inventory) -> Result<Spec, String> {
        label(ui, text("Add tagged VLAN", 16., Weight::Semibold, TEXT));
        ui.add_space(6.);
        note(ui, "Parent interface");
        egui::ComboBox::from_id_salt("vlan-parent")
            .icon(crate::widgets::dropdown_icon)
            .width(246.)
            .selected_text(
                self.parent
                    .as_ref()
                    .map(parent_title)
                    .unwrap_or_else(|| "Select an interface".to_owned()),
            )
            .show_ui(ui, |ui| {
                for n in &inv.parents {
                    if ui
                        .selectable_value(&mut self.parent, Some(n.clone()), parent_title(n))
                        .changed()
                    {
                        self.activate = false;
                    }
                }
            });
        ui.add_space(8.);
        field(ui, "VLAN ID", &mut self.tag, "1–4094", 135.);
        ui.add_space(8.);
        note(ui, "IPv4");
        widgets::segmented(
            ui,
            &mut self.ip,
            &[
                (IpChoice::Auto, "DHCP"),
                (IpChoice::Manual, "Static"),
                (IpChoice::Disabled, "Link only"),
            ],
        );
        if self.ip == IpChoice::Manual {
            field(
                ui,
                "IPv4 address and prefix",
                &mut self.address,
                "192.0.2.10/24",
                225.,
            );
        }
        ui.add_space(6.);
        let active = self.parent.as_ref().is_some_and(|p| p.active);
        ui.add_enabled_ui(active, |ui| {
            widgets::checkbox(ui, &mut self.activate, "Activate after saving");
        });
        if !active {
            note(ui, "Connect the parent before activating this VLAN.");
        }
        note(
            ui,
            "Manual activation only. The parent keeps its default route and DNS. IPv6 is disabled on the new interface.",
        );
        let spec = self.spec(inv);
        match &spec {
            Err(reason) if !self.tag.is_empty() => warning_line(ui, reason, WARNING),
            Ok(s) => note(ui, format!("New interface  ·  {}", s.interface)),
            _ => {}
        }
        spec
    }
}

impl Panel {
    pub(super) fn modal_open(&self) -> bool {
        self.open && (self.draft.is_some() || self.review.is_some())
    }

    /// Page actions, shown in the top bar.
    pub(super) fn actions(&mut self, ui: &mut Ui, busy: bool) {
        if Button::new("Refresh")
            .icon(Icon::Refresh)
            .size(Size::Small)
            .busy(self.job.busy())
            .enabled(!busy)
            .show(ui)
            .clicked()
        {
            self.refresh();
        }
        let inv = match &self.state {
            Some(Ok(inv)) if !inv.parents.is_empty() && !busy => Some(inv),
            _ => None,
        };
        let shortcut = !ui.ctx().wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
        let clicked = Button::primary("Add VLAN")
            .icon(Icon::Plus)
            .size(Size::Small)
            .shortcut("Ctrl N")
            .enabled(inv.is_some())
            .show(ui)
            .clicked();
        if (clicked || shortcut)
            && !self.modal_open()
            && let Some(inv) = inv
        {
            self.draft = Some(Draft::new(inv));
        }
    }

    pub(super) fn clear_review(&mut self) {
        self.draft = None;
        self.review = None;
        self.confirmed = false;
    }

    pub(super) fn refresh(&mut self) {
        self.clear_review();
        self.state = None;
        self.job.start(vlans::load);
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        if let Some(result) = self.job.poll() {
            self.state = Some(result);
        }
        if self.job.busy() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, busy: bool) -> Option<Change> {
        note(
            ui,
            "Create 802.1Q interfaces on Ethernet or a bond. Allow each tag on the corresponding switch trunk.",
        );
        ui.add_space(12.);
        if busy {
            note(ui, "Waiting for NetworkManager to confirm the change…");
            return None;
        }
        // Moved out while drawing so the dialog can borrow the rest of the panel.
        let state = self.state.take();
        let submit = match &state {
            Some(Ok(inv)) => {
                self.list(ui, inv);
                self.dialog(ui.ctx(), inv)
            }
            Some(Err(reason)) => {
                warning_line(ui, reason, WARNING);
                None
            }
            None => {
                note(ui, "Reading VLAN profiles…");
                None
            }
        };
        self.state = state;
        submit
    }

    fn list(&mut self, ui: &mut Ui, inv: &Inventory) {
        if inv.parents.is_empty() {
            note(
                ui,
                "Connect an Ethernet adapter or activate a bond to add a VLAN.",
            );
        } else {
            let count = inv.profiles.len();
            note(
                ui,
                if count == 1 {
                    "1 saved profile".into()
                } else {
                    format!("{count} saved profiles")
                },
            );
        }
        for row in &inv.profiles {
            ui.add_space(10.);
            ui.push_id(&row.uuid, |ui| {
                widgets::card(ui, |ui| {
                    if let Some(action) = profile(ui, inv, row) {
                        self.review = Some(action);
                    }
                });
            });
        }
    }

    fn dialog(&mut self, ctx: &Context, inv: &Inventory) -> Option<Change> {
        if self.draft.is_none() && self.review.is_none() {
            return None;
        }
        let mut submit = None;
        let mut back = false;
        let mut cancel = false;
        let r = egui::Modal::new(Id::new("vlan-dialog"))
            .backdrop_color(Color32::from_black_alpha(120))
            .frame(modal_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(460.);
                widgets::fill_height(ui);
                if let Some(change) = self.review.as_ref() {
                    let (title, detail, warning) = review(change, inv);
                    label(ui, text(title, 16., Weight::Semibold, TEXT));
                    ui.add_space(5.);
                    note(ui, detail);
                    ui.add_space(6.);
                    warning_line(ui, warning, WARNING);
                    widgets::checkbox(
                        ui,
                        &mut self.confirmed,
                        "I reviewed the interface and can recover locally.",
                    );
                    ui.add_space(12.);
                    ui.horizontal_wrapped(|ui| {
                        let button = if matches!(change, Change::Remove(_)) {
                            Button::danger("Remove VLAN")
                        } else {
                            Button::primary("Apply changes")
                        };
                        if button.enabled(self.confirmed).show(ui).clicked() {
                            submit = Some(change.clone());
                        }
                        if self.draft.is_some() {
                            back = Button::new("Back").show(ui).clicked();
                        }
                        cancel = Button::ghost("Cancel").show(ui).clicked();
                    });
                } else if let Some(draft) = &mut self.draft {
                    let spec = draft.show(ui, inv);
                    ui.add_space(12.);
                    ui.horizontal_wrapped(|ui| {
                        if Button::primary("Review changes")
                            .enabled(spec.is_ok())
                            .show(ui)
                            .clicked()
                        {
                            self.review = spec.ok().map(Change::Add);
                        }
                        cancel = Button::ghost("Cancel").show(ui).clicked();
                    });
                }
            });
        // From a review of a new VLAN, Escape returns to the form.
        if escaped(ctx, &r) {
            back = self.draft.is_some() && self.review.is_some();
            cancel = !back;
        }
        if back || cancel {
            self.confirmed = false;
            self.review = None;
            if cancel {
                self.draft = None;
            }
        }
        submit
    }
}

fn profile(ui: &mut Ui, inv: &Inventory, p: &Profile) -> Option<Change> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        pill(ui, &format!("VLAN {}", p.tag), ACCENT_TEXT, false);
        label(ui, text(&p.name, 15., Weight::Semibold, TEXT));
        if p.active {
            pill(ui, "Active", SUCCESS, true);
        } else {
            pill(ui, "Saved", TEXT_2, false);
        }
        if p.route {
            pill(ui, "Internet route", WARNING, false);
        }
    });
    ui.horizontal_wrapped(|ui| {
        label(ui, mono_text(&p.interface, 13., TEXT));
        let parent = inv.parent_name(p);
        if !parent.is_empty() {
            note(ui, format!("on {parent}"));
        }
        note(ui, p.protocol());
        note(ui, format!("IPv4  ·  {}", p.ipv4()));
    });
    if !inv.operable(p) {
        note(
            ui,
            "Read only. Use NetworkManager for nested, unbound or controller-managed VLANs.",
        );
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        if p.active {
            if Button::new("Stop").size(Size::Small).show(ui).clicked() {
                action = Some(Change::Stop(p.clone()));
            }
        } else if Button::new("Activate")
            .size(Size::Small)
            .enabled(inv.can_start(p))
            .show(ui)
            .on_disabled_hover_text(
                "Connect the parent and check that the VLAN interface name is available.",
            )
            .clicked()
        {
            action = Some(Change::Start(p.clone()));
        }
        if Button::ghost("Remove VLAN")
            .size(Size::Small)
            .show(ui)
            .clicked()
        {
            action = Some(Change::Remove(p.clone()));
        }
    });
    action
}

fn review(change: &Change, inv: &Inventory) -> (String, String, &'static str) {
    match change {
        Change::Add(s) => {
            let verb = if s.activate {
                "Save and activate"
            } else {
                "Save"
            };
            (
                format!("{verb} VLAN {} on {}", s.tag, s.parent.name),
                format!(
                    "{}  ·  802.1Q  ·  IPv4 {}  ·  Manual activation",
                    s.interface,
                    ipv4_text(&s.address)
                ),
                "Check that the switch carries this tag. This change is local and keeps existing default routes and DNS settings.",
            )
        }
        Change::Start(p) | Change::Stop(p) | Change::Remove(p) => {
            let (verb, warning) = match change {
                Change::Start(_) => (
                    "Activate",
                    "This profile will apply its saved IP, route and DNS settings. Existing connections may be interrupted.",
                ),
                Change::Stop(_) => (
                    "Stop",
                    "Traffic on this interface will stop. This can interrupt a remote session. The profile will stay saved.",
                ),
                _ => (
                    "Remove",
                    "This deletes the VLAN profile and its saved settings. Active connections on it will stop.",
                ),
            };
            (
                format!("{verb} VLAN {} on {}", p.tag, inv.parent_name(p)),
                format!("{}  ·  {}  ·  IPv4 {}", p.name, p.interface, p.ipv4()),
                warning,
            )
        }
    }
}
