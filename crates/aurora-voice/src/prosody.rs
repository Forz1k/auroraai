//! Private experimental Baya backend. Explicit manual enrollment plus a
//! session opt-in; trusted self-contained local runtime, no shell or downloads.
//! Worker code and lexicon are compiled into this binary. Model package and
//! interpreter are checked before use. Not isolation from a compromised owner.
use crate::{
    bundle_identity, home, play_wave, render_uncached,
    speech_policy::{self, Policy},
    Profile,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, IsTerminal, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::JobObjects::*;
const MODEL: &str = "04cc9b1d08ce38bcaa9d02c488d80d3e6806d17f7eaa7c95982f36a3cbf50b2e";
const MODEL_SIZE: u64 = 147_664_410;
const CONFIG: &str = "voice-a-runtime-v1.json";
const MAX_RUNTIME: u64 = 6 * 1024 * 1024 * 1024;
const MAX_LEAVES: usize = 50_000;
const MAX_REQUEST: usize = 16 * 1024;
const MAX_WAV: usize = 6 * 1024 * 1024;
const BOOTSTRAP: &str = include_str!("../../../scripts/prosody_bootstrap.py");
fn other(s: &str) -> io::Error {
    io::Error::other(s)
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
// Local drive only. Do not follow junctions, symbolic links or device/UNC paths.
fn local(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || path.components().any(|c| match c {
            Component::ParentDir | Component::CurDir => true,
            Component::Normal(n) => n.to_str().is_none_or(|s| {
                s.ends_with(['.', ' ']) || s.contains(':') || s.chars().any(char::is_control)
            }),
            _ => false,
        })
    {
        return Err(other("Допустим только локальный однозначный путь"));
    }
    for p in path.ancestors() {
        let m = fs::symlink_metadata(p)?;
        if m.is_symlink() || m.file_attributes() & 0x400 != 0 {
            return Err(other("Ссылки и reparse points не поддерживаются"));
        }
    }
    Ok(())
}
fn pin(path: &Path) -> io::Result<File> {
    local(path)?;
    // FILE_SHARE_READ only: no write/delete share for the pinned file.
    let f = OpenOptions::new().read(true).share_mode(1).open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.file_attributes() & 0x400 != 0 {
        return Err(other("Ожидается обычный файл"));
    }
    Ok(f)
}
fn hash_file(f: &File, cap: u64, started: Instant) -> io::Result<(String, u64)> {
    hash_with_timeout(f, cap, started, Duration::from_secs(120), &|| false)
}
fn hash_with_timeout(
    mut f: &File,
    cap: u64,
    started: Instant,
    limit: Duration,
    cancelled: &impl Fn() -> bool,
) -> io::Result<(String, u64)> {
    let mut sha = Sha256::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if started.elapsed() > limit {
            return Err(other("Истекло время проверки локального runtime"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or_else(|| other("Размер"))?;
        if total > cap {
            return Err(other("Превышен размер проверяемого runtime"));
        }
        sha.update(&buf[..n]);
    }
    Ok((format!("{:x}", sha.finalize()), total))
}
/// Dedicated helper must come from the same existing manifest as the currently
/// running Desktop. No launch/probe of the old voice-studio executable, nor any
/// arbitrary manifest path. File pin is held through owned process creation.
pub struct ApprovedHelper {
    path: PathBuf,
    _directory: File,
    _manifest: File,
    _desktop: File,
    _helper: File,
}
impl ApprovedHelper {
    pub fn path(&self) -> &Path {
        &self.path
    }
}
pub fn verified_approved_helper(cancelled: impl Fn() -> bool) -> io::Result<ApprovedHelper> {
    if cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let current = std::env::current_exe()?;
    let root = current
        .parent()
        .ok_or_else(|| other("Некорректный комплект Aurora"))?;
    let installed = aurora_layout::installed_profile()?.is_some();
    verify_approved_bundle(root, &current, installed, &cancelled)
}
// Handle-level no-reparse check. Deny rename/delete of the package root and
// write/delete of the three exact files for the duration of process creation.
// This is consistency in a trusted, immutable package, not same-user attestation.
fn pin_package(path: &Path, directory: bool) -> io::Result<File> {
    local(path)?;
    const OPEN_REPARSE_POINT: u32 = 0x00200000;
    const BACKUP_SEMANTICS: u32 = 0x02000000;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(if directory { 3 } else { 1 })
        .custom_flags(OPEN_REPARSE_POINT | if directory { BACKUP_SEMANTICS } else { 0 })
        .open(path)?;
    let m = file.metadata()?;
    if m.file_attributes() & 0x400 != 0
        || (directory && !m.is_dir())
        || (!directory && !m.is_file())
    {
        return Err(other("Необычный объект комплекта Aurora"));
    }
    Ok(file)
}
fn verify_approved_bundle(
    root: &Path,
    current: &Path,
    installed: bool,
    cancelled: &impl Fn() -> bool,
) -> io::Result<ApprovedHelper> {
    if cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let denied = || other("Требуется согласованный комплект Aurora и Voice A с SHA-256 манифестом");
    if current.parent() != Some(root)
        || !current
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("aurora-desktop.exe"))
    {
        return Err(denied());
    }
    let directory = pin_package(root, true)?;
    let root_final = root.canonicalize()?;
    let manifest_path = root.join(if installed {
        "INSTALLED_FILES.sha256"
    } else {
        "SHA256SUMS.txt"
    });
    let path = root.join("aurora-approved-voice.exe");
    // Canonical parent check before opening and again after hashing held files.
    let same_parent = || -> io::Result<bool> {
        for p in [manifest_path.as_path(), current, path.as_path()] {
            local(p)?;
            if p.canonicalize()?.parent() != Some(root_final.as_path()) {
                return Ok(false);
            }
        }
        Ok(root.canonicalize()? == root_final)
    };
    if !same_parent()? {
        return Err(denied());
    }
    let mf = pin_package(&manifest_path, false)?;
    if mf.metadata()?.len() > bundle_identity::MAX_MANIFEST as u64 {
        return Err(denied());
    }
    let mut bytes = Vec::new();
    (&mf)
        .take((bundle_identity::MAX_MANIFEST + 1) as u64)
        .read_to_end(&mut bytes)?;
    let expected = bundle_identity::expected(&bytes)?;
    let desktop = pin_package(current, false)?;
    let helper = pin_package(&path, false)?;
    if desktop.metadata()?.len() > bundle_identity::MAX_EXE
        || helper.metadata()?.len() > bundle_identity::MAX_EXE
    {
        return Err(denied());
    }
    let start = Instant::now();
    let limit = Duration::from_secs(15);
    if hash_with_timeout(&desktop, bundle_identity::MAX_EXE, start, limit, cancelled)?.0
        != expected.desktop
        || hash_with_timeout(&helper, bundle_identity::MAX_EXE, start, limit, cancelled)?.0
            != expected.helper
    {
        return Err(denied());
    }
    if cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !same_parent()? {
        return Err(denied());
    }
    Ok(ApprovedHelper {
        path,
        _directory: directory,
        _manifest: mf,
        _desktop: desktop,
        _helper: helper,
    })
}
fn runtime_digest(root: &Path) -> io::Result<String> {
    local(root)?;
    if !root.is_dir() {
        return Err(other("Нужен каталог самодостаточного Python"));
    }
    let started = Instant::now();
    let mut todo = vec![root.to_owned()];
    let mut files = Vec::new();
    let mut entries = 0usize;
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(dir)? {
            if started.elapsed() > Duration::from_secs(120) {
                return Err(other("Истекло время проверки локального runtime"));
            }
            entries += 1;
            if entries > MAX_LEAVES {
                return Err(other("Слишком много объектов runtime"));
            }
            let p = entry?.path();
            local(&p)?;
            let m = fs::symlink_metadata(&p)?;
            if m.is_dir() {
                todo.push(p);
            } else if m.is_file() {
                files.push(p);
            } else {
                return Err(other("Необычный объект runtime"));
            }
        }
    }
    // Hash name + length + leaf SHA. Includes Python, DLLs and local site
    // packages. Any changed or newly added file invalidates enrollment.
    files.sort();
    let mut folded = std::collections::HashSet::new();
    let mut tree = Sha256::new();
    let mut total = 0u64;
    for p in files {
        let rel = p.strip_prefix(root).map_err(io::Error::other)?;
        let name = rel.to_str().ok_or_else(|| other("Имя файла runtime"))?;
        if !folded.insert(name.to_lowercase()) {
            return Err(other("Неоднозначные имена runtime"));
        }
        let f = pin(&p)?;
        let (h, n) = hash_file(&f, MAX_RUNTIME - total, started)?;
        total += n;
        tree.update((name.len() as u64).to_le_bytes());
        tree.update(name.as_bytes());
        tree.update(n.to_le_bytes());
        tree.update(h.as_bytes());
    }
    Ok(format!("{:x}", tree.finalize()))
}
fn model_pin(path: &Path) -> io::Result<File> {
    let f = pin(path)?;
    if f.metadata()?.len() != MODEL_SIZE || hash_file(&f, MODEL_SIZE, Instant::now())?.0 != MODEL {
        return Err(other("Не совпадает точная модель Baya"));
    }
    // Python reopens and copies it into a private sealed file; it independently
    // verifies bytes again before Torch package deserialization.
    Ok(f)
}
#[derive(Clone)]
struct Receipt {
    root: PathBuf,
    runtime_hash: String,
    model: PathBuf,
    speech: Option<PathBuf>,
}
fn text<'a>(v: &'a Value, k: &str) -> io::Result<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| other("Формат регистрации Voice A"))
}
fn receipt(v: &Value) -> io::Result<Receipt> {
    let o = v
        .as_object()
        .ok_or_else(|| other("Формат регистрации Voice A"))?;
    if o.len() != 5 || v.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(other("Формат регистрации Voice A"));
    }
    let root = PathBuf::from(text(v, "runtime")?);
    let model = PathBuf::from(text(v, "model")?);
    let runtime_hash = text(v, "runtime_sha256")?.to_owned();
    if !hex(&runtime_hash) {
        return Err(other("Формат SHA-256 runtime"));
    }
    let speech = match v.get("speech") {
        Some(Value::Null) => None,
        Some(Value::String(s)) => Some(PathBuf::from(s)),
        _ => return Err(other("Формат ASR")),
    };
    Ok(Receipt {
        root,
        runtime_hash,
        model,
        speech,
    })
}
fn read_config() -> io::Result<(Receipt, String)> {
    let f = pin(&home()?.join(CONFIG))?;
    let mut payload = Vec::new();
    f.take(8193).read_to_end(&mut payload)?;
    if payload.len() > 8192 {
        return Err(other("Конфигурация Voice A слишком велика"));
    }
    let r = receipt(&serde_json::from_slice(&payload).map_err(io::Error::other)?)?;
    Ok((r, digest(&payload)))
}
pub struct Offer {
    pub digest: String,
    pub label: String,
}
pub fn offer() -> io::Result<Offer> {
    let (r, digest) = read_config()?;
    // Receipt is only a saved request, not verification or a running model.
    Ok(Offer {
        digest,
        label: format!(
            "Локальный Python: {} · {} · SHA {}…",
            r.root.display(),
            if r.speech.is_some() {
                "автопросодия (после проверки)"
            } else {
                "только темп Baya"
            },
            &r.runtime_hash[..12]
        ),
    })
}
pub fn enroll(root: &Path, model: &Path, speech: Option<&Path>) -> io::Result<()> {
    if !io::stdin().is_terminal() {
        return Err(other(
            "Регистрация Voice A только из интерактивного терминала",
        ));
    }
    let _exe = pin(&root.join("python.exe"))?;
    let _model = model_pin(model)?;
    if let Some(p) = speech {
        local(p)?;
        if !p.is_dir() {
            return Err(other("Нужен существующий каталог ASR"));
        }
    }
    let runtime_hash = runtime_digest(root)?;
    let config = home()?.join(CONFIG);
    fs::create_dir_all(config.parent().ok_or_else(|| other("Профиль"))?)?;
    local(config.parent().unwrap())?;
    // Enrollment never enables the voice. Refuse to overwrite an existing
    // registration; explicit disconnect removes only this owned receipt.
    let v = json!({"version":1,"runtime":root.to_str().ok_or_else(||other("Путь"))?,
         "runtime_sha256":runtime_hash,"model":model.to_str().ok_or_else(||other("Путь"))?,
         "speech":speech.map(|p|p.to_str().ok_or_else(||other("Путь"))).transpose()?});
    let payload = serde_json::to_vec(&v).map_err(io::Error::other)?;
    if payload.len() > 8192 {
        return Err(other("Конфигурация слишком велика"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(config)?;
    file.write_all(&payload)?;
    file.sync_all()?;
    println!("REGISTERED_NOT_ENABLED");
    Ok(())
}
pub fn disconnect() -> io::Result<()> {
    if !io::stdin().is_terminal() {
        return Err(other(
            "Отключение Voice A только из интерактивного терминала",
        ));
    }
    let path = home()?.join(CONFIG);
    let _f = pin(&path)?;
    drop(_f);
    fs::remove_file(path)?;
    println!("DISCONNECTED_RUNTIME_UNCHANGED");
    Ok(())
}

fn bundle() -> io::Result<Vec<u8>> {
    serde_json::to_vec(&json!({
        "voice_a":include_str!("../../../scripts/voice_a.py"),
        "prosody_plan":include_str!("../../../scripts/prosody_plan.py"),
        "context_focus_v2":include_str!("../../../scripts/context_focus_v2.py"),
        "voice_prosody_worker":include_str!("../../../scripts/voice_prosody_worker.py"),
        "lexicon":include_str!("pronounce-ru.tsv"),
        "speech_hashes":include_str!("../../aurora-audio/src/sha256.txt")
    }))
    .map_err(io::Error::other)
}
fn job(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: identical owned-kill-on-close JobObjects pattern as Desktop Worker.
    unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let guard = OwnedHandle::from_raw_handle(h);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            h,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(h, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(guard)
    }
}
fn write_frame(out: &mut impl Write, body: &[u8], limit: usize) -> io::Result<()> {
    if body.is_empty() || body.len() > limit {
        return Err(other("Frame limit"));
    }
    out.write_all(&(body.len() as u32).to_le_bytes())?;
    out.write_all(body)?;
    out.flush()
}
fn read_frame(inp: &mut impl Read, limit: usize, empty: bool) -> io::Result<Vec<u8>> {
    let mut buf = [0u8; 4];
    inp.read_exact(&mut buf)?;
    let n = u32::from_le_bytes(buf) as usize;
    if n > limit || (n == 0 && !empty) {
        return Err(other("Frame limit"));
    }
    let mut buf = vec![0u8; n];
    inp.read_exact(&mut buf)?;
    Ok(buf)
}
fn validated_wav(w: &[u8]) -> bool {
    // Private worker contract: canonical 44-byte PCM16/48kHz/mono only.
    // No embedded RIFF chunks, arbitrary codecs, paths, or silent result.
    if !(46..=MAX_WAV).contains(&w.len()) || !w.len().is_multiple_of(2) {
        return false;
    }
    let n = |i: usize| u32::from_le_bytes(w[i..i + 4].try_into().unwrap()) as usize;
    &w[..4] == b"RIFF"
        && n(4) + 8 == w.len()
        && &w[8..16] == b"WAVEfmt "
        && n(16) == 16
        && w[20..24] == [1, 0, 1, 0]
        && n(24) == 48_000
        && n(28) == 96_000
        && w[32..36] == [2, 0, 16, 0]
        && &w[36..40] == b"data"
        && n(40) + 44 == w.len()
        && w[44..].iter().any(|v| *v != 0)
}
struct Reply {
    status: String,
    audio: Vec<u8>,
}
fn response(inp: &mut impl Read, id: u32) -> io::Result<Reply> {
    let h = read_frame(inp, 1024, false)?;
    let v: Value = serde_json::from_slice(&h).map_err(io::Error::other)?;
    let status = text(&v, "status")?;
    if v.as_object().map(|o| o.len()) != Some(3)
        || v.get("id").and_then(Value::as_u64) != Some(id as u64)
        || text(&v, "model_sha256")? != MODEL
    {
        return Err(other("Неверный ответ Voice A"));
    }
    let audio = read_frame(inp, MAX_WAV, true)?;
    let ok = if id == 0 {
        matches!(status, "READY_AUTO" | "READY_RATE") && audio.is_empty()
    } else if status == "ERROR" {
        audio.is_empty()
    } else {
        matches!(status, "BAYA_AUTO" | "BAYA_RATE_ONLY" | "BAYA_UNALIGNED") && validated_wav(&audio)
    };
    if !ok {
        return Err(other("Неверный WAV или статус"));
    }
    Ok(Reply {
        status: status.to_owned(),
        audio,
    })
}

struct Sidecar {
    child: Child,
    guard: Option<OwnedHandle>,
    _exe: File,
    _model: File,
    tx: Option<SyncSender<(u32, String)>>,
    rx: Receiver<io::Result<Reply>>,
    thread: Option<JoinHandle<()>>,
    id: u32,
}
impl Sidecar {
    fn start(expected: &str) -> io::Result<Self> {
        if !hex(expected) {
            return Err(other("Нет подтвержденной регистрации"));
        }
        let (r, sha) = read_config()?;
        if sha != expected {
            return Err(other("Изменена регистрация Voice A"));
        }
        local(&r.root)?;
        let exe = r.root.join("python.exe");
        let exe_pin = pin(&exe)?;
        if runtime_digest(&r.root)? != r.runtime_hash {
            return Err(other("Изменен Python runtime"));
        }
        let mp = model_pin(&r.model)?;
        if let Some(p) = &r.speech {
            local(p)?;
        }
        let mut cmd = Command::new(&exe);
        // No PATH lookup, shell, Python user site, environment-based imports,
        // mutable worker script path, or automatic package acquisition.
        cmd.args(["-I", "-B", "-S", "-c", BOOTSTRAP])
            .arg(&r.root)
            .arg(&r.model)
            .arg(r.speech.as_ref().map(|p| p.as_os_str()).unwrap_or_default())
            .current_dir(&r.root)
            .env_clear()
            .env("TEMP", std::env::temp_dir())
            .env("TMP", std::env::temp_dir());
        if let Some(s) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", s);
        }
        let mut child = cmd
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let guard = match job(&child) {
            Ok(j) => j,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| other("Нет канала worker"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| other("Нет канала worker"))?;
        let (tx, commands) = mpsc::sync_channel::<(u32, String)>(1);
        let (replies, rx) = mpsc::sync_channel::<io::Result<Reply>>(1);
        let th = thread::Builder::new().spawn(move || {
            let ready = bundle()
                .and_then(|b| write_frame(&mut stdin, &b, 256 * 1024))
                .and_then(|()| response(&mut stdout, 0));
            let success = ready.is_ok();
            if replies.send(ready).is_err() || !success {
                return;
            }
            while let Ok((id, text)) = commands.recv() {
                let next = serde_json::to_vec(&json!({"id":id,"text":text}))
                    .map_err(io::Error::other)
                    .and_then(|b| write_frame(&mut stdin, &b, MAX_REQUEST))
                    .and_then(|()| response(&mut stdout, id));
                let success = next.is_ok();
                if replies.send(next).is_err() || !success {
                    break;
                }
            }
        })?;
        let side = Self {
            child,
            guard: Some(guard),
            _exe: exe_pin,
            _model: mp,
            tx: Some(tx),
            rx,
            thread: Some(th),
            id: 0,
        };
        side.rx
            .recv_timeout(Duration::from_secs(90))
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Не ответил Voice A"))??;
        Ok(side)
    }
    fn request(&mut self, text: &str) -> io::Result<Reply> {
        if text.is_empty() || text.len() > 2048 || text.contains('\0') {
            return Err(other("Текст Voice A превышает контракт"));
        }
        self.id = self.id.checked_add(1).ok_or_else(|| other("ID overflow"))?;
        self.tx
            .as_ref()
            .ok_or_else(|| other("Worker закрыт"))?
            .try_send((self.id, text.to_owned()))
            .map_err(io::Error::other)?;
        self.rx
            .recv_timeout(Duration::from_secs(45))
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Не ответил Voice A"))?
    }
}
impl Drop for Sidecar {
    fn drop(&mut self) {
        drop(self.tx.take());
        drop(self.guard.take()); // kill nested job including descendants
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
// Existing Desktop job still owns the entire service, so Escape/Stop closes
// playback and BOTH jobs. One response per submitted text; no restart loops.
pub fn service(expected: &str, silent: bool) -> io::Result<()> {
    service_with_policy(expected, silent, Policy::ExistingFallback)
}
// Re-check the small, pinned registration receipt at each strict fragment. An
// owner disconnect/re-enroll invalidates the captured digest; already audible
// audio cannot be recalled, but no additional fragment or DONE is acknowledged.
fn current_receipt(expected: &str) -> bool {
    hex(expected) && read_config().is_ok_and(|(_, digest)| digest == expected)
}
/// Separate owner-only route. An unavailable or failed enrolled Voice A is
/// terminal; never switch to WinRT or try downloading/registering another voice.
pub fn approved_service(expected: &str, silent: bool) -> io::Result<()> {
    service_with_policy(expected, silent, Policy::ApprovedOnly)
}
fn service_with_policy(expected: &str, silent: bool, policy: Policy) -> io::Result<()> {
    let profile = (!policy.strict()).then(Profile::load);
    // Strict mode begins with NO Sidecar. The first valid JSON input is sent
    // by Desktop only after the dedicated process was assigned to its owned Job.
    let (mut side, mut fallback) = speech_policy::initial(policy, || Sidecar::start(expected));
    let mut input = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take((MAX_REQUEST + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n > MAX_REQUEST {
            return Err(other("Строка voice service слишком велика"));
        }
        let payload: String = match serde_json::from_slice(&line) {
            Ok(s) => s,
            Err(_) => {
                println!("ERROR");
                if policy.strict() {
                    break;
                }
                continue;
            }
        };
        if payload.trim().is_empty() || payload.len() > 2048 || payload.contains('\0') {
            println!("ERROR");
            if policy.strict() {
                break;
            }
            continue;
        }
        if policy.strict() && side.is_none() {
            match Sidecar::start(expected) {
                Ok(s) => side = Some(s),
                Err(_) => {
                    println!("ERROR_VOICE_A_UNAVAILABLE");
                    break;
                }
            }
        }
        if policy.strict() && side.is_some() && !current_receipt(expected) {
            println!("ERROR_VOICE_A_UNAVAILABLE");
            break;
        }
        let reply = side.as_mut().map(|s| {
            s.request(&payload)
                .map(|r| (r.status, Arc::<[u8]>::from(r.audio)))
        });
        if policy.strict() && side.is_some() && !current_receipt(expected) {
            println!("ERROR_VOICE_A_UNAVAILABLE");
            break;
        }
        let decision = speech_policy::choose(policy, reply, &mut fallback, || {
            profile
                .as_ref()
                .and_then(|p| render_uncached(p, &payload).ok())
        });
        if decision.failed_sidecar {
            side = None;
        } // latch fallback or terminate, never restart loops
        match decision.audio {
            Some(w) => {
                // STATUS is informational, DONE acknowledges successful playback (or explicit silent QA).
                println!("STATUS_{}", decision.label.trim_start_matches("DONE_"));
                if silent || play_wave(w).is_ok() {
                    if policy.strict() && !current_receipt(expected) {
                        println!("ERROR_VOICE_A_UNAVAILABLE");
                        break;
                    }
                    println!("{}", decision.label);
                } else {
                    println!("ERROR");
                    if policy.strict() {
                        break;
                    }
                }
            }
            None => {
                if policy.strict() {
                    println!("ERROR_VOICE_A_UNAVAILABLE");
                    break;
                }
                println!("ERROR");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approved_voice_bundle_actual_pin_and_hash_refuse_legacy_mixed_or_absent() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!(
            "aurora-approved-bundle-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let owned = Fixture(root);
        let desktop = owned.0.join("aurora-desktop.exe");
        assert_eq!(
            verify_approved_bundle(&owned.0, &desktop, false, &|| true)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::Interrupted
        );
        let helper = owned.0.join("aurora-approved-voice.exe");
        let manifest = owned.0.join("SHA256SUMS.txt");
        fs::write(&desktop, b"synthetic desktop not executable").unwrap();
        fs::write(
            owned.0.join("aurora-voice-studio.exe"),
            b"legacy fixture not executable",
        )
        .unwrap();
        let legacy = format!(
            "{}  aurora-desktop.exe\n{}  aurora-voice-studio.exe\n",
            digest(b"synthetic desktop not executable"),
            digest(b"legacy fixture not executable")
        );
        fs::write(&manifest, legacy).unwrap();
        assert!(verify_approved_bundle(&owned.0, &desktop, false, &|| false).is_err());
        let exact = format!(
            "{}  aurora-desktop.exe\n{}  aurora-approved-voice.exe\n",
            digest(b"synthetic desktop not executable"),
            digest(b"approved fixture not executable")
        );
        fs::write(&manifest, &exact).unwrap();
        assert!(verify_approved_bundle(&owned.0, &desktop, false, &|| false).is_err());
        fs::write(&helper, b"legacy fixture not executable").unwrap();
        assert!(verify_approved_bundle(&owned.0, &desktop, false, &|| false).is_err());
        fs::write(&helper, b"approved fixture not executable").unwrap();
        // Verify bytes/pin only; never execute synthetic files. An active pin denies replacement writes.
        let checked = verify_approved_bundle(&owned.0, &desktop, false, &|| false).unwrap();
        assert_eq!(checked.path(), helper);
        for leaf in [&helper, &desktop, &manifest] {
            assert!(OpenOptions::new().write(true).open(leaf).is_err());
        }
        // Request DELETE access to the disposable directory without any delete operation;
        // the retained package-root pin denies renaming/deleting during process creation.
        assert!(OpenOptions::new()
            .access_mode(0x00010000)
            .share_mode(7)
            .custom_flags(0x02000000)
            .open(&owned.0)
            .is_err());
        drop(checked);
        assert!(fs::write(&desktop, b"mixed desktop").is_ok());
        assert!(verify_approved_bundle(&owned.0, &desktop, false, &|| false).is_err());
        fs::write(&desktop, b"synthetic desktop not executable").unwrap();
        fs::remove_file(&manifest).unwrap();
        assert!(verify_approved_bundle(&owned.0, &desktop, false, &|| false).is_err());
        fs::write(owned.0.join("INSTALLED_FILES.sha256"), exact).unwrap();
        assert!(verify_approved_bundle(&owned.0, &desktop, true, &|| false).is_ok());
    }

    fn wave() -> Vec<u8> {
        let mut w = Vec::new();
        w.extend(b"RIFF");
        w.extend(38u32.to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend([1, 0, 1, 0]);
        w.extend(48000u32.to_le_bytes());
        w.extend(96000u32.to_le_bytes());
        w.extend([2, 0, 16, 0]);
        w.extend(b"data");
        w.extend(2u32.to_le_bytes());
        w.extend([1, 0]);
        w
    }
    #[test]
    fn strict_wav() {
        let w = wave();
        assert!(validated_wav(&w));
        let mut x = w.clone();
        x[22] = 2;
        assert!(!validated_wav(&x));
        let mut x = w.clone();
        x[40] = 99;
        assert!(!validated_wav(&x));
        assert!(!validated_wav(&w[..44]));
    }
    #[test]
    fn reply_identity() {
        let mut f = Vec::new();
        write_frame(
            &mut f,
            serde_json::to_string(&json!({"id":2,"status":"BAYA_AUTO","model_sha256":MODEL}))
                .unwrap()
                .as_bytes(),
            1024,
        )
        .unwrap();
        write_frame(&mut f, &wave(), MAX_WAV).unwrap();
        assert_eq!(response(&mut &f[..], 2).unwrap().status, "BAYA_AUTO");
        assert!(response(&mut &f[..], 3).is_err());
    }
    #[test]
    fn reject_frame_size() {
        assert!(read_frame(&mut &u32::MAX.to_le_bytes()[..], 1024, false).is_err());
        assert!(read_frame(&mut &[0, 0, 0, 0][..], 1024, false).is_err());
    }
}
