//! Existing portable/installed SHA-256 manifest format. Do not open any path
//! supplied by manifest; callers only hash the two fixed app-local executables.
use std::{collections::HashSet, io};
pub(crate) const MAX_MANIFEST: usize = 2 * 1024 * 1024;
pub(crate) const MAX_EXE: u64 = 128 * 1024 * 1024;
const DESKTOP: &str = "aurora-desktop.exe";
const HELPER: &str = "aurora-approved-voice.exe";
fn denied() -> io::Error {
    io::Error::other("Несогласованный комплект Aurora/Voice A")
}
fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn path(s: &str) -> bool {
    if s.is_empty() || s.len() > 240 {
        return false;
    }
    s.split('/').all(|p| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && !p.ends_with(['.', ' '])
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" ._+@()-".contains(&b))
            && {
                let stem = p.split('.').next().unwrap_or("").to_ascii_uppercase();
                !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                    && !(stem.len() == 4
                        && (stem.starts_with("COM") || stem.starts_with("LPT"))
                        && matches!(stem.as_bytes()[3], b'1'..=b'9'))
            }
    })
}
pub(crate) struct ExpectedPair {
    pub(crate) desktop: String,
    pub(crate) helper: String,
}
pub(crate) fn expected(manifest: &[u8]) -> io::Result<ExpectedPair> {
    if manifest.len() > MAX_MANIFEST || !manifest.is_ascii() {
        return Err(denied());
    }
    let source = std::str::from_utf8(manifest).map_err(|_| denied())?;
    let mut seen = HashSet::new();
    let (mut desktop, mut helper) = (None, None);
    for line in source.lines() {
        if seen.len() >= 6000 {
            return Err(denied());
        }
        let (h, name) = line.split_once("  ").ok_or_else(denied)?;
        if !hash(h) || !path(name) || !seen.insert(name.to_ascii_lowercase()) {
            return Err(denied());
        }
        if name == DESKTOP {
            desktop = Some(h.to_owned());
        }
        if name == HELPER {
            helper = Some(h.to_owned());
        }
    }
    Ok(ExpectedPair {
        desktop: desktop.ok_or_else(denied)?,
        helper: helper.ok_or_else(denied)?,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(name: &str) -> String {
        format!("{}  {name}\n", "a".repeat(64))
    }
    #[test]
    fn approved_voice_bundle_pair_is_exact_and_legacy_missing_is_rejected() {
        let valid = row(DESKTOP) + &row(HELPER) + &row("docs/VOICE_A.md");
        let e = expected(valid.as_bytes()).unwrap();
        assert!(expected(valid.replace('\n', "\r\n").as_bytes()).is_ok());
        assert_eq!(e.desktop, "a".repeat(64));
        assert_eq!(e.helper, "a".repeat(64));
        assert!(expected((row(DESKTOP) + &row("aurora-voice-studio.exe")).as_bytes()).is_err());
        assert!(expected((row(HELPER) + &row("AURORA-DESKTOP.EXE")).as_bytes()).is_err());
    }
    #[test]
    fn approved_voice_bundle_refuses_alias_duplicate_unsafe_and_oversized_manifest() {
        let pair = row(DESKTOP) + &row(HELPER);
        for name in [
            "AURORA-APPROVED-VOICE.EXE",
            HELPER,
            "../other",
            "docs/CON.txt",
            "c:/other",
            "docs\\other",
            "name. ",
            "/root",
            "doc//file",
        ] {
            assert!(expected((pair.clone() + &row(name)).as_bytes()).is_err());
        }
        assert!(expected(&vec![b'x'; MAX_MANIFEST + 1]).is_err());
        assert!(expected(b"not a manifest").is_err());
    }
}
