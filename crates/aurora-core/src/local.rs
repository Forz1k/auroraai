pub mod actions;
pub mod game;
mod gpu;
mod memory;
mod process_summary;
mod utility;
mod windows;
use crate::{Result, Source};
pub use memory::{context, init, remember};
use rusqlite::{params, Connection};
use std::time::Duration;
use utility::App;
use windows::Media;

pub fn due(db: &Connection) -> Result<Vec<String>> {
    let mut stmt = db.prepare("DELETE FROM reminders WHERE due<=unixepoch() RETURNING body")?;
    let rows = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

#[derive(Debug)]
enum Tool<'a> {
    Clock,
    System,
    Load,
    Date(i32),
    LaunchHint(App),
    Open(&'a str),
    Folder,
    Search(&'a str),
    Media(Media),
    Minimize,
    Timer(i64, &'a str),
    Timers,
    Cancel(i64),
    Note(&'a str),
    Notes(&'a str),
    Memory(&'a str, &'a str),
    ProjectFacts(&'a str),
}
#[derive(Debug, PartialEq)]
enum Grant {
    Public,
    Keyboard,
    Read,
    Write,
}
impl Tool<'_> {
    fn schema(&self) -> (&'static str, Grant) {
        use Grant::*;
        match self {
            Self::Clock => ("clock", Public),
            Self::System => ("system", Public),
            Self::Load => ("cpu", Public),
            Self::Date(_) => ("date", Public),
            Self::LaunchHint(_) => ("launch_hint", Keyboard),
            Self::Open(_) => ("file", Keyboard),
            Self::Folder => ("folder", Keyboard),
            Self::Search(_) => ("search", Keyboard),
            Self::Media(_) => ("media", Keyboard),
            Self::Minimize => ("window", Keyboard),
            Self::Timer(..) => ("timer", Keyboard),
            Self::Timers => ("timers", Keyboard),
            Self::Cancel(_) => ("cancel", Keyboard),
            Self::Note(_) => ("save", Write),
            Self::Notes(_) => ("notes", Read),
            Self::ProjectFacts(_) => ("project-facts", Keyboard),
            Self::Memory("/recall", _) => ("recall", Read),
            Self::Memory(name, _) => (
                match *name {
                    "/history" => "history",
                    "/voice" => "voice",
                    "/export" => "export",
                    "/semantic" => "semantic",
                    "/context" => "context",
                    "/profile" => "profile",
                    "/project" => "project",
                    "/edit" => "edit",
                    _ => "delete",
                },
                Keyboard,
            ),
        }
    }
}
fn duration(input: &str) -> Result<(i64, &str)> {
    let (digits, tail) = input.split_once(' ').ok_or("Пример: 5 минут")?;
    let n = digits.parse::<i64>()?;
    if !(1..=86400).contains(&n) {
        return Err("Проверьте длительность".into());
    }
    let (unit, text) = tail.split_once(' ').unwrap_or((tail, ""));
    let seconds = n * match unit {
        "с" | "сек" | "секунду" | "секунды" | "секунд" => 1,
        "м" | "мин" | "минуту" | "минуты" | "минут" => 60,
        "ч" | "час" | "часа" | "часов" => 3600,
        _ => return Err("Укажите с, мин или ч".into()),
    };
    if seconds > 86400 {
        return Err("Максимум 24 часа".into());
    }
    Ok((seconds, text.trim()))
}
fn confirmed(arg: &str) -> Result<&str> {
    arg.strip_suffix(" CONFIRM")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Требуется CONFIRM".into())
}
fn sensitive(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "парол",
        "password",
        "api_key",
        "api-key",
        "ключ api",
        "токен",
        "bearer ",
        "sk-",
    ]
    .iter()
    .any(|w| text.contains(w))
}
fn parse(q: &str) -> Result<Option<Tool<'_>>> {
    let (key, arg) = q.split_once(' ').unwrap_or((q, ""));
    let cmd = key.to_lowercase();
    let arg = arg.trim();
    if matches!(
        cmd.as_str(),
        "запомни" | "/profile" | "/project" | "/edit" | "напомни" | "/work"
    ) && sensitive(arg)
    {
        return Err("Не сохраняйте секреты в памяти".into());
    }
    let normalized = q.trim_end_matches(['.', '!', '?']).to_lowercase();
    use Tool::*;
    Ok(Some(match normalized.as_str() {
        "время" | "который час" | "сколько времени" => Clock,
        "система" => System,
        "нагрузка" | "нагрузка компьютера" => Load,
        "дата" | "сегодня" | "какая сегодня дата" | "какое сегодня число" => {
            Date(0)
        }
        "завтра" => Date(1),
        "вчера" => Date(-1),
        "таймеры" => Timers,
        "память" => Notes(""),
        _ => match cmd.as_str() {
            "запомни" if !arg.is_empty() && arg.len() <= 2048 => Note(arg),
            "найди" => Notes(arg),
            "/work" => ProjectFacts(arg),
            "/history" | "/profile" | "/project" | "/recall" | "/semantic" | "/voice"
            | "/context" | "/edit" | "/delete" | "/export" => Memory(key, arg),
            "таймер" => {
                let (seconds, text) = duration(arg.strip_prefix("на ").unwrap_or(arg))?;
                if !text.is_empty() {
                    return Err("Для текста используйте напомни через".into());
                }
                Timer(seconds, "Таймер завершён")
            }
            "напомни" => {
                let (seconds, text) = duration(
                    arg.strip_prefix("через ")
                        .ok_or("Напомни через 5 минут ...")?,
                )?;
                if text.is_empty() || text.len() > 512 {
                    return Err("Проверьте текст напоминания".into());
                }
                Timer(seconds, text)
            }
            "/cancel" => Cancel(arg.parse()?),
            "запусти" => {
                let noun = arg.strip_suffix(" CONFIRM").unwrap_or(arg);
                let app = App::from_noun(noun).ok_or("Приложение не разрешено")?;
                if noun == arg {
                    return Err(format!(
                        "Для запуска сначала введи /actions preview запусти {}.",
                        app.noun()
                    )
                    .into());
                }
                LaunchHint(app)
            }
            "/open" => Open(confirmed(arg)?),
            "/folder" if arg == "CONFIRM" => Folder,
            "/files" if !arg.is_empty() && arg.len() < 128 => Search(arg),
            "/window" if arg == "minimize CONFIRM" => Minimize,
            "громкость" => Tool::Media(match confirmed(arg)? {
                "выше" => windows::Media::Louder,
                "ниже" => windows::Media::Quieter,
                "звук" => windows::Media::Mute,
                _ => return Err("выше / ниже / звук".into()),
            }),
            "плеер" => Tool::Media(match confirmed(arg)? {
                "пауза" => windows::Media::Toggle,
                "дальше" => windows::Media::Next,
                "назад" => windows::Media::Previous,
                _ => return Err("пауза / дальше / назад".into()),
            }),
            "/help" | "/forget" => return Ok(None),
            _ if cmd.starts_with('/') => {
                return Err("Неизвестный инструмент или неверные аргументы".into())
            }
            _ => return Ok(None),
        },
    }))
}

fn insert_timer(db: &Connection, seconds: i64, body: &str) -> Result<(i64, i64)> {
    use rusqlite::OptionalExtension;
    let timer=db.query_row("INSERT INTO reminders(due,body) SELECT unixepoch()+?,? WHERE (SELECT count(*) FROM reminders)<64 RETURNING id,due",params![seconds,body],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    timer.ok_or_else(|| "Достигнут лимит таймеров".into())
}

async fn execute(db: &Connection, tool: Tool<'_>) -> Result<String> {
    use Tool::*;
    match tool {
        Clock => Ok(crate::clock()),
        System => crate::system(),
        Load => windows::load().await,
        Date(n) => Ok(db.query_row(
            "SELECT strftime('%d.%m.%Y','now','localtime',? || ' days')",
            [n],
            |r| r.get(0),
        )?),
        LaunchHint(app) => Ok(format!("Ничего не запущено: старого CONFIRM недостаточно. Введи /actions preview запусти {} и отдельно подтверди показанный план.",app.noun())),
        Open(name) => windows::open_text(name),
        Folder => windows::folder(),
        Search(query) => {
            let query = query.to_string();
            tokio::task::spawn_blocking(move || windows::search(query).map_err(|e| e.to_string()))
                .await?
                .map_err(Into::into)
        }
        Media(m) => windows::media(m),
        Minimize => windows::minimize().await,
        Timer(secs, body) => {
            let (id, _) = insert_timer(db, secs, body)?;
            Ok(format!("Таймер №{id} через {secs} с"))
        }
        Timers | Notes(_) => {
            let (sql,term)=match tool{
Notes(s)=>("SELECT id || ' · ' || body FROM notes WHERE instr(fold,?)>0 ORDER BY id DESC LIMIT 30",s.to_lowercase()),
_=>("SELECT id || ' · ' || (due-unixepoch()) || ' с · ' || body FROM reminders WHERE ?='' ORDER BY due",String::new())
};
            let mut stmt = db.prepare(sql)?;
            let rows = stmt
                .query_map([term], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(if rows.is_empty() {
                "Нет записей.".into()
            } else {
                rows.join("\n")
            })
        }
        Cancel(id) => {
            if db.execute("DELETE FROM reminders WHERE id=?", [id])? != 1 {
                return Err("Таймер не найден".into());
            }
            Ok(format!("Таймер №{id} отменён"))
        }
        Note(body) => {
            let id = db.query_row(
                "INSERT INTO notes(body,fold) VALUES(?,?) RETURNING id",
                params![body, body.to_lowercase()],
                |r| r.get::<_, i64>(0),
            )?;
            Ok(format!("Сохранена заметка №{id}."))
        }
        ProjectFacts(arg) => {
            aurora_project_memory::init(db)?;
            aurora_project_memory::command(db, arg)
        }
        Memory(cmd, arg) => memory::run(db, cmd, arg).await,
    }
}

fn audit(db: &Connection, source: Source, tool: &str, status: &str) -> Result<()> {
    db.execute(
        "INSERT INTO events(kind) VALUES(?)",
        [format!("{source:?} {tool} {status}")],
    )?;
    db.execute(
        "DELETE FROM events WHERE id <= (SELECT max(id)-500 FROM events)",
        [],
    )?;
    Ok(())
}
struct Pending<'a> {
    db: &'a Connection,
    source: Source,
    name: &'static str,
    done: bool,
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = audit(self.db, self.source, self.name, "cancelled");
        }
    }
}
#[derive(Debug)]
pub struct ToolResult {
    pub name: &'static str,
    pub output: String,
}
async fn dispatch(db: &Connection, source: Source, tool: Tool<'_>) -> Result<ToolResult> {
    let (name, grant) = tool.schema();
    if source == Source::Speech {
        let flags = memory::get(db, "voice")?;
        let allowed = match grant {
            Grant::Public => true,
            Grant::Keyboard => false,
            Grant::Read => flags & 1 != 0,
            Grant::Write => flags & 2 != 0,
        };
        if !allowed {
            audit(db, source, name, "denied")?;
            return Err("Недоступно голосом в выбранном режиме".into());
        }
    }
    audit(db, source, name, "requested")?;
    let mut guard = Pending {
        db,
        source,
        name,
        done: false,
    };
    let timeout = if name == "semantic" { 46 } else { 3 };
    let result = tokio::time::timeout(Duration::from_secs(timeout), execute(db, tool)).await;
    guard.done = true;
    audit(
        db,
        source,
        name,
        match &result {
            Ok(Ok(_)) => "ok",
            Err(_) => "timeout",
            _ => "error",
        },
    )?;
    Ok(ToolResult {
        name,
        output: result??,
    })
}

pub async fn handle(db: &Connection, source: Source, q: &str) -> Result<Option<String>> {
    if process_summary::requested(q) {
        return Ok(Some("Сводка не собрана. Для разовой проверки открой «Локальные действия…» или введи /actions preview сводка процессов.".into()));
    }
    if let Some(plan) = q.strip_prefix("/plan ") {
        return Ok(Some(actions::legacy(db, source, plan).await?));
    }
    match parse(q) {
        Ok(Some(tool)) => Ok(Some(dispatch(db, source, tool).await?.output)),
        Ok(None) => Ok(None),
        Err(e) => {
            audit(
                db,
                source,
                "input",
                if source == Source::Speech {
                    "denied"
                } else {
                    "invalid"
                },
            )?;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Source::{Keyboard as K, Speech as S};
    fn new_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE notes(id INTEGER PRIMARY KEY,body TEXT,fold TEXT);
CREATE TABLE events(id INTEGER PRIMARY KEY AUTOINCREMENT,kind TEXT);
INSERT INTO notes VALUES(1,'Москва','москва');",
        )
        .unwrap();
        init(&db).unwrap();
        db
    }
    async fn ask(db: &Connection, q: &str) -> String {
        handle(db, K, q).await.unwrap().unwrap()
    }
    #[tokio::test]
    async fn migration_grants() {
        let db = new_db();
        init(&db).unwrap();
        assert!(ask(&db, "память").await.contains("Москва"));
        for q in [
            "память",
            "запомни чай",
            "/voice read CONFIRM",
            "/export CONFIRM",
            "/recall Москва",
            "запусти блокнот CONFIRM",
            "/folder CONFIRM",
            "плеер пауза CONFIRM",
        ] {
            assert!(handle(&db, S, q).await.is_err(), "{q}")
        }
        ask(&db, "/voice read CONFIRM").await;
        assert!(handle(&db, S, "память")
            .await
            .unwrap()
            .unwrap()
            .contains("Москва"));
        assert!(handle(&db, S, "запомни чай").await.is_err());
        ask(&db, "/voice write CONFIRM").await;
        assert!(handle(&db, S, "память").await.is_err());
        assert!(handle(&db, S, "запомни чай").await.is_ok());
        assert!(handle(&db, S, "запомни пароль 1234").await.is_err());
        ask(&db, "/voice safe").await;
        assert!(handle(&db, S, "запомни чай").await.is_err());
    }
    #[tokio::test]
    async fn memory_lifecycle() {
        let db = new_db();
        remember(&db, K, "тема", "тест").unwrap();
        assert_eq!(ask(&db, "/recall тема").await, "Нет совпадений");
        ask(&db, "/profile Цвет=зелёный").await;
        ask(&db, "/profile цвет=красный").await;
        assert!(ask(&db, "/recall цвет").await.contains("красный"));
        assert_eq!(ask(&db, "/recall зелёный").await, "Нет совпадений");
        assert!(context(&db, K, "цвет").unwrap().is_empty());
        ask(&db, "/context on").await;
        assert!(context(&db, K, "цвет").unwrap().contains("красный"));
        assert!(context(&db, S, "цвет").unwrap().is_empty());
        ask(&db, "/edit 1 синий").await;
        assert!(ask(&db, "/recall цвет").await.contains("синий"));
        assert!(handle(&db, K, "/delete 1").await.is_err());
        ask(&db, "/delete 1 CONFIRM").await;
        assert!(context(&db, K, "цвет").unwrap().is_empty());
        ask(&db, "/history 2").await;
        remember(&db, K, "тема", "тест").unwrap();
        remember(&db, S, "приватный", "тест").unwrap();
        let export = ask(&db, "/export CONFIRM").await;
        assert!(export.contains("тема") && !export.contains("приватный"));
        db.execute("UPDATE records SET stamp=0", []).unwrap();
        assert_eq!(ask(&db, "/recall тема").await, "Нет совпадений");
    }
    #[tokio::test]
    async fn timers() {
        let db = new_db();
        ask(&db, "таймер на 4 минуты").await;
        ask(&db, "напомни через 5 с перерыв").await;
        ask(&db, "/cancel 1").await;
        assert!(due(&db).unwrap().is_empty());
        db.execute("UPDATE reminders SET due=0", []).unwrap();
        assert_eq!(due(&db).unwrap(), ["перерыв"]);
        assert!(due(&db).unwrap().is_empty());
        for q in [
            "таймер 0 с",
            "таймер 25 ч",
            "таймер 60 с хвост",
            "напомни через 1 с",
        ] {
            assert!(handle(&db, K, q).await.is_err())
        }
    }
    #[tokio::test]
    async fn deny_unapproved_and_cancel() {
        let db = new_db();
        for q in [
            "запусти cmd CONFIRM",
            "запусти блокнот",
            "/window minimize",
            "/files",
            "/plan дата; запомни текст",
            "/plan дата; /export CONFIRM",
        ] {
            assert!(handle(&db, K, q).await.is_err())
        }
        assert!(ask(&db, "/plan дата; система").await.contains("ОЗУ"));
        let cancelled =
            tokio::time::timeout(Duration::from_millis(5), handle(&db, K, "нагрузка")).await;
        assert!(cancelled.is_err());
        let status: String = db
            .query_row(
                "SELECT kind FROM events ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(status.ends_with("cancelled"));
    }
    #[tokio::test]
    #[ignore = "Requires local Ollama nomic-embed-text:latest"]
    async fn embedded_recall() {
        let db = new_db();
        ask(&db, "/project flight=airplane pilot").await;
        ask(&db, "/profile fruit=apples").await;
        let output = ask(&db, "/semantic flying aircraft").await;
        assert!(output.lines().next().unwrap().contains("pilot"));
    }
}
