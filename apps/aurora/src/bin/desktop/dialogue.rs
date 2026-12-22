//! View state only. It never submits, retries, or changes the provider of a request.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Routing {
    Local,
    Hybrid,
    ChatGpt,
}

impl Routing {
    pub(super) fn explanation(self, models_allowed: bool) -> &'static str {
        if !models_allowed {
            return "В этом профиле работают только локальные команды. Запросы к моделям выключены.";
        }
        match self {
            Self::Local => "Вопросы получает локальная Ollama. ChatGPT выключен.",
            Self::Hybrid => "Вопросы получает Ollama. Для ChatGPT введи /cloud и свой вопрос. Автоматического переключения нет.",
            Self::ChatGpt => "Введённые вопросы получает ChatGPT. Команды остаются локальными; голос в облако не отправляется.",
        }
    }

    pub(super) fn hint(self, models_allowed: bool) -> &'static str {
        if !models_allowed {
            return "Локальная команда, например «Время»";
        }
        match self {
            Self::Local => "Вопрос к Ollama или локальная команда…",
            Self::Hybrid => "Вопрос к Ollama или /cloud вопрос к ChatGPT…",
            Self::ChatGpt => "Вопрос к ChatGPT или локальная команда…",
        }
    }
}

pub(super) fn extra_settings<'a>(result: &'a str, status: &str) -> Option<&'a str> {
    (!result.is_empty() && result != status).then_some(result)
}

#[derive(PartialEq, Eq)]
enum End {
    Waiting,
    Complete,
    Stopped,
    Failed(String),
}

pub(super) struct Turn {
    pub(super) question: String,
    pub(super) text: String,
    route: Routing,
    end: End,
}
impl Turn {
    pub(super) fn new(question: String, route: Routing) -> Self {
        Self {
            question,
            text: String::new(),
            route,
            end: End::Waiting,
        }
    }
    pub(super) fn finish(&mut self, result: Result<(), String>) {
        self.end = match result {
            Ok(()) if self.text.trim().is_empty() => End::Failed("Ответ без текста.".into()),
            Ok(()) => End::Complete,
            Err(e) if self.route == Routing::Hybrid && e == "Локальный сервер Ollama недоступен" => {
                End::Failed("Локальная Ollama недоступна. В ChatGPT ничего не отправлено. Запусти Ollama или введи /cloud и свой вопрос.".into())
            }
            Err(e) if e.trim().is_empty() => End::Failed("Не удалось получить ответ.".into()),
            Err(e) => End::Failed(e),
        };
    }
    pub(super) fn stop(&mut self) {
        if self.end == End::Waiting {
            self.end = End::Stopped;
        }
    }
    /// Incomplete output stays visible; status/error is separate and is never voiced.
    pub(super) fn feedback(&self) -> Option<(&str, bool)> {
        match &self.end {
            End::Waiting if self.text.is_empty() => Some(("Ожидаю ответ…", false)),
            End::Stopped => Some(("Остановлено.", false)),
            End::Failed(e) => Some((e, true)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hybrid_local_failure_stays_on_turn_and_uses_route_at_submission() {
        let mut turn = Turn::new("Привет".into(), Routing::Hybrid);
        assert!(turn.feedback().is_some());
        turn.finish(Err("Локальный сервер Ollama недоступен".into()));
        let (s, failed) = turn.feedback().unwrap();
        assert!(failed && s.contains("ничего не отправлено") && s.contains("/cloud"));
        let mut next = Turn::new("другой".into(), Routing::Local);
        next.finish(Err("Локальный сервер Ollama недоступен".into()));
        assert!(!next.feedback().unwrap().0.contains("/cloud"));
        assert!(turn.feedback().unwrap().0.contains("/cloud"));
    }
    #[test]
    fn partial_cancel_failure_and_empty_terminal_are_not_blank_successes() {
        let mut t = Turn::new("q".into(), Routing::ChatGpt);
        t.text.push_str("Часть");
        t.finish(Err("Поток прерван".into()));
        assert_eq!(t.feedback(), Some(("Поток прерван", true)));
        assert_eq!(t.text, "Часть");
        t.stop();
        assert_eq!(t.feedback(), Some(("Поток прерван", true)));
        for content in ["", "Часть"] {
            let mut t = Turn::new("q".into(), Routing::Local);
            t.text.push_str(content);
            t.stop();
            assert_eq!(t.feedback(), Some(("Остановлено.", false)));
            assert_eq!(t.text, content);
        }
        let mut t = Turn::new("q".into(), Routing::Local);
        t.finish(Ok(()));
        assert!(t.feedback().unwrap().1);
        t.text.push_str("42");
        t.finish(Ok(()));
        assert_eq!(t.feedback(), None);
    }
    #[test]
    fn status_is_rendered_once_and_other_settings_feedback_remains() {
        let status = "аккаунт · разрешение плана выдано";
        assert_eq!(extra_settings(status, status), None);
        assert_eq!(extra_settings("", status), None);
        assert_eq!(extra_settings("Нет моделей", status), Some("Нет моделей"));
    }
    #[test]
    fn route_hint_is_visible_even_without_open_settings() {
        assert!(Routing::Hybrid.hint(true).contains("/cloud"));
        assert!(Routing::Hybrid
            .explanation(true)
            .contains("переключения нет"));
        assert!(!Routing::Local.hint(true).contains("ChatGPT"));
        assert!(Routing::ChatGpt
            .explanation(true)
            .contains("голос в облако не отправляется"));
        for r in [Routing::Local, Routing::Hybrid, Routing::ChatGpt] {
            assert_eq!(r.hint(false), Routing::Local.hint(false));
            assert_eq!(r.explanation(false), Routing::Local.explanation(false));
        }
    }
}
