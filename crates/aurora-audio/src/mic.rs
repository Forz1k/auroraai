use super::Result;
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, FromSample, SampleFormat, SizedSample, StreamConfig,
};
use std::{
    sync::mpsc::{sync_channel, SyncSender},
    time::{Duration, Instant},
};

type Frame = [i16; 320];

fn build<T: SizedSample>(
    device: &Device,
    config: &StreamConfig,
    tx: SyncSender<Frame>,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let rate = config.sample_rate.0;
    if rate < 16000 || channels == 0 {
        return Err("Нужен вход от 16 кГц".into());
    }
    let mut phase = 0u32;
    let mut frame = [0i16; 320];
    let mut pos = 0;
    let mut sum = 0.;
    let mut count = 0;
    let mut sender = Some(tx);
    Ok(device.build_input_stream(
        config,
        move |samples: &[T], _| {
            if sender.is_none() {
                return;
            }
            for row in samples.chunks_exact(channels) {
                sum += row.iter().map(|x| x.to_sample::<f32>()).sum::<f32>() / channels as f32;
                count += 1;
                phase += 16000;
                if phase >= rate {
                    phase -= rate;
                    frame[pos] = (sum / count as f32 * 32767.) as i16;
                    sum = 0.;
                    count = 0;
                    pos += 1;
                    if pos == frame.len() {
                        pos = 0;
                        if sender.as_ref().unwrap().try_send(frame).is_err() {
                            sender = None;
                            return;
                        }
                    }
                }
            }
        },
        |err| eprintln!("Ошибка входа: {err}"),
        None,
    )?)
}

pub fn capture(
    name: Option<&str>,
    seconds: u32,
    mut on_frame: impl FnMut(&[i16]) -> Result<bool>,
) -> Result<bool> {
    let host = cpal::default_host();
    let device = match name {
        Some(n) => host
            .input_devices()?
            .find(|d| d.name().as_deref().ok() == Some(n)),
        None => host.default_input_device(),
    }
    .ok_or("Микрофон не найден")?;
    let config = device.default_input_config()?;
    let (tx, rx) = sync_channel(100);
    eprintln!("● Микрофон включается на {seconds} с, Ctrl+C для выхода");
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config.config(), tx)?,
        SampleFormat::I16 => build::<i16>(&device, &config.config(), tx)?,
        SampleFormat::U16 => build::<u16>(&device, &config.config(), tx)?,
        _ => return Err("Неподдерживаемый тип аудио".into()),
    };
    stream.play()?;
    let deadline = Instant::now() + Duration::from_secs(seconds.into());
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left.min(Duration::from_secs(2))) {
            Ok(frame) => {
                if on_frame(&frame)? {
                    return Ok(true);
                }
            }
            Err(_) if Instant::now() >= deadline => break,
            Err(_) => return Err("Потерян вход или переполнена очередь".into()),
        }
    }
    Ok(false)
}
