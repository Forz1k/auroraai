use super::utility::{self, App, Observed};
use crate::Result;
use std::{os::windows::fs::MetadataExt, path::PathBuf, process::Command, time::Duration};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{SystemInformation::GetSystemDirectoryW, Threading::GetSystemTimes},
    UI::WindowsAndMessaging::*,
};

#[derive(Debug, Clone, Copy)]
pub enum Media {
    Louder,
    Quieter,
    Mute,
    Toggle,
    Next,
    Previous,
}

pub(super) fn system_dir() -> Result<PathBuf> {
    let mut buf = [0u16; 512];
    // SAFETY: the buffer lives across this synchronous call, size is in UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("Каталог Windows не определён".into());
    }
    Ok(PathBuf::from(String::from_utf16(&buf[..len])?))
}
fn path_root() -> Result<PathBuf> {
    let path = PathBuf::from(
        std::env::var_os("AURORA_FILES").ok_or("Папка не разрешена. Настройте AURORA_FILES.")?,
    );
    if !path.is_absolute()
        || path.parent().is_none()
        || path.to_string_lossy().starts_with("\\")
        || !path.is_dir()
    {
        return Err("Нужна локальная папка".into());
    }
    Ok(path.canonicalize()?)
}
fn validate_file(root: &std::path::Path, name: &str) -> Result<PathBuf> {
    if name.len() > 180
        || name.contains([':', '/', '\\'])
        || name.starts_with('.')
        || !name.to_ascii_lowercase().ends_with(".txt")
        || name.chars().any(|c| c.is_control())
    {
        return Err("Разрешены только имена TXT из выбранной папки".into());
    }
    let path = root.join(name);
    let metadata = path.symlink_metadata()?;
    if metadata.file_attributes() & 0x400 != 0
        || !metadata.is_file()
        || path.canonicalize()?.parent() != Some(root)
    {
        return Err("Ссылка или неподходящий файл".into());
    }
    Ok(path)
}
pub fn search(query: String) -> Result<String> {
    let root = path_root()?;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&root)?.take(1000) {
        let name = entry?.file_name().to_string_lossy().to_string();
        if name.to_lowercase().contains(&query.to_lowercase())
            && validate_file(&root, &name).is_ok()
        {
            names.push(name);
            if names.len() == 30 {
                break;
            }
        }
    }
    Ok(if names.is_empty() {
        "Нет совпадений".to_string()
    } else {
        names.join("\n")
    })
}
pub fn open_text(name: &str) -> Result<String> {
    let mut cmd = utility::app_command(App::Notepad)?;
    cmd.arg(validate_file(&path_root()?, name)?);
    spawn(cmd)
}
pub fn folder() -> Result<String> {
    let mut cmd = Command::new(
        system_dir()?
            .parent()
            .ok_or("Нет Windows")?
            .join("explorer.exe"),
    );
    cmd.arg(path_root()?);
    spawn(cmd)
}
fn spawn(cmd: Command) -> Result<String> {
    let (child, state) = utility::spawn_once(cmd)?;
    match state {
        Observed::ExitedError => return Err("Приложение завершилось с ошибкой".into()),
        Observed::UnknownAfterSpawn => {
            return Err("Процесс создан, но его состояние недоступно".into())
        }
        _ => (),
    }
    Ok(format!(
        "Создан процесс PID {}. Открытие окна не подтверждено.",
        child.id()
    ))
}
pub fn media(action: Media) -> Result<String> {
    let code = match action {
        Media::Mute => 8,
        Media::Quieter => 9,
        Media::Louder => 10,
        Media::Next => 11,
        Media::Previous => 12,
        Media::Toggle => 14,
    };
    let mut reply = 0;
    // SAFETY: only fixed APPCOMMAND identifiers are sent. The output lives through the call.
    let ok = unsafe {
        let target = GetForegroundWindow();
        if target.is_null() {
            return Err("Нет активного окна".into());
        }
        SendMessageTimeoutW(
            target,
            WM_APPCOMMAND,
            target as usize,
            code << 16,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            150,
            &mut reply,
        )
    };
    if ok == 0 || reply == 0 {
        return Err("Окно не подтвердило команду мультимедиа".into());
    }
    Ok("Окно приняло команду. Изменение состояния плеера или громкости не проверено.".into())
}
pub async fn minimize() -> Result<String> {
    // SAFETY: calls use the foreground HWND and request only minimization.
    let target = unsafe { GetForegroundWindow() };
    if target.is_null() || unsafe { ShowWindowAsync(target, SW_MINIMIZE) } == 0 {
        return Err("Нет активного окна".into());
    }
    tokio::time::sleep(Duration::from_millis(160)).await;
    // SAFETY: IsIconic accepts invalidated handles and returns false.
    if unsafe { IsIconic(target) } == 0 {
        return Err("Сворачивание не подтверждено".into());
    }
    Ok("Активное окно свёрнуто".into())
}
pub(super) fn snapshot() -> Result<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: unique writable outputs for the duration of the call.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let as_num = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    Ok((
        as_num(idle),
        as_num(kernel)
            .checked_add(as_num(user))
            .ok_or("Недопустимый счётчик CPU")?,
    ))
}
pub async fn load() -> Result<String> {
    let (idle, total) = snapshot()?;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let (i, t) = snapshot()?;
    let diff = t.saturating_sub(total);
    if diff == 0 {
        return Err("Нет данных CPU".into());
    }
    Ok(format!(
        "CPU {:.1}%. {}",
        100. * diff.saturating_sub(i.saturating_sub(idle)) as f64 / diff as f64,
        crate::system()?
    ))
}
