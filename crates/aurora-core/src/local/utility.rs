//! Two fixed Windows inbox utilities. No target, argument, directory, environment
//! or access token can be supplied by a plan. This module has no terminate API.
use super::windows::system_dir;
use crate::Result;
use std::{
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    process::{Child, Command, Stdio},
    time::Instant,
};
use windows_sys::Win32::{
    Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum App {
    Notepad,
    Calculator,
}
impl App {
    pub(super) fn from_noun(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "блокнот" => Some(Self::Notepad),
            "калькулятор" => Some(Self::Calculator),
            _ => None,
        }
    }
    pub(super) fn noun(self) -> &'static str {
        match self {
            Self::Notepad => "блокнот",
            Self::Calculator => "калькулятор",
        }
    }
    fn leaf(self) -> &'static str {
        match self {
            Self::Notepad => "notepad.exe",
            Self::Calculator => "calc.exe",
        }
    }
}
/// Both the old selected-TXT action and the new reviewed, argument-free action
/// resolve the fixed binary from the same authoritative Windows directory.
pub(super) fn app_command(app: App) -> Result<Command> {
    Ok(Command::new(system_dir()?.join(app.leaf())))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Observed {
    Running,
    ExitedOk,
    ExitedError,
    UnknownAfterSpawn,
}
pub(super) fn spawn_once(mut cmd: Command) -> std::io::Result<(Child, Observed)> {
    let mut child = cmd.spawn()?;
    let state = match child.try_wait() {
        Ok(None) => Observed::Running,
        Ok(Some(s)) if s.success() => Observed::ExitedOk,
        Ok(Some(_)) => Observed::ExitedError,
        Err(_) => Observed::UnknownAfterSpawn,
    };
    Ok((child, state))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Handoff {
    RevokedBeforeLaunch,
    DeniedToken,
    UnavailablePath,
    BeforeDeadlineExpired,
    CreateUnconfirmed,
    Created(Observed),
}
impl Handoff {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::RevokedBeforeLaunch => "not_started_cancelled",
            Self::DeniedToken => "not_started_token",
            Self::UnavailablePath => "not_started_path",
            Self::BeforeDeadlineExpired => "not_started_timeout",
            Self::CreateUnconfirmed => "creation_unconfirmed",
            Self::Created(Observed::Running) => "created_running",
            Self::Created(Observed::ExitedOk) => "created_exited_zero",
            Self::Created(Observed::ExitedError) => "created_exited_error",
            Self::Created(Observed::UnknownAfterSpawn) => "created_state_unknown",
        }
    }
    pub(super) fn details(self) -> &'static str {
        match self {
            Self::RevokedBeforeLaunch=>"Запуск отменён до передачи Windows.",
            Self::DeniedToken=>"Запуск не начат: процесс повышен или не удалось проверить его права.",
            Self::UnavailablePath=>"Запуск не начат: штатный исполняемый файл или его каталог недоступен либо не прошёл проверку.",
            Self::BeforeDeadlineExpired=>"Запуск не начат: срок плана истёк до передачи Windows.",
            Self::CreateUnconfirmed=>"Windows не подтвердила создание процесса. Повтора не будет.",
            Self::Created(Observed::Running)=>"Windows создала процесс. При немедленной проверке он ещё работал. Наличие окна не проверялось.",
            Self::Created(Observed::ExitedOk)=>"Windows создала процесс; он сразу завершился с кодом 0. Возможна передача другому приложению. Наличие окна не проверялось.",
            Self::Created(Observed::ExitedError)=>"Windows создала процесс, но он сразу завершился с ошибкой. Открытие окна не подтверждено; повтора не будет.",
            Self::Created(Observed::UnknownAfterSpawn)=>"Windows создала процесс, но проверить его дальнейшее состояние не удалось. Наличие окна не проверялось; повтора не будет.",
        }
    }
    pub(super) fn accepted(self) -> bool {
        matches!(self, Self::Created(Observed::Running | Observed::ExitedOk))
    }
}
fn ordinary_token() -> bool {
    let mut raw = std::ptr::null_mut();
    // SAFETY: pseudo-handle refers to this process; valid out-pointer for a
    // newly owned token handle, queried without requesting any privilege change.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 || raw.is_null()
    {
        return false;
    }
    // SAFETY: OpenProcessToken succeeded, returning one owned, non-null handle.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut flag = TOKEN_ELEVATION::default();
    let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    let mut written = 0;
    // SAFETY: writable buffer of the type and size required by TokenElevation.
    // The RAII guard owns the handle throughout this non-retaining call.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            std::ptr::from_mut(&mut flag).cast(),
            size,
            &mut written,
        )
    };
    ok != 0 && written == size && flag.TokenIsElevated == 0
}
fn directory_shape(dir: &Path) -> bool {
    let mut c = dir.components();
    matches!(c.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        && matches!(c.next(), Some(Component::RootDir))
        && c.all(|p| matches!(p, Component::Normal(_)))
        && dir
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("system32"))
}
fn reviewed_command(app: App) -> Result<Command> {
    let mut cmd = app_command(app)?;
    let path = Path::new(cmd.get_program());
    let dir = path.parent().ok_or("Нет системного каталога")?.to_owned();
    if !directory_shape(&dir) || dir.parent().is_none_or(|p| p.parent().is_none()) {
        return Err("Неожиданный системный каталог".into());
    }
    for parent in dir.ancestors() {
        let m = parent.symlink_metadata()?;
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
            return Err("Путь не поддерживается".into());
        }
    }
    let file = path.symlink_metadata()?;
    if !file.is_file() || file.file_attributes() & 0x400 != 0 {
        return Err("Неподдерживаемый тип файла".into());
    }
    let root = dir.parent().ok_or("Нет каталога Windows")?;
    cmd.current_dir(&dir)
        .env_clear()
        .env("SystemRoot", root)
        .env("WINDIR", root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}
pub(super) fn launch(app: App, until: Instant, cancelled: impl Fn() -> bool) -> Handoff {
    if cancelled() {
        return Handoff::RevokedBeforeLaunch;
    }
    if !ordinary_token() {
        return Handoff::DeniedToken;
    }
    let Ok(cmd) = reviewed_command(app) else {
        return Handoff::UnavailablePath;
    };
    if cancelled() {
        return Handoff::RevokedBeforeLaunch;
    }
    if Instant::now() >= until {
        return Handoff::BeforeDeadlineExpired;
    }
    match spawn_once(cmd) {
        Ok((_child, outcome)) => Handoff::Created(outcome),
        Err(_) => Handoff::CreateUnconfirmed,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_leaves_and_fixed_root_shape_are_allowed() {
        assert_eq!(App::from_noun("блокнот"), Some(App::Notepad));
        assert_eq!(App::from_noun("Калькулятор"), Some(App::Calculator));
        for n in [
            "",
            "calc.exe",
            "C:\\Windows\\System32\\cmd.exe",
            "блокнот file",
            "блокнот CONFIRM",
            "%PATH%",
        ] {
            assert!(App::from_noun(n).is_none());
        }
        assert!(directory_shape(Path::new(r"C:\Windows\System32")));
        for p in [
            r"System32",
            r"\Windows\System32",
            r"C:Windows\System32",
            r"\\host\share\System32",
            r"C:\Windows\..\System32",
            r"C:\Windows\other",
        ] {
            assert!(!directory_shape(Path::new(p)));
        }
    }
    #[test]
    fn actual_windows_resolver_is_absolute_and_no_launch_is_performed() {
        let dir = system_dir().unwrap();
        assert!(directory_shape(&dir));
        for app in [App::Notepad, App::Calculator] {
            let path = dir.join(app.leaf());
            let raw = app_command(app).unwrap();
            assert_eq!(Path::new(raw.get_program()), path);
            assert_eq!(raw.get_args().count(), 0);
            let supported = dir.ancestors().all(|p| {
                p.symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
            }) && path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0);
            if supported {
                let cmd = reviewed_command(app).unwrap();
                assert_eq!(Path::new(cmd.get_program()), path);
                assert_eq!(cmd.get_current_dir(), Some(dir.as_path()));
                assert_eq!(cmd.get_args().count(), 0);
                let mut env = cmd
                    .get_envs()
                    .map(|(k, v)| {
                        (
                            k.to_string_lossy().to_ascii_uppercase(),
                            v.unwrap().to_os_string(),
                        )
                    })
                    .collect::<Vec<_>>();
                env.sort();
                let root = dir.parent().unwrap().as_os_str().to_os_string();
                assert_eq!(
                    env,
                    vec![("SYSTEMROOT".into(), root.clone()), ("WINDIR".into(), root)]
                );
            } else {
                assert!(reviewed_command(app).is_err());
            }
        }
        // Querying our token is read-only. Either elevation state is legitimate
        // on hosted Windows; a refused check must not spawn a fallback.
        let _ordinary = ordinary_token();
    }
}
