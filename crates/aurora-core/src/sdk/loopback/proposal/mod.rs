//! Opt-in, one-use v2 PROPOSAL transport. Not a model or command endpoint.
//! Domain-separated HMAC proof and one-shot AES-GCM keys reuse SDK v1 PairCode,
//! OS randomness and socket checks; v1 wire/enums/listener remain unchanged.
use super::{bad, expired, wire, PairCode, Ticket};
use crate::conversation_v2::{self, MAX_INPUT_BYTES};
use ring::aead;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::{timeout_at, Instant},
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

mod session;
pub use session::{Event, PrivateDisplay, Session};

/// The exact text eligible for either one-shot local transfer direction.
pub fn valid_transfer_text(text: &str) -> bool {
    conversation_v2::valid_text(text)
}

/// One scenario lookup key, never free-form instructions or an action list.
/// The receiver additionally requires a unique exact normalized local catalog name.
pub const MAX_APPEARANCE_NAME_BYTES: usize = 192;
pub const MAX_APPEARANCE_NAME_UNITS: usize = 128;
pub fn valid_appearance_name(name: &str) -> bool {
    name.len() <= MAX_APPEARANCE_NAME_BYTES
        && name.encode_utf16().count() <= MAX_APPEARANCE_NAME_UNITS
        && !name.contains('\n')
        && conversation_v2::valid_text(name)
        // Conservative additional Cf exclusions (Unicode 15 + reserved extension
        // ranges of Egyptian format controls). The .NET receiver independently
        // refuses every Format/Control/LineSeparator/ParagraphSeparator category.
        && name.chars().all(|c| !matches!(u32::from(c),
            0x0600..=0x0605 | 0x06dd | 0x070f | 0x0890..=0x0891 | 0x08e2 |
            0xfff9..=0xfffb | 0x110bd | 0x110cd | 0x13430..=0x1345f |
            0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0001 | 0xe0020..=0xe007f))
}

/// An independently typed local workflow lookup key, never steps or arguments.
pub const MAX_WORKFLOW_PHRASE_BYTES: usize = 144;
pub const MAX_WORKFLOW_PHRASE_UNITS: usize = 48;
pub fn valid_workflow_phrase(phrase: &str) -> bool {
    phrase.len() <= MAX_WORKFLOW_PHRASE_BYTES
        && phrase.encode_utf16().count() <= MAX_WORKFLOW_PHRASE_UNITS
        && valid_appearance_name(phrase)
}

const VERSION: u8 = 2;
const CAPABILITY: u8 = 1; // deliver a text proposal, never authorize inference
const REPLY_CAPABILITY: u8 = 2; // receive exactly one pre-existing text, never inference
const APPEARANCE_CAPABILITY: u8 = 3; // one typed named-appearance preview offer, never apply
const APPEARANCE_PREVIEW_KIND: u8 = 1;
const WORKFLOW_CAPABILITY: u8 = 4;
const WORKFLOW_REVIEW_KIND: u8 = 2;
const HELLO: u8 = 1;
const CHALLENGE: u8 = 2;
const PROOF: u8 = 3;
const TICKET: u8 = 4;
const GRANT: u8 = 5;
const OFFER: u8 = 6;
const RECEIPT: u8 = 7;
const TAG_BYTES: usize = 16;
const PAIR_TTL: Duration = Duration::from_secs(90);
const IO: Duration = Duration::from_secs(3);
const DOMAIN: &[u8] = b"AURORA-LOCAL-PROPOSAL";

/// Construct only in response to a local owner's explicit UI action.
/// Dropping closes the only listener. No discovery, LAN or reconnect.
pub struct Host {
    listener: TcpListener,
    code: PairCode,
    until: Instant,
}
pub struct Received {
    text: Zeroizing<String>,
    deadline: std::time::Instant,
}
impl Received {
    pub fn valid_for(&self) -> Duration {
        self.deadline
            .saturating_duration_since(std::time::Instant::now())
    }
    /// A delayed UI can never consume expired proposal text.
    pub fn text(&self) -> Option<&str> {
        (!self.valid_for().is_zero()).then_some(self.text.as_str())
    }
}
impl Host {
    pub async fn bind() -> io::Result<Self> {
        let code = PairCode(Zeroizing::new(wire::random()?));
        let listener = TcpListener::bind((wire::LOCAL, 0)).await?;
        Ok(Self {
            listener,
            code,
            until: Instant::now() + PAIR_TTL,
        })
    }
    pub fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }
    /// Ephemeral private owner UI only. Never log, persist or automatically copy.
    pub fn private_display(&self) -> Zeroizing<String> {
        self.code.display_once()
    }
    /// Separate permission to receive one proposal; NOT permission to send to a model.
    /// The caller must present the exact Received text to its usual consent UI.
    pub async fn receive(
        self,
        allowed: oneshot::Receiver<Ticket>,
        cancel: CancellationToken,
        pending: impl FnOnce(Ticket),
    ) -> io::Result<Received> {
        let (mut socket, keys, until) = self
            .authorize(CAPABILITY, allowed, &cancel, pending)
            .await?;
        macro_rules! guard {
            ($d:expr,$f:expr) => {
                tokio::select! { biased;
                    _=cancel.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                    r=timeout_at($d,$f)=>r.map_err(|_|expired())??
                }
            };
        }
        let mut cipher = guard!(
            until.min(Instant::now() + IO),
            read(
                &mut socket,
                OFFER,
                TAG_BYTES + 1,
                TAG_BYTES + MAX_INPUT_BYTES
            )
        );
        let proposal = open(&keys.offer, &keys.transcript(OFFER), &mut cipher)?;
        let text = std::str::from_utf8(proposal).map_err(|_| bad())?;
        if !conversation_v2::valid_text(text) {
            return Err(bad());
        }
        let received = Received {
            text: Zeroizing::new(text.to_owned()),
            deadline: std::time::Instant::now() + Duration::from_secs(60),
        };
        // Receipt means accepted by the local proposal transport only; never "sent to ChatGPT".
        let receipt_aad = keys.transcript(RECEIPT);
        guard!(
            until.min(Instant::now() + IO),
            seal_write(&mut socket, RECEIPT, &keys.receipt, &receipt_aad, &[1])
        );
        if cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if Instant::now() >= until {
            return Err(expired());
        }
        Ok(received)
    }
    /// Send only the immutable text supplied by an explicit local owner action.
    /// No access to conversation history, model, accounts, voice or application state.
    async fn send(
        self,
        text: Zeroizing<String>,
        allowed: oneshot::Receiver<Ticket>,
        cancel: CancellationToken,
        pending: impl FnOnce(Ticket),
    ) -> io::Result<()> {
        if !conversation_v2::valid_text(&text) {
            return Err(bad());
        }
        self.send_payload(REPLY_CAPABILITY, text.as_bytes(), allowed, cancel, pending)
            .await
    }

    async fn send_appearance(
        self,
        name: Zeroizing<String>,
        allowed: oneshot::Receiver<Ticket>,
        cancel: CancellationToken,
        pending: impl FnOnce(Ticket),
    ) -> io::Result<()> {
        if !valid_appearance_name(&name) {
            return Err(bad());
        }
        let mut payload = Zeroizing::new(Vec::with_capacity(name.len() + 1));
        payload.push(APPEARANCE_PREVIEW_KIND);
        payload.extend_from_slice(name.as_bytes());
        self.send_payload(APPEARANCE_CAPABILITY, &payload, allowed, cancel, pending)
            .await
    }

    async fn send_workflow(
        self,
        phrase: Zeroizing<String>,
        allowed: oneshot::Receiver<Ticket>,
        cancel: CancellationToken,
        pending: impl FnOnce(Ticket),
    ) -> io::Result<()> {
        if !valid_workflow_phrase(&phrase) {
            return Err(bad());
        }
        let mut payload = Zeroizing::new(Vec::with_capacity(phrase.len() + 1));
        payload.push(WORKFLOW_REVIEW_KIND);
        payload.extend_from_slice(phrase.as_bytes());
        self.send_payload(WORKFLOW_CAPABILITY, &payload, allowed, cancel, pending)
            .await
    }

    // Exactly one immutable payload supplied by a typed, explicit owner UI action.
    async fn send_payload(
        self,
        capability: u8,
        payload: &[u8],
        allowed: oneshot::Receiver<Ticket>,
        cancel: CancellationToken,
        pending: impl FnOnce(Ticket),
    ) -> io::Result<()> {
        let (mut socket, keys, until) = self
            .authorize(capability, allowed, &cancel, pending)
            .await?;
        macro_rules! guard {
            ($d:expr,$f:expr) => {
                tokio::select! { biased;
                    _=cancel.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                    r=timeout_at($d,$f)=>r.map_err(|_|expired())??
                }
            };
        }
        let offer_aad = keys.transcript(OFFER);
        guard!(
            until.min(Instant::now() + IO),
            seal_write(&mut socket, OFFER, &keys.offer, &offer_aad, payload)
        );
        let mut body = guard!(
            until.min(Instant::now() + IO),
            read(&mut socket, RECEIPT, TAG_BYTES + 1, TAG_BYTES + 1)
        );
        if open(&keys.receipt, &keys.transcript(RECEIPT), &mut body)? != [1] {
            return Err(bad());
        }
        if cancel.is_cancelled() || Instant::now() >= until {
            return Err(expired());
        }
        Ok(())
    }
    async fn authorize(
        self,
        capability: u8,
        allowed: oneshot::Receiver<Ticket>,
        cancel: &CancellationToken,
        pending: impl FnOnce(Ticket),
    ) -> io::Result<(TcpStream, Keys, Instant)> {
        let Self {
            listener,
            code,
            until,
        } = self;
        macro_rules! guard {
            ($d:expr,$f:expr) => {
                tokio::select! { biased;
                    _=cancel.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                    r=timeout_at($d,$f)=>r.map_err(|_|expired())??
                }
            };
        }
        let (mut socket, _) = guard!(until, listener.accept());
        drop(listener); // one admitted connection, regardless of outcome
        let keys = guard!(
            until.min(Instant::now() + IO),
            authenticate(&mut socket, &code, capability)
        );
        drop(code);
        pending(keys.ticket);
        let mut probe = [0u8; 1];
        // Never allow pipelined text, unapproved inbound data or disconnected peer.
        tokio::select! { biased;
            _=cancel.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
            _=tokio::time::sleep_until(until)=>return Err(expired()),
            _=socket.peek(&mut probe)=>return Err(bad()),
            c=allowed=>if c.ok()!=Some(keys.ticket){return Err(io::ErrorKind::PermissionDenied.into())}
        }
        if Instant::now() >= until {
            return Err(expired());
        }
        let grant_aad = keys.transcript(GRANT);
        guard!(
            until.min(Instant::now() + IO),
            seal_write(&mut socket, GRANT, &keys.grant, &grant_aad, &[1])
        );
        Ok((socket, keys, until))
    }
}

/// Fixed secret-independent transcript: version, role, capability, exact ports and fresh nonces.
fn transcript(
    capability: u8,
    role: u8,
    ports: (u16, u16),
    client: &[u8; 16],
    host: &[u8; 16],
) -> Vec<u8> {
    let mut v = match capability {
        REPLY_CAPABILITY => b"AURORA-LOCAL-REPLY".to_vec(),
        APPEARANCE_CAPABILITY => b"AURORA-LOCAL-APPEARANCE-PREVIEW".to_vec(),
        WORKFLOW_CAPABILITY => b"AURORA-LOCAL-WORKFLOW-REVIEW".to_vec(),
        _ => DOMAIN.to_vec(),
    };
    v.extend_from_slice(&[VERSION, role, capability]);
    v.extend_from_slice(&ports.0.to_be_bytes());
    v.extend_from_slice(&ports.1.to_be_bytes());
    v.extend_from_slice(client);
    v.extend_from_slice(host);
    v
}
struct Keys {
    capability: u8,
    ports: (u16, u16),
    client: [u8; 16],
    host: [u8; 16],
    ticket: Ticket,
    grant: aead::LessSafeKey,
    offer: aead::LessSafeKey,
    receipt: aead::LessSafeKey,
}
impl Keys {
    fn new(
        secret: &PairCode,
        capability: u8,
        ports: (u16, u16),
        client: [u8; 16],
        host: [u8; 16],
    ) -> io::Result<Self> {
        let proof = wire::tag(
            secret,
            &transcript(capability, TICKET, ports, &client, &host),
        );
        let ticket = Ticket(proof.as_ref()[..4].try_into().map_err(|_| bad())?);
        let key = |op| {
            let derived = wire::tag(
                secret,
                &transcript(capability, 0x80 | op, ports, &client, &host),
            );
            // Exactly one AEAD record per role/key. Unique transcript (fresh peer and host
            // nonces) and distinct KDF role; constant nonce is never reused under a key.
            aead::UnboundKey::new(&aead::AES_256_GCM, derived.as_ref())
                .map(aead::LessSafeKey::new)
                .map_err(|_| bad())
        };
        Ok(Self {
            capability,
            ports,
            client,
            host,
            ticket,
            grant: key(GRANT)?,
            offer: key(OFFER)?,
            receipt: key(RECEIPT)?,
        })
    }
    fn transcript(&self, role: u8) -> Vec<u8> {
        transcript(self.capability, role, self.ports, &self.client, &self.host)
    }
}
async fn authenticate(socket: &mut TcpStream, code: &PairCode, capability: u8) -> io::Result<Keys> {
    let p = wire::ports(socket, true)?;
    let hello = read(socket, HELLO, 17, 17).await?;
    if hello[0] != capability {
        return Err(bad());
    }
    let client = hello[1..].try_into().map_err(|_| bad())?;
    let host = wire::random()?;
    let mut challenge = Vec::from(host);
    challenge.extend_from_slice(
        wire::tag(code, &transcript(capability, CHALLENGE, p, &client, &host)).as_ref(),
    );
    write(socket, CHALLENGE, &challenge).await?;
    let proof = read(socket, PROOF, 32, 32).await?;
    wire::verify(
        code,
        &transcript(capability, PROOF, p, &client, &host),
        &proof,
    )?;
    Keys::new(code, capability, p, client, host)
}
async fn write(socket: &mut TcpStream, op: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_INPUT_BYTES + TAG_BYTES {
        return Err(bad());
    }
    let mut frame = Zeroizing::new(Vec::with_capacity(payload.len() + 4));
    frame.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    frame.extend_from_slice(&[VERSION, op]);
    frame.extend_from_slice(payload);
    socket.write_all(&frame).await
}
async fn read(
    socket: &mut TcpStream,
    op: u8,
    min: usize,
    max: usize,
) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut header = [0u8; 4];
    socket.read_exact(&mut header).await?;
    let size = usize::from(u16::from_be_bytes([header[0], header[1]]));
    if !(min + 2..=max + 2).contains(&size) || header[2] != VERSION || header[3] != op {
        return Err(bad());
    }
    let mut data = Zeroizing::new(vec![0u8; size - 2]);
    socket.read_exact(&mut data).await?;
    Ok(data)
}
async fn seal_write(
    socket: &mut TcpStream,
    op: u8,
    key: &aead::LessSafeKey,
    aad: &[u8],
    text: &[u8],
) -> io::Result<()> {
    let mut body = Zeroizing::new(text.to_vec());
    // Do not call twice with the same role/key. All call sites have one linear send.
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key([0; 12]),
        aead::Aad::from(aad),
        &mut *body,
    )
    .map_err(|_| bad())?;
    write(socket, op, &body).await
}
fn open<'a>(key: &aead::LessSafeKey, aad: &[u8], body: &'a mut [u8]) -> io::Result<&'a [u8]> {
    key.open_in_place(
        aead::Nonce::assume_unique_for_key([0; 12]),
        aead::Aad::from(aad),
        body,
    )
    .map(|p| &*p)
    .map_err(|_| bad())
}
#[cfg(test)]
mod tests;
