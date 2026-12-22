//! Desktop-only, ephemeral session state. No network, disk, authentication or worker startup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mic {
    #[default]
    Off,
    Starting,
    Wake,
    Direct,
    Active,
    Paused,
    Lost,
    Retry,
    Failed,
    Unknown,
}

impl Mic {
    pub fn status(raw: &str) -> Self {
        match raw {
            "LISTENING" => Self::Wake,
            "DIRECT" => Self::Direct,
            "ACTIVE" => Self::Active,
            "PAUSED" => Self::Paused,
            "RETRY" => Self::Retry,
            "ERROR" => Self::Failed,
            s if s
                .strip_prefix("LOST ")
                .and_then(|n| n.parse::<u64>().ok())
                .is_some_and(|n| n > 0) =>
            {
                Self::Lost
            }
            _ => Self::Unknown,
        }
    }

    pub fn capturing(self) -> bool {
        matches!(self, Self::Direct | Self::Wake | Self::Active)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "выключен",
            Self::Starting => "запуск распознавания",
            Self::Wake => "слушает слово «Аврора»",
            Self::Direct => "прямая запись F8",
            Self::Active => "слушает после обращения",
            Self::Paused => "на паузе",
            Self::Lost => "пропуск звуковых данных",
            Self::Retry => "устройство недоступно · повтор открытия",
            Self::Failed => "ошибка распознавания",
            Self::Unknown => "состояние не подтверждено",
        }
    }
}

#[derive(Default)]
pub struct Audio {
    // Recent measured peaks only, never raw samples or transcript.
    pub peaks: std::collections::VecDeque<Option<f32>>,
    pub mic: Mic,
    pub level: Option<f32>,
}

impl Audio {
    pub fn state(&mut self, mic: Mic) {
        self.mic = mic;
        if !mic.capturing() {
            self.level = None;
            self.peaks.clear();
        }
    }

    pub fn signal(&mut self, raw: &str, wave_visible: bool) {
        self.level = raw
            .parse::<f32>()
            .ok()
            .filter(|v| self.mic.capturing() && v.is_finite() && (0.0..=1.0).contains(v));
        if self.mic.capturing() && wave_visible {
            if self.peaks.len() == 32 {
                self.peaks.pop_front();
            }
            self.peaks.push_back(self.level);
        }

    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Local,
    Registration,
    Plan,
}

impl Probe {
    pub fn command(q: &str) -> Option<Self> {
        // Match the exact command vocabulary accepted by core. No auth operation is a model probe.
        let (first, arg) = q.trim().split_once(' ').unwrap_or((q.trim(), ""));
        match (first.to_ascii_lowercase().as_str(), arg.trim()) {
            ("/ollama", "" | "models") => Some(Self::Local),
            ("/chatgpt", "" | "status") => Some(Self::Registration),
            ("/chatgpt", "models") => Some(Self::Plan),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Finding {
    #[default]
    Unknown,
    Pending,
    Observed(usize),
    Unavailable,
    Cancelled,
}

#[derive(Default)]
pub struct Checks {
    last: [Finding; 3],
    pending: Option<(Probe, Option<usize>)>,
}

impl Checks {
    pub fn start(&mut self, p: Option<Probe>) {
        self.cancel();
        if let Some(p) = p {
            self.last[p as usize] = Finding::Pending;
            self.pending = Some((p, None));
        }
    }

    pub fn observe(&mut self, probe: Probe, count: usize) {
        if let Some((p, n)) = &mut self.pending {
            if *p == probe {
                *n = Some(count);
            }
        }
    }

    pub fn finish(&mut self, success: bool) {
        if let Some((p, n)) = self.pending.take() {
            self.last[p as usize] = if success {
                n.map_or(Finding::Unavailable, Finding::Observed)
            } else {
                Finding::Unavailable
            };
        }
    }

    pub fn invalidate_plan(&mut self) {
        // A catalog for one registration must never be shown as another's result.
        for p in [Probe::Plan, Probe::Registration] {
            if self.pending.is_none_or(|(active, _)| active != p) {
                self.last[p as usize] = Finding::Unknown;
            }
        }
    }

    pub fn cancel(&mut self) {
        if let Some((p, _)) = self.pending.take() {
            self.last[p as usize] = Finding::Cancelled;
        }
    }

    pub fn label(&self, p: Probe) -> String {
        match self.last[p as usize] {
            Finding::Unknown => "не проверено".into(),
            Finding::Pending => "идёт проверка…".into(),
            Finding::Unavailable => "проверка не удалась".into(),
            Finding::Cancelled => "проверка отменена".into(),
            Finding::Observed(0) if p == Probe::Registration => {
                "сохранённой регистрации нет".into()
            }
            Finding::Observed(_) if p == Probe::Registration => {
                "сохранённая регистрация найдена".into()
            }
            Finding::Observed(n) => format!("моделей в ответе: {n}"),
        }
    }
}

pub const PREVIEW_LIMIT: usize = 2048;

#[derive(Debug, PartialEq, Eq)]
pub enum Final<'a> {
    Ignore,
    Stop,
    Preview(String),
    Speech(&'a str),
}

pub fn final_event(mic: Mic, quiet: bool, preview: bool, text: &str) -> Final<'_> {
    if quiet || !mic.capturing() || text.trim().is_empty() {
        Final::Ignore
    } else if text.eq_ignore_ascii_case("стоп") || text.eq_ignore_ascii_case("отмена") {
        Final::Stop
    } else if preview {
        Final::Preview(text.chars().take(PREVIEW_LIMIT).collect())
    } else {
        Final::Speech(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_device_loss_and_recovery_without_level_implying_capture() {
        let mut a = Audio::default();
        for (s, expected) in [
            ("PAUSED", Mic::Paused),
            ("LISTENING", Mic::Wake),
            ("ACTIVE", Mic::Active),
            ("DIRECT", Mic::Direct),
            ("LOST 2", Mic::Lost),
            ("RETRY", Mic::Retry),
            ("DIRECT", Mic::Direct),
            ("ERROR", Mic::Failed),
            ("bad", Mic::Unknown),
        ] {
            a.state(Mic::status(s));
            a.signal("0.0", false);
            assert_eq!(a.mic, expected);
            assert_eq!(a.level, expected.capturing().then_some(0.0));
            a.signal("NaN", false);
            assert_eq!(a.level, None);
        }
        a.state(Mic::Starting);
        a.signal("1", false);
        assert_eq!(a.mic, Mic::Starting);
        assert!(a.level.is_none());
    }

    #[test]
    fn failure_or_cancel_never_reports_cached_or_unobserved_success() {
        let mut checks = Checks::default();
        checks.start(Some(Probe::Local));
        checks.observe(Probe::Local, 9);
        checks.finish(false);
        assert_eq!(checks.last[0], Finding::Unavailable);
        checks.start(Some(Probe::Registration));
        checks.observe(Probe::Registration, 1);
        checks.finish(true);
        assert_eq!(checks.last[1], Finding::Observed(1));
        checks.start(Some(Probe::Plan));
        checks.observe(Probe::Local, 7);
        checks.finish(true);
        assert_eq!(checks.last[2], Finding::Unavailable);
        checks.start(Some(Probe::Plan));
        checks.observe(Probe::Plan, 5);
        checks.cancel();
        checks.finish(true);
        assert_eq!(checks.last[2], Finding::Cancelled);
        checks.invalidate_plan();
        assert_eq!(checks.last[1], Finding::Unknown);
        assert_eq!(checks.last[2], Finding::Unknown);
        checks.start(Some(Probe::Local));
        checks.observe(Probe::Local, 0);
        checks.finish(true);
        assert_eq!(checks.last[0], Finding::Observed(0));
    }

    #[test]
    fn commands_do_not_turn_chat_or_signin_into_probe_success() {
        assert_eq!(Probe::command("/CHATGPT status"), Some(Probe::Registration));
        assert_eq!(Probe::command("/chatgpt models"), Some(Probe::Plan));
        assert_eq!(Probe::command("/ollama"), Some(Probe::Local));
        for q in [
            "/cloud hello",
            "/chatgpt login",
            "/ollama model-x",
            "text /ollama models",
        ] {
            assert_eq!(Probe::command(q), None);
        }
    }

    #[test]
    fn preview_never_returns_a_routable_command_or_keyboard_source() {
        for s in ["/cloud test", "/chatgpt login", "/work delete X", "привет"] {
            assert_eq!(
                final_event(Mic::Direct, false, true, s),
                Final::Preview(s.into())
            );
            assert_eq!(final_event(Mic::Direct, true, true, s), Final::Ignore);
            assert_eq!(final_event(Mic::Retry, false, false, s), Final::Ignore);
        }
        assert_eq!(
            final_event(Mic::Wake, false, false, "время"),
            Final::Speech("время")
        );
        assert_eq!(final_event(Mic::Direct, false, true, "отмена"), Final::Stop);
        match final_event(Mic::Direct, false, true, &"а".repeat(9000)) {
            Final::Preview(text) => assert_eq!(text.chars().count(), PREVIEW_LIMIT),
            _ => panic!("missing local preview"),
        }
    }
}
