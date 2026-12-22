//! Installed and portable binaries are identical. Only our reserved, fixed install location
//! selects the private profile; never consult AURORA_HOME for an installed executable.
use std::{fs::File, io, path::PathBuf};
#[cfg(windows)]
mod win {
    use super::*;
    use std::{
        ffi::{OsStr, OsString},
        fs,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::Path,
    };
    use windows_sys::Win32::{
        Globalization::{CompareStringOrdinal, CSTR_EQUAL},
        Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        },
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    };
    const LEAF: &str = "AuroraAI.Private";
    const MARKER: &str = "AURORA_INSTALLED_V1.id";
    fn err() -> io::Error {
        io::Error::other("Некорректная или неполная приватная установка Aurora. Закрой приложения и повтори установку.")
    }
    fn known() -> io::Result<PathBuf> {
        let mut p = std::ptr::null_mut();
        // SAFETY: the OS writes a CoTaskMem-allocated, terminated path; bounded read.
        unsafe {
            let hr = SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, std::ptr::null_mut(), &mut p);
            if p.is_null() {
                return Err(err());
            }
            let mut n = 0;
            if hr >= 0 {
                while n < 32767 && *p.add(n) != 0 {
                    n += 1;
                }
            }
            let out = if n > 0 && n < 32767 {
                Some(PathBuf::from(OsString::from_wide(
                    std::slice::from_raw_parts(p, n),
                )))
            } else {
                None
            };
            CoTaskMemFree(p.cast());
            out.ok_or_else(err)
        }
    }
    fn same(a: &OsStr, b: &OsStr) -> io::Result<bool> {
        let a: Vec<_> = a.encode_wide().collect();
        let b: Vec<_> = b.encode_wide().collect();
        let an = i32::try_from(a.len()).map_err(|_| err())?;
        let bn = i32::try_from(b.len()).map_err(|_| err())?;
        // SAFETY: exact UTF-16 lengths and stable storage. Windows ordinal filename comparison.
        let v = unsafe { CompareStringOrdinal(a.as_ptr(), an, b.as_ptr(), bn, 1) };
        if v == 0 {
            Err(err())
        } else {
            Ok(v == CSTR_EQUAL)
        }
    }
    fn ordinary(p: &Path, dir: bool) -> io::Result<()> {
        let m = fs::symlink_metadata(p)?;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (dir && !m.is_dir())
            || (!dir && !m.is_file())
        {
            return Err(err());
        }
        Ok(())
    }
    pub(super) fn profile() -> io::Result<Option<PathBuf>> {
        let exe = std::env::current_exe()?;
        let root = exe.parent().ok_or_else(err)?;
        let marker = root.join(MARKER);
        // Distinguish aliases to an installed path (marker) from normal portable locations.
        let reserved = root
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(LEAF));
        match fs::symlink_metadata(&marker) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && !reserved => return Ok(None),
            Err(_) => return Err(err()),
            Ok(_) => (),
        }
        let base = known()?;
        let app = base.join("Programs").join(LEAF);
        for p in [&base, &base.join("Programs"), &app] {
            ordinary(p, true)?;
        }
        ordinary(&marker, false)?;
        if !same(
            root.canonicalize()?.as_os_str(),
            app.canonicalize()?.as_os_str(),
        )? || fs::metadata(&marker)?.len() != 32
        {
            return Err(err());
        }
        let mut id = [0; 32];
        use std::io::Read;
        File::open(marker)?.read_exact(&mut id)?;
        if &id != b"AuroraAI-Private-Install-V1-ID!!" {
            return Err(err());
        }
        let dir = base.join(LEAF);
        ordinary(&dir, true)?;
        let profile = dir.join("Profile");
        match fs::symlink_metadata(&profile) {
            Ok(_) => ordinary(&profile, true)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        Ok(Some(profile))
    }
    pub(super) fn lease() -> io::Result<Option<File>> {
        let Some(p) = profile()? else {
            return Ok(None);
        };
        let gate = p.parent().ok_or_else(err)?.join("install.guard");
        open_gate(&gate).map(Some)
    }
    fn open_gate(gate: &Path) -> io::Result<File> {
        let f = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(gate)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: borrowed live File handle and a distinct initialized output.
        if unsafe { GetFileInformationByHandle(f.as_raw_handle().cast(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.nNumberOfLinks != 1
            || !f.metadata()?.is_file()
            || f.metadata()?.len() != 0
        {
            return Err(err());
        }
        Ok(f)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn shared_instances_block_exclusive_maintenance_and_exclusive_gate_blocks_new_instance() {
            let name = format!(
                "aurora-lease-fixture-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let path = std::env::temp_dir().join(name);
            let fresh = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            drop(fresh);
            let a = open_gate(&path).unwrap();
            let b = open_gate(&path).unwrap();
            let exclusive = || fs::OpenOptions::new().read(true).share_mode(0).open(&path);
            assert!(exclusive().is_err());
            drop(a);
            assert!(exclusive().is_err());
            drop(b);
            let maintenance = exclusive().unwrap();
            assert!(open_gate(&path).is_err());
            drop(maintenance);
            drop(open_gate(&path).unwrap());
            fs::remove_file(path).unwrap();
        }
    }
}
pub fn installed_profile() -> io::Result<Option<PathBuf>> {
    #[cfg(windows)]
    {
        win::profile()
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}
pub fn hold_or_exit() -> Option<File> {
    #[cfg(windows)]
    {
        match win::lease() {
            Ok(f) => f,
            Err(_) => {
                eprintln!(
                    "Aurora: установка занята или повреждена. Закрой установщик и повтори запуск."
                );
                std::process::exit(73)
            }
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}
