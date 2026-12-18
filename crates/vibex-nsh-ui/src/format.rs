//! Shared human-readable formatting helpers for bytes, durations, latencies,
//! relative times, and compact counts.

use crate::locale::NshLocale;

/// Human-readable byte formatter (`B`, `KB`, `MB`, `GB`, `TB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Human-readable millisecond duration formatter (`42 ms`, `1.2 s`, `3m 12s`).
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1_000.0)
    } else {
        let total_secs = ms / 1_000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        if mins < 60 {
            format!("{mins}m {secs:02}s")
        } else {
            let hours = mins / 60;
            let rem_mins = mins % 60;
            format!("{hours}h {rem_mins:02}m")
        }
    }
}

/// Compact latency formatter (`< 1 ms`, `24 ms`, `1.42 s`).
pub fn format_latency_ms(ms: u64) -> String {
    if ms == 0 {
        "< 1 ms".to_string()
    } else if ms < 1_000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1_000.0)
    }
}

/// Localized relative time formatter for an elapsed number of seconds.
pub fn format_relative_time(elapsed_secs: u64, locale: NshLocale) -> String {
    if elapsed_secs < 45 {
        return locale.tr("just now", "刚刚", "剛剛").to_string();
    }
    let mins = elapsed_secs / 60;
    if mins < 60 {
        return locale.tr_fmt(
            "{n}m ago",
            "{n} 分钟前",
            "{n} 分鐘前",
            &[("n", mins.max(1).to_string())],
        );
    }
    let hours = mins / 60;
    if hours < 24 {
        return locale.tr_fmt(
            "{n}h ago",
            "{n} 小时前",
            "{n} 小時前",
            &[("n", hours.to_string())],
        );
    }
    let days = hours / 24;
    if days < 30 {
        return locale.tr_fmt(
            "{n}d ago",
            "{n} 天前",
            "{n} 天前",
            &[("n", days.to_string())],
        );
    }
    let months = days / 30;
    if months < 12 {
        return locale.tr_fmt(
            "{n}mo ago",
            "{n} 个月前",
            "{n} 個月前",
            &[("n", months.to_string())],
        );
    }
    let years = days / 365;
    locale.tr_fmt(
        "{n}y ago",
        "{n} 年前",
        "{n} 年前",
        &[("n", years.max(1).to_string())],
    )
}

/// Compact count formatter (`950`, `1.2K`, `3.4M`, `2.1B`).
pub fn format_compact_number(value: u64) -> String {
    if value < 1_000 {
        value.to_string()
    } else if value < 1_000_000 {
        let v = value as f64 / 1_000.0;
        if v >= 100.0 {
            format!("{v:.0}K")
        } else {
            format!("{v:.1}K")
        }
    } else if value < 1_000_000_000 {
        let v = value as f64 / 1_000_000.0;
        if v >= 100.0 {
            format!("{v:.0}M")
        } else {
            format!("{v:.1}M")
        }
    } else {
        let v = value as f64 / 1_000_000_000.0;
        format!("{v:.1}B")
    }
}
