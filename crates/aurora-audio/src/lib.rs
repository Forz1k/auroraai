/// Input time is measured in 16 kHz samples, including silence.
pub struct Gate {
    names: Vec<String>,
    min_conf: f64,
    window: u64,
    deadline: Option<u64>,
}

impl Gate {
    pub fn new(name: &str, min_conf: f64, seconds: u32) -> Self {
        Self {
            names: vec![name.to_lowercase()],
            min_conf,
            window: u64::from(seconds) * 16000,
            deadline: None,
        }
    }

    pub fn add_alias(&mut self, alias: &str) {
        self.names.push(alias.to_lowercase());
    }

    pub fn accept<'a>(&mut self, text: &'a str, confidence: f64, now: u64) -> Option<&'a str> {
        let text = text.trim();
        text.split_whitespace().next()?;
        let command = if let Some(len) = self.prefix(text) {
            if !(self.min_conf..=1.0).contains(&confidence) {
                self.deadline = None;
                return None;
            }
            &text[len..]
        } else if self.deadline.is_some_and(|end| now <= end) {
            text
        } else {
            return None;
        };
        self.deadline = Some(now.saturating_add(self.window));
        let command = command.trim();
        (!command.is_empty()).then_some(command)
    }

    pub fn prefix(&self, text: &str) -> Option<usize> {
        self.names
            .iter()
            .filter_map(|name| {
                let mut rest = text;
                for expected in name.split_whitespace() {
                    rest = rest.trim_start();
                    let word = rest.split_whitespace().next()?;
                    if word.to_lowercase() != expected {
                        return None;
                    }
                    rest = &rest[word.len()..];
                }
                Some(text.len() - rest.len())
            })
            .max()
    }

    pub fn reset(&mut self) {
        self.deadline = None;
    }

    pub fn active(&self, now: u64) -> bool {
        self.deadline.is_some_and(|deadline| now <= deadline)
    }
}

/// Reports wake-window edges on the actual sample clock, independently of signal energy.
#[derive(Default)]
pub struct WakeIndicator(bool);

impl WakeIndicator {
    pub fn changed(&mut self, gate: &Gate, now: u64) -> Option<&'static str> {
        let active = gate.active(now);
        if active == self.0 {
            return None;
        }
        self.0 = active;
        Some(if active { "ACTIVE" } else { "LISTENING" })
    }
}

/// Energy indicator with 100 ms hold for 20 ms frames. Never clips STT input.
#[derive(Default)]
pub struct Activity(u8);
impl Activity {
    pub fn update(&mut self, frame: &[i16]) -> bool {
        let energy: u64 = frame.iter().map(|&s| i64::from(s).pow(2) as u64).sum();
        self.0 = if energy > frame.len() as u64 * 350 * 350 {
            6
        } else {
            self.0.saturating_sub(1)
        };
        self.0 > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_word_only() {
        let mut gate = Gate::new("Аврора", 0.65, 5);
        for text in ["аврорами привет", "это аврора", ""] {
            assert_eq!(gate.accept(text, 1., 0), None);
        }
        assert_eq!(gate.accept("аврора привет", 0.64, 1), None);
        assert_eq!(gate.accept("аврора привет", 0.65, 2), Some("привет"));
        assert_eq!(gate.accept("ещё", 0., 80002), Some("ещё"));
        assert_eq!(gate.accept("поздно", 1., 160003), None);
    }
    #[test]
    fn longest_phrase_wins() {
        let mut gate = Gate::new("эй", 0.6, 10);
        gate.add_alias("эй аврора");
        assert_eq!(gate.accept("Эй Аврора время", 0.9, 0), Some("время"));
        gate.reset();
        assert_eq!(gate.accept("время", 0.9, 1), None);
    }
    #[test]
    fn alias_is_opt_in() {
        let mut gate = Gate::new("аврора", 0.65, 5);
        assert_eq!(gate.accept("авроры привет", 1., 0), None);
        gate.add_alias("Авроры");
        assert_eq!(gate.accept("авроры привет", 0.5, 1), None);
        assert_eq!(gate.accept("авроры привет", 0.7, 2), Some("привет"));
        assert_eq!(gate.accept("аврора привет", 0.7, 3), Some("привет"));
    }
    #[test]
    fn separate_wake() {
        let mut gate = Gate::new("мария", 0.5, 2);
        assert_eq!(gate.accept("Мария", 1., 1), None);
        assert_eq!(gate.accept("время", 0., 16001), Some("время"));
    }
    #[test]
    fn actual_wake_window_refreshes_and_expires_on_silent_frames() {
        let mut gate = Gate::new("Аврора", 0.6, 1);
        let mut indicator = WakeIndicator::default();
        assert_eq!(indicator.changed(&gate, 0), None);
        assert_eq!(gate.accept("аврора", 0.8, 320), None);
        assert_eq!(indicator.changed(&gate, 320), Some("ACTIVE"));
        assert_eq!(gate.accept("время", 0.1, 960), Some("время"));
        assert_eq!(indicator.changed(&gate, 16_960), None);
        assert_eq!(indicator.changed(&gate, 17_280), Some("LISTENING"));
        assert_eq!(indicator.changed(&gate, 17_600), None);
        assert_eq!(gate.accept("аврора время", 0.8, 18_000), Some("время"));
        assert_eq!(indicator.changed(&gate, 18_000), Some("ACTIVE"));
        gate.reset();
        assert_eq!(indicator.changed(&gate, 18_000), Some("LISTENING"));
    }

    #[test]
    fn silence_and_hold() {
        let mut a = Activity::default();
        assert!(!a.update(&[0; 320]));
        assert!(a.update(&[i16::MIN; 320]));
        for _ in 0..5 {
            assert!(a.update(&[0; 320]));
        }
        assert!(!a.update(&[0; 320]));
    }
}
