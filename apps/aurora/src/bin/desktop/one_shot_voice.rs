//! Explicit speech of a completed one-shot text reply. Pure state/receipt policy.
//! No model, network, microphone or process APIs here; the existing owned speaker
//! service is the only consumer of prepared text fragments.
use aurora_voice::service::Sentences;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
const MAX_TEXT: usize = 16_384;
const MAX_FRAGMENTS: usize = 64;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Quality {
    Auto,
    RateOnly,
    Unaligned,
}
impl Quality {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Auto => "Voice A · автоматическая просодия",
            Self::RateOnly => "Voice A · только темп",
            Self::Unaligned => "Voice A · акценты не выровнены",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "BAYA_AUTO" => Some(Self::Auto),
            "BAYA_RATE_ONLY" => Some(Self::RateOnly),
            "BAYA_UNALIGNED" => Some(Self::Unaligned),
            _ => None,
        }
    }
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unaligned, _) | (_, Self::Unaligned) => Self::Unaligned,
            (Self::RateOnly, _) | (_, Self::RateOnly) => Self::RateOnly,
            _ => Self::Auto,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Idle,
    Ready,
    Speaking,
    Completed,
    Cancelled,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Notice {
    Backend(Quality),
    Acknowledged(Quality, bool),
    Failed,
}
#[derive(Default)]
pub(super) struct OnceVoice {
    complete_text: Option<String>,
    state: State,
    total: usize,
    done: usize,
    in_flight: bool,
    current: Option<Quality>,
    quality: Option<Quality>,
    deadline: Option<Instant>,
    phase_deadline: Option<Instant>,
    receipt: Option<String>,
}
fn safe(text: &str) -> bool {
    !text.trim().is_empty() && text.len()<=MAX_TEXT && text.chars().all(|c| {
        (!c.is_control() || matches!(c,'\n'|'\t')) && !matches!(c,'\u{061c}'|'\u{00ad}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
    })
}
impl OnceVoice {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(super) fn finish_text(&mut self, success: bool, text: &str) {
        self.reset();
        self.complete_text = (success && safe(text)).then(|| text.to_owned());
        if self.complete_text.is_some() {
            self.state = State::Ready;
        } else if success {
            self.state = State::Unavailable;
        }
    }
    /// The already-completed text only; independent of enrollment or speech permission.
    pub(super) fn completed_reply(&self) -> Option<&str> {
        if self.active() {
            None
        } else {
            self.complete_text.as_deref()
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.complete_text.is_some() && !self.active()
    }
    pub(super) fn active(&self) -> bool {
        self.state == State::Speaking
    }
    /// A complete response, current approved owner configuration and explicit UI click
    /// are all required; not callable by provider output, proposal peers, or voice input.
    pub(super) fn begin(
        &mut self,
        eligible: bool,
        owner: bool,
        receipt: &str,
    ) -> Option<VecDeque<String>> {
        if !owner
            || !eligible
            || !self.ready()
            || receipt.len() != 64
            || !receipt
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let original = self.complete_text.as_deref()?;
        let parts = Sentences::default().push(original, true);
        let exact_non_whitespace = parts
            .iter()
            .flat_map(|p| p.chars())
            .filter(|c| !c.is_whitespace())
            .eq(original.chars().filter(|c| !c.is_whitespace()));
        if parts.is_empty()
            || parts.len() > MAX_FRAGMENTS
            || parts.iter().any(|s| s.len() > 2048)
            || !exact_non_whitespace
        {
            self.state = State::Unavailable;
            self.complete_text = None;
            self.total = 0;
            self.done = 0;
            return None;
        }
        self.total = parts.len();
        self.done = 0;
        self.in_flight = false;
        self.current = None;
        self.quality = None;
        self.state = State::Speaking;
        self.receipt = Some(receipt.to_owned());
        let now = Instant::now();
        self.deadline = Some(now + Duration::from_secs(900));
        self.phase_deadline = Some(now + Duration::from_secs(360));
        Some(parts.into())
    }
    pub(super) fn matches_receipt(&self, receipt: Option<&str>) -> bool {
        self.active() && self.receipt.as_deref().is_some() && self.receipt.as_deref() == receipt
    }
    pub(super) fn can_send(&self) -> bool {
        self.active() && !self.in_flight && self.done < self.total && !self.expired()
    }
    pub(super) fn sent(&mut self) -> bool {
        if !self.can_send() {
            return false;
        }
        self.in_flight = true;
        self.current = None;
        if self.done > 0 {
            self.phase_deadline = Some(Instant::now() + Duration::from_secs(60));
        }
        true
    }
    /// Strict worker acknowledges exactly one outstanding fragment. A reported
    /// backend is not completion; DONE must match the preceding STATUS. Any error,
    /// fallback/unexpected message, duplicate or uncorrelated receipt fails closed.
    pub(super) fn notice(&mut self, line: &str) -> Notice {
        if !self.active() || !self.in_flight || self.expired() {
            self.fail();
            return Notice::Failed;
        }
        if let Some(q) = line.strip_prefix("STATUS_").and_then(Quality::parse) {
            if self.current.is_some() {
                self.fail();
                return Notice::Failed;
            }
            self.current = Some(q);
            self.phase_deadline = Some(Instant::now() + Duration::from_secs(90));
            return Notice::Backend(q);
        }
        if let Some(q) = line.strip_prefix("DONE_").and_then(Quality::parse) {
            if self.current != Some(q) {
                self.fail();
                return Notice::Failed;
            }
            self.done += 1;
            self.in_flight = false;
            self.current = None;
            self.quality = Some(self.quality.map_or(q, |old| old.merge(q)));
            let finished = self.done == self.total;
            if finished {
                self.state = State::Completed;
                self.receipt = None;
            }
            return Notice::Acknowledged(q, finished);
        }
        self.fail();
        Notice::Failed
    }
    pub(super) fn remaining(&self) -> Option<Duration> {
        if !self.active() {
            return None;
        }
        self.deadline
            .zip(self.phase_deadline)
            .map(|(a, b)| a.min(b).saturating_duration_since(Instant::now()))
    }
    pub(super) fn expired(&self) -> bool {
        self.remaining().is_some_and(|d| d.is_zero())
    }
    pub(super) fn fail(&mut self) {
        self.state = State::Unavailable;
        self.receipt = None;
        self.in_flight = false;
        self.current = None;
    }
    pub(super) fn cancel(&mut self) {
        if self.active() {
            self.state = State::Cancelled;
            self.receipt = None;
            self.in_flight = false;
            self.current = None;
        }
    }
    pub(super) fn status(&self) -> String {
        match self.state {
            State::Idle=>String::new(),
            State::Ready=>"Готовый текст можно отдельно озвучить Voice A.".into(),
            State::Speaking=>format!("{} · {}/{} завершено", self.current.or(self.quality).map_or("Voice A · ожидается локальный синтез",Quality::label), self.done,self.total),
            State::Completed=>format!("Озвучено: {} · {}/{}",self.quality.map_or("Voice A",Quality::label),self.done,self.total),
            State::Cancelled=>format!("Озвучивание отменено · {}/{} завершено",self.done,self.total),
            State::Unavailable=>format!("Voice A недоступен или ответ выходит за безопасный предел · {}/{} завершено. Системный голос не подставлялся.",self.done,self.total),
        }
    }
}
#[cfg(test)]
#[path = "one_shot_voice/tests.rs"]
mod tests;
