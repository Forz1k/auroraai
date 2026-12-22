//! Real loopback + distinct owned client process. Anonymous parent/child pipes are test-only;
//! the shipping host and client never accept redirected operator input.
use aurora_core::sdk::loopback::{
    Control, End, Host, Notice, Op, PairCode, PendingClient, Reply, Scope, Ticket,
};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

#[test]
#[ignore = "only run as the parent's explicitly selected child fixture"]
fn sdk_owned_client_child() {
    let mut line = Zeroizing::new(String::new());
    let mut stdin = std::io::stdin().lock();
    stdin.read_line(&mut line).unwrap();
    let port = line.trim().parse::<u16>().unwrap();
    line.clear();
    stdin.read_line(&mut line).unwrap();
    let key = PairCode::parse(line.trim()).unwrap();
    drop(line);
    drop(stdin);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let p = PendingClient::pair(port, key, Scope::SnapshotOnce)
                .await
                .unwrap();
            println!("SDK_PAIR:{}", p.reference().label());
            std::io::stdout().flush().unwrap();
            let mut c = p.approved().await.unwrap();
            assert_eq!(c.call(Op::Ping).await.unwrap(), Reply::Pong);
            tokio::time::sleep(Duration::from_millis(180)).await;
            assert_eq!(
                c.call(Op::Status).await.unwrap(),
                Reply::Status {
                    scope: Scope::SnapshotOnce,
                    remaining: 14,
                    snapshot_available: true
                }
            );
            tokio::time::sleep(Duration::from_millis(180)).await;
            let Reply::Snapshot(v) = c.call(Op::Snapshot).await.unwrap() else {
                panic!("missing aggregate receipt")
            };
            #[cfg(windows)]
            {
                let (used, total) = v
                    .physical_used_total_bytes
                    .expect("real hosted physical memory");
                assert!(used <= total && total > 0);
            }
            assert!(v.cpu_basis_points.is_none_or(|v| v <= 10_000));
            tokio::time::sleep(Duration::from_millis(180)).await;
            assert_eq!(
                c.call(Op::Status).await.unwrap(),
                Reply::Status {
                    scope: Scope::SnapshotOnce,
                    remaining: 12,
                    snapshot_available: false
                }
            );
            drop(c);
            println!("SDK_OWNED_ROUNDTRIP");
        });
}

#[tokio::test]
async fn separate_owned_process_confirms_same_reference_and_reads_one_real_aggregate() {
    let host = Host::bind(Scope::SnapshotOnce).await.unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sdk_owned_client_child",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}\n{}",
        host.port().unwrap(),
        host.private_display().as_str()
    )
    .unwrap();
    drop(input);
    let output = child.stdout.take().unwrap();
    let (ptx, prx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut completed = false;
        for l in std::io::BufReader::new(output)
            .lines()
            .map_while(Result::ok)
        {
            if let Some((_, t)) = l.split_once("SDK_PAIR:") {
                ptx.send(Ticket::parse(t.trim()).unwrap()).unwrap();
            }
            if l.contains("SDK_OWNED_ROUNDTRIP") {
                completed = true;
            }
        }
        completed
    });
    let (tx, rx) = mpsc::channel(1);
    let mut approved = false;
    let run = host.run(rx, |n| match n {
        Notice::Pending(local) => {
            // Compare both independently observed windows' reference equivalents in the owned fixture.
            let peer = prx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(peer, local);
            tx.try_send(Control::Allow(local)).unwrap();
            approved = true;
        }
        Notice::Granted => assert!(approved),
    });
    let result = tokio::time::timeout(Duration::from_secs(20), run).await;
    let until = Instant::now() + Duration::from_secs(2);
    let exit = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            break child.wait().unwrap();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert!(exit.success());
    assert!(reader.join().unwrap());
    assert_eq!(result.unwrap().unwrap(), End::Closed);
}
