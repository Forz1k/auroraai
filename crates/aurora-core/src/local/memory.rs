use crate::{Result, Source};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use std::time::Duration;

pub fn init(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_millis(80))?;
    let tx = db.unchecked_transaction()?;
    tx.execute_batch("
    CREATE TABLE IF NOT EXISTS reminders(id INTEGER PRIMARY KEY AUTOINCREMENT,due INTEGER NOT NULL,body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS prefs(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS records(id INTEGER PRIMARY KEY AUTOINCREMENT,kind TEXT NOT NULL,subject TEXT NOT NULL,body TEXT NOT NULL,stamp INTEGER NOT NULL DEFAULT(unixepoch()));
    CREATE UNIQUE INDEX IF NOT EXISTS unique_subject ON records(kind,subject) WHERE kind!='chat';
    CREATE VIRTUAL TABLE IF NOT EXISTS recall USING fts5(kind,subject,body,content='records',content_rowid='id');
    CREATE TRIGGER IF NOT EXISTS recall_ai AFTER INSERT ON records BEGIN INSERT INTO recall(rowid,kind,subject,body) VALUES(new.id,new.kind,new.subject,new.body); END;
    CREATE TRIGGER IF NOT EXISTS recall_ad AFTER DELETE ON records BEGIN INSERT INTO recall(recall,rowid,kind,subject,body) VALUES('delete',old.id,old.kind,old.subject,old.body); END;
    CREATE TRIGGER IF NOT EXISTS recall_au AFTER UPDATE ON records BEGIN
    INSERT INTO recall(recall,rowid,kind,subject,body) VALUES('delete',old.id,old.kind,old.subject,old.body);
    INSERT INTO recall(rowid,kind,subject,body) VALUES(new.id,new.kind,new.subject,new.body); END;
    ")?;
    // FTS5 must discard old tokens even when the segment has not merged yet.
    tx.execute(
        "INSERT INTO recall(recall,rank) VALUES('secure-delete',1)",
        [],
    )?;
    purge(&tx)?;
    tx.commit()?;
    Ok(())
}
pub fn get(db: &Connection, key: &str) -> Result<i64> {
    Ok(db
        .query_row("SELECT v FROM prefs WHERE k=?", [key], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}
fn set(db: &Connection, k: &str, v: i64) -> Result<String> {
    db.execute("INSERT OR REPLACE INTO prefs VALUES(?,?)", params![k, v])?;
    Ok(format!("{k} = {v}"))
}
fn purge(db: &Connection) -> Result<()> {
    let days = get(db, "days")?;
    if days > 0 {
        db.execute(
            "DELETE FROM records WHERE kind='chat' AND stamp<unixepoch()-?*86400",
            [days],
        )?;
    }
    Ok(())
}
pub fn remember(db: &Connection, source: Source, q: &str, answer: &str) -> Result<()> {
    if source == Source::Keyboard
        && get(db, "days")? > 0
        && !super::sensitive(q)
        && !super::sensitive(answer)
    {
        purge(db)?;
        db.execute(
            "INSERT INTO records(kind,subject,body) VALUES('chat',?,?)",
            params![q, answer.chars().take(4096).collect::<String>()],
        )?;
    }
    Ok(())
}
fn search(db: &Connection, q: &str, limit: i64) -> Result<String> {
    let query = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() > 1)
        .take(12)
        .map(|w| format!("\"{w}\"*"))
        .collect::<Vec<_>>()
        .join(" OR ");
    if query.is_empty() {
        return Ok(String::new());
    }
    let mut stmt=db.prepare("SELECT rowid,kind,subject,body FROM recall WHERE recall MATCH ? ORDER BY rank,rowid DESC LIMIT ?")?;
    let rows = stmt
        .query_map(params![query, limit], |r| {
            Ok(format!(
                "#{} {} — {} · {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.join("\n"))
}
pub fn context(db: &Connection, source: Source, q: &str) -> Result<String> {
    if source != Source::Keyboard || get(db, "context")? != 1 {
        return Ok(String::new());
    }
    purge(db)?;
    Ok(search(db, q, 3)?.chars().take(800).collect())
}
fn cosine(a: &[f64], b: &[f64]) -> Result<f64> {
    if a.len() != b.len() || a.is_empty() {
        return Err("Размеры векторов не совпадают".into());
    }
    let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(i, j)| i * j).sum::<f64>();
    let v = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt();
    if !v.is_finite() {
        return Err("Неверное представление".into());
    }
    Ok(v)
}
async fn semantic(db: &Connection, q: &str) -> Result<String> {
    let mut input = vec![format!("search_query: {q}")];
    let mut stmt =
        db.prepare("SELECT id,subject,body FROM records ORDER BY stamp DESC,id DESC LIMIT 32")?;
    let docs = stmt
        .query_map([], |r| {
            Ok(format!(
                "#{} {} · {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if docs.is_empty() {
        return Ok("Нет записей".into());
    }
    input.extend(docs.iter().map(|text| {
        format!(
            "search_document: {}",
            text.chars().take(384).collect::<String>()
        )
    }));
    aurora_intelligence::ollama::require_local(
        "http://127.0.0.1:11434/api/embed",
        "nomic-embed-text:latest",
    )
    .await?;
    let payload = json!({"model":"nomic-embed-text:latest","input":input,"keep_alive":"1m"});
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|_| "HTTP client")?;
    let mut response = client
        .post("http://127.0.0.1:11434/api/embed")
        .header("Content-Type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "Нужна локальная модель nomic-embed-text:latest в Ollama")?;
    let mut buffer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Недоступна модель")?
    {
        if buffer.len() + chunk.len() > 2_000_000 {
            return Err("Слишком большой ответ".into());
        }
        buffer.extend_from_slice(&chunk)
    }
    let data: Value = serde_json::from_slice(&buffer)?;
    let vectors: Vec<Vec<f64>> = serde_json::from_value(data["embeddings"].clone())?;
    if vectors.len() != input.len() {
        return Err("Не все векторы получены".into());
    }
    let mut ranks = Vec::new();
    for (text, v) in docs.iter().zip(&vectors[1..]) {
        ranks.push((cosine(&vectors[0], v)?, text))
    }
    ranks.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(ranks
        .iter()
        .take(3)
        .map(|(score, text)| format!("{score:.3} {text}"))
        .collect::<Vec<_>>()
        .join("\n"))
}
fn export(db: &Connection) -> Result<String> {
    let mut stmt=db.prepare("SELECT kind,subject,body,stamp,id FROM records UNION ALL SELECT 'note','',body,NULL,id FROM notes LIMIT 10001")?;
    let rows=stmt.query_map([],|r|Ok(json!({"type":r.get::<_,String>(0)?,"key":r.get::<_,String>(1)?,"value":r.get::<_,String>(2)?,"timestamp":r.get::<_,Option<i64>>(3)?,"id":r.get::<_,i64>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() > 10000 {
        return Err("Слишком много записей для единого экспорта".into());
    }
    Ok(serde_json::to_string(&rows)?)
}
pub async fn run(db: &Connection, cmd: &str, arg: &str) -> Result<String> {
    purge(db)?;
    match cmd {
        "/history" if arg == "off" => set(db, "days", 0),
        "/history" if arg == "clear CONFIRM" => Ok(format!(
            "Удалено бесед: {}",
            db.execute("DELETE FROM records WHERE kind='chat'", [])?
        )),
        "/history" => {
            let n = arg.parse::<i64>()?;
            if !(1..=365).contains(&n) {
                return Err("От 1 до 365 дней".into());
            }
            let out = set(db, "days", n)?;
            purge(db)?;
            Ok(out)
        }
        "/context" => set(
            db,
            "context",
            match arg {
                "on" => 1,
                "off" => 0,
                _ => return Err("on / off".into()),
            },
        ),
        "/voice" => set(
            db,
            "voice",
            match arg {
                "safe" => 0,
                "read CONFIRM" => 1,
                "write CONFIRM" => 2,
                "both CONFIRM" => 3,
                _ => return Err("safe / read CONFIRM / write CONFIRM / both CONFIRM".into()),
            },
        ),
        "/profile" | "/project" => {
            let (key, value) = arg.split_once('=').ok_or("Укажите ключ=значение")?;
            let key = key.trim().to_lowercase();
            let value = value.trim();
            if key.is_empty() || key.len() > 128 || value.is_empty() || value.len() > 2048 {
                return Err("Проверьте размер полей".into());
            }
            let id=db.query_row("INSERT INTO records(kind,subject,body) VALUES(?,?,?) ON CONFLICT(kind,subject) WHERE kind!='chat' DO UPDATE SET body=excluded.body,stamp=unixepoch() RETURNING id",params![&cmd[1..],key,value],|r|r.get::<_,i64>(0))?;
            Ok(format!(
                "Сохранена запись #{id}. По одному значению на ключ."
            ))
        }
        "/edit" | "/delete" => {
            let (id, body) = arg
                .split_once(' ')
                .ok_or("Укажите номер и новое значение или CONFIRM")?;
            let id = id.parse::<i64>()?;
            let changed = if cmd == "/delete" && body == "CONFIRM" {
                db.execute("DELETE FROM records WHERE id=?", [id])?
            } else if cmd == "/edit" && !body.trim().is_empty() && body.len() <= 2048 {
                db.execute(
                    "UPDATE records SET body=?,stamp=unixepoch() WHERE id=?",
                    params![body, id],
                )?
            } else {
                return Err("Проверьте команду и подтверждение".into());
            };
            if changed == 0 {
                return Err("Запись не найдена".into());
            }
            Ok(format!("Изменена запись #{id}"))
        }
        "/recall" if !arg.is_empty() => {
            let result = search(db, arg, 10)?;
            Ok(if result.is_empty() {
                "Нет совпадений".into()
            } else {
                result
            })
        }
        "/semantic" if !arg.is_empty() => semantic(db, arg).await,
        "/export" if arg == "CONFIRM" => export(db),
        _ => Err("Проверьте параметры команды памяти".into()),
    }
}
