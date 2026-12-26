use std::{
    collections::VecDeque,
    fs, io,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use windows::{
    core::{HSTRING, PCWSTR},
    Media::SpeechSynthesis::{SpeechSynthesizer, VoiceGender},
    Storage::Streams::DataReader,
    Win32::{
        Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC},
        System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    },
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub voice: String,
    pub rate: i32,
    pub pitch: i32,
}

pub fn home() -> io::Result<PathBuf> {
    if let Some(dir) = aurora_layout::installed_profile()? {
        return Ok(dir.join("voice"));
    }
    Ok(PathBuf::from(
        std::env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA"))?,
    )
    .join("AuroraAI")
    .join("voice"))
}
impl Profile {
    pub fn save(&self) -> io::Result<()> {
        fs::create_dir_all(home()?)?;
        fs::write(
            home()?.join("profile"),
            format!("{}\n{}\n{}", self.voice, self.rate, self.pitch),
        )
    }
    pub fn load() -> Self {
        let Some(s) = home()
            .ok()
            .and_then(|d| fs::read_to_string(d.join("profile")).ok())
        else {
            return Self::default();
        };
        let mut lines = s.lines();
        Self {
            voice: lines.next().unwrap_or_default().into(),
            rate: lines
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_default(),
            pitch: lines
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_default(),
        }
    }
}

// Use a dedicated MTA thread so GUI callers can keep their apartment type.
fn run<T: Send + 'static>(
    f: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
) -> io::Result<T> {
    std::thread::Builder::new()
        .spawn(move || {
            // SAFETY: fresh thread, all WinRT objects drop before balanced uninitialization.
            unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
            let result = f();
            unsafe { RoUninitialize() };
            result
        })?
        .join()
        .map_err(|_| io::Error::other("voice worker panic"))?
        .map_err(io::Error::other)
}

pub fn voices() -> io::Result<Vec<String>> {
    run(|| {
        SpeechSynthesizer::AllVoices()?
            .into_iter()
            .map(|v| Ok(v.DisplayName()?.to_string()))
            .collect()
    })
}

fn synth(p: Profile, text: String) -> windows::core::Result<Vec<u8>> {
    let synth = SpeechSynthesizer::new()?;
    let mut matched = false;
    for v in SpeechSynthesizer::AllVoices()? {
        let selected = if p.voice.is_empty() {
            v.Language()?.to_string().starts_with("ru") && v.Gender()? == VoiceGender::Female
        } else {
            v.DisplayName()? == p.voice.as_str()
        };
        if selected {
            synth.SetVoice(&v)?;
            matched = true;
            break;
        }
    }
    if !matched && !p.voice.is_empty() {
        return Err(windows::core::Error::new(
            windows::core::HRESULT(0x80070057u32 as i32),
            "Voice unavailable",
        ));
    }
    synth
        .Options()?
        .SetSpeakingRate(1. + f64::from(p.rate) / 100.)?;
    synth
        .Options()?
        .SetAudioPitch(1. + f64::from(p.pitch) / 100.)?;
    let text = if synth.Voice()?.Language()?.to_string().split('-').next() == Some("ru") {
        pronunciation::russian_terms(&text)
    } else {
        text
    };
    let stream = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))?
        .get()?;
    let len = stream.Size()?.min(64 * 1024 * 1024) as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let loaded = reader.LoadAsync(len)?.get()?;
    let mut buf = vec![0; loaded as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(buf)
}

type Key = (Profile, String);
#[derive(Default)]
struct Cache {
    entries: VecDeque<(Key, Arc<[u8]>)>,
    bytes: usize,
}
impl Cache {
    fn get(&mut self, key: &Key) -> Option<Arc<[u8]>> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        let item = self.entries.remove(i)?;
        let data = item.1.clone();
        self.entries.push_back(item);
        Some(data)
    }
    fn put(&mut self, key: Key, wav: Arc<[u8]>, limit: usize) {
        if wav.len() > limit || self.get(&key).is_some() {
            return;
        }
        while self.bytes > limit - wav.len() {
            self.bytes -= self.entries.pop_front().unwrap().1.len();
        }
        self.bytes += wav.len();
        self.entries.push_back((key, wav));
    }
}
fn cache() -> std::sync::MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
pub fn clear() {
    *cache() = Cache::default()
}
pub fn bytes() -> usize {
    cache().bytes
}

fn validated_key(p: &Profile, text: &str) -> io::Result<Key> {
    let text = text.trim();
    if text.is_empty()
        || text.contains('\0')
        || text.len() > 8000
        || !(-40..=60).contains(&p.rate)
        || !(-30..=30).contains(&p.pitch)
    {
        return Err(io::Error::other(
            "Проверьте текст (1–8000 байт), темп (-40..60) и тон (-30..30)",
        ));
    }
    Ok((p.clone(), text.to_owned()))
}
fn uncached_key(key: Key) -> io::Result<Arc<[u8]>> {
    let (profile, input) = key;
    let data: Arc<[u8]> = run(move || synth(profile, input))?.into();
    if data.len() <= 44
        || !data.starts_with(b"RIFF")
        || data.get(8..12) != Some(b"WAVE")
        || u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize + 8 != data.len()
    {
        return Err(io::Error::other("Invalid WAV"));
    }
    Ok(data)
}
// Baya route explicitly keeps no private text/audio in the legacy cache.
pub(crate) fn render_uncached(p: &Profile, text: &str) -> io::Result<Arc<[u8]>> {
    uncached_key(validated_key(p, text)?)
}
pub fn render(p: &Profile, text: &str) -> io::Result<Arc<[u8]>> {
    let key = validated_key(p, text)?;
    if let Some(data) = cache().get(&key) {
        return Ok(data);
    }
    let data = uncached_key(key.clone())?;
    let limit = std::env::var("AURORA_CACHE_MIB")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(128)
        .saturating_mul(1024 * 1024);
    cache().put(key, data.clone(), limit);
    Ok(data)
}
pub fn play(p: &Profile, text: &str) -> io::Result<()> {
    play_wave(render(p, text)?)
}
fn play_wave(wav: Arc<[u8]>) -> io::Result<()> {
    // SAFETY: system-generated complete RIFF remains live for synchronous playback.
    if unsafe {
        PlaySoundW(
            PCWSTR(wav.as_ptr().cast()),
            None,
            SND_MEMORY | SND_SYNC | SND_NODEFAULT,
        )
    }
    .as_bool()
    {
        Ok(())
    } else {
        Err(io::Error::other("Playback failed"))
    }
}
pub fn speak(text: &str) -> io::Result<()> {
    play(&Profile::load(), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lru() {
        let mut c = Cache::default();
        let k = |n| {
            (
                Profile {
                    pitch: n,
                    ..Default::default()
                },
                "test".into(),
            )
        };
        for n in [0, 1, 1] {
            c.put(k(n), Arc::from([1, 2]), 4)
        }
        assert_eq!(c.bytes, 4);
        assert!(c.get(&k(0)).is_some());
        c.put(k(2), Arc::from([3, 4]), 4);
        assert!(c.get(&k(1)).is_none());
        assert!(c.get(&k(0)).is_some());
    }
    #[test]
    fn validation() {
        assert!(render(&Profile::default(), " ").is_err());
        assert!(render(
            &Profile {
                pitch: 31,
                ..Default::default()
            },
            "ok"
        )
        .is_err());
    }
    #[test]
    #[ignore = "requires an installed Windows voice"]
    fn synthesize_offline() {
        let p = Profile {
            voice: voices().unwrap().into_iter().next().unwrap(),
            ..Default::default()
        };
        let wave = render(&p, "Привет!").unwrap();
        assert!(wave.len() > 512);
        assert!(wave[128..].iter().any(|b| *b != 0));
    }
}
mod bundle_identity;
pub mod disk;
mod pronunciation;
mod sentences;
pub mod service;
mod speech_policy;
pub mod voice_a_preview;

pub mod prosody;
