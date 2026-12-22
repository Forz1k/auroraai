//! Text providers only. No shell, browser data, tools, paid API fallback or background consent.
pub mod auth;
pub mod plan;
pub mod personality;
pub mod vault;
use serde::{Deserialize, Serialize};
pub type Result<T> = std::result::Result<T, &'static str>;

/// Local commands are handled before this decision; a queued request owns its
/// selected model and consent. Selecting Hybrid never silently uploads text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub registration: String,
    pub model: String,
    pub continue_cloud: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Local,
    Hybrid(Choice),
    ChatGpt(Choice),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Ollama,
    Plan(Choice),
    CommandsOnly,
}
pub fn route(
    mode: &Mode,
    restricted: bool,
    keyboard: bool,
    explicitly_cloud: bool,
) -> Result<Route> {
    if restricted {
        return if explicitly_cloud {
            Err("Облако отключено в этом профиле")
        } else {
            Ok(Route::CommandsOnly)
        };
    }
    let selected = match mode {
        Mode::Local if explicitly_cloud => return Err("Выбран локальный режим"),
        Mode::Local => return Ok(Route::Ollama),
        Mode::Hybrid(_) if !explicitly_cloud => return Ok(Route::Ollama),
        Mode::Hybrid(s) | Mode::ChatGpt(s) => s,
    };
    if !keyboard {
        return Err("Голосовой запрос не отправлен в ChatGPT. Введи вопрос вручную с клавиатуры.");
    }
    if !valid_model(&selected.model) {
        return Err("Выберите доступную модель плана");
    }
    Ok(Route::Plan(selected.clone()))
}
pub fn valid_model(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
    pub scopes: String,
    pub expires_at: u64,
    pub earliest_refresh: u64,
    pub(crate) id_token: Option<String>,
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
}
impl Session {
    pub fn signed_in(&self) -> bool {
        !self.access_token.is_empty()
    }
    pub fn forget_tokens(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        if let Some(t) = &mut self.id_token {
            t.zeroize()
        }
        if let Some(t) = &mut self.refresh_token {
            t.zeroize()
        }
        self.refresh_token = None;
        if let Some(t) = &mut self.id_token {
            t.zeroize()
        }
        self.id_token = None;
        self.scopes.clear();
        self.expires_at = 0;
    }
    pub fn can_infer(&self) -> bool {
        ["resource.invoke", "chatgpt.tokens.use.direct"]
            .iter()
            .all(|s| self.scopes.split_ascii_whitespace().any(|v| v == *s))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        if let Some(t) = &mut self.id_token {
            t.zeroize()
        }
        if let Some(t) = &mut self.refresh_token {
            t.zeroize()
        }
    }
}
pub fn now() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "Проверьте системное время")
}
pub(crate) fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|_| "Не удалось инициализировать HTTPS")
}
pub(crate) async fn bounded(mut r: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(b) = r.chunk().await.map_err(|_| "Чтение HTTPS прервано")? {
        if b.len() > limit - out.len() {
            return Err("Слишком большой ответ");
        }
        out.extend_from_slice(&b);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choice() -> Choice {
        Choice {
            continue_cloud: false,
            registration: "ac1".into(),
            model: "m".into(),
        }
    }
    #[test]
    fn no_silent_cloud() {
        assert_eq!(
            route(&Mode::Hybrid(choice()), false, true, false),
            Ok(Route::Ollama)
        );
        assert!(route(&Mode::Local, false, true, true).is_err());
        for mode in [Mode::ChatGpt(choice()), Mode::Hybrid(choice())] {
            let error = route(&mode, false, false, true).unwrap_err();
            assert!(error.contains("Голосовой запрос не отправлен") && error.contains("вручную"));
        }
        assert!(route(&Mode::ChatGpt(choice()), false, false, false).is_err());
        assert_eq!(
            route(&Mode::ChatGpt(choice()), true, true, false),
            Ok(Route::CommandsOnly)
        );
        assert_eq!(
            route(&Mode::ChatGpt(choice()), false, true, false),
            Ok(Route::Plan(choice()))
        );
    }
}
pub mod ollama;

/// Capabilities describe integrated paths, not all features of an upstream API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    LocalCommands,
    Ollama,
    ChatGptPlan,
}
#[derive(Clone, Copy)]
pub struct Capabilities {
    pub network: bool,
    pub streaming: bool,
    pub cancellation: bool,
    pub private_context: bool,
    pub tools: bool,
    pub images: bool,
}
impl Provider {
    pub fn capabilities(self) -> Capabilities {
        match self {
            Provider::LocalCommands => Capabilities {
                network: false,
                streaming: false,
                cancellation: true,
                private_context: true,
                tools: true,
                images: false,
            },
            Provider::Ollama => Capabilities {
                network: false,
                streaming: true,
                cancellation: true,
                private_context: true,
                tools: false,
                images: false,
            },
            Provider::ChatGptPlan => Capabilities {
                network: true,
                streaming: true,
                cancellation: true,
                private_context: false,
                tools: false,
                images: false,
            },
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalCommands => "Локальные команды",
            Self::Ollama => "Ollama",
            Self::ChatGptPlan => "ChatGPT Plan",
        }
    }
}
