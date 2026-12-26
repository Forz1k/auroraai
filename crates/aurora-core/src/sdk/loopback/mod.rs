//! Explicit single-connection loopback SDK. This module has no links to model routes or Connector.
mod client;
pub mod console;
pub mod proposal;
mod server;
mod wire;
pub use client::{Client, PendingClient};
pub use server::Host;
use std::{io, time::Duration};
use zeroize::Zeroizing;

const PAIR_TTL: Duration = Duration::from_secs(90);
const LEASE_TTL: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(30);
const IO: Duration = Duration::from_secs(3);
const GAP: Duration = Duration::from_millis(150);
const MAX_CALLS: u8 = 16;

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "SDK protocol or scope rejected")
}
fn expired() -> io::Error {
    io::ErrorKind::TimedOut.into()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Scope {
    Basic = 1,
    SnapshotOnce = 3,
}
impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => "ping, status",
            Self::SnapshotOnce => "ping, status, один снимок CPU/RAM всей Windows",
        }
    }
}

/// Single-use pairing material; intentionally no Debug, Display, Clone or Serialize.
pub struct PairCode(Zeroizing<[u8; 16]>);
impl PairCode {
    pub fn parse(s: &str) -> io::Result<Self> {
        Ok(Self(wire::unhex(s)?))
    }
    /// Only for a private interactive host display; never pass in argv or a log.
    pub fn display_once(&self) -> Zeroizing<String> {
        wire::hex(&self.0[..])
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket([u8; 4]); // human confirmation reference; not the secret or grant
impl Ticket {
    pub fn label(self) -> String {
        wire::hex(&self.0).to_string()
    }
    pub fn parse(s: &str) -> io::Result<Self> {
        Ok(Self(*wire::unhex(s)?))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Allow(Ticket),
    Revoke,
    Stop,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Pending(Ticket),
    Granted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Stopped,
    Revoked,
    Closed,
    Spent,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Op {
    Ping = 1,
    Status = 2,
    Snapshot = 3,
}
impl TryFrom<u8> for Op {
    type Error = io::Error;
    fn try_from(v: u8) -> io::Result<Self> {
        match v {
            1 => Ok(Self::Ping),
            2 => Ok(Self::Status),
            3 => Ok(Self::Snapshot),
            _ => Err(bad()),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Aggregate {
    pub cpu_basis_points: Option<u16>,
    pub physical_used_total_bytes: Option<(u64, u64)>,
}
impl Aggregate {
    pub(super) async fn capture() -> Self {
        #[cfg(windows)]
        {
            use crate::local::game::{aggregate_cpu_ticks, cpu_between};
            let before = aggregate_cpu_ticks();
            tokio::time::sleep(Duration::from_millis(250)).await;
            let cpu_basis_points = cpu_between(before, aggregate_cpu_ticks());
            let physical_used_total_bytes = crate::physical_memory().ok().and_then(|m| {
                (m.ullTotalPhys != 0)
                    .then_some((m.ullTotalPhys.checked_sub(m.ullAvailPhys)?, m.ullTotalPhys))
            });
            Self {
                cpu_basis_points,
                physical_used_total_bytes,
            }
        }
        #[cfg(not(windows))]
        {
            Self {
                cpu_basis_points: None,
                physical_used_total_bytes: None,
            }
        }
    }
    fn encode(self) -> [u8; 19] {
        let mut b = [0; 19];
        if let Some(cpu) = self.cpu_basis_points {
            b[0] |= 1;
            b[1..3].copy_from_slice(&cpu.to_be_bytes());
        }
        if let Some((u, t)) = self.physical_used_total_bytes {
            b[0] |= 2;
            b[3..11].copy_from_slice(&u.to_be_bytes());
            b[11..].copy_from_slice(&t.to_be_bytes());
        }
        b
    }
    fn decode(b: &[u8]) -> io::Result<Self> {
        if b.len() != 19 || b[0] & !3 != 0 {
            return Err(bad());
        }
        let cpu = u16::from_be_bytes(b[1..3].try_into().map_err(|_| bad())?);
        let u = u64::from_be_bytes(b[3..11].try_into().map_err(|_| bad())?);
        let t = u64::from_be_bytes(b[11..].try_into().map_err(|_| bad())?);
        if cpu > 10_000
            || b[0] & 1 == 0 && cpu != 0
            || b[0] & 2 == 0 && (u != 0 || t != 0)
            || b[0] & 2 != 0 && (t == 0 || u > t)
        {
            return Err(bad());
        }
        Ok(Self {
            cpu_basis_points: (b[0] & 1 != 0).then_some(cpu),
            physical_used_total_bytes: (b[0] & 2 != 0).then_some((u, t)),
        })
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Pong,
    Status {
        scope: Scope,
        remaining: u8,
        snapshot_available: bool,
    },
    Snapshot(Aggregate),
}

#[cfg(test)]
mod tests;
