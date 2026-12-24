//! One on-demand, read-only sample of a uniquely reported NVIDIA device.
//! NVML is optional. No service, polling, child, identifier or per-process query.
// These closed enums are the entire public diagnostic vocabulary. No path, PID,
// certificate, environment variable, driver string or raw error is formatted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Point {
    Busy,
    SystemDirectory,
    ApplicationPath,
    ApplicationRedirection,
    PathAttributes,
    FilePin,
    FileType,
    ActivationRedirection,
    PreloadedModule,
    SignedLoader,
    LoadedPath,
    ExportInit,
    ExportShutdown,
    ExportCount,
    ExportDevice,
    DriverInit,
    DeviceCount,
    DeviceHandle,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Note {
    #[default]
    Ok,
    Missing,
    Denied,
    Busy,
    BadImage,
    SignaturePolicy,
    Unsupported,
    DriverUnavailable,
    DeviceLost,
    Invalid,
    Ambiguous,
    Other,
}
impl Note {
    #[cfg(any(windows, test))]
    fn win(code: Option<i32>) -> Self {
        match code {
            Some(2 | 3 | 126 | 127) => Self::Missing,
            Some(5) => Self::Denied,
            Some(32 | 33) => Self::Busy,
            Some(193) => Self::BadImage,
            Some(577) => Self::SignaturePolicy,
            Some(50 | 120) => Self::Unsupported,
            Some(87) => Self::Invalid,
            _ => Self::Other,
        }
    }
    #[cfg(any(windows, test))]
    fn nv(status: i32) -> Self {
        match status {
            0 => Self::Ok,
            2 => Self::Invalid,
            3 => Self::Unsupported,
            4 => Self::Denied,
            6 => Self::Missing,
            9 => Self::DriverUnavailable,
            15 => Self::DeviceLost,
            _ => Self::Other,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Fault(Point, Note);
impl Fault {
    #[cfg(windows)]
    fn io(point: Point, error: &std::io::Error) -> Self {
        Self(point, Note::win(error.raw_os_error()))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Sample {
    #[default]
    Unavailable,
    Multiple,
    Failed(Fault),
    One {
        gpu_percent: Option<u32>,
        used_total: Option<(u64, u64)>,
        temperature: Option<u32>,
        queries: [Note; 3],
    },
}

impl Sample {
    pub(super) fn describe(self) -> String {
        match self {
            Self::Unavailable => {
                "NVIDIA (NVML): загрузка GPU, VRAM и температура: UNAVAILABLE.".into()
            }
            Self::Failed(Fault(point, reason)) => {
                format!("NVIDIA (NVML): UNAVAILABLE [{point:?}/{reason:?}].")
            }
            Self::Multiple => {
                "NVIDIA (NVML): UNAVAILABLE, обнаружено несколько устройств; карта не выбрана."
                    .into()
            }
            Self::One {
                gpu_percent,
                used_total,
                temperature,
                queries,
            } => {
                let util = super::game::opt(gpu_percent, |n| format!("{n}%"));
                let mem = super::game::opt(used_total, |(used, total)| {
                    format!("{} из {}", super::game::mib(used), super::game::mib(total))
                });
                let temp = super::game::opt(temperature, |n| format!("{n} °C"));
                let why = if queries == [Note::Ok; 3] {
                    String::new()
                } else {
                    format!(
                        " [GPU/VRAM/Temp: {:?}/{:?}/{:?}]",
                        queries[0], queries[1], queries[2]
                    )
                };
                format!("Устройство NVIDIA целиком (NVML): GPU {util}; VRAM занято / всего: {mem}; температура: {temp}.{why}")
            }
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Values {
    utilization: Option<u32>,
    memory: Option<(u64, u64, u64)>, // NVML v1 total, free, used (bytes)
    temperature: Option<u32>,
    queries: [Note; 3],
}
#[cfg(any(windows, test))]
fn read_single(count: Option<u32>, read: impl FnOnce() -> Option<Values>) -> Sample {
    match count {
        Some(1) => {
            let Some(v) = read() else {
                return Sample::Unavailable;
            };
            let gpu_percent = v.utilization.filter(|n| *n <= 100);
            let used_total = v.memory.and_then(|(total, free, used)| {
                (total > 0 && total != u64::MAX && free.checked_add(used) == Some(total))
                    .then_some((used, total))
            });
            let temperature = v.temperature.filter(|n| *n <= 150);
            let mut queries = v.queries;
            for (note, available) in queries.iter_mut().zip([
                gpu_percent.is_some(),
                used_total.is_some(),
                temperature.is_some(),
            ]) {
                if *note == Note::Ok && !available {
                    *note = Note::Invalid;
                }
            }
            Sample::One {
                gpu_percent,
                used_total,
                temperature,
                queries,
            }
        }
        Some(n) if n > 1 => Sample::Multiple,
        _ => Sample::Unavailable,
    }
}

#[cfg(windows)]
mod native {
    use super::{read_single, Fault, Note, Point, Sample, Values};
    use std::{
        ffi::{c_void, OsString},
        fs::{self, OpenOptions},
        io,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            fs::{MetadataExt, OpenOptionsExt},
        },
        path::{Path, PathBuf},
        ptr,
        sync::Mutex,
    };
    use windows_sys::Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{
            GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LoadLibraryExW,
            LOAD_LIBRARY_REQUIRE_SIGNED_TARGET, LOAD_LIBRARY_SEARCH_SYSTEM32,
        },
    };
    // These are the C ABI, not a Rust representation of the NVIDIA driver.
    type Handle = *mut c_void;
    type Status = i32;
    type Init = unsafe extern "C" fn() -> Status;
    type Shutdown = unsafe extern "C" fn() -> Status;
    type Count = unsafe extern "C" fn(*mut u32) -> Status;
    type ByIndex = unsafe extern "C" fn(u32, *mut Handle) -> Status;
    type Util = unsafe extern "C" fn(Handle, *mut UtilV1) -> Status;
    type Mem = unsafe extern "C" fn(Handle, *mut MemV1) -> Status;
    type Temp = unsafe extern "C" fn(Handle, u32, *mut u32) -> Status;
    #[repr(C)]
    #[derive(Default)]
    struct UtilV1 {
        gpu: u32,
        memory: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MemV1 {
        total: u64,
        free: u64,
        used: u64,
    }
    const _: () = assert!(std::mem::size_of::<UtilV1>() == 8 && std::mem::size_of::<MemV1>() == 24);
    const _: () = assert!(
        std::mem::offset_of!(UtilV1, gpu) == 0 && std::mem::offset_of!(UtilV1, memory) == 4
    );
    const _: () = assert!(
        std::mem::offset_of!(MemV1, total) == 0
            && std::mem::offset_of!(MemV1, free) == 8
            && std::mem::offset_of!(MemV1, used) == 16
    );

    struct Module(HMODULE);
    impl Drop for Module {
        fn drop(&mut self) {
            // SAFETY: exactly one owned non-null LoadLibraryExW reference, no callable escapes it.
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
    struct Started<'a> {
        shutdown: Shutdown,
        _module: &'a Module,
    }
    impl Drop for Started<'_> {
        fn drop(&mut self) {
            // SAFETY: created only after our successful nvmlInit_v2 and before the library is dropped.
            unsafe {
                (self.shutdown)();
            }
        }
    }
    fn redirected(leaf: &[u16]) -> bool {
        use windows_sys::Win32::{
            Foundation::{GetLastError, ERROR_SXS_KEY_NOT_FOUND, ERROR_SXS_SECTION_NOT_FOUND},
            System::ApplicationInstallationAndServicing::{
                FindActCtxSectionStringW, ACTCTX_SECTION_KEYED_DATA,
            },
        };
        // SAFETY: zero is a valid initialized output buffer; cbSize and the read-only, terminated
        // UTF-16 name meet the Win32 contract. No activation context reference is requested.
        let mut info = ACTCTX_SECTION_KEYED_DATA {
            cbSize: std::mem::size_of::<ACTCTX_SECTION_KEYED_DATA>() as u32,
            ..Default::default()
        };
        // ACTIVATION_CONTEXT_SECTION_DLL_REDIRECTION = 2 (WinNT.h).
        let matched =
            unsafe { FindActCtxSectionStringW(0, ptr::null(), 2, leaf.as_ptr(), &mut info) };
        // SAFETY: retrieve last error immediately, on the same thread, only on lookup failure.
        matched != 0
            || !matches!(
                unsafe { GetLastError() },
                ERROR_SXS_KEY_NOT_FOUND | ERROR_SXS_SECTION_NOT_FOUND
            )
    }
    // These UTF-16 paths come exclusively from the OS / fixed leaves, never preferences or input.
    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }
    fn absent(p: &Path) -> bool {
        matches!(fs::symlink_metadata(p),Err(e) if e.kind()==io::ErrorKind::NotFound)
    }
    fn module_path(module: HMODULE) -> Option<PathBuf> {
        let mut buf = vec![0_u16; 32768];
        // SAFETY: valid current/owned handle, initialized writable buffer, counts are UTF-16 units.
        let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
    }
    // Fields drop in declaration order: unload the module while the file is still pinned.
    struct TrustedModule {
        image: Module,
        _pin: fs::File,
    }
    fn open() -> Result<TrustedModule, Fault> {
        let sys = super::super::windows::system_dir()
            .map_err(|_| Fault(Point::SystemDirectory, Note::Other))?;
        if !sys.is_absolute()
            || sys
                .file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|s| !s.eq_ignore_ascii_case("System32"))
        {
            return Err(Fault(Point::SystemDirectory, Note::Invalid));
        }
        let path = sys.join("nvml.dll");
        let exe = module_path(ptr::null_mut()).ok_or(Fault(Point::ApplicationPath, Note::Other))?;
        // Portable installs are not packaged apps. Refuse external manifests/.local markers
        // and any adjacent NVML rather than trusting application-directory redirection.
        let mut dot_local = exe.as_os_str().to_os_string();
        dot_local.push(".local");
        let mut manifest = exe.as_os_str().to_os_string();
        manifest.push(".manifest");
        if !absent(Path::new(&dot_local))
            || !absent(Path::new(&manifest))
            || !absent(
                &exe.parent()
                    .ok_or(Fault(Point::ApplicationPath, Note::Invalid))?
                    .join("nvml.dll"),
            )
        {
            return Err(Fault(Point::ApplicationRedirection, Note::Ambiguous));
        }
        for p in path.ancestors() {
            if fs::symlink_metadata(p)
                .map_err(|e| Fault::io(Point::PathAttributes, &e))?
                .file_attributes()
                & 0x400
                != 0
            {
                return Err(Fault(Point::PathAttributes, Note::Ambiguous));
            }
        }
        // Pin the unambiguous system file against replacement/write during this synchronous sample.
        // FILE_SHARE_READ only; FILE_FLAG_OPEN_REPARSE_POINT avoids following a changed leaf.
        let pin = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x0020_0000)
            .open(&path)
            .map_err(|e| Fault::io(Point::FilePin, &e))?;
        let meta = pin.metadata().map_err(|e| Fault::io(Point::FileType, &e))?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err(Fault(Point::FileType, Note::Invalid));
        }
        let leaf = wide(Path::new("nvml.dll"));
        if redirected(&leaf) {
            return Err(Fault(Point::ActivationRedirection, Note::Ambiguous));
        }
        // SAFETY: terminal NUL; borrowed result is only compared with null, never released or used.
        if !unsafe { GetModuleHandleW(leaf.as_ptr()) }.is_null() {
            return Err(Fault(Point::PreloadedModule, Note::Ambiguous));
        }
        let name = wide(&path);
        // SAFETY: one fixed absolute path, System32-only loader search and OS load-time signature
        // check. No fallback to a weaker policy. The loaded reference belongs to this scope only.
        let h = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_REQUIRE_SIGNED_TARGET | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if h.is_null() {
            return Err(Fault::io(Point::SignedLoader, &io::Error::last_os_error()));
        }
        let module = Module(h);
        // Confirm that the actual module (not just the requested name) resolved to our pinned file.
        let actual = module_path(module.0).ok_or(Fault(Point::LoadedPath, Note::Missing))?;
        let canonical = |p: &Path| {
            p.canonicalize()
                .map_err(|e| Fault::io(Point::LoadedPath, &e))
        };
        if canonical(&actual)? != canonical(&path)? {
            return Err(Fault(Point::LoadedPath, Note::Ambiguous));
        }
        Ok(TrustedModule {
            image: module,
            _pin: pin,
        })
    }

    pub(super) fn read() -> Result<Sample, Fault> {
        static ACCESS: Mutex<()> = Mutex::new(());
        let _guard = ACCESS.try_lock().map_err(|err| {
            Fault(
                Point::Busy,
                match err {
                    std::sync::TryLockError::WouldBlock => Note::Busy,
                    std::sync::TryLockError::Poisoned(_) => Note::Other,
                },
            )
        })?;
        let trusted = open()?;
        let module = &trusted.image;
        macro_rules! sym {
            ($name:literal,$ty:ty) => {{
                // SAFETY: the name is a fixed NUL-terminated NVML export on the owned, verified
                // module; each call site uses its documented exact prototype from the C header.
                let p = unsafe { GetProcAddress(module.0, concat!($name, "\0").as_ptr()) };
                p.map(|f| unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f)
                })
            }};
        }
        let init = sym!("nvmlInit_v2", Init).ok_or(Fault(Point::ExportInit, Note::Missing))?;
        let shutdown =
            sym!("nvmlShutdown", Shutdown).ok_or(Fault(Point::ExportShutdown, Note::Missing))?;
        let count =
            sym!("nvmlDeviceGetCount_v2", Count).ok_or(Fault(Point::ExportCount, Note::Missing))?;
        let by_index = sym!("nvmlDeviceGetHandleByIndex_v2", ByIndex)
            .ok_or(Fault(Point::ExportDevice, Note::Missing))?;
        let util = sym!("nvmlDeviceGetUtilizationRates", Util);
        let mem = sym!("nvmlDeviceGetMemoryInfo", Mem);
        // Read-only compatibility export (NVML GPU sensor 0); absence simply disables temperature.
        let temp = sym!("nvmlDeviceGetTemperature", Temp);
        // SAFETY: symbols from the pinned live module; init/shutdown require no arguments.
        let status = unsafe { init() };
        if status != 0 {
            return Err(Fault(Point::DriverInit, Note::nv(status)));
        }
        let _started = Started {
            shutdown,
            _module: module,
        };
        let mut n = 0;
        // SAFETY: valid aligned output for exactly one u32, only consumed on NVML_SUCCESS.
        let status = unsafe { count(&mut n) };
        if status != 0 {
            return Err(Fault(Point::DeviceCount, Note::nv(status)));
        }
        if n == 0 {
            return Err(Fault(Point::DeviceCount, Note::Missing));
        }
        if n != 1 {
            return Ok(Sample::Multiple);
        }
        let mut dev = ptr::null_mut();
        // SAFETY: exactly one reported device; output is an initialized handle slot for index 0.
        let status = unsafe { by_index(0, &mut dev) };
        if status != 0 {
            return Err(Fault(Point::DeviceHandle, Note::nv(status)));
        }
        if dev.is_null() {
            return Err(Fault(Point::DeviceHandle, Note::Invalid));
        }
        let mut u = UtilV1::default();
        let mut m = MemV1::default();
        let mut t = 0;
        // SAFETY: valid same-session handle; exact repr(C) output structures/lifetimes,
        // no retained pointers. Fixed GPU sensor enum=0; each result validated independently.
        let util = util.map_or(Note::Missing, |f| Note::nv(unsafe { f(dev, &mut u) }));
        let mem = mem.map_or(Note::Missing, |f| Note::nv(unsafe { f(dev, &mut m) }));
        let temp = temp.map_or(Note::Missing, |f| Note::nv(unsafe { f(dev, 0, &mut t) }));
        Ok(read_single(Some(n), || {
            Some(Values {
                utilization: (util == Note::Ok).then_some(u.gpu),
                memory: (mem == Note::Ok).then_some((m.total, m.free, m.used)),
                temperature: (temp == Note::Ok).then_some(t),
                queries: [util, mem, temp],
            })
        }))
    }

    #[cfg(test)]
    #[test]
    fn current_windows_test_process_resolves_and_absent_sxs_key_does_not_redirect() {
        let own = module_path(ptr::null_mut()).expect("real test executable path");
        assert!(own.is_absolute() && own.is_file());
        assert!(!redirected(&wide(Path::new(
            "aurora-qa-no-such-nvml-export.dll"
        ))));
    }
}

#[cfg(windows)]
pub(super) fn capture() -> Sample {
    native::read().unwrap_or_else(Sample::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn win32_and_nvml_reasons_are_closed_and_never_serialize_raw_provider_errors() {
        for (code, want) in [
            (None, Note::Other),
            (Some(2), Note::Missing),
            (Some(3), Note::Missing),
            (Some(5), Note::Denied),
            (Some(32), Note::Busy),
            (Some(33), Note::Busy),
            (Some(193), Note::BadImage),
            (Some(577), Note::SignaturePolicy),
            (Some(50), Note::Unsupported),
            (Some(87), Note::Invalid),
            (Some(7654321), Note::Other),
        ] {
            assert_eq!(Note::win(code), want);
        }
        for (code, want) in [
            (0, Note::Ok),
            (2, Note::Invalid),
            (3, Note::Unsupported),
            (4, Note::Denied),
            (6, Note::Missing),
            (9, Note::DriverUnavailable),
            (15, Note::DeviceLost),
            (7654321, Note::Other),
        ] {
            assert_eq!(Note::nv(code), want);
        }
        let receipt =
            Sample::Failed(Fault(Point::SignedLoader, Note::win(Some(7654321)))).describe();
        assert_eq!(receipt, "NVIDIA (NVML): UNAVAILABLE [SignedLoader/Other].");
    }
    #[test]
    fn partial_queries_keep_independent_reasons_and_zero_measurements() {
        let s = read_single(Some(1), || {
            Some(Values {
                utilization: Some(0),
                memory: None,
                temperature: Some(151),
                queries: [Note::Ok, Note::Unsupported, Note::Ok],
            })
        })
        .describe();
        assert!(s.contains("GPU 0%") && s.contains("VRAM занято / всего: UNAVAILABLE"));
        assert!(
            s.contains("температура: UNAVAILABLE")
                && s.contains("[GPU/VRAM/Temp: Ok/Unsupported/Invalid]")
        );
        let missing = read_single(Some(1), || {
            Some(Values {
                utilization: None,
                memory: None,
                temperature: None,
                queries: [Note::Missing, Note::Denied, Note::DeviceLost],
            })
        })
        .describe();
        assert!(missing.contains("[GPU/VRAM/Temp: Missing/Denied/DeviceLost]"));
        assert!(!missing.contains("0%") && !missing.contains("0 °C"));
    }
    #[test]
    fn ambiguous_giant_zero_or_failed_count_never_queries_a_device() {
        for n in [None, Some(0), Some(2), Some(u32::MAX)] {
            let s = read_single(n, || panic!("must not open"));
            assert!(s.describe().contains("UNAVAILABLE"));
            assert_eq!(s == Sample::Multiple, n.is_some_and(|n| n > 1));
        }
        assert_eq!(read_single(Some(1), || None), Sample::Unavailable);
    }
    #[test]
    fn invalid_or_missing_values_never_mask_real_zero_or_other_fields() {
        let one = |utilization, memory, temperature| {
            read_single(Some(1), || {
                Some(Values {
                    utilization,
                    memory,
                    temperature,
                    queries: [Note::Ok; 3],
                })
            })
        };
        let valid = one(Some(0), Some((64 << 20, 64 << 20, 0)), Some(0)).describe();
        assert!(
            valid.contains("GPU 0%") && valid.contains("0 МиБ из 64 МиБ") && valid.contains("0 °C")
        );
        let partial = one(Some(101), Some((64, 12, 52)), Some(151)).describe();
        assert!(
            partial.contains("GPU UNAVAILABLE")
                && partial.contains("<1 МиБ из <1 МиБ")
                && partial.contains("температура: UNAVAILABLE")
        );
        for mem in [
            (0, 0, 0),
            (8, 9, 0),
            (8, 4, 5),
            (100, u64::MAX, 101),
            (u64::MAX, u64::MAX, 0),
        ] {
            assert!(one(Some(91), Some(mem), None)
                .describe()
                .contains("VRAM занято / всего: UNAVAILABLE"));
        }
        let no_exports = one(None, None, None).describe();
        assert_eq!(no_exports.matches("UNAVAILABLE").count(), 3);
        assert!(one(Some(100), Some((100, 0, 100)), Some(62))
            .describe()
            .contains("GPU 100%"));
    }
    #[cfg(windows)]
    #[test]
    fn actual_windows_provider_is_optional_no_driver_is_required() {
        let s = capture();
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "Windows CI/test device probe (not physical acceptance): {}",
            s.describe()
        );
        if let Sample::One {
            gpu_percent,
            used_total,
            temperature,
            ..
        } = s
        {
            assert!(gpu_percent.is_none_or(|n| n <= 100));
            assert!(used_total.is_none_or(|(u, t)| t > 0 && u <= t));
            assert!(temperature.is_none_or(|t| t <= 150));
        } else {
            assert!(s.describe().contains("UNAVAILABLE"));
        }
    }
}
