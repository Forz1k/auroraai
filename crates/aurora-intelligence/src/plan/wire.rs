//! Safe, bounded diagnostics. Never format bodies, arbitrary header values or server messages.
use reqwest::header::{HeaderMap, CONTENT_TYPE};
use serde_json::Value;

#[derive(Clone, Debug)]
pub(super) struct Meta {
    status: u16,
    mime: &'static str,
    id: Option<String>,
    shape: &'static str,
    code: Option<&'static str>,
}
impl Meta {
    pub(super) fn new(status: u16, h: &HeaderMap) -> Self {
        let mut values = h.get_all(CONTENT_TYPE).iter();
        let mime = match (values.next(), values.next()) {
            (None, _) => "отсутствует",
            (_, Some(_)) => "неоднозначный",
            // Content-Type is singleton. Never hide a comma-joined value behind the first parameter.
            (Some(v), None) if v.as_bytes().contains(&b',') => "неоднозначный",
            (Some(v), None) => v
                .to_str()
                .ok()
                .and_then(|v| v.split(';').next())
                .and_then(|v| {
                    [
                        "text/event-stream",
                        "application/json",
                        "application/problem+json",
                        "text/html",
                        "text/plain",
                        "application/octet-stream",
                    ]
                    .into_iter()
                    .find(|&m| v.trim().eq_ignore_ascii_case(m))
                })
                .unwrap_or("неизвестный"),
        };
        let mut ids = h.get_all("x-request-id").iter();
        let id = match (ids.next(), ids.next()) {
            (Some(v), None) => v
                .to_str()
                .ok()
                .filter(|s| {
                    s.strip_prefix("req_")
                        .is_some_and(|p| p.len() == 32 && p.bytes().all(|b| b.is_ascii_hexdigit()))
                })
                .map(str::to_owned),
            _ => None,
        };
        Self {
            status,
            mime,
            id,
            shape: if mime == "text/event-stream" {
                "SSE"
            } else {
                "не определена"
            },
            code: None,
        }
    }
    pub(super) fn is_sse(&self) -> bool {
        self.mime == "text/event-stream"
    }
    pub(super) fn is_json(&self) -> bool {
        matches!(self.mime, "application/json" | "application/problem+json")
    }
    /// Rejected response only: no second request, no fallthrough into the SSE decoder.
    /// Keep a small fixed prefix for a shape *hint*, never log/return content or raw headers.
    pub(super) async fn inspect_rejected_prefix(&mut self, r: &mut reqwest::Response) {
        use std::time::Duration;
        const CAP: usize = 64;
        let mut bytes = zeroize::Zeroizing::new([0u8; CAP]);
        let mut used = 0usize;
        let probe = async {
            for _ in 0..16 {
                match r.chunk().await {
                    Ok(Some(chunk)) => {
                        let n = chunk.len().min(CAP - used);
                        bytes[used..used + n].copy_from_slice(&chunk[..n]);
                        used += n;
                        if let Some(shape) = prefix_hint(&bytes[..used]) {
                            return shape;
                        }
                        if used == CAP {
                            break;
                        }
                    }
                    Ok(None) if used == 0 => return "пустое тело (EOF)",
                    Ok(None) => return "неопределённый префикс (EOF)",
                    Err(_) => return "ошибка чтения префикса",
                }
            }
            "предел диагностического префикса"
        };
        self.shape = match tokio::time::timeout(Duration::from_millis(300), probe).await {
            Ok(shape) => shape,
            Err(_) if used == 0 => "первый байт не получен за окно диагностики",
            Err(_) => "неопределённый префикс за окно диагностики",
        };
    }
    pub(super) fn classify(&mut self, data: Option<&[u8]>) {
        let Some(data) = data else {
            return;
        };
        let Ok(value) = serde_json::from_slice::<Value>(data) else {
            self.shape = if data.is_empty() {
                "пустой ответ"
            } else {
                "не JSON"
            };
            return;
        };
        self.shape = if value["error"].is_object() {
            "JSON error"
        } else if value.get("detail").is_some() {
            "JSON detail"
        } else {
            "JSON"
        };
        const CODES: &[&str] = &[
            "subscription_sharing_usage_limit_exceeded",
            "subscription_sharing_user_not_eligible",
            "subscription_sharing_usage_unavailable",
            "subscription_sharing_unsupported_capability",
            "subscription_sharing_route_not_supported",
            "subscription_sharing_invalid_user",
            "chatpass_v2_scope_not_authorized",
            "chatpass_v2_invalid_authorization_context",
            "subscription_sharing_user_unavailable",
        ];
        self.code = value["error"]["code"].as_str().map(|s| {
            CODES
                .iter()
                .copied()
                .find(|known| *known == s)
                .unwrap_or("неизвестный")
        });
    }
}

/// Syntax hint only. Even a perfect SSE transcript without the required MIME is rejected.
fn prefix_hint(bytes: &[u8]) -> Option<&'static str> {
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let b = b.trim_ascii_start();
    if b.starts_with(b"data:") || b.starts_with(b"event:") {
        Some("префикс поля SSE (не подтверждено)")
    } else {
        match b.first() {
            Some(b'{' | b'[') => Some("JSON-подобный префикс (не подтверждено)"),
            Some(b'<') => Some("префикс разметки (не подтверждено)"),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct StreamError {
    reason: &'static str,
    meta: Option<Meta>,
}
impl StreamError {
    pub(super) fn http(reason: &'static str, meta: &Meta) -> Self {
        Self {
            reason,
            meta: Some(meta.clone()),
        }
    }
    pub fn pauses_plan(&self) -> bool {
        matches!(self.reason, super::LIMIT | super::RATE)
    }
}
impl From<&'static str> for StreamError {
    fn from(reason: &'static str) -> Self {
        Self { reason, meta: None }
    }
}
impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason)?;
        if let Some(m) = &self.meta {
            write!(
                f,
                " [HTTP {}; Content-Type: {}; тип ответа: {}",
                m.status, m.mime, m.shape
            )?;
            if let Some(code) = m.code {
                write!(f, "; код: {code}")?
            }
            if let Some(id) = &m.id {
                write!(f, "; request ID: {id}")?
            }
            f.write_str("]")?;
        }
        Ok(())
    }
}
impl std::error::Error for StreamError {}
