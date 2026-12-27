use super::*;
use tokio::time::{sleep, timeout};

async fn peer(port: u16, code: PairCode) -> io::Result<(TcpStream, Keys)> {
    peer_cap(port, code, CAPABILITY).await
}
async fn peer_cap(port: u16, code: PairCode, capability: u8) -> io::Result<(TcpStream, Keys)> {
    let mut socket = TcpStream::connect((wire::LOCAL, port)).await?;
    let p = wire::ports(&socket, false)?;
    let client = wire::random()?;
    let mut hello = vec![capability];
    hello.extend_from_slice(&client);
    write(&mut socket, HELLO, &hello).await?;
    let challenge = read(&mut socket, CHALLENGE, 48, 48).await?;
    let host = challenge[..16].try_into().map_err(|_| bad())?;
    wire::verify(
        &code,
        &transcript(capability, CHALLENGE, p, &client, &host),
        &challenge[16..],
    )?;
    let proof = wire::tag(&code, &transcript(capability, PROOF, p, &client, &host));
    write(&mut socket, PROOF, proof.as_ref()).await?;
    Ok((socket, Keys::new(&code, capability, p, client, host)?))
}
async fn grant(socket: &mut TcpStream, keys: &Keys) -> io::Result<()> {
    let mut frame = read(socket, GRANT, TAG_BYTES + 1, TAG_BYTES + 1).await?;
    if open(&keys.grant, &keys.transcript(GRANT), &mut frame)? != [1] {
        return Err(bad());
    }
    Ok(())
}
async fn deliver(socket: &mut TcpStream, keys: &Keys, text: &str) -> io::Result<()> {
    seal_write(
        socket,
        OFFER,
        &keys.offer,
        &keys.transcript(OFFER),
        text.as_bytes(),
    )
    .await?;
    let mut frame = read(socket, RECEIPT, TAG_BYTES + 1, TAG_BYTES + 1).await?;
    if open(&keys.receipt, &keys.transcript(RECEIPT), &mut frame)? != [1] {
        return Err(bad());
    }
    Ok(())
}
#[tokio::test]
async fn proposal_v2_owner_ticket_before_one_encrypted_text_and_listener_consumed() {
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let key = PairCode::parse(host.private_display().as_str()).unwrap();
    let (allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let service = tokio::spawn(host.receive(rx, CancellationToken::new(), |t| {
        let _ = notice.send(t);
    }));
    let (mut socket, keys) = peer(port, key).await.unwrap();
    let ticket = pending.await.unwrap();
    assert_eq!(ticket, keys.ticket);
    let mut byte = [0; 1];
    assert!(timeout(Duration::from_millis(30), socket.peek(&mut byte))
        .await
        .is_err());
    assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
    allow.send(ticket).unwrap();
    grant(&mut socket, &keys).await.unwrap();
    deliver(&mut socket, &keys, "/chatgpt login\nПривет")
        .await
        .unwrap();
    assert_eq!(
        service.await.unwrap().unwrap().text(),
        Some("/chatgpt login\nПривет")
    );
    assert_eq!(socket.read(&mut byte).await.unwrap(), 0);
}
#[tokio::test]
async fn proposal_v2_wrong_secret_and_version_do_not_reach_owner() {
    for wrong_code in [true, false] {
        let host = Host::bind().await.unwrap();
        let port = host.port().unwrap();
        let (_allow, rx) = oneshot::channel();
        let service = tokio::spawn(host.receive(rx, CancellationToken::new(), |_| {
            panic!("no pending notice")
        }));
        if wrong_code {
            let code = PairCode::parse("00000000000000000000000000000000").unwrap();
            assert!(peer(port, code).await.is_err());
        } else {
            let mut socket = TcpStream::connect((wire::LOCAL, port)).await.unwrap();
            // Old v1 header with same length/opcode, must not be interpreted by v2.
            socket.write_all(&[0, 19, 1, 1]).await.unwrap();
            drop(socket);
        }
        assert!(service.await.unwrap().is_err());
        assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
    }
}
#[tokio::test]
async fn proposal_v2_reject_wrong_ticket_early_data_tamper_and_invalid_text() {
    for case in 0..4 {
        let host = Host::bind().await.unwrap();
        let port = host.port().unwrap();
        let key = PairCode::parse(host.private_display().as_str()).unwrap();
        let (allow, rx) = oneshot::channel();
        let (notice, pending) = oneshot::channel();
        let service = tokio::spawn(host.receive(rx, CancellationToken::new(), |t| {
            let _ = notice.send(t);
        }));
        let (mut socket, keys) = peer(port, key).await.unwrap();
        let ticket = pending.await.unwrap();
        match case {
            0 => {
                let mut wrong = ticket;
                wrong.0[0] ^= 1;
                allow.send(wrong).unwrap();
                assert!(grant(&mut socket, &keys).await.is_err());
            }
            1 => {
                socket.write_all(&[0, 2, 2, OFFER]).await.unwrap();
                assert!(grant(&mut socket, &keys).await.is_err());
                drop(allow);
            }
            2 => {
                allow.send(ticket).unwrap();
                grant(&mut socket, &keys).await.unwrap();
                let mut body = vec![0u8; TAG_BYTES + 5];
                body[0] = 1;
                write(&mut socket, OFFER, &body).await.unwrap();
            }
            _ => {
                allow.send(ticket).unwrap();
                grant(&mut socket, &keys).await.unwrap();
                seal_write(
                    &mut socket,
                    OFFER,
                    &keys.offer,
                    &keys.transcript(OFFER),
                    b"x\x01",
                )
                .await
                .unwrap();
            }
        }
        assert!(service.await.unwrap().is_err());
    }
}
#[tokio::test]
async fn proposal_v2_revoked_and_expired_listener_and_pending_close() {
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let (_, rx) = oneshot::channel();
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        host.receive(rx, cancel, |_| panic!())
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::Interrupted
    );
    assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
    let mut host = Host::bind().await.unwrap();
    host.until = Instant::now() - Duration::from_secs(1);
    let (_allow, rx) = oneshot::channel();
    assert!(host
        .receive(rx, CancellationToken::new(), |_| panic!())
        .await
        .is_err());
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let key = PairCode::parse(host.private_display().as_str()).unwrap();
    let (_allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let cancel = CancellationToken::new();
    let service = tokio::spawn(host.receive(rx, cancel.clone(), |t| {
        let _ = notice.send(t);
    }));
    let (mut socket, keys) = peer(port, key).await.unwrap();
    pending.await.unwrap();
    cancel.cancel();
    assert!(grant(&mut socket, &keys).await.is_err());
    assert_eq!(
        service.await.unwrap().err().unwrap().kind(),
        io::ErrorKind::Interrupted
    );
}
async fn next(session: &Session) -> Event {
    timeout(Duration::from_secs(3), async {
        loop {
            if let Some(e) = session.poll() {
                return e;
            }
            sleep(Duration::from_millis(5)).await
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn proposal_v2_actual_ui_session_forwards_text_only_and_owner_can_review_separately() {
    let mut session = Session::start(|| {}).unwrap();
    let Event::Ready(port, code) = next(&session).await else {
        panic!("no ready")
    };
    let (mut socket, keys) = peer(port, PairCode::parse(code.text()).unwrap())
        .await
        .unwrap();
    let Event::Pending(ticket) = next(&session).await else {
        panic!("no ticket")
    };
    assert_eq!(ticket, keys.ticket);
    assert!(session.allow(ticket));
    assert!(!session.allow(ticket));
    grant(&mut socket, &keys).await.unwrap();
    deliver(&mut socket, &keys, "Привет, синтетика")
        .await
        .unwrap();
    let Event::Received(received) = next(&session).await else {
        panic!("no text")
    };
    assert_eq!(received.text(), Some("Привет, синтетика"));
    let offer = conversation_v2::Offer::negotiate(
        2,
        1,
        received.text().unwrap().into(),
        "fixture-account".into(),
        "fixture-model".into(),
    )
    .unwrap();
    assert!(matches!(
        offer.confirm("fixture-account", "fixture-model", false),
        Err(conversation_v2::Failure::Denied)
    ));
}
#[tokio::test]
async fn proposal_v2_frame_size_bound_and_same_ciphertext_different_role_rejected() {
    let key = PairCode::parse("11111111111111111111111111111111").unwrap();
    let keys = Keys::new(&key, CAPABILITY, (9000, 9001), [1; 16], [2; 16]).unwrap();
    let mut ciphertext = vec![1];
    keys.grant
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&keys.transcript(GRANT)),
            &mut ciphertext,
        )
        .unwrap();
    assert!(open(&keys.offer, &keys.transcript(OFFER), &mut ciphertext).is_err());
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let (_a, rx) = oneshot::channel();
    let service = tokio::spawn(host.receive(rx, CancellationToken::new(), |_| panic!()));
    let mut socket = TcpStream::connect((wire::LOCAL, port)).await.unwrap();
    socket.write_all(&[255, 255, 2, HELLO]).await.unwrap();
    assert!(service.await.unwrap().is_err());
}
#[test]
fn proposal_v2_replay_cannot_cross_role_nonce_or_port_transcript() {
    let secret = PairCode::parse("22222222222222222222222222222222").unwrap();
    let original = Keys::new(&secret, CAPABILITY, (9000, 9001), [1; 16], [2; 16]).unwrap();
    let mut sealed = b"fixture".to_vec();
    original
        .offer
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&original.transcript(OFFER)),
            &mut sealed,
        )
        .unwrap();
    for (ports, c, h) in [
        ((9002, 9001), [1; 16], [2; 16]),
        ((9000, 9002), [1; 16], [2; 16]),
        ((9000, 9001), [3; 16], [2; 16]),
        ((9000, 9001), [1; 16], [3; 16]),
    ] {
        let different = Keys::new(&secret, CAPABILITY, ports, c, h).unwrap();
        let mut replay = sealed.clone();
        assert!(open(&different.offer, &different.transcript(OFFER), &mut replay).is_err());
    }
    let mut valid = sealed.clone();
    assert_eq!(
        open(&original.offer, &original.transcript(OFFER), &mut valid).unwrap(),
        b"fixture"
    );
}
#[tokio::test]
async fn proposal_v2_drop_ui_session_revokes_pending_peer_without_owner_grant() {
    let session = Session::start(|| {}).unwrap();
    let Event::Ready(port, code) = next(&session).await else {
        panic!()
    };
    let (mut socket, keys) = peer(port, PairCode::parse(code.text()).unwrap())
        .await
        .unwrap();
    assert!(matches!(next(&session).await, Event::Pending(_)));
    drop(session);
    assert!(timeout(Duration::from_secs(2), grant(&mut socket, &keys))
        .await
        .unwrap()
        .is_err());
    assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
}

#[test]
fn proposal_v2_received_expiry_denies_delayed_owner_text_access() {
    let expired = Received {
        text: Zeroizing::new("fixture".into()),
        deadline: std::time::Instant::now() - Duration::from_secs(1),
    };
    assert!(expired.valid_for().is_zero());
    assert!(expired.text().is_none());
}

#[tokio::test]
async fn reply_requires_its_own_capability_ticket_and_one_receipt() {
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let code = PairCode::parse(host.private_display().as_str()).unwrap();
    let (allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let task = tokio::spawn(host.send(
        Zeroizing::new("Синтетический текст /shutdown".into()),
        rx,
        CancellationToken::new(),
        |t| {
            let _ = notice.send(t);
        },
    ));
    let (mut client, keys) = peer_cap(port, code, REPLY_CAPABILITY).await.unwrap();
    let ticket = pending.await.unwrap();
    assert_eq!(ticket, keys.ticket);
    let mut byte = [0];
    assert!(timeout(Duration::from_millis(30), client.peek(&mut byte))
        .await
        .is_err());
    allow.send(ticket).unwrap();
    grant(&mut client, &keys).await.unwrap();
    let mut envelope = read(
        &mut client,
        OFFER,
        TAG_BYTES + 1,
        TAG_BYTES + MAX_INPUT_BYTES,
    )
    .await
    .unwrap();
    assert_eq!(
        open(&keys.offer, &keys.transcript(OFFER), &mut envelope).unwrap(),
        "Синтетический текст /shutdown".as_bytes()
    );
    seal_write(
        &mut client,
        RECEIPT,
        &keys.receipt,
        &keys.transcript(RECEIPT),
        &[1],
    )
    .await
    .unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(client.read(&mut byte).await.unwrap(), 0);
    assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
}
#[tokio::test]
async fn reply_wrong_direction_cannot_authenticate() {
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let code = PairCode::parse(host.private_display().as_str()).unwrap();
    let (_allow, rx) = oneshot::channel();
    let task = tokio::spawn(host.send(
        Zeroizing::new("fixture".into()),
        rx,
        CancellationToken::new(),
        |_| panic!("no owner ticket expected"),
    ));
    assert!(peer(port, code).await.is_err());
    assert!(task.await.unwrap().is_err());
}

#[tokio::test]
async fn reply_v2_session_owner_decision_and_revocation() {
    for approve in [false, true] {
        let mut session = Session::start_reply("Синтетический ответ /shutdown", || {}).unwrap();
        let Event::Ready(port, code) = next(&session).await else {
            panic!("expected ready")
        };
        let (mut client, keys) = peer_cap(
            port,
            PairCode::parse(code.text()).unwrap(),
            REPLY_CAPABILITY,
        )
        .await
        .unwrap();
        let Event::Pending(ticket) = next(&session).await else {
            panic!("expected pending")
        };
        assert_eq!(ticket, keys.ticket);
        let mut b = [0];
        assert!(timeout(Duration::from_millis(30), client.peek(&mut b))
            .await
            .is_err());
        if !approve {
            drop(session);
            assert_eq!(
                timeout(Duration::from_secs(2), client.read(&mut b))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            continue;
        }
        assert!(session.allow(ticket));
        assert!(!session.allow(ticket));
        grant(&mut client, &keys).await.unwrap();
        let mut envelope = read(
            &mut client,
            OFFER,
            TAG_BYTES + 1,
            TAG_BYTES + MAX_INPUT_BYTES,
        )
        .await
        .unwrap();
        assert_eq!(
            open(&keys.offer, &keys.transcript(OFFER), &mut envelope).unwrap(),
            "Синтетический ответ /shutdown".as_bytes()
        );
        seal_write(
            &mut client,
            RECEIPT,
            &keys.receipt,
            &keys.transcript(RECEIPT),
            &[1],
        )
        .await
        .unwrap();
        assert!(matches!(next(&session).await, Event::Sent));
    }
    assert!(Session::start_reply("", || {}).is_err());
    assert!(Session::start_reply(&"x".repeat(2049), || {}).is_err());
}

#[tokio::test]
#[ignore = "explicit owned cross-language C# fixture only"]
async fn reply_cross_language_owned_client() {
    cross_language_owned_client(REPLY_CAPABILITY).await;
}
async fn cross_language_owned_client(capability: u8) {
    let appearance = capability == APPEARANCE_CAPABILITY;
    let workflow = capability == WORKFLOW_CAPABILITY;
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
    let mut session = if workflow {
        Session::start_workflow("Синтетическое утро", || {}).unwrap()
    } else if appearance {
        Session::start_appearance("Синтетическая ночь", || {}).unwrap()
    } else {
        Session::start_reply("Синтетический ответ /shutdown", || {}).unwrap()
    };
    let Event::Ready(port, code) = next(&session).await else {
        panic!("expected ready")
    };
    let mut child = Owned(
        Command::new(dotnet)
            .arg(dll)
            .arg(if workflow {
                "--owned-workflow-interop"
            } else if appearance {
                "--owned-appearance-interop"
            } else {
                "--owned-reply-interop"
            })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // Test-owned secret over private pipes only. Never log the input or child buffers.
    let mut input = child.0.stdin.take().unwrap();
    writeln!(input, "{}\n{}", code.text(), port).unwrap();
    drop(input);
    drop(code);
    let output = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let Event::Pending(ticket) = next(&session).await else {
        panic!("expected pending")
    };
    let compared = rx.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(compared == format!("TICKET={}", ticket.label()));
    assert!(session.allow(ticket));
    assert!(matches!(next(&session).await, Event::Sent));
    assert!(
        rx.recv_timeout(Duration::from_secs(4)).unwrap()
            == if workflow {
                "CROSS_WORKFLOW_CLIENT=EXACT_TYPED_PHRASE"
            } else if appearance {
                "CROSS_APPEARANCE_CLIENT=EXACT_TYPED_NAME"
            } else {
                "CROSS_REPLY_CLIENT=EXACT_INERT_TEXT"
            }
    );
    let stop = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < stop);
        sleep(Duration::from_millis(20)).await;
    }
    if workflow {
        println!("AURORA_NEXORA_WORKFLOW_CROSS_LANGUAGE=PASS;session=actual_rust;client=actual_csharp;fixture=synthetic;provider=NOT_RUN");
    } else if appearance {
        println!("AURORA_NEXORA_APPEARANCE_CROSS_LANGUAGE=PASS;session=actual_rust;client=actual_csharp;fixture=synthetic;provider=NOT_RUN");
    } else {
        println!("AURORA_NEXORA_REPLY_CROSS_LANGUAGE=PASS;session=actual_rust;client=actual_csharp;fixture=synthetic;provider=NOT_RUN");
    }
}

#[tokio::test]
async fn reply_wrong_owner_ticket_does_not_send_and_capability_replay_fails() {
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let code = PairCode::parse(host.private_display().as_str()).unwrap();
    let (allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let task = tokio::spawn(host.send(
        Zeroizing::new("fixture".into()),
        rx,
        CancellationToken::new(),
        |t| {
            let _ = notice.send(t);
        },
    ));
    let (mut client, keys) = peer_cap(port, code, REPLY_CAPABILITY).await.unwrap();
    let mut wrong = pending.await.unwrap();
    wrong.0[0] ^= 1;
    assert_ne!(wrong, keys.ticket);
    allow.send(wrong).unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);

    let secret = PairCode::parse("00000000000000000000000000000000").unwrap();
    let proposal = Keys::new(&secret, CAPABILITY, (9000, 9001), [1; 16], [2; 16]).unwrap();
    let reply = Keys::new(&secret, REPLY_CAPABILITY, (9000, 9001), [1; 16], [2; 16]).unwrap();
    let mut ciphertext = b"fixture".to_vec();
    proposal
        .offer
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&proposal.transcript(OFFER)),
            &mut ciphertext,
        )
        .unwrap();
    // Same ephemeral key, nonce, ports and role cannot cross proposal/reply domains.
    assert!(open(&reply.offer, &reply.transcript(OFFER), &mut ciphertext).is_err());
}

#[tokio::test]
async fn appearance_v2_typed_offer_requires_exact_ticket_and_closes() {
    for approve in [false, true] {
        let mut session = Session::start_appearance("Синтетическая ночь", || {}).unwrap();
        let Event::Ready(port, code) = next(&session).await else {
            panic!("expected ready")
        };
        let (mut client, keys) = peer_cap(
            port,
            PairCode::parse(code.text()).unwrap(),
            APPEARANCE_CAPABILITY,
        )
        .await
        .unwrap();
        let Event::Pending(ticket) = next(&session).await else {
            panic!("pending")
        };
        assert_eq!(ticket, keys.ticket);
        assert!(timeout(Duration::from_millis(30), client.peek(&mut [0]))
            .await
            .is_err());
        assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
        if !approve {
            drop(session);
            assert_eq!(
                timeout(Duration::from_secs(2), client.read(&mut [0]))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            continue;
        }
        assert!(session.allow(ticket));
        assert!(!session.allow(ticket));
        grant(&mut client, &keys).await.unwrap();
        let mut envelope = read(
            &mut client,
            OFFER,
            TAG_BYTES + 2,
            TAG_BYTES + 1 + MAX_APPEARANCE_NAME_BYTES,
        )
        .await
        .unwrap();
        let payload = open(&keys.offer, &keys.transcript(OFFER), &mut envelope).unwrap();
        assert_eq!(payload[0], APPEARANCE_PREVIEW_KIND);
        assert_eq!(&payload[1..], "Синтетическая ночь".as_bytes());
        seal_write(
            &mut client,
            RECEIPT,
            &keys.receipt,
            &keys.transcript(RECEIPT),
            &[1],
        )
        .await
        .unwrap();
        assert!(matches!(next(&session).await, Event::Sent));
        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    }
    for name in [
        "",
        " ",
        "x\ny",
        "x\t",
        "x\u{202e}",
        "x\u{0600}",
        "x\u{110bd}",
        "x\u{e0001}",
        &"x".repeat(129),
        &"я".repeat(97),
    ] {
        assert!(!valid_appearance_name(name));
        assert!(Session::start_appearance(name, || {}).is_err());
    }
    assert!(valid_appearance_name(&"я".repeat(96)));
}

#[tokio::test]
async fn appearance_v2_refuses_reply_and_proposal_and_wrong_owner() {
    for wrong_cap in [CAPABILITY, REPLY_CAPABILITY] {
        let host = Host::bind().await.unwrap();
        let port = host.port().unwrap();
        let code = PairCode::parse(host.private_display().as_str()).unwrap();
        let (_allow, rx) = oneshot::channel();
        let task = tokio::spawn(host.send_appearance(
            Zeroizing::new("Night".into()),
            rx,
            CancellationToken::new(),
            |_| panic!("wrong capability"),
        ));
        assert!(peer_cap(port, code, wrong_cap).await.is_err());
        assert!(task.await.unwrap().is_err());
    }
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let code = PairCode::parse(host.private_display().as_str()).unwrap();
    let (allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let task = tokio::spawn(host.send_appearance(
        Zeroizing::new("Night".into()),
        rx,
        CancellationToken::new(),
        |t| {
            let _ = notice.send(t);
        },
    ));
    let (mut peer, keys) = peer_cap(port, code, APPEARANCE_CAPABILITY).await.unwrap();
    let mut wrong = pending.await.unwrap();
    wrong.0[0] ^= 1;
    assert_ne!(wrong, keys.ticket);
    allow.send(wrong).unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    // Same exact nonces/ports/code cannot turn a reply into a typed proposal.
    let secret = PairCode::parse("00000000000000000000000000000000").unwrap();
    let reply = Keys::new(&secret, REPLY_CAPABILITY, (9000, 9001), [1; 16], [2; 16]).unwrap();
    let appearance = Keys::new(
        &secret,
        APPEARANCE_CAPABILITY,
        (9000, 9001),
        [1; 16],
        [2; 16],
    )
    .unwrap();
    let mut cipher = b"fixture".to_vec();
    reply
        .offer
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&reply.transcript(OFFER)),
            &mut cipher,
        )
        .unwrap();
    assert!(open(
        &appearance.offer,
        &appearance.transcript(OFFER),
        &mut cipher
    )
    .is_err());
}

#[tokio::test]
#[ignore = "explicit owned cross-language C# fixture only"]
async fn appearance_cross_language_owned_client() {
    cross_language_owned_client(APPEARANCE_CAPABILITY).await;
}

#[tokio::test]
async fn appearance_v2_owner_deadline_and_transcript_replay() {
    let mut host = Host::bind().await.unwrap();
    host.until = Instant::now() + Duration::from_secs(1);
    let port = host.port().unwrap();
    let key = PairCode::parse(host.private_display().as_str()).unwrap();
    let (_allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let task = tokio::spawn(host.send_appearance(
        Zeroizing::new("Night".into()),
        rx,
        CancellationToken::new(),
        |t| {
            let _ = notice.send(t);
        },
    ));
    let (mut client, keys) = peer_cap(port, key, APPEARANCE_CAPABILITY).await.unwrap();
    assert_eq!(pending.await.unwrap(), keys.ticket);
    assert!(task.await.unwrap().is_err());
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    let secret = PairCode::parse("00000000000000000000000000000000").unwrap();
    let first = Keys::new(
        &secret,
        APPEARANCE_CAPABILITY,
        (9000, 9001),
        [1; 16],
        [2; 16],
    )
    .unwrap();
    let next = Keys::new(
        &secret,
        APPEARANCE_CAPABILITY,
        (9000, 9001),
        [9; 16],
        [2; 16],
    )
    .unwrap();
    let mut ciphertext = vec![APPEARANCE_PREVIEW_KIND, b'N'];
    first
        .offer
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&first.transcript(OFFER)),
            &mut ciphertext,
        )
        .unwrap();
    assert!(open(&next.offer, &next.transcript(OFFER), &mut ciphertext).is_err());
}

#[tokio::test]
#[ignore = "explicit owned cross-language C# fixture only"]
async fn workflow_cross_language_owned_client() {
    cross_language_owned_client(WORKFLOW_CAPABILITY).await;
}

#[tokio::test]
async fn workflow_v2_exact_type_grant_and_bounds() {
    for approve in [false, true] {
        let mut session = Session::start_workflow("Синтетическое утро", || {}).unwrap();
        let Event::Ready(port, code) = next(&session).await else {
            panic!("expected ready")
        };
        let (mut client, keys) = peer_cap(
            port,
            PairCode::parse(code.text()).unwrap(),
            WORKFLOW_CAPABILITY,
        )
        .await
        .unwrap();
        let Event::Pending(ticket) = next(&session).await else {
            panic!("expected pending")
        };
        assert_eq!(ticket, keys.ticket);
        assert!(timeout(Duration::from_millis(30), client.peek(&mut [0]))
            .await
            .is_err());
        assert!(TcpStream::connect((wire::LOCAL, port)).await.is_err());
        if !approve {
            drop(session);
            assert_eq!(
                timeout(Duration::from_secs(2), client.read(&mut [0]))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            continue;
        }
        assert!(session.allow(ticket));
        assert!(!session.allow(ticket));
        grant(&mut client, &keys).await.unwrap();
        let mut envelope = read(
            &mut client,
            OFFER,
            TAG_BYTES + 2,
            TAG_BYTES + 1 + MAX_WORKFLOW_PHRASE_BYTES,
        )
        .await
        .unwrap();
        let payload = open(&keys.offer, &keys.transcript(OFFER), &mut envelope).unwrap();
        assert_eq!(payload[0], WORKFLOW_REVIEW_KIND);
        assert_eq!(&payload[1..], "Синтетическое утро".as_bytes());
        seal_write(
            &mut client,
            RECEIPT,
            &keys.receipt,
            &keys.transcript(RECEIPT),
            &[1],
        )
        .await
        .unwrap();
        assert!(matches!(next(&session).await, Event::Sent));
        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    }
    for phrase in [
        "",
        " ",
        "x\ny",
        "x\t",
        "x\u{202e}",
        "x\u{0600}",
        "x\u{110bd}",
        "x\u{e0001}",
        &"x".repeat(49),
        &"😀".repeat(25),
    ] {
        assert!(!valid_workflow_phrase(phrase));
        assert!(Session::start_workflow(phrase, || {}).is_err());
    }
    assert!(valid_workflow_phrase(&"ࠀ".repeat(48)));
}

#[tokio::test]
async fn workflow_v2_refuses_old_caps_wrong_ticket_and_replay() {
    for wrong in [CAPABILITY, REPLY_CAPABILITY, APPEARANCE_CAPABILITY] {
        let host = Host::bind().await.unwrap();
        let port = host.port().unwrap();
        let key = PairCode::parse(host.private_display().as_str()).unwrap();
        let (_allow, rx) = oneshot::channel();
        let server = tokio::spawn(host.send_workflow(
            Zeroizing::new("Morning".into()),
            rx,
            CancellationToken::new(),
            |_| panic!("wrong capability"),
        ));
        assert!(peer_cap(port, key, wrong).await.is_err());
        assert!(server.await.unwrap().is_err());
    }
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let key = PairCode::parse(host.private_display().as_str()).unwrap();
    let (allow, rx) = oneshot::channel();
    let (notice, pending) = oneshot::channel();
    let server = tokio::spawn(host.send_workflow(
        Zeroizing::new("Morning".into()),
        rx,
        CancellationToken::new(),
        |t| {
            let _ = notice.send(t);
        },
    ));
    let (mut peer, keys) = peer_cap(port, key, WORKFLOW_CAPABILITY).await.unwrap();
    let mut wrong = pending.await.unwrap();
    wrong.0[0] ^= 1;
    assert_ne!(wrong, keys.ticket);
    allow.send(wrong).unwrap();
    assert!(server.await.unwrap().is_err());
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    // Same exact nonces/ports/code cannot turn a cap3 packet into cap4,
    // or replay a correctly typed cap4 packet under a new transcript.
    let secret = PairCode::parse("00000000000000000000000000000000").unwrap();
    let a = Keys::new(
        &secret,
        APPEARANCE_CAPABILITY,
        (9000, 9001),
        [1; 16],
        [2; 16],
    )
    .unwrap();
    let w = Keys::new(&secret, WORKFLOW_CAPABILITY, (9000, 9001), [1; 16], [2; 16]).unwrap();
    let next = Keys::new(&secret, WORKFLOW_CAPABILITY, (9000, 9001), [9; 16], [2; 16]).unwrap();
    let mut old = vec![APPEARANCE_PREVIEW_KIND, b'N'];
    a.offer
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&a.transcript(OFFER)),
            &mut old,
        )
        .unwrap();
    assert!(open(&w.offer, &w.transcript(OFFER), &mut old).is_err());
    let mut typed = vec![WORKFLOW_REVIEW_KIND, b'N'];
    w.offer
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key([0; 12]),
            aead::Aad::from(&w.transcript(OFFER)),
            &mut typed,
        )
        .unwrap();
    assert!(open(&next.offer, &next.transcript(OFFER), &mut typed).is_err());
    // Old cap3 endpoint also refuses a new cap4 client, no fallback.
    let host = Host::bind().await.unwrap();
    let port = host.port().unwrap();
    let key = PairCode::parse(host.private_display().as_str()).unwrap();
    let (_allow, rx) = oneshot::channel();
    let server = tokio::spawn(host.send_appearance(
        Zeroizing::new("Night".into()),
        rx,
        CancellationToken::new(),
        |_| panic!("wrong capability"),
    ));
    assert!(peer_cap(port, key, WORKFLOW_CAPABILITY).await.is_err());
    assert!(server.await.unwrap().is_err());
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "explicit hosted owned real WPF executable fixture only"]
async fn appearance_cross_language_owned_studio() {
    cross_language_owned_studio(false).await;
}
#[cfg(windows)]
#[tokio::test]
#[ignore = "explicit hosted owned real WPF executable fixture only"]
async fn workflow_cross_language_owned_studio() {
    cross_language_owned_studio(true).await;
}
#[cfg(windows)]
async fn cross_language_owned_studio(workflow: bool) {
    use std::{
        fs,
        io::{self, BufRead, BufReader, Write},
        os::windows::fs::MetadataExt,
        path::Path,
        process::{Child, Command, Stdio},
        sync::mpsc,
    };
    fn plain_ancestors(path: &Path) -> bool {
        path.ancestors().all(|p| {
            fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        })
    }
    fn plain_file(path: &Path, max_bytes: u64) -> bool {
        fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0 && m.len() <= max_bytes)
    }
    fn remove_owned(root: &Path) -> io::Result<()> {
        if !root.exists() {
            return Ok(());
        }
        if !plain_ancestors(root)
            || fs::canonicalize(root.parent().unwrap())? != fs::canonicalize(std::env::temp_dir())?
        {
            return Err(io::Error::other("redirected fixture ancestor"));
        }
        let mut directories = vec![root.to_owned()];
        let mut count = 0;
        while let Some(dir) = directories.pop() {
            for entry in fs::read_dir(dir)? {
                count += 1;
                let entry = entry?;
                let meta = fs::symlink_metadata(entry.path())?;
                if count > 100_000 || meta.file_attributes() & 0x400 != 0 {
                    return Err(io::Error::other("redirected or oversized fixture"));
                }
                if meta.is_dir() {
                    directories.push(entry.path());
                }
            }
        }
        fs::remove_dir_all(root)
    }
    struct Owned(Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                // Only this held child, never a process-name/PID sweep.
                let _ = self.0.wait();
            }
        }
    }
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted")
    );
    let exe = std::env::var(if workflow {
        "NEXORA_WORKFLOW_QA_STUDIO"
    } else {
        "NEXORA_APPEARANCE_QA_STUDIO"
    })
    .expect("explicit exact built Studio path");
    let root = std::env::temp_dir().join(format!(
        "NEXORA-aurora-{}-{}",
        if workflow { "workflow" } else { "appearance" },
        uuid::Uuid::new_v4().simple()
    ));
    assert!(plain_ancestors(root.parent().unwrap()) && !root.exists());
    let mut session = if workflow {
        Session::start_workflow("Синтетическое утро", || {}).unwrap()
    } else {
        Session::start_appearance("Синтетическая ночь", || {}).unwrap()
    };
    let Event::Ready(port, code) = next(&session).await else {
        panic!("expected ready")
    };
    let mut child = Owned(
        Command::new(exe)
            .arg(if workflow {
                "--qa-aurora-workflow-cross-hosted"
            } else {
                "--qa-aurora-appearance-cross-hosted"
            })
            .arg("--data-dir")
            .arg(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut input = child.0.stdin.take().unwrap();
    writeln!(input, "{}\n{}", code.text(), port).unwrap();
    drop(input);
    drop(code);
    let output = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let until = Instant::now() + Duration::from_secs(30);
    let ticket = loop {
        if let Some(e) = session.poll() {
            if let Event::Pending(ticket) = e {
                break ticket;
            }
            panic!("owned WPF failed to reach comparison");
        }
        assert!(Instant::now() < until);
        sleep(Duration::from_millis(20)).await;
    };
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap() == format!("TICKET={}", ticket.label())
    );
    assert!(session.allow(ticket));
    assert!(matches!(next(&session).await, Event::Sent));
    assert!(
        rx.recv_timeout(Duration::from_secs(12)).unwrap()
            == if workflow {
                "CROSS_WORKFLOW_STUDIO=EXACT_TYPED_REVIEW_NO_RUN"
            } else {
                "CROSS_APPEARANCE_STUDIO=EXACT_TYPED_PREVIEW_NO_APPLY"
            }
    );
    let until = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(exit) = child.0.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(Instant::now() < until);
        sleep(Duration::from_millis(20)).await;
    }
    assert!(plain_ancestors(&root));
    assert!(plain_file(&root.join("nexora.log"), 1024 * 1024));
    let log = fs::read_to_string(root.join("nexora.log")).unwrap();
    assert!(log.lines().any(|line| line.ends_with(if workflow {
        " aurora_workflow_cross_studio_verified"
    } else {
        " aurora_appearance_cross_studio_verified"
    })));
    assert!(plain_file(
        &root.join(if workflow {
            "aurora-workflow-cross-studio.png"
        } else {
            "aurora-appearance-cross-studio.png"
        }),
        32 * 1024 * 1024
    ));
    // Only following verified normal process exit and bounded plain synthetic
    // scratch. Failure intentionally leaves stopped-fixture evidence on the
    // disposable hosted VM rather than recursively delete an uncertain path.
    remove_owned(&root).unwrap();
    assert!(!root.exists());
    if workflow {
        println!("AURORA_WORKFLOW_CROSS_STUDIO_CLEANUP=VERIFIED;exact_child;bounded_plain_scratch");
        println!("AURORA_NEXORA_WORKFLOW_CROSS_STUDIO=PASS;actual_rust_session;actual_wpf_controls;visible_full_review;explicit_decline;synthetic_only");
    } else {
        println!(
            "AURORA_APPEARANCE_CROSS_STUDIO_CLEANUP=VERIFIED;exact_child;bounded_plain_scratch"
        );
        println!("AURORA_NEXORA_APPEARANCE_CROSS_STUDIO=PASS;actual_rust_session;actual_wpf_controls;visible_preview;no_apply;synthetic_only");
    }
}
