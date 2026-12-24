use super::{wire::*, *};
use tokio::{
    net::TcpStream,
    time::{timeout, timeout_at, Instant},
};
use zeroize::Zeroizing;

pub struct PendingClient {
    socket: TcpStream,
    scope: Scope,
    reference: Ticket,
    until: Instant,
}
pub struct Client {
    socket: Option<TcpStream>,
    grant: Zeroizing<[u8; 16]>,
    scope: Scope,
    seq: u8,
    until: Instant,
}
impl PendingClient {
    /// IPv4 loopback only, numeric port only. No DNS, proxy or reconnect.
    pub async fn pair(port: u16, code: PairCode, scope: Scope) -> io::Result<Self> {
        if port == 0 {
            return Err(bad());
        }
        let until = Instant::now() + PAIR_TTL;
        timeout(IO, async {
            let mut socket = TcpStream::connect((LOCAL, port)).await?;
            let p = ports(&socket, false)?;
            let c = random::<16>()?;
            let mut hello = vec![scope as u8];
            hello.extend_from_slice(&c);
            write(&mut socket, HELLO, &hello).await?;
            let response = read(&mut socket, CHALLENGE).await?;
            if response.len() != 48 {
                return Err(bad());
            }
            let h = response[..16].try_into().map_err(|_| bad())?;
            verify(
                &code,
                &transcript(CHALLENGE, p, scope, &c, h),
                &response[16..],
            )?;
            let proof = tag(&code, &transcript(PROOF, p, scope, &c, h));
            write(&mut socket, PROOF, proof.as_ref()).await?;
            let reference = Ticket(
                read(&mut socket, PENDING)
                    .await?
                    .as_slice()
                    .try_into()
                    .map_err(|_| bad())?,
            );
            Ok(Self {
                socket,
                scope,
                reference,
                until,
            })
        })
        .await
        .map_err(|_| expired())?
    }
    pub fn reference(&self) -> Ticket {
        self.reference
    }
    pub async fn approved(mut self) -> io::Result<Client> {
        let grant = timeout_at(self.until, read(&mut self.socket, GRANT))
            .await
            .map_err(|_| expired())??;
        Ok(Client {
            socket: Some(self.socket),
            grant: Zeroizing::new(grant.as_slice().try_into().map_err(|_| bad())?),
            scope: self.scope,
            seq: 0,
            until: Instant::now() + LEASE_TTL,
        })
    }
}
impl Client {
    /// Any ambiguous error or caller cancellation consumes the socket; no background retries.
    pub async fn call(&mut self, op: Op) -> io::Result<Reply> {
        let mut s = self.socket.take().ok_or_else(bad)?;
        if self.seq >= MAX_CALLS || Instant::now() >= self.until {
            return Err(expired());
        }
        let seq = self.seq + 1;
        let reply = timeout_at(self.until.min(Instant::now() + IO), async {
            let mut body = Zeroizing::new(self.grant.to_vec());
            body.extend_from_slice(&[seq, op as u8]);
            write(&mut s, CALL, &body).await?;
            let rec = read(&mut s, RECEIPT).await?;
            if !rec.starts_with(&[seq, op as u8]) {
                return Err(bad());
            }
            match (&rec[2..], op) {
                ([], Op::Ping) => Ok(Reply::Pong),
                ([scope, left, snap], Op::Status)
                    if *scope == self.scope as u8
                        && *left == MAX_CALLS - seq
                        && *snap <= 1
                        && (*snap == 0 || self.scope == Scope::SnapshotOnce) =>
                {
                    Ok(Reply::Status {
                        scope: self.scope,
                        remaining: *left,
                        snapshot_available: *snap == 1,
                    })
                }
                (b, Op::Snapshot) if self.scope == Scope::SnapshotOnce => {
                    Ok(Reply::Snapshot(Aggregate::decode(b)?))
                }
                _ => Err(bad()),
            }
        })
        .await
        .map_err(|_| expired())??;
        self.seq = seq;
        if seq < MAX_CALLS {
            self.socket = Some(s);
        }
        Ok(reply)
    }
}
