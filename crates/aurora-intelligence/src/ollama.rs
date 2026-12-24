//! Inspect Ollama's *local* tag catalog before supplying a prompt or memory.
//! Ollama also lists remote models/aliases; the "cloud" suffix is not sufficient.
use crate::{bounded, Result};
use reqwest::{Client, Url};
use serde_json::Value;
pub fn local_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && !s.to_ascii_lowercase().contains("cloud")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:".contains(&b))
}
fn parse(bytes: &[u8]) -> Result<Vec<String>> {
    let doc: Value =
        serde_json::from_slice(bytes).map_err(|_| "Некорректный локальный каталог Ollama")?;
    let rows = doc["models"]
        .as_array()
        .filter(|a| a.len() <= 4096)
        .ok_or("Некорректный локальный каталог Ollama")?;
    let mut list = vec![];
    for row in rows {
        let Some(name) = row["name"].as_str().filter(|s| local_name(s)) else {
            continue;
        };
        if ["remote_host", "remote_model"].iter().any(|k| {
            row.get(k)
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
        }) {
            continue;
        }
        // With older Ollama, fail closed for empty remote manifests or ambiguous entries.
        if !row["size"].as_u64().is_some_and(|v| v > 0)
            || !row["digest"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            || !matches!(
                row["details"]["format"].as_str(),
                Some("gguf" | "safetensors")
            )
        {
            continue;
        }
        if !list.iter().any(|s| s == name) {
            list.push(name.to_owned())
        }
    }
    Ok(list)
}
/// The core passes its own fixed chat/embedding base. The mutable endpoint in
/// tests is a loopback fixture; redirect following and system proxies are off.
pub async fn catalog(endpoint: &str) -> Result<Vec<String>> {
    let mut u = Url::parse(endpoint).map_err(|_| "Некорректный локальный адрес")?;
    if u.scheme() != "http"
        || u.host_str() != Some("127.0.0.1")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err("Ollama должна работать на 127.0.0.1");
    }
    u.set_path("/api/tags");
    let c = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|_| "Не удалось создать локальный клиент")?;
    let r = c
        .get(u)
        .send()
        .await
        .map_err(|_| "Локальный сервер Ollama недоступен")?;
    if r.status() != 200 {
        return Err("Не удалось получить локальный каталог Ollama");
    }
    parse(&bounded(r, 1_048_576).await?)
}
pub async fn require_local(endpoint: &str, model: &str) -> Result<()> {
    if !local_name(model) {
        return Err("Модель не разрешена для локального режима");
    }
    let tagged = if model.contains(':') {
        model.to_string()
    } else {
        format!("{model}:latest")
    };
    if !catalog(endpoint)
        .await?
        .iter()
        .any(|m| m == model || m == &tagged)
    {
        return Err("Локальная модель не подтверждена каталогом Ollama; текст не отправлен");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exclude_remote_alias_and_empty_manifest() {
        let base = json!({"name":"fixture:latest","size":1,"digest":"a".repeat(64),"details":{"format":"gguf"}});
        let mut alias = base.clone();
        alias["name"] = json!("looks-local:latest");
        alias["remote_host"] = json!("https://example.invalid");
        let mut old = base.clone();
        old["details"]["format"] = Value::Null;
        assert_eq!(
            parse(&serde_json::to_vec(&json!({"models":[alias,old,base]})).unwrap()).unwrap(),
            vec!["fixture:latest"]
        );
    }
    #[tokio::test]
    async fn external_catalog_rejected_without_transport() {
        assert!(catalog("https://example.invalid/api/chat").await.is_err());
    }
}
