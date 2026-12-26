//! Encrypt the local JSON profiles and inventory with a per-user OS keyring key.
//! A durable pending marker makes migration resumable after a crash. Once marked,
//! all writers require the verified key, including other running Waypoint copies.
use super::config_dir;
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use zeroize::Zeroizing;

type Bytes = Zeroizing<Vec<u8>>;
const MARKER: &str = ".inventory-encryption-v1";
const HEADER: &[u8] = b"WPMETA01";
const MAX: usize = 24 * 1024 * 1024;
const OVERHEAD: usize = 8 + 12 + 16;
const LOCKED: &str = "Cannot unlock protected profiles. Unlock your system keyring and retry.";
const UNLOCKING: &str = "Unlocking protected profiles. Try again shortly.";
const INVALID: &str =
    "Cannot verify local inventory. Check the file and its original keyring before retrying.";
const BUSY: &str = "Another update is in progress. Try saving again.";

static KEY: OnceLock<Bytes> = OnceLock::new();
static STATUS: Mutex<State> = Mutex::new(State::Off);
#[derive(Debug)]
enum State {
    Off,
    Busy,
    Enabled,
    Error(String),
}

fn managed(file: &str) -> bool {
    matches!(
        file,
        "ipmi-servers.json"
            | "destinations.json"
            | "tailnets.json"
            | "wifiman-app.json"
            | "history-v1.json"
            | "pineapple.json"
            | "pineapple-alerts.json"
            | "wifi-reviews.json"
    ) || file
        .strip_suffix(".json")
        .and_then(|s| {
            s.strip_prefix("unifi-inventory-")
                .or_else(|| s.strip_prefix("unifi-"))
        })
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn seal(key: &[u8], file: &str, raw: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| LOCKED)?;
    let mut nonce = [0_u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| "Cannot obtain secure randomness.")?;
    let ciphertext = cipher
        .encrypt(
            &nonce.into(),
            Payload {
                msg: raw,
                aad: file.as_bytes(),
            },
        )
        .map_err(|_| INVALID)?;
    Ok([HEADER, &nonce, &ciphertext].concat())
}

fn open(key: &[u8], file: &str, data: &[u8]) -> Result<Bytes, String> {
    let body = data.strip_prefix(HEADER).ok_or(INVALID)?;
    let (nonce, ciphertext) = body.split_at_checked(12).ok_or(INVALID)?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| LOCKED)?;
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| INVALID)?;
    cipher
        .decrypt(
            &nonce.into(),
            Payload {
                msg: ciphertext,
                aad: file.as_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| INVALID.into())
}

fn read(path: &Path, max: usize) -> Result<Option<Bytes>, String> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
        Ok(m) => m,
    };
    if !meta.is_file() || meta.len() > max as u64 {
        return Err(INVALID.into());
    }
    let mut buf = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut buf))
        .map_err(|e| e.to_string())?;
    if buf.len() > max {
        return Err(INVALID.into());
    }
    Ok(Some(buf))
}

pub(super) fn write(dir: &Path, file: &str, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist(dir.join(file)).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(unix)]
pub(super) struct InventoryLock(File);

#[cfg(unix)]
impl Drop for InventoryLock {
    fn drop(&mut self) {
        // A child between fork and exec may still hold a duplicate descriptor.
        let _ = self.0.unlock();
    }
}

#[cfg(not(unix))]
pub(super) type InventoryLock = File;

pub(super) fn lock(dir: &Path, name: &str) -> Result<InventoryLock, String> {
    wait_for_lock(dir, name)?.ok_or_else(|| BUSY.into())
}

fn wait_for_lock(dir: &Path, name: &str) -> Result<Option<InventoryLock>, String> {
    super::create_private_dir(dir).map_err(|e| e.to_string())?;
    let mut options = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let lock = options
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(name))
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) => {
                if std::time::Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(fs::TryLockError::Error(e)) => return Err(e.to_string()),
        }
    }
    #[cfg(unix)]
    let lock = InventoryLock(lock);
    Ok(Some(lock))
}

fn pending(marker: &[u8], key: &[u8]) -> Result<bool, String> {
    match open(key, MARKER, marker)?.as_slice() {
        b"pending" => Ok(true),
        b"complete" | b"complete-v2" => Ok(false),
        _ => Err(INVALID.into()),
    }
}

fn bookmark_dir() -> Result<std::path::PathBuf, String> {
    directories::BaseDirs::new()
        .map(|d| d.config_dir().join("Waypoint"))
        .ok_or_else(|| INVALID.into())
}

fn is_bookmark(file: &str) -> bool {
    file.strip_prefix("unifi-links-")
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn migrate(dir: &Path, key: &[u8]) -> Result<(), String> {
    migrate_with_links(dir, &bookmark_dir()?, key)
}
fn migrate_with_links(dir: &Path, links: &Path, key: &[u8]) -> Result<(), String> {
    let _guard = lock(dir, ".inventory.lock")?;
    let profiles_complete = match read(&dir.join(MARKER), 64)? {
        None => {
            write(dir, MARKER, &seal(key, MARKER, b"pending")?)?;
            false
        }
        Some(marker) => match open(key, MARKER, &marker)?.as_slice() {
            b"complete-v2" => return Ok(()),
            // 0.3.0 already protected profiles. Only migrate the separate bookmarks.
            b"complete" => true,
            b"pending" => false,
            _ => return Err(INVALID.into()),
        },
    };
    for (dir, bookmarks) in [(dir, false), (links, true)] {
        if profiles_complete && !bookmarks {
            continue;
        }
        if bookmarks {
            match fs::symlink_metadata(dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(m) if m.is_dir() => {}
                _ => return Err(INVALID.into()),
            }
        }
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let name = entry.map_err(|e| e.to_string())?.file_name();
            let Some(file) = name.to_str().filter(|s| {
                if bookmarks {
                    is_bookmark(s)
                } else {
                    managed(s)
                }
            }) else {
                continue;
            };
            let bytes = read(&dir.join(file), MAX + OVERHEAD)?.ok_or(INVALID)?;
            if bytes.starts_with(HEADER) {
                open(key, file, &bytes)?;
            } else {
                if bytes.len() > MAX {
                    return Err(INVALID.into());
                }
                write(dir, file, &seal(key, file, &bytes)?)?;
            }
        }
    }
    write(dir, MARKER, &seal(key, MARKER, b"complete-v2")?)
}

fn keyring_key(create: bool) -> Result<Bytes, String> {
    let entry =
        keyring::Entry::new("com.astra.waypoint.metadata.v1", "local").map_err(|_| LOCKED)?;
    match entry.get_secret() {
        Ok(value) => {
            let key = Zeroizing::new(value);
            if key.len() != 32 {
                return Err(LOCKED.into());
            }
            Ok(key)
        }
        Err(keyring::Error::NoEntry) if create => {
            let mut key = Zeroizing::new(vec![0u8; 32]);
            getrandom::fill(&mut key).map_err(|_| LOCKED)?;
            entry.set_secret(&key).map_err(|_| LOCKED)?;
            let check = Zeroizing::new(entry.get_secret().map_err(|_| LOCKED)?);
            if check != key {
                return Err(LOCKED.into());
            }
            Ok(key)
        }
        _ => Err(LOCKED.into()),
    }
}

fn set_result(result: Result<(), String>) {
    *STATUS.lock().unwrap() = match result {
        Ok(()) => State::Enabled,
        Err(e) => State::Error(e),
    };
}

// Runs on the shared profile loader. UI readers never wait on the OS keyring.
pub fn load_profiles<T>(load: impl Fn() -> T) -> Result<T, String> {
    let Some(dir) = config_dir() else {
        return Ok(load());
    };
    *STATUS.lock().unwrap() = State::Busy;
    let path = dir.join(MARKER);
    let marker = match read(&path, 64)? {
        Some(marker) => marker,
        None => {
            let profiles = load();
            // If another window enabled encryption during these reads, discard
            // the mixed results and repeat after the shared unlock.
            let Some(marker) = read(&path, 64)? else {
                *STATUS.lock().unwrap() = State::Off;
                return Ok(profiles);
            };
            marker
        }
    };
    unlock_profiles(&dir, &marker)?;
    Ok(load())
}

fn unlock_profiles(dir: &Path, marker: &[u8]) -> Result<(), String> {
    let result = unlock(marker, keyring_key(false), &KEY, |key| migrate(dir, key));
    match result {
        Ok(state) => {
            *STATUS.lock().unwrap() = state;
            Ok(())
        }
        Err(error) => {
            set_result(Err(error.clone()));
            Err(error)
        }
    }
}

fn unlock(
    marker: &[u8],
    fetched: Result<Bytes, String>,
    cache: &OnceLock<Bytes>,
    migrate: impl FnOnce(&[u8]) -> Result<(), String>,
) -> Result<State, String> {
    let key = fetched?;
    let state = match open(&key, MARKER, marker)?.as_slice() {
        b"complete-v2" => State::Enabled,
        b"pending" => {
            migrate(&key)?;
            State::Enabled
        }
        // The older marker already commits all profiles to encrypted storage.
        // A failed bookmark upgrade must remain retryable independently.
        b"complete" => match migrate(&key) {
            Ok(()) => State::Enabled,
            Err(e) => State::Error(format!("Could not upgrade UniFi bookmarks. {e}")),
        },
        _ => return Err(INVALID.into()),
    };
    let _ = cache.set(key);
    Ok(state)
}

fn enable() -> Result<(), String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    let _guard = lock(&dir, ".inventory-enable.lock")?;
    let key = keyring_key(read(&dir.join(MARKER), 64)?.is_none())?;
    let result = migrate(&dir, &key);
    if result.is_err() {
        let Some(marker) = read(&dir.join(MARKER), 64)? else {
            return result;
        };
        pending(&marker, &key)?;
    }
    let _ = KEY.set(key);
    result
}

pub fn inventory_protected() -> bool {
    matches!(*STATUS.lock().unwrap(), State::Enabled)
}
pub fn settings(ui: &mut eframe::egui::Ui) {
    let mut status = STATUS.lock().unwrap();
    if inventory_row(ui, &status) {
        *status = State::Busy;
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            set_result(enable());
            ctx.request_repaint();
        });
    }
}

fn inventory_row(ui: &mut eframe::egui::Ui, status: &State) -> bool {
    use crate::{
        theme::{SUCCESS, TEXT, TEXT_3, WARNING, Weight},
        widgets::{Button, Size, label, setting_controls, text},
    };
    let action = match status {
        State::Off => Some("Encrypt with OS keyring"),
        State::Error(_) => Some("Retry encryption"),
        State::Busy | State::Enabled => None,
    };
    let encrypt = action.map(|label| Button::new(label).size(Size::Small));
    let width = encrypt.as_ref().map_or(0., |button| button.width(ui));
    let mut clicked = false;
    setting_controls(
        ui,
        width,
        |ui| {
            label(ui, text("Local inventory", 13., Weight::Medium, TEXT))
                .on_hover_text(
                    "IPMI profiles, destinations, Tailscale profiles, monitoring history, Wi-Fi client assessments, UniFi bookmarks and inventory",
                );
            match status {
                State::Off => {
                    let detail = "One-way migration. Losing your keyring means losing access.";
                    ui.add(eframe::egui::Label::new(text(detail, 12., Weight::Regular, TEXT_3)).wrap())
                        .on_hover_text("Older builds cannot read these files. Losing your keyring means losing access to encrypted data.");
                }
                State::Busy => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Preparing local inventory…");
                    });
                }
                State::Enabled => {
                    label(
                        ui,
                        text("Encrypted with AES-256-GCM", 12., Weight::Regular, SUCCESS),
                    );
                }
                State::Error(e) => {
                    ui.colored_label(WARNING, format!("Protection incomplete. {e}"));
                }
            }
        },
        |ui| clicked = encrypt.is_some_and(|button| button.show(ui).clicked()),
    );
    clicked
}

fn protection(dir: &Path) -> Result<Option<(&'static [u8], bool)>, String> {
    protection_with(dir, &KEY, &STATUS, |marker| {
        let dir = dir.to_owned();
        std::thread::Builder::new()
            .name("waypoint-unlock".into())
            .spawn(move || {
                let _ = unlock_profiles(&dir, &marker);
            })
            .map(|_| ())
    })
}

fn protection_with<'a>(
    dir: &Path,
    cache: &'a OnceLock<Bytes>,
    status: &Mutex<State>,
    start: impl FnOnce(Bytes) -> std::io::Result<()>,
) -> Result<Option<(&'a [u8], bool)>, String> {
    match read(&dir.join(MARKER), 64)? {
        None if cache.get().is_some() => Err(INVALID.into()),
        None => Ok(None),
        Some(marker) => {
            if let Some(key) = cache.get() {
                return Ok(Some((key.as_slice(), pending(&marker, key)?)));
            }
            // A different window can enable protection after startup. Never
            // wait for its key while holding the inventory lock or drawing UI.
            let mut state = status.lock().unwrap();
            if matches!(*state, State::Off) {
                *state = State::Busy;
                if let Err(e) = start(marker) {
                    *state = State::Error(e.to_string());
                }
            }
            if matches!(*state, State::Busy) {
                Err(UNLOCKING.into())
            } else {
                Err("Cannot unlock protected profiles. Retry encryption in Settings.".into())
            }
        }
    }
}

fn decode(file: &str, bytes: Bytes, mode: Option<(&[u8], bool)>) -> Result<Bytes, String> {
    match mode {
        Some((key, _)) if bytes.starts_with(HEADER) => open(key, file, &bytes),
        Some((_, false)) => Err(INVALID.into()),
        _ if bytes.starts_with(HEADER) || bytes.len() > MAX => Err(INVALID.into()),
        _ => Ok(bytes),
    }
}

pub fn load_json<T: serde::de::DeserializeOwned + Default>(file: &str) -> Result<T, String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    let mode = protection(&dir)?;
    let Some(bytes) = read(&dir.join(file), MAX + OVERHEAD)? else {
        return Ok(T::default());
    };
    let raw = decode(file, bytes, mode)?;
    serde_json::from_slice(&raw)
        .map_err(|_| format!("Cannot read {file}. Check its format before saving changes."))
}

pub fn save_json<T: serde::Serialize + ?Sized>(file: &str, data: &T) -> Result<(), String> {
    save_checked(file, data, None)
}

// The generation token covers the stored bytes, including encryption migrations.
pub type Revision = Option<[u8; 32]>;
fn revision(data: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(data).into()
}
pub fn load_versioned<T: serde::de::DeserializeOwned + Default>(
    file: &str,
) -> Result<(T, Revision), String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    let mode = protection(&dir)?;
    let Some(bytes) = read(&dir.join(file), MAX + OVERHEAD)? else {
        return Ok((T::default(), None));
    };
    let rev = revision(&bytes);
    let raw = decode(file, bytes, mode)?;
    let data = serde_json::from_slice(&raw)
        .map_err(|_| format!("Cannot read {file}. Check its format before saving changes."))?;
    Ok((data, Some(rev)))
}
fn ensure_current(path: &Path, expected: Revision) -> Result<(), String> {
    ensure_revision(path, expected, None)
}
fn ensure_revision(
    path: &Path,
    expected: Revision,
    history_key: Option<&[u8]>,
) -> Result<(), String> {
    let current = read(path, MAX + OVERHEAD)?;
    if current.as_ref().map(|bytes| revision(bytes)) == expected {
        return Ok(());
    }
    // Enabling encryption rewrites a live history file. Accept that migration
    // only if the authenticated plaintext matches the exact previous file.
    if let (Some(key), Some(bytes), Some(previous)) = (history_key, current, expected)
        && bytes.starts_with(HEADER)
        && revision(&open(key, HISTORY, &bytes)?) == previous
    {
        return Ok(());
    }
    Err("Workspace changed on disk. Export your draft before reloading.".into())
}
pub fn save_versioned<T: serde::Serialize + ?Sized>(
    file: &str,
    data: &T,
    expected: Revision,
) -> Result<Revision, String> {
    let mut next = expected;
    save_checked(file, data, Some(&mut next))?;
    Ok(next)
}
fn save_checked<T: serde::Serialize + ?Sized>(
    file: &str,
    data: &T,
    token: Option<&mut Revision>,
) -> Result<(), String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    let raw = Zeroizing::new(serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?);
    let _guard = lock(&dir, ".inventory.lock")?;
    save_locked(&dir, file, &raw, token)
}

fn save_locked(
    dir: &Path,
    file: &str,
    raw: &[u8],
    mut token: Option<&mut Revision>,
) -> Result<(), String> {
    if raw.len() > MAX {
        return Err(INVALID.into());
    }
    let mode = protection(dir)?;
    if let Some(expected) = token.as_ref() {
        let history_key = mode.filter(|_| file == HISTORY).map(|(key, _)| key);
        ensure_revision(&dir.join(file), **expected, history_key)?;
    }
    let mut persist = |bytes: &[u8]| {
        write(dir, file, bytes)?;
        if let Some(next) = token.as_mut() {
            **next = Some(revision(bytes));
        }
        Ok(())
    };
    if let Some((key, _)) = mode {
        return persist(&seal(key, file, raw)?);
    }
    // A missing marker must never turn an encrypted file into a plaintext save.
    let path = dir.join(file);
    match fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() => return Err(INVALID.into()),
        Ok(meta) if meta.len() >= HEADER.len() as u64 => {
            let mut prefix = [0; 8];
            File::open(path)
                .and_then(|mut f| f.read_exact(&mut prefix))
                .map_err(|e| e.to_string())?;
            if prefix == HEADER {
                return Err(INVALID.into());
            }
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        _ => {}
    }
    persist(raw)
}

pub fn remove_inventory(file: &str) -> Result<(), String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    let _guard = lock(&dir, ".inventory.lock")?;
    protection(&dir)?;
    remove_locked(&dir, file)
}

fn remove_locked(dir: &Path, file: &str) -> Result<(), String> {
    match fs::remove_file(dir.join(file)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

// A content revision alone cannot distinguish a never-created file from a
// deleted one, or two opt-ins with identical data. Only a random deletion
// marker survives an opt-out. It contains no measurements or identifiers.
const HISTORY: &str = "history-v1.json";
const HISTORY_GENERATION: &str = ".history-generation";

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Default))]
pub struct HistoryWriter {
    generation: Revision,
    contents: Revision,
}

// A busy inventory is retryable. Missing history returns a default log and a writer.
pub type HistoryLoad<T> = Result<Option<(T, HistoryWriter)>, String>;

impl HistoryWriter {
    pub fn open<T: serde::de::DeserializeOwned + Default>() -> HistoryLoad<T> {
        let dir = config_dir().ok_or("No configuration directory")?;
        let Some(_guard) = wait_for_lock(&dir, ".inventory.lock")? else {
            return Ok(None);
        };
        let generation = read(&dir.join(HISTORY_GENERATION), 16)?.map(|v| revision(&v));
        let (data, contents) = match load_versioned(HISTORY) {
            Err(error) if error == UNLOCKING => return Ok(None),
            result => result?,
        };
        Ok(Some((
            data,
            Self {
                generation,
                contents,
            },
        )))
    }

    pub fn persist<T: serde::Serialize>(&mut self, data: Option<&T>) -> Result<(), String> {
        let dir = config_dir().ok_or("No configuration directory")?;
        let _guard = lock(&dir, ".inventory.lock")?;
        ensure_current(&dir.join(HISTORY_GENERATION), self.generation)?;
        if let Some(data) = data {
            let raw = Zeroizing::new(serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?);
            return save_locked(&dir, HISTORY, &raw, Some(&mut self.contents));
        }

        // Opt-out supersedes another window's periodic saves for this opt-in.
        // A window that never saw a file cannot delete a subsequent opt-in.
        protection(&dir)?;
        if self.contents.is_none() {
            ensure_current(&dir.join(HISTORY), None)?;
        }
        let mut marker = [0; 16];
        getrandom::fill(&mut marker).map_err(|_| "Cannot obtain secure randomness.")?;
        write(&dir, HISTORY_GENERATION, &marker)?;
        self.generation = Some(revision(&marker));
        remove_locked(&dir, HISTORY)?;
        self.contents = None;
        Ok(())
    }
}

// Only the packaged helper speaks this private stdin/stdout protocol. It never
// receives the inventory key. Preserve the historical OS-specific Go directory.
pub(crate) fn bookmark_reply(line: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(
        bookmark_request(line)
            .unwrap_or_else(|_| br#"{"op":"bookmark_reply","bookmark_ok":false}"#.to_vec()),
    );
    out.push(b'\n');
    out
}
fn bookmark_request(line: &[u8]) -> Result<Vec<u8>, String> {
    #[derive(serde::Deserialize)]
    struct Request {
        bookmark_op: String,
        subject: String,
        rows: Option<Vec<serde_json::Value>>,
    }
    if line.len() > 300 * 1024 {
        return Err(INVALID.into());
    }
    let req: Request = serde_json::from_slice(line).map_err(|_| INVALID)?;
    let file = format!("unifi-links-{}.json", req.subject);
    if !is_bookmark(&file) {
        return Err(INVALID.into());
    }
    let dir = config_dir().ok_or(INVALID)?;
    let links = bookmark_dir()?;
    let _guard = lock(&dir, ".inventory.lock")?;
    let mode = protection(&dir)?;
    bookmark_io(&links, &file, mode, &req.bookmark_op, req.rows)
}
fn bookmark_io(
    links: &Path,
    file: &str,
    mode: Option<(&[u8], bool)>,
    op: &str,
    rows: Option<Vec<serde_json::Value>>,
) -> Result<Vec<u8>, String> {
    super::create_private_dir(links).map_err(|_| INVALID)?;
    if !fs::symlink_metadata(links).is_ok_and(|m| m.is_dir()) {
        return Err(INVALID.into());
    }
    let path = links.join(file);
    let existing = read(&path, 256 * 1024 + OVERHEAD)?
        .map(|b| decode(file, b, mode))
        .transpose()?;
    let rows = match op {
        "load" => match existing {
            Some(data) => {
                serde_json::from_slice::<Vec<serde_json::Value>>(&data).map_err(|_| INVALID)?
            }
            None => vec![],
        },
        "save" => {
            let rows = rows.ok_or(INVALID)?;
            if rows.len() > 128 {
                return Err(INVALID.into());
            }
            if rows.is_empty() {
                if existing.is_some() {
                    fs::remove_file(path).map_err(|_| INVALID)?;
                }
            } else {
                let data = Zeroizing::new(serde_json::to_vec(&rows).map_err(|_| INVALID)?);
                if data.len() > 256 * 1024 {
                    return Err(INVALID.into());
                }
                match mode {
                    Some((key, _)) => write(links, file, &seal(key, file, &data)?)?,
                    None => write(links, file, &data)?,
                }
            }
            vec![]
        }
        _ => return Err(INVALID.into()),
    };
    if rows.len() > 128 {
        return Err(INVALID.into());
    }
    serde_json::to_vec(
        &serde_json::json!({"op":"bookmark_reply","bookmark_ok":true,"bookmarks":rows}),
    )
    .map_err(|_| INVALID.into())
}

// Run against a fresh configuration directory and process-local key cache.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn history_test_dir() -> Option<std::path::PathBuf> {
    let Some(root) = std::env::var_os("WAYPOINT_HISTORY_TEST_DIR") else {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("XDG_CONFIG_HOME", dir.path())
            .env("WAYPOINT_HISTORY_TEST_DIR", dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(dir.path().join("waypoint/.history-generation").is_file());
        return None;
    };
    let path = std::path::PathBuf::from(root).join("waypoint");
    assert_eq!(config_dir().as_ref(), Some(&path));
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY_BYTES: [u8; 32] = [91; 32];
    const FILE: &str = "tailnets.json";
    const RAW: &[u8] = br#"[{"name":"lab-site-private"}]"#;

    #[cfg(target_os = "linux")]
    #[test]
    fn history_migration_preserves_the_current_writer_and_requires_access_to_opt_out() {
        let Some(dir) = history_test_dir() else {
            return;
        };
        let (_, mut current) = HistoryWriter::open::<Vec<u32>>().unwrap().unwrap();
        current.persist(Some(&[1])).unwrap();
        let mut stale = current;
        current.persist(Some(&[1, 2])).unwrap();
        let mut deleting = current;
        migrate_with_links(&dir, &dir.join("links"), &KEY_BYTES).unwrap();
        let migrated = fs::read(dir.join(HISTORY)).unwrap();
        assert!(migrated.starts_with(HEADER));

        *STATUS.lock().unwrap() = State::Busy;
        assert!(HistoryWriter::open::<Vec<u32>>().unwrap().is_none());
        assert!(deleting.persist::<Vec<u32>>(None).is_err());
        assert!(!dir.join(HISTORY_GENERATION).exists());
        assert_eq!(fs::read(dir.join(HISTORY)).unwrap(), migrated);

        assert!(KEY.set(Zeroizing::new(KEY_BYTES.to_vec())).is_ok());
        *STATUS.lock().unwrap() = State::Enabled;
        assert!(stale.persist(Some(&[99])).is_err());
        current.persist(Some(&[1, 2, 3])).unwrap();
        assert_eq!(load_json::<Vec<u32>>(HISTORY).unwrap(), [1, 2, 3]);
        current.persist(Some(&Vec::<u32>::new())).unwrap();
        assert!(load_json::<Vec<u32>>(HISTORY).unwrap().is_empty());
        deleting.persist::<Vec<u32>>(None).unwrap();
        assert!(!dir.join(HISTORY).exists());
        assert!(current.persist(Some(&[4])).is_err());
    }

    #[test]
    fn inventory_settings_show_the_full_warning_beside_the_action() {
        crate::widgets::check_setting_layout(
            |ui| assert!(!inventory_row(ui, &State::Off)),
            "One-way migration",
            &["Encrypt with OS keyring"],
        );
    }

    #[test]
    fn failed_encryption_offers_a_retry_beside_the_error() {
        let failed = State::Error(LOCKED.into());
        crate::widgets::check_setting_layout(
            |ui| assert!(!inventory_row(ui, &failed)),
            "Protection incomplete.",
            &["Retry encryption"],
        );
    }

    #[test]
    fn bookmark_pipe_round_trips_encrypted_rows_and_blocks_keyless_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let name = "unifi-links-test.json";
        let mode = Some((KEY_BYTES.as_slice(), false));
        let row = serde_json::json!({"Host":"edge-host","Reference":"default","Label":"Lab"});
        bookmark_io(path, name, mode, "save", Some(vec![row.clone()])).unwrap();
        assert!(fs::read(path.join(name)).unwrap().starts_with(HEADER));
        let reply = bookmark_io(path, name, mode, "load", None).unwrap();
        let response: serde_json::Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(response["bookmarks"][0], row);
        assert!(bookmark_io(path, name, None, "save", Some(vec![])).is_err());
        bookmark_io(path, name, mode, "save", Some(vec![])).unwrap();
        assert!(!path.join(name).exists());
    }

    #[test]
    fn protected_startup_rejects_an_unavailable_or_unverified_key() {
        let cache = OnceLock::new();
        let marker = seal(&[1; 32], MARKER, b"complete-v2").unwrap();
        let attempt = |key| unlock(&marker, key, &cache, |_| panic!("unverified migration"));
        assert_eq!(attempt(Err(LOCKED.into())).unwrap_err(), LOCKED);
        assert_eq!(
            attempt(Ok(Zeroizing::new(vec![2; 32]))).unwrap_err(),
            INVALID
        );
        assert!(cache.get().is_none());
    }

    #[test]
    fn a_broken_legacy_bookmark_does_not_lock_verified_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let links = path.join("links");
        let broken = links.join(format!("unifi-links-{}.json", "a".repeat(64)));
        fs::create_dir_all(&broken).unwrap();
        let marker = seal(&KEY_BYTES, MARKER, b"complete").unwrap();
        write(path, MARKER, &marker).unwrap();
        write(path, FILE, &seal(&KEY_BYTES, FILE, RAW).unwrap()).unwrap();
        let cache = OnceLock::new();
        let attempt = || {
            unlock(
                &marker,
                Ok(Zeroizing::new(KEY_BYTES.to_vec())),
                &cache,
                |key| migrate_with_links(path, &links, key),
            )
        };
        let status = Mutex::new(attempt().unwrap());
        assert!(matches!(*status.lock().unwrap(), State::Error(_)));
        assert_eq!(fs::read(path.join(MARKER)).unwrap(), marker);
        let mode = protection_with(path, &cache, &status, |_| panic!("already unlocked")).unwrap();
        let bytes = read(&path.join(FILE), MAX).unwrap().unwrap();
        assert_eq!(decode(FILE, bytes, mode).unwrap().as_slice(), RAW);
        assert!(decode(FILE, Zeroizing::new(RAW.to_vec()), mode).is_err());

        fs::remove_dir(broken).unwrap();
        assert!(matches!(attempt().unwrap(), State::Enabled));
        let updated = fs::read(path.join(MARKER)).unwrap();
        assert_eq!(
            open(&KEY_BYTES, MARKER, &updated).unwrap().as_slice(),
            b"complete-v2"
        );
    }

    #[test]
    fn external_encryption_starts_one_unlock_and_a_retry_reads_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let cache = OnceLock::new();
        let status = Mutex::new(State::Off);
        let check = || protection_with(path, &cache, &status, |_| panic!("unexpected unlock"));
        write(path, FILE, RAW).unwrap();
        assert!(check().unwrap().is_none());
        migrate_with_links(path, &path.join("links"), &KEY_BYTES).unwrap();

        let mut request = None;
        let first = protection_with(path, &cache, &status, |marker| {
            request = Some(marker);
            Ok(())
        });
        assert_eq!(first.unwrap_err(), UNLOCKING);
        assert_eq!(check().unwrap_err(), UNLOCKING);
        assert!(matches!(*status.lock().unwrap(), State::Busy));
        let result = unlock(
            &request.unwrap(),
            Ok(Zeroizing::new(KEY_BYTES.to_vec())),
            &cache,
            |_| panic!("already migrated"),
        );
        *status.lock().unwrap() = result.unwrap();
        assert!(matches!(*status.lock().unwrap(), State::Enabled));
        let bytes = read(&path.join(FILE), MAX).unwrap().unwrap();
        assert_eq!(
            decode(FILE, bytes, check().unwrap()).unwrap().as_slice(),
            RAW
        );
    }

    #[test]
    fn committed_protection_rejects_plaintext_and_missing_keys() {
        let plain = Zeroizing::new(RAW.to_vec());
        assert!(decode(FILE, plain.clone(), Some((&KEY_BYTES, false))).is_err());
        assert_eq!(
            decode(FILE, plain.clone(), Some((&KEY_BYTES, true))).unwrap(),
            plain
        );
        let sealed = Zeroizing::new(seal(&KEY_BYTES, FILE, RAW).unwrap());
        assert!(decode(FILE, sealed.clone(), None).is_err());
        assert_eq!(
            decode(FILE, sealed, Some((&KEY_BYTES, false))).unwrap(),
            plain
        );
    }

    #[test]
    fn authenticated_payload_is_bound_to_key_name_and_contents() {
        let mut sealed = seal(&KEY_BYTES, FILE, RAW).unwrap();
        assert_eq!(sealed.len(), RAW.len() + OVERHEAD);
        assert_ne!(sealed, seal(&KEY_BYTES, FILE, RAW).unwrap());
        assert!(!sealed.windows(RAW.len()).any(|w| w == RAW));
        assert_eq!(open(&KEY_BYTES, FILE, &sealed).unwrap().as_slice(), RAW);
        assert!(open(&KEY_BYTES, "destinations.json", &sealed).is_err());
        assert!(open(&[0; 32], FILE, &sealed).is_err());
        for n in 0..sealed.len() {
            assert!(open(&KEY_BYTES, FILE, &sealed[..n]).is_err());
        }
        sealed[OVERHEAD - 1] ^= 1;
        assert!(open(&KEY_BYTES, FILE, &sealed).is_err());
    }

    #[test]
    fn upgrading_protected_profiles_seals_legacy_bookmarks_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let links = path.join("links");
        fs::create_dir(&links).unwrap();
        let name = format!("unifi-links-{}.json", "a".repeat(64));
        fs::write(links.join(&name), RAW).unwrap();
        fs::write(path.join(FILE), RAW).unwrap();
        write(
            path,
            MARKER,
            &seal(&KEY_BYTES, MARKER, b"complete").unwrap(),
        )
        .unwrap();
        migrate_with_links(path, &links, &KEY_BYTES).unwrap();
        let payload = fs::read(links.join(&name)).unwrap();
        assert_eq!(open(&KEY_BYTES, &name, &payload).unwrap().as_slice(), RAW);
        assert_eq!(fs::read(path.join(FILE)).unwrap(), RAW);
        assert!(
            decode(
                FILE,
                Zeroizing::new(RAW.to_vec()),
                Some((&KEY_BYTES, false))
            )
            .is_err()
        );
        migrate_with_links(path, &links, &KEY_BYTES).unwrap();
        assert_eq!(fs::read(links.join(&name)).unwrap(), payload);
    }

    #[test]
    fn migration_only_seals_owned_profiles_and_resumes_without_rewriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let subject = "f".repeat(64);
        let links = path.join("links");
        fs::create_dir(&links).unwrap();
        let name = format!("unifi-links-{subject}.json");
        fs::write(links.join(&name), RAW).unwrap();
        let files = [
            FILE,
            "ipmi-servers.json",
            "destinations.json",
            "wifiman-app.json",
            "history-v1.json",
            "pineapple.json",
            "pineapple-alerts.json",
            "wifi-reviews.json",
            &format!("unifi-{subject}.json"),
            &format!("unifi-inventory-{subject}.json"),
        ];
        for name in files {
            fs::write(path.join(name), RAW).unwrap();
        }
        fs::write(path.join("unifi-personal.json"), RAW).unwrap();
        let first = seal(&KEY_BYTES, FILE, RAW).unwrap();
        write(path, FILE, &first).unwrap();
        write(path, MARKER, &seal(&KEY_BYTES, MARKER, b"pending").unwrap()).unwrap();
        assert!(migrate_with_links(path, &path.join("links"), &[1; 32]).is_err());
        assert_eq!(fs::read(path.join(files[1])).unwrap(), RAW);
        migrate_with_links(path, &path.join("links"), &KEY_BYTES).unwrap();
        assert!(!pending(&fs::read(path.join(MARKER)).unwrap(), &KEY_BYTES).unwrap());
        for name in files {
            let bytes = fs::read(path.join(name)).unwrap();
            assert_eq!(open(&KEY_BYTES, name, &bytes).unwrap().as_slice(), RAW);
        }
        assert_eq!(fs::read(path.join("unifi-personal.json")).unwrap(), RAW);
        migrate_with_links(path, &path.join("links"), &KEY_BYTES).unwrap();
        assert_eq!(fs::read(path.join(FILE)).unwrap(), first);
        assert_eq!(
            open(&KEY_BYTES, &name, &fs::read(links.join(&name)).unwrap())
                .unwrap()
                .as_slice(),
            RAW
        );
    }

    #[cfg(unix)]
    #[test]
    fn inventory_lock_ends_even_if_a_child_still_holds_the_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let guard = lock(dir.path(), ".inventory.lock").unwrap();
        let duplicate = guard.0.try_clone().unwrap();
        assert!(lock(dir.path(), ".inventory.lock").is_err());
        drop(guard);
        let next = lock(dir.path(), ".inventory.lock").unwrap();
        drop(duplicate);
        assert!(lock(dir.path(), ".inventory.lock").is_err());
        drop(next);
    }

    #[test]
    fn migration_does_not_claim_success_after_unreadable_file_or_busy_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let guard = lock(path, ".inventory.lock").unwrap();
        assert!(migrate_with_links(path, &path.join("links"), &KEY_BYTES).is_err());
        assert!(!path.join(MARKER).exists());
        drop(guard);
        fs::create_dir(path.join(FILE)).unwrap();
        assert!(migrate_with_links(path, &path.join("links"), &KEY_BYTES).is_err());
        assert!(pending(&fs::read(path.join(MARKER)).unwrap(), &KEY_BYTES).unwrap());
        fs::remove_dir(path.join(FILE)).unwrap();
        fs::write(path.join(FILE), RAW).unwrap();
        migrate_with_links(path, &path.join("links"), &KEY_BYTES).unwrap();
        assert_eq!(
            open(&KEY_BYTES, FILE, &fs::read(path.join(FILE)).unwrap())
                .unwrap()
                .as_slice(),
            RAW
        );
    }

    #[cfg(unix)]
    #[test]
    fn migration_never_follows_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        fs::write(path.join("other"), RAW).unwrap();
        std::os::unix::fs::symlink(path.join("other"), path.join(FILE)).unwrap();
        assert!(migrate_with_links(path, &path.join("links"), &KEY_BYTES).is_err());
        assert!(path.join(FILE).is_symlink());
        assert_eq!(fs::read(path.join("other")).unwrap(), RAW);
    }
}

#[test]
fn stale_workspace_detects_concurrent_creation_deletion_and_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wifi-reviews.json");
    assert!(ensure_current(&path, None).is_ok());
    fs::write(&path, b"first").unwrap();
    assert!(ensure_current(&path, None).is_err());
    let original = Some(revision(b"first"));
    assert!(ensure_current(&path, original).is_ok());
    fs::write(&path, b"other").unwrap();
    assert!(ensure_current(&path, original).is_err());
    fs::remove_file(&path).unwrap();
    assert!(ensure_current(&path, original).is_err());
}
