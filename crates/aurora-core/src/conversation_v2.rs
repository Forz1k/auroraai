//! Versioned, in-process one-shot text proposal. No transport listener or v1 wire change.
//! Trusted Aurora UI is the only owner of the approval operation. No model or peer can grant itself access.
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub const VERSION: u8 = 2;
pub const CHATGPT_TEXT_ONCE: u8 = 1;
pub const MAX_INPUT_BYTES: usize = 2048;
const MAX_OUTPUT_BYTES: usize = 16_384;
const MAX_OUTPUT_PARTS: usize = 128;
const CONSENT_TTL: Duration = Duration::from_secs(60);
const REQUEST_LIMIT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Protocol,
    Invalid,
    Denied,
    Expired,
    Restricted,
    Cancelled,
    Timeout,
    Unavailable,
    Quota,
    ScopeChanged,
    OutputLimit,
    Empty,
}
impl Failure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Protocol => "Неподдерживаемая версия или возможность диалога",
            Self::Invalid => "Недопустимый текст, аккаунт или модель",
            Self::Denied => "Не получено отдельное подтверждение пользователя",
            Self::Expired => "Подтверждение устарело; повторной отправки не было",
            Self::Restricted => "Этот профиль не разрешает запросы к моделям",
            Self::Cancelled => "Запрос остановлен; ранее отправленный текст нельзя отозвать",
            Self::Timeout => "Время ожидания ответа истекло; повторов нет",
            Self::Unavailable => "Авторизованный ответ ChatGPT недоступен; резервного API нет",
            Self::Quota => "План ограничил запросы; автоматических повторов нет",
            Self::ScopeChanged => "Активная регистрация изменилась; дальнейший вывод остановлен",
            Self::OutputLimit => "Достигнут предел размера ответа; частичный результат не завершён",
            Self::Empty => "Ответ без текста; успешный диалог не подтверждён",
        }
    }
}
fn identifier(s: &str, max: usize, punctuation: &[u8]) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || punctuation.contains(&b))
}
pub(crate) fn valid_text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= MAX_INPUT_BYTES && s.chars().all(|c| {
        (c == '\n' || !c.is_control()) && !matches!(c,
            '\u{061c}'|'\u{00ad}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
    })
}

// Neither of these types is Clone, Debug, Serializable, or externally constructible.
// The approval consumes the exact immutable proposal: no permission flag from data.
pub struct Offer {
    text: Zeroizing<String>,
    registration: String,
    model: String,
    deadline: Instant,
}
pub struct Approved(Offer);
pub(crate) struct Request {
    pub(crate) text: Zeroizing<String>,
    pub(crate) registration: String,
    pub(crate) model: String,
}
impl Offer {
    /// Registration and model must come from the trusted owner UI's existing selection,
    /// never from an external text proposal. There is no continuation/history option.
    pub fn negotiate(
        version: u8,
        capability: u8,
        text: String,
        registration: String,
        model: String,
    ) -> Result<Self, Failure> {
        let text = Zeroizing::new(text);
        if version != VERSION || capability != CHATGPT_TEXT_ONCE {
            return Err(Failure::Protocol);
        }
        if !valid_text(&text)
            || !identifier(&registration, 256, b"._-")
            || !identifier(&model, 128, b"-_.:")
        {
            return Err(Failure::Invalid);
        }
        Ok(Self {
            text,
            registration,
            model,
            deadline: Instant::now() + CONSENT_TTL,
        })
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn matches(&self, registration: &str, model: &str) -> bool {
        self.registration == registration && self.model == model
    }
    pub fn valid_for(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
    /// Sole trusted UI call after previewing exact text, destination, selection and scope.
    pub fn confirm(
        self,
        registration: &str,
        model: &str,
        owner_confirmed: bool,
    ) -> Result<Approved, Failure> {
        if !owner_confirmed {
            return Err(Failure::Denied);
        }
        if !self.matches(registration, model) {
            return Err(Failure::ScopeChanged);
        }
        if self.valid_for().is_zero() {
            return Err(Failure::Expired);
        }
        Ok(Approved(self))
    }
}
impl Approved {
    pub(crate) fn ready(&self) -> bool {
        !self.0.valid_for().is_zero()
    }
}

#[derive(Default)]
struct State {
    bytes: usize,
    parts: usize,
    failed: Option<Failure>,
}
#[derive(Clone)]
pub(crate) struct Output<E> {
    emit: E,
    state: Arc<Mutex<State>>,
    cancel: CancellationToken,
}
impl<E, F> Output<E>
where
    E: Fn(String) -> F + Clone,
    F: Future<Output = bool>,
{
    pub(crate) async fn part(&self, text: String) -> bool {
        if self.cancel.is_cancelled() {
            return false;
        }
        if text.is_empty() {
            return true;
        }
        {
            let Ok(mut state) = self.state.lock() else {
                return false;
            };
            if state.failed.is_some() {
                return false;
            }
            if text.len() > MAX_OUTPUT_BYTES - state.bytes || state.parts >= MAX_OUTPUT_PARTS {
                state.failed = Some(Failure::OutputLimit);
                return false;
            }
            state.bytes += text.len();
            state.parts += 1;
        }
        let sent =
            tokio::select! { biased; _=self.cancel.cancelled()=>false, ok=(self.emit)(text)=>ok };
        if !sent {
            if let Ok(mut s) = self.state.lock() {
                s.failed = Some(Failure::Cancelled);
            }
        }
        sent
    }
}

/// The exact runtime branch uses this executor. The provider seam can be exercised
/// offline with synthetic text only; real provider is bound separately by Runtime.
/// No retries, arbitrary commands, account selection from text, or voice callback.
pub(crate) async fn execute<E, F, P, PF>(
    approved: Approved,
    model_allowed: bool,
    cancel: CancellationToken,
    emit: E,
    provider: P,
) -> Result<(), Failure>
where
    E: Fn(String) -> F + Clone,
    F: Future<Output = bool>,
    P: FnOnce(Request, Output<E>) -> PF,
    PF: Future<Output = Result<(), Failure>>,
{
    execute_bounded(
        approved,
        model_allowed,
        cancel,
        emit,
        provider,
        REQUEST_LIMIT,
    )
    .await
}
async fn execute_bounded<E, F, P, PF>(
    approved: Approved,
    model_allowed: bool,
    cancel: CancellationToken,
    emit: E,
    provider: P,
    limit: Duration,
) -> Result<(), Failure>
where
    E: Fn(String) -> F + Clone,
    F: Future<Output = bool>,
    P: FnOnce(Request, Output<E>) -> PF,
    PF: Future<Output = Result<(), Failure>>,
{
    if !model_allowed {
        return Err(Failure::Restricted);
    }
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    if !approved.ready() {
        return Err(Failure::Expired);
    }
    let Offer {
        text,
        registration,
        model,
        ..
    } = approved.0;
    let request = Request {
        text,
        registration,
        model,
    };
    let state = Arc::new(Mutex::new(State::default()));
    let output_scope = cancel.child_token();
    let output = Output {
        emit,
        state: state.clone(),
        cancel: output_scope.clone(),
    };
    let result = tokio::select! { biased;
        _=cancel.cancelled()=>Err(Failure::Cancelled),
        r=tokio::time::timeout(limit,async {provider(request,output).await})=>r.unwrap_or(Err(Failure::Timeout)),
    };
    // Seal the callback on terminal state even if a provider adapter retained a clone.
    output_scope.cancel();
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let observed = state.lock().map_err(|_| Failure::Unavailable)?;
    if let Some(error) = observed.failed {
        return Err(error);
    }
    result?;
    if observed.bytes == 0 {
        return Err(Failure::Empty);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
