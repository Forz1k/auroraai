use super::owned_start::OwnedStart;
use std::{
    io::{self, BufRead, BufReader, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::Ordering,
        mpsc::{sync_channel, Receiver, SyncSender},
    },
};
use windows_sys::Win32::System::JobObjects::*;
pub struct Worker {
    child: Child,
    _guard: OwnedHandle,
    input: SyncSender<String>,
    pub lines: Receiver<String>,
}
impl Worker {
    pub fn start(mut cmd: Command, ctx: eframe::egui::Context) -> io::Result<Self> {
        let mut child = cmd
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let guard = match guard(&child) {
            Ok(g) => g,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (input, rx) = sync_channel::<String>(6);
        let (tx, lines) = sync_channel::<String>(64);
        std::thread::spawn(move || {
            let mut pipe = stdin;
            for line in rx {
                if writeln!(pipe, "{line}").is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                // Meter/partial events are data, not a reason to run an animation loop.
                let meter = line.starts_with("LEVEL ") || line.starts_with("PART ");
                if tx.send(line).is_err() {
                    break;
                }
                if meter {
                    ctx.request_repaint_after(std::time::Duration::from_millis(60));
                } else {
                    ctx.request_repaint();
                }
            }
            // Disconnect follows the final queued record, then wakes an otherwise idle UI.
            drop(tx);
            ctx.request_repaint()
        });
        Ok(Self {
            child,
            _guard: guard,
            input,
            lines,
        })
    }
    pub fn send(&self, s: &str) -> bool {
        self.input.try_send(s.into()).is_ok()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn guard(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: job handle is owned once. The child's process handle is borrowed only during assignment.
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
pub fn program(file: &str) -> io::Result<Command> {
    Ok(Command::new(std::env::current_exe()?.with_file_name(file)))
}
pub fn mic(ctx: &eframe::egui::Context) -> io::Result<Worker> {
    let root = if let Some(dir) = aurora_layout::installed_profile()? {
        dir.join("speech-0.22")
    } else {
        std::env::var_os("AURORA_SPEECH")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                    .join("Aurora/speech-0.22")
            })
    };
    if !root.join("vosk/libvosk.dll").is_file() {
        return Err(io::Error::other(
            "Установите модель через scripts/install-speech.ps1",
        ));
    }
    let mut cmd = program("aurora-listen.exe")?;
    cmd.arg("--dll")
        .arg(root.join("vosk/libvosk.dll"))
        .arg("--model")
        .arg(root.join("vosk-model-small-ru-0.22"))
        .args(["--mic", "--service", "--paused"]);
    if let Ok(name) = std::env::var("AURORA_WAKE") {
        cmd.arg("--wake").arg(name);
    }
    Worker::start(cmd, ctx.clone())
}
pub fn speaker(ctx: &eframe::egui::Context, voice_a: Option<&str>) -> io::Result<Worker> {
    let mut cmd = program("aurora-voice-studio.exe")?;
    if let Some(digest) = voice_a {
        cmd.arg("--prosody-service").arg(digest);
    } else {
        cmd.arg("--service");
    }
    Worker::start(cmd, ctx.clone())
}

/// Strictly the existing enrolled Voice A backend; no WinRT fallback for this explicit route.
pub(super) fn speaker_approved(
    ctx: &eframe::egui::Context,
    digest: &str,
) -> io::Result<OwnedStart<io::Result<Worker>>> {
    let (wake, worker_ctx) = (ctx.clone(), ctx.clone());
    let digest = digest.to_owned();
    OwnedStart::start(
        move |cancel| {
            // Never ask the legacy studio about a new flag. File identity checking
            // is on this owned start thread, and observes cancellation between reads.
            let helper =
                aurora_voice::prosody::verified_approved_helper(|| cancel.load(Ordering::Acquire))?;
            if cancel.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let mut cmd = Command::new(helper.path());
            cmd.arg("--play").arg(digest);
            Worker::start(cmd, worker_ctx) // all pins held through spawn; no input before job assignment
        },
        move || wake.request_repaint(),
    )
}
