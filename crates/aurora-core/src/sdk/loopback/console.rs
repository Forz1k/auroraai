//! Dedicated local foreground consoles only. No shell, model, profile or file access.
use super::*;
use std::io::{BufRead, IsTerminal, Read, Write};
use tokio::sync::mpsc;

fn scope(args: impl IntoIterator<Item = String>) -> io::Result<Scope> {
    let mut a = args.into_iter();
    match (a.next().as_deref(), a.next()) {
        (None, None) => Ok(Scope::Basic),
        (Some("--snapshot"), None) => Ok(Scope::SnapshotOnce),
        _ => Err(bad()),
    }
}
fn private_tty() -> io::Result<()> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Нужен приватный интерактивный терминал без перенаправления.",
        ));
    }
    Ok(())
}
fn input() -> io::Result<Zeroizing<String>> {
    let mut line = Zeroizing::new(Vec::new());
    io::stdin().lock().take(82).read_until(b'\n', &mut line)?;
    if line.len() > 80 || line.last() != Some(&b'\n') {
        return Err(bad());
    }
    line.pop();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    if !line.iter().all(|v| matches!(*v, 0x20..=0x7e)) {
        return Err(bad());
    }
    Ok(Zeroizing::new(
        std::str::from_utf8(&line).map_err(|_| bad())?.to_owned(),
    ))
}
#[cfg(windows)]
fn secret() -> io::Result<PairCode> {
    use windows_sys::Win32::System::Console::{
        GetStdHandle, ReadConsoleInputW, INPUT_RECORD, KEY_EVENT, STD_INPUT_HANDLE,
    };
    // Low-level console records are not echoed. No console mode changes to leave behind on Ctrl+C/kill.
    // SAFETY: obtain only this process's stdin handle, checked by ReadConsoleInputW below.
    let h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut digits = Zeroizing::new(Vec::with_capacity(32));
    loop {
        let mut r = INPUT_RECORD::default();
        let mut n = 0;
        // SAFETY: r and n are live distinct outputs, length is exactly one INPUT_RECORD.
        if unsafe { ReadConsoleInputW(h, &mut r, 1, &mut n) } == 0 || n != 1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if u32::from(r.EventType) != KEY_EVENT {
            continue;
        }
        // SAFETY: Win32 set EventType to KEY_EVENT; select its matching payload and UTF-16 member.
        let (down, ch, reps) = unsafe {
            let k = r.Event.KeyEvent;
            (k.bKeyDown != 0, k.uChar.UnicodeChar, k.wRepeatCount)
        };
        if !down || ch == 0 {
            continue;
        }
        match ch {
            13 => {
                println!();
                return PairCode::parse(std::str::from_utf8(&digits).map_err(|_| bad())?);
            }
            8 => {
                for _ in 0..usize::from(reps).min(digits.len()) {
                    digits.pop();
                }
            }
            48..=57 | 97..=102 if usize::from(reps) <= 32 - digits.len() => {
                digits.extend(std::iter::repeat_n(ch as u8, usize::from(reps)))
            }
            _ => return Err(bad()),
        }
    }
}
#[cfg(not(windows))]
fn secret() -> io::Result<PairCode> {
    Err(io::ErrorKind::Unsupported.into())
}

fn control(s: &str) -> io::Result<Control> {
    match s {
        "stop" => Ok(Control::Stop),
        "revoke" => Ok(Control::Revoke),
        _ => s
            .strip_prefix("allow ")
            .ok_or_else(bad)
            .and_then(|v| Ticket::parse(v).map(Control::Allow)),
    }
}
fn prompt(s: &str) -> io::Result<()> {
    print!("{s}");
    io::stdout().flush()
}
fn rt() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

pub fn host(args: impl IntoIterator<Item = String>) -> io::Result<()> {
    private_tty()?;
    let scope = scope(args)?;
    rt()?.block_on(async {
        let h=Host::bind(scope).await?;
        println!("Только этот ПК, один клиент. Разрешаемые операции: {}.\nПорт: {}. Код ввода (не пересылай и не сохраняй): {}\nОткрой aurora-sdk-client с тем же режимом. Сверь номер в двух окнах; затем allow <номер>. Для завершения: revoke или stop.",scope.label(),h.port()?,h.private_display().as_str());
        let (tx,rx)=mpsc::channel(1);
        let _reader=std::thread::Builder::new().name("sdk-owner-input".into()).spawn(move||{
            while let Ok(s)=input(){
                let Ok(c)=control(&s) else{println!("Команда не принята. Разрешены allow <номер>, revoke, stop.");continue};
                let stop=!matches!(c,Control::Allow(_));if tx.blocking_send(c).is_err()||stop{break;}
            }
        })?;
        let end=h.run(rx,|e|match e{
            Notice::Pending(t)=>println!("Номер клиента для сравнения: {}. Если совпадает и scope нужен, введи allow {}.",t.label(),t.label()),
            Notice::Granted=>println!("Разрешено только это соединение на срок до 120 с.")
        }).await?;
        println!("Локальный host завершён: {end:?}.");Ok(())
    })
}
pub fn client(args: impl IntoIterator<Item = String>) -> io::Result<()> {
    private_tty()?;
    let scope = scope(args)?;
    println!("Только 127.0.0.1. Запрошено: {}.", scope.label());
    prompt("Порт из окна host: ")?;
    let port = input()?.parse::<u16>().map_err(|_| bad())?;
    prompt("Код из окна host (ввод скрыт): ")?;
    let code = secret()?;
    rt()?.block_on(async {
        let p=PendingClient::pair(port,code,scope).await?;
        println!("Номер для сравнения в окне host: {}. Жду отдельного разрешения.",p.reference().label());
        let mut client=p.approved().await?;
        println!("Сопряжено. Команды: ping, status, snapshot (если разрешён), quit. Не чаще 1 раза за 150 мс.");
        let (tx,mut rx)=mpsc::channel(1);
        let _reader=std::thread::Builder::new().name("sdk-client-input".into()).spawn(move||{
            while let Ok(s)=input(){let end=s.as_str()=="quit";if tx.blocking_send(s).is_err()||end{break;}}
        })?;
        let until=tokio::time::Instant::now()+LEASE_TTL;
        loop {
            let Some(s)=tokio::time::timeout_at(until.min(tokio::time::Instant::now()+IDLE),rx.recv()).await.map_err(|_|expired())? else{break;};
            let op=match s.as_str(){"ping"=>Op::Ping,"status"=>Op::Status,"snapshot" if scope==Scope::SnapshotOnce=>Op::Snapshot,"quit"=>break,_=>{println!("Нет такой разрешённой команды.");continue;}};
            match client.call(op).await?{
                Reply::Pong=>println!("pong"),
                Reply::Status{scope,remaining,snapshot_available}=>println!("Протокол 1; {}. Осталось запросов: {remaining}; снимок доступен: {snapshot_available}.",scope.label()),
                Reply::Snapshot(v)=>{
                    let cpu=v.cpu_basis_points.map_or_else(||"UNAVAILABLE".into(),|x|format!("{}.{:02}%",x/100,x%100));
                    let ram=v.physical_used_total_bytes.map_or_else(||"UNAVAILABLE".into(),|(u,t)|format!("{u} / {t} байт"));
                    println!("Вся Windows: CPU за интервал ~250 мс: {cpu}; занятая / общая физическая RAM: {ram}.");
                }
            }
        }
        Ok(())
    })
}
