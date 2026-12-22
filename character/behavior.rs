//! Renderer-independent, fail-closed adapter for presentation events.
//! Epoch increases on operation replacement. Never derive playback from text.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum State {
    Offline,
    Starting,
    #[default]
    Idle,
    WakeWordWaiting,
    Listening,
    Recognizing,
    PreviewReady,
    Thinking,
    Generating,
    Speaking,
    Executing,
    Reading,
    SearchingMemory,
    AnalyzingImage,
    AwaitingConfirmation,
    Success,
    Warning,
    Error,
    Disconnected,
    Reconnecting,
    Cancelled,
    Quiet,
    Gaming,
    ShuttingDown,
}
#[derive(Default, Debug)]
pub struct Frame {
    pub state: State,
    pub jaw: f32,
    epoch: u64,
    sequence: u64,
    closed: bool,
}
#[derive(Default, Clone, Copy)]
pub struct Signals {
    pub microphone_live: bool,
    pub output_live: bool,
    pub quiet: bool,
    pub operation_confirmed: bool,
    pub authorized_read: bool,
    pub wake_enabled: bool,
}
impl Frame {
    pub fn update(
        &mut self,
        epoch: u64,
        sequence: u64,
        event: State,
        s: Signals,
        pcm: &[i16],
        dt_ms: u16,
    ) -> bool {
        use State::*;
        if epoch == 0
            || epoch < self.epoch
            || (epoch == self.epoch && (self.closed || sequence <= self.sequence))
        {
            return false;
        }
        if epoch != self.epoch {
            self.jaw = 0.;
        }
        self.epoch = epoch;
        self.sequence = sequence;
        self.closed = matches!(
            event,
            Cancelled | ShuttingDown | Offline | Error | Disconnected | Success
        );
        self.state = match event {
            Cancelled | ShuttingDown | Offline | Disconnected | Error => event,
            _ if s.quiet => Quiet,
            Listening | Recognizing if !s.microphone_live => Idle,
            WakeWordWaiting if !s.microphone_live || !s.wake_enabled => Idle,
            Speaking if !s.output_live || pcm.is_empty() => Idle,
            Success if !s.operation_confirmed => Idle,
            Reading | AnalyzingImage if !s.authorized_read => Idle,
            _ => event,
        };
        if self.state == Speaking {
            let samples = &pcm[..pcm.len().min(4096)];
            let rms = (samples
                .iter()
                .map(|&v| (v as f32 / 32768.).powi(2))
                .sum::<f32>()
                / samples.len() as f32)
                .sqrt();
            let target = ((rms - 0.008) * 7.).clamp(0., 1.);
            self.jaw = if target == 0. {
                0.
            } else {
                self.jaw + (target - self.jaw) * (1. - (-(dt_ms as f32) / 35.).exp())
            };
        } else {
            self.jaw = 0.
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::{State::*, *};
    #[test]
    fn guards() {
        for state in [
            Speaking,
            Listening,
            Recognizing,
            WakeWordWaiting,
            Success,
            Reading,
            AnalyzingImage,
        ] {
            let mut f = Frame::default();
            assert!(f.update(1, 1, state, Signals::default(), &[12345], 20));
            assert_eq!(f.state, Idle)
        }
    }
    #[test]
    fn playback() {
        let mut f = Frame::default();
        let s = Signals {
            output_live: true,
            ..Signals::default()
        };
        f.update(1, 1, Generating, s, &[32000], 40);
        assert_eq!(f.jaw, 0.);
        f.update(1, 2, Speaking, s, &[32000], 40);
        assert!(f.jaw > 0.5);
        f.update(1, 3, Speaking, s, &[0], 40);
        assert_eq!(f.jaw, 0.);
        f.update(1, 4, Speaking, s, &[32000], 40);
        f.update(1, 5, Cancelled, s, &[], 0);
        assert_eq!(f.jaw, 0.);
        assert!(!f.update(1, 6, Speaking, s, &[32000], 40));
        assert!(f.update(2, 1, Thinking, s, &[], 0));
        assert!(!f.update(1, 7, Error, s, &[], 0));
        assert_eq!(f.state, Thinking);
    }
    #[test]
    fn silence() {
        let mut f = Frame::default();
        let s = Signals {
            quiet: true,
            output_live: true,
            ..Signals::default()
        };
        f.update(1, 1, Speaking, s, &[32000], 40);
        assert_eq!(f.state, Quiet);
        assert_eq!(f.jaw, 0.);
        assert!(!f.update(1, 1, Idle, s, &[], 0));
    }
}
