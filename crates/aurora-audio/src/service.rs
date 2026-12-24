use super::{mic::Input, vosk::Engine, Result};
use aurora_audio::{Activity, Gate, WakeIndicator};
use std::{
    io::BufRead,
    sync::mpsc::{self, TryRecvError},
    time::{Duration, Instant},
};

pub struct Decoder {
    pub engine: Engine,
    pub gate: Gate,
    pub service: bool,
    pub direct: bool,
    vad: Activity,
    wake_indicator: WakeIndicator,
    now: u64,
    previous: String,
    prefix: Vec<i16>,
    speech: bool,
}
impl Decoder {
    pub fn new(engine: Engine, gate: Gate, service: bool, direct: bool) -> Self {
        Self {
            engine,
            gate,
            service,
            direct,
            vad: Activity::default(),
            wake_indicator: WakeIndicator::default(),
            now: 0,
            previous: String::new(),
            prefix: Vec::with_capacity(48000),
            speech: false,
        }
    }
    pub fn reset(&mut self) {
        self.engine.reset();
        self.gate.reset();
        self.wake_indicator = WakeIndicator::default();
        self.previous.clear();
        self.prefix.clear();
        self.speech = false;
        self.vad = Activity::default();
    }
    pub fn frame(&mut self, pcm: &[i16]) -> Result<bool> {
        self.now += pcm.len() as u64;
        if self.service && !self.direct {
            if let Some(status) = self.wake_indicator.changed(&self.gate, self.now) {
                println!("STATUS {status}");
            }
        }
        let active = self.vad.update(pcm);
        if !self.direct && (active || !self.prefix.is_empty()) && self.prefix.len() < 48000 {
            self.prefix.extend_from_slice(pcm);
        }
        if active != self.speech {
            self.speech = active;
            if !self.service {
                eprintln!(
                    "{} мс · {}",
                    self.now / 16,
                    if active { "Сигнал" } else { "Пауза" }
                )
            }
        }
        if self.service && self.now.is_multiple_of(1600) && !pcm.is_empty() {
            let peak = pcm
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap_or_default();
            println!("LEVEL {:.3}", peak as f32 / 32768.);
        }
        let Some((done, json)) = self.engine.push(pcm, self.now.is_multiple_of(3200))? else {
            return Ok(false);
        };
        if !done {
            if self.direct || self.gate.active(self.now) {
                let partial = json["partial"].as_str().unwrap_or_default();
                if !partial.is_empty() && partial != self.previous {
                    if self.service {
                        println!("PART {partial}")
                    } else {
                        eprintln!("… {partial}")
                    }
                    self.previous = partial.to_owned();
                }
            }
            return Ok(false);
        }
        self.previous.clear();
        let mut text = json["text"].as_str().unwrap_or_default().trim();
        let mut confidence = json["result"][0]["conf"].as_f64().unwrap_or_default();
        let corrected;
        // A constrained decoder is only a second opinion on plausible inflections.
        // Never allow an arbitrary sentence to be forced into the wake grammar.
        if !self.direct
            && !self.gate.active(self.now)
            && self.gate.prefix("аврора").is_some()
            && matches!(
                text.split_whitespace().next(),
                Some("авроры" | "аврору" | "авроре" | "аврора")
            )
            && (self.gate.prefix(text).is_none() || text.starts_with("аврора"))
        {
            let score = self.engine.wake_score(&self.prefix)?;
            if score > 0. {
                if text.starts_with("аврора") {
                    confidence = confidence.max(score)
                } else {
                    confidence = score
                }
                corrected = format!("аврора {}", text.split_once(' ').map_or("", |(_, s)| s));
                text = corrected.trim();
            }
        }
        self.prefix.clear();
        if text.is_empty() {
            return Ok(false);
        }
        if let Some(len) = self.gate.prefix(text) {
            for i in 1..text[..len].split_whitespace().count() {
                confidence = confidence.min(json["result"][i]["conf"].as_f64().unwrap_or_default());
            }
        }
        let cmd = if self.direct {
            Some(text)
        } else {
            self.gate.accept(text, confidence, self.now)
        };
        if self.service && !self.direct {
            if let Some(status) = self.wake_indicator.changed(&self.gate, self.now) {
                println!("STATUS {status}");
            }
        }
        if let Some(cmd) = cmd {
            if self.service {
                println!("FINAL {cmd}")
            } else {
                println!("{cmd}")
            }
            return Ok(true);
        }
        if !self.service && self.gate.active(self.now) {
            eprintln!("Слушаю команду")
        }
        Ok(false)
    }
}

pub fn run(mut decoder: Decoder, device: Option<&str>, paused: bool) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(16);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(|r| r.ok()) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut paused = paused;
    let mut input: Option<Input> = None;
    let mut retry = Instant::now();
    let mut recovering_packet_loss = false;
    if paused {
        println!("STATUS PAUSED")
    }
    loop {
        match rx.try_recv() {
            Ok(line) => {
                let cmd = line.trim();
                if cmd == "STOP" {
                    break;
                }
                if !matches!(cmd, "PAUSE" | "DIRECT" | "WAKE" | "RESUME") {
                    println!("STATUS ERROR");
                    continue;
                }
                let flush = decoder.direct && input.is_some() && matches!(cmd, "PAUSE" | "WAKE");
                input = None;
                if flush {
                    decoder.frame(&[])?;
                }
                decoder.reset();
                decoder.direct = cmd == "DIRECT";
                paused = cmd == "PAUSE";
                if paused {
                    println!("STATUS PAUSED")
                }
                retry = Instant::now();
                continue;
            }
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }
        if paused || Instant::now() < retry {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if input.is_none() {
            match Input::open(device) {
                Ok(stream) => {
                    input = Some(stream);
                    recovering_packet_loss = false;
                    println!(
                        "STATUS {}",
                        if decoder.direct {
                            "DIRECT"
                        } else {
                            "LISTENING"
                        }
                    );
                }
                Err(err) => {
                    eprintln!("{err}");
                    println!("STATUS RETRY");
                    retry = Instant::now() + Duration::from_secs(2);
                    continue;
                }
            }
        }
        let stream = input.as_mut().unwrap();
        let lost = stream.dropped();
        if lost > 0 {
            println!("STATUS LOST {lost}");
            recovering_packet_loss = true;
            decoder.reset();
        }
        match stream.poll() {
            Ok(Some(block)) => {
                if recovering_packet_loss {
                    // Input really delivered another block; a level is not a lifecycle acknowledgement.
                    println!(
                        "STATUS {}",
                        if decoder.direct {
                            "DIRECT"
                        } else {
                            "LISTENING"
                        }
                    );
                    recovering_packet_loss = false;
                }
                decoder.frame(&block)?;
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!("{err}");
                input = None;
                decoder.reset();
                println!("STATUS RETRY");
                retry = Instant::now() + Duration::from_secs(1);
            }
        }
    }
    Ok(())
}
