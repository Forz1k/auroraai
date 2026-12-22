//! User-created action plans. The engine is owned by one Assistant session;
//! IPC, models, documents and speech are not plan constructors or approvers.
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
    Timer(i64),
}

impl Step {
    fn parse(input: &str) -> Result<Self> {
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
                "Шаг не разрешён. Выбери дату, систему, нагрузку, сводку процессов или таймер на 5/25 минут.".into(),
            ),
        }
    }
    fn label(self) -> &'static str {
        match self {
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
            Self::Timer(_) | Self::ProcessSummary => return None,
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
        if list.last().is_some_and(|s| matches!(s, Step::Timer(_))) {
            return Err("Таймер разрешён только последним шагом".into());
        }
        let step = Step::parse(part.trim())?;
        if !reviewed && matches!(step, Step::Timer(_) | Step::ProcessSummary) {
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
        mut emit: impl FnMut(String) -> F,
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
                return run(db, &plan.steps, emit).await;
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
) -> Result<()> {
    audit(db, Source::Keyboard, "v6.plan", "start")?;
    let mut guard = Receipt {
        db,
        tag: format!("v6.run#{}", db.last_insert_rowid()),
        closed: false,
        active: None,
    };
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
            Err("Истекло время выполнения. Автоматического повтора не будет.".into())
        }
    }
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
        s.command(c, src, cmd, |p| {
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
            .command(&c, k, &args(&p), |line| ready(!line.starts_with("2/2")))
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
            .command(&c, k, &args(&p), |line| ready(!line.starts_with('✓')))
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
        let pending = s.command(&c, k, &a, |_| std::future::pending::<bool>());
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
            .command(&c, k, &args(&p), |_| std::future::pending::<bool>())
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
            .command(&c, Source::Keyboard, "preview дата", |_| ready(false))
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
