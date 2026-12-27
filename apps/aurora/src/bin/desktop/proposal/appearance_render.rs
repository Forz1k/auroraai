//! Hosted-only native render check of the exact production owner panel. No
//! Runtime/profile/model/audio access, no listener and no desktop capture.
use super::*;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn report(root: &Path, status: &str, reason: &str, size: Option<[usize; 2]>) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(root.join("aurora-appearance-native.json"))?;
    serde_json::to_writer(&mut f,&serde_json::json!({"status":status,"reason":reason,"image_size":size,"synthetic_only":true,
        "same_production_panel":true,"provider":false,"mic":false,"listener":false,"physical":false})).map_err(io::Error::other)?;
    f.flush()
}
struct Fixture {
    panel: Panel,
    root: PathBuf,
    started: Instant,
    requested: bool,
    done: bool,
}
impl Fixture {
    fn finish(
        &mut self,
        ctx: &egui::Context,
        status: &str,
        reason: &str,
        size: Option<[usize; 2]>,
    ) {
        let _ = report(&self.root, status, reason, size);
        self.done = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
impl eframe::App for Fixture {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.done {
            return;
        }
        let mut probe = AppearanceUi::default();
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("NEXORA · локальный сценарий");
            // Rendering fixture deliberately disables opening a real listener.
            // Actual button/owner-grant behavior is tested by real egui input
            // and the independent synthetic Rust↔C# interop fixture.
            probe = self.panel.appearance_ui(ui, true, false, None);
        });
        if self.panel.session.is_some() || self.panel.ready.is_some() || self.panel.ticket.is_some()
        {
            self.panel.cancel();
            self.finish(
                ctx,
                "FAIL",
                "unexpected listener in render-only fixture",
                None,
            );
            return;
        }
        if let Some(image) = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let egui::Event::Screenshot {
                    viewport_id, image, ..
                } = e
                {
                    (*viewport_id == egui::ViewportId::ROOT).then(|| image.clone())
                } else {
                    None
                }
            })
        }) {
            let [w, h] = image.size;
            if w > 4096 || h > 4096 || w < 1 || h < 1 || image.pixels.len() != w * h {
                self.finish(
                    ctx,
                    "FAIL",
                    "native framebuffer dimensions invalid or exceeded fixture bound",
                    Some(image.size),
                );
                return;
            }
            let varied = image
                .pixels
                .iter()
                .take(100_000)
                .any(|p| *p != image.pixels[0])
                || image
                    .pixels
                    .iter()
                    .skip(100_000)
                    .any(|p| *p != image.pixels[0]);
            if w < 300
                || h < 150
                || image.pixels.len() != w * h
                || !varied
                || probe
                    .start
                    .is_none_or(|r| r.width() < 40. || r.height() < 10.)
            {
                self.finish(
                    ctx,
                    "FAIL",
                    "native framebuffer empty or expected control geometry absent",
                    Some(image.size),
                );
                return;
            }
            // Actual eframe-owned viewport pixels only, PPM to avoid a new image dependency.
            let result = (|| -> io::Result<()> {
                let mut f = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(self.root.join("aurora-appearance-native.ppm"))?;
                write!(f, "P6\n{w} {h}\n255\n")?;
                let mut rgb = Vec::with_capacity(w * h * 3);
                for color in &image.pixels {
                    rgb.extend_from_slice(&[color.r(), color.g(), color.b()]);
                }
                f.write_all(&rgb)?;
                f.flush()
            })();
            if result.is_err() {
                self.finish(
                    ctx,
                    "FAIL",
                    "could not save owned native framebuffer",
                    Some(image.size),
                );
            } else {
                self.finish(
                    ctx,
                    "PASS",
                    "actual owned eframe panel framebuffer",
                    Some(image.size),
                );
            }
            return;
        }
        if self.started.elapsed() > Duration::from_secs(12) {
            self.finish(
                ctx,
                "NOT_RUN",
                "native renderer provided no screenshot event before bounded deadline",
                None,
            );
            return;
        }
        if !self.requested && probe.start.is_some() {
            self.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
fn plain_dir(path: &Path) -> bool {
    path.ancestors().all(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
    })
}
// Start only in fresh hosted fixture, before any normal package lease/runtime.
pub(crate) fn hosted_appearance_render() -> i32 {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        || std::env::var("RUNNER_OS").as_deref() != Ok("Windows")
    {
        return 2;
    }
    let args: Vec<_> = std::env::args_os().skip(2).collect();
    if args.len() != 1 {
        return 2;
    }
    let root = PathBuf::from(&args[0]);
    let temp = std::env::temp_dir();
    let Some(parent) = root.parent() else {
        return 2;
    };
    let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
        return 2;
    };
    let Some(suffix) = name.strip_prefix("NEXORA-aurora-render-") else {
        return 2;
    };
    if !root.is_absolute()
        || suffix.len() != 32
        || !suffix.bytes().all(|b| b.is_ascii_hexdigit())
        || !plain_dir(parent)
    {
        return 2;
    }
    let (Ok(actual), Ok(allowed)) = (fs::canonicalize(parent), fs::canonicalize(&temp)) else {
        return 2;
    };
    if actual != allowed || fs::create_dir(&root).is_err() {
        return 2;
    }
    let root_for_app = root.clone();
    let result = eframe::run_native(
        "Aurora · synthetic NEXORA render",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([640., 340.]),
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            let panel = Panel {
                appearance_draft: "Синтетическая ночь".to_owned(),
                ..Default::default()
            };
            Ok(Box::new(Fixture {
                panel,
                root: root_for_app,
                started: Instant::now(),
                requested: false,
                done: false,
            }))
        }),
    );
    if result.is_err() && !root.join("aurora-appearance-native.json").exists() {
        let _ = report(
            &root,
            "NOT_RUN",
            "native renderer initialization returned an error",
            None,
        );
    }
    if !root.join("aurora-appearance-native.json").exists() {
        let _ = report(
            &root,
            "NOT_RUN",
            "native window ended without a framebuffer receipt",
            None,
        );
    }
    if root.join("aurora-appearance-native.json").is_file() {
        0
    } else {
        1
    }
}
