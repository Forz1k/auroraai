//! Real production egui panel input, no Desktop Runtime or account/voice.
use super::*;
use std::time::{Duration, Instant};
fn frame(
    ctx: &egui::Context,
    panel: &mut Panel,
    ready: bool,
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
                probe = panel.workflow_ui(ui, true, ready);
            });
        },
    );
    probe
}
fn click(ctx: &egui::Context, panel: &mut Panel, ready: bool, rect: egui::Rect) -> AppearanceUi {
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
    let _ = frame(ctx, panel, ready, input(true));
    frame(ctx, panel, ready, input(false))
}
fn wait(ctx: &egui::Context, panel: &mut Panel, condition: impl Fn(&Panel) -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !condition(panel) {
        assert!(Instant::now() < until, "owned workflow panel timeout");
        panel.poll(false, false, true, ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn type_phrase(ctx: &egui::Context, panel: &mut Panel, ready: bool) -> AppearanceUi {
    let first = frame(ctx, panel, ready, vec![]);
    assert!(first.copy.is_none());
    click(ctx, panel, ready, first.editor.unwrap());
    frame(
        ctx,
        panel,
        ready,
        vec![egui::Event::Text("Синтетическое утро".into())],
    )
}
#[test]
fn workflow_ui_typed_start_cancel_and_scope() {
    let ctx = egui::Context::default();
    let mut panel = Panel {
        status: "Unrelated reply",
        appearance_status: "Unrelated appearance",
        ..Default::default()
    };
    let typed = type_phrase(&ctx, &mut panel, false);
    assert_eq!(panel.workflow_draft, "Синтетическое утро");
    assert!(panel.session.is_none());
    click(&ctx, &mut panel, false, typed.start.unwrap());
    assert!(panel.session.is_none());
    let enabled = frame(&ctx, &mut panel, true, vec![]);
    click(&ctx, &mut panel, true, enabled.start.unwrap());
    assert!(
        panel.workflow_mode
            && panel.session.is_some()
            && panel.workflow_draft.is_empty()
            && !panel.appearance_mode
    );
    wait(&ctx, &mut panel, |p| p.ready.is_some());
    let opened = frame(&ctx, &mut panel, true, vec![]);
    click(&ctx, &mut panel, true, opened.cancel.unwrap());
    assert!(
        panel.session.is_none()
            && panel.ready.is_none()
            && panel.ticket.is_none()
            && panel.workflow_offer.is_none()
    );
    assert!(panel.workflow_status.contains("закрыто"));
    assert_eq!(panel.status, "Unrelated reply");
    assert_eq!(panel.appearance_status, "Unrelated appearance");
    let typed = type_phrase(&ctx, &mut panel, true);
    click(&ctx, &mut panel, true, typed.start.unwrap());
    wait(&ctx, &mut panel, |p| p.ready.is_some());
    panel.poll(false, false, false, &ctx);
    panel.close_workflow();
    panel.poll(false, false, false, &ctx);
    assert!(
        panel.session.is_none()
            && panel.ready.is_none()
            && panel.workflow_offer.is_none()
            && panel.workflow_draft.is_empty()
    );
    assert!(
        ctx.data_mut(
            |d| d.get_persisted::<egui::text_edit::TextEditState>(Panel::workflow_editor_id())
        )
        .is_none()
    );
    println!(
        "AURORA_WORKFLOW_EGUI_INPUT=PASS;typed_start_cancel_scope_clear;native_window=NOT_RUN"
    );
}
#[test]
#[ignore = "requires explicit owned .NET fixture paths"]
fn workflow_ui_cross_language_owner_allow() {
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
        status: "Unrelated reply",
        appearance_status: "Unrelated appearance",
        ..Default::default()
    };
    let typed = type_phrase(&ctx, &mut panel, true);
    click(&ctx, &mut panel, true, typed.start.unwrap());
    wait(&ctx, &mut panel, |p| p.ready.is_some());
    let mut child = Owned(
        Command::new(dotnet)
            .arg(dll)
            .arg("--owned-workflow-interop")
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
    assert!(panel.ready.is_none() && panel.workflow_offer.as_deref() == Some("Синтетическое утро"));
    let pending = frame(&ctx, &mut panel, true, vec![]);
    click(&ctx, &mut panel, true, pending.allow.unwrap());
    assert!(panel.workflow_status.contains("Разрешена ровно одна"));
    wait(&ctx, &mut panel, |p| p.session.is_none());
    assert!(
        panel
            .workflow_status
            .contains("подтвердила приём одной локальной фразы")
            && panel.workflow_offer.is_none()
            && panel.ticket.is_none()
    );
    assert_eq!(panel.status, "Unrelated reply");
    assert_eq!(panel.appearance_status, "Unrelated appearance");
    assert!(
        rx.recv_timeout(Duration::from_secs(3)).unwrap()
            == "CROSS_WORKFLOW_CLIENT=EXACT_TYPED_PHRASE"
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
    println!("AURORA_WORKFLOW_EGUI_CROSS_LANGUAGE=PASS;typed_actual_panel_owner_allow;actual_rust_session;actual_csharp_client;native_window=NOT_RUN");
}
