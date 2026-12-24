mod integrity;
mod mic;
mod service;
mod vosk;
use aurora_audio::Gate;
use cpal::traits::{DeviceTrait, HostTrait};
use std::path::Path;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let _installed_lease = aurora_layout::hold_or_exit();
    let mut args = std::env::args().skip(1);
    let (mut dll, mut model, mut wav, mut device) = (None, None, None, None);
    let (mut mic, mut direct, mut once) = (false, false, false);
    let mut name = "аврора".to_owned();
    let mut aliases = Vec::new();
    let (mut service, mut paused, mut verify) = (false, false, false);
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
            "--service" => service = true,
            "--paused" => paused = true,
            "--verify" => verify = true,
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
                println!("aurora-listen --devices | --dll PATH --model DIR (--verify | --service [--paused] | --wav FILE | --mic [--device NAME] [--seconds 20]) [--direct] [--once] [--wake аврора] [--alias NAME]... [--confidence 0.65] [--window 10]");
                return Ok(());
            }
            _ => return Err(format!("Неизвестный параметр {key}").into()),
        }
    }
    mic |= service;
    if (!verify && mic == wav.is_some())
        || paused && !service
        || service && once
        || (!mic && device.is_some())
        || !(1..=600).contains(&seconds)
        || !(0.0..=1.0).contains(&confidence)
        || window > 60
        || !(1..=5).contains(&name.split_whitespace().count())
        || name.trim() != name
        || aliases
            .iter()
            .any(|a| a.trim() != a || !(1..=5).contains(&a.split_whitespace().count()))
    {
        return Err("Проверьте параметры (--help), нужен один источник".into());
    }
    let dll = dll.ok_or("Требуется --dll")?;
    let model = model.ok_or("Требуется --model")?;
    integrity::verify(Path::new(&dll), Path::new(&model))?;
    if verify {
        println!("OK");
        return Ok(());
    }
    let engine = unsafe { vosk::Engine::open(Path::new(&dll), Path::new(&model))? };
    let mut gate = Gate::new(&name, confidence, window);
    for a in aliases {
        gate.add_alias(&a)
    }
    let mut decoder = service::Decoder::new(engine, gate, service, direct);
    if service {
        return service::run(decoder, device.as_deref(), paused);
    }
    let mut frame = |pcm: &[i16]| -> Result<bool> { Ok(decoder.frame(pcm)? && once) };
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
