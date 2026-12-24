use super::{wire::*, *};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{timeout_at, Instant},
};
use zeroize::Zeroizing;

pub struct Host {
    listener: TcpListener,
    key: PairCode,
    scope: Scope,
    pair_until: Instant,
}
impl Host {
    /// No public bind address option. One admitted socket consumes this host, even on failure.
    pub async fn bind(scope: Scope) -> io::Result<Self> {
        let key = PairCode(Zeroizing::new(random()?));
        let listener = TcpListener::bind((LOCAL, 0)).await?;
        Ok(Self {
            listener,
            key,
            scope,
            pair_until: Instant::now() + PAIR_TTL,
        })
    }
    pub fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }
    pub fn private_display(&self) -> Zeroizing<String> {
        self.key.display_once()
    }
    pub async fn run(
        self,
        mut rx: mpsc::Receiver<Control>,
        mut notice: impl FnMut(Notice),
    ) -> io::Result<End> {
        let Self {
            listener,
            key,
            scope,
            pair_until,
        } = self;
        macro_rules! guarded {
            ($deadline:expr,$f:expr) => {
                tokio::select! {biased;
                    c=rx.recv()=>return control_end(c),
                    r=timeout_at($deadline,$f)=>r.map_err(|_|expired())??
                }
            };
        }
        let (mut s, _) = guarded!(pair_until, listener.accept());
        drop(listener); // no reconnect, second session, automatic re-pair, or persistent port
        let reference = guarded!(
            pair_until.min(Instant::now() + IO),
            prove(&mut s, &key, scope)
        );
        drop(key);
        notice(Notice::Pending(reference));
        // No pipelined application messages before consent, and no BUSY loop on disconnect.
        let mut probe = [0u8; 1];
        tokio::select! {biased;
            c=rx.recv()=>match c{Some(Control::Allow(t)) if t==reference=>(),other=>return control_end(other)},
            _=tokio::time::sleep_until(pair_until)=>return Err(expired()),
            _=s.peek(&mut probe)=>return Err(bad())
        }
        if Instant::now() >= pair_until {
            return Err(expired());
        }
        let grant = Zeroizing::new(random::<16>()?);
        guarded!(
            pair_until.min(Instant::now() + IO),
            write(&mut s, GRANT, &grant[..])
        );
        notice(Notice::Granted);
        let until = Instant::now() + LEASE_TTL;
        let mut state = Budget::new(scope);
        loop {
            let mut first = [0u8; 1];
            if guarded!(until.min(Instant::now() + IDLE), s.peek(&mut first)) == 0 {
                return Ok(End::Closed);
            }
            // Idle cannot extend a partial frame: after the first byte the whole
            // request must finish within IO, including length and payload.
            let frame = guarded!(until.min(Instant::now() + IO), read(&mut s, CALL));
            let now = Instant::now();
            let op = state.accept(&frame, &grant, now, until)?;
            let mut out = vec![state.seq, op as u8];
            match op {
                Op::Ping => (),
                Op::Status => out.extend_from_slice(&[
                    scope as u8,
                    MAX_CALLS - state.seq,
                    u8::from(state.can_snapshot),
                ]),
                Op::Snapshot => {
                    let value = guarded!(until.min(now + IO), async {
                        Ok::<_, io::Error>(Aggregate::capture().await)
                    });
                    out.extend_from_slice(&value.encode());
                }
            }
            if Instant::now() >= until {
                return Err(expired());
            }
            guarded!(until.min(Instant::now() + IO), write(&mut s, RECEIPT, &out));
            if state.seq == MAX_CALLS {
                return Ok(End::Spent);
            }
        }
    }
}
fn control_end(control: Option<Control>) -> io::Result<End> {
    match control {
        Some(Control::Revoke) => Ok(End::Revoked),
        Some(Control::Stop) | None => Ok(End::Stopped),
        Some(Control::Allow(_)) => Err(bad()),
    }
}
async fn prove(s: &mut TcpStream, key: &PairCode, scope: Scope) -> io::Result<Ticket> {
    let p = ports(s, true)?;
    let hello = read(s, HELLO).await?;
    if hello.len() != 17 || hello[0] != scope as u8 {
        return Err(bad());
    }
    let client = hello[1..].try_into().map_err(|_| bad())?;
    let host = random::<16>()?;
    let mut challenge = Vec::from(host);
    challenge.extend_from_slice(tag(key, &transcript(CHALLENGE, p, scope, client, &host)).as_ref());
    write(s, CHALLENGE, &challenge).await?;
    let proof = read(s, PROOF).await?;
    verify(key, &transcript(PROOF, p, scope, client, &host), &proof)?;
    let reference = Ticket(random()?);
    write(s, PENDING, &reference.0).await?;
    Ok(reference)
}
struct Budget {
    seq: u8,
    can_snapshot: bool,
    last: Option<Instant>,
}
impl Budget {
    fn new(scope: Scope) -> Self {
        Self {
            seq: 0,
            can_snapshot: scope == Scope::SnapshotOnce,
            last: None,
        }
    }
    fn accept(
        &mut self,
        frame: &[u8],
        grant: &[u8; 16],
        now: Instant,
        until: Instant,
    ) -> io::Result<Op> {
        if now >= until {
            return Err(expired());
        }
        if self.seq >= MAX_CALLS
            || self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < GAP)
            || frame.len() != 18
            || frame[..16] != grant[..]
            || frame[16] != self.seq + 1
        {
            return Err(bad());
        }
        let op = Op::try_from(frame[17])?;
        if op == Op::Snapshot {
            if !self.can_snapshot {
                return Err(bad());
            }
            self.can_snapshot = false;
        }
        self.seq += 1;
        self.last = Some(now);
        Ok(op)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(g: u8, seq: u8, op: u8) -> Vec<u8> {
        let mut a = vec![g; 16];
        a.extend_from_slice(&[seq, op]);
        a
    }
    #[tokio::test]
    async fn expired_pair_code_closes_listener_before_consent() {
        let mut h = Host::bind(Scope::Basic).await.unwrap();
        let port = h.port().unwrap();
        h.pair_until = Instant::now();
        let (_tx, rx) = mpsc::channel(1);
        assert_eq!(
            h.run(rx, |_| panic!()).await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(TcpStream::connect((LOCAL, port)).await.is_err());
    }
    #[test]
    fn grant_sequence_scope_replay_expiry_and_rate_are_enforced_before_collection() {
        let now = Instant::now();
        let until = now + LEASE_TTL;
        let key = [7; 16];
        let mut s = Budget::new(Scope::Basic);
        for f in [
            vec![],
            frame(9, 1, 1),
            frame(7, 2, 1),
            frame(7, 1, 222),
            frame(7, 1, 3),
        ] {
            assert!(s.accept(&f, &key, now, until).is_err());
        }
        assert!(s.accept(&frame(7, 1, 1), &key, until, until).is_err());
        assert_eq!(
            s.accept(&frame(7, 1, 1), &key, now, until).unwrap(),
            Op::Ping
        );
        assert!(s.accept(&frame(7, 1, 1), &key, now + GAP, until).is_err());
        assert!(s.accept(&frame(7, 2, 1), &key, now, until).is_err());
        for seq in 2..=MAX_CALLS {
            assert!(s
                .accept(&frame(7, seq, 1), &key, now + GAP * u32::from(seq), until)
                .is_ok());
        }
        assert!(s
            .accept(&frame(7, 17, 1), &key, now + GAP * 17, until)
            .is_err());
        let mut s = Budget::new(Scope::SnapshotOnce);
        assert!(s.accept(&frame(7, 1, 3), &key, now, until).is_ok());
        assert!(s.accept(&frame(7, 2, 3), &key, now + GAP, until).is_err());
    }
}
