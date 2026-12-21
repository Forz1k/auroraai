use super::*;
use std::io::BufRead;
#[derive(Default)]
pub struct Sentences(String);
impl Sentences {
    pub fn push(&mut self, s: &str, last: bool) -> Vec<String> {
        self.0.push_str(s);
        let mut parts = vec![];
        loop {
            let mut cut = None;
            let mut previous = ' ';
            for (i, c) in self.0.char_indices() {
                let next = self.0[i + c.len_utf8()..].chars().next();
                if (matches!(c, '!' | '?' | '.' | '…')
                    && next.is_some_and(char::is_whitespace)
                    && !(c == '.' && previous.is_ascii_uppercase()))
                    || c == '\n'
                    || i >= 1024
                    || (i >= 480 && c.is_whitespace())
                {
                    cut = Some(i + c.len_utf8());
                    break;
                }
                previous = c;
            }
            if last && cut.is_none() && !self.0.is_empty() {
                cut = Some(self.0.len())
            }
            let Some(n) = cut else { break };
            let text = self.0.drain(..n).collect::<String>().trim().to_owned();
            if !text.is_empty() {
                parts.push(text)
            }
        }
        parts
    }
}
pub fn service(silent: bool) -> io::Result<()> {
    let size = std::env::var("AURORA_DISK_MIB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(32)
        .min(512);
    let mut disk = disk::Disk::open(&home()?, size << 20).ok();
    let (send, recv) = std::sync::mpsc::sync_channel::<Arc<[u8]>>(1);
    let player = std::thread::spawn(move || {
        while let Ok(data) = recv.recv() {
            if silent || play_wave(data).is_ok() {
                println!("DONE")
            } else {
                println!("ERROR")
            }
        }
    });
    let profile = Profile::load();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let text: String = serde_json::from_str(&line).map_err(io::Error::other)?;
        let wave = disk
            .as_mut()
            .and_then(|c| c.audio(&profile, &text).ok())
            .or_else(|| render(&profile, &text).ok());
        if let Some(data) = wave {
            if send.send(data).is_err() {
                break;
            }
        } else {
            println!("ERROR")
        }
    }
    drop(send);
    let _ = player.join();
    Ok(())
}
#[test]
fn segmentation() {
    let mut s = Sentences::default();
    assert!(s.push("Число 3.", false).is_empty());
    assert_eq!(s.push("14. Второе", false), ["Число 3.14."]);
    assert_eq!(s.push("!", true), ["Второе!"]);
    let text = "а".repeat(9000);
    let parts = s.push(&text, true);
    assert!(parts.iter().all(|p| p.len() < 1100));
    assert_eq!(parts.concat(), text)
}
