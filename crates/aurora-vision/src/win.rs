use super::{Error, Lang, INPUT};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, Command},
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::{Com::CoTaskMemFree, JobObjects::*, SystemInformation::GetWindowsDirectoryW},
    UI::Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath},
};
pub fn job(child: &Child) -> Result<OwnedHandle, Error> {
    // SAFETY: job is created for this invocation; returned handle has one owner.
    // Assignment occurs before writing any bytes. The entire descendant tree is
    // bounded and killed when the last guard closes, even if the UI dies.
    unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if h.is_null() {
            return Err(Error::Failed);
        }
        let guard = OwnedHandle::from_raw_handle(h);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_JOB_MEMORY;
        info.BasicLimitInformation.ActiveProcessLimit = 2;
        info.JobMemoryLimit = 512 * 1024 * 1024;
        if SetInformationJobObject(
            h,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(h, child.as_raw_handle()) == 0
        {
            return Err(Error::Failed);
        }
        Ok(guard)
    }
}
pub fn system_env(cmd: &mut Command) -> Result<(), Error> {
    let mut b = [0u16; 32768];
    // SAFETY: writable buffer length is supplied; output is read only within n.
    let n = unsafe { GetWindowsDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
    if n == 0 || n >= b.len() {
        return Err(Error::Failed);
    }
    let s = PathBuf::from(OsString::from_wide(&b[..n]));
    cmd.env("SystemRoot", &s)
        .env("WINDIR", &s)
        .env("PATH", s.join("System32"));
    Ok(())
}
fn program_files() -> Result<PathBuf, Error> {
    let mut p = std::ptr::null_mut();
    // SAFETY: OS allocates a terminated known-folder string on S_OK, and is freed
    // with its required allocator. No environment/PATH override is accepted.
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_ProgramFilesX64, 0, std::ptr::null_mut(), &mut p) < 0
            || p.is_null()
        {
            return Err(Error::Engine);
        }
        let mut n = 0;
        while n < 32767 && *p.add(n) != 0 {
            n += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(p, n)));
        CoTaskMemFree(p.cast());
        if n == 32767 {
            return Err(Error::Engine);
        }
        Ok(path)
    }
}
fn valid_component(s: &std::ffi::OsStr) -> bool {
    let Some(s) = s.to_str() else { return false };
    let stem = s.split('.').next().unwrap_or("").trim_end().to_uppercase();
    !(s.is_empty()
        || s.ends_with(['.', ' '])
        || s.chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
        )
        || (["COM", "LPT"].iter().any(|v| {
            stem.strip_prefix(v)
                .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
        })))
}
fn safe_path(path: &Path) -> Result<Vec<File>, Error> {
    let mut cs = path.components();
    let drive = match cs.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) => d,
            _ => return Err(Error::Image),
        },
        _ => return Err(Error::Image),
    };
    if cs.next() != Some(Component::RootDir) {
        return Err(Error::Image);
    }
    let mut part = PathBuf::from(format!("{}:\\", drive as char));
    let wide: Vec<_> = part.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: terminated absolute DOS drive root; reject network/removable devices.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return Err(Error::Image);
    }
    let mut pins = Vec::new();
    let names = cs.collect::<Vec<_>>();
    if names.is_empty() || names.len() > 64 {
        return Err(Error::Image);
    }
    for (i, c) in names.iter().enumerate() {
        let Component::Normal(name) = c else {
            return Err(Error::Image);
        };
        if !valid_component(name) {
            return Err(Error::Image);
        }
        part.push(name);
        let last = i + 1 == names.len();
        let file = OpenOptions::new()
            .read(true)
            .share_mode(if last {
                FILE_SHARE_READ
            } else {
                FILE_SHARE_READ | FILE_SHARE_WRITE
            })
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(&part)
            .map_err(|_| Error::Image)?;
        let m = file.metadata().map_err(|_| Error::Image)?;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || (!last && !m.is_dir()) {
            return Err(Error::Image);
        }
        pins.push(file)
    }
    Ok(pins)
}
pub fn selected(path: &Path) -> Result<File, Error> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("png"))
    {
        return Err(Error::Image);
    }
    let f = safe_path(path)?.pop().ok_or(Error::Image)?;
    let m = f.metadata().map_err(|_| Error::Image)?;
    // SAFETY: live file handle borrowed during query only.
    if !m.is_file()
        || m.len() > INPUT as u64
        || unsafe { GetFileType(f.as_raw_handle()) } != FILE_TYPE_DISK
    {
        return Err(Error::Image);
    }
    Ok(f)
}
pub struct Engine {
    pub exe: PathBuf,
    pub data: PathBuf,
    _pins: Vec<File>,
}
// Read security by the already-pinned handle, not a second path lookup.
fn secure_acl(f: &File, volume: bool) -> Result<(), Error> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            GetSecurityDescriptorControl, GetSecurityDescriptorLength, IsValidSecurityDescriptor,
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SE_SELF_RELATIVE,
        },
    };
    let mut sd = std::ptr::null_mut();
    // SAFETY: all optional outputs are null except the OS-allocated descriptor.
    // The returned self-relative bytes are kept alive until after policy evaluation
    // and released exactly once with the allocator documented for GetSecurityInfo.
    unsafe {
        if GetSecurityInfo(
            f.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        ) != 0
            || sd.is_null()
        {
            return Err(Error::Integrity);
        }
        let mut ctl = 0;
        let mut rev = 0;
        let ok = if IsValidSecurityDescriptor(sd) != 0
            && GetSecurityDescriptorControl(sd, &mut ctl, &mut rev) != 0
            && ctl & SE_SELF_RELATIVE != 0
        {
            let n = GetSecurityDescriptorLength(sd) as usize;
            (20..=262_144).contains(&n)
                && super::acl::secure(std::slice::from_raw_parts(sd.cast(), n), volume)
        } else {
            false
        };
        LocalFree(sd);
        if ok {
            Ok(())
        } else {
            Err(Error::Integrity)
        }
    }
}
fn secure_dirs(path: &Path, missing: Error) -> Result<Vec<File>, Error> {
    let pins = safe_path(path).map_err(|_| missing)?;
    let root = path.ancestors().last().ok_or(Error::Integrity)?;
    let root = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)
        .map_err(|_| Error::Integrity)?;
    secure_acl(&root, true)?;
    for pin in &pins {
        secure_acl(pin, false)?;
    }
    let mut all = pins;
    all.push(root);
    Ok(all)
}
fn verify(path: &Path, len: u64, hash: &str, missing: Error) -> Result<File, Error> {
    let mut f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                missing
            } else {
                Error::Integrity
            }
        })?;
    secure_acl(&f, false)?;
    let m = f.metadata().map_err(|_| Error::Integrity)?;
    if !m.is_file() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || m.len() != len {
        return Err(Error::Integrity);
    }
    let mut h = Sha256::new();
    let copied = io::copy(&mut f, &mut h).map_err(|_| Error::Integrity)?;
    h.flush().map_err(|_| Error::Integrity)?;
    if copied != len || format!("{:x}", h.finalize()) != hash {
        return Err(Error::Integrity);
    }
    Ok(f)
}
pub fn engine(lang: Lang) -> Result<Engine, Error> {
    let pf = program_files()?;
    // An explicitly provisioned read-only companion can coexist with the user's
    // normal Tesseract installation; never enumerate or touch other installers.
    let companion = pf.join("AuroraAI-OCR-5.5.6");
    let dir = match std::fs::symlink_metadata(&companion) {
        Ok(_) => companion,
        Err(e) if e.kind() == io::ErrorKind::NotFound => pf.join("Tesseract-OCR"),
        Err(_) => return Err(Error::Integrity),
    };
    let data = dir.join("tessdata");
    // Root is a machine-wide install with ordinary Program Files ACLs, never a
    // per-user directory. Keep ancestors and dependencies pinned through exit.
    let mut pins = secure_dirs(&dir, Error::Engine)?;
    pins.extend(secure_dirs(&data, Error::Language)?);
    let list = include_str!("engine.sha256");
    for l in list.lines() {
        let mut fields = l.split_ascii_whitespace();
        let hash = fields.next().ok_or(Error::Integrity)?;
        let len = fields
            .next()
            .ok_or(Error::Integrity)?
            .parse()
            .map_err(|_| Error::Integrity)?;
        let name = fields.next().ok_or(Error::Integrity)?;
        pins.push(verify(&dir.join(name), len, hash, Error::Engine)?);
    }
    // Refuse OS-library shadows, application redirection, and local activation
    // manifests. Extra DLLs shipped in this exact upstream installer are pinned too.
    for entry in std::fs::read_dir(&dir).map_err(|_| Error::Integrity)? {
        let entry = entry.map_err(|_| Error::Integrity)?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if (name.ends_with(".dll")
            && !list.lines().any(|l| {
                l.split_ascii_whitespace()
                    .last()
                    .is_some_and(|leaf| leaf.eq_ignore_ascii_case(&name))
            }))
            || name.ends_with(".local")
            || name.ends_with(".manifest")
        {
            return Err(Error::Integrity);
        }
    }
    let (len, hash) = match lang {
        Lang::Rus => (
            3861738,
            "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225",
        ),
        Lang::Eng => (
            4113088,
            "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
        ),
    };
    pins.push(verify(
        &data.join(format!("{}.traineddata", lang.code())),
        len,
        hash,
        Error::Language,
    )?);
    Ok(Engine {
        exe: dir.join("tesseract.exe"),
        data,
        _pins: pins,
    })
}
