//! Real egui input/response on the production owner panel; no Desktop Runtime,
//! microphone, provider or private profile is ever started by these fixtures.
use super::*;
use std::time::{Duration, Instant};

fn frame(
    ctx: &egui::Context,
    panel: &mut Panel,
    ready: bool,
    draft: Option<&str>,
    events: Vec<egui::Event>,
) -> AppearanceUi {
    panel.poll(false, false, ready, ctx);
    let mut probe = AppearanceUi::default();
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(760., 620.),
            )),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                probe = panel.appearance_ui(ui, true, ready, draft);
            });
        },
    );
    probe
}
fn click(
    ctx: &egui::Context,
    panel: &mut Panel,
    ready: bool,
    draft: Option<&str>,
    rect: egui::Rect,
) -> AppearanceUi {
    let pos = rect.center();
    let input = |pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let _ = frame(ctx, panel, ready, draft, input(true));
    frame(ctx, panel, ready, draft, input(false))
}
fn wait(ctx: &egui::Context, panel: &mut Panel, condition: impl Fn(&Panel) -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !condition(panel) {
        assert!(Instant::now() < until, "owned appearance UI event timeout");
        panel.poll(false, false, true, ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn appearance_ui_explicit_copy_start_and_cancel() {
    let ctx = egui::Context::default();
    let mut panel = Panel {
        status: "Previous unrelated reply receipt",
        ..Default::default()
    };
    let draft_text = "Синтетическая ночь";
    let draft = Some(draft_text);
    let initial = frame(&ctx, &mut panel, false, draft, vec![]);
    assert!(panel.session.is_none() && panel.appearance_draft.is_empty());
    let copied = click(&ctx, &mut panel, false, draft, initial.copy.unwrap());
    assert_eq!(panel.appearance_draft, draft_text);
    assert!(panel.session.is_none());
    click(&ctx, &mut panel, false, draft, copied.start.unwrap()); // microphone/busy gate would leave Start disabled
    assert!(panel.session.is_none());
    let ready = frame(&ctx, &mut panel, true, None, vec![]);
    click(&ctx, &mut panel, true, None, ready.start.unwrap());
    assert!(panel.appearance_mode && panel.session.is_some() && panel.appearance_draft.is_empty());
    assert_eq!(panel.appearance_offer.as_deref(), draft);
    wait(&ctx, &mut panel, |p| p.ready.is_some());
    let round = frame(&ctx, &mut panel, true, None, vec![]);
    click(&ctx, &mut panel, true, None, round.cancel.unwrap());
    assert!(
        panel.session.is_none()
            && panel.ready.is_none()
            && panel.ticket.is_none()
            && panel.appearance_offer.is_none()
    );
    assert!(panel.appearance_status.contains("закрыто"));
    assert_eq!(panel.status, "Previous unrelated reply receipt");
    // A second actual start loses eligibility (busy/mic/minimize/close all use
    // this same constrained state in Desktop), and preserves no code/draft.
    let probe = frame(&ctx, &mut panel, true, draft, vec![]);
    click(&ctx, &mut panel, true, draft, probe.copy.unwrap());
    let typed = frame(&ctx, &mut panel, true, None, vec![]);
    click(&ctx, &mut panel, true, None, typed.start.unwrap());
    wait(&ctx, &mut panel, |p| p.ready.is_some());
    panel.poll(false, false, false, &ctx);
    assert!(panel.session.is_none() && panel.ready.is_none() && panel.appearance_offer.is_none());
    panel.close_appearance();
    panel.poll(false, false, false, &ctx);
    assert!(panel.appearance_draft.is_empty());
    assert!(ctx
        .data_mut(
            |d| d.get_persisted::<egui::text_edit::TextEditState>(Panel::appearance_editor_id())
        )
        .is_none());
    println!("AURORA_APPEARANCE_EGUI_INPUT=PASS;copy=start=cancel=explicit;native_window=NOT_RUN");
}

#[test]
#[ignore = "requires explicit owned .NET fixture paths"]
fn appearance_ui_cross_language_owner_allow() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Child, Command, Stdio},
        sync::mpsc,
    };
    struct Owned(Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dotnet = std::env::var("NEXORA_PROPOSAL_QA_DOTNET").expect("explicit test runtime path");
    let dll = std::env::var("NEXORA_PROPOSAL_QA_DLL").expect("explicit test-only fixture path");
    let ctx = egui::Context::default();
    let mut panel = Panel {
        status: "Previous unrelated reply receipt",
        ..Default::default()
    };
    let draft = Some("Синтетическая ночь");
    let probe = frame(&ctx, &mut panel, true, draft, vec![]);
    click(&ctx, &mut panel, true, draft, probe.copy.unwrap());
    let typed = frame(&ctx, &mut panel, true, None, vec![]);
    click(&ctx, &mut panel, true, None, typed.start.unwrap());
    wait(&ctx, &mut panel, |p| p.ready.is_some());
    let mut child = Owned(
        Command::new(dotnet)
            .arg(dll)
            .arg("--owned-appearance-interop")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (port, code) = panel.ready.as_ref().unwrap();
    let mut input = child.0.stdin.take().unwrap();
    writeln!(input, "{}\n{}", code.text(), port).unwrap();
    drop(input);
    let out = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    wait(&ctx, &mut panel, |p| p.ticket.is_some());
    assert!(
        rx.recv_timeout(Duration::from_secs(3)).unwrap()
            == format!("TICKET={}", panel.ticket.unwrap().label())
    );
    assert!(panel.ready.is_none() && panel.appearance_offer.as_deref() == draft);
    let pending = frame(&ctx, &mut panel, true, None, vec![]);
    click(&ctx, &mut panel, true, None, pending.allow.unwrap());
    assert!(panel.appearance_status.contains("Разрешено ровно одно"));
    assert_eq!(panel.status, "Previous unrelated reply receipt");
    wait(&ctx, &mut panel, |p| p.session.is_none());
    assert!(
        panel
            .appearance_status
            .contains("подтвердила локальный приём")
            && panel.appearance_offer.is_none()
            && panel.ticket.is_none()
    );
    assert!(
        rx.recv_timeout(Duration::from_secs(3)).unwrap()
            == "CROSS_APPEARANCE_CLIENT=EXACT_TYPED_NAME"
    );
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(s) = child.0.try_wait().unwrap() {
            assert!(s.success());
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("AURORA_APPEARANCE_EGUI_CROSS_LANGUAGE=PASS;actual_panel_input_and_owner_allow;actual_rust_session;actual_csharp_client;native_window=NOT_RUN");
}
