#![forbid(unsafe_code)]
mod session;
#[cfg(test)]
mod tests;

use eframe::egui;
use session::{Request, Session, State};
use std::{
    io::{self, BufRead, IsTerminal, Read, Write},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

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

impl Preview {
    fn begin_delivery(&mut self, now: Instant, health: bool) -> io::Result<()> {
        self.session.tick(now);
        if self.closed
            || (health
                && (self.session.state != State::Active
                    || self.session.remaining(now) <= WRITE_LIMIT.as_secs()))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.writing_since = Some(now);
        Ok(())
    }

    fn must_stop(&mut self, now: Instant) -> bool {
        self.session.tick(now);
        self.writing_since.is_some_and(|start| {
            now.saturating_duration_since(start) >= WRITE_LIMIT
                || self.session.state == State::Expired
        })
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
    shared
        .lock()
        .map_err(|_| io::ErrorKind::BrokenPipe)?
        .writing_since = None;
    result
}

fn serve(
    shared: &Mutex<Preview>,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let result = exchange(shared, &mut input, &mut output);
    if let Ok(mut p) = shared.lock() {
        p.session.revoke();
        p.closed = true;
    }
    result
}

fn exchange(
    shared: &Mutex<Preview>,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<()> {
    while let Some(request) = frame(input)? {
        let mut preview = shared.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
        let pairing = matches!(request, Request::Pair { .. });
        let reply = preview.session.handle(request, Instant::now());
        let mut response = serde_json::to_value(&reply)?;
        if pairing && reply.state == State::Pending {
            response["pairing"] = serde_json::Value::String(preview.code.clone());
        }
        let mut bytes = serde_json::to_vec(&response)?;
        bytes.push(b'\n');
        drop(preview);
        deliver(shared, output, &bytes, reply.health.is_some())?;
        if reply.state == State::Released {
            break;
        }
    }
    Ok(())
}

struct Window(Arc<Mutex<Preview>>);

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
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Waypoint diagnostic preview");
            ui.label("Synthetic data only. No network access.");
            ui.separator();
            if let Some(scope) = p.session.scope {
                let site = match scope.site {
                    session::Site::FixtureNorth => "North test site",
                    session::Site::FixtureSouth => "South test site",
                };
                let action = match scope.check {
                    session::Check::SiteHealth => "Read site health",
                    session::Check::ServiceHealth => "Read test service health",
                };
                ui.label(format!("Conversation {} · {site}", scope.conversation));
                ui.label(action);
            }
            match p.session.state {
                State::Pending => {
                    ui.label("Enter the pairing code shown by your local controller.");
                    ui.add(
                        egui::TextEdit::singleline(&mut p.entered)
                            .char_limit(8)
                            .password(true),
                    );
                    ui.horizontal(|ui| {
                        let matches = p.entered == p.code;
                        if ui
                            .add_enabled(matches, egui::Button::new("Allow once for 15 minutes"))
                            .clicked()
                        {
                            p.session.decide(true, Instant::now());
                            p.entered.clear();
                            p.code.clear();
                        }
                        if ui.button("Deny").clicked() {
                            p.session.decide(false, Instant::now());
                        }
                    });
                }
                State::Active if ui.button("Revoke now").clicked() => {
                    p.session.revoke();
                    if p.writing_since.is_some() {
                        std::process::exit(1);
                    }
                }
                _ => {}
            }
            ui.separator();
            ui.label(format!(
                "{:?} · {} seconds left",
                p.session.state,
                p.session.remaining(now)
            ));
            ui.label(format!(
                "{} reads · {} rejected",
                p.session.reads, p.session.rejected
            ));
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (at, event) in p.session.events.iter().rev() {
                    ui.label(format!(
                        "{event:?} · {}s ago",
                        now.saturating_duration_since(*at).as_secs()
                    ));
                }
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    if io::stdin().is_terminal() || io::stdout().is_terminal() {
        return Ok(());
    }
    let Ok(random) = getrandom::u32() else {
        return Ok(());
    };
    let shared = Arc::new(Mutex::new(Preview {
        session: Session::new(Instant::now()),
        code: format!("{random:08X}"),
        entered: String::new(),
        closed: false,
        writing_since: None,
    }));
    let worker = Arc::clone(&shared);
    let watchdog = Arc::clone(&shared);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let Ok(mut p) = watchdog.lock() else {
                std::process::exit(1)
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
            viewport: egui::ViewportBuilder::default().with_inner_size([460., 400.]),
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(Window(shared)))),
    )
}
