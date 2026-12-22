//! One user-requested snapshot; no process enumeration, retained history, worker or timer.
use crate::Result;
use std::time::Duration;
#[cfg(windows)]
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn requested(s: &str) -> bool {
    let s = s.trim();
    const NAME: &str = "сводка процессов";
    s.eq_ignore_ascii_case("process-summary") || (s.len() == NAME.len() && s.to_lowercase() == NAME)
}

#[derive(Clone, Copy)]
struct Global {
    processes: u32,
    threads: u32,
    handles: u32,
    committed_pages: usize,
    limit_pages: usize,
    page_size: usize,
}
#[derive(Clone, Copy)]
struct Own {
    working_set: usize,
    private_commit: usize,
}

fn mib(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    let whole = bytes / MIB;
    let tenth = bytes % MIB * 10 / MIB;
    if bytes != 0 && whole == 0 && tenth == 0 {
        return "<0,1 МиБ".into();
    }
    format!("{whole},{tenth} МиБ")
}
fn utc(stamp: Duration) -> String {
    let second = stamp.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03} UTC",
        second / 3600,
        second / 60 % 60,
        second % 60,
        stamp.subsec_millis()
    )
}
fn render(stamp: Duration, global: Global, own: Own) -> Result<String> {
    if global.page_size == 0
        || !global.page_size.is_power_of_two()
        || global.processes == 0
        || global.threads == 0
        || global.limit_pages == 0
    {
        return Err("UNAVAILABLE: Windows вернула неполную сводку. Значения не показаны.".into());
    }
    let bytes = |pages: usize| -> Result<u64> {
        (pages as u64)
            .checked_mul(global.page_size as u64)
            .ok_or_else(|| "UNAVAILABLE: размер системного commit не представлен в байтах.".into())
    };
    Ok(format!("Снимок с {}. Windows: процессы — {}, потоки — {}, дескрипторы — {}.\nСистемный commit — {} из {} (выделение / предел, не физическая RAM).\nТолько текущий процесс Aurora: рабочий набор — {}; private commit — {}. Это не сумма всех процессов Aurora.",
        utc(stamp),global.processes,global.threads,global.handles,mib(bytes(global.committed_pages)?),mib(bytes(global.limit_pages)?),mib(own.working_set as u64),mib(own.private_commit as u64)))
}

// The two separately documented providers must both succeed. No partially
// populated buffer or fabricated zero becomes an "observed" action receipt.
fn snapshot_at(
    stamp: Duration,
    global: impl FnOnce() -> Result<Global>,
    own: impl FnOnce() -> Result<Own>,
) -> Result<String> {
    render(stamp, global()?, own()?)
}

#[cfg(windows)]
mod api {
    use super::*;
    use windows_sys::Win32::System::{
        ProcessStatus::{
            K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
            PROCESS_MEMORY_COUNTERS_EX,
        },
        Threading::GetCurrentProcess,
    };
    pub(super) fn global() -> Result<Global> {
        let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
        let mut info = PERFORMANCE_INFORMATION {
            cb: size,
            ..Default::default()
        };
        // SAFETY: this is a fully initialized, correctly sized and aligned
        // Win32 output structure; Kernel32 does not retain the pointer.
        if unsafe { K32GetPerformanceInfo(&mut info, size) } == 0 {
            return Err(
                "UNAVAILABLE: Windows не предоставила системные счётчики процессов.".into(),
            );
        }
        Ok(Global {
            processes: info.ProcessCount,
            threads: info.ThreadCount,
            handles: info.HandleCount,
            committed_pages: info.CommitTotal,
            limit_pages: info.CommitLimit,
            page_size: info.PageSize,
        })
    }
    pub(super) fn own() -> Result<Own> {
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mut info = PROCESS_MEMORY_COUNTERS_EX {
            cb: size,
            ..Default::default()
        };
        // SAFETY: the documented EX variant has the base structure as a C-layout
        // prefix. The byte size is the full writable EX buffer. GetCurrentProcess
        // is the current process's borrowed pseudo-handle, not one to close.
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                std::ptr::from_mut(&mut info).cast(),
                size,
            )
        };
        if ok == 0 {
            return Err(
                "UNAVAILABLE: Windows не предоставила память текущего процесса Aurora.".into(),
            );
        }
        Ok(Own {
            working_set: info.WorkingSetSize,
            private_commit: info.PrivateUsage,
        })
    }
}

#[cfg(windows)]
pub(super) fn own_bytes() -> Option<(u64, u64)> {
    api::own()
        .ok()
        .map(|m| (m.working_set as u64, m.private_commit as u64))
}

pub(super) fn snapshot() -> Result<String> {
    #[cfg(windows)]
    {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "UNAVAILABLE: нет корректного времени снимка.")?;
        snapshot_at(stamp, api::global, api::own)
    }
    #[cfg(not(windows))]
    {
        Err("UNAVAILABLE: сводка процессов поддерживается только в Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn global() -> Global {
        Global {
            processes: 88,
            threads: 722,
            handles: 13001,
            committed_pages: 768,
            limit_pages: 8192,
            page_size: 4096,
        }
    }
    fn own() -> Own {
        Own {
            working_set: 1572864,
            private_commit: 2097152,
        }
    }

    #[test]
    fn units_scopes_and_start_time_are_in_the_report_without_identifiers() {
        let text = snapshot_at(
            Duration::new(86400 + 3661, 123000000),
            || Ok(global()),
            || Ok(own()),
        )
        .unwrap();
        assert!(text.contains("01:01:01.123 UTC"));
        assert!(text.contains("процессы — 88, потоки — 722, дескрипторы — 13001"));
        assert!(text.contains("Системный commit — 3,0 МиБ из 32,0 МиБ"));
        assert!(text.contains("рабочий набор — 1,5 МиБ; private commit — 2,0 МиБ"));
        assert!(!text.contains("PID") && !text.contains(".exe"));
        assert_eq!(mib(0), "0,0 МиБ");
        assert_eq!(mib(1), "<0,1 МиБ");
        assert_eq!(mib(u64::MAX), "17592186044415,9 МиБ");
    }
    #[test]
    fn unavailable_or_invalid_source_does_not_render_partial_values() {
        let t = Duration::ZERO;
        assert!(snapshot_at(
            t,
            || Err("system denied".into()),
            || panic!("must not probe own memory")
        )
        .is_err());
        assert!(snapshot_at(t, || Ok(global()), || Err("self denied".into())).is_err());
        for g in [
            Global {
                page_size: 0,
                ..global()
            },
            Global {
                page_size: 6,
                ..global()
            },
            Global {
                processes: 0,
                ..global()
            },
            Global {
                limit_pages: 0,
                ..global()
            },
        ] {
            assert!(render(t, g, own()).is_err());
        }
        #[cfg(target_pointer_width = "64")]
        assert!(render(
            t,
            Global {
                committed_pages: usize::MAX,
                ..global()
            },
            own()
        )
        .is_err());
    }
    #[test]
    #[cfg(windows)]
    fn real_hosted_kernel_counters_cover_only_current_process_memory() {
        let g = api::global().unwrap();
        let p = api::own().unwrap();
        assert!(g.processes > 0 && g.threads > 0 && g.handles > 0);
        assert!(p.working_set > 0 && p.private_commit > 0);
        assert!(snapshot()
            .unwrap()
            .contains("Только текущий процесс Aurora"));
    }
}
