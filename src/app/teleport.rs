mod direct;
use super::*;
use crate::network::teleport;
pub(super) use direct::directory::site_inventory;
const SITE_MANAGER: &str = "https://unifi.ui.com/";
pub(super) struct Directory<'a> {
    pub data: &'a teleport::direct::inventory::Inventory,
    pub sites: &'a [teleport::direct::Console],
    pub active: Option<&'a str>,
    pub routes: &'a [String],
    pub loaded: Option<Instant>,
    pub busy: bool,
    pub problem: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PairingExit {
    Clear,
    Saving,
    Unsaved,
}

#[derive(Default)]
pub(super) struct Panel {
    direct: direct::Direct,
}
impl Panel {
    pub(super) fn directory(&self) -> Option<Directory<'_>> {
        let (data, sites) = self.direct.directory_data()?;
        Some(Directory {
            data,
            sites,
            active: self.direct.active_site(),
            routes: &self.direct.routes,
            loaded: self.direct.loaded_at,
            busy: self.direct.syncing(),
            problem: self.direct.sync_problem(),
        })
    }

    pub(super) fn switch_request(&mut self) -> Option<Option<String>> {
        self.direct.open_switches.take()
    }

    pub(super) fn active_routes(&self) -> Option<(&str, &[String])> {
        self.direct.active_routes()
    }

    pub(super) fn pairing_exit(&self) -> PairingExit {
        self.direct.pairing_exit()
    }

    pub(super) fn show_pairing(&mut self) {
        self.direct.show_pairing();
    }

    pub(super) fn open_site(&mut self, id: &str, m: &Monitor) {
        if let Err(message) = self.direct.open_site(id) {
            m.info(message, Tone::Info);
        }
    }

    pub(super) fn open_directory(&mut self) {
        self.direct.open_sync();
    }

    pub(super) fn sync_directory(&mut self) {
        self.direct.refresh_inventory();
    }

    pub(super) fn summary(&self) -> Option<(&'static str, Color32)> {
        self.direct.pill()
    }
    pub(super) fn enter(&mut self) {
        self.direct.enter()
    }
    // A status send can fail synchronously. Receiving a reply or losing the
    // helper can also remove a split tunnel without changing the default route.
    fn track_tunnel(&mut self, m: &Monitor, update: impl FnOnce(&mut direct::Direct)) {
        let watching = self.direct.connected() && !self.direct.disconnecting();
        update(&mut self.direct);
        if watching && !self.direct.connected() {
            m.lock().invalidate_checks();
            m.publish();
            m.refresh();
        }
    }
    pub(super) fn refresh(&mut self, m: &Monitor) {
        self.track_tunnel(m, direct::Direct::refresh)
    }
    pub(super) fn refresh_button(&mut self, ui: &mut Ui, m: &Monitor) {
        if self.direct.refreshable()
            && Button::new("Refresh")
                .icon(Icon::Refresh)
                .size(Size::Small)
                .busy(self.direct.busy())
                .show(ui)
                .clicked()
        {
            self.refresh(m)
        }
    }
    pub(super) fn poll_actions(&mut self, ctx: &Context, m: &Monitor) {
        self.track_tunnel(m, |d| d.poll(ctx, m))
    }
    pub(super) fn leave(&mut self) {
        self.direct.clear_inputs()
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        can_check: bool,
        allowed: bool,
    ) -> Option<String> {
        self.direct.show(ui, m, allowed, can_check)
    }
}
