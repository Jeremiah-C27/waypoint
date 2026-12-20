// The verified helper accepts secrets only on its private stdin pipe.
use super::{Issue, Reading, parse};
use std::{
    collections::VecDeque,
    io::{BufRead, Read},
    sync::Mutex,
    time::{Duration, Instant},
};
#[cfg(windows)]
use zeroize::Zeroizing;

fn frame(reader: &mut impl BufRead) -> Result<Reading, Issue> {
    let mut data = Vec::new();
    reader
        .take((super::MAX_REPORT + 2) as u64)
        .read_until(0, &mut data)
        .map_err(|_| Issue::Transport)?;
    if data.is_empty() {
        return Err(Issue::SessionEnded);
    }
    if data.pop() != Some(0) {
        return Err(Issue::Statistics);
    }
    std::str::from_utf8(&data)
        .ok()
        .and_then(parse)
        .ok_or(Issue::Statistics)
}

fn after_reading<T>(
    pending: &mut Option<T>,
    sample: Result<Reading, Issue>,
    store: impl FnOnce(T) -> Result<(), Issue>,
) -> Result<Reading, Issue> {
    let reading = sample?;
    if let Some(value) = pending.take() {
        store(value)?;
    }
    Ok(reading)
}

#[cfg(windows)]
pub enum Login {
    Password(Zeroizing<String>, bool),
    Saved,
    Reconnect(super::Fingerprint),
    Forget,
}

#[cfg(windows)]
fn entry(pin: super::Fingerprint) -> Result<keyring::Entry, Issue> {
    keyring::Entry::new("com.astra.waypoint.markvii.v1", &pin.label()).map_err(|_| Issue::Store)
}

const BACKLOG: usize = 301;
const HISTORY: Duration = Duration::from_secs(300);
type Event = (Instant, Result<Reading, Issue>);

// A minimized window can stop draining events. Retain recent samples in order
// and reserve an extra slot for the worker's final status.
#[derive(Default)]
struct Events(Mutex<VecDeque<Event>>);

impl Events {
    fn push(&self, at: Instant, event: Result<Reading, Issue>) {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if queue.back().is_some_and(|(_, r)| r.is_err()) {
            return;
        }
        if event.is_ok() && queue.len() >= BACKLOG {
            queue.pop_front();
        }
        queue.push_back((at, event));
    }

    fn poll(&self, now: Instant) -> Option<Event> {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        while let Some((at, event)) = queue.pop_front() {
            if event.is_err() || now.saturating_duration_since(at) <= HISTORY {
                return Some((at, event));
            }
        }
        None
    }
}

#[cfg(windows)]
pub struct Session {
    stop: std::sync::mpsc::Sender<()>,
    events: std::sync::Arc<Events>,
}

#[cfg(windows)]
impl Session {
    pub fn start(ctx: eframe::egui::Context, login: Login) -> Self {
        use std::sync::mpsc;
        let (stop, cancel) = mpsc::channel();
        let events = std::sync::Arc::new(Events::default());
        let tx = events.clone();
        std::thread::spawn(move || {
            let issue = run(&cancel, &tx, &ctx, login)
                .err()
                .unwrap_or(Issue::SessionEnded);
            tx.push(Instant::now(), Err(issue));
            ctx.request_repaint();
        });
        Self { stop, events }
    }

    pub fn poll(&self) -> Option<(Instant, Result<Reading, Issue>)> {
        self.events.poll(Instant::now())
    }
}

#[cfg(windows)]
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

#[cfg(windows)]
fn run(
    cancel: &std::sync::mpsc::Receiver<()>,
    tx: &Events,
    ctx: &eframe::egui::Context,
    login: Login,
) -> Result<(), Issue> {
    use std::{
        io::{BufReader, Write},
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        sync::mpsc,
    };
    let before = super::direct()?;
    let exe = std::env::current_exe()
        .map_err(|_| Issue::Helper)?
        .with_file_name("waypoint-health.exe");
    let _held = crate::network::teleport::direct::hold_helper(
        &exe,
        option_env!("WAYPOINT_HEALTH_SHA256").ok_or(Issue::Helper)?,
    )
    .map_err(|_| Issue::Helper)?;
    if !matches!(cancel.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Ok(());
    }
    let mut child = Command::new(exe)
        .creation_flags(0x08000000)
        .arg(before.1.to_string())
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Issue::Helper)?;
    let result = (|| {
        let mut output = BufReader::new(child.stdout.take().ok_or(Issue::Client)?);
        let mut header = Vec::new();
        output
            .by_ref()
            .take(80)
            .read_until(0, &mut header)
            .map_err(|_| Issue::Transport)?;
        if header == b"untrusted\0" {
            return Err(Issue::UnknownHost);
        }
        let pin = std::str::from_utf8(&header)
            .ok()
            .and_then(|s| s.strip_prefix("host "))
            .and_then(|s| s.strip_suffix('\0'))
            .and_then(super::Fingerprint::parse)
            .ok_or(Issue::Transport)?;
        if super::direct()? != before {
            return Err(Issue::Usb);
        }
        let (password, save) = match login {
            Login::Password(p, save) => (p, save),
            Login::Reconnect(expected) if pin != expected => return Err(Issue::ChangedHost),
            Login::Saved | Login::Reconnect(_) => (
                Zeroizing::new(entry(pin)?.get_password().map_err(|err| match err {
                    keyring::Error::NoEntry => Issue::NoSaved,
                    _ => Issue::Store,
                })?),
                false,
            ),
            Login::Forget => match entry(pin)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => return Err(Issue::Removed),
                _ => return Err(Issue::Store),
            },
        };
        if password.is_empty() || password.len() > 1024 || password.contains('\0') {
            return Err(Issue::Authentication);
        }
        if !matches!(cancel.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            return Ok(());
        }
        child
            .stdin
            .take()
            .ok_or(Issue::Helper)?
            .write_all(password.as_bytes())
            .map_err(|_| Issue::Transport)?;
        let mut pending = save.then_some(password);
        let (send, recv) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            loop {
                let sample = frame(&mut output);
                let done = sample.is_err();
                if send.send((Instant::now(), sample)).is_err() || done {
                    break;
                }
            }
        });
        let mut deadline = Instant::now() + Duration::from_secs(15);
        let mut recheck = Instant::now() + Duration::from_secs(3);
        loop {
            if !matches!(cancel.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(Issue::SessionEnded);
            }
            let sample = match recv.recv_timeout(Duration::from_millis(250)) {
                Ok(sample) => Some(sample),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Issue::SessionEnded),
                Err(_) => None,
            };
            if Instant::now() >= recheck || pending.is_some() && sample.is_some() {
                if super::direct()? != before {
                    return Err(Issue::Usb);
                }
                recheck = Instant::now() + Duration::from_secs(3);
            }
            if let Some((at, sample)) = sample {
                deadline = Instant::now() + Duration::from_secs(15);
                let mut sample = after_reading(&mut pending, sample, |secret| {
                    if !matches!(cancel.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                        return Err(Issue::SessionEnded);
                    }
                    entry(pin)?.set_password(&secret).map_err(|_| Issue::Store)
                })?;
                sample.identity = Some(pin);
                tx.push(at, Ok(sample));
                ctx.request_repaint();
            }
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newest_samples_and_terminal_failure_survive_full_queue() {
        let queue = Events::default();
        let start = Instant::now();
        for i in 0..BACKLOG + 20 {
            queue.push(
                start + Duration::from_millis(i as u64),
                Ok(parse("uptime 9").unwrap()),
            );
        }
        let end = start + Duration::from_secs(1);
        queue.push(end, Err(Issue::Usb));
        for i in 20..BACKLOG + 20 {
            let (at, reading) = queue.poll(end).unwrap();
            assert_eq!(at, start + Duration::from_millis(i as u64));
            assert_eq!(reading.unwrap().uptime, 9);
        }
        assert_eq!(queue.poll(end), Some((end, Err(Issue::Usb))));
        assert!(queue.poll(end).is_none());
    }

    #[test]
    fn stale_backlog_never_revives_a_disconnected_session() {
        let queue = Events::default();
        let start = Instant::now();
        queue.push(start, Ok(parse("uptime 9").unwrap()));
        queue.push(start, Err(Issue::SessionEnded));
        let now = start + HISTORY + Duration::from_secs(1);
        assert_eq!(queue.poll(now), Some((start, Err(Issue::SessionEnded))));
        assert!(queue.poll(now).is_none());
    }

    #[test]
    fn save_once_only_after_valid_health_data() {
        let mut pending = Some(42);
        let invalid = frame(&mut &b"bad\0"[..]);
        assert_eq!(
            after_reading(&mut pending, invalid, |_| panic!()),
            Err(Issue::Statistics)
        );
        let mut saved = Vec::new();
        for _ in 0..2 {
            let reading = frame(&mut &b"uptime 94\n\0"[..]);
            after_reading(&mut pending, reading, |value| {
                saved.push(value);
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(saved, [42]);
    }

    #[test]
    fn reads_only_complete_health_frames() {
        let mut input = &b"uptime 91\nwlan1 5180 -57 150 130\n\0uptime 94\n\0"[..];
        assert_eq!(frame(&mut input).unwrap().links[0].dbm, -57);
        assert_eq!(frame(&mut input).unwrap().uptime, 94);
        assert_eq!(frame(&mut input), Err(Issue::SessionEnded));
        assert_eq!(frame(&mut &b"uptime 95"[..]), Err(Issue::Statistics));
        assert_eq!(
            frame(&mut &[b'x'; super::super::MAX_REPORT + 2][..]),
            Err(Issue::Statistics)
        );
    }
}
