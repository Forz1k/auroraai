//! Desktop appearance only. No microphone grants, routes, account IDs or content.
use crate::Result;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::time::Duration;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    #[default]
    Normal,
    Preview,
    Quiet,
}

impl Style {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Обычный",
            Self::Preview => "Предпросмотр речи в ОЗУ",
            Self::Quiet => "Тихий",
        }
    }

    fn code(self) -> i64 {
        match self {
            Self::Normal => 0,
            Self::Preview => 1,
            Self::Quiet => 2,
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    pub style: Style,
    pub onboarded: bool,
}

const SELECT: &str = "SELECT v FROM prefs WHERE k='desktop.presence.v5'";
const UPSERT: &str = "INSERT INTO prefs(k,v) VALUES('desktop.presence.v5',?1) ON CONFLICT(k) DO UPDATE SET v=excluded.v WHERE prefs.v IN (0,1,2,4,5,6)";

impl Preferences {
    // One SQLite value is an atomic snapshot: low bits select style, bit 2 is onboarding.
    fn read(db: &Connection) -> Result<Self> {
        let v = db
            .query_row(SELECT, [], |r| r.get::<_, i64>(0))
            .optional()?;
        let Some(v) = v else {
            return Ok(Self::default());
        };
        let style = match v {
            0 | 4 => Style::Normal,
            1 | 5 => Style::Preview,
            2 | 6 => Style::Quiet,
            _ => return Err("Неизвестный формат настроек присутствия".into()),
        };
        Ok(Self {
            style,
            onboarded: v & 4 != 0,
        })
    }

    fn write(self, db: &Connection) -> Result<()> {
        let n = self.style.code() + if self.onboarded { 4 } else { 0 };
        if db.execute(UPSERT, [n])? != 1 {
            return Err("Неизвестный сохранённый профиль не перезаписан".into());
        }
        Ok(())
    }

    fn db(flags: OpenFlags) -> Result<Connection> {
        // Runtime initializes the existing store. Never create or reset a DB just to read presentation settings.
        let db = Connection::open_with_flags(crate::data_dir()?.join("assistant.db"), flags)?;
        db.busy_timeout(Duration::from_millis(80))?;
        Ok(db)
    }

    pub fn load() -> Result<Self> {
        Self::read(&Self::db(OpenFlags::SQLITE_OPEN_READ_ONLY)?)
    }

    pub fn save(self) -> Result<()> {
        self.write(&Self::db(OpenFlags::SQLITE_OPEN_READ_WRITE)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE prefs(k TEXT PRIMARY KEY, v INTEGER NOT NULL)")
            .unwrap();
        db
    }

    #[test]
    fn cold_start_and_all_six_valid_snapshots() {
        let db = db();
        assert_eq!(Preferences::read(&db).unwrap(), Preferences::default());
        for style in [Style::Normal, Style::Preview, Style::Quiet] {
            for onboarded in [false, true] {
                let p = Preferences { style, onboarded };
                p.write(&db).unwrap();
                assert_eq!(Preferences::read(&db).unwrap(), p);
            }
        }
        let count: i64 = db
            .query_row("SELECT count(*) FROM prefs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn corrupt_and_read_only_stores_are_not_reset() {
        let db = db();
        db.execute(UPSERT, [99]).unwrap();
        assert!(Preferences::read(&db).is_err());
        assert!(Preferences::default().write(&db).is_err());
        db.execute_batch("PRAGMA query_only=ON").unwrap();
        assert!(Preferences::default().write(&db).is_err());
        assert_eq!(
            db.query_row(SELECT, [], |r| r.get::<_, i64>(0)).unwrap(),
            99
        );
    }
}
