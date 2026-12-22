use super::{bad, Scope};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{io, net::Ipv4Addr};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use zeroize::Zeroizing;

pub(super) const VERSION: u8 = 1;
pub(super) const MAX_FRAME: usize = 80;
pub(super) const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
pub(super) const HELLO: u8 = 1;
pub(super) const CHALLENGE: u8 = 2;
pub(super) const PROOF: u8 = 3;
pub(super) const PENDING: u8 = 4;
pub(super) const GRANT: u8 = 5;
pub(super) const CALL: u8 = 6;
pub(super) const RECEIPT: u8 = 7;

pub(super) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut value = [0; N];
    SystemRandom::new().fill(&mut value).map_err(|_| bad())?;
    Ok(value)
}
pub(super) fn hex(b: &[u8]) -> Zeroizing<String> {
    use std::fmt::Write;
    let mut s = Zeroizing::new(String::with_capacity(2 * b.len()));
    for v in b {
        write!(&mut *s, "{v:02x}").expect("String formatting");
    }
    s
}
pub(super) fn unhex<const N: usize>(s: &str) -> io::Result<Zeroizing<[u8; N]>> {
    if s.len() != 2 * N {
        return Err(bad());
    }
    fn digit(b: u8) -> io::Result<u8> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err(bad()),
        }
    }
    let mut out = Zeroizing::new([0; N]);
    for (i, p) in s.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        out[i] = (digit(p[0])? << 4) | digit(p[1])?;
    }
    Ok(out)
}

pub(super) async fn write(s: &mut TcpStream, op: u8, payload: &[u8]) -> io::Result<()> {
    let n = 2 + payload.len();
    if n > MAX_FRAME {
        return Err(bad());
    }
    let mut buf = Zeroizing::new([0u8; MAX_FRAME + 2]);
    buf[..2].copy_from_slice(&(n as u16).to_be_bytes());
    buf[2] = VERSION;
    buf[3] = op;
    buf[4..n + 2].copy_from_slice(payload);
    s.write_all(&buf[..n + 2]).await
}
pub(super) async fn read(s: &mut TcpStream, want: u8) -> io::Result<Zeroizing<Vec<u8>>> {
    let hi = s.read_u8().await?;
    let lo = s.read_u8().await.map_err(|_| bad())?;
    let len = usize::from(u16::from_be_bytes([hi, lo]));
    if !(2..=MAX_FRAME).contains(&len) {
        return Err(bad());
    }
    let mut buf = Zeroizing::new(vec![0u8; len]);
    s.read_exact(&mut buf).await.map_err(|_| bad())?;
    if buf[0] != VERSION || buf[1] != want {
        return Err(bad());
    }
    buf.drain(..2);
    Ok(buf)
}
pub(super) fn ports(s: &TcpStream, server: bool) -> io::Result<(u16, u16)> {
    let a = s.local_addr()?;
    let b = s.peer_addr()?;
    if a.ip() != LOCAL || b.ip() != LOCAL || a.port() == 0 || b.port() == 0 {
        return Err(bad());
    }
    Ok(if server {
        (a.port(), b.port())
    } else {
        (b.port(), a.port())
    })
}
// The transcript has fixed-width fields, separate directions, both nonces, exact socket
// endpoints and the exact capabilities. The human pairing secret never appears on-wire.
pub(super) fn transcript(
    role: u8,
    ports: (u16, u16),
    scope: Scope,
    c: &[u8; 16],
    h: &[u8; 16],
) -> Vec<u8> {
    let mut v = b"AURORA-LOCAL-SDK".to_vec();
    v.extend_from_slice(&[VERSION, role, scope as u8]);
    v.extend_from_slice(&ports.0.to_be_bytes());
    v.extend_from_slice(&ports.1.to_be_bytes());
    v.extend_from_slice(c);
    v.extend_from_slice(h);
    v
}
pub(super) fn tag(k: &super::PairCode, t: &[u8]) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &k.0[..]), t)
}
pub(super) fn verify(k: &super::PairCode, t: &[u8], proof: &[u8]) -> io::Result<()> {
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &k.0[..]), t, proof).map_err(|_| bad())
}
