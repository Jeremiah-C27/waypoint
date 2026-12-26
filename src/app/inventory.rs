// The OS keyring can prompt for an arbitrary amount of time. Read all three
// startup inventories behind the same unlock, without waiting in a frame.
use super::*;

struct Saved {
    targets: Result<Vec<crate::network::destination::Target>, String>,
    servers: Result<Vec<crate::network::ipmi::Profile>, String>,
    accounts: Result<Vec<tailnets::Profile>, String>,
}

impl Saved {
    fn load() -> Result<Self, String> {
        config::privacy::load_profiles(|| Self {
            targets: destination::DestinationPage::load(),
            servers: ipmi::Panel::load(),
            accounts: tailnets::Panel::load(),
        })
    }
}

#[derive(Default)]
pub(super) struct Startup {
    job: Job<Result<Saved, String>>,
    error: Option<String>,
}

impl Startup {
    pub(super) fn begin(ctx: &Context) -> Self {
        let mut startup = Self::default();
        startup.start(ctx, Saved::load);
        startup
    }

    fn start(
        &mut self,
        ctx: &Context,
        load: impl FnOnce() -> Result<Saved, String> + Send + 'static,
    ) {
        // The desktop may already be hidden in the tray when the keyring unlocks.
        let ctx = ctx.clone();
        if self
            .job
            .start_with_wake(load, move || ctx.request_repaint())
        {
            self.error = None;
        }
    }

    fn poll(&mut self, ctx: &Context) -> Option<Saved> {
        if self.job.busy() {
            match self.job.poll() {
                Some(Ok(saved)) => return Some(saved),
                Some(Err(error)) => self.error = Some(error),
                None if !self.job.busy() => self.error = Some("Profile loading stopped.".into()),
                None => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        None
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if let Some(error) = &self.error {
                ui.colored_label(WARNING, error);
                if Button::new("Retry").size(Size::Small).show(ui).clicked() {
                    self.start(ui.ctx(), Saved::load);
                    ui.ctx().request_repaint();
                }
            } else {
                ui.spinner();
                ui.label("Loading saved profiles…");
            }
        });
    }
}

impl Desktop {
    pub(super) fn poll_inventory(&mut self, ctx: &Context) {
        if let Some(saved) = self.inventory_startup.as_mut().and_then(|s| s.poll(ctx)) {
            self.destination.set_saved(&self.m, saved.targets);
            self.ipmi.set_saved(saved.servers);
            // Keep a tab the user has already opened while the keyring was
            // prompting. Otherwise, prefer the saved accounts when present.
            let mut accounts = tailnets::Panel::from_saved(ctx, saved.accounts);
            if self.page == Page::Tailscale || self.tailnets.parallel {
                accounts.parallel = self.tailnets.parallel;
            }
            self.tailnets = accounts;
            self.inventory_startup = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn delayed_unlock_allows_paint_and_retry_without_another_concurrent_read() {
        let ctx = Context::default();
        let mut startup = Startup::default();
        let (tx, rx) = mpsc::channel();
        startup.start(&ctx, move || {
            rx.recv_timeout(Duration::from_secs(5)).unwrap()
        });
        startup.start(&ctx, || panic!("duplicate profile read"));
        let _ = ctx.run(Default::default(), |ctx| {
            assert!(startup.poll(ctx).is_none());
            egui::CentralPanel::default().show(ctx, |ui| startup.show(ui));
        });
        assert!(startup.job.busy());
        tx.send(Err("Keyring locked".into())).unwrap();
        let wait = |startup: &mut Startup| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while startup.job.busy() {
                assert!(Instant::now() < deadline);
                if let Some(saved) = startup.poll(&ctx) {
                    return Some(saved);
                }
                std::thread::yield_now();
            }
            None
        };
        assert!(wait(&mut startup).is_none());
        assert_eq!(startup.error.as_deref(), Some("Keyring locked"));
        startup.start(&ctx, || {
            Ok(Saved {
                targets: Ok(vec![]),
                servers: Ok(vec![]),
                accounts: Ok(vec![]),
            })
        });
        assert!(wait(&mut startup).is_some());
        assert!(startup.error.is_none());
    }

    #[test]
    fn hidden_startup_wakes_only_after_the_result_is_available() {
        let ctx = Context::default();
        let (wake, repaint) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = wake.send(());
        });
        let mut startup = Startup::default();
        startup.start(&ctx, || Err("Keyring locked".into()));
        repaint.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(startup.poll(&ctx).is_none());
        assert_eq!(startup.error.as_deref(), Some("Keyring locked"));
    }
}
