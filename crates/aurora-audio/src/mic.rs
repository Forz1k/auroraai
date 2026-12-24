use super::Result;
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, FromSample, SampleFormat, SizedSample, StreamConfig,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender},
        Arc,
    },
    time::{Duration, Instant},
};

type Frame = [i16; 320];

fn build<T: SizedSample>(
    device: &Device,
    config: &StreamConfig,
    tx: SyncSender<Frame>,
    lost: Arc<AtomicU64>,
    failed: Arc<AtomicBool>,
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

    Ok(device.build_input_stream(
        config,
        move |samples: &[T], _| {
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
                        enqueue(&tx, frame, &lost);
                    }
                }
            }
        },
        move |_| failed.store(true, Ordering::Release),
        None,
    )?)
}

fn enqueue(tx: &SyncSender<Frame>, frame: Frame, lost: &AtomicU64) {
    if tx.try_send(frame).is_err() {
        lost.fetch_add(1, Ordering::Relaxed);
    }
}
pub struct Input {
    _stream: cpal::Stream,
    rx: Receiver<Frame>,
    lost: Arc<AtomicU64>,
    failed: Arc<AtomicBool>,
    last: Instant,
    check: Instant,
    default_name: Option<String>,
}
impl Input {
    pub fn open(name: Option<&str>) -> Result<Self> {
        let host = cpal::default_host();
        let device = match name {
            Some(n) => host
                .input_devices()?
                .find(|d| d.name().as_deref().ok() == Some(n)),
            None => host.default_input_device(),
        }
        .ok_or("Микрофон не найден")?;
        let default_name = if name.is_none() {
            device.name().ok()
        } else {
            None
        };
        let config = device.default_input_config()?;
        let (tx, rx) = sync_channel(50);
        let lost = Arc::new(AtomicU64::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match config.sample_format() {
            SampleFormat::F32 => {
                build::<f32>(&device, &config.config(), tx, lost.clone(), failed.clone())?
            }
            SampleFormat::I16 => {
                build::<i16>(&device, &config.config(), tx, lost.clone(), failed.clone())?
            }
            SampleFormat::U16 => {
                build::<u16>(&device, &config.config(), tx, lost.clone(), failed.clone())?
            }
            _ => return Err("Неподдерживаемый тип аудио".into()),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            rx,
            lost,
            failed,
            last: Instant::now(),
            check: Instant::now(),
            default_name,
        })
    }
    pub fn dropped(&self) -> u64 {
        let n = self.lost.swap(0, Ordering::AcqRel);
        if n > 0 {
            n + self.rx.try_iter().take(50).count() as u64
        } else {
            0
        }
    }
    pub fn poll(&mut self) -> Result<Option<Frame>> {
        if self.failed.load(Ordering::Acquire) || self.last.elapsed() > Duration::from_secs(2) {
            return Err("Потерян аудиовход".into());
        }
        if self.default_name.is_some() && self.check.elapsed() > Duration::from_secs(3) {
            self.check = Instant::now();
            let current = cpal::default_host()
                .default_input_device()
                .and_then(|d| d.name().ok());
            if current != self.default_name {
                return Err("Смена микрофона".into());
            }
        }
        match self.rx.recv_timeout(Duration::from_millis(25)) {
            Ok(data) => {
                self.last = Instant::now();
                Ok(Some(data))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err("Потерян аудиовход".into()),
        }
    }
}

pub fn capture(
    name: Option<&str>,
    seconds: u32,
    mut on_frame: impl FnMut(&[i16]) -> Result<bool>,
) -> Result<bool> {
    eprintln!("● Микрофон включается на {seconds} с, Ctrl+C для выхода");
    let mut input = Input::open(name)?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds.into()) {
        let n = input.dropped();
        if n > 0 {
            eprintln!("Пропущено {n} аудиоблоков");
            on_frame(&[])?;
        }
        if let Some(frame) = input.poll()? {
            if on_frame(&frame)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[test]
fn overflow_recovers() {
    let (tx, rx) = sync_channel(1);
    let lost = AtomicU64::new(0);
    enqueue(&tx, [1; 320], &lost);
    enqueue(&tx, [2; 320], &lost);
    assert_eq!(rx.recv().unwrap()[0], 1);
    enqueue(&tx, [3; 320], &lost);
    assert_eq!(rx.recv().unwrap()[0], 3);
    assert_eq!(lost.load(Ordering::Relaxed), 1);
}
