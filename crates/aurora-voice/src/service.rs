use super::*;
pub use crate::sentences::Sentences;
use std::io::BufRead;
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
