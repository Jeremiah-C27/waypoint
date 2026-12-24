use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use zeroize::Zeroizing;

pub type Result<T> = std::result::Result<T, &'static str>;
const UNAVAILABLE: &str = "broker_unavailable";
const INVALID: &str = "incompatible_broker";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u16,
    synthetic: bool,
    state: String,
    seconds_left: u64,
    health: Option<String>,
    observed_at: Option<u64>,
    pairing: Option<String>,
}

pub struct Broker {
    child: Child,
    rx: Receiver<Reply>,
    scope: Value,
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Broker {
    pub fn open(site: &str, check: &str) -> Result<(Self, Zeroizing<String>)> {
        let conversation = getrandom::u32().map_err(|_| UNAVAILABLE)?.max(1);
        let scope = json!({"site":site,"check":check,"conversation":conversation});
        let path = std::env::current_exe()
            .map_err(|_| UNAVAILABLE)?
            .with_file_name(format!("waypoint-broker{}", std::env::consts::EXE_SUFFIX));
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        let mut out = BufReader::new(child.stdout.take().ok_or(UNAVAILABLE)?);
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            while let Ok(Some(bytes)) = super::line(&mut out, 4096) {
                let Ok(reply) = serde_json::from_slice(&bytes) else {
                    break;
                };
                if tx.send(reply).is_err() {
                    break;
                }
            }
        });
        let mut broker = Self { child, rx, scope };
        let r = broker.exchange(json!({"op":"pair","version":1,"scope":broker.scope}))?;
        let code = Zeroizing::new(r.pairing.ok_or(INVALID)?);
        if r.state != "pending" || code.len() != 8 || !code.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        Ok((
            broker,
            Zeroizing::new(format!(
                "Conversation {conversation}\n{} · {}\n\n{}",
                if site == "fixture_north" {
                    "North test site"
                } else {
                    "South test site"
                },
                match check {
                    "site_health" => "UniFi site health",
                    "gateway_health" => "UniFi gateway health",
                    "device_health" => "UniFi device health",
                    "service_health" => "Test service health",
                    "connection_health" => "Tailscale connection",
                    "route_status" => "Tailscale route",
                    _ => return Err(INVALID),
                },
                code.as_str()
            )),
        ))
    }

    fn exchange(&mut self, msg: Value) -> Result<Reply> {
        let input = self.child.stdin.as_mut().ok_or(UNAVAILABLE)?;
        writeln!(input, "{msg}").map_err(|_| UNAVAILABLE)?;
        let reply = self
            .rx
            .recv_timeout(Duration::from_secs(4))
            .map_err(|_| UNAVAILABLE)?;
        if reply.version != 1 || !reply.synthetic || reply.seconds_left > 900 {
            return Err(INVALID);
        }
        Ok(reply)
    }

    pub fn call(&mut self, check: Option<&str>) -> Result<Value> {
        let status = self.exchange(json!({"op":"status"}))?;
        match status.state.as_str() {
            "pending" | "active" => {}
            "expired" => return Err("expired"),
            "revoked" => return Err("revoked"),
            "denied" => return Err("denied"),
            _ => return Err(INVALID),
        }
        if let Some(check) = check {
            if self.scope["check"] != check || status.state != "active" {
                return Err("outside_grant");
            }
            let r = self.exchange(json!({"op":"read","scope":self.scope}))?;
            if r.state != "active" {
                return Err("denied");
            }
            if !matches!(
                r.health.as_deref(),
                Some(
                    "healthy"
                        | "unavailable"
                        | "stale"
                        | "unauthorized"
                        | "offline"
                        | "rate_limited"
                )
            ) {
                return Err(INVALID);
            }
            let mut output =
                json!({"synthetic":true,"health":r.health,"check":check,"site":self.scope["site"]});
            if matches!(check, "site_health" | "device_health" | "gateway_health") {
                output["observed_at"] = json!(r.observed_at.ok_or(INVALID)?);
            }
            return Ok(output);
        }
        Ok(json!({"synthetic":true,"state":status.state,"seconds_left":status.seconds_left}))
    }
}
