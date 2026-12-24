//! In-window presence drawn from observed Desktop events only. No own timer, I/O, or capture.
use super::{
    dialogue::Routing,
    presence::{Audio, Mic},
};
use aurora_core::presence::Surface;
use eframe::egui::{self, Color32, RichText, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Idle,
    Opening,
    Paused,
    Mic,
    Recognizing,
    Request,
    Receiving,
    VoiceQueue,
    Synth,
    Attention,
    Fault,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Готова",
            Self::Opening => "Запуск микрофона",
            Self::Paused => "Микрофон на паузе",
            Self::Mic => "Микрофон активен",
            Self::Recognizing => "Распознаётся речь",
            Self::Request => "Запрос выполняется",
            Self::Receiving => "Поступает текст",
            Self::VoiceQueue => "Реплика в очереди",
            Self::Synth => "Передано на озвучивание",
            Self::Attention => "Проверь микрофон",
            Self::Fault => "Есть ошибка",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Idle | Self::Opening | Self::Paused => Color32::from_rgb(147, 174, 201),
            Self::Mic | Self::Recognizing => super::MINT,
            Self::Request | Self::Receiving => super::BLUE,
            Self::VoiceQueue | Self::Synth => Color32::from_rgb(207, 177, 251),
            Self::Attention | Self::Fault => Color32::from_rgb(255, 170, 140),
        }
    }
}

pub(super) struct Snapshot<'a> {
    pub audio: &'a Audio,
    pub partial: bool,
    pub task: Option<u64>,
    pub text_received: bool,
    pub voice_queued: bool,
    pub voice_pending: bool,
    pub voice_enabled: bool,
    pub failure: bool,
    pub route: Routing,
    pub models_allowed: bool,
}

impl Snapshot<'_> {
    pub fn phase(&self) -> Phase {
        // The HUD shows concurrent microphone/keyboard/voice states separately.
        if self.voice_pending {
            Phase::Synth
        } else if self.voice_queued {
            Phase::VoiceQueue
        } else if self.task.is_some() {
            if self.text_received {
                Phase::Receiving
            } else {
                Phase::Request
            }
        } else if self.failure || self.audio.mic == Mic::Failed {
            Phase::Fault
        } else if matches!(self.audio.mic, Mic::Retry | Mic::Lost | Mic::Unknown) {
            Phase::Attention
        } else if self.partial && self.audio.mic.capturing() {
            Phase::Recognizing
        } else if self.audio.mic.capturing() {
            Phase::Mic
        } else if self.audio.mic == Mic::Starting {
            Phase::Opening
        } else if self.audio.mic == Mic::Paused {
            Phase::Paused
        } else {
            Phase::Idle
        }
    }

    fn route_label(&self) -> &'static str {
        if !self.models_allowed {
            return "только локальные команды";
        }
        match self.route {
            Routing::Local => "Ollama + локальные команды",
            Routing::Hybrid => "Ollama; /cloud явно в ChatGPT",
            Routing::ChatGpt => "ChatGPT + локальные команды",
        }
    }

    fn voice_label(&self) -> &'static str {
        if self.voice_pending {
            "отправлено синтезатору"
        } else if self.voice_queued {
            "в очереди"
        } else if self.voice_enabled {
            "включено, нет реплик"
        } else {
            "выключено"
        }
    }
}

pub(super) fn render(ui: &mut egui::Ui, view: Surface, s: &Snapshot<'_>, compact: bool) {
    if view == Surface::Invisible {
        return;
    }
    let phase = s.phase();
    let ink = phase.color();
    match view {
        Surface::Orb => {
            ui.horizontal_wrapped(|ui| {
                let size = if compact { 36.0 } else { 72.0 };
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
                let center = r.center();
                let radius = size * (0.25 + 0.1 * s.audio.level.unwrap_or(0.0));
                ui.painter().circle_stroke(
                    center,
                    size * 0.42,
                    Stroke::new(1.0_f32, ink.gamma_multiply(0.5)),
                );
                ui.painter()
                    .circle_filled(center, radius, ink.gamma_multiply(0.19));
                ui.painter()
                    .circle_stroke(center, radius, Stroke::new(2.0_f32, ink));
                ui.vertical(|ui| {
                    ui.label(RichText::new(phase.label()).color(ink).strong());
                    if !compact {
                        ui.small(format!("Микрофон: {}", s.audio.mic.label()));
                    }
                });
            });
        }
        Surface::Wave => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Сигнал микрофона").color(ink).strong());
                match s.audio.level {
                    Some(v) => {
                        ui.label(format!("{:.0}%", v * 100.0));
                    }
                    None => {
                        ui.weak("Нет измерения");
                    }
                }
                ui.small(phase.label());
            });
            let w = ui.available_width().clamp(1.0, 480.0);
            let h = if compact { 18.0 } else { 40.0 };
            let (r, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
            ui.painter().line_segment(
                [r.left_bottom(), r.right_bottom()],
                Stroke::new(1.0_f32, Color32::DARK_GRAY),
            );
            let dx = w / 32.0;
            for (i, sample) in s.audio.peaks.iter().rev().enumerate() {
                if let Some(v) = sample {
                    let x = r.max.x - (i as f32 + 0.5) * dx;
                    let bottom = egui::pos2(x, r.max.y - 1.0);
                    if *v == 0.0 {
                        ui.painter().circle_filled(bottom, 1.0, ink);
                    } else {
                        ui.painter().line_segment(
                            [bottom, egui::pos2(x, bottom.y - (h - 2.0) * v)],
                            Stroke::new(dx.clamp(1.0, 4.0), ink),
                        );
                    }
                }
            }
        }
        Surface::Hud => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("HUD").color(ink).strong());
                ui.label(phase.label());
                ui.separator();
                ui.label(format!(
                    "Запрос: {}",
                    s.task.map_or_else(|| "нет".into(), |n| format!("#{n}"))
                ));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Микрофон: {}", s.audio.mic.label()));
                ui.label(format!("Озвучивание: {}", s.voice_label()));
            });
            ui.small(format!("Маршрут клавиатуры: {}", s.route_label()));
        }
        Surface::Invisible => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(a: &Audio) -> Snapshot<'_> {
        Snapshot {
            audio: a,
            partial: false,
            task: None,
            text_received: false,
            voice_queued: false,
            voice_pending: false,
            voice_enabled: false,
            failure: false,
            route: Routing::Local,
            models_allowed: true,
        }
    }

    #[test]
    fn replay_never_invents_inference_audio_or_live_model_access() {
        let a = Audio::default();
        let mut s = snapshot(&a);
        assert_eq!(s.phase(), Phase::Idle);
        s.text_received = true;
        assert_eq!(s.phase(), Phase::Idle);
        s.task = Some(7);
        s.text_received = false;
        assert_eq!(s.phase(), Phase::Request);
        s.text_received = true;
        assert_eq!(s.phase(), Phase::Receiving);
        s.voice_queued = true;
        assert_eq!(s.phase(), Phase::VoiceQueue);
        s.voice_pending = true;
        assert_eq!(s.phase(), Phase::Synth);
        s.models_allowed = false;
        s.route = Routing::ChatGpt;
        assert_eq!(s.route_label(), "только локальные команды");
        s.task = None;
        s.voice_queued = false;
        s.voice_pending = false;
        s.failure = true;
        assert_eq!(s.phase(), Phase::Fault);
    }

    #[test]
    fn wave_preserves_real_zero_and_missing_samples_and_discards_old_session() {
        let mut a = Audio::default();
        a.signal("0.8", true);
        assert!(a.peaks.is_empty());
        a.state(Mic::Direct);
        a.signal("0.9", false);
        assert!(a.peaks.is_empty());
        for _ in 0..50 {
            a.signal("0.25", true);
        }
        a.signal("NaN", true);
        a.signal("0", true);
        assert_eq!(a.peaks.len(), 32);
        assert_eq!(a.peaks[0], Some(0.25));
        assert_eq!(a.peaks[30], None);
        assert_eq!(a.peaks[31], Some(0.0));
        let mut s = snapshot(&a);
        s.partial = true;
        assert_eq!(s.phase(), Phase::Recognizing);
        a.state(Mic::Lost);
        assert!(a.peaks.is_empty());
        assert_eq!(snapshot(&a).phase(), Phase::Attention);
    }

    #[test]
    fn actual_egui_pass_emits_no_surface_for_invisible_and_layouts_fit_width() {
        let a = Audio::default();
        let s = snapshot(&a);
        for width in [320.0, 620.0, 960.0] {
            for mode in Surface::ALL {
                let ctx = egui::Context::default();
                let mut consumed = 0.0;
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 500.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let top = ui.cursor().min.y;
                            let right = ui.max_rect().right();
                            render(ui, mode, &s, width < 700.);
                            consumed = ui.cursor().min.y - top;
                            assert!(ui.min_rect().right() <= right + 1.);
                        });
                    },
                );
                fn text_from(shape: &egui::Shape, out: &mut Vec<String>) {
                    match shape {
                        egui::Shape::Vec(nested) => {
                            for child in nested {
                                text_from(child, out);
                            }
                        }
                        egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
                        _ => (),
                    }
                }
                let mut text = Vec::new();
                for shape in &output.shapes {
                    text_from(&shape.shape, &mut text);
                }
                let text = text.join(" ");
                match mode {
                    Surface::Invisible => {
                        assert!(consumed.abs() < 1.0);
                        assert!(text.is_empty());
                    }
                    Surface::Orb => {
                        assert!(consumed > 2.0);
                        assert!(text.contains("Готова"));
                    }
                    Surface::Wave => {
                        assert!(consumed > 2.0);
                        assert!(text.contains("Нет измерения"));
                    }
                    Surface::Hud => {
                        assert!(consumed > 2.0);
                        assert!(text.contains("Маршрут клавиатуры"));
                        assert!(text.contains("Микрофон: выключен"));
                    }
                }
            }
        }
    }
}
