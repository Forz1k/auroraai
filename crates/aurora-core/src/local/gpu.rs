//! One on-demand, read-only sample of a uniquely reported NVIDIA device.
//! NVML is optional. No service, polling, child, identifier or per-process query.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Sample {
    #[default]
    Unavailable,
    Multiple,
    One {
        gpu_percent: Option<u32>,
        used_total: Option<(u64, u64)>,
        temperature: Option<u32>,
    },
}

impl Sample {
    pub(super) fn describe(self) -> String {
        match self {
            Self::Unavailable => {
                "NVIDIA (NVML): загрузка GPU, VRAM и температура: UNAVAILABLE.".into()
            }
            Self::Multiple => {
                "NVIDIA (NVML): UNAVAILABLE, обнаружено несколько устройств; карта не выбрана."
                    .into()
            }
            Self::One {
                gpu_percent,
                used_total,
                temperature,
            } => {
                let util = super::game::opt(gpu_percent, |n| format!("{n}%"));
                let mem = super::game::opt(used_total, |(used, total)| {
                    format!("{} из {}", super::game::mib(used), super::game::mib(total))
                });
                let temp = super::game::opt(temperature, |n| format!("{n} °C"));
                format!("Устройство NVIDIA целиком (NVML): GPU {util}; VRAM занято / всего: {mem}; температура: {temp}.")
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
}
#[cfg(any(windows, test))]
fn read_single(count: Option<u32>, read: impl FnOnce() -> Option<Values>) -> Sample {
    match count {
        Some(1) => {
            let Some(v) = read() else {
                return Sample::Unavailable;
            };
            Sample::One {
                gpu_percent: v.utilization.filter(|n| *n <= 100),
                used_total: v.memory.and_then(|(total, free, used)| {
                    (total > 0 && total != u64::MAX && free.checked_add(used) == Some(total))
                        .then_some((used, total))
                }),
                // Broad plausibility guard, not a thermal alarm or a supported operating range.
                temperature: v.temperature.filter(|n| *n <= 150),
            }
        }
        Some(n) if n > 1 => Sample::Multiple,
        _ => Sample::Unavailable,
    }
}

#[cfg(windows)]
mod native {
    use super::{read_single, Sample, Values};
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
    fn open() -> Option<TrustedModule> {
        let sys = super::super::windows::system_dir().ok()?;
        if !sys.is_absolute() || !sys.file_name()?.to_str()?.eq_ignore_ascii_case("System32") {
            return None;
        }
        let path = sys.join("nvml.dll");
        let exe = module_path(ptr::null_mut())?;
        // Portable installs are not packaged apps. Refuse external manifests/.local markers
        // and any adjacent NVML rather than trusting application-directory redirection.
        let mut dot_local = exe.as_os_str().to_os_string();
        dot_local.push(".local");
        let mut manifest = exe.as_os_str().to_os_string();
        manifest.push(".manifest");
        if !absent(Path::new(&dot_local))
            || !absent(Path::new(&manifest))
            || !absent(&exe.parent()?.join("nvml.dll"))
        {
            return None;
        }
        for p in path.ancestors() {
            if fs::symlink_metadata(p).ok()?.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
        // Pin the unambiguous system file against replacement/write during this synchronous sample.
        // FILE_SHARE_READ only; FILE_FLAG_OPEN_REPARSE_POINT avoids following a changed leaf.
        let pin = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x0020_0000)
            .open(&path)
            .ok()?;
        let meta = pin.metadata().ok()?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return None;
        }
        let leaf = wide(Path::new("nvml.dll"));
        if redirected(&leaf) {
            return None;
        }
        // SAFETY: terminal NUL; borrowed result is only compared with null, never released or used.
        if !unsafe { GetModuleHandleW(leaf.as_ptr()) }.is_null() {
            return None;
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
            return None;
        }
        let module = Module(h);
        // Confirm that the actual module (not just the requested name) resolved to our pinned file.
        if module_path(module.0)?.canonicalize().ok()? != path.canonicalize().ok()? {
            return None;
        }
        Some(TrustedModule {
            image: module,
            _pin: pin,
        })
    }

    pub(super) fn read() -> Option<Sample> {
        static ACCESS: Mutex<()> = Mutex::new(());
        let _guard = ACCESS.try_lock().ok()?;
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
        let init = sym!("nvmlInit_v2", Init)?;
        let shutdown = sym!("nvmlShutdown", Shutdown)?;
        let count = sym!("nvmlDeviceGetCount_v2", Count)?;
        let by_index = sym!("nvmlDeviceGetHandleByIndex_v2", ByIndex)?;
        let util = sym!("nvmlDeviceGetUtilizationRates", Util);
        let mem = sym!("nvmlDeviceGetMemoryInfo", Mem);
        // Read-only compatibility export (NVML GPU sensor 0); absence simply disables temperature.
        let temp = sym!("nvmlDeviceGetTemperature", Temp);
        // SAFETY: symbols from the pinned live module; init/shutdown require no arguments.
        if unsafe { init() } != 0 {
            return None;
        }
        let _started = Started {
            shutdown,
            _module: module,
        };
        let mut n = 0;
        // SAFETY: valid aligned output for exactly one u32, only consumed on NVML_SUCCESS.
        let status = unsafe { count(&mut n) };
        Some(read_single((status == 0).then_some(n), || {
            let mut dev = ptr::null_mut();
            // SAFETY: read_single only admits count==1; index zero is the sole reported device.
            if unsafe { by_index(0, &mut dev) } != 0 || dev.is_null() {
                return None;
            }
            let mut u = UtilV1::default();
            let mut m = MemV1::default();
            let mut t = 0;
            // SAFETY: valid same-session handle; exact repr(C) output structures/lifetimes,
            // no retained pointers. Fixed GPU sensor enum=0; each result validated independently.
            let utilization = util.and_then(|f| (unsafe { f(dev, &mut u) } == 0).then_some(u.gpu));
            let memory = mem.and_then(|f| {
                (unsafe { f(dev, &mut m) } == 0).then_some((m.total, m.free, m.used))
            });
            let temperature = temp.and_then(|f| (unsafe { f(dev, 0, &mut t) } == 0).then_some(t));
            Some(Values {
                utilization,
                memory,
                temperature,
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
    native::read().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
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
