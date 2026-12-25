//! Contract between Waypoint's inventory and the diagnostic broker.
//! A record has no field for names, addresses, models, versions or keys.
use serde::{Deserialize, Serialize};

const FRESH: u64 = 300;
const LIMIT: usize = 4096;

/// Identifiers the operator approved. Labels never select a target.
#[derive(Clone, Copy)]
pub struct Binding<'a> {
    pub org: &'a str,
    pub console: &'a str,
    pub site: &'a str,
    pub gateway: &'a str,
    pub device: &'a str,
}

impl Binding<'_> {
    pub fn complete(&self) -> bool {
        ![self.org, self.console, self.site, self.gateway, self.device].contains(&"")
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Denied,
    Expired,
    Limited,
    Unavailable,
    Missing,
    Mismatch,
    Unverified,
    Stale,
    Clock,
    Malformed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    Online,
    Offline,
    Unknown,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub link: Link,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub org: String,
    pub console: String,
    pub site: String,
    pub observed_at: u64,
    pub site_link: Link,
    pub gateway: Option<Node>,
    pub device: Option<Node>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Record(Record),
    Fault(Fault),
}

pub fn decode(bytes: &[u8], binding: Binding<'_>, now: u64) -> Result<Record, Fault> {
    if !binding.complete() {
        return Err(Fault::Mismatch);
    }
    if bytes.len() > LIMIT {
        return Err(Fault::Malformed);
    }
    let record = match serde_json::from_slice::<Outcome>(bytes) {
        Ok(Outcome::Record(record)) => record,
        Ok(Outcome::Fault(fault)) => return Err(fault),
        Err(_) => return Err(Fault::Malformed),
    };
    let approved = |node: &Option<Node>, id: &str| node.as_ref().is_none_or(|n| n.id == id);
    if record.org != binding.org
        || record.console != binding.console
        || record.site != binding.site
        || !approved(&record.gateway, binding.gateway)
        || !approved(&record.device, binding.device)
    {
        return Err(Fault::Mismatch);
    }
    let age = now.checked_sub(record.observed_at).ok_or(Fault::Clock)?;
    if age > FRESH {
        return Err(Fault::Stale);
    }
    Ok(record)
}
