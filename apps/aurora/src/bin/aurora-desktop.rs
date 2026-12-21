#![windows_subsystem = "windows"]
use aurora_core::{Assistant, Source, HELP};
use eframe::egui::{self, Color32 as C, RichText as T, Vec2};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{channel, Receiver, Sender},
    time::Duration,
};
const MINT: C = C::from_rgb(103, 231, 211);
const BG: C = C::from_rgb(12, 18, 30);
const CARD: C = C::from_rgb(23, 33, 50);
fn child(name: &str) -> std::io::Result<Command> {
    let mut c = Command::new(std::env::current_exe()?.with_file_name(name));
    c.creation_flags(0x08000000);
    Ok(c)
}
fn listen() -> std::io::Result<Child> {
    let root = std::env::var_os("AURORA_SPEECH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                .join("Aurora/speech-0.22")
        });
    if !root.join("vosk/libvosk.dll").is_file() {
        return Err(std::io::Error::other(
            "Установите речь через scripts/install-speech.ps1",
        ));
    }
    child("aurora-listen.exe")?
        .arg("--dll")
        .arg(root.join("vosk/libvosk.dll"))
        .arg("--model")
        .arg(root.join("vosk-model-small-ru-0.22"))
        .args(["--mic", "--once", "--direct", "--seconds", "12"])
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
}
fn speak(text: &str) -> std::io::Result<Child> {
    let mut p = child("aurora-cli.exe")?
        .arg("--speak")
        .stdin(Stdio::piped())
        .spawn()?;
    let mut pipe = p.stdin.take().unwrap();
    let data = text.to_owned();
    std::thread::spawn(move || {
        let _ = pipe.write_all(data.as_bytes());
    });
    Ok(p)
}
enum Event {
    Part(String),
    Done(Result<(), String>),
}
struct Desktop {
    jobs: Sender<(Source, String, Sender<Event>)>,
    stream: Option<Receiver<Event>>,
    process: Option<Child>,
    mic: bool,
    voice: bool,
    question: String,
    log: Vec<(String, String)>,
    error: String,
    model: String,
}
impl Desktop {
    fn new(ctx: egui::Context) -> Self {
        let (jobs, rx) = channel::<(Source, String, Sender<Event>)>();
        let model = std::env::var("AURORA_MODEL").unwrap_or_else(|_| "qwen2.5:1.5b".into());
        std::thread::spawn(move || {
            let mut app = Assistant::open().map_err(|e| e.to_string());
            for (source, q, out) in rx {
                if out.send(Event::Part(String::new())).is_err() {
                    continue;
                }
                let res = match &mut app {
                    Ok(a) => a
                        .ask(source, &q, |s| {
                            let ok = out.send(Event::Part(s.into())).is_ok();
                            ctx.request_repaint();
                            ok
                        })
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.clone()),
                };
                let _ = out.send(Event::Done(res));
                ctx.request_repaint();
            }
        });
        Self {
            jobs,
            stream: None,
            process: None,
            mic: false,
            voice: false,
            question: String::new(),
            log: vec![],
            error: String::new(),
            model,
        }
    }
    fn submit(&mut self, src: Source, q: String) {
        if q.trim().is_empty() {
            return;
        }
        let (tx, rx) = channel();
        self.error.clear();
        if self.jobs.send((src, q.clone(), tx)).is_err() {
            self.error = "Ядро недоступно".into();
            return;
        }
        self.stream = Some(rx);
        if self.log.len() >= 60 {
            self.log.remove(0);
        }
        self.log.push((q, String::new()));
    }
    fn stop(&mut self) {
        if let Some(mut p) = self.process.take() {
            let _ = p.kill();
            let _ = p.wait();
        }
        self.stream = None;
        self.mic = false;
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(p) = &mut self.process {
            ctx.request_repaint_after(Duration::from_millis(60));
            match p.try_wait() {
                Ok(Some(status)) => {
                    let mut p = self.process.take().unwrap();
                    let _ = p.wait();
                    let mic = std::mem::take(&mut self.mic);
                    if !status.success() {
                        self.error =
                            "Ошибка голосового процесса. Проверьте устройство и модель.".into()
                    } else if mic {
                        let mut s = String::new();
                        if p.stdout.take().unwrap().read_to_string(&mut s).is_ok()
                            && !s.trim().is_empty()
                        {
                            self.submit(Source::Speech, s.trim().into())
                        } else {
                            self.error = "Речь не распознана".into()
                        }
                    }
                }
                Err(e) => {
                    self.stop();
                    self.error = e.to_string()
                }
                _ => (),
            }
        }
        while let Some(rx) = &self.stream {
            match rx.try_recv() {
                Ok(Event::Part(s)) => self.log.last_mut().unwrap().1.push_str(&s),
                Ok(Event::Done(r)) => {
                    self.stream = None;
                    if let Err(e) = r {
                        self.error = e
                    } else if self.voice {
                        match speak(&self.log.last().unwrap().1) {
                            Ok(p) => self.process = Some(p),
                            Err(e) => self.error = e.to_string(),
                        }
                    }
                    ctx.request_repaint()
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.stream = None;
                    self.error = "Связь с ядром потеряна".into()
                }
                _ => break,
            }
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop()
    }
}
impl eframe::App for Desktop {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        let busy = self.process.is_some() || self.stream.is_some();
        let state = if self.mic {
            "Микрофон включён · до 12 с"
        } else if self.process.is_some() {
            "Говорю"
        } else if self.stream.is_some() {
            "Обрабатываю"
        } else {
            "Микрофон выключен"
        };
        let frame = || egui::Frame::new().fill(BG).inner_margin(22);
        egui::TopBottomPanel::top("head")
            .frame(frame())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(T::new("A U R O R A").strong().size(21.).color(MINT));
                    ui.separator();
                    ui.label(T::new(&self.model).weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.colored_label(if busy { MINT } else { C::LIGHT_GRAY }, state);
                    });
                });
            });
        egui::TopBottomPanel::bottom("composer")
            .frame(frame())
            .show(ctx, |ui| {
                if !self.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &self.error);
                }
                ui.horizontal(|ui| {
                    let field = ui.add_sized(
                        [ui.available_width() - 132., 38.],
                        egui::TextEdit::singleline(&mut self.question)
                            .hint_text("Сообщение или команда…")
                            .margin(10.),
                    );
                    if busy {
                        if ui.button("Остановить").clicked() {
                            self.stop();
                            self.error = "Остановлено".into()
                        }
                    } else if ui
                        .add_sized(
                            [120., 38.],
                            egui::Button::new(T::new("Отправить").color(BG)).fill(MINT),
                        )
                        .clicked()
                        || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        let q = std::mem::take(&mut self.question);
                        self.submit(Source::Keyboard, q);
                        field.request_focus();
                    }
                });
                ui.add_space(9.);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Сказать"))
                        .clicked()
                    {
                        self.error.clear();
                        match listen() {
                            Ok(p) => {
                                self.process = Some(p);
                                self.mic = true
                            }
                            Err(e) => self.error = e.to_string(),
                        }
                    }
                    ui.checkbox(&mut self.voice, "Озвучивать");
                    for cmd in ["Система", "Время", "Память", "Журнал", "Помощь"]
                    {
                        if ui.add_enabled(!busy, egui::Button::new(cmd)).clicked() {
                            self.submit(Source::Keyboard, cmd.into())
                        }
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(frame())
            .show(ctx, |ui| {
                if self.log.is_empty() {
                    ui.add_space((ui.available_height() * 0.22).max(0.));
                    ui.vertical_centered(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::splat(108.), egui::Sense::hover());
                        for i in 0..15 {
                            let t = i as f32 / 14.;
                            ui.painter().circle_stroke(
                                rect.center() + Vec2::angled(t * 5.) * 12.,
                                29. + t * 9.,
                                egui::Stroke::new(
                                    1.4_f32,
                                    C::from_rgb(110, (120. + 110. * t) as u8, 237),
                                ),
                            );
                        }
                        ui.heading(T::new("Чем помочь?").size(30.));
                        ui.add_space(12.);
                        ui.set_max_width(470.);
                        ui.label(T::new(HELP).weak().size(15.));
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for (q, a) in &self.log {
                                ui.label(T::new(q).size(17.).strong());
                                ui.add_space(9.);
                                egui::Frame::new()
                                    .fill(CARD)
                                    .corner_radius(12)
                                    .inner_margin(16)
                                    .show(ui, |ui| {
                                        ui.set_min_width((ui.available_width() - 4.).max(0.));
                                        ui.colored_label(MINT, "Аврора");
                                        ui.label(T::new(a).size(16.));
                                    });
                                ui.add_space(22.);
                            }
                        });
                }
            });
    }
}
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([850., 640.])
            .with_min_inner_size([610., 440.]),
        ..Default::default()
    };
    eframe::run_native(
        "Aurora AI",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(Desktop::new(cc.egui_ctx.clone())))
        }),
    )
}
