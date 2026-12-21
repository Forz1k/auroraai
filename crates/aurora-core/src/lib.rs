use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    time::Duration,
};
use windows_sys::Win32::System::SystemInformation::*;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const HELP:&str="Время • Система • Запомни <текст> • Память • Найди <слово> • /forget <номер> CONFIRM • Журнал • Модель • 12 + 5. Остальные вопросы получает локальная Ollama. Диалог хранится в ОЗУ, заметки и типы действий — на диске.";
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Source {
    Keyboard,
    Speech,
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Action {
    Read,
    Private,
    Save,
    Forget,
    Chat,
}
pub fn allowed(source: Source, action: Action) -> bool {
    source == Source::Keyboard || matches!(action, Action::Read | Action::Chat)
}
pub fn system() -> Result<String> {
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the initialized structure is valid for the duration of this synchronous call.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(format!(
        "ОЗУ занята на {}%. Свободно {:.1} из {:.1} ГиБ. Доступно потоков CPU — {}.",
        m.dwMemoryLoad,
        m.ullAvailPhys as f64 / 1073741824.,
        m.ullTotalPhys as f64 / 1073741824.,
        std::thread::available_parallelism()?
    ))
}
fn clock() -> String {
    let mut t = Default::default();
    // SAFETY: writable SYSTEMTIME, no retained pointers.
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:02}:{:02}, {:02}.{:02}.{}",
        t.wHour, t.wMinute, t.wDay, t.wMonth, t.wYear
    )
}
pub struct Assistant {
    db: Connection,
    model: String,
    history: [Vec<Value>; 2],
}
impl Assistant {
    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn open() -> Result<Self> {
        let dir = std::env::var_os("AURORA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("AuroraAI")))
            .ok_or("Нет каталога данных")?;
        std::fs::create_dir_all(&dir)?;
        Self::new(
            Connection::open(dir.join("assistant.db"))?,
            std::env::var("AURORA_MODEL").unwrap_or_else(|_| "qwen2.5:1.5b".into()),
        )
    }
    pub fn new(db: Connection, model: String) -> Result<Self> {
        if model.is_empty()
            || model.len() > 96
            || !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-:".contains(&b))
            || model.to_lowercase().contains("cloud")
        {
            return Err("Проверьте AURORA_MODEL".into());
        }
        db.execute_batch("PRAGMA secure_delete=ON;
CREATE TABLE IF NOT EXISTS notes(id INTEGER PRIMARY KEY AUTOINCREMENT,body TEXT NOT NULL,fold TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY,stamp TEXT DEFAULT CURRENT_TIMESTAMP,kind TEXT);")?;
        Ok(Self {
            db,
            model,
            history: Default::default(),
        })
    }
    fn rows(&self, sql: &str, term: &str) -> Result<String> {
        let mut st = self.db.prepare(sql)?;
        let rows = st
            .query_map([term], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(if rows.is_empty() {
            "Нет записей.".into()
        } else {
            rows.join("\n")
        })
    }
    pub fn ask(
        &mut self,
        source: Source,
        input: &str,
        mut emit: impl FnMut(&str) -> bool,
    ) -> Result<()> {
        let q = input.trim();
        if q.is_empty() || q.len() > 8192 {
            return Err("Допустимо от 1 до 8192 байт".into());
        }
        let lower = q.to_lowercase();
        let cmd = lower.trim_end_matches(['?', '!', '.']);
        let (verb, arg) = q.split_once(' ').unwrap_or((q, ""));
        let verb = verb.to_lowercase();
        let calculation = math::calculate(cmd);
        let action = match verb.as_str() {
            _ if calculation.is_some() => Action::Read,
            "запомни" => Action::Save,
            "/forget" => Action::Forget,
            "найди" => Action::Private,
            _ if matches!(cmd, "память" | "журнал") => Action::Private,
            _ if matches!(
                cmd,
                "помощь"
                    | "/help"
                    | "память"
                    | "журнал"
                    | "система"
                    | "время"
                    | "который час"
                    | "сколько времени"
                    | "модель"
            ) =>
            {
                Action::Read
            }
            _ => Action::Chat,
        };
        let permit = allowed(source, action);
        self.db.execute(
            "INSERT INTO events(kind) VALUES (?)",
            [format!(
                "{source:?} {action:?} {}",
                if permit { "requested" } else { "denied" }
            )],
        )?;
        self.db.execute(
            "DELETE FROM events WHERE id <= (SELECT max(id)-500 FROM events)",
            [],
        )?;
        if !permit {
            return Err("Заметки и журнал доступны только с клавиатуры".into());
        }
        let answer = match action {
Action::Save => {
let body=arg.trim();
if body.is_empty()||body.len()>2048{return Err("Укажите текст до 2048 байт".into())}
self.db.execute("INSERT INTO notes(body,fold) VALUES (?,?)",params![body,body.to_lowercase()])?;
format!("Сохранена заметка №{}.",self.db.last_insert_rowid())},
Action::Forget => {
let id=arg.trim().strip_suffix(" CONFIRM").ok_or("Для удаления введите /forget <номер> CONFIRM")?.parse::<i64>()?;
if self.db.execute("DELETE FROM notes WHERE id=?",[id])?==0{return Err("Номер не найден".into())}
format!("Удалена заметка №{id}.")},
Action::Read|Action::Private => match cmd{ _ if calculation.is_some()=>calculation.unwrap_or_default(),
"помощь"|"/help"=>HELP.into(),"система"=>system()?,"время"|"который час"|"сколько времени"=>clock(),
"журнал"=>self.rows("SELECT stamp||' UTC · '||kind FROM events WHERE ?='' ORDER BY id DESC LIMIT 20","")?,
"модель"=>format!("Ollama · {} · 127.0.0.1",self.model),
_=>self.rows("SELECT id||' · '||body FROM notes WHERE instr(fold,?)>0 ORDER BY id DESC LIMIT 30",&arg.trim().to_lowercase())?},
Action::Chat => return self.chat(source,q,&mut emit)
};
        emit(&answer);
        Ok(())
    }
    fn chat(&mut self, source: Source, q: &str, emit: &mut dyn FnMut(&str) -> bool) -> Result<()> {
        let mut messages = vec![
            json!({"role":"system","content":"Ты Аврора. Отвечай кратко на русском языке. У тебя нет доступа к инструментам и файлам. Не заявляй о выполнении действий."}),
        ];
        messages.extend(self.history[source as usize].iter().cloned());
        let user = json!({"role":"user","content":q});
        messages.push(user.clone());
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(90)))
            .build()
            .into();
        let payload = json!({"model":self.model,"messages":messages,"stream":true,"options":{"num_predict":512,"num_ctx":4096}});
        let mut response = agent
            .post("http://127.0.0.1:11434/api/chat")
            .header("Content-Type", "application/json")
            .send(payload.to_string().as_bytes())
            .map_err(|e| format!("Ollama ({}): {e}. Проверьте локальную модель.", self.model))?;
        let mut answer = String::new();
        for line in BufReader::new(response.body_mut().as_reader().take(2_000_000)).lines() {
            let data: Value = serde_json::from_str(&line?)?;
            if data.get("error").is_some() {
                return Err("Ошибка генерации Ollama".into());
            }
            if let Some(part) = data["message"]["content"].as_str() {
                if !emit(part) {
                    return Err("Остановлено".into());
                }
                answer.push_str(part);
            }
            if data["done"] == true && !answer.is_empty() {
                self.history[source as usize].push(user);
                self.history[source as usize].push(json!({"role":"assistant","content":answer}));
                if self.history[source as usize].len() > 10 {
                    self.history[source as usize].drain(..2);
                }
                return Ok(());
            }
        }
        Err("Поток прерван".into())
    }
}
mod math;
pub mod sdk;
