//! Secrets remain protected with current-user DPAPI; no plaintext fallback.
//! Caller stores complete encrypted records atomically. No provider URL/env overrides.
use crate::Result;
#[cfg(windows)]
fn crypt(data: &[u8], protect: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    if data.is_empty() || data.len() > 262144 {
        return Err("Недопустимый размер записи");
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input lives through this synchronous call; API reads input, writes
    // out into its LocalAlloc buffer. No machine-wide or interactive flags.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 {
        return Err("Windows не смогла защитить или открыть учётные данные");
    }
    if out.pbData.is_null() {
        return Err("Пустой ответ DPAPI");
    }
    if out.cbData as usize > 262144 {
        // SAFETY: owned LocalAlloc buffer returned by the successful DPAPI call.
        unsafe {
            LocalFree(out.pbData.cast());
        }
        return Err("Запись DPAPI превышает допустимый размер");
    }
    // SAFETY: success supplies cbData initialized bytes; copy before clearing
    // the decrypted temporary buffer and releasing it with its matching allocator.
    let result = unsafe {
        let s = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = s.to_vec();
        use zeroize::Zeroize;
        s.zeroize();
        LocalFree(out.pbData.cast());
        v
    };
    Ok(result)
}
#[cfg(not(windows))]
fn crypt(_: &[u8], _: bool) -> Result<Vec<u8>> {
    Err("Защищённое хранилище требует Windows DPAPI")
}
pub fn save(s: &crate::Session) -> Result<Vec<u8>> {
    let plain =
        zeroize::Zeroizing::new(serde_json::to_vec(s).map_err(|_| "Ошибка сохранения сессии")?);
    crypt(&plain, true)
}
pub fn load(cipher: &[u8]) -> Result<crate::Session> {
    let plain = zeroize::Zeroizing::new(crypt(cipher, false)?);
    serde_json::from_slice(&plain).map_err(|_| "Некорректная запись сессии")
}
#[cfg(windows)]
pub fn open_browser(url: &url::Url) -> Result<()> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    if url.origin().ascii_serialization() != "https://auth.openai.com"
        || url.path() != "/api/accounts/authorize"
    {
        return Err("Адрес авторизации отклонён");
    }
    let u: Vec<u16> = url.as_str().encode_utf16().chain([0]).collect();
    let op: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    // SAFETY: fixed HTTPS destination; NUL-terminated buffers live through
    // ShellExecuteW. The browser receives a URL, never shell commands or tokens.
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            u.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if rc as isize <= 32 {
        Err("Не удалось открыть системный браузер")
    } else {
        Ok(())
    }
}
#[cfg(not(windows))]
pub fn open_browser(_: &url::Url) -> Result<()> {
    Err("Вход из приложения поддерживается только в Windows")
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn windows_dpapi_roundtrip_and_modified_ciphertext_reject() {
        let s = crate::Session {
            client_id: "test-local".into(),
            subject: "fixture".into(),
            email: None,
            scopes: "openid".into(),
            expires_at: 1,
            earliest_refresh: 0,
            id_token: None,
            access_token: "test-only-credential-do-not-log".into(),
            refresh_token: Some("test-refresh".into()),
        };
        let mut cipher = save(&s).unwrap();
        assert!(!cipher
            .windows(s.access_token.len())
            .any(|x| x == s.access_token.as_bytes()));
        let round = load(&cipher).unwrap();
        assert_eq!(round.subject, s.subject);
        assert_eq!(round.access_token, s.access_token);
        let last = cipher.len() - 1;
        cipher[last] ^= 1;
        assert!(load(&cipher).is_err());
    }
}
