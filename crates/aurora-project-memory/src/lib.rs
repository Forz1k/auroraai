//! Local explicit-scope project facts. No network, external tools or implicit active project.
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_PROJECT: i64 = 128;
const MAX_ALL: i64 = 4096;
const MAX_BODY: usize = 2048;
const VISIBLE: &str = "Нет такой записи в этом проекте";
pub const HELP: &str = "Память проектов (только локально). /work list ПРОЕКТ · /work get ПРОЕКТ КЛЮЧ · /work set ПРОЕКТ КЛЮЧ=ТЕКСТ · /work update ПРОЕКТ #ВЕРСИЯ КЛЮЧ=ТЕКСТ · /work ttl ПРОЕКТ #ВЕРСИЯ КЛЮЧ ДНИ|off · /work delete ПРОЕКТ #ВЕРСИЯ КЛЮЧ CONFIRM · /work export ПРОЕКТ CONFIRM";

/// Additive migration. Never re-key, move, or expose a V2/V3 note or profile.
/// All application reads require an explicit scope; same-user SQL access is not an ACL.
pub fn init(db: &Connection) -> Result<()> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_clock(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            schema_version INTEGER NOT NULL, seq INTEGER NOT NULL CHECK(seq>=0));
         INSERT OR IGNORE INTO work_clock VALUES(1,1,0);",
    )?;
    let version: i64 = tx.query_row(
        "SELECT schema_version FROM work_clock WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if version != 1 {
        return Err("Версия памяти проектов не поддерживается".into());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_facts(
             project TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL,
             rev INTEGER NOT NULL UNIQUE CHECK(rev>0), changed INTEGER NOT NULL,
             expires INTEGER, PRIMARY KEY(project,name)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS work_expiry ON work_facts(expires) WHERE expires IS NOT NULL;
         DELETE FROM work_facts WHERE expires<=unixepoch();",
    )?;
    tx.commit()?;
    Ok(())
}
fn ident(s: &str) -> Result<String> {
    let out = s.to_lowercase();
    if out.is_empty()
        || out.len() > 96
        || !out
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Имя проекта и ключ: до 96 байт, буквы, цифры, дефис или подчёркивание".into());
    }
    Ok(out)
}
fn field(s: &str) -> Result<(&str, &str)> {
    let (a, b) = s.trim().split_once(char::is_whitespace).ok_or(HELP)?;
    let b = b.trim_start();
    if a.is_empty() || b.is_empty() {
        return Err(HELP.into());
    }
    Ok((a, b))
}
fn revision(s: &str) -> Result<i64> {
    let n: i64 = s.strip_prefix('#').ok_or("Укажите версию #N")?.parse()?;
    if n <= 0 {
        return Err("Версия должна быть положительной".into());
    }
    Ok(n)
}
fn assignment(s: &str) -> Result<(String, &str)> {
    let (k, v) = s.split_once('=').ok_or("Укажите ключ=значение")?;
    let v = v.trim();
    if v.is_empty() || v.len() > MAX_BODY || v.chars().any(|c| c.is_control()) {
        return Err("Однострочное значение должно содержать от 1 до 2048 байт".into());
    }
    Ok((ident(k.trim())?, v))
}
fn next(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row("UPDATE work_clock SET seq=seq+1 WHERE singleton=1 AND seq<9223372036854775807 RETURNING seq",[],|r|r.get(0))?)
}
struct Fact {
    name: String,
    value: String,
    rev: i64,
    changed: i64,
    expires: Option<i64>,
}
impl Fact {
    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: r.get(0)?,
            value: r.get(1)?,
            rev: r.get(2)?,
            changed: r.get(3)?,
            expires: r.get(4)?,
        })
    }
    fn text(&self) -> String {
        format!(
            "#{} {}={}{}",
            self.rev,
            self.name,
            self.value,
            self.expires
                .map(|t| format!(" · срок до {t} Unix UTC"))
                .unwrap_or_default()
        )
    }
    fn json(&self) -> Value {
        json!({"key":self.name,"value":self.value,"revision":self.rev,"modified_unix":self.changed,"expires_unix":self.expires})
    }
}
fn fact(tx: &Connection, p: &str, k: &str) -> Result<Option<Fact>> {
    Ok(tx.query_row("SELECT name,value,rev,changed,expires FROM work_facts WHERE project=? AND name=? AND (expires IS NULL OR expires>unixepoch())",params![p,k],Fact::row).optional()?)
}
fn facts(tx: &Connection, p: &str) -> Result<Vec<Fact>> {
    let mut st=tx.prepare("SELECT name,value,rev,changed,expires FROM work_facts WHERE project=? AND (expires IS NULL OR expires>unixepoch()) ORDER BY name LIMIT ?")?;
    let out = st
        .query_map(params![p, MAX_PROJECT + 1], Fact::row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if out.len() > MAX_PROJECT as usize {
        return Err("Предел хранилища нарушен; экспорт не усечён молча".into());
    }
    Ok(out)
}
/// Execute one local command from an already-authorized keyboard UI. Each mutation
/// compares versions while holding SQLite's writer transaction; revision numbers
/// are never reused after deletion/expiry. No overwrite-on-conflict or tombstone text.
pub fn command(db: &Connection, s: &str) -> Result<String> {
    let s = s.trim();
    if s.is_empty() || s == "help" {
        return Ok(HELP.into());
    }
    let (op, rest) = field(s)?;
    let (p, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let p = ident(p)?;
    let arg = arg.trim();
    match op {
        "list" | "export" => {
            if (op == "list" && !arg.is_empty()) || (op == "export" && arg != "CONFIRM") {
                return Err(HELP.into());
            }
            let rows = facts(db, &p)?;
            return Ok(if op == "export" {
                serde_json::to_string(
                    &json!({"schema":"aurora.project-facts.v1","project":p,"facts":rows.iter().map(Fact::json).collect::<Vec<_>>()}),
                )?
            } else if rows.is_empty() {
                format!("{p}: записей нет.")
            } else {
                format!(
                    "{p}:\n{}",
                    rows.iter()
                        .map(|f| format!("#{} {}", f.rev, f.name))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            });
        }
        "get" => return Ok(fact(db, &p, &ident(arg)?)?.ok_or(VISIBLE)?.text()),
        "set" | "update" | "ttl" | "delete" => {}
        _ => return Err(HELP.into()),
    }
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM work_facts WHERE expires<=unixepoch()", [])?;
    let reply = if op == "set" {
        let (k, v) = assignment(arg)?;
        if let Some(old) = fact(&tx, &p, &k)? {
            if old.value != v {
                return Err(format!("Конфликт: ключ уже имеет другое значение (версия #{}). Прочитайте запись и используйте /work update.",old.rev).into());
            }
            format!("Без изменений: {} / {} #{}", p, k, old.rev)
        } else {
            let (total,project):(i64,i64)=tx.query_row("SELECT (SELECT count(*) FROM work_facts),(SELECT count(*) FROM work_facts WHERE project=?)",[&p],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if total >= MAX_ALL || project >= MAX_PROJECT {
                return Err("Достигнут предел записей. Удалите ненужные записи.".into());
            }
            let rev = next(&tx)?;
            tx.execute("INSERT INTO work_facts(project,name,value,rev,changed) VALUES(?,?,?,?,unixepoch())",params![p,k,v,rev])?;
            format!("Сохранено: {p} / {k} #{rev}")
        }
    } else {
        let (rev, tail) = field(arg)?;
        let rev = revision(rev)?;
        let (k, v) = if op == "update" {
            assignment(tail)?
        } else {
            let (k, v) = field(tail)?;
            (ident(k)?, v)
        };
        let current = fact(&tx, &p, &k)?.ok_or(VISIBLE)?;
        if current.rev != rev {
            return Err("Версия изменилась: прочитайте запись и проверьте своё решение".into());
        }
        match op {
            "delete" => {
                if v != "CONFIRM" {
                    return Err("Требуется CONFIRM".into());
                }
                let n = tx.execute(
                    "DELETE FROM work_facts WHERE project=? AND name=? AND rev=?",
                    params![p, k, rev],
                )?;
                if n != 1 {
                    return Err(VISIBLE.into());
                }
                format!("Удалено: {p} / {k}")
            }
            "update" if current.value == v => format!("Без изменений: {p} / {k} #{rev}"),
            "update" => {
                let new = next(&tx)?;
                let n=tx.execute("UPDATE work_facts SET value=?,rev=?,changed=unixepoch() WHERE project=? AND name=? AND rev=?",params![v,new,p,k,rev])?;
                if n != 1 {
                    return Err(VISIBLE.into());
                }
                format!("Обновлено: {p} / {k} #{new}")
            }
            _ => {
                let days: Option<i64> = if v == "off" {
                    None
                } else {
                    Some(
                        v.parse::<i64>()
                            .ok()
                            .filter(|n| (1..=365).contains(n))
                            .ok_or("Срок: 1–365 дней или off")?,
                    )
                };
                let new = next(&tx)?;
                let n=tx.execute("UPDATE work_facts SET expires=unixepoch()+?*86400,rev=?,changed=unixepoch() WHERE project=? AND name=? AND rev=?",params![days,new,p,k,rev])?;
                if n != 1 {
                    return Err(VISIBLE.into());
                }
                format!("Срок обновлён: {p} / {k} #{new}")
            }
        }
    };
    tx.commit()?;
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        db
    }
    fn r(db: &Connection, s: &str) -> String {
        command(db, s).unwrap()
    }
    #[test]
    fn legacy_migration_is_additive_idempotent_and_private() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE notes(id INTEGER PRIMARY KEY,body TEXT,fold TEXT);
            INSERT INTO notes VALUES(3,'legacy secret','legacy secret');
            CREATE TABLE records(id INTEGER PRIMARY KEY,kind TEXT,subject TEXT,body TEXT,stamp INTEGER);
            INSERT INTO records VALUES (7,'project','team','legacy team',1);").unwrap();
        init(&db).unwrap();
        assert_eq!(r(&db, "list team"), "team: записей нет.");
        r(&db, "set team team=new scoped value");
        init(&db).unwrap();
        assert_eq!(
            db.query_row("SELECT body FROM records WHERE id=7", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "legacy team"
        );
        assert_eq!(
            db.query_row("SELECT body FROM notes WHERE id=3", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "legacy secret"
        );
        let ex = r(&db, "export team CONFIRM");
        assert!(!ex.contains("legacy"));
        db.execute("UPDATE work_clock SET schema_version=2", [])
            .unwrap();
        assert!(init(&db).is_err());
        assert_eq!(
            db.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    #[test]
    fn separate_projects_and_bounded_scoped_export() {
        let db = db();
        r(&db, "set Школа Цвет=бордо");
        r(&db, "set Дом цвет=синий");
        assert_eq!(r(&db, "get ШКОЛА цВет"), "#1 цвет=бордо");
        assert_eq!(r(&db, "list дом"), "дом:\n#2 цвет");
        assert!(command(&db, "export школа").is_err());
        let ex: Value = serde_json::from_str(&r(&db, "export школа CONFIRM")).unwrap();
        assert_eq!(ex["facts"].as_array().unwrap().len(), 1);
        assert_eq!(ex["facts"][0]["value"], "бордо");
        assert!(!ex.to_string().contains("синий"));
        assert!(command(&db, "update школа #2 цвет=нет").is_err());
        assert!(command(&db, "delete дом #1 цвет CONFIRM").is_err());
    }
    #[test]
    fn contradictions_need_explicit_version_and_no_version_reuse() {
        let db = db();
        r(&db, "set team color=red");
        assert!(command(&db, "set team color=blue")
            .unwrap_err()
            .to_string()
            .contains("Конфликт"));
        assert!(r(&db, "set team color=red").contains("Без изменений"));
        r(&db, "update team #1 color=blue");
        assert!(command(&db, "update team #1 color=yellow").is_err());
        assert!(command(&db, "delete team #2 color").is_err());
        r(&db, "delete team #2 color CONFIRM");
        assert!(command(&db, "get team color").is_err());
        assert!(r(&db, "set team color=green").ends_with("#3"));
        assert!(command(&db, "delete team #2 color CONFIRM").is_err());
        assert!(r(&db, "get team color").ends_with("=green"));
    }
    #[test]
    fn retention_expires_on_time_and_never_resurrects() {
        let db = db();
        r(&db, "set gym slot=среда");
        assert!(command(&db, "ttl gym #1 slot 366").is_err());
        r(&db, "ttl gym #1 slot 2");
        let delta: i64 = db
            .query_row("SELECT expires-unixepoch() FROM work_facts", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!((172790..=172800).contains(&delta));
        r(&db, "ttl gym #2 slot off");
        let until: Option<i64> = db
            .query_row("SELECT expires FROM work_facts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(until, None);
        db.execute("UPDATE work_facts SET expires=unixepoch()", [])
            .unwrap();
        assert!(command(&db, "get gym slot").is_err());
        assert!(r(&db, "list gym").contains("записей нет"));
        assert!(!r(&db, "export gym CONFIRM").contains("среда"));
        init(&db).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM work_facts", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        r(&db, "set gym slot=четверг");
        assert!(command(&db, "update gym #3 slot=stale").is_err());
    }
    #[test]
    fn input_limits_and_transaction_rollback() {
        let db = db();
        for bad in [
            "set ../outside k=v",
            "set x key=",
            "set x ü=a\nb",
            "ttl x #0 key 12",
            "export x no",
            "list x extra",
            "delete x #1 k NO",
            "set x bad/key=v",
            "set x '&=z",
        ] {
            assert!(command(&db, bad).is_err(), "{bad}")
        }
        assert!(command(&db, &format!("set x one={}", "я".repeat(1025))).is_err());
        r(&db, "set x key=first");
        db.execute_batch("CREATE TRIGGER deny_fixture BEFORE UPDATE ON work_facts BEGIN SELECT RAISE(ABORT,'fixture refusal'); END;").unwrap();
        assert!(command(&db, "update x #1 key=second").is_err());
        assert_eq!(r(&db, "get x key"), "#1 key=first");
        assert_eq!(
            db.query_row("SELECT seq FROM work_clock", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        for n in 1..MAX_PROJECT {
            r(&db, &format!("set x k{n}=v"));
        }
        assert!(command(&db, "set x new=v").is_err());
        assert!(r(&db, "set y new=v").starts_with("Сохранено"));
    }
    #[test]
    fn two_connections_only_one_wins_and_reopen_retains_result() {
        use std::{
            sync::{Arc, Barrier},
            thread,
            time::{Duration, SystemTime, UNIX_EPOCH},
        };
        let name = format!(
            "aurora-project-fixture-{}-{}.sqlite",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(name);
        let fresh = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        drop(fresh);
        let base = Connection::open(&path).unwrap();
        init(&base).unwrap();
        r(&base, "set test k=first");
        drop(base);
        let gate = Arc::new(Barrier::new(2));
        let threads = ["second", "third"].map(|v| {
            let path = path.clone();
            let g = gate.clone();
            thread::spawn(move || {
                let db = Connection::open(path).unwrap();
                db.busy_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(r(&db, "get test k"), "#1 k=first");
                g.wait();
                command(&db, &format!("update test #1 k={v}")).is_ok()
            })
        });
        assert_eq!(
            threads
                .into_iter()
                .map(|t| t.join().unwrap() as u8)
                .sum::<u8>(),
            1
        );
        let db = Connection::open(&path).unwrap();
        init(&db).unwrap();
        assert!(["#2 k=second", "#2 k=third"].contains(&r(&db, "get test k").as_str()));
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}
