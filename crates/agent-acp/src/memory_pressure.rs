//! Lightweight OS memory pressure sampling for adaptive ACP idle-process
//! reclamation.
//!
//! When the host has ample free memory, idle ACP processes keep their normal
//! reuse window so warm sessions and prompt caches stay hot. Under tight or
//! critical memory pressure, the idle timeout shrinks so unused, unattached
//! ACP processes are released promptly and transparently respawned on demand.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SAMPLE_TTL_SECS: u64 = 60;
const TIGHT_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Standard upstream ephemeral prompt-cache window (5 minutes). Under tight
/// memory pressure, idle processes whose last turn finished within this window
/// are retained behind cold-cache processes so active conversations avoid
/// avoidable prompt-cache misses.
pub const PROMPT_CACHE_HOT_WINDOW: Duration = Duration::from_secs(300);

/// Coarse host memory pressure tier used to scale ACP idle-process timeouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryPressureLevel {
    /// >= 20% memory available (or OS normal level).
    Plenty,
    /// 10%..20% memory available (or OS warning level).
    Tight,
    /// < 10% memory available (or OS critical level).
    Critical,
}

impl MemoryPressureLevel {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Plenty => 0,
            Self::Tight => 1,
            Self::Critical => 2,
        }
    }

    const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Tight,
            2 => Self::Critical,
            _ => Self::Plenty,
        }
    }
}

static LAST_SAMPLED_EPOCH_SECS: AtomicU64 = AtomicU64::new(0);
static CACHED_PRESSURE_LEVEL: AtomicU8 = AtomicU8::new(0);

/// Returns `true` when an idle process's last activity still falls within the
/// 5-minute ephemeral prompt-cache hot window.
pub fn is_prompt_cache_hot(last_used_at_ms: i64, now_ms: i64) -> bool {
    let elapsed_ms = now_ms.saturating_sub(last_used_at_ms);
    elapsed_ms >= 0 && (elapsed_ms as u64) < PROMPT_CACHE_HOT_WINDOW.as_millis() as u64
}

/// Computes the effective idle-process reclamation timeout for the current
/// host memory pressure level (without prompt-cache heat protection).
pub fn effective_process_idle_timeout(
    base_timeout: Duration,
    level: MemoryPressureLevel,
) -> Duration {
    effective_process_idle_timeout_with_cache(base_timeout, level, false)
}

/// Computes the effective idle-process reclamation timeout taking both host
/// memory pressure and prompt-cache warmth into account:
/// - `Plenty`: preserves `base_timeout`.
/// - `Tight`: cold-cache processes shrink to `min(base_timeout, 120s)`, while
///   hot-cache processes are protected up to `min(base_timeout, 5m)` so active
///   prompt caches expire naturally before eviction.
/// - `Critical`: reaps immediately (`Duration::ZERO`) to protect host stability.
pub fn effective_process_idle_timeout_with_cache(
    base_timeout: Duration,
    level: MemoryPressureLevel,
    prompt_cache_hot: bool,
) -> Duration {
    match level {
        MemoryPressureLevel::Plenty => base_timeout,
        MemoryPressureLevel::Tight => {
            if prompt_cache_hot {
                base_timeout.min(PROMPT_CACHE_HOT_WINDOW)
            } else {
                base_timeout.min(TIGHT_IDLE_TIMEOUT)
            }
        }
        MemoryPressureLevel::Critical => Duration::ZERO,
    }
}

/// Returns the cached host memory pressure level, refreshing at most once per
/// minute. Always returns [`MemoryPressureLevel::Plenty`] under `cfg!(test)`
/// so unit and integration tests remain deterministic regardless of host load.
pub fn current_memory_pressure() -> MemoryPressureLevel {
    if cfg!(test) {
        return MemoryPressureLevel::Plenty;
    }
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let last_secs = LAST_SAMPLED_EPOCH_SECS.load(Ordering::Relaxed);
    if last_secs != 0 && now_secs.saturating_sub(last_secs) < SAMPLE_TTL_SECS {
        return MemoryPressureLevel::from_u8(CACHED_PRESSURE_LEVEL.load(Ordering::Relaxed));
    }
    let sampled = sample_host_memory_pressure();
    CACHED_PRESSURE_LEVEL.store(sampled.to_u8(), Ordering::Relaxed);
    LAST_SAMPLED_EPOCH_SECS.store(now_secs, Ordering::Relaxed);
    sampled
}

fn sample_host_memory_pressure() -> MemoryPressureLevel {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|content| parse_linux_meminfo(&content))
            .unwrap_or(MemoryPressureLevel::Plenty)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "kern.memorystatus_vm_pressure_level"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|raw| parse_macos_vm_pressure_level(&raw))
            .unwrap_or(MemoryPressureLevel::Plenty)
    }
    #[cfg(target_os = "windows")]
    {
        sample_windows_memory_load()
            .map(classify_windows_memory_load)
            .unwrap_or(MemoryPressureLevel::Plenty)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        MemoryPressureLevel::Plenty
    }
}

/// Classifies Windows `MEMORYSTATUSEX.dwMemoryLoad` (`0..=100` percent in use):
/// `< 80%` Plenty, `80%..90%` Tight, `>= 90%` Critical.
pub fn classify_windows_memory_load(dw_memory_load: u32) -> MemoryPressureLevel {
    if dw_memory_load >= 90 {
        MemoryPressureLevel::Critical
    } else if dw_memory_load >= 80 {
        MemoryPressureLevel::Tight
    } else {
        MemoryPressureLevel::Plenty
    }
}

#[cfg(target_os = "windows")]
fn sample_windows_memory_load() -> Option<u32> {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    // SAFETY: `status` is properly aligned, stack-allocated, and its `dw_length`
    // field is initialized to the exact byte size of `MemoryStatusEx` as
    // required by Win32 `GlobalMemoryStatusEx`.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.dw_memory_load)
}

/// Parses Linux `/proc/meminfo` and classifies memory pressure from
/// `MemAvailable / MemTotal` (`>= 20%` Plenty, `10%..20%` Tight, `< 10%` Critical).
pub fn parse_linux_meminfo(content: &str) -> Option<MemoryPressureLevel> {
    let mut mem_total_kb: Option<u64> = None;
    let mut mem_available_kb: Option<u64> = None;

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            mem_total_kb = parse_meminfo_kb(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            mem_available_kb = parse_meminfo_kb(rest);
        }
        if mem_total_kb.is_some() && mem_available_kb.is_some() {
            break;
        }
    }

    let total = mem_total_kb.filter(|value| *value > 0)?;
    let available = mem_available_kb?;
    let available_pct = (available.saturating_mul(100)) / total;
    Some(if available_pct >= 20 {
        MemoryPressureLevel::Plenty
    } else if available_pct >= 10 {
        MemoryPressureLevel::Tight
    } else {
        MemoryPressureLevel::Critical
    })
}

fn parse_meminfo_kb(raw: &str) -> Option<u64> {
    raw.split_whitespace().next()?.parse::<u64>().ok()
}

/// Parses macOS `sysctl -n kern.memorystatus_vm_pressure_level` output
/// (`1` = normal, `2` = warn, `4` = critical).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn parse_macos_vm_pressure_level(raw: &str) -> Option<MemoryPressureLevel> {
    match raw.trim().parse::<u32>().ok()? {
        0 | 1 => Some(MemoryPressureLevel::Plenty),
        2 => Some(MemoryPressureLevel::Tight),
        level if level >= 4 => Some(MemoryPressureLevel::Critical),
        _ => Some(MemoryPressureLevel::Tight),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_meminfo_thresholds() {
        let plenty = "MemTotal:       16000000 kB\nMemFree:         2000000 kB\nMemAvailable:    4000000 kB\n";
        assert_eq!(
            parse_linux_meminfo(plenty),
            Some(MemoryPressureLevel::Plenty)
        );

        let tight = "MemTotal:       16000000 kB\nMemAvailable:    2400000 kB\n";
        assert_eq!(parse_linux_meminfo(tight), Some(MemoryPressureLevel::Tight));

        let critical = "MemTotal:       16000000 kB\nMemAvailable:     800000 kB\n";
        assert_eq!(
            parse_linux_meminfo(critical),
            Some(MemoryPressureLevel::Critical)
        );
    }

    #[test]
    fn parses_macos_vm_pressure_levels() {
        assert_eq!(
            parse_macos_vm_pressure_level("1\n"),
            Some(MemoryPressureLevel::Plenty)
        );
        assert_eq!(
            parse_macos_vm_pressure_level("2\n"),
            Some(MemoryPressureLevel::Tight)
        );
        assert_eq!(
            parse_macos_vm_pressure_level("4\n"),
            Some(MemoryPressureLevel::Critical)
        );
        assert_eq!(parse_macos_vm_pressure_level("invalid"), None);
    }

    #[test]
    fn classifies_windows_memory_load_thresholds() {
        assert_eq!(
            classify_windows_memory_load(65),
            MemoryPressureLevel::Plenty
        );
        assert_eq!(classify_windows_memory_load(80), MemoryPressureLevel::Tight);
        assert_eq!(classify_windows_memory_load(89), MemoryPressureLevel::Tight);
        assert_eq!(
            classify_windows_memory_load(90),
            MemoryPressureLevel::Critical
        );
        assert_eq!(
            classify_windows_memory_load(98),
            MemoryPressureLevel::Critical
        );
    }

    #[test]
    fn scales_idle_timeout_under_pressure_and_protects_hot_prompt_cache() {
        let base = Duration::from_secs(900);
        assert_eq!(
            effective_process_idle_timeout(base, MemoryPressureLevel::Plenty),
            Duration::from_secs(900)
        );
        assert_eq!(
            effective_process_idle_timeout_with_cache(base, MemoryPressureLevel::Tight, false),
            Duration::from_secs(120)
        );
        assert_eq!(
            effective_process_idle_timeout_with_cache(base, MemoryPressureLevel::Tight, true),
            Duration::from_secs(300)
        );
        assert_eq!(
            effective_process_idle_timeout(Duration::from_secs(45), MemoryPressureLevel::Tight),
            Duration::from_secs(45)
        );
        assert_eq!(
            effective_process_idle_timeout_with_cache(base, MemoryPressureLevel::Critical, true),
            Duration::ZERO
        );

        let now_ms = 1_700_000_000_000;
        assert!(is_prompt_cache_hot(now_ms - 180_000, now_ms));
        assert!(!is_prompt_cache_hot(now_ms - 300_000, now_ms));
        assert!(!is_prompt_cache_hot(now_ms - 600_000, now_ms));
    }
}
