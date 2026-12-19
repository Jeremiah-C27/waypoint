use super::{Login, Operation, Problem, Reply};
use serde::Serialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::IpAddr,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub fn resolve(host: &str) -> Result<IpAddr, Problem> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return super::super::unicast(ip)
            .then_some(ip.to_canonical())
            .ok_or(Problem::Dns);
    }
    super::super::lookup(host)
        .map_err(|_| Problem::Dns)?
        .into_iter()
        .min_by_key(IpAddr::is_ipv6)
        .ok_or(Problem::Dns)
}

#[derive(Serialize)]
struct Request<'a> {
    address: IpAddr,
    port: u16,
    user: &'a str,
    password: &'a str,
    cipher: u8,
    op: Operation,
    expect_id: &'a str,
    expect_on: Option<bool>,
}

pub fn helper() -> Option<PathBuf> {
    // Never look up a credential-bearing component on PATH or in the working directory.
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join(if cfg!(windows) {
        "waypoint-ipmi.exe"
    } else {
        "waypoint-ipmi"
    });
    path.is_file().then_some(path)
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        // Bound cancellation even if the client is stuck in a driver.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub fn request(
    login: &Login,
    address: IpAddr,
    op: Operation,
    expect_id: &str,
    expect_on: Option<bool>,
    current: impl Fn() -> bool,
) -> Result<Reply, Problem> {
    let req = Request {
        address,
        port: login.profile.port,
        user: &login.profile.user,
        password: &login.password,
        cipher: login.profile.cipher,
        op,
        expect_id,
        expect_on,
    };
    let path = helper().ok_or(Problem::Missing)?;
    // Only the isolated test harness may supply its own simulator helper.
    #[cfg(not(test))]
    let _held = crate::network::teleport::direct::hold_helper(
        &path,
        option_env!("WAYPOINT_IPMI_SHA256").ok_or(Problem::Missing)?,
    )
    .map_err(|_| Problem::Missing)?;
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    if !current() {
        return Err(Problem::Network);
    }
    let mut child = Process(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Problem::Missing)?,
    );
    let mut stdin = child.0.stdin.take().ok_or(Problem::InvalidResponse)?;
    let stdout = child.0.stdout.take().ok_or(Problem::InvalidResponse)?;
    let mut bytes = Zeroizing::new(serde_json::to_vec(&req).map_err(|_| Problem::Invalid)?);
    bytes.push(b'\n');
    if !current() {
        return Err(Problem::Network);
    }
    stdin
        .write_all(&bytes)
        .map_err(|_| Problem::InvalidResponse)?;
    drop(bytes);
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout.take(1_048_576));
        for _ in 0..2 {
            let mut line = String::new();
            if reader.read_line(&mut line).is_err()
                || !line.ends_with('\n')
                || tx.send(line).is_err()
            {
                break;
            }
        }
    });
    let start = Instant::now();
    let mut committed = false;
    loop {
        if !current() {
            return Err(if committed {
                Problem::Uncertain
            } else {
                Problem::Network
            });
        }
        if start.elapsed() > Duration::from_secs(32) {
            return Err(if committed {
                Problem::Uncertain
            } else {
                Problem::Timeout
            });
        }
        let line = match rx.recv_timeout(Duration::from_millis(80)) {
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(if committed {
                    Problem::Uncertain
                } else {
                    Problem::InvalidResponse
                });
            }
            Ok(value) => value,
        };
        if line.trim() == r#"{"ready":true}"# && !committed && matches!(op, Operation::Control(_)) {
            if !current() {
                return Err(Problem::Network);
            }
            committed = true;
            stdin
                .write_all(b"commit\n")
                .map_err(|_| Problem::Uncertain)?;
            continue;
        }
        let reply = Reply::parse(line.as_bytes(), committed, op)?;
        if !current() {
            return Err(if committed {
                Problem::Uncertain
            } else {
                Problem::Network
            });
        }
        return Ok(reply);
    }
}
