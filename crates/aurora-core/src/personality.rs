//! Profile storage is separate from authentication, notes, history and audio.
use crate::{Result, Source};
pub use aurora_intelligence::personality::{Address, Personality, Tone};
use rusqlite::{Connection, OpenFlags, OptionalExtension};

const READ: &str = "SELECT v FROM prefs WHERE k='dialogue.personality.v52'";
const WRITE:&str="INSERT INTO prefs(k,v) VALUES('dialogue.personality.v52',?1) ON CONFLICT(k) DO UPDATE SET v=excluded.v WHERE typeof(prefs.v)='integer' AND prefs.v BETWEEN 0 AND 23";
const RESET: &str = "DELETE FROM prefs WHERE k='dialogue.personality.v52'";
const BAD:&str="Не удалось прочитать стиль ответа. Запрос модели не отправлен. Проверь профиль или явно сбрось только стиль.";
const HELP:&str="/personality status | /personality set balanced|friendly|business|tutor neutral|ty|vy off|tip | /personality reset CONFIRM";

pub(crate) fn read(db: &Connection) -> Result<Personality> {
    let v = db
        .query_row(READ, [], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(|_| BAD)?;
    match v {
        None => Ok(Personality::default()),
        Some(n) => Personality::decode(n).ok_or_else(|| BAD.into()),
    }
}

fn write(db: &Connection, p: Personality) -> Result<()> {
    if db.execute(WRITE, [p.code()])? != 1 {
        return Err("Неизвестный сохранённый стиль не перезаписан. Для сброса используй отдельное подтверждение.".into());
    }
    Ok(())
}

pub fn load() -> Result<Personality> {
    read(&crate::presence::Preferences::db(
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
const RESET_UNKNOWN:&str="DELETE FROM prefs WHERE k='dialogue.personality.v52' AND (typeof(v)!='integer' OR v NOT BETWEEN 0 AND 23)";
const CHANGED: &str = "Стиль уже изменился в другом окне. Открой настройки заново.";
fn edit(
    db: &mut Connection,
    expected: Option<Personality>,
    next: Option<Personality>,
) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    match expected {
        Some(prior) => {
            if read(&tx)? != prior {
                return Err(CHANGED.into());
            }
            if let Some(p) = next {
                write(&tx, p)?;
            } else {
                tx.execute(RESET, [])?;
            }
        }
        // Only a separately confirmed reset can repair an unknown value. Never delete a
        // now-valid row a concurrent process repaired after the editor was opened.
        None if next.is_none() && tx.execute(RESET_UNKNOWN, [])? == 1 => (),
        None => return Err(CHANGED.into()),
    }
    tx.commit()?;
    Ok(())
}
pub fn apply(expected: Option<Personality>, next: Option<Personality>) -> Result<()> {
    let mut db = crate::presence::Preferences::db(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    edit(&mut db, expected, next)
}

pub(crate) fn command(db: &Connection, src: Source, arg: &str) -> Result<String> {
    if src != Source::Keyboard {
        return Err("Стиль ответа можно менять и просматривать только с клавиатуры".into());
    }
    let mut args = arg.split_whitespace();
    match (
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) {
        (None, None, None, None, None) | (Some("status"), None, None, None, None) => {
            Ok(read(db)?.summary())
        }
        (Some("set"), Some(t), Some(a), Some(i), None) => {
            let p = Personality::parse(t, a, i).ok_or(HELP)?;
            write(db, p)?;
            Ok(p.summary())
        }
        (Some("reset"), Some("CONFIRM"), None, None, None) => {
            db.execute(RESET, [])?;
            Ok(Personality::default().summary())
        }
        _ => Err(HELP.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_keys_are_unchanged_and_speech_cannot_read_or_change_style() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE prefs(k TEXT PRIMARY KEY, v INTEGER NOT NULL); INSERT INTO prefs VALUES('desktop.surface.v51',2),('desktop.presence.v5',6);").unwrap();
        assert_eq!(read(&db).unwrap(), Personality::default());
        let reply = command(&db, Source::Keyboard, "set tutor vy tip").unwrap();
        assert!(reply.contains("На «вы»"));
        let selected = Personality::parse("tutor", "vy", "tip").unwrap();
        for cmd in ["status", "set business ty off", "reset CONFIRM"] {
            assert!(command(&db, Source::Speech, cmd).is_err());
            assert_eq!(read(&db).unwrap(), selected);
        }
        assert!(command(&db, Source::Keyboard, "set tutor vy tip extra").is_err());
        assert!(command(&db, Source::Keyboard, "set tutor частное-имя tip").is_err());
        assert!(command(&db, Source::Keyboard, "reset").is_err());
        assert_eq!(read(&db).unwrap(), selected);
        command(&db, Source::Keyboard, "reset CONFIRM").unwrap();
        assert_eq!(read(&db).unwrap(), Personality::default());
        assert_eq!(
            db.query_row(
                "SELECT group_concat(v,',') FROM (SELECT v FROM prefs ORDER BY k)",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "6,2"
        );
    }
    #[test]
    fn corrupted_stored_text_is_neither_a_prompt_nor_an_error_echo() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE prefs(k TEXT PRIMARY KEY,v INTEGER NOT NULL); INSERT INTO prefs VALUES('dialogue.personality.v52','private-test-value');").unwrap();
        let err = read(&db).unwrap_err().to_string();
        assert!(!err.contains("private-test-value"));
        assert!(command(&db, Source::Keyboard, "set tutor vy tip").is_err());
        command(&db, Source::Keyboard, "reset CONFIRM").unwrap();
        assert_eq!(read(&db).unwrap(), Personality::default());
    }
    #[test]
    fn stale_editor_cannot_replace_or_reset_newer_style() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE prefs(k TEXT PRIMARY KEY,v INTEGER NOT NULL)")
            .unwrap();
        let initial = Personality::default();
        let edited = Personality::parse("business", "vy", "off").unwrap();
        edit(&mut db, Some(initial), Some(edited)).unwrap();
        assert!(edit(&mut db, Some(initial), None).is_err());
        assert!(edit(&mut db, None, None).is_err());
        assert_eq!(read(&db).unwrap(), edited);
        db.execute(
            "UPDATE prefs SET v=99 WHERE k='dialogue.personality.v52'",
            [],
        )
        .unwrap();
        assert!(edit(&mut db, None, Some(initial)).is_err());
        edit(&mut db, None, None).unwrap();
        assert_eq!(read(&db).unwrap(), initial);
    }
}
