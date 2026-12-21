//! Only fixed, public cues can reach the persistent cache.
use crate::{render, Profile};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const PIN: &str = "Готово.";
const PUBLIC: &[&str] = &[
    PIN,
    "Слушаю.",
    "Нет записей.",
    "Остановлено.",
    "Микрофон выключен.",
    "Таймер завершён.",
];
pub struct Disk {
    db: Connection,
    limit: usize,
}
impl Disk {
    pub fn open(dir: &Path, limit: usize) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let db = Connection::open(dir.join("cues-v2.sqlite"))?;
        db.busy_timeout(std::time::Duration::from_millis(100))?;
        db.execute_batch("PRAGMA secure_delete=ON; CREATE TABLE IF NOT EXISTS clips(id INTEGER PRIMARY KEY AUTOINCREMENT,k BLOB UNIQUE NOT NULL,hash BLOB NOT NULL,data BLOB NOT NULL,pin INTEGER NOT NULL);")?;
        let mut cache = Self {
            db,
            limit: limit.min(512 << 20),
        };
        cache.trim()?;
        Ok(cache)
    }
    fn trim(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM clips WHERE id IN (SELECT id FROM (SELECT id,sum(length(data)) OVER (ORDER BY pin DESC,id DESC) AS bytes FROM clips) WHERE bytes>?1)",[self.limit as i64])?;
        tx.commit()?;
        Ok(())
    }
    pub fn purge(&self) -> Result<()> {
        self.db.execute("DELETE FROM clips", [])?;
        crate::clear();
        Ok(())
    }
    fn key(p: &Profile, text: &str) -> Vec<u8> {
        let revision = std::env::var("AURORA_VOICE_REV").unwrap_or_else(|_| "winrt-v2".into());
        Sha256::digest(
            serde_json::to_vec(&("aurora-cache-2", revision, &p.voice, p.pitch, p.rate, text))
                .unwrap(),
        )
        .to_vec()
    }
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let row: Option<(Vec<u8>, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT hash,data FROM clips WHERE k=?1 AND length(data)<=?2",
                params![key, self.limit as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((hash, data)) = row {
            if data.len() > 44
                && data.starts_with(b"RIFF")
                && data.get(8..12) == Some(b"WAVE")
                && hash == Sha256::digest(&data).to_vec()
            {
                return Ok(Some(data));
            }
            self.db.execute("DELETE FROM clips WHERE k=?", [key])?;
        }
        Ok(None)
    }
    fn put(&mut self, key: &[u8], data: &[u8], pin: bool) -> Result<()> {
        if data.len() > self.limit {
            return Ok(());
        }
        self.db.execute(
            "INSERT OR REPLACE INTO clips(k,hash,data,pin) VALUES (?,?,?,?)",
            params![key, Sha256::digest(data).to_vec(), data, pin],
        )?;
        self.trim()
    }
    pub fn audio(&mut self, p: &Profile, text: &str) -> Result<Arc<[u8]>> {
        if !PUBLIC.contains(&text) || self.limit == 0 {
            return Ok(render(p, text)?);
        }
        let k = Self::key(p, text);
        if let Ok(Some(wav)) = self.get(&k) {
            return Ok(wav.into());
        }
        let wav = render(p, text)?;
        let _ = self.put(&k, &wav, text == PIN);
        Ok(wav)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disk_reopen_corruption_quota_privacy() {
        let path = std::env::temp_dir().join(format!("aurora-disk-{}", std::process::id()));
        let mut disk = Disk::open(&path, 130).unwrap();
        let mut data = vec![0; 64];
        data[..4].copy_from_slice(b"RIFF");
        data[8..12].copy_from_slice(b"WAVE");
        for n in [1, 1, 2, 3] {
            disk.put(&[n], &data, n == 1).unwrap()
        }
        drop(disk);
        let disk = Disk::open(&path, 130).unwrap();
        assert!(disk.get(&[2]).unwrap().is_none());
        assert!(disk.get(&[1]).unwrap().is_some());
        disk.db.execute("UPDATE clips SET hash=X'00'", []).unwrap();
        assert!(disk.get(&[1]).unwrap().is_none());
        disk.purge().unwrap();
        assert!(disk.get(&[3]).unwrap().is_none());
        assert!(!PUBLIC.contains(&"мой адрес"));
        assert_ne!(
            Disk::key(&Profile::default(), PIN),
            Disk::key(
                &Profile {
                    rate: 10,
                    ..Default::default()
                },
                PIN
            )
        );
        drop(disk);
        std::fs::remove_file(path.join("cues-v2.sqlite")).unwrap();
        let _ = std::fs::remove_dir(path);
    }
}
