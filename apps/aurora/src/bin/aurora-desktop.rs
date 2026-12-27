#![windows_subsystem = "windows"]
#[path = "desktop/dialogue.rs"]
mod dialogue;
#[path = "desktop/personality_editor.rs"]
mod personality_editor;
use dialogue::{extra_settings, Routing, Turn};
#[path = "desktop/presence.rs"]
mod presence;
use aurora_core::presence::{Preferences, Style, Surface};
#[path = "desktop/surface.rs"]
mod surface;
use presence::{Audio, Checks, Final, Mic, Probe};
use std::sync::mpsc::TryRecvError;
#[path = "desktop/one_shot_voice.rs"]
mod one_shot_voice;
#[path = "desktop/owned_start.rs"]
mod owned_start;
use one_shot_voice::{Notice as VoiceNotice, OnceVoice};
#[path = "desktop/proposal.rs"]
mod proposal;
#[path = "desktop/vision.rs"]
mod vision;
#[path = "desktop/worker.rs"]
mod worker;
use aurora_core::{
    conversation_v2,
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
#[path = "desktop/action_editor.rs"]
mod action_editor;
struct Desktop {
    game_result: String,
    game_open: bool,
    game_job: bool,
    game_active: Option<bool>,
    actions: action_editor::Editor,
    actions_job: bool,
    rt: Runtime,
    vision: vision::Vision,
    personality_editor: Option<personality_editor::Editor>,
    active: Option<Task>,
    conversation_offer: Option<conversation_v2::Offer>,
    proposal_panel: proposal::Panel,
    appearance_open: bool,
    workflow_open: bool,
    conversation_input: String,
    conversation_result: String,
    conversation_status: String,
    conversation_job: bool,
    once_voice: OnceVoice,
    once_voice_start: Option<owned_start::OwnedStart<std::io::Result<Worker>>>,
    plan: Info,
    settings_job: bool,
    work_job: bool,
    work_result: String,
    work_command: String,
    settings_result: String,
    plan_mode: Routing,
    plan_model: String,
    cloud_context: bool,
    local_models: Vec<String>,
    mic: Option<Worker>,
    speaker: Option<Worker>,
    voice: bool,
    voice_a: bool,
    voice_a_offer: Option<aurora_voice::prosody::Offer>,
    voice_backend: String,
    listen: bool,
    ptt: bool,
    audio: Audio,
    prefs: Preferences,
    draft_style: Style,
    onboarding: bool,
    prefs_error: bool,
    view: Surface,
    view_error: bool,
    request_failed: bool,
    checks: Checks,
    preview_text: String,
    partial: String,
    text: String,
    log: Vec<Turn>,
    error: String,
    profile: Profile,
    model: String,
    split: Sentences,
    queue: VecDeque<String>,
    playing: usize,
    paused: bool,
    echo_pause_ack: bool,
    clear_preview_editor: bool,
    compact: bool,
    last_poll: Instant,
    alarm: String,
}
impl Desktop {
    fn new(ctx: egui::Context) -> Self {
        let rt = Runtime::start(move || ctx.request_repaint_after(Duration::from_millis(40)));
        let saved_view = Surface::load();
        let view_error = saved_view.is_err();
        let view = saved_view.unwrap_or(Surface::Invisible);
        let saved = Preferences::load();
        let prefs_error = saved.is_err();
        let prefs = saved.unwrap_or(Preferences {
            style: Style::Quiet,
            onboarded: false,
        });
        Self {
            game_result: String::new(),
            game_open: false,
            game_job: false,
            game_active: Some(false),
            actions: Default::default(),
            actions_job: false,
            vision: Default::default(),
            personality_editor: None,
            rt,
            active: None,
            conversation_offer: None,
            proposal_panel: proposal::Panel::default(),
            appearance_open: false,
            workflow_open: false,
            conversation_input: String::new(),
            conversation_result: String::new(),
            conversation_status: String::new(),
            conversation_job: false,
            once_voice: OnceVoice::default(),
            once_voice_start: None,
            plan: Info::default(),
            settings_job: false,
            work_job: false,
            work_result: String::new(),
            work_command: String::new(),
            settings_result: String::new(),
            plan_mode: Routing::Local,
            plan_model: String::new(),
            cloud_context: false,
            local_models: vec![],
            mic: None,
            speaker: None,
            voice: false,
            voice_a: false,
            voice_a_offer: aurora_voice::prosody::offer().ok(),
            voice_backend: "Системный WinRT".into(),
            listen: false,
            ptt: false,
            audio: Audio::default(),
            draft_style: prefs.style,
            onboarding: !prefs.onboarded,
            prefs_error,
            view,
            view_error,
            request_failed: false,
            prefs,
            checks: Checks::default(),
            preview_text: String::new(),
            partial: String::new(),
            text: String::new(),
            log: vec![],
            error: String::new(),
            profile: Profile::configured(),
            model: std::env::var("AURORA_MODEL").unwrap_or_else(|_| "qwen2.5:1.5b".into()),
            split: Sentences::default(),
            queue: VecDeque::new(),
            playing: 0,
            paused: false,
            echo_pause_ack: false,
            clear_preview_editor: false,
            compact: false,
            last_poll: Instant::now(),
            alarm: String::new(),
        }
    }
    fn cloud_model_label(&self) -> &str {
        self.plan
            .models
            .iter()
            .find(|m| m.slug == self.plan_model)
            .map(|m| m.display_name.as_str())
            .unwrap_or("Не выбрана")
    }
    fn busy(&self) -> bool {
        self.active.is_some() || self.playing != 0 || !self.queue.is_empty()
    }
    fn disable(&mut self) {
        self.mic = None;
        self.listen = false;
        self.ptt = false;
        self.paused = false;
        self.audio.state(Mic::Off);
        self.echo_pause_ack = false;
        self.clear_preview();
        self.partial.clear();
    }
    fn silence_for_settings(&mut self) {
        self.once_voice.cancel();
        self.once_voice_start = None;
        self.disable();
        self.voice = false;
        self.speaker = None;
        self.queue.clear();
        self.playing = 0;
        self.split = Sentences::default();
    }
    fn clear_preview(&mut self) {
        self.preview_text.clear();
        self.clear_preview_editor = true;
    }
    fn control(&mut self, cmd: &str) {
        if self.mic.as_ref().is_some_and(|p| !p.send(cmd)) {
            self.disable();
            self.audio.state(Mic::Failed);
            self.error = "Сбой управления микрофоном".into()
        }
    }
    fn activate(&mut self, ctx: &egui::Context, direct: bool) {
        if self.prefs.style == Style::Quiet || self.onboarding {
            return;
        }
        self.stop();
        if self.mic.is_none() {
            match worker::mic(ctx) {
                Ok(p) => {
                    self.mic = Some(p);
                    self.audio.state(Mic::Starting)
                }
                Err(e) => {
                    self.audio.state(Mic::Failed);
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
        self.once_voice.cancel();
        self.once_voice_start = None;
        self.proposal_panel.cancel();
        self.conversation_offer = None;
        if self.conversation_job {
            // Cancel only this typed text request. Do not start/stop any audio workers.
            self.active = None;
            self.conversation_job = false;
            self.settings_job = false;
            self.conversation_status = conversation_v2::Failure::Cancelled.label().into();
            self.once_voice.reset();
            return;
        }
        if self.active.is_some() && !self.settings_job {
            if let Some(turn) = self.log.last_mut() {
                turn.stop();
            }
        }
        if self.active.is_some() && self.game_job {
            self.game_active = None;
            self.game_result =
                "Ожидание результата прекращено. «Состояние» проверит, активна ли сессия.".into();
        }
        if self.active.is_some() && self.actions_job {
            self.actions
                .output
                .push_str("\nОстановлено. Подтверждённые шаги проверь в журнале.");
            self.actions.preview = None;
        }
        self.checks.cancel();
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
        self.proposal_panel.cancel();
        self.conversation_offer = None;
        if src != Source::Keyboard && aurora_core::local::game::is_command(&q) {
            self.error = "Игровая диагностика доступна только вручную.".into();
            return;
        }
        if self.busy() {
            self.stop()
        }
        self.error.clear();
        self.request_failed = false;
        let cmd = q.trim();
        let (verb, arg) = cmd.split_once(' ').unwrap_or((cmd, ""));
        if src == Source::Keyboard
            && verb.eq_ignore_ascii_case("/chatgpt")
            && matches!(
                arg.split_whitespace().next(),
                Some("switch" | "logout" | "login" | "add")
            )
        {
            self.checks.invalidate_plan();
        }
        self.checks.start(if src == Source::Keyboard {
            Probe::command(&q)
        } else {
            None
        });
        let choice = Choice {
            continue_cloud: self.cloud_context,
            registration: self.plan.registration.clone().unwrap_or_default(),
            model: self.plan_model.clone(),
        };
        let mode = if aurora_core::local::game::is_command(&q) {
            Mode::Local
        } else {
            match self.plan_mode {
                Routing::Hybrid => Mode::Hybrid(choice),
                Routing::ChatGpt => Mode::ChatGpt(choice),
                Routing::Local => Mode::Local,
            }
        };
        let first = q.split_whitespace().next().unwrap_or("");
        self.actions_job = aurora_core::local::actions::is_command(&q);
        self.game_job = aurora_core::local::game::is_command(&q);
        self.work_job = first.eq_ignore_ascii_case("/work");
        self.settings_job = self.game_job
            || self.actions_job
            || self.work_job
            || first.eq_ignore_ascii_case("/chatgpt")
            || first.eq_ignore_ascii_case("/ollama")
            || first.eq_ignore_ascii_case("/personality");
        if self.game_job {
            self.game_open = true;
            self.game_result.clear();
        } else if self.actions_job {
            self.actions.open = true;
            self.actions.output.clear();
            self.actions.preview = None;
        } else if self.work_job {
            self.work_result.clear();
        } else if self.settings_job {
            self.settings_result.clear();
        } else {
            if self.log.len() >= 60 {
                self.log.remove(0);
            }
            self.log.push(Turn::new(q.clone(), self.plan_mode));
        }
        match self.rt.submit_routed(src, q, self.profile, mode, false) {
            Ok(task) => self.active = Some(task),
            Err(e) => self.task_failed(e.into()),
        }
    }
    fn can_conversation(&self) -> bool {
        !self.busy()
            && self.profile.limits().llm
            && self.plan_mode != Routing::Local
            && !self.plan.limited
            && self.plan.catalog_matches_registration
            && self.plan.registration.is_some()
            && self.plan.models.iter().any(|m| m.slug == self.plan_model)
    }
    fn prepare_conversation(&mut self) {
        self.conversation_offer = None;
        if !self.can_conversation() {
            self.conversation_status = conversation_v2::Failure::Unavailable.label().into();
            return;
        }
        let Some(registration) = self.plan.registration.clone() else {
            return;
        };
        match conversation_v2::Offer::negotiate(
            conversation_v2::VERSION,
            conversation_v2::CHATGPT_TEXT_ONCE,
            self.conversation_input.clone(),
            registration,
            self.plan_model.clone(),
        ) {
            Ok(offer) => {
                self.conversation_offer = Some(offer);
                self.conversation_status =
                    "Проверь точный текст и отдельно подтверди отправку.".into();
            }
            Err(e) => self.conversation_status = e.label().into(),
        }
    }
    fn approve_conversation(&mut self) {
        let Some(offer) = self.conversation_offer.take() else {
            return;
        };
        if !self.can_conversation() {
            self.conversation_status = conversation_v2::Failure::Denied.label().into();
            return;
        }
        let Some(registration) = self.plan.registration.as_deref() else {
            return;
        };
        let approved = match offer.confirm(registration, &self.plan_model, true) {
            Ok(approved) => approved,
            Err(e) => {
                self.conversation_status = e.label().into();
                return;
            }
        };
        self.proposal_panel.cancel();
        self.conversation_result.clear();
        self.once_voice.reset();
        match self.rt.submit_conversation(approved, self.profile) {
            Ok(task) => {
                self.settings_job = true;
                self.game_job = false;
                self.actions_job = false;
                self.work_job = false;
                self.conversation_job = true;
                self.active = Some(task);
                self.conversation_status = "Отправляется только этот текст.".into();
            }
            Err(e) => self.conversation_status = e.into(),
        }
    }
    fn approved_voice_configured(&self) -> bool {
        self.voice
            && self.voice_a
            && self.voice_a_offer.is_some()
            && self.mic.is_none()
            && !self.paused
            && self.prefs.style != Style::Quiet
            && !self.onboarding
            && self.profile.limits().llm
    }
    fn active_voice_configured(&self) -> bool {
        self.approved_voice_configured()
            && self
                .once_voice
                .matches_receipt(self.voice_a_offer.as_ref().map(|o| o.digest.as_str()))
    }
    fn can_once_voice(&self) -> bool {
        self.once_voice.ready()
            && self.approved_voice_configured()
            && !self.busy()
            && self.conversation_offer.is_none()
    }
    fn fail_once_voice(&mut self) {
        self.once_voice.fail();
        self.once_voice_start = None;
        self.speaker = None;
        self.playing = 0;
        self.queue.clear();
        self.voice_backend = "Voice A · недоступен, без подмены".into();
    }
    fn start_once_voice(&mut self, ctx: &egui::Context) {
        let eligible = self.can_once_voice();
        let Some(digest) = self.voice_a_offer.as_ref().map(|o| o.digest.clone()) else {
            return;
        };
        let Some(parts) = self.once_voice.begin(eligible, true, &digest) else {
            return;
        };
        // Fresh strict-mode owned worker; never reuse an ordinary fallback-enabled speaker.
        self.speaker = None;
        match worker::speaker_approved(ctx, &digest) {
            Ok(start) => {
                self.once_voice_start = Some(start);
                self.queue = parts;
                self.playing = 0;
                self.voice_backend = "Voice A · проверяется комплект Aurora".into();
                ctx.request_repaint();
            }
            Err(_) => self.fail_once_voice(),
        }
    }
    fn conversation_panel(&mut self, ui: &mut egui::Ui) {
        ui.weak("Разовый текстовый запрос, протокол 2. Существующий аккаунт и модель ChatGPT; без инструментов, памяти, истории или микрофона. Локальный приём предложения из NEXORA требует отдельного ручного сопряжения и не разрешает отправку модели.");
        ui.weak("После подтверждения локальная регистрация может штатно обновить разрешение/каталог и расходовать лимит плана. Автоповторов и платного резервного API нет.");
        let can = self.can_conversation();
        if self.conversation_offer.as_ref().is_some_and(|o| {
            !can || !o.matches(
                self.plan.registration.as_deref().unwrap_or(""),
                &self.plan_model,
            ) || o.valid_for().is_zero()
        }) {
            self.conversation_offer = None;
            self.conversation_status =
                "Предложение истекло или выбор изменился; подготовь запрос заново.".into();
        }
        ui.add_enabled(
            self.conversation_offer.is_none() && !self.conversation_job,
            egui::TextEdit::multiline(&mut self.conversation_input)
                .char_limit(conversation_v2::MAX_INPUT_BYTES)
                .desired_rows(3)
                .hint_text("Введи или вставь один текстовый запрос"),
        );
        ui.weak(format!(
            "{} / {} байт UTF-8",
            self.conversation_input.len(),
            conversation_v2::MAX_INPUT_BYTES
        ));
        if ui
            .add_enabled(
                can && self.conversation_offer.is_none()
                    && self.conversation_input.len() <= conversation_v2::MAX_INPUT_BYTES,
                egui::Button::new("Показать точный запрос"),
            )
            .clicked()
        {
            self.prepare_conversation();
        }
        let can_receive = can && self.conversation_offer.is_none();
        let reply = if !self.busy() && !self.onboarding && self.conversation_offer.is_none() {
            self.once_voice.completed_reply()
        } else {
            None
        };
        if let Some(text) =
            self.proposal_panel
                .ui(ui, can_receive, self.conversation_input.is_empty(), reply)
        {
            self.conversation_input = text;
            self.prepare_conversation(); // preview only; exact existing separate owner approval below
        }
        if let Some(offer) = self.conversation_offer.as_ref() {
            ui.label(format!("Назначение: ChatGPT · {}", offer.model()));
            ui.label(format!("Активный аккаунт: {}", self.plan.label));
            egui::ScrollArea::vertical()
                .id_salt("conversation_v2_review")
                .max_height(160.)
                .show(ui, |ui| {
                    ui.label(offer.text());
                });
            ui.weak("Отправляется только показанный текст. Отмена не отзывает данные, уже переданные провайдеру.");
            ui.ctx().request_repaint_after(offer.valid_for());
            let mut approve = false;
            let mut reject = false;
            ui.horizontal_wrapped(|ui| {
                approve = ui
                    .add_enabled(can, egui::Button::new("Разрешить один запрос в ChatGPT"))
                    .clicked();
                reject = ui.button("Отменить").clicked();
            });
            if reject {
                self.conversation_offer = None;
                self.conversation_status = conversation_v2::Failure::Denied.label().into();
            } else if approve {
                self.approve_conversation();
            }
        }
        if self.conversation_job && ui.button("Остановить разовый запрос").clicked()
        {
            self.stop();
        }
        if !self.conversation_status.is_empty() {
            ui.label(&self.conversation_status);
        }
        if !self.conversation_result.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("conversation_v2_result")
                .max_height(180.)
                .show(ui, |ui| {
                    ui.label(&self.conversation_result);
                });
        }
        if self.once_voice.ready() || self.once_voice.active() {
            ui.weak("Озвучивание только после завершённого ответа, отдельным нажатием. Выбери и включи зарегистрированный Voice A, выключи микрофон. При сбое системный голос не используется.");
            if ui
                .add_enabled(
                    self.can_once_voice(),
                    egui::Button::new("Озвучить завершённый ответ Voice A"),
                )
                .clicked()
            {
                self.start_once_voice(ui.ctx());
            }
            if self.once_voice.active() && ui.button("Остановить озвучивание ответа").clicked()
            {
                self.stop();
            }
        }
        let speech_status = self.once_voice.status();
        if !speech_status.is_empty() {
            ui.label(speech_status);
        }
        if !self.conversation_job
            && !self.once_voice.active()
            && self.conversation_offer.is_none()
            && ui.button("Очистить разовый диалог").clicked()
        {
            self.proposal_panel.cancel();
            self.conversation_input.clear();
            self.conversation_result.clear();
            self.conversation_status.clear();
            self.once_voice.reset();
        }
    }
    fn task_failed(&mut self, e: String) {
        self.request_failed = true;
        self.checks.finish(false);
        if self.game_job {
            self.game_result = e;
        } else if self.actions_job {
            self.actions.output.push_str(&format!("\nОшибка: {e}"));
        } else if self.work_job {
            self.work_result = e;
        } else if self.settings_job {
            self.settings_result = e;
            self.error = "Ошибка настройки. Подробности в разделе «Интеллект».".into();
        } else if let Some(turn) = self.log.last_mut() {
            turn.finish(Err(e));
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if self.once_voice.active()
            && (!self.active_voice_configured() || self.once_voice.expired())
        {
            self.fail_once_voice();
        }
        match self.once_voice_start.as_ref().map(|start| start.poll()) {
            Some(Ok(Ok(s))) => {
                self.once_voice_start = None;
                if self.active_voice_configured() && !self.once_voice.expired() {
                    self.speaker = Some(s);
                    self.voice_backend = "Voice A · проверяется локальный runtime".into();
                } else {
                    drop(s);
                    self.fail_once_voice();
                }
            }
            Some(Ok(Err(_)) | Err(TryRecvError::Disconnected)) => self.fail_once_voice(),
            _ => {}
        }
        while let Ok(note) = self.rt.alarms.try_recv() {
            self.alarm = note
        }
        while let Some(worker) = self.mic.as_ref() {
            let line = match worker.lines.try_recv() {
                Ok(line) => line,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.disable();
                    self.audio.state(Mic::Failed);
                    self.error = "Распознавание завершилось. Проверьте модель и устройство, затем включите микрофон.".into();
                    break;
                }
            };
            let (tag, v) = line.split_once(' ').unwrap_or(("", line.as_str()));
            match tag {
                "LEVEL" => self.audio.signal(v, self.view == Surface::Wave),
                "STATUS" => {
                    let mic = Mic::status(v);
                    self.audio.state(mic);
                    self.echo_pause_ack = self.paused && mic == Mic::Paused;
                    if !mic.capturing() {
                        self.partial.clear();
                    }
                }
                "PART" if !self.paused && self.audio.mic.capturing() => {
                    self.partial = v.chars().take(presence::PREVIEW_LIMIT).collect();
                }
                "FINAL" if !self.paused => {
                    self.partial.clear();
                    match presence::final_event(
                        self.audio.mic,
                        self.prefs.style == Style::Quiet,
                        self.prefs.style == Style::Preview,
                        v,
                    ) {
                        Final::Ignore => (),
                        Final::Stop => {
                            self.stop();
                            self.clear_preview();
                        }
                        Final::Preview(text) => {
                            self.clear_preview();
                            self.preview_text = text;
                        }
                        Final::Speech(text) => self.submit(Source::Speech, text.into()),
                    }
                }
                _ => (),
            }
        }
        while let Some(worker) = self.speaker.as_ref() {
            let line = match worker.lines.try_recv() {
                Ok(line) => line,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.once_voice.active() {
                        self.fail_once_voice();
                        break;
                    }
                    self.speaker = None;
                    self.playing = 0;
                    self.voice = false;
                    self.queue.clear();
                    self.error = "Процесс синтеза остановился".into();
                    break;
                }
            };
            if self.once_voice.active() {
                match self.once_voice.notice(&line) {
                    VoiceNotice::Backend(q) => self.voice_backend = q.label().into(),
                    VoiceNotice::Acknowledged(q, finished) => {
                        self.voice_backend = q.label().into();
                        self.playing = 0;
                        if finished {
                            self.speaker = None;
                            self.queue.clear();
                        }
                    }
                    VoiceNotice::Failed => self.fail_once_voice(),
                }
                continue;
            }
            let informational = line.starts_with("STATUS_");
            if !informational {
                self.playing = self.playing.saturating_sub(1);
            }
            match line
                .trim_start_matches("STATUS_")
                .trim_start_matches("DONE_")
            {
                "DONE" => self.voice_backend = "Системный WinRT".into(),
                "BAYA_AUTO" => {
                    self.voice_backend = "Voice A · автоматическая просодия (эксперимент)".into()
                }
                "BAYA_RATE_ONLY" => {
                    self.voice_backend =
                        "Voice A · только темп: локальная просодия недоступна".into()
                }
                "BAYA_UNALIGNED" => {
                    self.voice_backend = "Voice A · только темп: акценты не выровнены".into()
                }
                "WINRT_SETUP" => {
                    self.voice_backend =
                        "WinRT · Voice A недоступен: регистрация или локальная модель/runtime"
                            .into()
                }
                "WINRT_TIMEOUT" => {
                    self.voice_backend = "WinRT · Voice A: истекло время ожидания".into()
                }
                "WINRT_WORKER" => {
                    self.voice_backend = "WinRT · Voice A: сбой worker или ответа".into()
                }
                _ => self.error = "Сбой озвучивания".into(),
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
                Event::Actions(p) => {
                    if let Some(v) = &p {
                        ctx.request_repaint_after(v.valid_for());
                    }
                    self.actions.preview = p;
                }
                Event::GameState(active) => self.game_active = Some(active),
                Event::Part(s) if self.conversation_job => self.conversation_result.push_str(&s),
                Event::Part(s) if self.game_job => self.game_result.push_str(&s),
                Event::Part(s) if self.actions_job => {
                    self.actions.output.push_str(&s);
                }
                Event::LocalModels(model, available) => {
                    self.checks.observe(Probe::Local, available.len());
                    self.model = model;
                    self.local_models = available;
                }
                Event::PlanInfo(info) => {
                    if self.plan.registration != info.registration
                        || self.plan.catalog_matches_registration
                            && !info.catalog_matches_registration
                    {
                        self.checks.invalidate_plan();
                    }
                    self.checks.observe(
                        Probe::Registration,
                        usize::from(info.registration.is_some()),
                    );
                    if info.catalog_matches_registration {
                        self.checks.observe(Probe::Plan, info.models.len());
                    }
                    if self.plan.registration != info.registration
                        || !info.models.iter().any(|m| m.slug == self.plan_model)
                    {
                        self.plan_mode = Routing::Local;
                        self.plan_model.clear();
                        self.cloud_context = false;
                    }
                    self.plan = info;
                }
                Event::Part(s) if self.work_job => {
                    self.work_result.push_str(&s);
                }
                Event::Part(s) if self.settings_job => {
                    self.settings_result.push_str(&s);
                }
                Event::Part(s) => {
                    self.log.last_mut().unwrap().text.push_str(&s);
                    if self.voice
                        && !self
                            .log
                            .last()
                            .is_some_and(|t| t.question.trim_start().starts_with("/export"))
                    {
                        self.queue.extend(self.split.push(&s, false))
                    }
                }
                Event::Done(r) if self.conversation_job => {
                    self.active = None;
                    self.conversation_job = false;
                    self.settings_job = false;
                    self.once_voice
                        .finish_text(r.is_ok(), &self.conversation_result);
                    self.conversation_status = match r {
                        Ok(()) => "Разовый ответ завершён. Автоматического озвучивания нет.".into(),
                        Err(e) => e,
                    };
                }
                Event::Done(r) => {
                    self.checks.finish(r.is_ok());
                    self.active = None;
                    if let Err(e) = r {
                        self.task_failed(e);
                        self.stop()
                    } else {
                        if !self.settings_job {
                            if let Some(turn) = self.log.last_mut() {
                                turn.finish(Ok(()));
                            }
                        }
                        if self.voice
                            && !self.settings_job
                            && !self
                                .log
                                .last()
                                .is_some_and(|t| t.question.trim_start().starts_with("/export"))
                        {
                            self.queue.extend(self.split.push("", true))
                        }
                    }
                }
            }
        }
        if self.once_voice.active() {
            // Exactly one outstanding fragment; no microphone handling, fallback
            // process, or existing automatic speech path for this strict playback.
            if !self.active_voice_configured() || self.once_voice.expired() {
                self.fail_once_voice();
            } else if self.once_voice_start.is_some() {
                // Verified helper not yet available; never send a fragment or fall back.
            } else if self.speaker.is_none() {
                self.fail_once_voice();
            } else if self.once_voice.can_send() {
                let sent = self.queue.front().is_some_and(|front| {
                    self.speaker
                        .as_ref()
                        .is_some_and(|p| p.send(&serde_json::to_string(front).unwrap()))
                });
                if sent && self.once_voice.sent() {
                    self.playing = 1;
                    self.queue.pop_front();
                } else {
                    self.fail_once_voice();
                }
            }
            if let Some(wait) = self.once_voice.remaining() {
                ctx.request_repaint_after(wait);
            }
        } else if !self.queue.is_empty() {
            if self.mic.is_some() && !self.paused {
                self.echo_pause_ack = false;
                self.control("PAUSE");
                self.paused = self.mic.is_some();
                self.last_poll = Instant::now()
            }
            if self.paused
                && !self.echo_pause_ack
                && self.last_poll.elapsed() >= Duration::from_secs(2)
            {
                self.disable();
                self.error = "Микрофон остановлен для предотвращения эха".into()
            }
            if !self.paused || self.echo_pause_ack {
                if self.speaker.is_none() {
                    let digest = if self.voice_a {
                        self.voice_a_offer.as_ref().map(|o| o.digest.as_str())
                    } else {
                        None
                    };
                    match worker::speaker(ctx, digest) {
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
        // All normal data/worker/EOF events wake the UI themselves. Only an outstanding
        // echo-safety acknowledgement needs a wall-clock deadline, even when no events arrive.
        if self.paused && !self.echo_pause_ack && !self.queue.is_empty() {
            ctx.request_repaint_after(
                Duration::from_secs(2).saturating_sub(self.last_poll.elapsed()),
            );
        }
    }

    fn set_view(&mut self, view: Surface) {
        if view != self.view {
            self.audio.peaks.clear();
            self.view = view;
            self.view_error = view.save().is_err();
        }
    }

    fn snapshot(&self) -> surface::Snapshot<'_> {
        let last = self.log.last();
        let text_received = if self.conversation_job {
            !self.conversation_result.is_empty()
        } else if self.game_job {
            !self.game_result.is_empty()
        } else if self.work_job {
            !self.work_result.is_empty()
        } else if self.settings_job {
            !self.settings_result.is_empty()
        } else {
            last.is_some_and(|t| !t.text.is_empty())
        };
        let turn_failed = !self.settings_job
            && last
                .and_then(Turn::feedback)
                .is_some_and(|(_, failed)| failed);
        surface::Snapshot {
            audio: &self.audio,
            partial: !self.partial.is_empty(),
            task: self.active.as_ref().map(|t| t.id),
            text_received,
            voice_queued: !self.queue.is_empty(),
            voice_pending: self.playing > 0,
            voice_enabled: self.voice,
            failure: self.request_failed
                || turn_failed
                || !self.error.is_empty() && self.error != "Остановлено",
            route: if self.game_job && self.active.is_some() {
                Routing::Local
            } else {
                self.plan_mode
            },
            models_allowed: self.profile.limits().llm,
        }
    }

    fn voice_studio(&mut self) {
        if let Err(e) = worker::program("aurora-voice-studio.exe").and_then(|mut c| c.spawn()) {
            self.error = e.to_string();
        }
    }
}
impl eframe::App for Desktop {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        let proposal_enabled = self.can_conversation() && self.conversation_offer.is_none();
        let reply_enabled = !self.busy()
            && !self.onboarding
            && self.conversation_offer.is_none()
            && self
                .once_voice
                .completed_reply()
                .is_some_and(aurora_core::sdk::loopback::proposal::valid_transfer_text);
        // Focus may move to the paired NEXORA window; minimization/close and
        // incompatible local state instead revoke the separate appearance mode.
        let appearance_scope = !self.busy()
            && !self.once_voice.active()
            && self.once_voice_start.is_none()
            && !self.onboarding
            && self.conversation_offer.is_none()
            && self.profile != Profile::Gaming
            && self.game_active == Some(false)
            && !ctx.input(|i| {
                i.viewport().minimized.unwrap_or(false) || i.viewport().close_requested()
            });
        let appearance_ready = appearance_scope
            && (self.appearance_open || self.workflow_open)
            && self.mic.is_none()
            && self.audio.mic == Mic::Off;
        if !self.appearance_open || !appearance_scope {
            self.proposal_panel.close_appearance();
        }
        if !self.workflow_open || !appearance_scope {
            self.proposal_panel.close_workflow();
        }
        self.proposal_panel
            .poll(proposal_enabled, reply_enabled, appearance_ready, ctx);
        let shortcuts = egui::Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        for (key, mode) in [
            egui::Key::Num1,
            egui::Key::Num2,
            egui::Key::Num3,
            egui::Key::Num4,
        ]
        .into_iter()
        .zip(Surface::ALL)
        {
            if ctx.input_mut(|input| input.consume_key(shortcuts, key)) {
                self.set_view(mode);
            }
        }
        let preview_editor = egui::Id::new("local-preview-v5");
        if self.clear_preview_editor {
            ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(preview_editor));
            self.clear_preview_editor = false;
        }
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
                    ui.colored_label(BLUE, self.snapshot().phase().label());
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
                            if self.audio.mic.capturing() {
                                MINT
                            } else {
                                C::LIGHT_GRAY
                            },
                            format!("Микрофон · {}", self.audio.mic.label()),
                        );
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button(format!("Профиль: {}", self.prefs.style.label())).clicked() {
                        self.silence_for_settings();
                        self.draft_style = self.prefs.style;
                        self.onboarding = true;
                    }
                    if ui.button("Стиль ответа").clicked() {
                        self.personality_editor = Some(personality_editor::Editor::open());
                    }
                    let mut view = self.view;
                    egui::ComboBox::from_label("Вид").selected_text(view.label()).show_ui(ui,|ui|{
                        for mode in Surface::ALL {
                            ui.selectable_value(&mut view,mode,mode.label());
                        }
                    }).response.on_hover_text("Ctrl+Shift+1…4 в окне. Меняется только оформление.");
                    self.set_view(view);
                    if self.view_error { ui.colored_label(C::LIGHT_RED, "Оформление не прочитано или не сохранено; неизвестные настройки не перезаписаны."); }
                    if self.prefs_error { ui.colored_label(C::LIGHT_RED, "Настройки не прочитаны или не сохранены. Профиль действует в этом окне."); }
                });
                if ui.add_enabled(appearance_scope,egui::Button::new("NEXORA · локальный сценарий…")).clicked(){self.proposal_panel.close_workflow();self.workflow_open=false;self.appearance_open=true;}
                if ui.add_enabled(appearance_scope,egui::Button::new("NEXORA · локальная команда…")).clicked(){self.proposal_panel.close_appearance();self.appearance_open=false;self.workflow_open=true;}
                let local_preview = (self.prefs.style==Style::Preview).then_some(self.preview_text.as_str());
                let transfer_ready=appearance_scope && self.mic.is_none() && self.audio.mic==Mic::Off;
                let panel=&mut self.proposal_panel;
                let mut open=self.appearance_open;
                egui::Window::new("NEXORA · локальный сценарий").open(&mut open).default_width(430.).vscroll(true).show(ctx,|ui|{
                    panel.appearance_ui(ui,appearance_scope,transfer_ready,local_preview);
                });
                self.appearance_open=open;
                if !open{self.proposal_panel.close_appearance();}
                let mut workflow_open=self.workflow_open;
                egui::Window::new("NEXORA · локальная команда").open(&mut workflow_open).default_width(430.).vscroll(true).show(ctx,|ui|{
                    self.proposal_panel.workflow_ui(ui,appearance_scope,transfer_ready);
                });
                self.workflow_open=workflow_open;
                if !workflow_open{self.proposal_panel.close_workflow();}
                if ui.button("Игровая диагностика…").clicked(){self.game_open=true;}
                let mut game_cmd=None;
                let busy=self.busy();
                egui::Window::new("Игровая диагностика").open(&mut self.game_open).default_width(430.0).vscroll(true).show(ui.ctx(),|ui|{
                    ui.label("Снимок по нажатию: CPU/RAM Windows, память Aurora и показатели одной NVIDIA-карты, если доступны. Это не FPS игры. Данные не отправляются модели.");
                    ui.strong(match self.game_active {Some(true)=>"Сессия активна. Автосбор выключен.",Some(false)=>"Сессия не запущена.",None=>"Состояние не подтверждено. Нажми «Состояние»."});
                    ui.horizontal_wrapped(|ui|{for (name,cmd) in [("Начать","start"),("Снимок","sample"),("Итог","summary"),("Состояние","status"),("Остановить","stop")] {
                        let enabled=match cmd {"status"=>true,"start"=>self.game_active==Some(false),_=>self.game_active==Some(true)};
                        if ui.add_enabled(!busy && enabled,egui::Button::new(name)).clicked(){game_cmd=Some(cmd);}
                    }});
                    if !self.game_result.is_empty(){ui.separator();ui.label(&self.game_result);
                        if ui.button("Скрыть отчёт").clicked(){self.game_result.clear();}
                    }
                    ui.weak("Сессия остаётся только в ОЗУ до остановки или выхода. Закрытие панели не включает фоновый сбор.");
                });
                if let Some(cmd)=game_cmd{self.submit(Source::Keyboard,format!("/game {cmd}"));}
                let action_busy=self.busy();
                if let Some(command)=self.actions.show(ui, action_busy, self.active.is_some() && self.actions_job){
                    match command{
                        action_editor::Intent::Stop=>self.stop(),
                        action_editor::Intent::Submit(cmd)=>self.submit(Source::Keyboard,cmd),
                    }
                }
                ui.collapsing("Распознать текст с изображения · локально",|ui|self.vision.ui(ui));
                ui.collapsing("Память проектов · только на этом устройстве", |ui| {
                    ui.label("Команды действуют только на указанный проект. Не отправляются моделям и не озвучиваются.");
                    ui.horizontal_wrapped(|ui|{
                        for (label,example) in [("Список","list пример"),("Добавить","set пример этап=черновик"),("Прочитать","get пример этап"),("Изменить","update пример #1 этап=готово"),("Срок","ttl пример #1 этап 30"),("Другие команды","help")]{
                            if ui.button(label).clicked(){self.work_command=example.into()}
                        }
                    });
                    ui.horizontal(|ui|{
                        ui.label("/work");
                        ui.text_edit_singleline(&mut self.work_command);
                        if ui.add_enabled(!self.busy(),egui::Button::new("Выполнить")).clicked(){
                            self.submit(Source::Keyboard,format!("/work {}",self.work_command.trim()));
                        }
                    });
                    if !self.work_result.is_empty(){
                        ui.horizontal(|ui|{
                            if ui.button("Скопировать результат").clicked(){ui.ctx().copy_text(self.work_result.clone());}
                            if ui.button("Скрыть").clicked(){self.work_result.clear();self.work_command.clear();}
                        });
                        egui::ScrollArea::vertical().id_salt("private-project-result").max_height(90.0).show(ui,|ui|{
                            // UI stays bounded even for the full single-project JSON export; Copy is explicit and complete.
                            let sample=self.work_result.chars().take(4000).collect::<String>();
                            if sample.len()<self.work_result.len(){ui.label("Показано начало. Кнопка копирует полный результат.");}
                            ui.label(sample);
                        });
                    }
                });
                ui.collapsing("Интеллект · локально / ChatGPT",|ui|{
                    ui.label(format!("Последние проверки в этом сеансе: Ollama · {} / Регистрация · {} / Каталог плана · {}", self.checks.label(Probe::Local), self.checks.label(Probe::Registration), self.checks.label(Probe::Plan)));
                    ui.weak("Каталог показывает список моделей, а не работающий ответ модели.");
                    if let Some(extra)=extra_settings(&self.settings_result,&self.plan.label){ui.label(extra);}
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
                      ui.label("Ollama:");
                      egui::ComboBox::from_id_salt("local_picker").selected_text(&self.model).show_ui(ui,|ui|{
                         for name in &self.local_models{if ui.selectable_label(name==&self.model,name).clicked(){choice=Some(name.clone());}}
                      });
                      if let Some(name)=choice{self.submit(Source::Keyboard,format!("/ollama {name}"))}
                    });
                    ui.label("Модель ChatGPT:");
                    egui::ComboBox::from_id_salt("plan_model").selected_text(self.cloud_model_label()).show_ui(ui,|ui|{
                      for model in &self.plan.models{ui.selectable_value(&mut self.plan_model,model.slug.clone(),&model.display_name);}
                    });
                    ui.horizontal_wrapped(|ui|{
                      ui.selectable_value(&mut self.plan_mode,Routing::Local,"Только Ollama");
                      ui.add_enabled_ui(!self.plan_model.is_empty()&&!self.plan.limited,|ui|{
                        ui.selectable_value(&mut self.plan_mode,Routing::Hybrid,"Гибрид: Ollama + /cloud");
                        ui.selectable_value(&mut self.plan_mode,Routing::ChatGpt,"Введённый текст в ChatGPT");
                      });
                    });
                    ui.collapsing("Разовый ChatGPT · без действий",|ui|self.conversation_panel(ui));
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
                ui.weak(self.plan_mode.explanation(self.profile.limits().llm));
                if self.prefs.style == Style::Preview {
                    ui.label("Черновик речи · только в ОЗУ, без отправки и истории");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.preview_text)
                                .id(preview_editor)
                                .hint_text("Введи или отредактируй локальный черновик")
                                .char_limit(presence::PREVIEW_LIMIT),
                        );
                        if ui.button("Стереть").clicked() {
                            self.clear_preview();
                        }
                    });
                }
                if !self.partial.is_empty() {
                    ui.colored_label(MINT, &self.partial);
                }
                ui.horizontal(|ui| {
                    let field = ui.add_sized(
                        [ui.available_width() - 132., 38.],
                        egui::TextEdit::singleline(&mut self.text)
                            .hint_text(self.plan_mode.hint(self.profile.limits().llm))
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
                        .add_enabled(
                            self.prefs.style != Style::Quiet && !self.onboarding,
                            egui::Button::new(if self.mic.is_some() {
                                "Выключить микрофон"
                            } else {
                                "Слушать «Аврора»"
                            }),
                        )
                        .clicked()
                    {
                        if self.mic.is_some() {
                            self.disable()
                        } else {
                            self.activate(ctx, false)
                        }
                    }
                    if ui
                        .add_enabled(
                            self.prefs.style != Style::Quiet && !self.onboarding,
                            egui::Checkbox::new(&mut self.voice, "Озвучивать"),
                        )
                        .changed()
                        && !self.voice
                    {
                        self.once_voice.cancel();
                        self.once_voice_start = None;
                        self.speaker = None;
                        self.playing = 0;
                        self.queue.clear();
                        self.split = Sentences::default();
                        self.resume()
                    }
                    ui.weak(self.voice_backend.as_str());
                    if self.prefs.style == Style::Quiet {
                        ui.weak("Тихий профиль: микрофон, F8 и озвучивание выключены.");
                    } else {
                        ui.weak("F8  Удерживать для речи     Esc  Стоп");
                    }
                });
            });
        if !self.compact {
            egui::SidePanel::left("tools")
                .exact_width(212.)
                .resizable(false)
                .frame(egui::Frame::new().fill(CARD).inner_margin(17))
                .show(ctx, |ui| {
                    ui.style_mut().spacing.item_spacing.y = 10.;
                    ui.label(T::new("ЛОКАЛЬНАЯ МОДЕЛЬ · OLLAMA").small().color(MINT));
                    ui.label(&self.model);
                    ui.weak(format!("Каталог: {}", self.checks.label(Probe::Local)));
                    ui.label(T::new("ОБЛАЧНАЯ МОДЕЛЬ · CHATGPT").small().color(MINT));
                    ui.label(self.cloud_model_label());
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
                        self.voice_studio();
                    }
                    ui.collapsing("Voice A · частный эксперимент", |ui| {
                        if let Some(o)=&self.voice_a_offer { ui.weak(o.label.as_str()); }
                        else { ui.weak("Сначала зарегистрируй локальные Python и веса Baya через Voice Studio CLI."); }
                        if ui.add_enabled(!self.busy(),egui::Button::new("Проверить регистрацию")).clicked(){
                            self.speaker=None;
                            self.voice_a=false;
                            self.voice_a_offer=aurora_voice::prosody::offer().ok();
                            self.voice_backend="Системный WinRT".into();
                        }
                        if ui.add_enabled(!self.busy()&&self.voice_a_offer.is_some(),egui::Checkbox::new(&mut self.voice_a,"Использовать Voice A в этой сессии")).changed(){
                            self.speaker=None;
                            self.voice_backend=if self.voice_a {"Voice A выбран · ещё не проверен".into()} else {"Системный WinRT".into()};
                        }
                        if ui.add_enabled(!self.busy()&&self.voice_a&&self.voice&&self.prefs.style!=Style::Quiet&&!self.onboarding,
                            egui::Button::new("Послушать контрольную фразу")).clicked(){
                            self.queue.push_back("Слушай, не спеши. Остальное может подождать.".into());
                        }
                        ui.weak("Без загрузок и автозапуска. Первая речь проверяет весь локальный runtime; это может занять время. Кнопка «Озвучивать» обязательна; при сбое будет явно показан WinRT.");
                    });
                    if ui.button("Очистить экран").clicked() {
                        self.stop();
                        self.request_failed = false;
                        self.error.clear();
                        self.log.clear()
                    }
                });
        }
        egui::CentralPanel::default()
            .frame(frame())
            .show(ctx, |ui| {
                let tight = self.compact || !self.log.is_empty() || ui.available_height() < 170.0;
                surface::render(ui, self.view, &self.snapshot(), tight);
                if self.log.is_empty() {
                    ui.add_space(if tight {
                        2.0
                    } else {
                        ui.available_height().max(0.0) * 0.1
                    });
                    ui.vertical_centered(|ui| {
                        ui.heading(T::new("Чем помочь?").size(28.));
                        ui.add_space(10.);
                        ui.label(
                            T::new("Узнайте состояние компьютера или задайте вопрос")
                                .weak()
                                .size(15.),
                        );
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for turn in &self.log {
                                ui.label(T::new(&turn.question).size(17.).strong());
                                ui.add_space(9.);
                                egui::Frame::new()
                                    .fill(CARD)
                                    .corner_radius(12)
                                    .inner_margin(16)
                                    .show(ui, |ui| {
                                        ui.set_min_width((ui.available_width() - 4.).max(0.));
                                        ui.colored_label(MINT, "Аврора");
                                        if !turn.text.is_empty() {
                                            ui.label(T::new(&turn.text).size(16.));
                                        }
                                        if let Some((note, failed)) = turn.feedback() {
                                            ui.colored_label(
                                                if failed { C::LIGHT_RED } else { C::LIGHT_GRAY },
                                                note,
                                            );
                                        }
                                    });
                                ui.add_space(22.);
                            }
                        });
                }
            });
        if self.personality_editor.as_mut().is_some_and(|e| !e.ui(ctx)) {
            self.personality_editor = None;
        }
        if self.onboarding {
            egui::Window::new("Как пользоваться Авророй")
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .show(ctx, |ui| {
                    ui.label("При запуске микрофон выключен. Каталоги проверяются только по твоей команде. Диктовка не отправляется в облако.");
                    for style in [Style::Normal, Style::Preview, Style::Quiet] {
                        ui.selectable_value(&mut self.draft_style, style, style.label());
                    }
                    ui.weak("После выбора: F8 для проверки микрофона, Voice Studio для выбора голоса, «Интеллект» для добровольной проверки подключения. Можно оставить всё выключенным.");
                    if ui.button("Открыть Voice Studio отдельно").clicked() { self.voice_studio(); }
                    ui.weak("Оформление меняется кнопкой «Вид» и не выдаёт разрешений на микрофон или сеть.");
                    ui.weak(match self.draft_style {
                        Style::Normal => "Локальные голосовые команды после включения микрофона.",
                        Style::Preview => "Речь попадает только в редактируемый черновик в памяти этого окна.",
                        Style::Quiet => "Только клавиатура: без микрофона и озвучивания.",
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Применить").clicked() {
                            if self.draft_style != self.prefs.style {
                                self.silence_for_settings();
                            }
                            self.prefs = Preferences { style: self.draft_style, onboarded: true };
                            self.prefs_error = self.prefs.save().is_err();
                            self.onboarding = false;
                        }
                        if ui.button("Не сейчас").clicked() {
                            self.draft_style = self.prefs.style;
                            self.onboarding = false;
                        }
                    });
                });
        }
    }
}
fn main() -> eframe::Result {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--qa-nexora-appearance-render-hosted"))
    {
        std::process::exit(proposal::hosted_appearance_render());
    }
    let _installed_lease = aurora_layout::hold_or_exit();
    if let Some(code) = aurora_vision::dispatch_worker() {
        std::process::exit(code)
    }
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
