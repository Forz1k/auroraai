//! One explicitly selected PNG. This crate has no networking, clipboard, screen,
//! chat, or database integration. Production accepts only the pinned local engine.
#[cfg(any(windows, test))]
mod acl;
use std::{
    io::{self, Cursor, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
pub const INPUT: usize = 6 * 1024 * 1024;
const PIXELS: usize = 3_000_000;
const OUTPUT: usize = 32 * 1024;
const ALLOC: usize = 24 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rus,
    Eng,
}
impl Lang {
    pub fn parse(s: &str) -> Result<Self, Error> {
        match s {
            "rus" => Ok(Self::Rus),
            "eng" => Ok(Self::Eng),
            _ => Err(Error::Language),
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Rus => "rus",
            Self::Eng => "eng",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Error {
    Image = 2,
    Language = 3,
    Engine = 4,
    Integrity = 5,
    TimedOut = 6,
    Cancelled = 7,
    Failed = 8,
    Output = 9,
}
impl Error {
    pub fn message(self) -> &'static str {
        match self{
        Self::Image=>"INVALID_IMAGE: нужен один локальный PNG (до 6 МиБ, 3000×3000 и 3 млн пикселей).",
        Self::Language=>"UNAVAILABLE_LANGUAGE: проверенная модель rus/eng отсутствует или язык не поддержан.",
        Self::Engine=>"UNAVAILABLE_ENGINE: нужен проверенный локальный Tesseract 5.5.6 x64 в Program Files.",
        Self::Integrity=>"INTEGRITY_ERROR: файлы OCR не совпали с проверенной поставкой; запуск запрещён.",
        Self::TimedOut=>"TIMEOUT: время OCR истекло.",Self::Cancelled=>"CANCELLED: распознавание остановлено.",
        Self::Failed=>"FAILED: локальный процесс OCR не завершился успешно.",Self::Output=>"OUTPUT_LIMIT: результат слишком большой или имеет неверную кодировку."
    }
    }
    fn exit(code: Option<i32>) -> Self {
        match code {
            Some(2) => Self::Image,
            Some(3) => Self::Language,
            Some(4) => Self::Engine,
            Some(5) => Self::Integrity,
            Some(6) => Self::TimedOut,
            Some(7) => Self::Cancelled,
            Some(9) => Self::Output,
            _ => Self::Failed,
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
impl std::error::Error for Error {}

fn bounded(mut r: impl Read, max: usize, err: Error) -> Result<Vec<u8>, Error> {
    let mut b = Vec::new();
    r.by_ref()
        .take(max as u64 + 1)
        .read_to_end(&mut b)
        .map_err(|_| err)?;
    if b.len() > max {
        Err(err)
    } else {
        Ok(b)
    }
}
/// Strip metadata and alpha, flatten to white and normalize to an in-memory P5
/// raster. Never forward a user-controlled filename, PNG container, or text list.
fn pixels(png: &[u8]) -> Result<Vec<u8>, Error> {
    if png.len() > INPUT {
        return Err(Error::Image);
    }
    let mut d = png::Decoder::new_with_limits(Cursor::new(png), png::Limits { bytes: ALLOC });
    d.set_ignore_text_chunk(true);
    d.set_ignore_iccp_chunk(true);
    let h = d.read_header_info().map_err(|_| Error::Image)?;
    let (w, h) = (h.width, h.height);
    if w == 0 || h == 0 || w > 3000 || h > 3000 || (w as usize) * (h as usize) > PIXELS {
        return Err(Error::Image);
    }
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut d = d.read_info().map_err(|_| Error::Image)?;
    if d.info().animation_control.is_some() {
        return Err(Error::Image);
    }
    let n = d
        .output_buffer_size()
        .filter(|v| *v <= PIXELS * 4)
        .ok_or(Error::Image)?;
    let mut raw = vec![0; n];
    let fr = d.next_frame(&mut raw).map_err(|_| Error::Image)?;
    d.finish().map_err(|_| Error::Image)?;
    if fr.width != w || fr.height != h || fr.bit_depth != png::BitDepth::Eight {
        return Err(Error::Image);
    }
    let channels = fr.color_type.samples();
    if fr.buffer_size() != w as usize * h as usize * channels {
        return Err(Error::Image);
    }
    let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
    pgm.reserve(w as usize * h as usize);
    for p in raw[..fr.buffer_size()].chunks_exact(channels) {
        let (l, a) = match fr.color_type {
            png::ColorType::Grayscale => (p[0] as u32, 255),
            png::ColorType::GrayscaleAlpha => (p[0] as u32, p[1] as u32),
            png::ColorType::Rgb | png::ColorType::Rgba => (
                (299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000,
                p.get(3).copied().unwrap_or(255) as u32,
            ),
            _ => return Err(Error::Image),
        };
        pgm.push(((l * a + 255 * (255 - a) + 127) / 255) as u8)
    }
    Ok(pgm)
}
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn pipe(
    cmd: Command,
    bytes: Vec<u8>,
    stop: &AtomicBool,
    time: Duration,
) -> Result<(Option<i32>, Vec<u8>), Error> {
    #[cfg(windows)]
    let assign = win::job;
    #[cfg(not(windows))]
    let assign = |_: &std::process::Child| Ok(());
    pipe_guarded(cmd, bytes, stop, time, assign)
}
fn pipe_guarded<G>(
    mut cmd: Command,
    bytes: Vec<u8>,
    stop: &AtomicBool,
    time: Duration,
    assign: impl FnOnce(&std::process::Child) -> Result<G, Error>,
) -> Result<(Option<i32>, Vec<u8>), Error> {
    if stop.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = Child(
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::Failed)?,
    );
    let mut guard = Some(assign(&child.0)?);
    let mut stdin = child.0.stdin.take().ok_or(Error::Failed)?;
    let stdout = child.0.stdout.take().ok_or(Error::Failed)?;
    let write = std::thread::spawn(move || stdin.write_all(&bytes));
    let read = std::thread::spawn(move || bounded(stdout, OUTPUT, Error::Output));
    let start = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        if start.elapsed() > time {
            return Err(Error::TimedOut);
        }
        if let Some(stat) = child.0.try_wait().map_err(|_| Error::Failed)? {
            // End owned descendants before waiting for pipe EOF. A child exit on
            // its own is not proof another process no longer holds a pipe handle.
            drop(guard.take());
            if !read.is_finished() || !write.is_finished() {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let out = read.join().map_err(|_| Error::Failed)??;
            let wrote = write.join().map_err(|_| Error::Failed)?;
            if stat.success() {
                wrote.map_err(|_| Error::Failed)?
            }
            return Ok((stat.code(), out));
        }
        std::thread::sleep(Duration::from_millis(25))
    }
}
fn clean_text(out: Vec<u8>) -> Result<String, Error> {
    let out = String::from_utf8(out).map_err(|_| Error::Output)?;
    Ok(out
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect::<String>()
        .trim()
        .to_owned())
}
#[cfg(any(windows, test))]
fn recognize(cmd: &Path, data: &Path, lang: Lang, pgm: Vec<u8>) -> Result<String, Error> {
    let mut c = Command::new(cmd);
    c.env_clear()
        .current_dir(cmd.parent().ok_or(Error::Engine)?);
    #[cfg(windows)]
    win::system_env(&mut c)?;
    c.env("OMP_THREAD_LIMIT", "1")
        .args(["stdin", "stdout", "--tessdata-dir"])
        .arg(data)
        .args([
            "-l",
            lang.code(),
            "--oem",
            "1",
            "--psm",
            "6",
            "--dpi",
            "300",
        ]);
    let (code, out) = pipe(c, pgm, &AtomicBool::new(false), Duration::from_secs(14))?;
    if code != Some(0) {
        return Err(Error::Failed);
    }
    clean_text(out)
}
#[cfg(windows)]
mod win;
/// Internal byte-only subcommand handled before app initialization. Closing the
/// parent's job closes the exact worker and its engine, including on UI exit.
pub fn worker(lang: Lang) -> Result<String, Error> {
    let data = bounded(io::stdin().lock(), INPUT, Error::Image)?;
    let _pgm = pixels(&data)?;
    #[cfg(windows)]
    {
        let e = win::engine(lang)?;
        recognize(&e.exe, &e.data, lang, _pgm)
    }
    #[cfg(not(windows))]
    {
        let _ = lang;
        Err(Error::Engine)
    }
}
/// Only called directly by explicit per-request UI or CLI; not by chat or speech.
pub fn file(path: &Path, lang: Lang, stop: &AtomicBool) -> Result<String, Error> {
    if stop.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    #[cfg(windows)]
    let f = win::selected(path)?;
    #[cfg(not(windows))]
    let f = std::fs::File::open(path).map_err(|_| Error::Image)?;
    let bytes = bounded(f, INPUT, Error::Image)?;
    let mut cmd = Command::new(std::env::current_exe().map_err(|_| Error::Failed)?);
    cmd.env_clear();
    #[cfg(windows)]
    win::system_env(&mut cmd)?;
    cmd.args(["--internal-ocr-png", lang.code()]);
    let (code, out) = pipe(cmd, bytes, stop, Duration::from_secs(22))?;
    if code != Some(0) {
        return Err(Error::exit(code));
    }
    clean_text(out)
}
pub fn dispatch_worker() -> Option<i32> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().and_then(|v| v.to_str()) != Some("--internal-ocr-png") {
        return None;
    }
    let res = if args.len() == 2 {
        args[1]
            .to_str()
            .ok_or(Error::Language)
            .and_then(Lang::parse)
            .and_then(worker)
    } else {
        Err(Error::Failed)
    };
    Some(match res {
        Ok(v) => {
            if io::stdout().write_all(v.as_bytes()).is_ok() {
                0
            } else {
                8
            }
        }
        Err(err) => err as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const EN: &[u8] = include_bytes!("../tests/fixtures/eng.png");
    const RU: &[u8] = include_bytes!("../tests/fixtures/rus.png");
    #[test]
    fn png_is_only_grayscale_pixels() {
        for data in [EN, RU] {
            let pgm = pixels(data).unwrap();
            let hdr = b"P5\n560 110\n255\n";
            assert!(pgm.starts_with(hdr));
            assert_eq!(pgm.len(), hdr.len() + 560 * 110);
            assert!(pgm[hdr.len()..].contains(&0));
            assert!(pgm[hdr.len()..].contains(&255));
        }
    }
    #[test]
    fn invalid_inputs_and_dimensions() {
        assert_eq!(pixels(b"not an image"), Err(Error::Image));
        assert_eq!(pixels(&EN[..32]), Err(Error::Image));
        let mut b = vec![];
        {
            let mut e = png::Encoder::new(&mut b, 3001, 1);
            e.set_color(png::ColorType::Grayscale);
            e.set_depth(png::BitDepth::Eight);
            e.write_header()
                .unwrap()
                .write_image_data(&vec![128; 3001])
                .unwrap();
        }
        assert_eq!(pixels(&b), Err(Error::Image));
        assert_eq!(Lang::parse("../rus"), Err(Error::Language));
        assert_eq!(bounded(&b[..], 3, Error::Image), Err(Error::Image));
    }
    #[test]
    fn empty_text_controls_and_output_cap() {
        assert_eq!(clean_text(b"  \x00\x0c\n".to_vec()).unwrap(), "");
        assert_eq!(clean_text(vec![255]), Err(Error::Output));
        assert_eq!(
            bounded(&[0u8; 10][..], 5, Error::Output),
            Err(Error::Output)
        );
    }
    #[cfg(unix)]
    #[test]
    fn supervisor_cancels_and_times_out() {
        let mut c = Command::new("/usr/bin/sleep");
        c.arg("2");
        assert_eq!(
            pipe(
                c,
                vec![],
                &AtomicBool::new(false),
                Duration::from_millis(50)
            ),
            Err(Error::TimedOut)
        );
        assert_eq!(
            pipe(
                Command::new("/bin/false"),
                vec![],
                &AtomicBool::new(true),
                Duration::from_secs(2)
            ),
            Err(Error::Cancelled)
        );
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "Requires explicitly supplied synthetic QA language directory and system Tesseract"]
    fn real_offline_russian_and_english() {
        use sha2::{Digest, Sha256};
        let model =
            std::env::var_os("AURORA_TEST_ONLY_MODEL_DIR").expect("synthetic QA model directory");
        let p = Path::new(&model);
        for (lang, im, expected, sha) in [
            (
                Lang::Rus,
                RU,
                "АВРОРА ТЕКСТ 42",
                "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225",
            ),
            (
                Lang::Eng,
                EN,
                "AURORA LOCAL 42",
                "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
            ),
        ] {
            let m = std::fs::read(p.join(format!("{}.traineddata", lang.code()))).unwrap();
            assert_eq!(format!("{:x}", Sha256::digest(m)), sha);
            let text = recognize(
                Path::new("/usr/bin/tesseract"),
                p,
                lang,
                pixels(im).unwrap(),
            )
            .unwrap();
            println!("{}: {}", lang.code(), text);
            assert_eq!(text, expected)
        }
    }
}

#[cfg(all(test, windows))]
mod windows_lifetime_tests {
    use super::*;
    use std::{
        cell::RefCell,
        os::windows::io::{AsHandle, AsRawHandle, OwnedHandle},
    };
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::{JobObjects::AssignProcessToJobObject, Threading::WaitForSingleObject},
    };
    #[test]
    #[ignore = "short-lived child entry point, started only by the owned-process lifetime gate"]
    fn owned_child_fixture() {
        if std::env::var_os("AURORA_TEST_ONLY_SLEEP_CHILD").is_some() {
            std::thread::sleep(Duration::from_secs(8));
        }
    }
    #[test]
    fn exact_owned_child_exits_on_assignment_error_cancel_and_timeout() {
        for expected in [Error::Failed, Error::Cancelled, Error::TimedOut] {
            let retained = RefCell::new(None::<OwnedHandle>);
            let stop = AtomicBool::new(false);
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "windows_lifetime_tests::owned_child_fixture",
                "--ignored",
                "--nocapture",
            ])
            .env("AURORA_TEST_ONLY_SLEEP_CHILD", "1");
            let r = pipe_guarded(cmd, vec![], &stop, Duration::from_millis(150), |child| {
                // Keep a second handle to exactly this process generation for independent
                // exit observation. PID enumeration could accidentally test a reused ID.
                retained.replace(Some(child.as_handle().try_clone_to_owned().unwrap()));
                if expected == Error::Failed {
                    // SAFETY: deliberately invalid job handle only; the owned fixture
                    // process handle is valid. The OS rejects the assignment.
                    assert_eq!(
                        unsafe {
                            AssignProcessToJobObject(std::ptr::null_mut(), child.as_raw_handle())
                        },
                        0
                    );
                    return Err(Error::Failed);
                }
                let guard = win::job(child)?;
                if expected == Error::Cancelled {
                    stop.store(true, Ordering::Release)
                }
                Ok(guard)
            });
            assert_eq!(r, Err(expected));
            let handle = retained.into_inner().expect("child must have started");
            // SAFETY: a retained valid handle to this exact synthetic child, bounded wait.
            assert_eq!(
                unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) },
                WAIT_OBJECT_0,
                "{expected:?} left a live child"
            );
        }
    }
}
