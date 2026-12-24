//! Public-client Sign in with ChatGPT. All production destinations are constants.
use crate::{bounded, client, now, Result, Session};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use reqwest::Client;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

const ISS: &str = "https://auth.openai.com";
const AUTH: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const DISCOVERY: &str = "https://auth.openai.com/.well-known/openid-configuration";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const DYNAMIC: &str = "dynamic_agent_client";
fn secret() -> Result<String> {
    let mut b = [0u8; 32];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| "Нет системного источника случайных чисел")?;
    Ok(B64.encode(b))
}
struct Attempt {
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
    client: Option<String>,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        self.state.zeroize();
        self.nonce.zeroize();
        self.verifier.zeroize();
    }
}
impl Attempt {
    fn new(port: u16, prior: Option<&Session>) -> Result<Self> {
        Ok(Self {
            state: secret()?,
            nonce: secret()?,
            verifier: secret()?,
            redirect: format!("http://127.0.0.1:{port}/auth/callback"),
            client: prior.map(|s| s.client_id.clone()),
        })
    }
    fn url(&self, host: &str) -> Result<Url> {
        if !host.starts_with("urn:uuid:") || uuid::Uuid::parse_str(&host[9..]).is_err() {
            return Err("Некорректный ID установки");
        }
        let mut u = Url::parse(AUTH).map_err(|_| "Ошибка конфигурации")?;
        let challenge =
            B64.encode(digest::digest(&digest::SHA256, self.verifier.as_bytes()).as_ref());
        {
            let mut q = u.query_pairs_mut();
            q.extend_pairs([
                ("client_id", self.client.as_deref().unwrap_or(DYNAMIC)),
                ("ext_agent_host_id", host),
                ("response_type", "code"),
                ("redirect_uri", &self.redirect),
                ("scope", SCOPES),
                ("resource", RESOURCE),
                ("state", &self.state),
                ("nonce", &self.nonce),
                ("code_challenge_method", "S256"),
                ("code_challenge", &challenge),
            ]);
            if self.client.is_none() {
                q.append_pair("agent_name_hint", "Aurora AI");
            }
        }
        Ok(u)
    }
    fn parse(&self, target: &str) -> Result<Option<(String, String)>> {
        let Some(params) = target.strip_prefix("/auth/callback?") else {
            return Ok(None);
        };
        if target.contains('#') || target.len() > 8192 {
            return Ok(None);
        }
        let mut vals = std::collections::BTreeMap::new();
        for (k, v) in url::form_urlencoded::parse(params.as_bytes()) {
            if vals.insert(k.into_owned(), v.into_owned()).is_some() {
                return Ok(None);
            }
        }
        if vals.get("state") != Some(&self.state) {
            return Ok(None);
        }
        if vals.contains_key("error") {
            return Err("Вход не завершён: разрешение не выдано");
        }
        if vals.get("iss").is_some_and(|s| s != ISS) {
            return Err("Неожиданный издатель");
        }
        let id = match (self.client.as_deref(), vals.get("client_id")) {
            (Some(old), Some(new)) if old != new => return Err("Регистрация изменилась"),
            (Some(old), _) => old.to_string(),
            (None, Some(new)) => new.clone(),
            _ => return Err("Не получен ID регистрации"),
        };
        if id == DYNAMIC || !opaque_id(&id) {
            return Err("Недопустимый ID регистрации");
        }
        let code = vals
            .remove("code")
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .ok_or("Код авторизации отсутствует")?;
        Ok(Some((id, code)))
    }
}
fn opaque_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
async fn callback(listener: TcpListener, a: &Attempt) -> Result<(String, String)> {
    let expected = listener
        .local_addr()
        .map_err(|_| "Нет loopback")?
        .to_string();
    loop {
        let (mut s, peer) = listener.accept().await.map_err(|_| "Ошибка loopback")?;
        if !peer.ip().is_loopback() {
            continue;
        }
        let read = timeout(Duration::from_secs(2), async {
            let mut head = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = s.read(&mut buf).await.ok()?;
                if n == 0 || head.len() + n > 12288 {
                    return None;
                }
                head.extend_from_slice(&buf[..n]);
                if head.windows(4).any(|p| p == b"\r\n\r\n") {
                    break;
                }
            }
            let raw = std::str::from_utf8(&head).ok()?;
            let mut lines = raw.split("\r\n");
            let mut first = lines.next()?.split(' ');
            if first.next() != Some("GET") {
                return None;
            }
            let target = first.next()?;
            if first.next() != Some("HTTP/1.1") || first.next().is_some() {
                return None;
            }
            let hosts: Vec<_> = lines
                .take_while(|l| !l.is_empty())
                .filter_map(|l| l.split_once(':'))
                .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
                .map(|(_, v)| v.trim())
                .collect();
            if hosts != [expected.as_str()] {
                return None;
            }
            Some(a.parse(target))
        })
        .await;
        let result = match read {
            Ok(Some(Ok(Some(v)))) => Ok(v),
            Ok(Some(Err(e))) => Err(e),
            _ => continue,
        };
        let _=timeout(Duration::from_millis(500),s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nReturn to Aurora to see the result.")).await;
        return result;
    }
}

#[derive(Deserialize)]
struct Reply {
    access_token: String,
    token_type: String,
    expires_in: u64,
    refresh_token: Option<String>,
    id_token: Option<String>,
    scope: Option<String>,
    earliest_refresh_at: Option<serde_json::Value>,
}
impl Drop for Reply {
    fn drop(&mut self) {
        self.access_token.zeroize();
        if let Some(t) = &mut self.refresh_token {
            t.zeroize()
        }
        if let Some(t) = &mut self.id_token {
            t.zeroize()
        }
    }
}
fn refresh_after(r: &Reply, expires: u64) -> u64 {
    // Older servers omit this field. If its representation is unknown, do not
    // refresh early: use actual expiry. Avoid retry timers entirely.
    r.earliest_refresh_at
        .as_ref()
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(expires)
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
    email: Option<String>,
    nonce: Option<String>,
    azp: Option<String>,
    aud: serde_json::Value,
}
fn verify(compact: &str, keys: &JwkSet, id: &str, nonce: Option<&str>) -> Result<Claims> {
    let h = decode_header(compact).map_err(|_| "Некорректный ID-токен")?;
    if h.alg != Algorithm::RS256 {
        return Err("Неподдерживаемая подпись ID-токена");
    }
    let key = keys
        .find(
            h.kid
                .as_deref()
                .ok_or("В ID-токене нет идентификатора ключа")?,
        )
        .ok_or("Неизвестный ключ издателя")?;
    let k = DecodingKey::from_jwk(key).map_err(|_| "Некорректный ключ издателя")?;
    let mut v = Validation::new(Algorithm::RS256);
    v.set_issuer(&[ISS]);
    v.set_audience(&[id]);
    v.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
    v.validate_nbf = true;
    v.leeway = 5;
    let c = decode::<Claims>(compact, &k, &v)
        .map_err(|_| "Проверка подписи или утверждений ID-токена не пройдена")?
        .claims;
    if c.sub.is_empty()
        || c.sub.len() > 512
        || nonce.is_some_and(|n| c.nonce.as_deref() != Some(n))
        || c.azp.as_ref().is_some_and(|s| s != id)
        || (c.aud.as_array().is_some_and(|a| a.len() > 1) && c.azp.as_deref() != Some(id))
    {
        return Err("ID-токен не соответствует попытке входа");
    }
    Ok(c)
}
async fn identity(c: &Client, t: &str, id: &str, n: Option<&str>) -> Result<Claims> {
    let r = c
        .get(JWKS)
        .send()
        .await
        .map_err(|_| "Не удалось получить JWKS")?;
    if !r.status().is_success() {
        return Err("Сервис ключей недоступен");
    }
    let keys =
        serde_json::from_slice(&bounded(r, 262144).await?).map_err(|_| "Некорректный JWKS")?;
    verify(t, &keys, id, n)
}
async fn tokens(c: &Client, fields: &[(&str, &str)]) -> Result<Reply> {
    let r = c
        .post(TOKEN)
        .form(fields)
        .send()
        .await
        .map_err(|_| "Не удалось подключиться к авторизации")?;
    if r.status() != 200 {
        return Err(
            "Не удалось обновить или получить сессию. При необходимости выполните вход заново",
        );
    }
    let body = Zeroizing::new(bounded(r, 131072).await?);
    let t: Reply = serde_json::from_slice(&body).map_err(|_| "Некорректный ответ авторизации")?;
    if !t.token_type.eq_ignore_ascii_case("Bearer")
        || t.access_token.is_empty()
        || t.expires_in == 0
        || t.expires_in > 31 * 86400
    {
        return Err("Некорректные данные сессии");
    }
    Ok(t)
}
pub async fn signin(
    host: &str,
    prior: Option<&Session>,
    open: impl FnOnce(&Url) -> Result<()>,
) -> Result<Session> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| "Не удалось открыть локальный callback")?;
    let a = Attempt::new(
        listener.local_addr().map_err(|_| "Нет loopback")?.port(),
        prior,
    )?;
    let mut url = a.url(host)?;
    if let Some(s) = prior {
        if let Some(hint) = s.id_token.as_deref() {
            url.query_pairs_mut().append_pair("id_token_hint", hint);
        }
    }
    open(&url)?;
    drop(url);
    let (id, code) = timeout(Duration::from_secs(180), callback(listener, &a))
        .await
        .map_err(|_| "Время ожидания входа истекло")??;
    let code = Zeroizing::new(code);
    let c = client()?;
    let mut r = tokens(
        &c,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &a.verifier),
            ("redirect_uri", &a.redirect),
            ("client_id", &id),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    let claims = identity(
        &c,
        r.id_token.as_deref().ok_or("Нет ID-токена")?,
        &id,
        Some(&a.nonce),
    )
    .await?;
    if prior.is_some_and(|s| s.client_id != id || s.subject != claims.sub) {
        return Err("Выполнен вход в другой аккаунт; прежняя сессия сохранена");
    }
    let expiry = now()? + r.expires_in;
    if !r
        .scope
        .as_deref()
        .is_some_and(|s| s.split_ascii_whitespace().any(|x| x == "openid"))
    {
        return Err("Отсутствует область openid");
    }
    Ok(Session {
        earliest_refresh: refresh_after(&r, expiry),
        id_token: r.id_token.take(),
        subject: claims.sub,
        email: claims.email,
        client_id: id,
        scopes: r.scope.take().unwrap_or_default(),
        expires_at: expiry,
        access_token: std::mem::take(&mut r.access_token),
        refresh_token: r.refresh_token.take(),
    })
}
pub async fn refresh(s: &Session) -> Result<Session> {
    let c = client()?;
    let refresh = s
        .refresh_token
        .as_deref()
        .ok_or("Требуется повторный вход")?;
    let mut r = tokens(
        &c,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &s.client_id),
            ("refresh_token", refresh),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    if let Some(t) = r.id_token.as_deref() {
        let claims = identity(&c, t, &s.client_id, None).await?;
        if claims.sub != s.subject {
            return Err("Аккаунт изменился");
        }
    }
    if r.refresh_token.as_deref().is_none_or(str::is_empty) {
        return Err("Обновление не вернуло новый refresh token: требуется повторный вход");
    }
    let expiry = now()? + r.expires_in;
    Ok(Session {
        earliest_refresh: refresh_after(&r, expiry),
        id_token: r.id_token.take().or_else(|| s.id_token.clone()),
        subject: s.subject.clone(),
        email: s.email.clone(),
        client_id: s.client_id.clone(),
        scopes: r.scope.take().unwrap_or_else(|| s.scopes.clone()),
        expires_at: expiry,
        access_token: std::mem::take(&mut r.access_token),
        refresh_token: r.refresh_token.take(),
    })
}
pub async fn revoke(s: &Session) -> Result<()> {
    let refresh = s
        .refresh_token
        .as_deref()
        .ok_or("Нет токена обновления для отзыва")?;
    let c = client()?;
    let r = c
        .get(DISCOVERY)
        .send()
        .await
        .map_err(|_| "Отзыв не подтверждён: нет связи с издателем")?;
    if r.status() != 200 {
        return Err("Отзыв не подтверждён: метаданные недоступны");
    }
    let doc: serde_json::Value = serde_json::from_slice(&bounded(r, 65536).await?)
        .map_err(|_| "Неверные метаданные авторизации")?;
    if doc["issuer"] != ISS {
        return Err("Неверный издатель метаданных");
    }
    let u = Url::parse(
        doc["revocation_endpoint"]
            .as_str()
            .ok_or("Нет адреса отзыва")?,
    )
    .map_err(|_| "Некорректный адрес отзыва")?;
    if u.origin().ascii_serialization() != ISS
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || u.query().is_some()
    {
        return Err("Недоверенный адрес отзыва");
    }
    let r = c
        .post(u)
        .form(&[
            ("client_id", s.client_id.as_str()),
            ("token", refresh),
            ("token_type_hint", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|_| "Отзыв доступа не подтверждён")?;
    if r.status() != 200 {
        return Err("Отзыв доступа не подтверждён");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registration_and_binding() {
        let mut a = Attempt::new(9876, None).unwrap();
        let u = a
            .url("urn:uuid:151141d7-3ded-4bfc-a117-36068981d301")
            .unwrap();
        assert_eq!(u.host_str(), Some("auth.openai.com"));
        assert!(!u.as_str().contains(&a.verifier));
        assert!(u.as_str().contains("S256"));
        let s = a.state.clone();
        let cb = |suffix: &str| format!("/auth/callback?state={s}&{suffix}");
        assert!(a.parse(&cb("code=C")).is_err());
        assert!(a
            .parse(&cb("code=C&client_id=dynamic_agent_client"))
            .is_err());
        assert!(a
            .parse(&cb("code=C&client_id=ok&state=x"))
            .unwrap()
            .is_none());
        assert!(a.parse("/auth/callback?state=x&code=C").unwrap().is_none());
        assert!(a.parse(&cb("error=access_denied")).is_err());
        assert_eq!(
            a.parse(&cb("client_id=oaiapp_1&code=C")).unwrap(),
            Some(("oaiapp_1".into(), "C".into()))
        );
        a.client = Some("old".into());
        assert!(a.parse(&cb("client_id=new&code=C")).is_err());
        assert_eq!(
            a.parse(&cb("code=K")).unwrap(),
            Some(("old".into(), "K".into()))
        );
    }
}
#[cfg(test)]
mod protocol_checks {
    use super::*;
    use serde_json::Value;
    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/oidc-public-fixtures.json")).unwrap()
    }
    #[test]
    fn validates_signed_claims_and_signature() {
        let f = fixture();
        let jwks: JwkSet = serde_json::from_value(f["jwks"].clone()).unwrap();
        for (name, v) in f["cases"].as_object().unwrap() {
            assert_eq!(
                verify(
                    v.as_str().unwrap(),
                    &jwks,
                    "fixture-client",
                    Some("fixture-nonce")
                )
                .is_ok(),
                name == "valid",
                "{name}"
            );
        }
        let s = f["cases"]["valid"].as_str().unwrap();
        let (pos, _) = s.rsplit_once('.').unwrap();
        let corrupt = format!("{pos}.{}", B64.encode([42u8; 256]));
        assert!(verify(&corrupt, &jwks, "fixture-client", Some("fixture-nonce")).is_err());
        let (_, suffix) = s.split_once('.').unwrap();
        let wrong_alg = format!(
            "{}.{}",
            B64.encode(br#"{"alg":"HS256","kid":"aurora-fixture"}"#),
            suffix
        );
        assert!(verify(&wrong_alg, &jwks, "fixture-client", Some("fixture-nonce")).is_err());
    }
    #[tokio::test]
    async fn real_loopback_rejects_wrong_host_and_accepts_bound_callback() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let a = Attempt::new(addr.port(), None).unwrap();
        let target = format!(
            "/auth/callback?code=fixture&state={}&client_id=fixture-client",
            a.state
        );
        let t = tokio::spawn(async move { callback(l, &a).await });
        for host in ["unrelated.invalid".to_owned(), addr.to_string()] {
            let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
            s.write_all(format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut result = String::new();
            timeout(Duration::from_secs(2), s.read_to_string(&mut result))
                .await
                .unwrap()
                .unwrap();
            if host == "unrelated.invalid" {
                assert!(result.is_empty());
            } else {
                assert!(result.starts_with("HTTP/1.1 200"));
                assert!(!result.contains("fixture-client"));
            }
        }
        assert_eq!(
            t.await.unwrap().unwrap(),
            ("fixture-client".into(), "fixture".into())
        );
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());
    }
    #[tokio::test]
    async fn cancel_wait_closes_callback_listener() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let a = Attempt::new(addr.port(), None).unwrap();
        let t = tokio::spawn(async move { callback(l, &a).await });
        tokio::task::yield_now().await;
        t.abort();
        assert!(t.await.is_err());
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());
    }
}
