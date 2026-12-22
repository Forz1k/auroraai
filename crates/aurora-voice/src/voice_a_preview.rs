//! Playback only of the privately distributed Voice A evaluation WAVs. These are not a live TTS backend.
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;
const CLIPS: &str = include_str!("voice-a-v3.tsv");
const MAX_WAV: u64 = 2 * 1024 * 1024;

fn expected(style: &str, phrase: &str) -> Option<(&'static str, usize, &'static str)> {
    CLIPS.lines().find_map(|line| {
        let mut col = line.split('\t');
        let (cue, profile, name, size, hash) = (
            col.next()?,
            col.next()?,
            col.next()?,
            col.next()?,
            col.next()?,
        );
        (profile == style && cue == phrase)
            .then(|| (name, size.parse::<usize>().ok(), hash))
            .and_then(|(name, size, hash)| Some((name, size?, hash)))
    })
}

pub fn checked(dir: &Path, style: &str, phrase: &str) -> io::Result<Vec<u8>> {
    let bad = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Unknown or damaged Voice A preview",
        )
    };
    let (name, size, hash) = expected(style, phrase).ok_or_else(bad)?;
    // Only the compiled-in file leaf is used. Digest and size bind the exact bytes fed to playback.
    if size as u64 > MAX_WAV {
        return Err(bad());
    }
    let path = dir.join(name);
    let meta = path.symlink_metadata()?;
    if !meta.file_type().is_file() || meta.len() != size as u64 {
        return Err(bad());
    }
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(bad());
    }
    let mut wav = Vec::with_capacity(size);
    file.take(size as u64 + 1).read_to_end(&mut wav)?;
    if wav.len() != size || format!("{:x}", Sha256::digest(&wav)) != hash {
        return Err(bad());
    }
    Ok(wav)
}
pub fn play(dir: &Path, style: &str, phrase: &str) -> io::Result<()> {
    super::play_wave(checked(dir, style, phrase)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn immutable_bank() {
        let styles = [
            "control", "neutral", "friendly", "calm", "serious", "joyful", "night", "brief",
        ];
        assert_eq!(CLIPS.lines().count(), 24);
        for id in ["01", "02", "03"] {
            for s in styles {
                let (name, size, digest) = expected(s, id).unwrap();
                assert!(!name.contains('/'));
                assert!(name.ends_with(".wav"));
                assert!(size > 44 && size as u64 <= MAX_WAV);
                assert!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
            }
        }
        assert!(expected("../private", "03").is_none());
    }
    #[test]
    fn wrong_or_missing_clip_is_rejected() {
        let dir =
            std::env::temp_dir().join(format!("aurora-a-preview-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(checked(&dir, "neutral", "03").is_err());
        let (name, size, _) = expected("neutral", "03").unwrap();
        let file = dir.join(name);
        std::fs::write(&file, vec![0; size]).unwrap();
        assert!(checked(&dir, "neutral", "03").is_err());
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
