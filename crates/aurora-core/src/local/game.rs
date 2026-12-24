//! Explicit game-session diagnostics. No named game/process, persistent store or polling.
use super::gpu;
use crate::{Result, Source};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const CAP: usize = 32;
const MIN_GAP: Duration = Duration::from_millis(250);
const MISSING: &str = "UNAVAILABLE";
const LIMITS: &str = "FPS и показатели самой игры: UNAVAILABLE (источник не подключён).";
const HELP: &str = "/game start • sample • summary • status • stop. Только ручные снимки на этом ПК. Ничего в игре не меняется. Последние 32 снимка в ОЗУ до остановки или выхода.";

pub fn is_command(q: &str) -> bool {
    q.split_whitespace()
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("/game"))
}

#[derive(Clone, Copy, Default)]
struct Readings {
    gpu: gpu::Sample,
    cpu_ticks: Option<(u64, u64)>, // Win32 idle, kernel (including idle) + user
    physical: Option<(u64, u64)>,  // available, total bytes
    aurora: Option<(u64, u64)>,    // current process only: working set, private commit
}
fn capture() -> Readings {
    #[cfg(windows)]
    {
        Readings {
            cpu_ticks: aggregate_cpu_ticks(),
            physical: crate::physical_memory()
                .ok()
                .map(|m| (m.ullAvailPhys, m.ullTotalPhys)),
            aurora: super::process_summary::own_bytes(),
            gpu: gpu::capture(),
        }
    }
    #[cfg(not(windows))]
    {
        Readings::default()
    }
}
#[cfg(windows)]
pub(crate) fn aggregate_cpu_ticks() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::Threading::GetActiveProcessorGroupCount;
    // SAFETY: this read-only Win32 function takes no arguments or handles.
    (unsafe { GetActiveProcessorGroupCount() } == 1)
        .then(super::windows::snapshot)
        .and_then(|r| r.ok())
}

/// Basis points, rounded to the nearest 1/100 percentage point. An invalid counter is not zero.
pub(crate) fn cpu_between(before: Option<(u64, u64)>, after: Option<(u64, u64)>) -> Option<u16> {
    let (a, t) = before?;
    let (b, u) = after?;
    let total = u.checked_sub(t)?;
    let idle = b.checked_sub(a)?;
    if total == 0 || idle > total {
        return None;
    }
    let busy = u128::from(total - idle) * 10_000;
    u16::try_from((busy + u128::from(total) / 2) / u128::from(total)).ok()
}
fn percent(bp: u16) -> String {
    format!("{}.{:02}%", bp / 100, bp % 100)
}
pub(super) fn mib(b: u64) -> String {
    if (1..1024 * 1024).contains(&b) {
        "<1 МиБ".into()
    } else {
        format!("{} МиБ", b / (1024 * 1024))
    }
}
fn secs(d: Duration) -> String {
    format!("{}.{:03} с", d.as_secs(), d.subsec_millis())
}
pub(super) fn opt<T>(v: Option<T>, fmt: impl FnOnce(T) -> String) -> String {
    v.map(fmt).unwrap_or_else(|| MISSING.into())
}

struct Row {
    since: Duration,
    interval: Option<Duration>,
    cpu: Option<u16>,
    ram: Option<(u64, u64)>, // used (as total minus available), total
    own: Option<(u64, u64)>,
    gpu: gpu::Sample,
}
impl Row {
    fn show(&self) -> String {
        let cpu = opt(self.cpu, percent);
        let interval = self
            .interval
            .map(|d| format!(" за {}", secs(d)))
            .unwrap_or_default();
        let ram = opt(self.ram, |(used, total)| {
            format!("{} из {}", mib(used), mib(total))
        });
        let own = opt(self.own, |(ws, private)| {
            format!("{} / {}", mib(ws), mib(private))
        });
        format!("+{} • CPU всей Windows{interval}: {cpu}\nФизическая RAM Windows (занято / всего): {ram}\nТолько процесс Aurora (рабочий набор / private commit): {own}\n{}",secs(self.since),self.gpu.describe())
    }
}
struct Active {
    start: Instant,
    last: Instant,
    previous: Option<(u64, u64)>,
    rows: VecDeque<Row>,
    count: u64,
}
impl Active {
    fn record(&mut self, now: Instant, r: Readings) {
        let interval = (self.count > 0).then(|| now.saturating_duration_since(self.last));
        let cpu = cpu_between(self.previous, r.cpu_ticks);
        let ram = r.physical.and_then(|(avail, total)| {
            if total == 0 {
                None
            } else {
                Some((total.checked_sub(avail)?, total))
            }
        });
        if self.rows.len() == CAP {
            self.rows.pop_front();
        }
        self.rows.push_back(Row {
            since: now.saturating_duration_since(self.start),
            interval,
            cpu,
            ram,
            own: r.aurora,
            gpu: r.gpu,
        });
        self.previous = r.cpu_ticks;
        self.last = now;
        self.count = self.count.saturating_add(1);
    }
    fn summary(&self, now: Instant) -> String {
        fn range<T: Ord + Copy>(
            mut it: impl Iterator<Item = T>,
            fmt: impl Fn(T) -> String,
        ) -> String {
            let Some(first) = it.next() else {
                return MISSING.into();
            };
            let (lo, hi, n) = it.fold((first, first, 1_usize), |(lo, hi, n), v| {
                (lo.min(v), hi.max(v), n + 1)
            });
            format!("{} … {} (n={n})", fmt(lo), fmt(hi))
        }
        let cpu = range(self.rows.iter().filter_map(|s| s.cpu), percent);
        let ram = range(self.rows.iter().filter_map(|s| s.ram.map(|r| r.0)), mib);
        let ws = range(self.rows.iter().filter_map(|s| s.own.map(|m| m.0)), mib);
        let gpu = self
            .rows
            .back()
            .map(|r| format!("Последний снимок, +{}: {}", secs(r.since), r.gpu.describe()))
            .unwrap_or_else(|| MISSING.into());
        format!("Длительность сессии: {}. Всего снимков: {}; в итог вошли последние {}.\nCPU Windows, среднее за каждый интервал, диапазон: {}\nЗанятая физическая RAM Windows: {}\nРабочий набор процесса Aurora: {}\n{gpu}\n{}\nЭто выборочные наблюдения, а не измерение FPS или нагрузки игры.",secs(now.saturating_duration_since(self.start)),self.count,self.rows.len(),cpu,ram,ws,LIMITS)
    }
}
#[derive(Default)]
pub struct Session(Option<Active>);
impl Session {
    pub(crate) fn active(&self) -> bool {
        self.0.is_some()
    }
    pub fn command(&mut self, source: Source, q: &str) -> Result<String> {
        self.at(source, q, Instant::now(), capture)
    }
    fn at(
        &mut self,
        source: Source,
        q: &str,
        now: Instant,
        read: impl FnOnce() -> Readings,
    ) -> Result<String> {
        if source != Source::Keyboard {
            return Err(
                "Игровая диагностика запускается только вручную с клавиатуры или кнопки.".into(),
            );
        }
        let mut words = q.split_whitespace();
        if q.len() > 64
            || !words
                .next()
                .is_some_and(|v| v.eq_ignore_ascii_case("/game"))
        {
            return Err("Ожидается короткая команда /game.".into());
        }
        let verb = words.next().unwrap_or("help").to_ascii_lowercase();
        if words.next().is_some() {
            return Err("Аргументы, имена игр и процессов не принимаются.".into());
        }
        match verb.as_str() {
            "help" => Ok(HELP.into()),
            "status" => Ok(match &self.0 {
                None => "Игровая сессия не запущена. Измерений нет.".into(),
                Some(a) => format!(
                    "Игровая сессия активна. Снимков: {}. Автоматический сбор выключен.",
                    a.count
                ),
            }),
            "start" => {
                if self.0.is_some() {
                    return Err("Сессия уже идёт; используй sample или stop.".into());
                }
                let mut a = Active {
                    start: now,
                    last: now,
                    previous: None,
                    rows: VecDeque::with_capacity(CAP),
                    count: 0,
                };
                a.record(now, read());
                let baseline = a.rows.back().map(Row::show).unwrap_or_default();
                self.0 = Some(a);
                Ok(format!("Сессия начата. Стартовый снимок; для CPU нужны два отсчёта.\n{baseline}\n{LIMITS}"))
            }
            "sample" => {
                let a = self.0.as_mut().ok_or("Сначала начни игровую сессию.")?;
                if now.saturating_duration_since(a.last) < MIN_GAP {
                    return Err("Между ручными снимками нужно не менее 250 мс.".into());
                }
                a.record(now, read());
                let sample = a.rows.back().map(Row::show).unwrap_or_default();
                Ok(format!("Снимок #{}\n{sample}\n{LIMITS}", a.count))
            }
            "summary" => self
                .0
                .as_ref()
                .map(|a| a.summary(now))
                .ok_or_else(|| "Нет активной сессии и сохранённых измерений.".into()),
            "stop" => {
                let a = self.0.take().ok_or("Игровая сессия не запущена.")?;
                Ok(format!(
                    "Сессия остановлена. Буфер снимков очищен.\n{}",
                    a.summary(now)
                ))
            }
            _ => Err("Неизвестная команда игровой диагностики. Используй /game help.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    fn none() -> Readings {
        panic!("unexpected provider read")
    }
    fn fixed(n: u64) -> Readings {
        Readings {
            gpu: gpu::Sample::default(),
            cpu_ticks: Some((10 * n, 20 * n)),
            physical: Some((1000, 2048)),
            aurora: Some((1024 * 1024, 2 * 1024 * 1024)),
        }
    }
    #[test]
    fn only_explicit_start_and_sample_read_once_and_bounds_are_before_capture() {
        let t = Instant::now();
        let calls = Cell::new(0u64);
        let source = || {
            calls.set(calls.get() + 1);
            fixed(calls.get())
        };
        let mut s = Session::default();
        for cmd in [
            "/game sample",
            "/game stop",
            "/game input secret-name",
            "/game start private-title",
        ] {
            assert!(s.at(Source::Keyboard, cmd, t, none).is_err());
        }
        assert!(s.at(Source::Speech, "/game start", t, none).is_err());
        assert!(s
            .at(Source::Keyboard, "/game status", t, none)
            .unwrap()
            .contains("не запущена"));
        s.at(Source::Keyboard, "/GAME\tSTART", t, source).unwrap();
        assert!(s.at(Source::Keyboard, "/game start", t, none).is_err());
        assert!(s
            .at(
                Source::Keyboard,
                "/game sample",
                t + Duration::from_millis(249),
                none
            )
            .is_err());
        let next = s
            .at(Source::Keyboard, "/game sample", t + MIN_GAP, source)
            .unwrap();
        assert!(
            next.contains("50.00%")
                && next.contains("0.250 с")
                && next.contains(LIMITS)
                && next.contains("VRAM и температура: UNAVAILABLE")
        );
        assert!(s
            .at(Source::Keyboard, "/game summary", t + MIN_GAP, none)
            .unwrap()
            .contains("Всего снимков: 2"));
        let end = s
            .at(
                Source::Keyboard,
                "/game stop",
                t + Duration::from_secs(3),
                none,
            )
            .unwrap();
        assert!(end.contains("остановлена") && end.contains("3.000 с"));
        assert!(s.0.is_none() && s.at(Source::Keyboard, "/game summary", t, none).is_err());
        assert_eq!(calls.get(), 2);
    }
    #[test]
    fn missing_cpu_is_not_zero_and_a_failed_read_breaks_the_interval() {
        assert_eq!(cpu_between(None, Some((1, 2))), None);
        for pair in [(3, 100), (12, 99), (90, 110), (10, 100)] {
            assert_eq!(cpu_between(Some((10, 100)), Some(pair)), None);
        }
        assert_eq!(cpu_between(Some((10, 100)), Some((20, 110))), Some(0));
        assert_eq!(cpu_between(Some((10, 100)), Some((10, 110))), Some(10_000));
        assert!(cpu_between(Some((0, 0)), Some((u64::MAX / 2, u64::MAX))).is_some());
        let t = Instant::now();
        let mut s = Session::default();
        s.at(Source::Keyboard, "/game start", t, || fixed(1))
            .unwrap();
        let bad = s
            .at(Source::Keyboard, "/game sample", t + MIN_GAP, || Readings {
                physical: Some((200, 100)),
                ..Default::default()
            })
            .unwrap();
        assert!(
            bad.contains("CPU всей Windows за 0.250 с: UNAVAILABLE")
                && bad.contains("(занято / всего): UNAVAILABLE")
        );
        let next = s
            .at(Source::Keyboard, "/game sample", t + MIN_GAP * 2, || {
                fixed(3)
            })
            .unwrap();
        assert!(next.contains("CPU всей Windows за 0.250 с: UNAVAILABLE"));
        assert!(s
            .at(Source::Keyboard, "/game sample", t + MIN_GAP * 3, || fixed(
                4
            ))
            .unwrap()
            .contains("50.00%"));
    }
    #[test]
    fn device_fields_reach_the_report_and_summary_uses_only_the_latest_actual_read() {
        let t = Instant::now();
        let mut s = Session::default();
        let start = s
            .at(Source::Keyboard, "/game start", t, || Readings {
                gpu: gpu::Sample::One {
                    gpu_percent: Some(67),
                    used_total: Some((512 << 20, 3072 << 20)),
                    temperature: Some(55),
                    queries: [gpu::Note::Ok; 3],
                },
                ..fixed(1)
            })
            .unwrap();
        assert!(
            start.contains("Устройство NVIDIA целиком")
                && start.contains("GPU 67%")
                && start.contains("512 МиБ из 3072 МиБ")
                && start.contains("55 °C")
        );
        let summary = s.at(Source::Keyboard, "/game summary", t, none).unwrap();
        assert!(
            summary.contains("Последний снимок, +0.000 с")
                && summary.contains("GPU 67%")
                && summary.contains(LIMITS)
        );
        s.at(Source::Keyboard, "/game sample", t + MIN_GAP, || fixed(2))
            .unwrap();
        let summary = s
            .at(Source::Keyboard, "/game stop", t + MIN_GAP, none)
            .unwrap();
        assert!(
            summary.contains("Последний снимок, +0.250 с")
                && summary.contains("VRAM и температура: UNAVAILABLE")
                && !summary.contains("67%")
        );
    }
    #[test]
    fn bounded_report_uses_retained_rows_only_and_restart_resets_interval() {
        let t = Instant::now();
        let mut s = Session::default();
        s.at(Source::Keyboard, "/game start", t, || fixed(1))
            .unwrap();
        let initial_capacity = s.0.as_ref().unwrap().rows.capacity();
        for i in 1..=64u32 {
            s.at(Source::Keyboard, "/game sample", t + MIN_GAP * i, || {
                Readings {
                    aurora: Some((u64::from(i) * 1024 * 1024, 2000)),
                    ..fixed(1 + u64::from(i))
                }
            })
            .unwrap();
        }
        let a = s.0.as_ref().unwrap();
        assert_eq!(a.rows.len(), 32);
        assert_eq!(a.rows.capacity(), initial_capacity);
        let report = s
            .at(
                Source::Keyboard,
                "/game stop",
                t + Duration::from_secs(20),
                none,
            )
            .unwrap();
        assert!(
            report.contains("Всего снимков: 65; в итог вошли последние 32")
                && report.contains("33 МиБ … 64 МиБ (n=32)")
        );
        let fresh = s
            .at(
                Source::Keyboard,
                "/game start",
                t + Duration::from_secs(30),
                || fixed(90),
            )
            .unwrap();
        assert!(fresh.contains("CPU всей Windows: UNAVAILABLE"));
    }
    #[cfg(windows)]
    #[test]
    fn windows_fixture_uses_actual_system_physical_memory_and_only_our_process() {
        let raw = capture();
        let (available, total) = raw
            .physical
            .expect("GlobalMemoryStatusEx must provide physical bytes here");
        assert!(total > 0 && available <= total);
        let (ws, commit) = raw
            .aurora
            .expect("current process counters must be readable");
        assert!(ws > 0 && commit > 0);
        // No FPS or game-specific claim even if the CI agent has a GPU.
        let mut s = Session::default();
        assert!(s
            .command(Source::Keyboard, "/game start")
            .unwrap()
            .contains(LIMITS));
        std::thread::sleep(MIN_GAP + Duration::from_millis(50)); // fixture only; production never schedules a sample
        let actual = s.command(Source::Keyboard, "/game sample").unwrap();
        assert!(actual.contains("Снимок #2") && actual.contains(LIMITS));
        // SAFETY: this read-only Win32 function takes no arguments or handles.
        let groups =
            unsafe { windows_sys::Win32::System::Threading::GetActiveProcessorGroupCount() };
        let cpu = s.0.as_ref().unwrap().rows.back().unwrap().cpu;
        if groups == 1 {
            assert!(cpu.is_some_and(|bp| bp <= 10_000));
        } else {
            assert_eq!(cpu, None);
        }
        assert!(s
            .command(Source::Keyboard, "/game stop")
            .unwrap()
            .contains("Всего снимков: 2"));
    }
}
