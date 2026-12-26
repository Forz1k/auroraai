//! Separate registration DB: not notes, history, diagnostics or memory exports.
use super::{runtime::Profile, Result, Source};
use aurora_intelligence::{
    auth,
    plan::{self, Model},
    vault, Choice, Session,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::time::Duration;
#[derive(Clone, Default)]
pub struct Info {
    pub registration: Option<String>,
    pub label: String,
    pub models: Vec<Model>,
    pub catalog_matches_registration: bool,
    pub limited: bool,
    pub accounts: Vec<(String, String)>,
}
impl std::fmt::Debug for Info {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Info")
            .field("has_registration", &self.registration.is_some())
            .field("model_count", &self.models.len())
            .field("limited", &self.limited)
            .finish_non_exhaustive()
    }
}
pub struct Store {
    db: Connection,
    models: Vec<Model>,
    catalog_id: Option<String>,
    history: plan::CloudConversation,
    known: Vec<(String, String)>,
}
impl Store {
    pub fn new(db: Connection) -> Result<Self> {
        db.busy_timeout(Duration::from_millis(100))?;
        db.execute_batch("PRAGMA secure_delete=ON;
 CREATE TABLE IF NOT EXISTS host (one INTEGER PRIMARY KEY CHECK(one=1),id TEXT NOT NULL,active TEXT);
 CREATE TABLE IF NOT EXISTS accounts (id TEXT PRIMARY KEY, credential BLOB NOT NULL, limited INTEGER NOT NULL DEFAULT 0, pending INTEGER NOT NULL DEFAULT 0, rev INTEGER NOT NULL DEFAULT 0);")?;
        db.execute(
            "INSERT OR IGNORE INTO host(one,id) VALUES(1,?)",
            [format!("urn:uuid:{}", uuid::Uuid::new_v4())],
        )?;
        Ok(Self {
            db,
            models: vec![],
            catalog_id: None,
            history: Default::default(),
            known: vec![],
        })
    }
    fn selected(db: &Connection) -> Result<Option<(Session, bool)>> {
        let row=db.query_row("SELECT a.id,a.credential,a.limited FROM accounts a JOIN host h ON h.active=a.id WHERE h.one=1",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,bool>(2)?))).optional()?;
        row.map(|(id, b, limited)| {
            let s = vault::load(&b)?;
            if id != s.client_id {
                return Err("Несовпадение ID регистрации".into());
            }
            Ok((s, limited))
        })
        .transpose()
    }
    fn persist(db: &Connection, s: &Session) -> Result<()> {
        db.execute("INSERT INTO accounts(id,credential) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET credential=excluded.credential, pending=0,rev=rev+1",params![s.client_id,vault::save(s)?])?;
        Ok(())
    }
    pub fn info(&self) -> Result<Info> {
        let Some((s, limited)) = Self::selected(&self.db)? else {
            return Ok(Info {
                label: "ChatGPT не подключён".into(),
                ..Default::default()
            });
        };
        let pending: bool = self.db.query_row(
            "SELECT pending FROM accounts WHERE id=?",
            [&s.client_id],
            |r| r.get(0),
        )?;
        let status = if pending {
            "Предыдущее обновление не завершено: войдите повторно"
        } else if !s.signed_in() {
            "требуется вход"
        } else if limited {
            "пауза после лимита"
        } else if s.can_infer() {
            "разрешение плана выдано"
        } else {
            "только вход, план недоступен"
        };
        let catalog_matches_registration =
            self.catalog_id.as_deref() == Some(&s.client_id) && s.signed_in();
        Ok(Info {
            registration: Some(s.client_id.clone()),
            catalog_matches_registration,
            models: if catalog_matches_registration {
                self.models.clone()
            } else {
                vec![]
            },
            label: format!(
                "{} · {status}",
                s.email.as_deref().unwrap_or("Аккаунт ChatGPT")
            ),
            limited,
            accounts: self.known.clone(),
        })
    }
    // Short exclusive lease serializes rotating refresh across CLI/Desktop.
    async fn ready(&mut self, expected: Option<&str>) -> Result<(Session, i64)> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut s, limited) = Self::selected(&tx)?.ok_or("ChatGPT не подключён")?;
        if expected.is_some_and(|id| id != s.client_id) {
            return Err("Аккаунт изменился: выберите модель снова".into());
        }
        if limited {
            return Err(plan::LIMIT.into());
        }
        if !s.signed_in() || !s.can_infer() {
            return Err("Нет разрешения на использование плана".into());
        }
        let (pending, revision): (bool, i64) = tx.query_row(
            "SELECT pending,rev FROM accounts WHERE id=?",
            [&s.client_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if pending {
            return Err("Предыдущая ротация не подтверждена; требуется повторный вход".into());
        }
        let now = aurora_intelligence::now()?;
        if s.expires_at <= now + 30 && now >= s.earliest_refresh {
            // Write intent before network. A lost transport or cancellation must
            // never result in another exchange using the same rotating token.
            tx.execute(
                "UPDATE accounts SET pending=1,rev=rev+1 WHERE id=?",
                [&s.client_id],
            )?;
            tx.commit()?;
            s = auth::refresh(&s).await?;
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM accounts JOIN host ON accounts.id=host.active WHERE accounts.id=?1 AND accounts.rev=?2 AND accounts.pending=1)",params![s.client_id,revision+1],|r|r.get(0))?;
            if !valid {
                return Err("Регистрация изменилась во время обновления".into());
            }
            Self::persist(&tx, &s)?;
            tx.commit()?;
            return Ok((s, revision + 2));
        } else {
            tx.commit()?;
        }
        Ok((s, revision))
    }
    fn check_rev(&self, s: &Session, rev: i64) -> Result<()> {
        let current:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM accounts a JOIN host h ON h.active=a.id WHERE a.id=? AND a.rev=? AND a.pending=0 AND a.limited=0)",params![s.client_id,rev],|r|r.get(0))?;
        if !current {
            return Err("Состояние аккаунта изменилось; запрос остановлен".into());
        }
        Ok(())
    }
    pub async fn control(&mut self, src: Source, profile: Profile, cmd: &str) -> Result<String> {
        if src != Source::Keyboard {
            return Err("Настройки ChatGPT доступны только с клавиатуры".into());
        }
        match cmd {
            "status" | "" => Ok(self.info()?.label),
            "accounts" => {
                let mut stmt = self
                    .db
                    .prepare("SELECT id,credential FROM accounts ORDER BY rowid LIMIT 32")?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                self.known = rows
                    .into_iter()
                    .map(|(id, b)| {
                        let s = vault::load(&b)?;
                        if id != s.client_id {
                            return Err("Несовпадение ID регистрации".into());
                        }
                        Ok((
                            id,
                            s.email.clone().unwrap_or_else(|| "Аккаунт ChatGPT".into()),
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(if self.known.is_empty() {
                    "Сохранённых регистраций нет".into()
                } else {
                    self.known
                        .iter()
                        .map(|(id, name)| format!("{name} · {id}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            name if name.starts_with("switch ") => {
                let id = &name[7..];
                let exists: bool = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?)",
                    [id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err("Сохранённая регистрация не найдена".into());
                }
                self.db
                    .execute("UPDATE host SET active=? WHERE one=1", [id])?;
                self.history.reset();
                self.catalog_id = None;
                self.models.clear();
                Ok(self.info()?.label)
            }
            "clear" => {
                self.history.reset();
                Ok("Облачный контекст в памяти очищен.".into())
            }
            "login" | "add" | "models" if !profile.limits().llm => {
                Err("Сетевое действие отключено в этом профиле".into())
            }
            "login" | "add" => {
                if !cfg!(windows) {
                    return Err("Вход в системном браузере требует Windows".into());
                }
                let host: String =
                    self.db
                        .query_row("SELECT id FROM host WHERE one=1", [], |r| r.get(0))?;
                let prior = if cmd == "add" {
                    None
                } else {
                    Self::selected(&self.db)?.map(|(s, _)| s)
                };
                let marker = |db: &Connection| {
                    db.query_row("SELECT active, (SELECT count(*)+coalesce(sum(rev),0) FROM accounts) FROM host WHERE one=1",[],|r|Ok((r.get::<_,Option<String>>(0)?,r.get::<_,i64>(1)?)))
                };
                let previous = marker(&self.db)?;
                let s = auth::signin(&host, prior.as_ref(), vault::open_browser).await?;
                let tx = self
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                if marker(&tx)? != previous {
                    return Err(
                        "Настройки изменились во время входа; более новая сессия сохранена".into(),
                    );
                }
                // A known client registration must never change identity, even through Add.
                let old = tx
                    .query_row(
                        "SELECT credential FROM accounts WHERE id=?",
                        [&s.client_id],
                        |r| r.get::<_, Vec<u8>>(0),
                    )
                    .optional()?;
                if let Some(b) = old.as_ref() {
                    if vault::load(b)?.subject != s.subject {
                        return Err("ID регистрации принадлежит другому аккаунту".into());
                    }
                }
                if old.is_none()
                    && tx.query_row("SELECT count(*) FROM accounts", [], |r| r.get::<_, i64>(0))?
                        >= 32
                {
                    return Err("Достигнут лимит сохранённых регистраций".into());
                }
                Self::persist(&tx, &s)?;
                tx.execute("UPDATE host SET active=? WHERE one=1", [&s.client_id])?;
                tx.commit()?;
                self.catalog_id = None;
                self.models.clear();
                self.history.reset();
                Ok(self.info()?.label)
            }
            "models" => {
                let (s, rev) = self.ready(None).await?;
                self.check_rev(&s, rev)?;
                let models = plan::models(&s).await;
                self.limit(&s, rev, &models)?;
                if models.is_ok() {
                    self.check_rev(&s, rev)?;
                }
                self.models = models?;
                self.catalog_id = Some(s.client_id.clone());
                Ok(if self.models.is_empty() {
                    "В каталоге нет доступных для отображения моделей".into()
                } else {
                    self.models
                        .iter()
                        .map(|m| format!("{} · {}", m.slug, m.display_name))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            "resume CONFIRM" => {
                self.db.execute(
                    "UPDATE accounts SET limited=0 WHERE id=(SELECT active FROM host WHERE one=1)",
                    [],
                )?;
                Ok("Автоматических запросов не было. Следующую отправку выбираешь ты.".into())
            }
            "logout CONFIRM" => {
                let tx = self
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let (s, _) = Self::selected(&tx)?.ok_or("Нет активного аккаунта")?;
                let mut clear = s.clone();
                clear.forget_tokens();
                Self::persist(&tx, &clear)?;
                tx.commit()?;
                self.models.clear();
                self.history.reset();
                self.catalog_id = None;
                // Commit local logout even if cancellation, disconnection or offline policy
                // prevents remote revocation. No account is silently reactivated.
                if profile.limits().llm && auth::revoke(&s).await.is_ok() {
                    Ok("Локальный выход и отзыв сессии подтверждены.".into())
                } else {
                    Ok("Локальный выход выполнен; удалённый отзыв НЕ подтверждён. Отключите приложение в настройках ChatGPT.".into())
                }
            }
            _ => Err(
                "Доступны /chatgpt status, login, add, models, resume CONFIRM, logout CONFIRM"
                    .into(),
            ),
        }
    }
    fn limit<T>(&self, s: &Session, rev: i64, res: &aurora_intelligence::Result<T>) -> Result<()> {
        if matches!(res,Err(e) if *e==plan::LIMIT || *e==plan::RATE) {
            self.pause(s, rev)?;
        }
        Ok(())
    }
    fn pause(&self, s: &Session, rev: i64) -> Result<()> {
        self.db.execute(
            "UPDATE accounts SET limited=1 WHERE id=? AND rev=?",
            params![s.client_id, rev],
        )?;
        Ok(())
    }
    pub async fn send<F: std::future::Future<Output = bool>>(
        &mut self,
        choice: &Choice,
        q: &str,
        emit: impl FnMut(String) -> F,
    ) -> Result<()> {
        self.send_with_style(choice, q, Default::default(), emit)
            .await
    }
    // Both paths retain the identical active-registration, allowed model and quota gates.
    async fn prepare_send(&mut self, choice: &Choice) -> Result<(Session, i64)> {
        let (s, rev) = self.ready(Some(&choice.registration)).await?;
        self.check_rev(&s, rev)?;
        if self.catalog_id.as_ref() != Some(&choice.registration) {
            let catalog = plan::models(&s).await;
            self.limit(&s, rev, &catalog)?;
            self.models = catalog?;
            self.catalog_id = Some(s.client_id.clone());
        }
        if !self.models.iter().any(|m| m.slug == choice.model) {
            return Err("Выберите опубликованную модель активного аккаунта".into());
        }
        self.check_rev(&s, rev)?;
        Ok((s, rev))
    }
    pub(crate) async fn check_fixed_stream(
        &mut self,
        choice: &Choice,
    ) -> Result<plan::probe::Receipt> {
        let (s, rev) = self.prepare_send(choice).await?;
        let r = plan::probe::check_fixed(&s, &choice.model).await;
        if r.as_ref().is_err_and(|e| e.pauses_plan()) {
            self.pause(&s, rev)?;
        }
        if r.is_ok() {
            self.check_rev(&s, rev)?;
        }
        Ok(r?)
    }
    /// One explicitly approved SDK V2 text turn. Preserve the active registration,
    /// selected model, allowed model catalog and quota handling, but never borrow or
    /// reset the desktop's conversation history, personality, memory or tool router.
    pub(crate) async fn send_conversation_once<F: std::future::Future<Output = bool>>(
        &mut self,
        choice: &Choice,
        text: &str,
        mut emit: impl FnMut(String) -> F,
    ) -> std::result::Result<(), crate::conversation_v2::Failure> {
        use crate::conversation_v2::Failure;
        if choice.continue_cloud {
            return Err(Failure::Denied);
        }
        let (s, rev) = self.prepare_send(choice).await.map_err(|e| {
            let reason = e.to_string();
            if reason == plan::LIMIT || reason == plan::RATE {
                Failure::Quota
            } else {
                Failure::Unavailable
            }
        })?;
        let fresh = plan::CloudConversation::default();
        let changed = std::cell::Cell::new(false);
        let result = plan::stream_with_style(
            &s,
            &choice.model,
            text,
            &fresh,
            Default::default(),
            |part| {
                // Never forward more text after the active registration/revision is
                // observed to change. Already transmitted/displayed data cannot be recalled.
                let future = if self.check_rev(&s, rev).is_ok() {
                    Some(emit(part))
                } else {
                    changed.set(true);
                    None
                };
                async move {
                    match future {
                        Some(f) => f.await,
                        None => false,
                    }
                }
            },
        )
        .await;
        if result.as_ref().is_err_and(|e| e.pauses_plan()) {
            self.pause(&s, rev).map_err(|_| Failure::Unavailable)?;
            return Err(Failure::Quota);
        }
        if changed.get() || self.check_rev(&s, rev).is_err() {
            return Err(Failure::ScopeChanged);
        }
        result.map_err(|_| Failure::Unavailable)
    }

    pub async fn send_with_style<F: std::future::Future<Output = bool>>(
        &mut self,
        choice: &Choice,
        q: &str,
        style: aurora_intelligence::personality::Personality,
        mut emit: impl FnMut(String) -> F,
    ) -> Result<()> {
        let (s, rev) = self.prepare_send(choice).await?;
        self.history.enter(choice);
        let mut answer = String::new();
        let r = plan::stream_with_style(&s, &choice.model, q, &self.history, style, |part| {
            if choice.continue_cloud && answer.len() < 8192 {
                answer.extend(part.chars().take(2048));
            }
            emit(part)
        })
        .await;
        if r.is_ok() && choice.continue_cloud {
            self.history.remember(q, &answer);
        }

        if r.as_ref().is_err_and(|e| e.pauses_plan()) {
            self.pause(&s, rev)?;
        }
        Ok(r?)
    }
}
