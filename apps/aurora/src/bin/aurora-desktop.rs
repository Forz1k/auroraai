#![windows_subsystem = "windows"]
#[path = "desktop/worker.rs"]
mod worker;
use aurora_core::{
    intelligence::Info,
    runtime::{Event, Profile, Runtime, Task, PROFILES},
    Choice, Mode, Source,
};
use aurora_voice::service::Sentences;
use eframe::egui::{self, Color32 as C, RichText as T, Vec2};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use worker::Worker;
const MINT: C = C::from_rgb(99, 232, 206);
const BG: C = C::from_rgb(11, 17, 29);
const CARD: C = C::from_rgb(22, 32, 49);
const BLUE: C = C::from_rgb(143, 171, 255);
struct Desktop {
    rt: Runtime,
    active: Option<Task>,
    plan: Info,
    settings_job: bool,
    settings_result: String,
    plan_mode: u8,
    plan_model: String,
    cloud_context: bool,
    local_models: Vec<String>,
    mic: Option<Worker>,
    speaker: Option<Worker>,
    voice: bool,
    listen: bool,
    ptt: bool,
    status: String,
    partial: String,
    level: f32,
    text: String,
    log: Vec<(String, String)>,
    error: String,
    profile: Profile,
    model: String,
    split: Sentences,
    queue: VecDeque<String>,
    playing: usize,
    paused: bool,
    compact: bool,
    last_poll: Instant,
    alarm: String,
}
impl Desktop {
    fn new(ctx: egui::Context) -> Self {
        Self {
            rt: Runtime::start(move || ctx.request_repaint()),
            active: None,
            plan: Info::default(),
            settings_job: false,
            settings_result: String::new(),
            plan_mode: 0,
            plan_model: String::new(),
            cloud_context: false,
            local_models: vec![],
            mic: None,
            speaker: None,
            voice: false,
            listen: false,
            ptt: false,
            status: "Выкл".into(),
            partial: String::new(),
            level: 0.,
            text: String::new(),
            log: vec![],
            error: String::new(),
            profile: Profile::configured(),
            model: std::env::var("AURORA_MODEL").unwrap_or_else(|_| "qwen2.5:1.5b".into()),
            split: Sentences::default(),
            queue: VecDeque::new(),
            playing: 0,
            paused: false,
            compact: false,
            last_poll: Instant::now(),
            alarm: String::new(),
        }
    }
    fn busy(&self) -> bool {
        self.active.is_some() || self.playing != 0 || !self.queue.is_empty()
    }
    fn disable(&mut self) {
        self.mic = None;
        self.listen = false;
        self.ptt = false;
        self.paused = false;
        self.status = "Выкл".into();
        self.partial.clear();
        self.level = 0.;
    }
    fn control(&mut self, cmd: &str) {
        if self.mic.as_ref().is_some_and(|p| !p.send(cmd)) {
            self.disable();
            self.error = "Сбой управления микрофоном".into()
        }
    }
    fn activate(&mut self, ctx: &egui::Context, direct: bool) {
        self.stop();
        if self.mic.is_none() {
            match worker::mic(ctx) {
                Ok(p) => {
                    self.mic = Some(p);
                    self.status = "Запуск".into()
                }
                Err(e) => {
                    self.error = e.to_string();
                    return;
                }
            }
        }
        self.error.clear();
        self.ptt = direct;
        self.listen = !direct;
        self.control(if direct { "DIRECT" } else { "RESUME" })
    }
    fn resume(&mut self) {
        if self.paused && self.listen {
            self.control("RESUME")
        }
        self.paused = false
    }
    fn stop(&mut self) {
        self.active = None;
        self.speaker = None;
        self.queue.clear();
        self.split = Sentences::default();
        self.playing = 0;
        self.resume()
    }
    fn submit(&mut self, src: Source, q: String) {
        if q.trim().is_empty() {
            return;
        }
        if self.busy() {
            self.stop()
        }
        self.error.clear();
        let choice = Choice {
            continue_cloud: self.cloud_context,
            registration: self.plan.registration.clone().unwrap_or_default(),
            model: self.plan_model.clone(),
        };
        let mode = match self.plan_mode {
            1 => Mode::Hybrid(choice),
            2 => Mode::ChatGpt(choice),
            _ => Mode::Local,
        };
        match self
            .rt
            .submit_routed(src, q.clone(), self.profile, mode, false)
        {
            Ok(task) => {
                self.active = Some(task);
                self.settings_job = q.split_whitespace().next().is_some_and(|x| {
                    x.eq_ignore_ascii_case("/chatgpt") || x.eq_ignore_ascii_case("/ollama")
                });
                if self.settings_job {
                    self.settings_result.clear();
                    return;
                }
                if self.log.len() >= 60 {
                    self.log.remove(0);
                }
                self.log.push((q, String::new()));
            }
            Err(e) => self.error = e.into(),
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(note) = self.rt.alarms.try_recv() {
            self.alarm = note
        }
        if self.mic.as_mut().is_some_and(Worker::finished) {
            self.disable();
            self.error =
                "Распознавание завершилось. Проверьте модель и устройство, затем включите микрофон."
                    .into()
        }
        while let Some(line) = self.mic.as_ref().and_then(|p| p.lines.try_recv().ok()) {
            let (tag, v) = line.split_once(' ').unwrap_or(("", line.as_str()));
            match tag {
                "LEVEL" => self.level = v.parse::<f32>().unwrap_or(0.).clamp(0., 1.),
                "STATUS" => {
                    self.status = match v {
                        "LISTENING" => "Слушаю",
                        "PAUSED" => "Пауза",
                        "DIRECT" => "Запись",
                        _ => v,
                    }
                    .into();
                    if v == "PAUSED" {
                        self.level = 0.;
                        self.partial.clear()
                    }
                    if v.starts_with("LOST") || v.starts_with("ERROR") {
                        self.error = format!("Аудио · {v}")
                    }
                }
                "PART" if !self.paused => self.partial = v.into(),
                "FINAL" if !self.paused => {
                    self.partial.clear();
                    if v.eq_ignore_ascii_case("стоп") || v.eq_ignore_ascii_case("отмена")
                    {
                        self.stop()
                    } else {
                        self.submit(Source::Speech, v.into())
                    }
                }
                _ => (),
            }
        }
        if self.speaker.as_mut().is_some_and(Worker::finished) {
            self.speaker = None;
            self.playing = 0;
            self.voice = false;
            self.queue.clear();
            self.error = "Процесс синтеза остановился".into()
        }
        while let Some(line) = self.speaker.as_ref().and_then(|p| p.lines.try_recv().ok()) {
            self.playing = self.playing.saturating_sub(1);
            if line != "DONE" {
                self.error = "Сбой озвучивания".into()
            }
        }
        while self.queue.len() < 4 {
            let Some(task) = self.active.as_mut() else {
                break;
            };
            let ev = match task.events.try_recv() {
                Ok(e) => e,
                Err(_) if task.events.is_closed() => {
                    Event::Done(Err("Связь с ядром потеряна".into()))
                }
                Err(_) => break,
            };
            match ev {
                Event::LocalModels(model, available) => {
                    self.model = model;
                    self.local_models = available;
                }
                Event::PlanInfo(info) => {
                    if self.plan.registration != info.registration
                        || !info.models.iter().any(|m| m.slug == self.plan_model)
                    {
                        self.plan_mode = 0;
                        self.plan_model.clear();
                        self.cloud_context = false;
                    }
                    self.plan = info;
                }
                Event::Part(s) if self.settings_job => {
                    self.settings_result.push_str(&s);
                }
                Event::Part(s) => {
                    self.log.last_mut().unwrap().1.push_str(&s);
                    if self.voice
                        && !self
                            .log
                            .last()
                            .is_some_and(|(q, _)| q.trim_start().starts_with("/export"))
                    {
                        self.queue.extend(self.split.push(&s, false))
                    }
                }
                Event::Done(r) => {
                    self.active = None;
                    if let Err(e) = r {
                        self.error = e;
                        self.stop()
                    } else if self.voice
                        && !self.settings_job
                        && !self
                            .log
                            .last()
                            .is_some_and(|(q, _)| q.trim_start().starts_with("/export"))
                    {
                        self.queue.extend(self.split.push("", true))
                    }
                }
            }
        }
        if !self.queue.is_empty() {
            if self.mic.is_some() && !self.paused {
                self.status = "Останавливаю".into();
                self.control("PAUSE");
                self.paused = true;
                self.last_poll = Instant::now()
            }
            if self.paused
                && self.status != "Пауза"
                && self.last_poll.elapsed() > Duration::from_secs(2)
            {
                self.disable();
                self.error = "Микрофон остановлен для предотвращения эха".into()
            }
            if !self.paused || self.status == "Пауза" {
                if self.speaker.is_none() {
                    match worker::speaker(ctx) {
                        Ok(p) => self.speaker = Some(p),
                        Err(e) => {
                            self.error = e.to_string();
                            self.queue.clear();
                            self.voice = false
                        }
                    }
                }
                while self.playing < 3 {
                    let Some(front) = self.queue.front() else {
                        break;
                    };
                    if !self
                        .speaker
                        .as_ref()
                        .is_some_and(|p| p.send(&serde_json::to_string(front).unwrap()))
                    {
                        break;
                    }
                    self.playing += 1;
                    self.queue.pop_front();
                }
            }
        }
        if !self.busy() {
            self.resume()
        }
        if self.mic.is_some() || self.busy() {
            ctx.request_repaint_after(Duration::from_millis(45))
        }
    }
    fn ring(&self, ui: &mut egui::Ui, size: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        let radius = size * (0.29 + 0.12 * self.level);
        for i in 0..26 {
            let t = i as f32 / 25.;
            ui.painter().circle_stroke(
                rect.center() + Vec2::angled(t * 5.9) * size * 0.085,
                radius + t * size * 0.065,
                egui::Stroke::new(1.2_f32, C::from_rgb(96, (120. + 110. * t) as u8, 232)),
            );
        }
    }
}
impl eframe::App for Desktop {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.stop();
            self.disable()
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F8) && !i.key_down(egui::Key::Escape))
            && !self.ptt
        {
            self.activate(ctx, true)
        }
        if self.ptt && ctx.input(|i| !i.focused || i.key_released(egui::Key::F8)) {
            self.ptt = false;
            self.control("PAUSE")
        }
        let frame = || egui::Frame::new().fill(BG).inner_margin(18);
        egui::TopBottomPanel::top("head")
            .frame(frame())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(T::new("A U R O R A").strong().size(21.).color(MINT));
                    ui.separator();
                    let state = if self.playing > 0 {
                        "Озвучиваю".to_string()
                    } else if let Some(t) = &self.active {
                        format!("Запрос №{}", t.id)
                    } else {
                        "Готова".into()
                    };
                    ui.colored_label(BLUE, state);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(if self.compact {
                                "Развернуть"
                            } else {
                                "Компактно"
                            })
                            .clicked()
                        {
                            self.compact = !self.compact;
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                                if self.compact {
                                    Vec2::new(620., 380.)
                                } else {
                                    Vec2::new(960., 690.)
                                },
                            ));
                        }
                        ui.colored_label(
                            if self.mic.is_some() {
                                MINT
                            } else {
                                C::LIGHT_GRAY
                            },
                            format!("Микрофон · {}", self.status),
                        );
                    });
                });
                ui.collapsing("Интеллект · локально / ChatGPT",|ui|{
                    if !self.settings_result.is_empty(){ui.label(&self.settings_result);}
                    ui.label(if self.plan.label.is_empty(){"Нажмите «Статус», чтобы проверить сохранённый вход."}else{&self.plan.label});
                    ui.label("Только введённый текст. Заметки, история и микрофон не отправляются. Платного резервного API нет.");
                    ui.horizontal_wrapped(|ui|{
                    for(label,command)in [("Статус","status"),("Аккаунты","accounts"),("Continue with ChatGPT","login"),("Добавить аккаунт","add"),("Обновить модели","models"),("Выйти и отозвать доступ","logout CONFIRM")]{
                      if ui.add_enabled(!self.busy(),egui::Button::new(label)).clicked(){self.submit(Source::Keyboard,format!("/chatgpt {command}"));}
                    }
                    if self.plan.limited && ui.button("Снять паузу после лимита").clicked(){self.submit(Source::Keyboard,"/chatgpt resume CONFIRM".into())}
                    });
                    if !self.plan.accounts.is_empty(){
                        let mut pick=None;
                        egui::ComboBox::from_id_salt("registration").selected_text("Сохранённые регистрации").show_ui(ui,|ui|{
                         for(id,label)in &self.plan.accounts{if ui.selectable_label(self.plan.registration.as_ref()==Some(id),format!("{} · …{}",label,id.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<String>())).clicked(){pick=Some(id.clone());}}
                        });
                        if let Some(id)=pick{self.submit(Source::Keyboard,format!("/chatgpt switch {id}"))}
                    }
                    if ui.checkbox(&mut self.cloud_context,"Помнить до 4 реплик этого облачного диалога в ОЗУ").changed() && !self.cloud_context{self.submit(Source::Keyboard,"/chatgpt clear".into());}
                    ui.horizontal_wrapped(|ui|{
                      if ui.add_enabled(!self.busy(),egui::Button::new("Модели локальной Ollama")).clicked(){self.submit(Source::Keyboard,"/ollama models".into());}
                      let mut choice=None;
                      egui::ComboBox::from_id_salt("local_picker").selected_text(&self.model).show_ui(ui,|ui|{
                         for name in &self.local_models{if ui.selectable_label(name==&self.model,name).clicked(){choice=Some(name.clone());}}
                      });
                      if let Some(name)=choice{self.submit(Source::Keyboard,format!("/ollama {name}"))}
                    });
                    egui::ComboBox::from_id_salt("plan_model").selected_text(if self.plan_model.is_empty(){"Выберите модель"}else{&self.plan_model}).show_ui(ui,|ui|{
                      for model in &self.plan.models{ui.selectable_value(&mut self.plan_model,model.slug.clone(),&model.display_name);}
                    });
                    ui.horizontal_wrapped(|ui|{
                      ui.selectable_value(&mut self.plan_mode,0,"Только локально");
                      ui.add_enabled_ui(!self.plan_model.is_empty()&&!self.plan.limited,|ui|{
                        ui.selectable_value(&mut self.plan_mode,1,"Гибрид: только /cloud");
                        ui.selectable_value(&mut self.plan_mode,2,"Отправлять текст в ChatGPT");
                      });
                    });
                });
                if !self.alarm.is_empty() {
                    ui.horizontal(|ui| {
                        ui.colored_label(MINT, &self.alarm);
                        if ui.button("Закрыть").clicked() {
                            self.alarm.clear()
                        }
                    });
                }
            });
        egui::TopBottomPanel::bottom("composer")
            .frame(frame())
            .show(ctx, |ui| {
                if !self.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &self.error);
                }
                if !self.partial.is_empty() {
                    ui.colored_label(MINT, &self.partial);
                }
                ui.horizontal(|ui| {
                    let field = ui.add_sized(
                        [ui.available_width() - 132., 38.],
                        egui::TextEdit::singleline(&mut self.text)
                            .hint_text("Сообщение или команда…")
                            .margin(10.),
                    );
                    if self.busy() {
                        if ui
                            .add_sized([120., 38.], egui::Button::new("Остановить"))
                            .clicked()
                        {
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
                        let q = std::mem::take(&mut self.text);
                        self.submit(Source::Keyboard, q);
                        field.request_focus();
                    }
                });
                ui.add_space(9.);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(if self.mic.is_some() {
                            "Выключить микрофон"
                        } else {
                            "Слушать «Аврора»"
                        })
                        .clicked()
                    {
                        if self.mic.is_some() {
                            self.disable()
                        } else {
                            self.activate(ctx, false)
                        }
                    }
                    if ui.checkbox(&mut self.voice, "Озвучивать").changed() && !self.voice
                    {
                        self.speaker = None;
                        self.playing = 0;
                        self.queue.clear();
                        self.split = Sentences::default();
                        self.resume()
                    }
                    ui.weak("F8  Удерживать для речи     Esc  Стоп");
                });
            });
        if !self.compact {
            egui::SidePanel::left("tools")
                .exact_width(212.)
                .resizable(false)
                .frame(egui::Frame::new().fill(CARD).inner_margin(17))
                .show(ctx, |ui| {
                    ui.style_mut().spacing.item_spacing.y = 10.;
                    ui.label(T::new("ЛОКАЛЬНАЯ МОДЕЛЬ").small().color(MINT));
                    ui.label(if self.plan_mode == 0 {
                        &self.model
                    } else {
                        &self.plan_model
                    });
                    egui::ComboBox::from_id_salt("mode")
                        .selected_text(format!("{:?}", self.profile))
                        .show_ui(ui, |ui| {
                            for p in PROFILES {
                                ui.selectable_value(&mut self.profile, p, format!("{p:?}"));
                            }
                        });
                    let l = self.profile.limits();
                    ui.weak(if l.llm {
                        format!("{} потоков · {} контекст", l.threads, l.ctx)
                    } else {
                        "Только команды".into()
                    });
                    ui.add_space(13.);
                    ui.colored_label(MINT, "ИНСТРУМЕНТЫ");
                    for cmd in ["Система", "Время", "Память", "Журнал", "Помощь"]
                    {
                        if ui
                            .add_enabled(
                                !self.busy(),
                                egui::Button::new(cmd).min_size(Vec2::new(175., 33.)),
                            )
                            .clicked()
                        {
                            self.submit(Source::Keyboard, cmd.into())
                        }
                    }
                    if ui.button("Открыть Voice Studio").clicked() {
                        if let Err(e) =
                            worker::program("aurora-voice-studio.exe").and_then(|mut c| c.spawn())
                        {
                            self.error = e.to_string()
                        }
                    }
                    if ui.button("Очистить экран").clicked() {
                        self.stop();
                        self.log.clear()
                    }
                });
        }
        egui::CentralPanel::default()
            .frame(frame())
            .show(ctx, |ui| {
                if self.log.is_empty() {
                    ui.add_space(ui.available_height() * 0.1);
                    ui.vertical_centered(|ui| {
                        self.ring(ui, if self.compact { 64. } else { 168. });
                        ui.heading(T::new("Чем помочь?").size(28.));
                        ui.add_space(10.);
                        ui.label(
                            T::new("Узнайте состояние компьютера или задайте вопрос")
                                .weak()
                                .size(15.),
                        );
                    });
                } else {
                    if self.mic.is_some() {
                        ui.add(
                            egui::ProgressBar::new(self.level)
                                .fill(MINT)
                                .desired_height(4.),
                        );
                    }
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
            .with_inner_size([960., 690.])
            .with_min_inner_size([610., 360.]),
        ..Default::default()
    };
    eframe::run_native(
        "Aurora AI",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            cc.egui_ctx.style_mut(|s| {
                s.visuals.widgets.inactive.weak_bg_fill = C::from_rgb(39, 54, 77);
                s.visuals.widgets.inactive.fg_stroke.color = C::from_rgb(220, 230, 242);
                s.visuals.widgets.noninteractive.bg_stroke.color = C::from_rgb(34, 48, 68);
                s.visuals.widgets.noninteractive.fg_stroke.color = C::from_rgb(208, 219, 235);
                s.visuals.extreme_bg_color = CARD;
                s.spacing.button_padding = Vec2::new(9., 6.);
            });
            Ok(Box::new(Desktop::new(cc.egui_ctx.clone())))
        }),
    )
}
