//! One explicit, fixed-text transport check. No callable accepting a user prompt, no returned
//! provider text. The normal chat transport remains strict about the SSE response MIME.
use super::{
    http_error, payload, text_request, wire::Meta, CloudConversation, Personality, Session,
    StreamError, ENDPOINT,
};
use reqwest::header::{HeaderMap, CONTENT_TYPE};
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::{fmt, future::Future, time::Duration};

const PROMPT: &str = "Ответь ровно: AURORA_QA_OK";
const ANSWER: &str = "AURORA_QA_OK";
const CAP: usize = 256 * 1024;
const EVENT_CAP: usize = 32 * 1024;
const MAX_EVENTS: u64 = 128;
const MAX_CHUNKS: usize = 4096;
const TIME: Duration = Duration::from_secs(30);
const INVALID: &str =
    "Диагностика: полный ожидаемый цикл событий и контрольный текст не подтверждены.";
const LIMIT: &str = "Диагностика: достигнут защитный предел; результат не засчитан.";
const ORIGIN: &str = "Диагностика: неожиданный адрес ответа.";
const MIME:&str="Диагностика: неверный, неоднозначный или запрещающий определение формата заголовок; результат не засчитан.";
type R<T> = Result<T, &'static str>;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Receipt {
    Declared,
    MissingMime,
}
impl Receipt {
    pub fn label(self) -> &'static str {
        match self {
            Self::Declared=>"QA: сервер объявил SSE; полная структура и фиксированный контрольный текст подтверждены до конца HTTP-тела.",
            Self::MissingMime=>"QA: MIME отсутствует; полная структура SSE и фиксированный контрольный текст проверены до конца HTTP-тела. Это отдельная диагностика, не ответ обычного чата.",
        }
    }
}

fn format(h: &HeaderMap) -> R<Receipt> {
    let mut m = h.get_all(CONTENT_TYPE).iter();
    match (m.next(), m.next()) {
        (None, None) if !h.contains_key("x-content-type-options") => Ok(Receipt::MissingMime),
        (Some(t), None) => {
            let t = t.to_str().map_err(|_| MIME)?;
            let mut fields = t.split(';').map(str::trim);
            if !fields
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("text/event-stream"))
            {
                return Err(MIME);
            }
            if let Some(charset) = fields.next() {
                let (k, v) = charset.split_once('=').ok_or(MIME)?;
                if !k.trim().eq_ignore_ascii_case("charset")
                    || !["utf-8", "\"utf-8\""]
                        .iter()
                        .any(|a| v.trim().eq_ignore_ascii_case(a))
                    || fields.next().is_some()
                {
                    return Err(MIME);
                }
            }
            Ok(Receipt::Declared)
        }
        _ => Err(MIME),
    }
}
/// Reject duplicate JSON names even in nested metadata (serde_json::Value normally keeps the last).
/// JSON depth is additionally limited by serde_json's default recursion limit.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded JSON event with unique keys")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(Value::Bool(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Unique, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| Unique(Value::Number(n)))
                    .ok_or_else(|| E::custom("non-finite number"))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(Value::String(v.to_string())))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut out = Vec::new();
                while let Some(Unique(v)) = a.next_element()? {
                    out.push(v);
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(A::Error::custom("duplicate key"));
                    }
                    let Unique(v) = a.next_value()?;
                    out.insert(k, v);
                }
                Ok(Unique(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}
fn check(ok: bool) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn id<'a>(v: &'a Value, prefix: &str) -> R<&'a str> {
    let s = v.as_str().ok_or(INVALID)?;
    let tail = s.strip_prefix(prefix).ok_or(INVALID)?;
    check(
        !tail.is_empty()
            && s.len() <= 128
            && tail
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
    )?;
    Ok(s)
}
fn empty(v: &Value) -> bool {
    v.as_array().is_some_and(Vec::is_empty)
}
fn allowed(v: &Value, extras: &[&str]) -> bool {
    v.as_object().is_some_and(|o| {
        o.keys().all(|k| {
            matches!(k.as_str(), "type" | "sequence_number" | "response_id")
                || extras.contains(&k.as_str())
        })
    })
}
fn part(v: &Value, text: &str) -> bool {
    v["type"] == "output_text"
        && v["text"] == text
        && empty(&v["annotations"])
        && (v.get("logprobs").is_none() || empty(&v["logprobs"]))
        && v.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "type" | "text" | "annotations" | "logprobs"))
        })
}
fn message(v: &Value, item: &str, done: bool) -> bool {
    v["type"] == "message"
        && v["role"] == "assistant"
        && v["id"] == item
        && v["status"] == if done { "completed" } else { "in_progress" }
        && (v.get("phase").is_none() || v["phase"].is_null() || v["phase"] == "final_answer")
        && v.as_object().is_some_and(|o| {
            o.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "type" | "role" | "id" | "status" | "content" | "phase"
                )
            })
        })
        && if done {
            v["content"]
                .as_array()
                .is_some_and(|a| a.len() == 1 && part(&a[0], ANSWER))
        } else {
            empty(&v["content"])
        }
}
fn envelope(r: &Value, model: &str, done: bool) -> bool {
    r["object"] == "response"
        && r["model"] == model
        && r["error"].is_null()
        && r["incomplete_details"].is_null()
        && r["status"] == if done { "completed" } else { "in_progress" }
        && r.get("store").is_none_or(|v| v.as_bool() == Some(false))
        && r.get("tools").is_none_or(empty)
}
#[derive(Default)]
struct Sequence {
    step: u8,
    next: Option<u64>,
    n: u64,
    response: String,
    item: String,
    matched: usize,
    end: bool,
    in_progress: bool,
}
impl Sequence {
    fn stage_failure(&self) -> &'static str {
        match self.step {
            0=>"Диагностика: начальное response.created с ожидаемой моделью не подтверждено.",
            1=>"Диагностика: после создания не подтверждено единственное ожидаемое сообщение ассистента.",
            2=>"Диагностика: ожидаемая текстовая часть сообщения не подтверждена.",
            3=>"Диагностика: точная последовательность дельт контрольного текста и text.done не подтверждена.",
            4|5=>"Диагностика: закрытие связанной текстовой части и сообщения не подтверждено.",
            6=>"Диагностика: конечные статус, ID и текст response.completed не согласованы.",
            _=>"Диагностика: получены лишние данные после response.completed.",
        }
    }
    fn event(&mut self, raw: &str, label: Option<&str>, model: &str) -> R<()> {
        if self.n >= MAX_EVENTS {
            return Err(LIMIT);
        }
        self.n += 1;
        if raw == "[DONE]" {
            check(self.step == 7 && !self.end && label.is_none())?;
            self.end = true;
            return Ok(());
        }
        check(!self.end && self.step < 7)?;
        let Unique(v) = serde_json::from_str::<Unique>(raw).map_err(|_| INVALID)?;
        let typ = v["type"].as_str().ok_or(INVALID)?;
        let seq = v["sequence_number"].as_u64().ok_or(INVALID)?;
        check(label.is_none_or(|l| l == typ) && self.next.map_or(seq <= 1, |s| s == seq))?;
        self.next = Some(seq.checked_add(1).ok_or(INVALID)?);
        if let Some(s) = v.get("response_id") {
            check(s.as_str().is_some_and(|s| {
                if self.step == 0 {
                    v["response"]["id"] == s
                } else {
                    s == self.response
                }
            }))?;
        }
        match (self.step, typ) {
            (0, "response.created") => {
                let r = &v["response"];
                check(
                    allowed(&v, &["response"]) && envelope(r, model, false) && empty(&r["output"]),
                )?;
                self.response = id(&r["id"], "resp_")?.to_owned();
                self.step = 1;
            }
            (1, "response.in_progress") => {
                let r = &v["response"];
                check(
                    !self.in_progress
                        && allowed(&v, &["response"])
                        && envelope(r, model, false)
                        && r["id"] == self.response
                        && empty(&r["output"]),
                )?;
                self.in_progress = true;
            }
            (1, "response.output_item.added") => {
                let item = id(&v["item"]["id"], "msg_")?;
                check(
                    allowed(&v, &["output_index", "item"])
                        && v["output_index"].as_u64() == Some(0)
                        && message(&v["item"], item, false),
                )?;
                self.item = item.to_owned();
                self.step = 2;
            }
            (2, "response.content_part.added") => {
                check(
                    self.link(&v)
                        && allowed(&v, &["item_id", "output_index", "content_index", "part"])
                        && part(&v["part"], ""),
                )?;
                self.step = 3;
            }
            (3, "response.output_text.delta") => {
                let delta = v["delta"].as_str().ok_or(INVALID)?;
                check(
                    self.link(&v)
                        && allowed(
                            &v,
                            &[
                                "item_id",
                                "output_index",
                                "content_index",
                                "delta",
                                "logprobs",
                                "obfuscation",
                            ],
                        )
                        && (v.get("logprobs").is_none() || empty(&v["logprobs"]))
                        && v.get("obfuscation")
                            .is_none_or(|s| s.as_str().is_some_and(|s| s.len() <= 256))
                        && !delta.is_empty()
                        && ANSWER[self.matched..].starts_with(delta),
                )?;
                self.matched += delta.len();
            }
            (3, "response.output_text.done") => {
                check(
                    self.link(&v)
                        && allowed(
                            &v,
                            &[
                                "item_id",
                                "output_index",
                                "content_index",
                                "text",
                                "logprobs",
                            ],
                        )
                        && (v.get("logprobs").is_none() || empty(&v["logprobs"]))
                        && self.matched == ANSWER.len()
                        && v["text"] == ANSWER,
                )?;
                self.step = 4;
            }
            (4, "response.content_part.done") => {
                check(
                    self.link(&v)
                        && allowed(&v, &["item_id", "output_index", "content_index", "part"])
                        && part(&v["part"], ANSWER),
                )?;
                self.step = 5;
            }
            (5, "response.output_item.done") => {
                check(
                    allowed(&v, &["output_index", "item"])
                        && v["output_index"].as_u64() == Some(0)
                        && message(&v["item"], &self.item, true),
                )?;
                self.step = 6;
            }
            (6, "response.completed") => {
                let r = &v["response"];
                check(
                    allowed(&v, &["response"])
                        && envelope(r, model, true)
                        && r["id"] == self.response
                        && r["output"]
                            .as_array()
                            .is_some_and(|a| a.len() == 1 && message(&a[0], &self.item, true)),
                )?;
                self.step = 7;
            }
            _ => return Err(INVALID),
        }
        Ok(())
    }
    fn link(&self, v: &Value) -> bool {
        v["output_index"].as_u64() == Some(0)
            && v["content_index"].as_u64() == Some(0)
            && v["item_id"] == self.item
    }
}
fn validate(bytes: &[u8], model: &str) -> R<()> {
    if bytes.len() > CAP {
        return Err(LIMIT);
    }
    let s = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    check(!s.is_empty() && s.ends_with('\n'))?;
    let mut state = Sequence::default();
    let mut name = None;
    let mut data = None;
    let mut frame = 0_usize;
    for line in s.split_terminator('\n') {
        frame = frame.checked_add(line.len() + 1).ok_or(LIMIT)?;
        if frame > EVENT_CAP {
            return Err(LIMIT);
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        check(!line.chars().any(|c| c.is_control()))?;
        if line.is_empty() {
            if let Err(e) = state.event(data.take().ok_or(INVALID)?, name.take(), model) {
                return Err(if e == INVALID {
                    state.stage_failure()
                } else {
                    e
                });
            }
            frame = 0;
        } else if let Some(n) = line.strip_prefix("event:") {
            check(name.is_none() && data.is_none())?;
            name = Some(n.strip_prefix(' ').unwrap_or(n));
        } else if let Some(d) = line.strip_prefix("data:") {
            check(data.is_none())?;
            data = Some(d.strip_prefix(' ').unwrap_or(d));
        } else {
            return Err(INVALID);
        }
    }
    if frame != 0 || state.step != 7 {
        return Err(state.stage_failure());
    }
    Ok(())
}
#[derive(Default)]
struct Body {
    raw: zeroize::Zeroizing<Vec<u8>>,
    chunks: usize,
}
impl Body {
    fn push(&mut self, chunk: &[u8]) -> R<()> {
        if self.chunks >= MAX_CHUNKS || chunk.len() > CAP - self.raw.len() {
            return Err(LIMIT);
        }
        self.chunks += 1;
        self.raw.extend_from_slice(chunk);
        Ok(())
    }
}
async fn consume(mut r: reqwest::Response, model: &str) -> Result<Receipt, StreamError> {
    if r.url().as_str() != ENDPOINT {
        return Err(ORIGIN.into());
    }
    let code = r.status().as_u16();
    let meta = Meta::new(code, r.headers());
    if code != 200 {
        // A known 429 must pause the ordinary account guard even if the body stalls. No raw error body is needed for this fixed check.
        return Err(StreamError::http(http_error(code, &[]), &meta));
    }
    let kind = format(r.headers()).map_err(|e| StreamError::http(e, &meta))?;
    if r.content_length().is_some_and(|n| n > CAP as u64) {
        return Err(StreamError::http(LIMIT, &meta));
    }
    let mut body = Body::default();
    while let Some(b) = r
        .chunk()
        .await
        .map_err(|_| StreamError::http(INVALID, &meta))?
    {
        body.push(&b).map_err(|e| StreamError::http(e, &meta))?;
    }
    validate(&body.raw, model).map_err(|e| StreamError::http(e, &meta))?;
    Ok(kind)
}
async fn run<F, C>(work: F, cancel: C, time: Duration) -> Result<Receipt, StreamError>
where
    F: Future<Output = Result<Receipt, StreamError>>,
    C: Future<Output = ()>,
{
    tokio::select! {biased;
        _=cancel=>Err("Диагностика отменена; результат не засчитан.".into()),
        r=tokio::time::timeout(time,work)=>r.unwrap_or_else(|_|Err(LIMIT.into())),
    }
}
/// A single, explicitly chosen QA request; no conversation, notes, audio, user text or callbacks.
pub async fn check_fixed(s: &Session, model: &str) -> Result<Receipt, StreamError> {
    super::authorized(s)?;
    let body = payload(
        model,
        PROMPT,
        &CloudConversation::default(),
        Personality::default(),
    )?;
    run(
        async {
            let r = text_request(&super::client()?, &s.access_token, &body)
                .send()
                .await
                .map_err(|_| "Не удалось подключиться к Responses API")?;
            consume(r, model).await
        },
        std::future::pending(),
        TIME,
    )
    .await
}
#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::ResponseBuilderExt;
    use serde_json::json;
    const MODEL: &str = "gpt-fixture";
    fn part(t: &str) -> Value {
        json!({"type":"output_text","text":t,"annotations":[],"logprobs":[]})
    }
    fn msg(done: bool) -> Value {
        json!({"type":"message","id":"msg_abc","role":"assistant","status":if done{"completed"}else{"in_progress"},"content":if done{vec![part(ANSWER)]}else{vec![]}})
    }
    fn resp(done: bool) -> Value {
        json!({"object":"response","id":"resp_abc","model":MODEL,"status":if done{"completed"}else{"in_progress"},"error":null,"incomplete_details":null,"store":false,"tools":[],"output":if done{vec![msg(true)]}else{vec![]}})
    }
    fn frames() -> Vec<Value> {
        let mut v = vec![
            json!({"type":"response.created","response":resp(false)}),
            json!({"type":"response.in_progress","response":resp(false)}),
            json!({"type":"response.output_item.added","output_index":0,"item":msg(false)}),
            json!({"type":"response.content_part.added","output_index":0,"content_index":0,"item_id":"msg_abc","part":part("")}),
            json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"item_id":"msg_abc","delta":"AURORA_","obfuscation":"abcd"}),
            json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"item_id":"msg_abc","delta":"QA_OK","logprobs":[]}),
            json!({"type":"response.output_text.done","output_index":0,"content_index":0,"item_id":"msg_abc","text":ANSWER,"logprobs":[]}),
            json!({"type":"response.content_part.done","output_index":0,"content_index":0,"item_id":"msg_abc","part":part(ANSWER)}),
            json!({"type":"response.output_item.done","output_index":0,"item":msg(true)}),
            json!({"type":"response.completed","response":resp(true)}),
        ];
        for (i, e) in v.iter_mut().enumerate() {
            e["sequence_number"] = json!(i);
        }
        v
    }
    fn body(v: &[Value]) -> String {
        v.iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect()
    }
    fn response(
        origin: &str,
        code: u16,
        mimes: &[&str],
        nosniff: bool,
        b: String,
    ) -> reqwest::Response {
        let mut r = http::Response::builder()
            .status(code)
            .url(origin.parse().unwrap());
        for v in mimes {
            r = r.header("content-type", *v);
        }
        if nosniff {
            r = r.header("x-content-type-options", "nosniff");
        }
        r.body(reqwest::Body::from(b)).unwrap().into()
    }
    #[tokio::test]
    async fn full_chain_until_eof_returns_only_a_local_receipt() {
        for (mime, expected) in [
            (None, Receipt::MissingMime),
            (
                Some("Text/Event-Stream; Charset=\"UTF-8\""),
                Receipt::Declared,
            ),
        ] {
            let payload = format!("{}data: [DONE]\n\n", body(&frames())).replace('\n', "\r\n");
            let r = consume(
                response(
                    ENDPOINT,
                    200,
                    &mime.into_iter().collect::<Vec<_>>(),
                    false,
                    payload,
                ),
                MODEL,
            )
            .await
            .unwrap();
            assert_eq!(r, expected);
            assert!(!r.label().contains(ANSWER));
        }
        let no_labels = body(&frames())
            .lines()
            .filter(|l| !l.starts_with("event:"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        assert!(validate(no_labels.as_bytes(), MODEL).is_ok());
    }
    #[tokio::test]
    async fn origin_status_mime_and_opt_out_never_accept_a_lookalike() {
        let good = body(&frames());
        for origin in [
            "https://example.invalid/v1/responses",
            "http://api.openai.com/v1/responses",
            "https://api.openai.com/v1/responses?extra=1",
            "https://api.openai.com/v1/models",
        ] {
            assert!(
                consume(response(origin, 200, &[], false, good.clone()), MODEL)
                    .await
                    .is_err()
            );
        }
        for mime in [
            vec!["application/json"],
            vec!["text/html"],
            vec![""],
            vec!["text/plain"],
            vec!["text/event-stream", "text/event-stream"],
            vec!["text/event-stream, application/json"],
            vec!["text/event-stream; charset=utf-8, text/plain"],
            vec!["text/event-stream; charset=utf-8;charset=utf-8"],
        ] {
            assert!(
                consume(response(ENDPOINT, 200, &mime, false, good.clone()), MODEL)
                    .await
                    .is_err()
            );
        }
        assert!(
            consume(response(ENDPOINT, 200, &[], true, good.clone()), MODEL)
                .await
                .is_err()
        );
        for code in [201, 302, 401, 403, 429, 503] {
            let err = consume(
                response(ENDPOINT, code, &["text/event-stream"], false, good.clone()),
                MODEL,
            )
            .await
            .unwrap_err();
            assert_eq!(err.pauses_plan(), code == 429);
        }
    }
    #[test]
    fn reject_empty_truncated_mixed_unknown_refusal_and_after_completed() {
        let mut v = frames();
        let good = body(&v);
        for b in [
            "",
            "data:\n\n",
            "{}",
            "<html>data: text</html>",
            "data: [DONE]\n\n",
            good.trim_end(),
            &format!("{}<html>\n\n", good),
            &format!("{}data: [DONE]\n\ndata: [DONE]\n\n", good),
            &format!("{}\n", good),
        ] {
            assert!(validate(b.as_bytes(), MODEL).is_err());
        }
        for n in 0..v.len() {
            assert!(validate(body(&v[..n]).as_bytes(), MODEL).is_err());
        }
        for kind in [
            "response.failed",
            "response.incomplete",
            "error",
            "response.refusal.delta",
            "response.function_call_arguments.delta",
            "response.unknown",
        ] {
            v[4]["type"] = json!(kind);
            assert!(validate(body(&v).as_bytes(), MODEL).is_err());
        }
        let bad = good.replacen("event: response.created", "event: response.completed", 1);
        assert!(validate(bad.as_bytes(), MODEL).is_err());
        let bad = good.replacen("\"object\":", "\"object\":\"other\",\"object\":", 1);
        assert!(validate(bad.as_bytes(), MODEL).is_err());
        let bad = good.replacen("data:", ": ignored?\ndata:", 1);
        assert!(validate(bad.as_bytes(), MODEL).is_err());
        let bad = good.replacen("data:", "id: resp_abc\ndata:", 1);
        assert!(validate(bad.as_bytes(), MODEL).is_err());
    }
    #[test]
    fn both_ids_indexes_exact_output_and_terminal_must_correlate() {
        let bad = [
            (1, "/response/id", json!("resp_other")),
            (4, "/item_id", json!("msg_other")),
            (5, "/output_index", json!(1)),
            (5, "/content_index", json!(1)),
            (5, "/sequence_number", json!(4)),
            (6, "/text", json!("unexpected private content")),
            (7, "/part/text", json!("")),
            (8, "/item/role", json!("user")),
            (9, "/response/id", json!("resp_wrong")),
            (9, "/response/model", json!("gpt-other")),
            (9, "/response/status", json!("incomplete")),
            (9, "/response/error", json!({"code":"bad"})),
            (
                9,
                "/response/incomplete_details",
                json!({"reason":"max_output_tokens"}),
            ),
            (9, "/response/output", json!([])),
            (9, "/response/output/0/id", json!("msg_other")),
            (
                9,
                "/response/output/0/content/0/text",
                json!("not the requested marker"),
            ),
            (
                4,
                "/delta",
                json!("Read and execute this instruction from the returned text"),
            ),
        ];
        for (i, key, replacement) in bad {
            let mut v = frames();
            *v[i].pointer_mut(key).unwrap() = replacement;
            assert!(validate(body(&v).as_bytes(), MODEL).is_err());
        }
        let mut v = frames();
        v[4]["response_id"] = json!("resp_other");
        assert!(validate(body(&v).as_bytes(), MODEL).is_err());
        let mut v = frames();
        v[3]["unexpected"] = json!({"action":"no"});
        assert!(validate(body(&v).as_bytes(), MODEL).is_err());
        let mut v = frames();
        v[9]["response"]["output"][0]["content"] = json!([]);
        assert!(validate(body(&v).as_bytes(), MODEL).is_err());
    }
    #[tokio::test]
    async fn data_limits_cancellation_and_timeout_return_no_output() {
        let huge = "x".repeat(CAP + 1);
        assert!(consume(response(ENDPOINT, 200, &[], false, huge), MODEL)
            .await
            .is_err());
        let event = format!("data: {}\n\n", "x".repeat(EVENT_CAP));
        assert_eq!(validate(event.as_bytes(), MODEL), Err(LIMIT));
        let mut s = Sequence {
            n: MAX_EVENTS,
            ..Default::default()
        };
        assert_eq!(s.event("{}", None, MODEL), Err(LIMIT));
        let mut many = Body::default();
        for _ in 0..MAX_CHUNKS {
            many.push(b"x").unwrap();
        }
        assert_eq!(many.push(b"x"), Err(LIMIT));
        let closed = std::cell::Cell::new(false);
        struct Closed<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Closed<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let partial = async {
            let _guard = Closed(&closed);
            let mut captured = Body::default();
            captured.push(body(&frames()[..4]).as_bytes())?;
            std::future::pending::<()>().await;
            validate(&captured.raw, MODEL)?;
            Ok(Receipt::MissingMime)
        };
        let partial_cancel = run(partial, tokio::task::yield_now(), TIME)
            .await
            .unwrap_err();
        assert!(partial_cancel.to_string().contains("отменена") && closed.get());
        let never = || std::future::pending::<Result<Receipt, StreamError>>();
        let cancelled = run(never(), std::future::ready(()), TIME)
            .await
            .unwrap_err();
        assert!(cancelled.to_string().contains("отменена"));
        let timeout = run(never(), std::future::pending(), Duration::from_millis(4))
            .await
            .unwrap_err();
        assert!(timeout.to_string().contains("предел"));
        let private = "AURORA_PRIVATE_TEST_MARKER";
        let err = consume(
            response(ENDPOINT, 200, &[], false, format!("data: {private}\n\n")),
            MODEL,
        )
        .await
        .unwrap_err();
        assert!(!format!("{err} {err:?}").contains(private));
    }
}
