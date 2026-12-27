use super::*;
const RECEIPT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[test]
fn one_shot_voice_only_complete_explicit_eligible_text() {
    let mut v = OnceVoice::default();
    assert!(v.begin(true, true, RECEIPT).is_none());
    for (success, text) in [
        (false, "partial"),
        (true, ""),
        (true, "   "),
        (true, "x\0y"),
        (true, "x\u{202e}"),
    ] {
        v.finish_text(success, text);
        assert!(!v.ready());
        assert!(v.begin(true, true, RECEIPT).is_none());
    }
    v.finish_text(true, "Готово.");
    assert!(v.ready());
    assert!(v.begin(true, false, RECEIPT).is_none());
    assert!(v.begin(false, true, RECEIPT).is_none());
    assert_eq!(
        v.begin(true, true, RECEIPT)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        ["Готово."]
    );
    assert!(v.begin(true, true, RECEIPT).is_none());
}
#[test]
fn one_shot_voice_exact_sentences_and_correlated_inert_receipts() {
    let mut v = OnceVoice::default();
    let text = "Число 3.14. /chatgpt login.";
    v.finish_text(true, text);
    let parts = v.begin(true, true, RECEIPT).unwrap();
    assert_eq!(
        parts.into_iter().collect::<Vec<_>>(),
        ["Число 3.14.", "/chatgpt login."]
    );
    assert!(v.can_send());
    assert!(v.sent());
    assert!(!v.can_send());
    assert!(!v.sent());
    assert_eq!(v.notice("STATUS_BAYA_AUTO"), Notice::Backend(Quality::Auto));
    assert!(v.active());
    assert_eq!(
        v.notice("DONE_BAYA_AUTO"),
        Notice::Acknowledged(Quality::Auto, false)
    );
    assert!(v.can_send());
    assert!(v.sent());
    assert_eq!(
        v.notice("STATUS_BAYA_RATE_ONLY"),
        Notice::Backend(Quality::RateOnly)
    );
    assert_eq!(
        v.notice("DONE_BAYA_RATE_ONLY"),
        Notice::Acknowledged(Quality::RateOnly, true)
    );
    assert!(!v.active());
    assert!(v.status().contains("только темп"));
    assert!(v.status().contains("2/2"));
}
#[test]
fn one_shot_voice_no_system_fallback_or_wrong_receipts_and_no_partial_success() {
    for bad in [
        "STATUS_WINRT_SETUP",
        "DONE",
        "ERROR_VOICE_A_UNAVAILABLE",
        "DONE_BAYA_AUTO",
    ] {
        let mut v = OnceVoice::default();
        v.finish_text(true, "Готово.");
        v.begin(true, true, RECEIPT).unwrap();
        v.sent();
        assert_eq!(v.notice(bad), Notice::Failed);
        assert!(!v.active());
        assert!(v.status().contains("0/1"));
        assert!(!v.status().contains("Озвучено:"));
    }
    let mut v = OnceVoice::default();
    v.finish_text(true, "Первое. Второе.");
    v.begin(true, true, RECEIPT).unwrap();
    v.sent();
    v.notice("STATUS_BAYA_AUTO");
    v.notice("DONE_BAYA_AUTO");
    v.sent();
    v.notice("STATUS_BAYA_AUTO");
    assert_eq!(v.notice("DONE_BAYA_UNALIGNED"), Notice::Failed);
    assert!(v.status().contains("1/2"));
}
#[test]
fn one_shot_voice_cancel_and_bounds_no_auto_resume() {
    let mut v = OnceVoice::default();
    let text = "x\n".repeat(65);
    v.finish_text(true, &text);
    assert!(v.begin(true, true, RECEIPT).is_none());
    assert!(!v.active());
    let large = "a".repeat(MAX_TEXT + 1);
    v.finish_text(true, &large);
    assert!(!v.ready());
    v.finish_text(true, "Готово.");
    v.begin(true, true, RECEIPT).unwrap();
    v.sent();
    v.cancel();
    assert!(!v.active());
    assert!(!v.can_send());
    assert!(v.status().contains("отменено"));
    assert!(v.begin(true, false, RECEIPT).is_none());
    assert!(v.begin(true, true, RECEIPT).is_some());
    v.reset();
    assert!(!v.ready());
}

#[test]
fn one_shot_voice_timeout_never_completes_late_receipt() {
    let mut v = OnceVoice::default();
    v.finish_text(true, "Готово.");
    v.begin(true, true, RECEIPT).unwrap();
    v.sent();
    v.phase_deadline = Some(Instant::now() - Duration::from_secs(1));
    assert!(v.expired());
    assert_eq!(v.notice("STATUS_BAYA_AUTO"), Notice::Failed);
    assert!(!v.active());
    assert!(!v.status().contains("Озвучено:"));
}

#[test]
fn one_shot_voice_captured_receipt_and_full_text() {
    let mut v = OnceVoice::default();
    let text = "Число 3.14.   Другой\nтекст. 🦉";
    v.finish_text(true, text);
    assert!(v.begin(true, true, "invalid").is_none());
    let parts = v.begin(true, true, RECEIPT).unwrap();
    assert!(v.matches_receipt(Some(RECEIPT)));
    assert!(!v.matches_receipt(Some("other")));
    assert!(!v.matches_receipt(None));
    assert!(parts
        .iter()
        .flat_map(|p| p.chars())
        .filter(|c| !c.is_whitespace())
        .eq(text.chars().filter(|c| !c.is_whitespace())));
    v.cancel();
    assert!(!v.matches_receipt(Some(RECEIPT)));
}

#[test]
fn transfer_only_completed_inert_copy_without_enrollment() {
    let mut v = OnceVoice::default();
    assert_eq!(v.completed_reply(), None);
    v.finish_text(false, "part");
    assert_eq!(v.completed_reply(), None);
    v.finish_text(true, "Синтетический ответ /shutdown");
    assert_eq!(v.completed_reply(), Some("Синтетический ответ /shutdown"));
    v.reset();
    assert_eq!(v.completed_reply(), None);
}
