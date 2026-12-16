use std::{
    collections::VecDeque,
    fs,
    net::Ipv4Addr,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub uuid: String,
    pub name: String,
    pub kind: String,
    pub active: bool,
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("timeout")
        .args(["--kill-after=2", "28", program])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn parse_sites(list: &str, active: &str) -> Vec<Site> {
    let mut sites: Vec<_> = list
        .lines()
        .filter_map(|s| {
            let mut parts = s.splitn(3, ':');
            let uuid = parts.next()?;
            let kind = parts.next()?;
            let name = parts.next()?;
            if !matches!(kind, "wireguard" | "vpn")
                || uuid.len() != 36
                || !uuid.bytes().enumerate().all(|(i, c)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        c == b'-'
                    } else {
                        c.is_ascii_hexdigit()
                    }
                })
            {
                return None;
            }
            Some(Site {
                uuid: uuid.into(),
                kind: if kind == "vpn" { "VPN" } else { "WireGuard" }.into(),
                name: name.into(),
                active: active.lines().any(|v| v == uuid),
            })
        })
        .collect();
    sites.sort_by_cached_key(|s| s.name.to_lowercase());
    sites
}

pub fn profiles() -> Option<Vec<Site>> {
    let list = run(
        "nmcli",
        &[
            "-w",
            "5",
            "-t",
            "-e",
            "no",
            "-f",
            "UUID,TYPE,NAME",
            "connection",
            "show",
        ],
    )?;
    let active = run(
        "nmcli",
        &["-w", "5", "-g", "UUID", "connection", "show", "--active"],
    )?;
    Some(parse_sites(&list, &active))
}

pub fn toggle(site: Site) -> &'static str {
    let Some(before) = profiles() else {
        return "NetworkManager unavailable";
    };
    if !before.contains(&site) {
        return "Profile changed. Review it and try again.";
    }
    let op = if site.active { "down" } else { "up" };
    if run("nmcli", &["-w", "23", "connection", op, "uuid", &site.uuid]).is_none() {
        return "Request failed. Check permissions and your VPN settings.";
    }
    if profiles().is_some_and(|rows| {
        rows.iter()
            .any(|s| s.uuid == site.uuid && s.active != site.active)
    }) {
        if site.active {
            "VPN deactivated"
        } else {
            "VPN activated"
        }
    } else {
        "Could not confirm the new VPN state"
    }
}

pub struct Job<T>(Option<Receiver<T>>);
impl<T> Default for Job<T> {
    fn default() -> Self {
        Self(None)
    }
}
impl<T: Send + 'static> Job<T> {
    pub fn busy(&self) -> bool {
        self.0.is_some()
    }
    pub fn start(&mut self, f: impl FnOnce() -> T + Send + 'static) {
        if self.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.0 = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
    }
    pub fn poll(&mut self) -> Option<T> {
        let value = self.0.as_ref()?.try_recv();
        if matches!(value, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.0 = None;
        value.ok()
    }
}

#[derive(Clone, Default)]
pub struct Link {
    pub device: String,
    pub address: String,
    pub gateway: Option<Ipv4Addr>,
    pub wifi: Option<String>,
}
fn route(text: &str) -> Option<(String, Ipv4Addr)> {
    text.lines()
        .filter_map(|l| {
            let parts: Vec<_> = l.split_whitespace().collect();
            if parts.get(1) != Some(&"00000000")
                || u32::from_str_radix(parts.get(3)?, 16).ok()? & 1 == 0
            {
                return None;
            }
            let gateway = u32::from_str_radix(parts.get(2)?, 16).ok()?;
            Some((
                parts.get(6)?.parse::<u32>().ok()?,
                parts[0].to_owned(),
                Ipv4Addr::from(gateway.to_le_bytes()),
            ))
        })
        .min_by_key(|r| r.0)
        .map(|(_, s, ip)| (s, ip))
}
pub fn link() -> Link {
    let Some((device, gw)) = route(&fs::read_to_string("/proc/net/route").unwrap_or_default())
    else {
        return Link::default();
    };
    let address = run("ip", &["-o", "-4", "addr", "show", "dev", &device])
        .and_then(|s| s.split_whitespace().nth(3).map(String::from))
        .unwrap_or_default();
    let wifi = fs::read_to_string("/proc/net/wireless")
        .ok()
        .and_then(|data| {
            data.lines().find_map(|l| {
                let (name, rest) = l.split_once(':')?;
                if name.trim() != device {
                    return None;
                }
                let level = rest
                    .split_whitespace()
                    .nth(2)?
                    .trim_end_matches('.')
                    .parse::<i32>()
                    .ok()?;
                (-120..0).contains(&level).then(|| format!("{level} dBm"))
            })
        });
    Link {
        device,
        address,
        gateway: (!gw.is_unspecified()).then_some(gw),
        wifi,
    }
}

#[derive(Default)]
pub struct Traffic {
    prev: Option<(Instant, [u64; 2])>,
    pub samples: VecDeque<(Instant, [f32; 2])>,
}
impl Traffic {
    pub fn sample(&mut self, device: &str) {
        let now = Instant::now();
        if device.is_empty()
            || self
                .prev
                .is_some_and(|(t, _)| now.duration_since(t) < Duration::from_secs(1))
        {
            return;
        }
        let read = |key: &str| {
            fs::read_to_string(format!("/sys/class/net/{device}/statistics/{key}_bytes"))
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        };
        let (Some(rx), Some(tx)) = (read("rx"), read("tx")) else {
            *self = Self::default();
            return;
        };
        let pair = [rx, tx];
        if let Some((then, prior)) = self.prev.replace((now, pair)) {
            let elapsed = now.duration_since(then).as_secs_f32();
            if elapsed > 3. {
                self.samples.clear();
                return;
            }
            self.samples.push_back((
                now,
                std::array::from_fn(|i| {
                    pair[i].saturating_sub(prior[i]) as f32 * 8. / elapsed / 1e6
                }),
            ));
            while self
                .samples
                .front()
                .is_some_and(|(at, _)| now.duration_since(*at).as_secs_f32() > 60.)
            {
                self.samples.pop_front();
            }
        }
    }
}

#[derive(Default)]
pub struct Report {
    pub latency: String,
    pub loss: String,
    pub dns: String,
}
fn ping_metrics(output: &str) -> (String, String) {
    let avg = output
        .lines()
        .find(|s| s.contains("min/avg/max"))
        .and_then(|l| {
            l.split_once(" = ")?
                .1
                .split('/')
                .nth(1)?
                .parse::<f32>()
                .ok()
        });
    let loss = output.split_whitespace().find(|w| w.ends_with('%'));
    (
        avg.map_or_else(|| "No reply".into(), |v| format!("{v:.1} ms")),
        loss.unwrap_or("Unavailable").to_owned(),
    )
}
pub fn diagnose(gw: Option<Ipv4Addr>) -> Report {
    let start = Instant::now();
    let dns = if run("getent", &["ahostsv4", "example.com"]).is_some_and(|s| !s.is_empty()) {
        format!("{} ms", start.elapsed().as_millis())
    } else {
        "Unavailable".into()
    };
    let (latency, loss) = if let Some(gw) = gw {
        let result = Command::new("ping")
            .args(["-n", "-c", "4", "-w", "6", &gw.to_string()])
            .env("LC_ALL", "C")
            .output();
        result.map_or_else(
            |_| ("Unavailable".into(), "Unavailable".into()),
            |o| ping_metrics(&String::from_utf8_lossy(&o.stdout)),
        )
    } else {
        ("No gateway".into(), "—".into())
    };
    Report { latency, loss, dns }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_keep_colons_and_use_exact_ids() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        let items = parse_sites(
            &format!("{id}:wireguard:Lab: west\n{id}:wifi:ignore\nmalformed:vpn:bad"),
            id,
        );
        assert_eq!(items.len(), 1);
        assert!(items[0].active);
        assert_eq!(items[0].name, "Lab: west");
    }
    #[test]
    fn route_uses_lowest_active_metric() {
        let (name,ip)=route("a 00000000 0100000A 0003 0 0 30\nb 00000000 0101A8C0 0003 0 0 20\nc 00000000 00000000 0000 0 0 1").unwrap();
        assert_eq!(name, "b");
        assert_eq!(ip.to_string(), "192.168.1.1");
    }
    #[test]
    fn ping_with_loss() {
        assert_eq!(
            ping_metrics("4 transmitted, 25% packet loss\nrtt min/avg/max/mdev = 1/2.5/4/1 ms"),
            ("2.5 ms".into(), "25%".into())
        );
        assert_eq!(ping_metrics("100% packet loss").0, "No reply");
    }
}
