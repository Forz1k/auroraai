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
    let mut session = Session::start_reply("Синтетический ответ /shutdown", || {}).unwrap();
    let Event::Ready(port, code) = next(&session).await else {
        panic!("expected ready")
    };
    let mut child = Owned(
        Command::new(dotnet)
            .arg(dll)
            .arg("--owned-reply-interop")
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
        rx.recv_timeout(Duration::from_secs(4)).unwrap() == "CROSS_REPLY_CLIENT=EXACT_INERT_TEXT"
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
    println!("AURORA_NEXORA_REPLY_CROSS_LANGUAGE=PASS;session=actual_rust;client=actual_csharp;fixture=synthetic;provider=NOT_RUN");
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
