use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
fn offer(text: &str) -> Offer {
    Offer::negotiate(
        VERSION,
        CHATGPT_TEXT_ONCE,
        text.into(),
        "fixture-account".into(),
        "fixture-model".into(),
    )
    .unwrap()
}
fn approved(text: &str) -> Approved {
    offer(text)
        .confirm("fixture-account", "fixture-model", true)
        .unwrap()
}
#[test]
fn exact_version_capability_and_printable_bounded_text() {
    for (v, c) in [(1, 1), (2, 0), (2, 2), (255, 255)] {
        assert!(matches!(
            Offer::negotiate(v, c, "test".into(), "ac".into(), "model".into()),
            Err(Failure::Protocol)
        ));
    }
    for text in [
        "",
        "   ",
        "test\u{1b}[0m",
        "x\u{202e}y",
        "x\r",
        "x\u{200b}y",
        &"а".repeat(1025),
    ] {
        assert!(matches!(
            Offer::negotiate(2, 1, text.into(), "ac".into(), "m".into()),
            Err(Failure::Invalid)
        ));
    }
    for (a, m) in [("", "m"), ("a b", "m"), ("ac", "x/y"), ("ac", "")] {
        assert!(matches!(
            Offer::negotiate(2, 1, "test".into(), a.into(), m.into()),
            Err(Failure::Invalid)
        ));
    }
    assert_eq!(offer("Привет\nКак дела?").text(), "Привет\nКак дела?");
    assert_eq!(offer(&"a".repeat(MAX_INPUT_BYTES)).model(), "fixture-model");
}
#[test]
fn owner_denial_selection_change_expiry() {
    assert!(matches!(
        offer("test").confirm("fixture-account", "fixture-model", false),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        offer("test").confirm("other", "fixture-model", true),
        Err(Failure::ScopeChanged)
    ));
    assert!(matches!(
        offer("test").confirm("fixture-account", "other", true),
        Err(Failure::ScopeChanged)
    ));
    let mut stale = offer("test");
    stale.deadline = Instant::now() - Duration::from_secs(1);
    assert!(matches!(
        stale.confirm("fixture-account", "fixture-model", true),
        Err(Failure::Expired)
    ));
}
#[tokio::test]
async fn literal_command_text_is_only_provider_input() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let result = execute(
        approved("/chatgpt login"),
        true,
        CancellationToken::new(),
        move |s| {
            let tx = tx.clone();
            async move { tx.send(s).await.is_ok() }
        },
        move |r, out| async move {
            count.fetch_add(1, Ordering::Relaxed);
            assert_eq!(r.text.as_str(), "/chatgpt login");
            assert_eq!(r.registration, "fixture-account");
            assert_eq!(r.model, "fixture-model");
            assert!(out.part("только ".into()).await);
            assert!(out.part("текст".into()).await);
            Ok(())
        },
    )
    .await;
    assert_eq!(result, Ok(()));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(rx.recv().await.as_deref(), Some("только "));
    assert_eq!(rx.recv().await.as_deref(), Some("текст"));
    assert!(rx.recv().await.is_none());
}
#[tokio::test]
async fn restricted_cancelled_expired_never_call_provider() {
    let token = CancellationToken::new();
    token.cancel();
    let mut stale = approved("test");
    stale.0.deadline = Instant::now() - Duration::from_secs(1);
    for (a, allowed, cancel, expected) in [
        (
            approved("test"),
            false,
            CancellationToken::new(),
            Failure::Restricted,
        ),
        (approved("test"), true, token, Failure::Cancelled),
        (stale, true, CancellationToken::new(), Failure::Expired),
    ] {
        let result = execute(
            a,
            allowed,
            cancel,
            |_| async { panic!("unexpected output") },
            |_, _| async { panic!("provider must not be called") },
        )
        .await;
        assert_eq!(result, Err(expected));
    }
}
#[tokio::test]
async fn response_budget_exact_and_never_report_partial_overflow_success() {
    let result = execute(
        approved("test"),
        true,
        CancellationToken::new(),
        |_| async { true },
        |_, out| async move {
            assert!(out.part("x".repeat(MAX_OUTPUT_BYTES)).await);
            assert!(!out.part("x".into()).await);
            Ok(())
        },
    )
    .await;
    assert_eq!(result, Err(Failure::OutputLimit));
    let result = execute(
        approved("test"),
        true,
        CancellationToken::new(),
        |_| async { true },
        |_, out| async move {
            for _ in 0..MAX_OUTPUT_PARTS {
                assert!(out.part("x".into()).await);
            }
            assert!(!out.part("x".into()).await);
            Ok(())
        },
    )
    .await;
    assert_eq!(result, Err(Failure::OutputLimit));
}
#[tokio::test]
async fn no_text_or_rejected_scope_never_success() {
    let result = execute(
        approved("test"),
        true,
        CancellationToken::new(),
        |_| async { true },
        |_, _| async { Ok(()) },
    )
    .await;
    assert_eq!(result, Err(Failure::Empty));
    let result = execute(
        approved("test"),
        true,
        CancellationToken::new(),
        |_| async { true },
        |_, out| async move {
            assert!(out.part("частично".into()).await);
            Err(Failure::ScopeChanged)
        },
    )
    .await;
    assert_eq!(result, Err(Failure::ScopeChanged));
    let result = execute(
        approved("test"),
        true,
        CancellationToken::new(),
        |_| async { false },
        |_, out| async move {
            assert!(!out.part("discard".into()).await);
            Ok(())
        },
    )
    .await;
    assert_eq!(result, Err(Failure::Cancelled));
}
#[tokio::test]
async fn cancellation_interrupts_stalled_provider_and_stream_sink() {
    for phase in 0..2 {
        let token = CancellationToken::new();
        let c = token.clone();
        let stopper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            c.cancel();
        });
        let result = execute(
            approved("test"),
            true,
            token,
            |_| std::future::pending::<bool>(),
            |_, out| async move {
                if phase == 0 {
                    std::future::pending::<()>().await;
                } else {
                    out.part("blocked".into()).await;
                }
                Ok(())
            },
        )
        .await;
        assert_eq!(result, Err(Failure::Cancelled));
        stopper.await.unwrap();
    }
}
#[tokio::test]
async fn total_deadline_includes_provider_and_sink() {
    for phase in 0..2 {
        let result = execute_bounded(
            approved("test"),
            true,
            CancellationToken::new(),
            |_| std::future::pending::<bool>(),
            |_, out| async move {
                if phase == 0 {
                    std::future::pending::<()>().await;
                } else {
                    out.part("blocked".into()).await;
                }
                Ok(())
            },
            Duration::from_millis(20),
        )
        .await;
        assert_eq!(result, Err(Failure::Timeout));
    }
}

#[tokio::test]
async fn retained_sink_is_closed_when_the_response_has_finished() {
    let retained = Arc::new(Mutex::new(None));
    let store = retained.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let sink_calls = calls.clone();
    let result = execute(
        approved("test"),
        true,
        CancellationToken::new(),
        move |_| {
            sink_calls.fetch_add(1, Ordering::Relaxed);
            std::future::ready(true)
        },
        move |_, out| async move {
            assert!(out.part("ok".into()).await);
            *store.lock().unwrap() = Some(out);
            Ok(())
        },
    )
    .await;
    assert_eq!(result, Ok(()));
    let late = retained.lock().unwrap().take().unwrap();
    assert!(!late.part("late".into()).await);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}
