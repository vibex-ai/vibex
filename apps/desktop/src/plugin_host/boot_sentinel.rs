//! Crash-loop boot sentinel for automatic desktop Safe Mode recovery (P0-2).
//!
//! Before desktop plugin themes, visuals, or slots are loaded on startup,
//! [`begin_boot_watch`] records an unclean-boot attempt atomically in
//! `<vibex_home>/plugins/boot-sentinel.json`. Once the main workbench renders
//! stably for a short settling window (~5 seconds), [`mark_boot_stable`]
//! clears the file.
//!
//! If two consecutive startups terminate abnormally before reaching the stable
//! checkpoint (e.g. a plugin theme, shader, or native crash), the next startup
//! automatically activates `safe_mode` so the user is never locked out of
//! Vibex even without knowing the `--safe-mode` CLI flag.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use vibex_core::unix_timestamp_ms;

/// Number of consecutive unclean startups that trigger automatic Safe Mode.
pub const BOOT_SENTINEL_CRASH_THRESHOLD: u32 = 2;

static AUTO_SAFE_MODE_TRIGGERED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BootSentinelRecord {
    consecutive_failures: u32,
    last_boot_at_ms: i64,
    pid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootSentinelOutcome {
    Armed { attempt: u32 },
    AutoSafeModeTriggered { previous_failures: u32 },
}

pub fn sentinel_file_path(home_dir: &Path) -> PathBuf {
    home_dir.join("plugins").join("boot-sentinel.json")
}

/// Returns `true` when the current process automatically entered Safe Mode due
/// to consecutive prior startup crashes.
pub fn was_auto_safe_mode_triggered() -> bool {
    AUTO_SAFE_MODE_TRIGGERED.load(Ordering::Relaxed)
}

/// Clears the in-process automatic Safe Mode indicator when the user exits
/// Safe Mode from Config Center.
pub fn clear_auto_safe_mode_flag() {
    AUTO_SAFE_MODE_TRIGGERED.store(false, Ordering::SeqCst);
}

/// Arms the boot sentinel before plugins are loaded. Returns
/// [`BootSentinelOutcome::AutoSafeModeTriggered`] when at least
/// [`BOOT_SENTINEL_CRASH_THRESHOLD`] consecutive prior boots failed to clear
/// the sentinel.
pub fn begin_boot_watch(home_dir: &Path) -> BootSentinelOutcome {
    let path = sentinel_file_path(home_dir);
    let prev_failures = read_sentinel(&path)
        .map(|rec| rec.consecutive_failures)
        .unwrap_or(0);

    if prev_failures >= BOOT_SENTINEL_CRASH_THRESHOLD {
        AUTO_SAFE_MODE_TRIGGERED.store(true, Ordering::SeqCst);
        return BootSentinelOutcome::AutoSafeModeTriggered {
            previous_failures: prev_failures,
        };
    }

    let next_attempt = prev_failures.saturating_add(1);
    let record = BootSentinelRecord {
        consecutive_failures: next_attempt,
        last_boot_at_ms: unix_timestamp_ms(),
        pid: std::process::id(),
    };
    let _ = write_sentinel_atomic(&path, &record);
    BootSentinelOutcome::Armed {
        attempt: next_attempt,
    }
}

/// Clears the boot sentinel once the desktop window has rendered stably.
pub fn mark_boot_stable(home_dir: &Path) {
    let path = sentinel_file_path(home_dir);
    let _ = fs::remove_file(path);
}

fn read_sentinel(path: &Path) -> Option<BootSentinelRecord> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.len() > 8 * 1024 {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_sentinel_atomic(path: &Path, record: &BootSentinelRecord) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    let serialized = serde_json::to_vec(record)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_file_name(format!(".boot-sentinel.{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(&serialized)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_sentinel_triggers_auto_safe_mode_after_two_unclean_boots_and_recovers() {
        let dir = tempfile::tempdir().expect("sentinel tempdir");
        let home = dir.path();

        // Unclean boot #1 -> armed (attempt 1)
        assert_eq!(
            begin_boot_watch(home),
            BootSentinelOutcome::Armed { attempt: 1 }
        );
        assert!(sentinel_file_path(home).is_file());

        // Unclean boot #2 (sentinel was never cleared) -> armed (attempt 2)
        assert_eq!(
            begin_boot_watch(home),
            BootSentinelOutcome::Armed { attempt: 2 }
        );

        // Boot #3 sees 2 consecutive failures -> automatic Safe Mode!
        assert_eq!(
            begin_boot_watch(home),
            BootSentinelOutcome::AutoSafeModeTriggered {
                previous_failures: 2
            }
        );

        // Once user recovers and window stabilizes, clearing resets the cycle.
        mark_boot_stable(home);
        assert!(!sentinel_file_path(home).exists());
        assert_eq!(
            begin_boot_watch(home),
            BootSentinelOutcome::Armed { attempt: 1 }
        );
        mark_boot_stable(home);
        assert!(!sentinel_file_path(home).exists());
    }
}
