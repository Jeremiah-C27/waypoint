#![forbid(unsafe_code)]
mod broker;
mod operator;
#[cfg(test)]
mod tests;
use broker::{Broker, Result};
use serde_json::{Value, json};
use std::hint::black_box;
use std::io::{self, BufRead, Read, Write};

fn line(reader: &mut impl BufRead, max: u64) -> io::Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    if reader.take(max + 1).read_until(b'\n', &mut data)? == 0 {
        return Ok(None);
    }
    if data.len() as u64 > max || data.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(data))
}

const SITES: [&str; 2] = ["fixture_north", "fixture_south"];
const CHECKS: [&str; 6] = [
    "device_health",
    "gateway_health",
    "site_health",
    "service_health",
    "connection_health",
    "route_status",
];
fn catalog() -> Value {
    let mut tools = Vec::new();
    for (name, description) in [
        ("list_sites", "List synthetic sites only."),
        ("device_health", "Read simulated UniFi device status."),
        ("gateway_health", "Read simulated UniFi gateway status."),
        (
            "connection_health",
            "Read the selected simulated Tailscale connection.",
        ),
        (
            "route_status",
            "Verify the simulated route for the approved service.",
        ),
        (
            "request_access",
            "Ask the local operator to approve one synthetic check. Never ask for the pairing code.",
        ),
        (
            "session_status",
            "Check the operator decision and remaining time.",
        ),
        (
            "site_health",
            "Read simulated site health within the current grant.",
        ),
        (
            "service_health",
            "Read the approved simulated service result.",
        ),
        (
            "release_access",
            "Close this session and its preview windows.",
        ),
    ] {
        let schema = if name == "request_access" {
            json!({"type":"object","properties":{"site":{"type":"string","enum":SITES},"check":{"type":"string","enum":CHECKS}},"required":["site","check"],"additionalProperties":false})
        } else {
            json!({"type":"object","properties":{},"additionalProperties":false})
        };
        tools.push(json!({"name":format!("waypoint_{name}"),"description":description,"inputSchema":schema}));
    }
    json!({"tools":tools})
}

#[derive(Default)]
struct Server {
    initialized: bool,
    ready: bool,
    broker: Option<Broker>,
    window: Option<operator::Window>,
}

impl Server {
    fn release(&mut self) {
        self.window = None;
        self.broker = None;
    }

    fn tool(&mut self, params: &Value) -> Result<Value> {
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        let fields = args.as_object().ok_or("invalid_arguments")?;
        let name = params["name"].as_str().ok_or("unknown_tool")?;
        if name == "waypoint_request_access" {
            if self.broker.is_some() {
                return Err("session_exists");
            }
            let site = args["site"].as_str().ok_or("invalid_arguments")?;
            let check = args["check"].as_str().ok_or("invalid_arguments")?;
            if fields.len() != 2 || !SITES.contains(&site) || !CHECKS.contains(&check) {
                return Err("invalid_arguments");
            }
            let (broker, notice) = Broker::open(site, check)?;
            self.window = Some(operator::Window::open(&notice)?);
            self.broker = Some(broker);
            return Ok(json!({"synthetic":true,"state":"pending"}));
        }
        if !fields.is_empty() {
            return Err("invalid_arguments");
        }
        let check = match name {
            "waypoint_list_sites" => return Ok(json!({"synthetic":true,"sites":SITES})),
            "waypoint_release_access" => {
                self.release();
                return Ok(json!({"synthetic":true,"state":"released"}));
            }
            "waypoint_session_status" => None,
            "waypoint_site_health" => Some("site_health"),
            "waypoint_device_health" => Some("device_health"),
            "waypoint_gateway_health" => Some("gateway_health"),
            "waypoint_service_health" => Some("service_health"),
            "waypoint_connection_health" => Some("connection_health"),
            "waypoint_route_status" => Some("route_status"),
            _ => return Err("unknown_tool"),
        };
        let result = self.broker.as_mut().ok_or("no_session")?.call(check);
        match &result {
            Ok(v) if v["state"] != "pending" => self.window = None,
            Err("outside_grant") => return Err("denied"),
            Err(_) => self.release(),
            _ => {}
        }
        result
    }

    fn rpc(&mut self, msg: Value) -> Option<Value> {
        let id = &msg["id"];
        let error = |code: i32, message: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
        if msg["jsonrpc"] != "2.0"
            || !msg["method"].is_string()
            || (msg.get("id").is_some() && !(id.is_string() || id.is_i64()))
        {
            return Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid request"}}),
            );
        }
        let method = msg["method"].as_str()?;
        if msg.get("id").is_none() {
            match method {
                "notifications/initialized" if self.initialized => self.ready = true,
                _ => {}
            }
            return None;
        }
        let result = match method {
            "initialize" if !self.initialized => {
                let requested = msg["params"]["protocolVersion"].as_str().unwrap_or("");
                let protocol = match requested {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => requested,
                    _ => "2025-06-18",
                };
                self.initialized = true;
                // mcp_preview.py scans the binary for both strings. Inlined copies can split them.
                let name = black_box("waypoint-preview");
                let version = black_box(env!("CARGO_PKG_VERSION"));
                json!({"protocolVersion":protocol,"capabilities":{"tools":{}},"serverInfo":{"name":name,"version":version}})
            }
            "ping" => json!({}),
            _ if !self.ready => return Some(error(-32002, "Initialize first")),
            "tools/list" => catalog(),
            "tools/call" => {
                let (failed, value) = match self.tool(&msg["params"]) {
                    Ok(value) => (false, value),
                    Err("unknown_tool" | "invalid_arguments") => {
                        return Some(error(-32602, "Invalid tool or arguments"));
                    }
                    Err(reason) => (true, json!({"error":reason,"synthetic":true})),
                };
                json!({"isError":failed,"content":[{"type":"text","text":value.to_string()}]})
            }
            _ => return Some(error(-32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--operator")) {
        return operator::show();
    }
    let mut server = Server::default();
    let (incoming, requests) = std::sync::mpsc::sync_channel(16);
    let pending = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
        Value,
        bool,
    >::new()));
    let reader = pending.clone();
    use std::sync::atomic::{AtomicBool, Ordering};
    let disconnected = std::sync::Arc::new(AtomicBool::new(false));
    let stopped = disconnected.clone();
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(Some(data)) = line(&mut input, 65536) {
            let msg = serde_json::from_slice::<Value>(&data).ok();
            if let Some(m) = &msg {
                if m["jsonrpc"] == "2.0"
                    && m["method"] == "notifications/cancelled"
                    && m.get("id").is_none()
                {
                    if let Some(flag) = reader.lock().unwrap().get_mut(&m["params"]["requestId"]) {
                        *flag = true;
                    }
                    continue;
                }
                if m["method"] == "tools/call"
                    && let Some(id) = m.get("id")
                    && reader.lock().unwrap().insert(id.clone(), false).is_some()
                {
                    break;
                }
            }
            if incoming.try_send(msg).is_err() {
                break;
            }
        }
        stopped.store(true, Ordering::Release);
    });
    let (send, recv) = std::sync::mpsc::sync_channel::<Value>(1);
    let (ack, done) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut output = io::stdout().lock();
        while let Ok(reply) = recv.recv() {
            if writeln!(output, "{reply}")
                .and_then(|()| output.flush())
                .is_err()
                || ack.send(()).is_err()
            {
                break;
            }
        }
    });
    for message in requests {
        if disconnected.load(Ordering::Acquire) {
            break;
        }
        let ticket = message
            .as_ref()
            .filter(|m| m["method"] == "tools/call")
            .and_then(|m| m.get("id"))
            .cloned();
        if let Some(id) = &ticket {
            let mut entries = pending.lock().unwrap();
            if entries.get(id) == Some(&true) {
                entries.remove(id);
                continue;
            }
        }
        let opens = message
            .as_ref()
            .is_some_and(|m| m["params"]["name"] == "waypoint_request_access")
            && server.broker.is_none();
        let response = match message {
            Some(msg) => server.rpc(msg),
            None => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if disconnected.load(Ordering::Acquire) {
            break;
        }
        if let Some(id) = ticket
            && pending.lock().unwrap().remove(&id) == Some(true)
        {
            if opens {
                server.release();
            }
            continue;
        }
        if let Some(reply) = response {
            send.send(reply).map_err(|_| io::ErrorKind::BrokenPipe)?;
            done.recv_timeout(std::time::Duration::from_millis(500))
                .map_err(|_| io::ErrorKind::TimedOut)?;
        }
    }
    Ok(())
}
