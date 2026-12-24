//! Versioned AUR11 reply boundary. Application rejection is not transport failure.
use std::io::{Read, Write};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Ack,
    Rejected(String),
    CancelAudio(u64),
    Frame(Vec<u8>),
}

pub(super) fn exchange(
    input: &mut impl Write,
    output: &mut impl Read,
    id: &mut u64,
    command: &str,
    expected: Option<[usize; 2]>,
) -> Result<Reply, String> {
    *id = id.checked_add(1).ok_or("Request overflow")?;
    if command.len() > 900 || command.contains(['\n', '\r']) {
        return Err("Invalid local command".into());
    }
    writeln!(input, "AUR11 {} {}", *id, command).map_err(|e| e.to_string())?;
    input.flush().map_err(|e| e.to_string())?;
    let mut h = [0u8; 32];
    output.read_exact(&mut h).map_err(|e| e.to_string())?;
    let n = |i: usize| u32::from_le_bytes(h[i..i+4].try_into().unwrap()) as usize;
    if &h[..8] != b"AUR11FRM" || u64::from_le_bytes(h[8..16].try_into().unwrap()) != *id {
        return Err("Renderer framing mismatch".into());
    }
    let (w, height, len, status) = (n(16), n(20), n(24), n(28));
    if status == 1 || status == 2 {
        if w != 0 || height != 0 || len == 0 || len > 1024 {
            return Err("Invalid command reply".into());
        }
        let mut b = vec![0; len];
        output.read_exact(&mut b).map_err(|e| e.to_string())?;
        let msg = String::from_utf8(b).map_err(|_| "Invalid reply UTF-8")?;
        if status == 1 {
            return Ok(Reply::Rejected(msg));
        }
        let generation = msg.strip_prefix("CANCEL_AUDIO ").and_then(|v| v.parse::<u64>().ok()).filter(|v| *v != 0).ok_or("Invalid cancel request")?;
        return Ok(Reply::CancelAudio(generation));
    }
    if status != 0 || len > 4 * 1024 * 1024 {
        return Err("Renderer response status or size".into());
    }
    match expected {
        None if w == 0 && height == 0 && len == 0 => Ok(Reply::Ack),
        Some([ew, eh]) if w == ew && height == eh && len == ew.saturating_mul(eh).saturating_mul(4) && len > 0 => {
            let mut b = vec![0; len];
            output.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(Reply::Frame(b))
        }
        _ => Err("Renderer response dimensions".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(id: u64, status: u32, body: &[u8]) -> Vec<u8> {
        let mut v = b"AUR11FRM".to_vec();
        v.extend(id.to_le_bytes());
        for n in [0u32, 0, body.len() as u32, status] { v.extend(n.to_le_bytes()); }
        v.extend(body);
        v
    }
    #[test]
    fn command_rejection_does_not_break_next_frame() {
        let mut stream = packet(1, 1, b"EMOTION_PRIORITY");
        stream.extend(packet(2, 0, b""));
        let mut stream = stream.as_slice();
        let mut id = 0;
        let mut written = Vec::new();
        assert_eq!(exchange(&mut written, &mut stream, &mut id, "EMOTION 24 .8 5 1 -1 0", None).unwrap(), Reply::Rejected("EMOTION_PRIORITY".into()));
        assert_eq!(exchange(&mut written, &mut stream, &mut id, "STATE 0", None).unwrap(), Reply::Ack);
    }
    #[test]
    fn cancel_is_a_typed_action_and_late_event_is_not_fatal() {
        let mut stream = packet(1, 2, b"CANCEL_AUDIO 7");
        stream.extend(packet(2, 1, b"STALE_SESSION"));
        let mut stream = stream.as_slice();
        let mut id = 0;
        let mut written = Vec::new();
        assert_eq!(exchange(&mut written, &mut stream, &mut id, "STATE 3", None).unwrap(), Reply::CancelAudio(7));
        assert_eq!(exchange(&mut written, &mut stream, &mut id, "AUDIO 1 7 9 1 4 .5", None).unwrap(), Reply::Rejected("STALE_SESSION".into()));
    }
    #[test]
    fn corruption_is_transport_failure() {
        for v in [packet(9, 0, b""), packet(1, 2, b"CANCEL_AUDIO 0"), packet(1, 9, b""), packet(1, 1, b""), b"AUR10FRM".to_vec()] {
            assert!(exchange(&mut Vec::new(), &mut v.as_slice(), &mut 0, "STATE 0", None).is_err());
        }
    }
}
