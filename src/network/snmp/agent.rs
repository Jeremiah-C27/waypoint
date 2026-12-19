mod table;
use super::{Counter, Details, Interfaces, Login, Port, Problem, Profile};
use snmp2::{Error, Oid, Pdu, SyncSession, Value, v3};
use std::time::{Duration, Instant};
pub use table::Poll;

fn error(e: Error) -> Problem {
    match e {
        Error::Send => Problem::Transport,
        Error::Receive => Problem::Timeout,
        Error::AuthUpdated
        | Error::AuthFailure(
            v3::AuthErrorKind::EngineIdMismatch
            | v3::AuthErrorKind::EngineTimeMismatch
            | v3::AuthErrorKind::EngineBootsMismatch,
        ) => Problem::Engine,
        Error::AuthFailure(_) | Error::Crypto(_) => Problem::Authentication,
        _ => Problem::Format,
    }
}

fn status(response: &Pdu<'_>) -> Result<(), Problem> {
    match response.error_status {
        0 => Ok(()),
        2 => Err(Problem::Missing),
        6 | 16 => Err(Problem::Denied),
        _ => Err(Problem::Format),
    }
}

fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[derive(Clone, Copy)]
enum Column {
    Uptime,
    If(u64),
    IfX(u64),
}

impl Column {
    fn oid(self, index: u32) -> Result<Oid<'static>, Problem> {
        let i = u64::from(index);
        match self {
            Self::Uptime => Oid::from(&[1, 3, 6, 1, 2, 1, 1, 3, 0]),
            Self::If(c) => Oid::from(&[1, 3, 6, 1, 2, 1, 2, 2, 1, c, i]),
            Self::IfX(c) => Oid::from(&[1, 3, 6, 1, 2, 1, 31, 1, 1, 1, c, i]),
        }
        .map_err(|_| Problem::Format)
    }
}

use Column::{If, IfX, Uptime};
const FIELDS: [Column; 23] = [
    Uptime,
    If(2),
    If(5),
    If(7),
    If(8),
    If(9),
    If(10),
    If(13),
    If(14),
    If(16),
    If(19),
    If(20),
    IfX(1),
    IfX(6),
    IfX(10),
    IfX(15),
    IfX(18),
    IfX(19),
    If(1),
    If(3),
    If(4),
    If(6),
    IfX(17),
];

// The SNMP library lends out its receive buffer until the next request.
// Own the few scalar types we need so a row can span multiple responses.
enum Cell {
    Integer(i64),
    Unsigned32(u32),
    Counter32(u32),
    Counter64(u64),
    Timeticks(u32),
    OctetString(Vec<u8>),
    Missing,
}

impl From<Value<'_>> for Cell {
    fn from(value: Value<'_>) -> Self {
        match value {
            Value::Integer(v) => Self::Integer(v),
            Value::Unsigned32(v) => Self::Unsigned32(v),
            Value::Counter32(v) => Self::Counter32(v),
            Value::Counter64(v) => Self::Counter64(v),
            Value::Timeticks(v) => Self::Timeticks(v),
            Value::OctetString(bytes) => Self::OctetString(bytes.to_vec()),
            _ => Self::Missing,
        }
    }
}

fn decode(index: u32, values: Vec<Cell>) -> Result<Port, Problem> {
    let [
        uptime,
        description,
        speed,
        admin,
        oper,
        last_change,
        rx,
        rx_drop,
        rx_err,
        tx,
        tx_drop,
        tx_err,
        name,
        rx64,
        tx64,
        high_speed,
        alias,
        discontinuity,
        ifindex,
        kind,
        mtu,
        mac,
        connector,
    ] = values.as_slice()
    else {
        return Err(Problem::Format);
    };
    let text = |v: &Cell| {
        if let Cell::OctetString(b) = v {
            clean(b)
        } else {
            String::new()
        }
    };
    let ticks = |v: &Cell| {
        if let Cell::Timeticks(t) = v {
            Some(*t)
        } else {
            None
        }
    };
    let integer = |v: &Cell| {
        if let Cell::Integer(n) = v {
            Some(*n)
        } else {
            None
        }
    };
    let count = |v: &Cell| {
        if let Cell::Counter32(n) = v {
            Some(*n)
        } else {
            None
        }
    };
    let octets = |hc: &Cell, low: &Cell| {
        if let Cell::Counter64(n) = hc {
            Some(Counter::High(*n))
        } else {
            count(low).map(Counter::Low)
        }
    };
    let name = text(name);
    let description = text(description);
    if integer(ifindex).is_some_and(|v| v != i64::from(index)) {
        return Err(Problem::Format);
    }
    if name.is_empty() && description.is_empty() && integer(ifindex).is_none() {
        return Err(Problem::Missing);
    }
    let positive = |v: &Cell| u32::try_from(integer(v)?).ok().filter(|&n| n > 0);
    let details = Details {
        kind: positive(kind),
        mtu: positive(mtu),
        mac: match mac {
            Cell::OctetString(b) => <[u8; 6]>::try_from(b.as_slice())
                .ok()
                .filter(|m| *m != [0; 6] && m[0] & 1 == 0),
            _ => None,
        },
        connector: match integer(connector) {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        },
        ..Default::default()
    };
    let speed = match (speed, high_speed) {
        (_, Cell::Unsigned32(mbps)) if *mbps >= 4295 => Some(u64::from(*mbps) * 1_000_000),
        (Cell::Unsigned32(bits), _) if (1..u32::MAX).contains(bits) => Some(u64::from(*bits)),
        (_, Cell::Unsigned32(mbps)) if *mbps > 0 => Some(u64::from(*mbps) * 1_000_000),
        _ => None,
    };
    Ok(Port {
        details,
        index,
        name,
        description,
        alias: text(alias),
        admin: integer(admin),
        oper: integer(oper),
        speed,
        at: Instant::now(),
        uptime: ticks(uptime),
        last_change: ticks(last_change),
        discontinuity: ticks(discontinuity),
        octets: [octets(rx64, rx), octets(tx64, tx)],
        errors: [count(rx_err), count(tx_err)],
        discards: [count(rx_drop), count(tx_drop)],
    })
}

pub struct Session {
    client: Box<SyncSession>,
    profile: Profile,
    batch: usize,
}

impl Session {
    pub fn open(form: &Login) -> Result<Self, Problem> {
        let addr = form.endpoint()?;
        let (auth_protocol, privacy) = match form.profile {
            Profile::Standard => (v3::AuthProtocol::Sha256, &form.privacy),
            Profile::UniFi => (v3::AuthProtocol::Sha1, &form.auth),
        };
        let security = v3::Security::new(form.username.as_bytes(), form.auth.as_bytes())
            .with_auth_protocol(auth_protocol)
            .with_auth(v3::Auth::AuthPriv {
                cipher: v3::Cipher::Aes128,
                privacy_password: privacy.as_bytes().to_vec(),
            });
        let request_id = (getrandom::u32().map_err(|_| Problem::Transport)? >> 2) as i32;
        let mut session = Box::new(
            SyncSession::new_v3(addr, Some(Duration::from_secs(2)), request_id, security)
                .map_err(|_| Problem::Transport)?,
        );
        session.init().map_err(error)?;
        Ok(Self {
            client: session,
            profile: form.profile,
            batch: FIELDS.len(),
        })
    }

    // The forwarding table lookup is limited to the chosen local MAC.
    // A bridge port number can differ from the corresponding ifIndex.
    fn bridge_values(&mut self, oids: &[Oid<'static>]) -> Result<Vec<u32>, Problem> {
        let refs = oids.iter().collect::<Vec<_>>();
        let response = match self.client.get_many(&refs) {
            Err(Error::AuthUpdated) => self.client.get_many(&refs).map_err(error)?,
            other => other.map_err(error)?,
        };
        status(&response).map_err(|e| {
            if matches!(e, Problem::Missing | Problem::Denied) {
                Problem::NotLearned
            } else {
                e
            }
        })?;
        let mut numbers = Vec::with_capacity(oids.len());
        for (oid, value) in response.varbinds {
            if oids.get(numbers.len()) != Some(&oid) {
                return Err(Problem::Format);
            }
            match value {
                Value::Integer(n) if (1..=i64::from(i32::MAX)).contains(&n) => {
                    numbers.push(n as u32)
                }
                Value::Unsigned32(n) if n > 0 => numbers.push(n),
                Value::NoSuchObject
                | Value::NoSuchInstance
                | Value::Integer(0)
                | Value::Unsigned32(0) => {
                    return Err(Problem::NotLearned);
                }
                _ => return Err(Problem::Format),
            }
        }
        if numbers.len() != oids.len() {
            return Err(Problem::Format);
        }
        Ok(numbers)
    }

    fn forwarding_db(&mut self, vlan: Option<u16>) -> Result<Option<u32>, Problem> {
        let Some(id) = vlan else { return Ok(None) };
        if !(1..=4094).contains(&id) {
            return Err(Problem::Vlan);
        }
        // dot1qVlanFdbId with TimeFilter 0. The FDB index may be shared
        // between VLANs and need not be numerically equal to a VID.
        let oid = Oid::from(&[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 2, 1, 3, 0, u64::from(id)])
            .map_err(|_| Problem::Format)?;
        Ok(Some(self.bridge_values(&[oid])?[0]))
    }

    pub fn learned_port(
        &mut self,
        mac: [u8; 6],
        vlan: Option<u16>,
        current: impl Fn() -> bool,
    ) -> Result<Interfaces, Problem> {
        if !current() {
            return Err(Problem::Changed);
        }
        if mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(Problem::NotLearned);
        }
        let fdb = self.forwarding_db(vlan)?;
        if !current() {
            return Err(Problem::Changed);
        }
        let entry = |column| {
            let mut parts = match fdb {
                Some(id) => vec![1, 3, 6, 1, 2, 1, 17, 7, 1, 2, 2, 1, column, u64::from(id)],
                None => vec![1, 3, 6, 1, 2, 1, 17, 4, 3, 1, column],
            };
            parts.extend(mac.map(u64::from));
            Oid::from(&parts).map_err(|_| Problem::Format)
        };
        let keys = [entry(2)?, entry(3)?];
        let mapping = self.bridge_values(&keys)?;
        // dot1dTpFdbStatus must be learned(3). Static, self and invalid
        // entries do not establish that traffic arrived on this port.
        if mapping[1] != 3 || mapping[0] > 65535 {
            return Err(Problem::NotLearned);
        }
        if !current() {
            return Err(Problem::Changed);
        }
        let base = Oid::from(&[1, 3, 6, 1, 2, 1, 17, 1, 4, 1, 2, u64::from(mapping[0])])
            .map_err(|_| Problem::Format)?;
        let index = self.bridge_values(std::slice::from_ref(&base))?[0];
        if index > i32::MAX as u32 {
            return Err(Problem::Format);
        }
        if !current() {
            return Err(Problem::Changed);
        }
        // Read VLAN and LAG membership before publishing the match. A MAC
        // can move while a switch is answering the optional table requests.
        let mut snapshot = self.poll(&[index], &current)?;
        let port = snapshot.ports.pop().ok_or(Problem::Missing)?.1?;
        if !current()
            || self.forwarding_db(vlan)? != fdb
            || self.bridge_values(&keys)? != mapping
            || self.bridge_values(&[base])?[0] != index
            || !current()
        {
            return Err(Problem::Changed);
        }
        if let Some(id) = vlan
            && port.details.vlans.complete
            && !port.details.vlans.contains(id)
        {
            return Err(Problem::NotLearned);
        }
        let label = port.label().to_owned();
        Ok(Interfaces {
            ports: vec![(index, label)],
            capped: false,
            learned: Some(Box::new(port)),
        })
    }

    #[cfg(test)]
    pub fn read(&mut self, index: u32) -> Result<Port, Problem> {
        self.read_sized(index, self.batch, || Ok(()))
    }

    pub(super) fn read_sized(
        &mut self,
        index: u32,
        max: usize,
        check: impl Fn() -> Result<(), Problem>,
    ) -> Result<Port, Problem> {
        let mut batch = max.clamp(1, FIELDS.len());
        let oids = FIELDS
            .iter()
            .map(|f| f.oid(index))
            .collect::<Result<Vec<_>, _>>()?;
        let mut values = Vec::with_capacity(oids.len());
        while values.len() < oids.len() {
            check()?;
            let start = values.len();
            let end = (start + batch).min(oids.len());
            let refs = oids[start..end].iter().collect::<Vec<_>>();
            let response = match self.client.get_many(&refs) {
                Err(Error::AuthUpdated) => self.client.get_many(&refs).map_err(error)?,
                other => other.map_err(error)?,
            };
            if response.error_status == 1 && refs.len() > 1 {
                // Remember the smaller request size for the rest of this session.
                batch = refs.len() / 2;
                self.batch = batch;
                continue;
            }
            status(&response)?;
            for (oid, value) in response.varbinds {
                if values.len() == end || oids.get(values.len()) != Some(&oid) {
                    return Err(Problem::Format);
                }
                values.push(Cell::from(value));
            }
            if values.len() != end {
                return Err(Problem::Format);
            }
        }
        decode(index, values)
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    #[test]
    fn different_engine_does_not_blame_the_password() {
        assert_eq!(
            error(Error::AuthFailure(v3::AuthErrorKind::EngineIdMismatch)),
            Problem::Engine
        );
        assert_eq!(
            error(Error::AuthFailure(v3::AuthErrorKind::EngineTimeMismatch)),
            Problem::Engine
        );
        assert_eq!(
            error(Error::AuthFailure(v3::AuthErrorKind::SignatureMismatch)),
            Problem::Authentication
        );
    }
}
