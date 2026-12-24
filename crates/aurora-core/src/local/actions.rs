//! User-created action plans. The engine is owned by one Assistant session;
//! IPC, models, documents and speech are not plan constructors or approvers.
use super::utility::{self, App, Handoff};
use super::{audit, execute, parse, Tool};
use crate::{Result, Source};
use rusqlite::{params, Connection};
use std::time::{Duration, Instant};

const MAX_STEPS: usize = 6;
const MAX_INPUT: usize = 384;
const PREVIEW_TTL: Duration = Duration::from_secs(120);
const RUN_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Clock,
    Date(i32),
    System,
    Cpu,
    ProcessSummary,
    Utility(App),
    Timer(i64),
}

impl Step {
    fn parse(input: &str) -> Result<Self> {
        if let Some((_, noun)) = input
            .split_once(' ')
            .filter(|(verb, _)| verb.to_lowercase() == "запусти")
        {
            let app=App::from_noun(noun).ok_or("Можно выбрать только Блокнот или Калькулятор, без аргументов и без CONFIRM в тексте шага.")?;
            return Ok(Self::Utility(app));
        }
        if super::process_summary::requested(input) {
            return Ok(Self::ProcessSummary);
        }
        match parse(input)? {
            Some(Tool::Clock) => Ok(Self::Clock),
            Some(Tool::Date(n)) => Ok(Self::Date(n)),
            Some(Tool::System) => Ok(Self::System),
            Some(Tool::Load) => Ok(Self::Cpu),
            Some(Tool::Timer(s @ (300 | 1500), "Таймер завершён")) => {
                Ok(Self::Timer(s))
            }
            _ => Err(
                "Шаг не разрешён. Выбери сведения, запуск Блокнота/Калькулятора или таймер на 5/25 минут.".into(),
            ),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Utility(App::Notepad) => "Передать Windows запрос на запуск Блокнота без файлов",
            Self::Utility(App::Calculator) => {
                "Передать Windows запрос на запуск Калькулятора без аргументов"
            }
            Self::Clock => "Местное время",
            Self::Date(0) => "Дата сегодня",
            Self::Date(-1) => "Дата вчера",
            Self::Date(_) => "Дата завтра",
            Self::System => "Загрузка памяти и доступные потоки CPU",
            Self::Cpu => "Текущая нагрузка CPU и память",
            Self::ProcessSummary => {
                "Системные счётчики процессов Windows и память только текущего процесса Aurora"
            }
            Self::Timer(300) => "Создать таймер Aurora на 5 минут",
            Self::Timer(_) => "Создать таймер Aurora на 25 минут",
        }
    }
    fn kind(self) -> &'static str {
        match self {
            Self::Utility(App::Notepad) => "notepad",
            Self::Utility(App::Calculator) => "calculator",
            Self::Clock => "clock",
            Self::Date(_) => "date",
            Self::System => "system",
            Self::Cpu => "cpu",
            Self::ProcessSummary => "process_summary",
            Self::Timer(_) => "timer",
        }
    }
    fn read_tool(self) -> Option<Tool<'static>> {
        Some(match self {
            Self::Clock => Tool::Clock,
            Self::Date(n) => Tool::Date(n),
            Self::System => Tool::System,
            Self::Cpu => Tool::Load,
            Self::Timer(_) | Self::ProcessSummary | Self::Utility(_) => return None,
        })
    }
}

/// All steps are validated before the first tool invocation. Both the legacy
/// read-only shortcut and the reviewed path use this same closed vocabulary.
fn steps(input: &str, reviewed: bool) -> Result<Vec<Step>> {
    if input.len() > MAX_INPUT || input.chars().any(|c| c.is_control()) {
        return Err("План превышает лимит или содержит управляющие символы".into());
    }
    let mut list = Vec::new();
    for part in input.split(';') {
        if list.len() == MAX_STEPS {
            return Err("Не больше шести шагов".into());
        }
        if list
            .last()
            .is_some_and(|s| matches!(s, Step::Timer(_) | Step::Utility(_)))
        {
            return Err(
                "Таймер или запуск программы разрешён только один раз и только последним шагом"
                    .into(),
            );
        }
        let step = Step::parse(part.trim())?;
        if !reviewed
            && matches!(
                step,
                Step::Timer(_) | Step::ProcessSummary | Step::Utility(_)
            )
        {
            return Err("Для этого шага нужен предпросмотр и подтверждение через /actions".into());
        }
        list.push(step);
    }
    Ok(list)
}

pub(super) async fn legacy(db: &Connection, source: Source, input: &str) -> Result<String> {
    if source != Source::Keyboard {
        return Err("Многошаговые планы доступны только с клавиатуры".into());
    }
    let mut output = Vec::new();
    for step in steps(input, false)? {
        let tool = step.read_tool().ok_or("Недопустимый шаг чтения")?;
        let row = super::dispatch(db, source, tool).await?;
        output.push(format!("{} · {}", row.name, row.output));
    }
    Ok(output.join("\n"))
}

#[derive(Clone, Debug)]
pub struct Preview {
    ticket: String,
    steps: Vec<Step>,
    expires: Instant,
}
impl Preview {
    pub fn valid_for(&self) -> Duration {
        self.expires.saturating_duration_since(Instant::now())
    }
    pub fn run_command(&self) -> String {
        format!("/actions run {} CONFIRM", self.ticket)
    }
    pub fn cancel_command(&self) -> String {
        format!("/actions cancel {}", self.ticket)
    }
    pub fn scope(&self) -> String {
        self.steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let effect = if matches!(s, Step::Timer(_)) {
                    "изменит только таймер Aurora"
                } else if matches!(s,Step::Utility(_)) {
                    "одна попытка открыть программу; окно не проверяется, закрывать её нужно вручную"
                } else {
                    "только чтение"
                };
                format!("{}. {} · {effect}", i + 1, s.label())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Default)]
pub(crate) struct Session {
    pending: Option<Preview>,
}

pub fn is_command(q: &str) -> bool {
    q.split_whitespace()
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("/actions"))
}
const HELP: &str = "/actions preview дата; нагрузка; таймер на 25 минут\nДо шести шагов. Для выполнения в этом же сеансе введи показанную команду. Для истории: /actions journal. Команды доступны только с клавиатуры.";

impl Session {
    pub(crate) fn preview(&self) -> Option<Preview> {
        self.pending
            .as_ref()
            .filter(|p| !p.valid_for().is_zero())
            .cloned()
    }
    fn checked(&mut self, ticket: &str) -> Result<&Preview> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.valid_for().is_zero())
        {
            self.pending = None;
        }
        self.pending
            .as_ref()
            .filter(|p| p.ticket == ticket)
            .ok_or_else(|| {
                "Нет такого действующего плана в этом сеансе. Сделай новый предпросмотр.".into()
            })
    }
    pub(crate) async fn command<F: std::future::Future<Output = bool>>(
        &mut self,
        db: &Connection,
        source: Source,
        input: &str,
        cancel: Option<&tokio_util::sync::CancellationToken>,
        emit: impl FnMut(String) -> F,
    ) -> Result<()> {
        self.command_with(db, source, input, emit, |app, until| {
            utility::launch(app, until, || cancel.is_some_and(|t| t.is_cancelled()))
        })
        .await
    }
    async fn command_with<F: std::future::Future<Output = bool>>(
        &mut self,
        db: &Connection,
        source: Source,
        input: &str,
        mut emit: impl FnMut(String) -> F,
        launcher: impl FnOnce(App, Instant) -> Handoff,
    ) -> Result<()> {
        if source != Source::Keyboard {
            audit(db, source, "v6.plan", "denied")?;
            return Err("Планы действий доступны только с клавиатуры".into());
        }
        let args = input.trim();
        let (verb, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let rest = rest.trim();
        let text = match verb {
            "" | "help" if rest.is_empty() => HELP.into(),
            "preview" => {
                // Invalidate even when the replacement proposal is invalid.
                self.pending = None;
                let list = steps(rest, true)?;
                let ticket = uuid::Uuid::new_v4().simple().to_string();
                let p = Preview {
                    ticket,
                    steps: list,
                    expires: Instant::now() + PREVIEW_TTL,
                };
                let out = format!(
                    "Предпросмотр · не выполнено. Действует 120 с в этом сеансе.\n{}\n{}\n{}",
                    p.scope(),
                    p.run_command(),
                    p.cancel_command()
                );
                audit(db, source, "v6.plan", "preview")?;
                if !emit(out).await {
                    return Err("Предпросмотр не доставлен".into());
                }
                self.pending = Some(p);
                return Ok(());
            }
            "cancel" => {
                self.checked(rest)?;
                self.pending = None;
                audit(db, source, "v6.plan", "revoked")?;
                "План отозван. Шаги не выполнялись.".into()
            }
            "run" => {
                let mut a = rest.split_whitespace();
                let ticket = a.next().ok_or("Нужен код текущего предпросмотра")?;
                if a.next() != Some("CONFIRM") || a.next().is_some() {
                    return Err("Требуется разовое подтверждение текущего плана".into());
                }
                self.checked(ticket)?;
                // A failed/cancelled run cannot be resumed or replayed with this ticket.
                let plan = self.pending.take().ok_or("План недоступен")?;
                return run(db, &plan.steps, emit, launcher).await;
            }
            "journal" if rest.is_empty() => {
                let mut q=db.prepare("SELECT kind FROM events WHERE kind LIKE 'Keyboard v6.%' ORDER BY id DESC LIMIT 25")?;
                let lines = q
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if lines.is_empty() {
                    "Пока нет выполненных действий.".into()
                } else {
                    lines.join("\n")
                }
            }
            _ => return Err(HELP.into()),
        };
        if !emit(text).await {
            return Err("Отменено".into());
        }
        Ok(())
    }
}

struct Receipt<'a> {
    db: &'a Connection,
    tag: String,
    closed: bool,
    active: Option<(usize, &'static str)>,
}
impl Receipt<'_> {
    fn record(&self, step: usize, code: &'static str, state: &'static str) -> Result<()> {
        audit(
            self.db,
            Source::Keyboard,
            &format!("{}.{step}.{code}", self.tag),
            state,
        )
    }
    fn finish(&mut self, state: &'static str) -> Result<()> {
        if let Some((step, code)) = self.active.take() {
            self.record(step, code, state)?;
        }
        audit(self.db, Source::Keyboard, &self.tag, state)?;
        self.closed = true;
        Ok(())
    }
}
impl Drop for Receipt<'_> {
    fn drop(&mut self) {
        if !self.closed {
            if let Some((step, code)) = self.active {
                let _ = self.record(step, code, "interrupted");
            }
            let _ = audit(self.db, Source::Keyboard, &self.tag, "interrupted");
        }
    }
}

async fn run<F: std::future::Future<Output = bool>>(
    db: &Connection,
    list: &[Step],
    mut emit: impl FnMut(String) -> F,
    launcher: impl FnOnce(App, Instant) -> Handoff,
) -> Result<()> {
    audit(db, Source::Keyboard, "v6.plan", "start")?;
    let mut guard = Receipt {
        db,
        tag: format!("v6.run#{}", db.last_insert_rowid()),
        closed: false,
        active: None,
    };
    let mut launcher = Some(launcher);
    let until = Instant::now() + RUN_LIMIT;
    let outcome = tokio::time::timeout(RUN_LIMIT, async {
        for (i, &step) in list.iter().enumerate() {
            let idx = i + 1;
            guard.record(idx, step.kind(), "begin")?;
            guard.active = Some((idx, step.kind()));
            if !emit(format!("{idx}/{} · {}…\n", list.len(), step.label())).await {
                return Err("Отменено до шага".into());
            }
            tokio::task::yield_now().await;
            if Instant::now() >= until {
                return Err("Истекло время выполнения".into());
            }
            if let Step::Utility(app)=step {
                // Invariants are rechecked at the effect boundary, independent of the UI.
                if idx!=list.len() {return Err("Запуск допустим только последним шагом".into());}
                let launch=launcher.take().ok_or("Повтор запуска запрещён")?;
                let outcome=handoff(&mut guard,idx,app,until,launch,Instant::now)?;
                if !emit(format!("{}\n",outcome.details())).await {
                    return Err("Доставка результата прервана; проверь журнал. Не повторяй запуск автоматически.".into());
                }
                return Ok(());
            }
            let verified = match step {
                Step::Timer(secs) => plan_timer(db, &mut guard, idx, secs, until),
                _ => {
                    let result = if step == Step::ProcessSummary {
                        super::process_summary::snapshot()
                    } else {
                        execute(db, step.read_tool().ok_or("Недопустимый шаг")?).await
                    };
                    // A synchronous OS provider can return after the cooperative deadline.
                    // Do not mark the late read observed or proceed to a following timer.
                    if Instant::now() >= until {
                        guard.finish("timeout")?;
                        return Err("Истекло время чтения. Следующие шаги не выполнены.".into());
                    }
                    match result {
                        Ok(data) => {
                            guard.record(idx, step.kind(), "observed")?;
                            Ok(data)
                        }
                        Err(e) => Err(e),
                    }
                }
            };
            let output = match verified {
                Ok(data) => data,
                Err(e) => {
                    guard.record(idx, step.kind(), "failed")?;
                    guard.active = None;
                    return Err(e);
                }
            };
            guard.active = None;
            if idx == list.len() && !guard.closed {
                // No retries or more actions remain; completion is independent of
                // whether the last display update can be delivered to the caller.
                guard.finish("complete")?;
            }
            if !emit(format!("✓ {output}\n")).await {
                return Err("Доставка результата прервана; проверь журнал".into());
            }
        }
        Result::<()>::Ok(())
    })
    .await;
    match outcome {
        Ok(result) => {
            if result.is_err() && !guard.closed {
                guard.finish("stopped")?;
            }
            result
        }
        Err(_) => {
            if !guard.closed {
                guard.finish("timeout")?;
            }
            Err("Истекло время выполнения. Проверь журнал: уже переданную попытку нельзя отменить. Автоматического повтора не будет.".into())
        }
    }
}
// Windows process creation cannot take part in an SQLite transaction.
// Commit intent first. A crash or failed post-handoff write leaves an explicitly
// ambiguous marker, never a reusable ticket or an automatic retry.
fn handoff(
    rec: &mut Receipt<'_>,
    idx: usize,
    app: App,
    until: Instant,
    launch: impl FnOnce(App, Instant) -> Handoff,
    now: impl Fn() -> Instant,
) -> Result<Handoff> {
    let tag = Step::Utility(app).kind();
    if now() >= until {
        rec.finish("timeout")?;
        return Err("Срок истёк до передачи Windows.".into());
    }
    rec.record(idx, tag, "handoff_intent")?;
    // Once intent is durable the generic cancellation guard must not overwrite
    // uncertainty with a misleading stopped/no-effect status.
    rec.active = None;
    rec.closed = true;
    let state = if now() >= until {
        Handoff::BeforeDeadlineExpired
    } else {
        launch(app, until)
    };
    let late = now() >= until;
    let final_code = match state {
        Handoff::Created(_) if late => "partial_late",
        v if v.accepted() => "handoff_complete_window_unverified",
        Handoff::Created(_) => "partial",
        Handoff::BeforeDeadlineExpired => "timeout_before_launch",
        Handoff::CreateUnconfirmed => "creation_unconfirmed",
        _ => "not_started",
    };
    let write = (|| -> Result<()> {
        let tx = rec.db.unchecked_transaction()?;
        rec.record(idx, tag, state.code())?;
        audit(&tx, Source::Keyboard, &rec.tag, final_code)?;
        tx.commit()?;
        Ok(())
    })();
    if write.is_err() {
        return Err(format!("{} Конечная квитанция не сохранена. Проверь приложение вручную; повторного запуска не будет.",state.details()).into());
    }
    if late && matches!(state, Handoff::Created(_)) {
        return Err(format!(
            "{} Получен поздний результат; запуск не отменён.",
            state.details()
        )
        .into());
    }
    if !state.accepted() {
        return Err(state.details().into());
    }
    Ok(state)
}
fn plan_timer(
    db: &Connection,
    rec: &mut Receipt<'_>,
    idx: usize,
    secs: i64,
    until: Instant,
) -> Result<String> {
    if !matches!(secs, 300 | 1500) {
        return Err("Длительность не разрешена".into());
    }
    let tx = db.unchecked_transaction()?;
    // Reuse the production quota and insert helper; no user-supplied body.
    let (id, due) = super::insert_timer(&tx, secs, "Таймер завершён")?;
    let verified: i64 = tx.query_row(
        "SELECT count(*) FROM reminders WHERE id=? AND due=? AND body='Таймер завершён'",
        params![id, due],
        |r| r.get(0),
    )?;
    if verified != 1 || Instant::now() >= until {
        return Err("Таймер не прошёл проверку или истёк срок; запись отменена".into());
    }
    // Timer and receipt commit, or roll back, together. rec.db == tx's connection.
    rec.record(idx, "timer", "committed")?;
    audit(db, Source::Keyboard, &rec.tag, "complete")?;
    if Instant::now() >= until {
        return Err("Истекло время выполнения; таймер отменён".into());
    }
    tx.commit()?;
    rec.closed = true;
    Ok(format!(
        "Подтверждён таймер №{id} на {} мин. Отмена: /cancel {id}",
        secs / 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;
    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT);
CREATE TABLE reminders(id INTEGER PRIMARY KEY AUTOINCREMENT,due INTEGER NOT NULL,body TEXT NOT NULL);").unwrap();
        c
    }
    fn count(c: &Connection) -> i64 {
        c.query_row("SELECT count(*) FROM reminders", [], |r| r.get(0))
            .unwrap()
    }
    async fn call(s: &mut Session, c: &Connection, src: Source, cmd: &str) -> Result<String> {
        let mut out = String::new();
        s.command(c, src, cmd, None, |p| {
            out.push_str(&p);
            ready(true)
        })
        .await?;
        Ok(out)
    }
    async fn draft(s: &mut Session, c: &Connection, input: &str) -> Preview {
        call(s, c, Source::Keyboard, &format!("preview {input}"))
            .await
            .unwrap();
        s.preview().unwrap()
    }
    fn args(p: &Preview) -> String {
        p.run_command().strip_prefix("/actions ").unwrap().into()
    }

    #[tokio::test]
    async fn exact_scope_one_shot_wrong_session_replay_and_privacy() {
        let db = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        let old = draft(&mut s, &db, "дата; таймер на 5 минут").await;
        let second = draft(&mut s, &db, "дата; таймер на 25 минут").await;
        assert!(second.scope().contains("25 минут") && !second.scope().contains("5 минут\n"));
        assert_ne!(old.ticket, second.ticket);
        for bad in [
            args(&old),
            format!("{}; дата", args(&second)),
            format!("run {}", second.ticket),
        ] {
            assert!(call(&mut s, &db, k, &bad).await.is_err());
        }
        assert!(call(&mut Session::default(), &db, k, &args(&second))
            .await
            .is_err());
        assert!(call(&mut s, &db, Source::Speech, &args(&second))
            .await
            .is_err());
        assert_eq!(count(&db), 0);
        let done = call(&mut s, &db, k, &args(&second)).await.unwrap();
        assert!(done.contains("1/2") && done.contains("2/2") && done.contains("/cancel 1"));
        assert_eq!(count(&db), 1);
        let (due, body): (i64, String) = db
            .query_row("SELECT due-unixepoch(),body FROM reminders", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert!((1495..=1500).contains(&due) && body == "Таймер завершён");
        assert!(call(&mut s, &db, k, &args(&second)).await.is_err());
        let journal = call(&mut s, &db, k, "journal").await.unwrap();
        assert!(
            journal.contains(".1.date observed")
                && journal.contains(".2.timer committed")
                && journal.contains("complete")
        );
        for private in [
            old.ticket.as_str(),
            second.ticket.as_str(),
            "таймер на 25",
            "Таймер завершён",
        ] {
            assert!(!journal.contains(private));
        }
    }

    #[tokio::test]
    async fn summary_has_no_arguments_and_no_read_before_confirmation() {
        let c = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        for q in [
            "сводка процессов 123",
            "process-summary --pid=123",
            "process-summary all",
            "сводка процессов; /open x CONFIRM",
        ] {
            assert!(call(&mut s, &c, k, &format!("preview {q}")).await.is_err());
            assert!(s.preview().is_none());
        }
        let p = draft(&mut s, &c, "process-summary").await;
        assert!(p.scope().contains("Windows") && p.scope().contains("только чтение"));
        call(&mut s, &c, k, &format!("cancel {}", p.ticket))
            .await
            .unwrap();
        assert!(call(&mut s, &c, k, &args(&p)).await.is_err());
        let j = call(&mut s, &c, k, "journal").await.unwrap();
        assert!(!j.contains("process_summary begin") && !j.contains("observed"));
    }
    #[tokio::test]
    async fn one_review_one_attempt_closed_scope_speech_cancel_replay() {
        use super::utility::Observed;
        use std::cell::Cell;
        let c = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        for q in [
            "запусти cmd",
            "запусти calc.exe",
            "запусти блокнот x.txt",
            "запусти калькулятор CONFIRM",
            "запусти блокнот; дата",
            "таймер на 5 минут; запусти блокнот",
            "запусти блокнот; таймер на 5 минут",
            "запусти калькулятор; запусти блокнот",
            "/open fixture.txt CONFIRM",
        ] {
            assert!(s
                .command_with(
                    &c,
                    k,
                    &format!("preview {q}"),
                    |_| ready(true),
                    |_, _| panic!("preview called launcher")
                )
                .await
                .is_err());
        }
        let count = Cell::new(0);
        let fake = |app, _| {
            assert_eq!(app, App::Calculator);
            count.set(count.get() + 1);
            Handoff::Created(Observed::Running)
        };
        let p = draft(&mut s, &c, "дата; запусти калькулятор").await;
        assert!(p.scope().contains("окно не проверяется"));
        let cmd = args(&p);
        assert!(s
            .command_with(&c, Source::Speech, &cmd, |_| ready(true), fake)
            .await
            .is_err());
        assert_eq!(count.get(), 0);
        let mut output = String::new();
        s.command_with(
            &c,
            k,
            &cmd,
            |part| {
                output.push_str(&part);
                ready(true)
            },
            fake,
        )
        .await
        .unwrap();
        assert_eq!(count.get(), 1);
        assert!(output.contains("Наличие окна не проверялось"));
        assert!(s
            .command_with(&c, k, &cmd, |_| ready(true), fake)
            .await
            .is_err());
        assert_eq!(count.get(), 1);
        let j = call(&mut s, &c, k, "journal").await.unwrap();
        assert_eq!(j.matches("handoff_intent").count(), 1);
        assert!(
            j.contains(".2.calculator created_running")
                && j.contains("handoff_complete_window_unverified")
        );
        for x in ["PID", ".exe", p.ticket.as_str(), "System32"] {
            assert!(!j.contains(x));
        }
        let n = draft(&mut s, &c, "запусти блокнот").await;
        assert!(s
            .command_with(
                &c,
                k,
                &args(&n),
                |_| ready(false),
                |_, _| panic!("cancelled launch")
            )
            .await
            .is_err());
    }
    #[tokio::test]
    async fn immediate_failure_unknown_and_zero_handoff_are_not_window_success() {
        use super::utility::Observed;
        for (outcome, accepted, status) in [
            (Handoff::DeniedToken, false, "not_started"),
            (Handoff::UnavailablePath, false, "not_started"),
            (
                Handoff::BeforeDeadlineExpired,
                false,
                "timeout_before_launch",
            ),
            (Handoff::CreateUnconfirmed, false, "creation_unconfirmed"),
            (Handoff::Created(Observed::ExitedError), false, "partial"),
            (
                Handoff::Created(Observed::UnknownAfterSpawn),
                false,
                "partial",
            ),
            (
                Handoff::Created(Observed::ExitedOk),
                true,
                "handoff_complete_window_unverified",
            ),
        ] {
            let c = db();
            let mut s = Session::default();
            let k = Source::Keyboard;
            let p = draft(&mut s, &c, "запусти блокнот").await;
            let mut shown = String::new();
            let r = s
                .command_with(
                    &c,
                    k,
                    &args(&p),
                    |v| {
                        shown.push_str(&v);
                        ready(true)
                    },
                    |a, _| {
                        assert_eq!(a, App::Notepad);
                        outcome
                    },
                )
                .await;
            assert_eq!(r.is_ok(), accepted);
            assert!(s.preview().is_none());
            let j = call(&mut s, &c, k, "journal").await.unwrap();
            assert!(j.contains(outcome.code()) && j.lines().any(|line| line.ends_with(status)));
            if accepted {
                assert!(shown.contains("кодом 0") && shown.contains("Наличие окна не проверялось"));
            }
        }
    }
    #[tokio::test]
    async fn audit_failure_before_and_after_external_call_does_not_duplicate() {
        use super::utility::Observed;
        use std::cell::Cell;
        for (event, expected) in [
            ("handoff_intent", 0),
            ("created_running", 1),
            ("handoff_complete_window_unverified", 1),
        ] {
            let c = db();
            let mut s = Session::default();
            let k = Source::Keyboard;
            c.execute_batch(&format!("CREATE TRIGGER reject BEFORE INSERT ON events WHEN new.kind LIKE '% {event}' BEGIN SELECT RAISE(FAIL,'fixture'); END;")).unwrap();
            let p = draft(&mut s, &c, "запусти блокнот").await;
            let calls = Cell::new(0);
            let fake = |_, _| {
                calls.set(calls.get() + 1);
                Handoff::Created(Observed::Running)
            };
            let err = s
                .command_with(&c, k, &args(&p), |_| ready(true), fake)
                .await
                .unwrap_err();
            assert_eq!(calls.get(), expected);
            assert!(s
                .command_with(&c, k, &args(&p), |_| ready(true), fake)
                .await
                .is_err());
            assert_eq!(calls.get(), expected);
            let j = call(&mut s, &c, k, "journal").await.unwrap();
            if expected == 1 {
                assert!(err.to_string().contains("Конечная квитанция не сохранена"));
                assert!(
                    j.contains("handoff_intent")
                        && !j.contains("stopped")
                        && !j.contains("created_running")
                );
            }
        }
    }
    #[test]
    fn deterministic_deadlines_preserve_known_late_spawn_and_deny_early_expiry() {
        use super::utility::Observed;
        use std::cell::Cell;
        let c = db();
        let start = Instant::now();
        let limit = start + Duration::from_secs(5);
        let mut g = Receipt {
            db: &c,
            tag: "v6.run#1".into(),
            closed: false,
            active: Some((1, "notepad")),
        };
        assert!(handoff(
            &mut g,
            1,
            App::Notepad,
            limit,
            |_, _| panic!("deadline passed"),
            || limit
        )
        .is_err());
        let stale = Cell::new(false);
        let mut h = Receipt {
            db: &c,
            tag: "v6.run#2".into(),
            closed: false,
            active: Some((1, "notepad")),
        };
        let late = handoff(
            &mut h,
            1,
            App::Notepad,
            limit,
            |_, _| {
                stale.set(true);
                Handoff::Created(Observed::Running)
            },
            || if stale.get() { limit } else { start },
        )
        .unwrap_err();
        assert!(late.to_string().contains("запуск не отменён") && h.closed);
        let n:i64=c.query_row("SELECT count(*) FROM events WHERE kind LIKE '%created_running' OR kind LIKE '%partial_late'",[],|r|r.get(0)).unwrap();
        assert_eq!(n, 2);
    }
    #[tokio::test]
    async fn revoked_desktop_job_token_blocks_even_after_preview_before_os_handoff() {
        let c = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        let p = draft(&mut s, &c, "запусти блокнот").await;
        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        let err = s
            .command(&c, k, &args(&p), Some(&token), |_| ready(true))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("до передачи Windows"));
        assert!(call(&mut s, &c, k, "journal")
            .await
            .unwrap()
            .contains(".1.notepad not_started_cancelled"));
        assert!(s.preview().is_none());
    }
    #[tokio::test]
    async fn bounded_preview_validates_every_step_then_expiry_revocation() {
        let db = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        for q in [
            "дата; /work list secret",
            "дата; запусти блокнот CONFIRM",
            "дата; /files x",
            "таймер на 10 минут",
            "таймер на 5 минут; дата",
            "таймер на 5 минут; таймер на 5 минут",
            "дата;;система",
            "",
            "дата;дата;дата;дата;дата;дата;дата",
            "дата;\nсистема",
        ] {
            assert!(call(&mut s, &db, k, &format!("preview {q}")).await.is_err());
            assert!(s.preview().is_none());
        }
        assert!(
            call(&mut s, &db, k, &format!("preview {}", "а".repeat(220)))
                .await
                .is_err()
        );
        let p = draft(&mut s, &db, "время;сегодня;вчера;завтра;система;нагрузка").await;
        assert_eq!(p.steps.len(), 6);
        call(&mut s, &db, k, &format!("cancel {}", p.ticket))
            .await
            .unwrap();
        assert!(call(&mut s, &db, k, &args(&p)).await.is_err());
        let p = draft(&mut s, &db, "дата").await;
        s.pending.as_mut().unwrap().expires = Instant::now();
        assert!(s.preview().is_none() && call(&mut s, &db, k, &args(&p)).await.is_err());
        let p = draft(&mut s, &db, "дата").await;
        assert!(call(&mut s, &db, k, "preview /anything").await.is_err());
        assert!(call(&mut s, &db, k, &args(&p)).await.is_err());
    }
    #[tokio::test]
    async fn cancelled_emitter_never_commits_or_replays_and_keeps_observed_steps() {
        let c = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        let p = draft(&mut s, &c, "дата; таймер на 5 минут").await;
        let r = s
            .command(&c, k, &args(&p), None, |line| {
                ready(!line.starts_with("2/2"))
            })
            .await;
        assert!(r.is_err() && s.preview().is_none());
        assert_eq!(count(&c), 0);
        let j = call(&mut s, &c, k, "journal").await.unwrap();
        assert!(
            j.contains(".1.date observed")
                && j.contains(".2.timer stopped")
                && !j.contains("committed")
        );
        assert!(call(&mut s, &c, k, &args(&p)).await.is_err());
    }
    #[tokio::test]
    async fn wrong_readback_or_failed_audit_rolls_back_timer() {
        for trigger in [
            "CREATE TRIGGER wrong AFTER INSERT ON reminders BEGIN UPDATE reminders SET body='changed' WHERE id=new.id; END;",
            "CREATE TRIGGER no_receipt BEFORE INSERT ON events WHEN new.kind LIKE '%timer committed' BEGIN SELECT RAISE(FAIL,'fixture'); END;",
            "CREATE TRIGGER no_finish BEFORE INSERT ON events WHEN new.kind LIKE '% complete' BEGIN SELECT RAISE(FAIL,'fixture'); END;",
        ] {
            let c=db(); c.execute_batch(trigger).unwrap();
            let mut s=Session::default(); let p=draft(&mut s,&c,"таймер на 5 минут").await;
            assert!(call(&mut s,&c,Source::Keyboard,&args(&p)).await.is_err());
            assert_eq!(count(&c),0);
            let j=call(&mut s,&c,Source::Keyboard,"journal").await.unwrap();
            assert!(j.contains("timer failed") && !j.contains("timer committed") && !j.contains("complete"));
        }
    }
    #[tokio::test]
    async fn quota_and_failed_delivery_are_not_duplicate_effects() {
        let c = db();
        let k = Source::Keyboard;
        let mut s = Session::default();
        for _ in 0..64 {
            super::super::insert_timer(&c, 300, "fixture").unwrap();
        }
        let p = draft(&mut s, &c, "дата; таймер на 5 минут").await;
        assert!(call(&mut s, &c, k, &args(&p)).await.is_err());
        assert_eq!(count(&c), 64);
        c.execute("DELETE FROM reminders", []).unwrap();
        let p = draft(&mut s, &c, "таймер на 5 минут").await;
        assert!(s
            .command(&c, k, &args(&p), None, |line| ready(!line.starts_with('✓')))
            .await
            .is_err());
        assert_eq!(count(&c), 1);
        assert!(call(&mut s, &c, k, &args(&p)).await.is_err());
        assert!(call(&mut s, &c, k, "journal")
            .await
            .unwrap()
            .contains("timer committed"));
    }
    #[tokio::test]
    async fn drop_during_progress_before_mutation_revokes_ticket() {
        let c = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        let p = draft(&mut s, &c, "таймер на 5 минут").await;
        let a = args(&p);
        let pending = s.command(&c, k, &a, None, |_| std::future::pending::<bool>());
        assert!(tokio::time::timeout(Duration::from_millis(10), pending)
            .await
            .is_err());
        assert_eq!(count(&c), 0);
        assert!(s.preview().is_none());
        let j = call(&mut s, &c, k, "journal").await.unwrap();
        assert!(j.contains("timer interrupted") && !j.contains("committed"));
    }
    #[tokio::test]
    async fn overall_deadline_with_stalled_sink_is_a_timeout_not_success() {
        let c = db();
        let mut s = Session::default();
        let k = Source::Keyboard;
        let p = draft(&mut s, &c, "таймер на 5 минут").await;
        let out = s
            .command(&c, k, &args(&p), None, |_| std::future::pending::<bool>())
            .await;
        assert!(out.is_err());
        assert_eq!(count(&c), 0);
        let j = call(&mut s, &c, k, "journal").await.unwrap();
        assert!(j.contains("timer timeout") && !j.contains("complete"));
    }
    #[tokio::test]
    async fn undelivered_preview_denies_execution_and_no_audit_keeps_store_unchanged() {
        let c = db();
        let mut s = Session::default();
        assert!(s
            .command(&c, Source::Keyboard, "preview дата", None, |_| ready(
                false
            ))
            .await
            .is_err());
        assert!(s.preview().is_none());
        c.execute("DROP TABLE events", []).unwrap();
        assert!(
            call(&mut s, &c, Source::Keyboard, "preview таймер на 5 минут")
                .await
                .is_err()
        );
        assert!(s.preview().is_none() && count(&c) == 0);
    }
}
