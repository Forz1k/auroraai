pub mod probe;
mod wire;
const ENDPOINT: &str = "https://api.openai.com/v1/responses";
use crate::personality::{Personality, TextProvider};
use crate::{bounded, client, valid_model, Result, Session};
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
pub use wire::StreamError;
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
fn payload(
    model: &str,
    input: &str,
    history: &CloudConversation,
    style: Personality,
) -> Result<Value> {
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
        json!({"model":model,"store":false,"stream":true,"instructions":style.instructions(TextProvider::Plan),"input":messages}),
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
// Keep the exact public HTTP request buildable in a local, credential-free contract test.
fn text_request(
    client: &reqwest::Client,
    access_token: &str,
    body: &Value,
) -> reqwest::RequestBuilder {
    client
        .post(ENDPOINT)
        .bearer_auth(access_token)
        .header("Accept", "text/event-stream")
        .json(body)
}

/// Existing clients keep the exact pre-personality payload.
pub async fn stream<F: Future<Output = bool>>(
    s: &Session,
    model: &str,
    q: &str,
    history: &CloudConversation,
    emit: impl FnMut(String) -> F,
) -> std::result::Result<(), StreamError> {
    stream_with_style(s, model, q, history, Personality::default(), emit).await
}

pub async fn stream_with_style<F: Future<Output = bool>>(
    s: &Session,
    model: &str,
    q: &str,
    history: &CloudConversation,
    style: Personality,
    emit: impl FnMut(String) -> F,
) -> std::result::Result<(), StreamError> {
    authorized(s)?;
    let body = payload(model, q, history, style)?;
    let r = text_request(&client()?, &s.access_token, &body)
        .send()
        .await
        .map_err(|_| "Не удалось подключиться к Responses API")?;
    consume_stream(r, emit).await
}
async fn consume_stream<F: Future<Output = bool>>(
    mut r: reqwest::Response,
    mut emit: impl FnMut(String) -> F,
) -> std::result::Result<(), StreamError> {
    let code = r.status().as_u16();
    let mut meta = wire::Meta::new(code, r.headers());
    if code != 200 || !meta.is_sse() {
        // Never display raw bodies. Bound error inspection separately, and do
        // not wait for an unmarked 200 body to finish. A rejected prefix is never model output.
        let body = if code != 200 || meta.is_json() {
            tokio::time::timeout(std::time::Duration::from_secs(2), bounded(r, 32_768))
                .await
                .ok()
                .and_then(|v| v.ok())
        } else {
            meta.inspect_rejected_prefix(&mut r).await;
            None
        };
        meta.classify(body.as_deref());
        let reason = if code != 200 {
            http_error(code, body.as_deref().unwrap_or_default())
        } else {
            "Ответ HTTP не обозначен однозначно как SSE. Результат не засчитан; повторной отправки не было."
        };
        return Err(StreamError::http(reason, &meta));
    }
    let mut decoder = Sse::default();
    while let Some(chunk) = r
        .chunk()
        .await
        .map_err(|_| StreamError::http("Поток прерван", &meta))?
    {
        for part in decoder
            .push(&chunk)
            .map_err(|why| StreamError::http(why, &meta))?
        {
            if !emit(part).await {
                return Err("Отменено".into());
            }
        }
        if decoder.complete {
            return Ok(());
        }
    }
    Err(StreamError::http(
        "Поток прерван до response.completed",
        &meta,
    ))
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
    fn customization_changes_only_instructions_not_input_tools_store_or_stream() {
        let h = CloudConversation::default();
        let original = payload("model", "typed input", &h, Personality::default()).unwrap();
        let exact = json!({"model":"model","store":false,"stream":true,"instructions":"Ты Аврора. Отвечай кратко, на русском. У тебя нет доступа к компьютеру или инструментам. Не утверждай, что выполняла действия.","input":[{"role":"user","content":"typed input"}]});
        assert_eq!(original, exact);
        for n in 0..24 {
            let p = Personality::decode(n).unwrap();
            let next = payload("model", "typed input", &h, p).unwrap();
            let mut expected = exact.clone();
            expected["instructions"] = json!(p.instructions(TextProvider::Plan));
            assert_eq!(next, expected);
        }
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
            payload("m", "q", &h, Personality::default()).unwrap()["input"]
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
        let p = payload("m", "q", &h, Personality::default()).unwrap();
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
    fn one_shot_fresh_conversation_emits_literal_text_without_saved_context_or_tools() {
        let mut ordinary = CloudConversation::default();
        ordinary.enter(&crate::Choice {
            registration: "fixture".into(),
            model: "fixture".into(),
            continue_cloud: true,
        });
        ordinary.remember("SYNTHETIC_OLD_CONTEXT", "SYNTHETIC_OLD_REPLY");
        let one_shot = payload(
            "fixture",
            "/chatgpt login",
            &CloudConversation::default(),
            Personality::default(),
        )
        .unwrap();
        assert_eq!(
            one_shot["input"],
            json!([{"role":"user","content":"/chatgpt login"}])
        );
        assert_eq!(one_shot["store"], false);
        assert_eq!(one_shot["stream"], true);
        assert!(!one_shot.as_object().unwrap().contains_key("tools"));
        assert!(!one_shot
            .as_object()
            .unwrap()
            .contains_key("previous_response_id"));
        assert!(!one_shot.to_string().contains("SYNTHETIC_OLD"));
        assert!(
            payload("fixture", "ordinary", &ordinary, Personality::default())
                .unwrap()
                .to_string()
                .contains("SYNTHETIC_OLD_CONTEXT")
        );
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
    fn typed_request_build_matches_the_public_http_contract_without_sending() {
        let body = payload(
            "fixture-model",
            "fixture only",
            &CloudConversation::default(),
            Personality::default(),
        )
        .unwrap();
        let http = client().unwrap();
        let req = text_request(&http, "fixture-only", &body).build().unwrap();
        assert_eq!(req.method(), reqwest::Method::POST);
        assert_eq!(req.url().as_str(), "https://api.openai.com/v1/responses");
        let headers = req.headers();
        assert_eq!(headers["accept"], "text/event-stream");
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["authorization"], "Bearer fixture-only");
        assert!(!headers.contains_key("cookie"));
        let encoded = req.body().unwrap().as_bytes().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(encoded).unwrap(), body);
        assert!(!encoded
            .windows(b"fixture-only".len())
            .any(|x| x == b"fixture-only"));
    }

    #[test]
    fn request_contract() {
        let p = payload(
            "gpt-example",
            "hello",
            &CloudConversation::default(),
            Personality::default(),
        )
        .unwrap();
        assert_eq!(p["input"], json!([{"role":"user","content":"hello"}]));
        assert_eq!(p["store"], false);
        assert_eq!(p["stream"], true);
        assert!(p.get("tools").is_none());
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    const RAW: &str = concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Добрый день\"}\r\n\r\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\r\n\r\n"
    );
    async fn run(
        status: u16,
        mimes: &[&str],
        id: &str,
        body: &'static str,
    ) -> (std::result::Result<(), StreamError>, String) {
        let mut builder = http::Response::builder()
            .status(status)
            .header("x-request-id", id);
        for &mime in mimes {
            builder = builder.header("content-type", mime);
        }
        let response = builder.body(reqwest::Body::from(body)).unwrap().into();
        let mut parts = String::new();
        let result = consume_stream(response, |s| {
            parts.push_str(&s);
            std::future::ready(true)
        })
        .await;
        (result, parts)
    }
    #[tokio::test]
    async fn canonical_and_mixed_case_mime_with_charset_complete() {
        for mime in [
            "text/event-stream",
            "text/event-stream; charset=utf-8",
            "Text/Event-Stream; Charset=UTF-8",
        ] {
            let (r, text) = run(200, &[mime], "", RAW).await;
            r.unwrap();
            assert_eq!(text, "Добрый день");
        }
    }
    #[tokio::test]
    async fn normal_chat_also_rejects_joined_content_type_after_parameters() {
        for mime in [
            "text/event-stream; charset=utf-8, text/html",
            "Text/Event-Stream; Charset=UTF-8, text/event-stream",
        ] {
            let (r, emitted) = run(200, &[mime], "", RAW).await;
            assert!(emitted.is_empty() && r.unwrap_err().to_string().contains("неоднозначный"));
        }
    }
    #[tokio::test]
    async fn non_sse_or_missing_mime_never_executes_response_text() {
        for (mimes, expect) in [
            (vec![], "отсутствует"),
            (vec!["application/custom-sensitive"], "неизвестный"),
            (vec!["text/html"], "text/html"),
            (vec!["application/json"], "application/json"),
            (
                vec!["text/event-stream", "application/json"],
                "неоднозначный",
            ),
        ] {
            let (r, text) = run(
                200,
                &mimes,
                "Bearer model-secret",
                r#"{"response":{"status":"completed"},"sensitive":"private-content"}"#,
            )
            .await;
            assert!(text.is_empty());
            let e = r.unwrap_err().to_string();
            assert!(e.contains("HTTP 200") && e.contains(expect));
            for secret in ["model-secret", "private-content", "custom-sensitive"] {
                assert!(!e.contains(secret));
            }
        }
        let (r, text) = run(200, &[], "", RAW).await;
        assert!(r.is_err() && text.is_empty());
    }
    #[tokio::test]
    async fn rejected_prefix_never_becomes_an_answer_or_a_raw_diagnostic() {
        for (body, shape) in [
            ("", "пустое тело (EOF)"),
            (RAW, "префикс поля SSE"),
            ("event: response.completed\n\n", "префикс поля SSE"),
            ("\u{feff} \n data: synthetic-private", "префикс поля SSE"),
            ("  <html>synthetic-private</html>", "префикс разметки"),
            ("{\"private\":\"synthetic-private\"}", "JSON-подобный префикс"),
            ("synthetic-private", "неопределённый префикс (EOF)"),
            ("0123456789012345678901234567890123456789012345678901234567890123data: synthetic-private", "предел диагностического префикса"),
        ] {
            let (r, emitted) = run(200, &[], "private-id", body).await;
            let error = r.unwrap_err();
            assert!(emitted.is_empty() && !error.pauses_plan());
            let shown = format!("{error} {error:?}");
            assert!(shown.contains(shape) && shown.contains("отсутствует"));
            assert!(!shown.contains("synthetic-private") && !shown.contains("private-id") && !shown.contains("Добрый день"));
        }
    }

    #[tokio::test]
    async fn unmarked_slow_body_stops_without_reading_to_eof_or_sending_twice() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        // A loopback-only fake HTTP server, with no credential or inference endpoint.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        let send = client.get(format!("http://{addr}/fixture")).send();
        let headers_only = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let mut buf = [0u8; 256];
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0 && request.len() + n <= 2048);
                request.extend_from_slice(&buf[..n]);
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n")
                .await
                .unwrap();
            socket
        };
        let (response, _held_open) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(send, headers_only)
        })
        .await
        .unwrap();
        let resp = response.unwrap();
        let err = tokio::time::timeout(
            Duration::from_secs(3),
            consume_stream(resp, |_| -> std::future::Ready<bool> {
                panic!("body probe called the model-answer callback")
            }),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(err.to_string().contains("первый байт не получен"));
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn errors_include_only_allowlisted_shape_code_id_and_preserve_quota_policy() {
        let id = "req_1234567890abcdef1234567890abcdef";
        let (r,text)=run(429,&["Application/JSON; charset=UTF-8"],id,r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"secret-body"}}"#).await;
        let err = r.unwrap_err();
        assert!(text.is_empty() && err.pauses_plan());
        let shown = err.to_string();
        for ok in [
            "HTTP 429",
            "application/json",
            "JSON error",
            "subscription_sharing_usage_limit_exceeded",
            id,
        ] {
            assert!(shown.contains(ok));
        }
        assert!(!shown.contains("secret-body"));
        let (r, _) = run(
            403,
            &["application/problem+json"],
            "not-a-request-ID",
            r#"{"detail":"sensitive-email"}"#,
        )
        .await;
        let err = r.unwrap_err();
        assert!(!err.pauses_plan());
        let shown = err.to_string();
        assert!(
            shown.contains("JSON detail")
                && !shown.contains("not-a-request-ID")
                && !shown.contains("sensitive-email")
        );
        let (r, _) = run(
            400,
            &["application/json"],
            "",
            r#"{"error":{"code":"secret-anything"}}"#,
        )
        .await;
        assert!(!r.unwrap_err().to_string().contains("secret-anything"));
    }
    #[tokio::test]
    async fn incomplete_or_failed_sse_is_not_reported_as_success() {
        let (r, text) = run(
            200,
            &["text/event-stream"],
            "",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Часть\"}\n\n",
        )
        .await;
        assert_eq!(text, "Часть");
        assert!(r.unwrap_err().to_string().contains("до response.completed"));
        let (r, text) = run(
            200,
            &["text/event-stream"],
            "",
            "data: {\"type\":\"response.failed\",\"error\":\"secret\"}\n\n",
        )
        .await;
        assert!(text.is_empty() && !r.unwrap_err().to_string().contains("secret"));
    }
}
