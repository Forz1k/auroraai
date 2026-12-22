use crate::{bounded, client, valid_model, Result, Session};
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
pub const LIMIT: &str =
    "Лимит плана исчерпан. Автоматических повторов и перехода на платный API нет.";
pub const RATE:&str="Сервер ограничил частоту запросов (429); причина и время сброса не подтверждены. Автоповторов нет.";
fn http_error(status: u16, body: &[u8]) -> &'static str {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match (status, v["error"]["code"].as_str()) {
        (429, Some("subscription_sharing_usage_limit_exceeded")) => LIMIT,
        (429, _) => RATE,
        (403, Some("subscription_sharing_user_not_eligible")) => {
            "Этот аккаунт не допущен к использованию плана"
        }
        (401, _) => "Сессия или разрешение плана не принято (401); проверьте аккаунт",
        (403, _) => "Сервис отказал в доступе (403); автоматического повторного входа нет",
        (503, _) => "Сервис временно недоступен (503); учётные данные сохранены",
        _ => "Запрос плана отклонён; платный API не использовался",
    }
}
async fn accepted(r: reqwest::Response) -> Result<reqwest::Response> {
    let code = r.status().as_u16();
    if code == 200 {
        Ok(r)
    } else {
        let body = bounded(r, 32768).await.unwrap_or_default();
        Err(http_error(code, &body))
    }
}
fn authorized(s: &Session) -> Result<()> {
    if !s.can_infer() {
        return Err("Вход подтверждён, но разрешение плана не выдано");
    }
    if s.expires_at <= crate::now()? {
        return Err("Сессия истекла");
    }
    Ok(())
}
#[derive(Clone, Deserialize, PartialEq, Eq, Debug)]
pub struct Model {
    pub slug: String,
    pub display_name: String,
}
pub async fn models(s: &Session) -> Result<Vec<Model>> {
    authorized(s)?;
    let r = client()?
        .get("https://api.openai.com/v1/models")
        .bearer_auth(&s.access_token)
        .send()
        .await
        .map_err(|_| "Не удалось загрузить каталог")?;
    let r = accepted(r).await?;
    catalog(&bounded(r, 1_048_576).await?)
}
fn catalog(b: &[u8]) -> Result<Vec<Model>> {
    let v: Value = serde_json::from_slice(b).map_err(|_| "Некорректный каталог моделей")?;
    let entries = v["models"]
        .as_array()
        .filter(|v| v.len() <= 4096)
        .ok_or("Некорректный каталог моделей")?;
    let mut res = Vec::new();
    for entry in entries.iter().filter(|e| e["visibility"] == "list") {
        let Ok(m) = serde_json::from_value::<Model>(entry.clone()) else {
            continue;
        };
        if valid_model(&m.slug)
            && !m.display_name.is_empty()
            && m.display_name.len() <= 256
            && !m.display_name.chars().any(char::is_control)
            && !res.iter().any(|a: &Model| a.slug == m.slug)
        {
            res.push(m)
        }
    }
    Ok(res)
}
/// Deliberately separate from SQLite/local history; no tool calls, files,
/// attachment transport or persisted Responses IDs.
#[derive(Default)]
pub struct CloudConversation {
    key: Option<(String, String)>,
    turns: std::collections::VecDeque<(String, String)>,
}
impl CloudConversation {
    pub fn reset(&mut self) {
        self.key = None;
        self.turns.clear();
    }
    pub fn enter(&mut self, choice: &crate::Choice) {
        if !choice.continue_cloud {
            self.reset();
            return;
        }
        if self
            .key
            .as_ref()
            .is_none_or(|(a, m)| a != &choice.registration || m != &choice.model)
        {
            self.reset();
            self.key = Some((choice.registration.clone(), choice.model.clone()));
        }
    }
    pub fn remember(&mut self, user: &str, assistant: &str) {
        if self.key.is_some() {
            if self.turns.len() == 4 {
                self.turns.pop_front();
            }
            self.turns.push_back((
                user.chars().take(2048).collect(),
                assistant.chars().take(2048).collect(),
            ));
        }
    }
}
fn payload(model: &str, input: &str, history: &CloudConversation) -> Result<Value> {
    if !valid_model(model) || input.trim().is_empty() || input.len() > 8192 {
        return Err("Некорректная модель или текст");
    }
    let mut messages = vec![];
    for (user, assistant) in &history.turns {
        messages.push(json!({"role":"user","content":user}));
        messages.push(json!({"role":"assistant","content":assistant}));
    }
    messages.push(json!({"role":"user","content":input}));
    Ok(
        json!({"model":model,"store":false,"stream":true,"instructions":"Ты Аврора. Отвечай кратко, на русском. У тебя нет доступа к компьютеру или инструментам. Не утверждай, что выполняла действия.","input":messages}),
    )
}
#[derive(Default)]
struct Sse {
    pending: Vec<u8>,
    event: Vec<u8>,
    wire: usize,
    complete: bool,
    text: bool,
}
impl Sse {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>> {
        const CAP: usize = 4 * 1024 * 1024;
        if chunk.len() > CAP - self.wire {
            return Err("Превышен размер потока");
        }
        self.wire += chunk.len();
        let mut out = Vec::new();
        for &b in chunk {
            if self.complete {
                break;
            }
            if b != b'\n' {
                if self.pending.len() >= 1024 * 1024 {
                    return Err("Событие слишком велико");
                }
                self.pending.push(b);
                continue;
            }
            if self.pending.last() == Some(&b'\r') {
                self.pending.pop();
            }
            let line = std::mem::take(&mut self.pending);
            if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.strip_prefix(b" ").unwrap_or(data);
                if data.len() + self.event.len() + 1 > 1024 * 1024 {
                    return Err("Событие слишком велико");
                }
                if !self.event.is_empty() {
                    self.event.push(b'\n')
                }
                self.event.extend_from_slice(data);
            } else if line.is_empty() && !self.event.is_empty() {
                let data = std::mem::take(&mut self.event);
                if data == b"[DONE]" {
                    return Err("Нет подтверждения response.completed");
                }
                let v: Value =
                    serde_json::from_slice(&data).map_err(|_| "Повреждено событие ответа")?;
                match v["type"].as_str() {
                    Some("response.output_text.delta") => {
                        let s = v["delta"].as_str().ok_or("Нет текста события")?;
                        self.text |= !s.is_empty();
                        out.push(s.to_string())
                    }
                    Some("response.refusal.delta") => {
                        if let Some(s) = v["delta"].as_str() {
                            self.text |= !s.is_empty();
                            out.push(s.to_string());
                        }
                    }
                    Some("response.completed") => {
                        if v["response"]["status"] != "completed" || !self.text {
                            return Err("Ответ завершён без текста или успешного статуса");
                        }
                        self.complete = true;
                    }
                    Some("response.failed" | "response.incomplete" | "error") => {
                        return Err("Поток остановлен провайдером")
                    }
                    Some(_) => (),
                    None => return Err("Событие без типа"),
                }
            }
        }
        Ok(out)
    }
}
pub async fn stream<F: Future<Output = bool>>(
    s: &Session,
    model: &str,
    q: &str,
    history: &CloudConversation,
    mut emit: impl FnMut(String) -> F,
) -> Result<()> {
    authorized(s)?;
    let r = client()?
        .post("https://api.openai.com/v1/responses")
        .bearer_auth(&s.access_token)
        .header("Accept", "text/event-stream")
        .json(&payload(model, q, history)?)
        .send()
        .await
        .map_err(|_| "Не удалось подключиться к Responses API")?;
    let mut r = accepted(r).await?;
    if r.headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        != Some("text/event-stream")
    {
        return Err("Сервер не предоставил SSE-поток");
    }
    let mut decoder = Sse::default();
    while let Some(chunk) = r.chunk().await.map_err(|_| "Поток прерван")? {
        for part in decoder.push(&chunk)? {
            if !emit(part).await {
                return Err("Отменено");
            }
        }
        if decoder.complete {
            return Ok(());
        }
    }
    Err("Поток прерван до response.completed")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_utf8_crlf_and_terminal() {
        let mut p = Sse::default();
        let raw = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Привет\"}\r\n\r\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let out = raw
            .as_bytes()
            .iter()
            .flat_map(|b| p.push(&[*b]).unwrap())
            .collect::<String>();
        assert_eq!(out, "Привет");
        assert!(p.complete);
    }
    #[test]
    fn no_partial_success() {
        let mut p = Sse::default();
        p.push(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"yes\"}\n\n")
            .unwrap();
        assert!(!p.complete);
        assert!(p.push(b"data: [DONE]\n\n").is_err());
        assert!(Sse::default()
            .push(b"data: {\"type\":\"response.failed\"}\n\n")
            .is_err());
    }
    #[test]
    fn only_listed_and_valid() {
        let c=catalog(br#"{"models":[{"visibility":"internal","slug":"x","display_name":"x"},{"visibility":"list","slug":"a","display_name":"A"},{"visibility":"list","slug":"a","display_name":"A"},{"visibility":"list","slug":"bad/a","display_name":"B"}]}"#).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].slug, "a");
    }
    #[test]
    fn opt_in_cloud_history_is_bounded_and_account_isolated() {
        let mut h = CloudConversation::default();
        let mut choice = crate::Choice {
            registration: "A".into(),
            model: "m".into(),
            continue_cloud: false,
        };
        h.enter(&choice);
        h.remember("never", "send");
        assert_eq!(
            payload("m", "q", &h).unwrap()["input"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        choice.continue_cloud = true;
        h.enter(&choice);
        for i in 0..6 {
            h.remember(&i.to_string(), "ok")
        }
        let p = payload("m", "q", &h).unwrap();
        assert_eq!(p["input"].as_array().unwrap().len(), 9);
        assert_eq!(p["input"][0]["content"], "2");
        choice.registration = "B".into();
        h.enter(&choice);
        assert_eq!(h.turns.len(), 0);
        h.remember("B", "A");
        choice.continue_cloud = false;
        h.enter(&choice);
        assert!(h.turns.is_empty());
    }
    #[test]
    fn quota_not_assumed_from_every_429() {
        assert_eq!(http_error(429, br#"{"detail":"unstructured"}"#), RATE);
        assert_eq!(
            http_error(
                429,
                br#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#
            ),
            LIMIT
        );
        assert_ne!(http_error(403, b""), LIMIT);
    }
    #[test]
    fn request_contract() {
        let p = payload("gpt-example", "hello", &CloudConversation::default()).unwrap();
        assert_eq!(p["input"], json!([{"role":"user","content":"hello"}]));
        assert_eq!(p["store"], false);
        assert_eq!(p["stream"], true);
        assert!(p.get("tools").is_none());
    }
}
