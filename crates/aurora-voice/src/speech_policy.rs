//! Backend selection shared by the existing normal service and opt-in strict
//! Voice A service. No playback, profile, process or network dependencies here.
use std::io;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    ExistingFallback,
    ApprovedOnly,
}
impl Policy {
    pub(crate) fn strict(self) -> bool {
        self == Self::ApprovedOnly
    }
}
/// Normal voice retains eager setup. Strict helper must wait for an owner-sent
/// validated fragment after the Desktop job assignment, not spawn Python at launch.
pub(crate) fn initial<T>(
    policy: Policy,
    start: impl FnOnce() -> io::Result<T>,
) -> (Option<T>, &'static str) {
    if policy.strict() {
        return (None, "DONE_WINRT_SETUP");
    }
    match start() {
        Ok(s) => (Some(s), "DONE_WINRT_WORKER"),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => (None, "DONE_WINRT_TIMEOUT"),
        Err(_) => (None, "DONE_WINRT_SETUP"),
    }
}
pub(crate) struct Decision<T> {
    pub(crate) label: &'static str,
    pub(crate) audio: Option<T>,
    pub(crate) failed_sidecar: bool,
}
pub(crate) fn choose<T>(
    policy: Policy,
    reply: Option<io::Result<(String, T)>>,
    fallback: &mut &'static str,
    render_fallback: impl FnOnce() -> Option<T>,
) -> Decision<T> {
    if let Some(Ok((status, audio))) = reply {
        let label = match status.as_str() {
            "BAYA_AUTO" => Some("DONE_BAYA_AUTO"),
            "BAYA_UNALIGNED" => Some("DONE_BAYA_UNALIGNED"),
            "BAYA_RATE_ONLY" => Some("DONE_BAYA_RATE_ONLY"),
            _ => None,
        };
        if let Some(label) = label {
            return Decision {
                label,
                audio: Some(audio),
                failed_sidecar: false,
            };
        }
        *fallback = "DONE_WINRT_WORKER";
    } else if let Some(Err(e)) = reply {
        *fallback = if e.kind() == io::ErrorKind::TimedOut {
            "DONE_WINRT_TIMEOUT"
        } else {
            "DONE_WINRT_WORKER"
        };
    }
    if policy.strict() {
        // Unlike regular voice service, this exact route never invokes WinRT.
        Decision {
            label: "ERROR_VOICE_A_UNAVAILABLE",
            audio: None,
            failed_sidecar: true,
        }
    } else {
        Decision {
            label: fallback,
            audio: render_fallback(),
            failed_sidecar: true,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approved_voice_policy_initial_gate_does_not_start_strict_worker() {
        let (side, _) = initial::<u8>(Policy::ApprovedOnly, || {
            panic!("No pre-input Sidecar start")
        });
        assert!(side.is_none());
        let (side, _) = initial(Policy::ExistingFallback, || Ok(1));
        assert_eq!(side, Some(1));
    }

    #[test]
    fn approved_voice_policy_never_calls_fallback_when_unavailable() {
        for reply in [
            None,
            Some(Err(io::ErrorKind::TimedOut.into())),
            Some(Err(io::Error::other("fixture"))),
            Some(Ok(("ERROR".into(), 1))),
            Some(Ok(("UNKNOWN".into(), 1))),
        ] {
            let mut fallback = "DONE_WINRT_SETUP";
            let d = choose(Policy::ApprovedOnly, reply, &mut fallback, || {
                panic!("WinRT must not be used")
            });
            assert_eq!(d.label, "ERROR_VOICE_A_UNAVAILABLE");
            assert!(d.audio.is_none() && d.failed_sidecar);
        }
    }
    #[test]
    fn approved_voice_policy_preserves_actual_baya_modes() {
        for (status, label) in [
            ("BAYA_AUTO", "DONE_BAYA_AUTO"),
            ("BAYA_RATE_ONLY", "DONE_BAYA_RATE_ONLY"),
            ("BAYA_UNALIGNED", "DONE_BAYA_UNALIGNED"),
        ] {
            let mut fallback = "DONE_WINRT_SETUP";
            let d = choose(
                Policy::ApprovedOnly,
                Some(Ok((status.into(), 7))),
                &mut fallback,
                || panic!("no fallback"),
            );
            assert_eq!(d.label, label);
            assert_eq!(d.audio, Some(7));
            assert!(!d.failed_sidecar);
        }
    }
    #[test]
    fn approved_voice_policy_does_not_change_existing_normal_fallback() {
        let mut fallback = "DONE_WINRT_SETUP";
        let d = choose(Policy::ExistingFallback, None, &mut fallback, || Some(4));
        assert_eq!(d.label, "DONE_WINRT_SETUP");
        assert_eq!(d.audio, Some(4));
        assert!(d.failed_sidecar);
        let d = choose(
            Policy::ExistingFallback,
            Some(Err(io::ErrorKind::TimedOut.into())),
            &mut fallback,
            || Some(5),
        );
        assert_eq!(d.label, "DONE_WINRT_TIMEOUT");
        assert_eq!(d.audio, Some(5));
    }
}
