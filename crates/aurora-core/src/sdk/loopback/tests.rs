use super::{wire::*, *};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
    time::timeout,
};

#[test]
fn mutual_proofs_bind_directions_both_nonces_endpoints_scope_and_version() {
    let key = PairCode::parse("00112233445566778899aabbccddeeff").unwrap();
    let client = [19; 16];
    let host = [38; 16];
    let p = (51001, 51002);
    let valid = transcript(PROOF, p, Scope::Basic, &client, &host);
    let tag = tag(&key, &valid);
    assert_eq!(
        hex(tag.as_ref()).as_str(),
        "296d03daa90989d9b131cc478b7b9efcaab65c70871faa7f1adde183ab7c1b44"
    );
    assert!(verify(&key, &valid, tag.as_ref()).is_ok());
    for x in [
        transcript(CHALLENGE, p, Scope::Basic, &client, &host),
        transcript(PROOF, (51001, 51003), Scope::Basic, &client, &host),
        transcript(PROOF, p, Scope::SnapshotOnce, &client, &host),
        transcript(PROOF, p, Scope::Basic, &host, &client),
    ] {
        assert!(verify(&key, &x, tag.as_ref()).is_err());
    }
    assert!(PairCode::parse("123456").is_err());
}
#[tokio::test]
async fn oversized_truncated_unknown_version_and_nonprotocol_frames_fail_closed() {
    for bytes in [
        vec![0, 81],
        vec![0],
        vec![0, 2, 2, HELLO],
        vec![0, 2, VERSION, CALL],
        vec![0, 18, VERSION, HELLO, 1],
        vec![0, 1, 1],
    ] {
        let h = Host::bind(Scope::Basic).await.unwrap();
        let port = h.port().unwrap();
        let (_tx, rx) = mpsc::channel(1);
        let host = h.run(rx, |_| {
            panic!("untrusted connection reached owner confirmation")
        });
        let peer = async {
            let mut s = TcpStream::connect((LOCAL, port)).await.unwrap();
            s.write_all(&bytes).await.unwrap();
            s.shutdown().await.unwrap();
        };
        let (end, ()) = tokio::join!(host, peer);
        assert!(end.is_err());
    }
}
#[tokio::test]
async fn authenticated_socket_never_receives_grant_without_right_owner_reference() {
    let h = Host::bind(Scope::Basic).await.unwrap();
    let port = h.port().unwrap();
    let k = PairCode::parse(&h.private_display()).unwrap();
    let (tx, rx) = mpsc::channel(1);
    let host = h.run(rx, |n| {
        if let Notice::Pending(t) = n {
            let mut other = t;
            other.0[0] ^= 1;
            tx.try_send(Control::Allow(other)).unwrap();
        } else {
            panic!("false consent");
        }
    });
    let peer = async {
        let pending = PendingClient::pair(port, k, Scope::Basic).await.unwrap();
        assert!(pending.approved().await.is_err());
    };
    let (end, ()) = tokio::join!(host, peer);
    assert!(end.is_err());
    assert!(TcpStream::connect((LOCAL, port)).await.is_err());
}
#[tokio::test]
async fn admitted_connection_revoked_without_any_further_request_or_reconnect() {
    let h = Host::bind(Scope::Basic).await.unwrap();
    let port = h.port().unwrap();
    let k = PairCode::parse(&h.private_display()).unwrap();
    let (tx, rx) = mpsc::channel(1);
    let host = h.run(rx, |n| {
        if let Notice::Pending(t) = n {
            tx.try_send(Control::Allow(t)).unwrap();
        }
    });
    let peer = async {
        let mut c = PendingClient::pair(port, k, Scope::Basic)
            .await
            .unwrap()
            .approved()
            .await
            .unwrap();
        assert!(TcpStream::connect((LOCAL, port)).await.is_err());
        assert_eq!(c.call(Op::Ping).await.unwrap(), Reply::Pong);
        tx.send(Control::Revoke).await.unwrap();
        assert!(c.call(Op::Ping).await.is_err());
        assert!(c.call(Op::Status).await.is_err());
    };
    let (end, ()) = tokio::join!(host, peer);
    assert_eq!(end.unwrap(), End::Revoked);
    assert!(TcpStream::connect((LOCAL, port)).await.is_err());
}
#[tokio::test]
async fn stopped_unpaired_listener_closes_and_wrong_secret_never_grants() {
    let h = Host::bind(Scope::Basic).await.unwrap();
    let port = h.port().unwrap();
    let (tx, rx) = mpsc::channel(1);
    tx.send(Control::Stop).await.unwrap();
    assert_eq!(h.run(rx, |_| panic!()).await.unwrap(), End::Stopped);
    assert!(TcpStream::connect((LOCAL, port)).await.is_err());
    let h = Host::bind(Scope::Basic).await.unwrap();
    let port = h.port().unwrap();
    let (_tx, rx) = mpsc::channel(1);
    let host = h.run(rx, |_| panic!("invalid proof"));
    let peer = PendingClient::pair(port, PairCode(Zeroizing::new([0; 16])), Scope::Basic);
    let (host, peer) = tokio::join!(host, peer);
    assert!(host.is_err());
    assert!(peer.is_err());
}
#[test]
fn unavailable_aggregate_is_not_zero_and_invalid_snapshots_are_not_accepted() {
    for v in [
        Aggregate {
            cpu_basis_points: Some(0),
            physical_used_total_bytes: Some((0, 100)),
        },
        Aggregate {
            cpu_basis_points: None,
            physical_used_total_bytes: None,
        },
    ] {
        assert_eq!(Aggregate::decode(&v.encode()).unwrap(), v);
    }
    for invalid in [
        Aggregate {
            cpu_basis_points: Some(10_001),
            physical_used_total_bytes: None,
        },
        Aggregate {
            cpu_basis_points: None,
            physical_used_total_bytes: Some((9, 8)),
        },
    ] {
        assert!(Aggregate::decode(&invalid.encode()).is_err());
    }
}
#[tokio::test]
async fn no_response_to_unauthorized_application_frame() {
    let h = Host::bind(Scope::Basic).await.unwrap();
    let port = h.port().unwrap();
    let (_tx, rx) = mpsc::channel(1);
    let server = h.run(rx, |_| panic!());
    let peer = async {
        let mut s = TcpStream::connect((LOCAL, port)).await.unwrap();
        write(&mut s, CALL, &[0; 18]).await.unwrap();
        let mut b = [0; 1];
        if let Ok(n) = s.read(&mut b).await {
            assert_eq!(n, 0);
        }
    };
    let (end, ()) = timeout(IO * 2, async { tokio::join!(server, peer) })
        .await
        .unwrap();
    assert!(end.is_err());
}
