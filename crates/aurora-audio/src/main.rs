mod mic;
mod vosk;
use aurora_audio::{Activity, Gate};
use cpal::traits::{DeviceTrait, HostTrait};
use std::path::Path;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut dll, mut model, mut wav, mut device) = (None, None, None, None);
    let (mut mic, mut direct, mut once) = (false, false, false);
    let mut name = "аврора".to_owned();
    let mut aliases = Vec::new();
    let mut seconds = 20;
    let mut confidence = 0.65;
    let mut window = 10;
    while let Some(key) = args.next() {
        let mut value = || args.next().ok_or("Пропущен аргумент");
        match key.as_str() {
            "--devices" => {
                for d in cpal::default_host().input_devices()? {
                    println!("{}", d.name()?)
                }
                return Ok(());
            }
            "--dll" => dll = Some(value()?),
            "--model" => model = Some(value()?),
            "--mic" => mic = true,
            "--device" => device = Some(value()?),
            "--wav" => wav = Some(value()?),
            "--seconds" => seconds = value()?.parse()?,
            "--wake" => name = value()?,
            "--alias" => aliases.push(value()?),
            "--confidence" => confidence = value()?.parse()?,
            "--window" => window = value()?.parse()?,
            "--once" => once = true,
            "--direct" => direct = true,
            "--help" => {
                println!("aurora-listen --devices | --dll PATH --model DIR (--wav FILE | --mic [--device NAME] [--seconds 20]) [--direct] [--once] [--wake аврора] [--alias NAME]... [--confidence 0.65] [--window 10]");
                return Ok(());
            }
            _ => return Err(format!("Неизвестный параметр {key}").into()),
        }
    }
    if mic == wav.is_some()
        || (!mic && device.is_some())
        || !(1..=600).contains(&seconds)
        || !(0.0..=1.0).contains(&confidence)
        || window > 60
        || name.split_whitespace().count() != 1
        || name.trim() != name
        || aliases
            .iter()
            .any(|a| a.trim() != a || a.split_whitespace().count() != 1)
    {
        return Err("Проверьте параметры (--help), нужен один источник".into());
    }
    let mut engine = unsafe {
        vosk::Engine::open(
            Path::new(&dll.ok_or("Требуется --dll")?),
            Path::new(&model.ok_or("Требуется --model")?),
        )?
    };
    let mut gate = Gate::new(&name, confidence, window);
    for alias in aliases {
        gate.add_alias(&alias);
    }
    let mut vad = Activity::default();
    let mut speech = false;
    let mut previous = String::new();
    let mut now = 0;
    let mut frame = |pcm: &[i16]| -> Result<bool> {
        now += pcm.len() as u64;
        let active = vad.update(pcm);
        if active != speech {
            speech = active;
            eprintln!(
                "{} мс · {}",
                now / 16,
                if speech { "Сигнал" } else { "Пауза" }
            );
        }
        let Some((done, json)) = engine.push(pcm, now % 3200 == 0)? else {
            return Ok(false);
        };
        if !done {
            if direct || gate.active(now) {
                let partial = json["partial"].as_str().unwrap_or_default();
                if !partial.is_empty() && partial != previous {
                    eprintln!("… {partial}");
                    previous = partial.to_owned()
                }
            }
            return Ok(false);
        }
        previous.clear();
        let text = json["text"].as_str().unwrap_or_default().trim();
        if text.is_empty() {
            return Ok(false);
        }
        let conf = json["result"][0]["conf"].as_f64().unwrap_or_default();
        if let Some(command) = if direct {
            Some(text)
        } else {
            gate.accept(text, conf, now)
        } {
            println!("{command}");
            return Ok(once);
        }
        if gate.active(now) {
            eprintln!("Слушаю команду")
        }
        Ok(false)
    };
    if let Some(path) = wav {
        let mut reader = hound::WavReader::open(path)?;
        let spec = reader.spec();
        if spec.channels != 1
            || spec.sample_rate != 16000
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err("Нужен mono PCM16 16000 Hz".into());
        }
        let mut block = [0; 320];
        let mut used = 0;
        for sample in reader.samples::<i16>() {
            block[used] = sample?;
            used += 1;
            if used == block.len() {
                if frame(&block)? {
                    return Ok(());
                }
                used = 0;
            }
        }
        if used > 0 && frame(&block[..used])? {
            return Ok(());
        }
    } else {
        let stop = mic::capture(device.as_deref(), seconds, &mut frame);
        eprintln!("Микрофон выключен");
        if stop? {
            return Ok(());
        }
    }
    frame(&[])?;
    Ok(())
}
