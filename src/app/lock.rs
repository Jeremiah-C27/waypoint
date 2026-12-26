//! A local privacy screen. Background jobs and tunnels keep running.
//! The OS owns verification. Only an idle timeout is stored by Waypoint.
use super::*;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

mod verify;

// Tray menus may outlive a frame, especially while the main window is hidden.
// Restrict them whenever the policy is enabled, even before the idle deadline.
static RESTRICTED: AtomicBool = AtomicBool::new(false);
pub(crate) fn ui_locked() -> bool {
    RESTRICTED.load(Ordering::Acquire)
}

const CHOICES: [u8; 5] = [0, 1, 5, 15, 30];
const MAX_VERIFY: Duration = Duration::from_secs(90);

fn read(path: &Path) -> io::Result<u8> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Ok(meta) if !meta.is_file() || meta.len() > 4 => {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Err(e) => return Err(e),
        _ => {}
    }
    fs::read_to_string(path)?
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|m| CHOICES.contains(m))
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn save(path: &Path, minutes: u8) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    crate::config::create_private_dir(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(file, "{minutes}")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[derive(Clone, Copy)]
struct Activity {
    monotonic: Instant,
    wall: SystemTime,
}

impl Activity {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    // Some monotonic clocks stop across suspend. A backward clock jump
    // cannot extend an unlocked session either.
    fn elapsed(self, now: Self) -> Duration {
        now.monotonic
            .saturating_duration_since(self.monotonic)
            .max(now.wall.duration_since(self.wall).unwrap_or(Duration::MAX))
    }
}

#[derive(Clone, Copy)]
enum Action {
    Unlock,
    Set(u8),
}

pub(super) struct Panel {
    file: Option<std::path::PathBuf>,
    minutes: u8,
    choice: u8,
    activity: Activity,
    locked: bool,
    verification: Job<(Action, Activity, Result<(), &'static str>)>,
    error: Option<&'static str>,
}

impl Default for Panel {
    fn default() -> Self {
        let file = directories::ProjectDirs::from("com", "Astra", "Waypoint")
            .map(|d| d.config_dir().join("lock-minutes"));
        let policy = file.as_deref().and_then(|p| read(p).ok());
        let minutes = policy.unwrap_or(5);
        RESTRICTED.store(minutes != 0, Ordering::Release);
        Self {
            file,
            minutes,
            choice: minutes,
            activity: Activity::now(),
            locked: minutes != 0,
            verification: Job::default(),
            error: policy
                .is_none()
                .then_some("Could not read the lock setting. Verify your identity to continue."),
        }
    }
}

impl Panel {
    pub(super) fn is_locked(&self) -> bool {
        self.locked
    }

    pub(super) fn enabled(&self) -> bool {
        self.minutes != 0
    }

    pub(super) fn lock(&mut self) {
        if self.enabled() {
            self.locked = true;
            self.error = None;
            // Discard a pending policy change if its session has ended.
            self.verification = Job::default();
            self.choice = self.minutes;
        }
    }

    fn verify(&mut self, action: Action) {
        self.error = None;
        self.verification
            .start(move || (action, Activity::now(), verify::request()));
    }

    fn apply(
        &mut self,
        action: Action,
        started: Activity,
        result: Result<(), &'static str>,
        now: Activity,
    ) {
        if let Err(msg) = result {
            self.error = Some(msg);
            return;
        }
        if started.elapsed(now) >= MAX_VERIFY {
            self.error = Some("Verification expired. Try again.");
            return;
        }
        match action {
            Action::Unlock if self.locked => self.locked = false,
            Action::Set(minutes) if !self.locked => {
                if !self.file.as_ref().is_some_and(|p| save(p, minutes).is_ok()) {
                    self.error = Some(
                        "Could not save the lock setting. Your previous setting is still active.",
                    );
                    return;
                }
                self.minutes = minutes;
                RESTRICTED.store(self.enabled(), Ordering::Release);
            }
            _ => return,
        }
        self.activity = now;
        self.error = None;
    }

    pub(super) fn blocked(&mut self, ctx: &Context) -> bool {
        let now = Activity::now();
        if self.enabled() && !self.locked {
            let timeout = Duration::from_secs(60 * u64::from(self.minutes));
            // Check the deadline before accepting the first input after idle.
            if self.activity.elapsed(now) >= timeout {
                self.lock();
            } else {
                if ctx.input(|i| {
                    i.focused
                        && (i.raw_scroll_delta != egui::Vec2::ZERO
                            || i.events.iter().any(|e| {
                                matches!(
                                    e,
                                    egui::Event::Key { pressed: true, .. }
                                        | egui::Event::PointerButton { pressed: true, .. }
                                        | egui::Event::PointerMoved(_)
                                        | egui::Event::MouseWheel { .. }
                                        | egui::Event::Touch { .. }
                                )
                            }))
                }) {
                    self.activity = now;
                }
                ctx.request_repaint_after(timeout.saturating_sub(self.activity.elapsed(now)));
            }
        }
        let was_locked = self.locked;
        if let Some((action, started, result)) = self.verification.poll() {
            self.apply(action, started, result, now);
            ctx.request_repaint();
        }
        if self.verification.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !was_locked {
            return false;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space((ui.available_height() * 0.4).max(0.0));
            ui.vertical_centered(|ui| {
                ui.heading("Waypoint is locked");
                ui.add_space(10.);
                if Button::primary("Unlock")
                    .busy(self.verification.busy())
                    .show(ui)
                    .clicked()
                    && self.locked
                {
                    self.verify(Action::Unlock);
                    ctx.request_repaint();
                }
                if let Some(error) = self.error {
                    ui.colored_label(WARNING, error);
                }
            });
        });
        true
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        let options: Vec<_> = CHOICES.iter().map(|&m| (m, interval(m))).collect();
        let picker_width = options
            .iter()
            .map(|(_, name)| widgets::select_width(ui, name))
            .fold(0.0_f32, f32::max);
        let verify = Button::new("Verify and save")
            .size(Size::Small)
            .busy(self.verification.busy());
        let lock = Button::new("Lock now").size(Size::Small);
        let gap = ui.spacing().item_spacing.x;
        let mut width = picker_width + gap + verify.width(ui);
        if self.enabled() {
            width += gap + lock.width(ui);
        }
        widgets::setting_controls(
            ui,
            width,
            |ui| {
                label(ui, text("App lock", 13., Weight::Medium, TEXT));
                let detail = "Locks at startup and after inactivity. Tunnels stay active.";
                ui.add(egui::Label::new(text(detail, 12., Weight::Regular, TEXT_3)).wrap())
                    .on_hover_text(if cfg!(windows) {
                        "The tray only offers Open and Quit. Requires Windows Hello."
                    } else {
                        "The tray only offers Open and Quit. Requires the Waypoint polkit policy and a desktop authentication agent."
                    });
            },
            |ui| {
                ui.add_enabled_ui(!self.verification.busy(), |ui| {
                    widgets::select(ui, "lock-minutes", &mut self.choice, &options);
                });
                if self.choice != self.minutes && verify.show(ui).clicked() {
                    self.verify(Action::Set(self.choice));
                    ui.ctx().request_repaint();
                }
                if self.enabled() && lock.show(ui).clicked() {
                    self.lock();
                    ui.ctx().request_repaint();
                }
            },
        );
        if let Some(error) = self.error {
            banner(ui, WARNING, error);
        }
    }
}

fn interval(minutes: u8) -> String {
    match minutes {
        0 => "Off".into(),
        1 => "1 minute".into(),
        _ => format!("{minutes} minutes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_lock_settings_fit_before_and_after_a_change() {
        let mut panel = Panel {
            file: None,
            minutes: 0,
            choice: 0,
            locked: false,
            activity: Activity::now(),
            verification: Job::default(),
            error: None,
        };
        let hint = "Locks at startup";
        widgets::check_setting_layout(|ui| panel.settings(ui), hint, &["Off"]);
        panel.choice = 15;
        widgets::check_setting_layout(
            |ui| panel.settings(ui),
            hint,
            &["15 minutes", "Verify and save"],
        );
        panel.minutes = 5;
        widgets::check_setting_layout(
            |ui| panel.settings(ui),
            hint,
            &["15 minutes", "Verify and save", "Lock now"],
        );
    }

    #[test]
    fn lock_policy_round_trip_and_malformed_input() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lock-minutes");
        assert_eq!(read(&file).unwrap(), 0);
        for minutes in CHOICES {
            save(&file, minutes).unwrap();
            assert_eq!(read(&file).unwrap(), minutes);
        }
        for bad in ["", "99", "x", "00000"] {
            fs::write(&file, bad).unwrap();
            assert!(read(&file).is_err());
        }
    }

    #[test]
    fn suspend_and_clock_changes_do_not_extend_idle_time() {
        let then = Activity::now();
        let mut now = then;
        for cycle in 1..=100 {
            now.wall += Duration::from_secs(300);
            assert_eq!(then.elapsed(now).as_secs(), 300 * cycle);
        }
        now.wall = then.wall - Duration::from_secs(1);
        assert_eq!(then.elapsed(now), Duration::MAX);
    }

    #[test]
    fn focused_wheel_counts_as_activity_after_input_normalization() {
        let mut panel = Panel {
            file: None,
            minutes: 1,
            choice: 1,
            activity: Activity::now(),
            locked: false,
            verification: Job::default(),
            error: None,
        };
        panel.activity.wall -= Duration::from_secs(45);
        let mut raw = egui::RawInput {
            events: vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0., -1.),
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut form = crate::app::input::FormInput::default();
        form.wheel(&mut raw);
        assert!(raw.events.is_empty());
        let _ = Context::default().run(raw, |ctx| {
            form.apply_wheel(ctx);
            assert!(!panel.blocked(ctx));
        });
        assert!(panel.activity.elapsed(Activity::now()) < Duration::from_secs(10));
    }

    #[test]
    fn only_fresh_explicit_unlock_can_open_panel() {
        let now = Activity::now();
        let mut panel = Panel {
            file: None,
            minutes: 1,
            choice: 1,
            activity: now,
            locked: true,
            verification: Job::default(),
            error: None,
        };
        panel.apply(Action::Unlock, now, Err("Denied"), now);
        assert!(panel.locked);
        panel.apply(Action::Set(0), now, Ok(()), now);
        assert!(panel.locked && panel.enabled());
        let mut later = now;
        later.monotonic += MAX_VERIFY;
        panel.apply(Action::Unlock, now, Ok(()), later);
        assert!(panel.locked);
        panel.apply(Action::Unlock, later, Ok(()), later);
        assert!(!panel.locked);
        panel.activity.wall -= Duration::from_secs(60);
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::PointerMoved(pos2(1., 2.))],
                ..Default::default()
            },
            |ctx| assert!(panel.blocked(ctx)),
        );
        assert!(panel.locked);
    }
}
