#![forbid(unsafe_code)]
#[path = "../consent/mod.rs"]
mod consent;
mod session;
mod tailscale;
#[cfg(test)]
mod tests;
mod unifi;

use eframe::egui;
use session::{Event, Refusal, Request, Session, State};
use std::{
    io::{self, BufRead, IsTerminal, Read, Write},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const LIMIT: u64 = 4096;
const WRITE_LIMIT: Duration = Duration::from_secs(2);

fn frame(input: &mut impl BufRead) -> io::Result<Option<Request>> {
    let mut data = Vec::new();
    if input.take(LIMIT + 1).read_until(b'\n', &mut data)? == 0 {
        return Ok(None);
    }
    if data.len() as u64 > LIMIT || data.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

struct Preview {
    session: Session,
    code: String,
    entered: String,
    closed: bool,
    writing_since: Option<Instant>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.clear_pairing();
    }
}

impl Preview {
    fn clear_pairing(&mut self) {
        self.code.zeroize();
        self.entered.zeroize();
    }

    fn finish(&mut self, now: Instant, malformed: bool) {
        self.session.tick(now);
        if malformed {
            self.session.refuse(now, Refusal::Malformed);
        }
        self.session.disconnect(now);
        self.closed = true;
        self.clear_pairing();
    }

    fn settle(&mut self, now: Instant) {
        self.session.tick(now);
        if !matches!(self.session.state, State::New | State::Pending) {
            self.clear_pairing();
        }
    }

    fn paired(&self) -> bool {
        !self.code.is_empty() && self.entered.eq_ignore_ascii_case(&self.code)
    }

    fn decide(&mut self, allow: bool, now: Instant) {
        if !allow || self.paired() {
            self.session.decide(allow, now);
        }
        self.settle(now);
    }

    fn begin_delivery(&mut self, now: Instant, health: bool) -> io::Result<()> {
        self.settle(now);
        if self.closed
            || (health
                && (self.session.state != State::Active
                    || self.session.remaining(now) <= WRITE_LIMIT.as_secs()))
        {
            if health {
                self.session.undelivered(now);
            }
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.writing_since = Some(now);
        Ok(())
    }

    fn must_stop(&mut self, now: Instant) -> bool {
        let active = self.session.state == State::Active;
        self.settle(now);
        let stop = self.writing_since.is_some_and(|start| {
            now.saturating_duration_since(start) >= WRITE_LIMIT
                || (active && self.session.state == State::Expired)
        });
        if stop {
            self.clear_pairing();
        }
        stop
    }
}

fn deliver(
    shared: &Mutex<Preview>,
    output: &mut impl Write,
    bytes: &[u8],
    health: bool,
) -> io::Result<()> {
    {
        let mut p = shared.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
        p.begin_delivery(Instant::now(), health)?;
    }
    let result = output.write_all(bytes).and_then(|()| output.flush());
    let mut p = shared.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
    p.writing_since = None;
    if health && result.is_err() {
        p.session.undelivered(Instant::now());
    }
    result
}

fn serve(
    shared: &Mutex<Preview>,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let result = exchange(shared, &mut input, &mut output);
    if let Ok(mut p) = shared.lock() {
        let malformed = result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData);
        p.finish(Instant::now(), malformed);
    }
    result
}

#[derive(serde::Serialize)]
struct PairingReply<'a> {
    #[serde(flatten)]
    reply: &'a session::Reply,
    pairing: &'a str,
}

fn exchange(
    shared: &Mutex<Preview>,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<()> {
    while let Some(request) = frame(input)? {
        let mut preview = shared.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
        let pairing = matches!(request, Request::Pair { .. });
        let releasing = matches!(request, Request::Release {});
        let reply = preview.session.handle(request, Instant::now());
        let mut bytes = Zeroizing::new(Vec::with_capacity(256));
        if pairing && reply.state == State::Pending {
            serde_json::to_writer(
                &mut *bytes,
                &PairingReply {
                    reply: &reply,
                    pairing: &preview.code,
                },
            )?;
        } else {
            serde_json::to_writer(&mut *bytes, &reply)?;
        }
        bytes.push(b'\n');
        drop(preview);
        deliver(shared, output, &bytes, reply.health.is_some())?;
        if releasing {
            break;
        }
    }
    Ok(())
}

fn describe(event: Event) -> &'static str {
    match event {
        Event::Requested => "Access requested",
        Event::Allowed => "Access granted",
        Event::Read => "Health checked",
        Event::Undelivered => "Result not delivered",
        Event::Denied => "Request denied",
        Event::Expired => "Time expired",
        Event::Revoked => "Access revoked",
        Event::Disconnected => "Caller disconnected",
        Event::Released => "Session closed",
        Event::Refused(Refusal::Caller) => "Check denied: other conversation",
        Event::Refused(Refusal::Tenant) => "Check denied: other site",
        Event::Refused(Refusal::Check) => "Check denied: other check",
        Event::Refused(Refusal::Inactive) => "Check denied: no active access",
        Event::Refused(Refusal::Pairing) => "Pairing request denied",
        Event::Refused(Refusal::Malformed) => "Invalid message denied",
    }
}

struct Window(Arc<Mutex<Preview>>);

impl Drop for Window {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .finish(Instant::now(), false);
    }
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let Ok(mut p) = self.0.lock() else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        if p.closed {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let now = Instant::now();
        if p.must_stop(now) {
            std::process::exit(1);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        use consent::*;
        let title = match p.session.state {
            State::New => "Waiting for a request",
            State::Pending => "2. Review access",
            State::Active => "Access active",
            State::Denied => "Request denied",
            State::Expired => "Session expired",
            State::Revoked | State::Released => "Access ended",
        };
        page(ctx, false, title, p.session.remaining(now), |ui| {
            if let Some(scope) = p.session.scope {
                let site = match scope.site {
                    session::Site::FixtureNorth => "North test site",
                    session::Site::FixtureSouth => "South test site",
                };
                let action = match scope.check {
                    session::Check::SiteHealth => "UniFi site health",
                    session::Check::GatewayHealth => "UniFi gateway health",
                    session::Check::DeviceHealth => "UniFi device health",
                    session::Check::ServiceHealth => "Test service health",
                    session::Check::ConnectionHealth => "Tailscale connection",
                    session::Check::RouteStatus => "Tailscale route",
                };
                details(
                    ui,
                    &format!("{site}  ·  {action}"),
                    &format!("Conversation {}", scope.conversation),
                );
            }
            if p.session.state == State::Pending {
                ui.label(bold("Pairing code", 14.));
                ui.label(muted(
                    "Match the conversation, then enter the code from step 1.",
                ));
                ui.add_space(3.);
                let width = ui.available_width();
                ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1_f32, MUTED);
                let input = ui.add(
                    egui::TextEdit::singleline(&mut p.entered)
                        .char_limit(8)
                        .password(true)
                        .hint_text("8 characters")
                        .font(egui::FontId::monospace(16.))
                        .margin(egui::Margin::symmetric(12, 10))
                        .desired_width(width - 24.),
                );
                input.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Pairing code")
                });
                let valid = p.paired();
                if p.entered.len() == 8 && !valid {
                    ui.label(
                        muted("Code doesn’t match. Check the other window.")
                            .color(egui::Color32::LIGHT_RED),
                    );
                } else {
                    ui.label(muted("Test data only. You can revoke access at any time."));
                }
                ui.add_space(13.);
                ui.horizontal(|ui| {
                    if button(ui, "Deny", 106., false).clicked() {
                        p.decide(false, Instant::now());
                    }
                    if ui
                        .add_enabled_ui(valid, |ui| {
                            button(ui, "Allow for 15 minutes", width - 114., true)
                        })
                        .inner
                        .clicked()
                    {
                        p.decide(true, Instant::now());
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(bold("Activity", 15.));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(muted(format!(
                            "{} {}   /   {} denied",
                            p.session.reads,
                            if p.session.reads == 1 {
                                "read"
                            } else {
                                "reads"
                            },
                            p.session.rejected
                        )));
                    });
                });
                egui::ScrollArea::vertical()
                    .max_height(100.)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (at, event) in p.session.events.iter().rev() {
                            ui.horizontal(|ui| {
                                ui.label(muted(describe(*event)));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(muted(format!(
                                            "{}s ago",
                                            now.saturating_duration_since(*at).as_secs()
                                        )));
                                    },
                                );
                            });
                        }
                        if p.session.dropped > 0 {
                            ui.label(muted(format!(
                                "Older checks not shown: {}",
                                p.session.dropped
                            )));
                        }
                    });
                ui.add_space(8.);
                if p.session.state == State::Active {
                    if button(ui, "Revoke access", ui.available_width(), false).clicked() {
                        p.session.revoke();
                        if p.writing_since.is_some() {
                            std::process::exit(1);
                        }
                    }
                } else if button(ui, "Close", ui.available_width(), false).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        });
    }
}

fn main() -> eframe::Result<()> {
    if io::stdin().is_terminal() || io::stdout().is_terminal() {
        return Ok(());
    }
    let Ok(mut random) = getrandom::u32() else {
        return Ok(());
    };
    let shared = Arc::new(Mutex::new(Preview {
        session: Session::new(Instant::now()),
        code: format!("{random:08X}"),
        entered: String::new(),
        closed: false,
        writing_since: None,
    }));
    random.zeroize();
    let worker = Arc::clone(&shared);
    let watchdog = Arc::clone(&shared);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let mut p = match watchdog.lock() {
                Ok(p) => p,
                Err(err) => {
                    err.into_inner().clear_pairing();
                    std::process::exit(1)
                }
            };
            if p.closed {
                break;
            }
            if p.must_stop(Instant::now()) {
                std::process::exit(1);
            }
        }
    });
    std::thread::spawn(move || {
        let _ = serve(&worker, io::stdin().lock(), io::stdout().lock());
    });
    eframe::run_native(
        "Waypoint diagnostic preview",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([460., 385.])
                .with_min_inner_size([460., 385.]),
            ..Default::default()
        },
        Box::new(move |cc| {
            consent::setup(&cc.egui_ctx);
            Ok(Box::new(Window(shared)))
        }),
    )
}
