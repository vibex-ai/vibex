//! Anti-pollution ledger for hidden ACP discovery/probe sessions.
//!
//! When Vibex opens an ephemeral `session/new` solely to probe an Agent's model
//! catalog or session configuration options, some CLIs (such as Claude Code or
//! Codex) persist an empty session transcript on disk that would otherwise
//! clutter the user's `claude --resume` / `codex resume` history.
//!
//! This ledger records each in-flight hidden probe session before use, removes
//! its empty transcript once the probe shuts down, and sweeps any orphaned
//! entries left behind by a crash on the next startup.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use vibex_core::unix_timestamp_ms;

static LEDGER_IO_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static LEDGER_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn lock_ledger_io() -> std::sync::MutexGuard<'static, ()> {
    LEDGER_IO_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Default age after which an unclosed prepared-session entry is considered an
/// orphan from a crashed process (10 minutes).
pub const DEFAULT_STALE_PREPARED_SESSION_AGE_MS: i64 = 10 * 60 * 1_000;
/// Maximum size of a prepared-session ledger JSON file loaded from disk (4 MiB).
const MAX_PREPARED_LEDGER_BYTES: usize = 4 * 1024 * 1024;

/// One hidden ACP session tracked for anti-pollution cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedSessionEntry {
    pub native_session_id: String,
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<PathBuf>,
    pub created_at_ms: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreparedSessionLedgerFile {
    #[serde(default)]
    entries: Vec<PreparedSessionEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owner_pids: BTreeMap<String, u32>,
}

/// Atomic JSON ledger for hidden ACP discovery/probe sessions.
#[derive(Debug, Clone)]
pub struct PreparedSessionLedger {
    path: PathBuf,
}

impl PreparedSessionLedger {
    /// Creates a ledger backed by `path` (for example `<vibex_home>/prepared-sessions.json`).
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Derives the standard ledger path next to a Vibex SQLite database path.
    pub fn beside_database(database_path: &Path) -> Self {
        let dir = database_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Self::new(dir.join("prepared-sessions.json"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads all currently tracked prepared-session entries. Missing or
    /// unreadable files return an empty list so discovery never blocks.
    pub fn entries(&self) -> Vec<PreparedSessionEntry> {
        let _guard = lock_ledger_io();
        self.load_file().entries
    }

    /// Records a hidden probe session in the ledger so a crash still leaves a
    /// sweepable trail for the next startup.
    pub fn register(&self, entry: PreparedSessionEntry) {
        self.register_with_owner_pid(entry, Some(std::process::id()));
    }

    fn register_with_owner_pid(&self, entry: PreparedSessionEntry, owner_pid: Option<u32>) {
        if entry.native_session_id.trim().is_empty() {
            return;
        }
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        file.entries
            .retain(|existing| existing.native_session_id != entry.native_session_id);
        match owner_pid {
            Some(pid) => {
                file.owner_pids.insert(entry.native_session_id.clone(), pid);
            }
            None => {
                file.owner_pids.remove(&entry.native_session_id);
            }
        }
        file.entries.push(entry);
        prune_orphan_owner_pids(&mut file);
        self.save_file(&file);
    }

    /// Removes `native_session_id` from the ledger without deleting its native
    /// transcript file on disk. Used when a hidden standby session is promoted
    /// into a visible user topic so its transcript is preserved.
    ///
    /// Returns `true` when an entry was removed.
    pub fn unregister(&self, native_session_id: &str) -> bool {
        if native_session_id.trim().is_empty() {
            return false;
        }
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        let before = file.entries.len();
        file.entries
            .retain(|entry| entry.native_session_id != native_session_id);
        let removed_entry = file.entries.len() != before;
        let removed_owner_pid = file.owner_pids.remove(native_session_id).is_some();
        let pruned = prune_orphan_owner_pids(&mut file);
        if removed_entry || removed_owner_pid || pruned {
            self.save_file(&file);
        }
        removed_entry
    }

    /// Marks `native_session_id` finished, removes it from the ledger, and
    /// deletes its native transcript file if one was created inside a known
    /// Agent state directory.
    ///
    /// Returns `true` when a transcript file was deleted on disk.
    pub fn finish_and_cleanup(&self, native_session_id: &str, home_dir: Option<&Path>) -> bool {
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        let mut removed = None;
        file.entries.retain(|entry| {
            if entry.native_session_id == native_session_id {
                removed = Some(entry.clone());
                false
            } else {
                true
            }
        });
        let removed_owner_pid = file.owner_pids.remove(native_session_id).is_some();
        let pruned = prune_orphan_owner_pids(&mut file);
        let Some(entry) = removed else {
            if removed_owner_pid || pruned {
                self.save_file(&file);
            }
            return false;
        };
        let deleted = cleanup_entry_transcript(&entry, home_dir);
        self.save_file(&file);
        deleted
    }

    /// Fallback cleanup for an unregistered empty standby session: removes any
    /// matching ledger entry if present and deletes the corresponding native
    /// transcript file inside a known native CLI state directory.
    ///
    /// Callers MUST verify the session was never claimed or promoted to a
    /// visible user session before calling this.
    pub fn cleanup_unregistered_transcript(
        &self,
        agent_id: &str,
        native_session_id: &str,
        home_dir: Option<&Path>,
    ) -> bool {
        if native_session_id.trim().is_empty() {
            return false;
        }
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        let mut removed = None;
        file.entries.retain(|entry| {
            if entry.native_session_id == native_session_id {
                removed = Some(entry.clone());
                false
            } else {
                true
            }
        });
        let had_entry = removed.is_some();
        let removed_owner_pid = file.owner_pids.remove(native_session_id).is_some();
        let pruned = prune_orphan_owner_pids(&mut file);
        let entry = removed.unwrap_or_else(|| PreparedSessionEntry {
            native_session_id: native_session_id.to_string(),
            agent_id: agent_id.to_string(),
            transcript_path: None,
            created_at_ms: 0,
        });
        let deleted = cleanup_entry_transcript(&entry, home_dir);
        if had_entry || removed_owner_pid || pruned {
            self.save_file(&file);
        }
        deleted
    }

    /// Sweeps stale prepared-session entries older than `max_age_ms`, deleting
    /// any safe native probe transcripts left behind by a previous crash.
    ///
    /// Entries whose recorded owner PID is still alive are skipped so a
    /// standby or probe session held by a running process is never deleted out
    /// from under it.
    ///
    /// Returns the number of stale entries removed from the ledger.
    pub fn sweep_stale(&self, max_age_ms: i64, now_ms: i64, home_dir: Option<&Path>) -> usize {
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        if file.entries.is_empty() {
            if !file.owner_pids.is_empty() {
                file.owner_pids.clear();
                self.save_file(&file);
            }
            return 0;
        }
        let mut kept = Vec::with_capacity(file.entries.len());
        let mut swept = 0usize;
        for entry in file.entries {
            let is_old = now_ms.saturating_sub(entry.created_at_ms) >= max_age_ms;
            let owned_by_live_process = is_old
                && file
                    .owner_pids
                    .get(&entry.native_session_id)
                    .copied()
                    .is_some_and(owner_pid_is_alive);
            if is_old && !owned_by_live_process {
                let _ = cleanup_entry_transcript(&entry, home_dir);
                file.owner_pids.remove(&entry.native_session_id);
                swept += 1;
            } else {
                kept.push(entry);
            }
        }
        file.entries = kept;
        let pruned = prune_orphan_owner_pids(&mut file);
        if swept > 0 || pruned {
            self.save_file(&file);
        }
        swept
    }

    /// Convenience wrapper that sweeps stale entries using the current clock
    /// and the user's home directory.
    pub fn sweep_stale_default(&self) -> usize {
        let home = user_home_dir();
        self.sweep_stale(
            DEFAULT_STALE_PREPARED_SESSION_AGE_MS,
            unix_timestamp_ms(),
            home.as_deref(),
        )
    }
}

/// Resolves the current user's home directory from standard OS environment variables.
pub fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn read_regular_file_utf8_bounded(path: &Path, max_bytes: usize) -> io::Result<String> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "opened handle is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            ));
        }
    }
    if fstat.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeded {max_bytes}-byte limit"),
        ));
    }

    let initial_cap =
        usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeded {max_bytes}-byte limit"),
        ));
    }
    String::from_utf8(bytes).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

impl PreparedSessionLedger {
    fn load_file(&self) -> PreparedSessionLedgerFile {
        match read_regular_file_utf8_bounded(&self.path, MAX_PREPARED_LEDGER_BYTES) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                PreparedSessionLedgerFile::default()
            }
            Err(error) => {
                tracing::debug!(
                    path = %self.path.display(),
                    error = %error,
                    "ignoring unreadable, oversized, or non-regular prepared-session ledger"
                );
                PreparedSessionLedgerFile::default()
            }
        }
    }

    fn save_file(&self, file: &PreparedSessionLedgerFile) {
        let Some(file_name) = self.path.file_name().filter(|name| !name.is_empty()) else {
            return;
        };
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            && fs::create_dir_all(parent).is_err()
        {
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(file) else {
            return;
        };

        let pid = std::process::id();
        let mut opened = None;
        for _ in 0..64 {
            let seq = LEDGER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let mut tmp_name = OsString::from(".");
            tmp_name.push(file_name);
            tmp_name.push(format!(".tmp.{pid}.{seq}"));
            let tmp_path = self.path.with_file_name(tmp_name);

            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            match options.open(&tmp_path) {
                Ok(tmp_file) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt as _;
                        if tmp_file
                            .set_permissions(fs::Permissions::from_mode(0o600))
                            .is_err()
                        {
                            drop(tmp_file);
                            let _ = fs::remove_file(&tmp_path);
                            return;
                        }
                    }
                    opened = Some((tmp_path, tmp_file));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => return,
            }
        }

        let Some((tmp_path, mut tmp_file)) = opened else {
            return;
        };

        let write_result = tmp_file
            .write_all(&bytes)
            .and_then(|()| tmp_file.sync_all());
        drop(tmp_file);
        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return;
        }

        if rename_replacing(&tmp_path, &self.path).is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
    }
}

fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn prune_orphan_owner_pids(file: &mut PreparedSessionLedgerFile) -> bool {
    let before = file.owner_pids.len();
    let active_ids: HashSet<&str> = file
        .entries
        .iter()
        .map(|entry| entry.native_session_id.as_str())
        .collect();
    file.owner_pids
        .retain(|session_id, _| active_ids.contains(session_id.as_str()));
    file.owner_pids.len() != before
}

fn owner_pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        if Path::new("/proc").is_dir() {
            return match fs::metadata(format!("/proc/{pid}")) {
                Ok(_) => match fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Ok(stat) => !stat
                        .rsplit_once(") ")
                        .and_then(|(_, rest)| rest.chars().next())
                        .is_some_and(|state| matches!(state, 'Z' | 'X')),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                    Err(_) => true,
                },
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                Err(_) => true,
            };
        }
        unix_kill_zero_is_alive(pid)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        unix_kill_zero_is_alive(pid)
    }
    #[cfg(windows)]
    {
        windows_pid_is_alive(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[cfg(any(windows, test))]
const WINDOWS_TASKLIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(any(windows, test))]
const WINDOWS_TASKLIST_MAX_STDOUT_BYTES: usize = 64 * 1024;
#[cfg(any(windows, test))]
const WINDOWS_TASKLIST_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

#[cfg(unix)]
fn unix_kill_zero_is_alive(pid: u32) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if raw_pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 performs existence/permission checks without sending a signal.
    let rc = unsafe { libc::kill(raw_pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(any(windows, test))]
fn run_command_bounded_stdout(
    mut command: std::process::Command,
    timeout: std::time::Duration,
    max_stdout_bytes: usize,
) -> Option<Vec<u8>> {
    use std::io::Read as _;
    use std::process::Stdio;
    use std::time::Instant;

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;

    let stdout_reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut captured = Vec::new();
            let _ = (&mut stdout)
                .take(max_stdout_bytes as u64)
                .read_to_end(&mut captured);
            // Drain any remainder so a noisy child never stalls on a full pipe.
            let _ = io::copy(&mut stdout, &mut io::sink());
            captured
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(reader) = stdout_reader {
                        let _ = reader.join();
                    }
                    return None;
                }
                let remaining = deadline.saturating_duration_since(now);
                std::thread::sleep(remaining.min(WINDOWS_TASKLIST_POLL_INTERVAL));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(reader) = stdout_reader {
                    let _ = reader.join();
                }
                return None;
            }
        }
    };

    let stdout = stdout_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return None;
    }
    Some(stdout)
}

#[cfg(any(windows, test))]
fn parse_tasklist_csv_contains_pid(stdout: &[u8], pid: u32) -> bool {
    let needle = format!(",\"{pid}\",");
    String::from_utf8_lossy(stdout).contains(&needle)
}

#[cfg(windows)]
fn windows_pid_is_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt as _;

    // Windows process IDs fit in signed 32-bit integers, and `tasklist /FI "PID eq <pid>"`
    // rejects values above `i32::MAX` (such as `u32::MAX`) with a non-zero exit status.
    if i32::try_from(pid).is_err() {
        return false;
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let filter = format!("PID eq {pid}");
    let mut command = std::process::Command::new("tasklist");
    command
        .args(["/FI", &filter, "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW);
    let Some(stdout) = run_command_bounded_stdout(
        command,
        WINDOWS_TASKLIST_TIMEOUT,
        WINDOWS_TASKLIST_MAX_STDOUT_BYTES,
    ) else {
        return true;
    };
    parse_tasklist_csv_contains_pid(&stdout, pid)
}

fn cleanup_entry_transcript(entry: &PreparedSessionEntry, home_dir: Option<&Path>) -> bool {
    let candidate = entry.transcript_path.clone().or_else(|| {
        home_dir.and_then(|home| {
            locate_native_probe_transcript(&entry.agent_id, &entry.native_session_id, home)
        })
    });
    let Some(path) = candidate else {
        return false;
    };
    if !is_safe_native_session_transcript_path(&path) {
        tracing::warn!(
            agent_id = entry.agent_id.as_str(),
            path = %path.display(),
            "refusing to delete prepared-session transcript outside known native agent state directories"
        );
        return false;
    }
    match fs::remove_file(&path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::debug!(
                agent_id = entry.agent_id.as_str(),
                path = %path.display(),
                error = %error,
                "failed to remove prepared-session transcript"
            );
            false
        }
    }
}

/// Validates that `path` looks like an individual transcript file inside a
/// known native CLI state directory (never a user workspace or root path).
pub fn is_safe_native_session_transcript_path(path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return false;
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower_name = file_name.to_ascii_lowercase();
    if !(lower_name.ends_with(".jsonl") || lower_name.ends_with(".json")) {
        return false;
    }
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    normalized.contains("/.claude/projects/")
        || normalized.contains("/.codex/sessions/")
        || normalized.contains("/.gemini/tmp/")
        || normalized.contains("/.opencode/")
        || normalized.contains("/.kimi/")
        || normalized.contains("/.pi/agent/sessions/")
        || normalized.contains("/.cursor/")
        || normalized.contains("/.hermes/sessions/")
}

/// Searches standard native CLI session directories for a freshly-created
/// transcript file belonging to `native_session_id` (bounded shallow scan).
pub fn locate_native_probe_transcript(
    agent_id: &str,
    native_session_id: &str,
    home_dir: &Path,
) -> Option<PathBuf> {
    let trimmed = native_session_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return None;
    }
    match agent_id {
        "claude" => {
            let projects_dir = home_dir.join(".claude").join("projects");
            let expected_name = format!("{trimmed}.jsonl");
            find_named_file_bounded(&projects_dir, &expected_name, 2)
        }
        "codex" => {
            // Require a non-trivial session ID length and exact stem / `-<id>.jsonl`
            // suffix match (matching Codex's `rollout-<ts>-<uuid>.jsonl` naming) so
            // short or unrelated IDs can never match another session's transcript.
            if trimmed.len() < 8 {
                return None;
            }
            let codex_home = std::env::var_os("CODEX_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home_dir.join(".codex"));
            let sessions_dir = codex_home.join("sessions");
            find_codex_transcript_bounded(&sessions_dir, trimmed, 4)
        }
        _ => None,
    }
}

fn find_named_file_bounded(dir: &Path, expected_name: &str, max_depth: usize) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if entry.file_type().is_ok_and(|ft| ft.is_file()) {
            if entry.file_name().to_string_lossy() == expected_name {
                return Some(path);
            }
        } else if max_depth > 0
            && entry.file_type().is_ok_and(|ft| ft.is_dir())
            && let Some(found) = find_named_file_bounded(&path, expected_name, max_depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_codex_transcript_bounded(
    dir: &Path,
    session_id: &str,
    max_depth: usize,
) -> Option<PathBuf> {
    let exact_name = format!("{session_id}.jsonl");
    let suffixed_name = format!("-{session_id}.jsonl");
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if entry.file_type().is_ok_and(|ft| ft.is_file()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == exact_name || name.ends_with(&suffixed_name) {
                return Some(path);
            }
        } else if max_depth > 0
            && entry.file_type().is_ok_and(|ft| ft.is_dir())
            && let Some(found) = find_codex_transcript_bounded(&path, session_id, max_depth - 1)
        {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_and_finish_removes_native_probe_transcript() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));
        let fake_home = dir.path().join("home");
        let transcript = fake_home
            .join(".claude")
            .join("projects")
            .join("-tmp-probe")
            .join("sess-probe-1.jsonl");
        fs::create_dir_all(transcript.parent().expect("parent")).expect("mkdir");
        fs::write(&transcript, "{\"type\":\"system\"}\n").expect("write transcript");

        ledger.register(PreparedSessionEntry {
            native_session_id: "sess-probe-1".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 1_000,
        });
        assert_eq!(ledger.entries().len(), 1);

        let deleted = ledger.finish_and_cleanup("sess-probe-1", Some(&fake_home));
        assert!(deleted);
        assert!(!transcript.exists());
        assert!(ledger.entries().is_empty());
    }

    #[test]
    fn safety_guard_refuses_paths_outside_native_agent_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));
        let user_file = dir.path().join("important-workspace-file.json");
        fs::write(&user_file, "{}").expect("write");

        ledger.register(PreparedSessionEntry {
            native_session_id: "sess-unsafe".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: Some(user_file.clone()),
            created_at_ms: 1_000,
        });

        let deleted = ledger.finish_and_cleanup("sess-unsafe", None);
        assert!(!deleted);
        assert!(user_file.exists(), "must never delete non-native files");
        assert!(ledger.entries().is_empty());
    }

    #[test]
    fn stale_sweep_cleans_orphans_but_keeps_recent_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));
        let fake_home = dir.path().join("home");
        let stale_transcript = fake_home
            .join(".claude")
            .join("projects")
            .join("-proj")
            .join("stale-1.jsonl");
        fs::create_dir_all(stale_transcript.parent().expect("parent")).expect("mkdir");
        fs::write(&stale_transcript, "{}\n").expect("write");

        ledger.register_with_owner_pid(
            PreparedSessionEntry {
                native_session_id: "stale-1".to_string(),
                agent_id: "claude".to_string(),
                transcript_path: Some(stale_transcript.clone()),
                created_at_ms: 1_000,
            },
            Some(u32::MAX),
        );
        ledger.register_with_owner_pid(
            PreparedSessionEntry {
                native_session_id: "fresh-2".to_string(),
                agent_id: "claude".to_string(),
                transcript_path: None,
                created_at_ms: 950_000,
            },
            Some(u32::MAX),
        );

        let swept = ledger.sweep_stale(600_000, 1_000_000, Some(&fake_home));
        assert_eq!(swept, 1);
        assert!(!stale_transcript.exists());
        let remaining = ledger.entries();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].native_session_id, "fresh-2");
    }

    #[test]
    fn stale_sweep_skips_sessions_owned_by_a_live_process_and_sweeps_legacy_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));
        let fake_home = dir.path().join("home");
        let projects_dir = fake_home.join(".claude").join("projects").join("-proj");
        fs::create_dir_all(&projects_dir).expect("mkdir");

        let live_transcript = projects_dir.join("live-standby-1.jsonl");
        let legacy_transcript = projects_dir.join("legacy-orphan-2.jsonl");
        fs::write(&live_transcript, "{}\n").expect("write live");
        fs::write(&legacy_transcript, "{}\n").expect("write legacy");

        // `register` records the current live process PID.
        ledger.register(PreparedSessionEntry {
            native_session_id: "live-standby-1".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: Some(live_transcript.clone()),
            created_at_ms: 1_000,
        });
        // A legacy entry from before `ownerPids` existed has no recorded PID.
        ledger.register_with_owner_pid(
            PreparedSessionEntry {
                native_session_id: "legacy-orphan-2".to_string(),
                agent_id: "claude".to_string(),
                transcript_path: Some(legacy_transcript.clone()),
                created_at_ms: 1_000,
            },
            None,
        );

        let swept = ledger.sweep_stale(600_000, 1_000_000, Some(&fake_home));
        assert_eq!(swept, 1);
        assert!(
            live_transcript.exists(),
            "sweep must not delete a transcript owned by a live process"
        );
        assert!(!legacy_transcript.exists());

        let loaded = ledger.load_file();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].native_session_id, "live-standby-1");
        assert_eq!(
            loaded.owner_pids.get("live-standby-1"),
            Some(&std::process::id())
        );
        assert!(!loaded.owner_pids.contains_key("legacy-orphan-2"));
    }

    #[test]
    fn removal_paths_prune_owner_pids_and_orphan_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));

        ledger.register(PreparedSessionEntry {
            native_session_id: "sess-a".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 1_000,
        });
        ledger.register(PreparedSessionEntry {
            native_session_id: "sess-b".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 2_000,
        });

        // Inject an orphan key in owner_pids to verify pruning.
        let mut corrupted = ledger.load_file();
        corrupted
            .owner_pids
            .insert("orphan-ghost".to_string(), 12_345);
        ledger.save_file(&corrupted);

        assert!(ledger.unregister("sess-a"));
        let after_unregister = ledger.load_file();
        assert!(!after_unregister.owner_pids.contains_key("sess-a"));
        assert!(!after_unregister.owner_pids.contains_key("orphan-ghost"));
        assert_eq!(
            after_unregister.owner_pids.get("sess-b"),
            Some(&std::process::id())
        );

        let _ = ledger.finish_and_cleanup("sess-b", None);
        let after_finish = ledger.load_file();
        assert!(after_finish.entries.is_empty());
        assert!(after_finish.owner_pids.is_empty());
    }

    #[test]
    fn unregister_removes_ledger_entry_without_deleting_transcript() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));
        let fake_home = dir.path().join("home");
        let transcript = fake_home
            .join(".claude")
            .join("projects")
            .join("-proj")
            .join("standby-claimed-1.jsonl");
        fs::create_dir_all(transcript.parent().expect("parent")).expect("mkdir");
        fs::write(&transcript, "{\"type\":\"system\"}\n").expect("write transcript");

        ledger.register(PreparedSessionEntry {
            native_session_id: "standby-claimed-1".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: Some(transcript.clone()),
            created_at_ms: 1_000,
        });
        assert_eq!(ledger.entries().len(), 1);

        assert!(ledger.unregister("standby-claimed-1"));
        assert!(!ledger.unregister("standby-claimed-1"));
        assert!(ledger.entries().is_empty());
        assert!(
            transcript.exists(),
            "unregister must preserve the claimed session transcript on disk"
        );
    }

    #[test]
    fn cleanup_unregistered_transcript_deletes_safe_files_and_guards_codex_and_traversal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger = PreparedSessionLedger::new(dir.path().join("prepared-sessions.json"));
        let fake_home = dir.path().join("home");

        // 1. Unregistered Claude transcript is removed cleanly.
        let claude_transcript = fake_home
            .join(".claude")
            .join("projects")
            .join("-proj")
            .join("unreg-claude-1234.jsonl");
        fs::create_dir_all(claude_transcript.parent().unwrap()).expect("mkdir");
        fs::write(&claude_transcript, "{\"type\":\"system\"}\n").expect("write");
        assert!(ledger.cleanup_unregistered_transcript(
            "claude",
            "unreg-claude-1234",
            Some(&fake_home)
        ));
        assert!(!claude_transcript.exists());

        // 2. Also removes matching ledger entry when present.
        let claude_registered = fake_home
            .join(".claude")
            .join("projects")
            .join("-proj")
            .join("reg-claude-5678.jsonl");
        fs::write(&claude_registered, "{}\n").expect("write");
        ledger.register(PreparedSessionEntry {
            native_session_id: "reg-claude-5678".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 1_000,
        });
        assert!(ledger.cleanup_unregistered_transcript(
            "claude",
            "reg-claude-5678",
            Some(&fake_home)
        ));
        assert!(!claude_registered.exists());
        assert!(ledger.entries().is_empty());

        // 3. Codex matching requires `-<id>.jsonl` suffix / non-trivial length (not arbitrary substring).
        let codex_dir = fake_home
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("12");
        fs::create_dir_all(&codex_dir).expect("mkdir codex");
        let codex_target = codex_dir.join("rollout-2026-12-22-019b1234-5678-7000.jsonl");
        let codex_other = codex_dir.join("rollout-2026-12-22-019b1234-5678-7000-extra.jsonl");
        fs::write(&codex_target, "{}\n").expect("write target");
        fs::write(&codex_other, "{}\n").expect("write other");

        assert!(
            !ledger.cleanup_unregistered_transcript("codex", "2026", Some(&fake_home)),
            "short IDs must never match Codex transcripts"
        );
        assert!(codex_target.exists() && codex_other.exists());

        assert!(ledger.cleanup_unregistered_transcript(
            "codex",
            "019b1234-5678-7000",
            Some(&fake_home)
        ));
        assert!(!codex_target.exists());
        assert!(
            codex_other.exists(),
            "suffix match must not delete unrelated Codex transcript with extra suffix"
        );

        // 4. Path traversal IDs are refused.
        assert!(!ledger.cleanup_unregistered_transcript("claude", "../escape", Some(&fake_home)));
    }

    fn tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn save_file_enforces_0600_and_cleans_up_temp_files_when_rename_fails_onto_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger_path = dir.path().join("prepared-sessions.json");
        let ledger = PreparedSessionLedger::new(ledger_path.clone());

        ledger.register(PreparedSessionEntry {
            native_session_id: "sess-perm-1".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 1_000,
        });
        assert_eq!(ledger.entries().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&ledger_path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);

            // Replace a pre-existing 0644 file with a 0600 atomic replacement.
            fs::set_permissions(&ledger_path, fs::Permissions::from_mode(0o644)).expect("set 0644");
            ledger.register(PreparedSessionEntry {
                native_session_id: "sess-perm-2".to_string(),
                agent_id: "claude".to_string(),
                transcript_path: None,
                created_at_ms: 2_000,
            });
            let mode = fs::metadata(&ledger_path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(tmp_entries(dir.path()).is_empty());

        // Rename failure over an existing directory must leave zero .tmp. files.
        let blocked_dir = dir.path().join("blocked");
        fs::create_dir(&blocked_dir).expect("mkdir blocked");
        let target_as_dir = blocked_dir.join("prepared-sessions.json");
        fs::create_dir(&target_as_dir).expect("mkdir target as dir");
        let blocked_ledger = PreparedSessionLedger::new(target_as_dir.clone());
        blocked_ledger.register(PreparedSessionEntry {
            native_session_id: "sess-blocked".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 3_000,
        });
        assert!(target_as_dir.is_dir());
        assert!(
            tmp_entries(&blocked_dir).is_empty(),
            "failed rename onto a directory must leave zero .tmp. files behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn save_file_refuses_to_traverse_planted_tmp_and_target_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let dir = tempfile::tempdir().expect("tempdir");
        let ledger_path = dir.path().join("prepared-sessions.json");
        let ledger = PreparedSessionLedger::new(ledger_path.clone());

        // 1. Plant symlinks at upcoming `.tmp.` candidate names and verify
        // `create_new(true)` skips them without writing through to the victim.
        let tmp_victim = dir.path().join("tmp-victim.txt");
        fs::write(&tmp_victim, b"untouched-tmp").expect("seed tmp victim");
        let pid = std::process::id();
        let planted: Vec<PathBuf>;
        {
            let _guard = lock_ledger_io();
            let base_seq = LEDGER_TMP_SEQ.load(Ordering::Relaxed);
            planted = (0..4)
                .map(|offset| {
                    let link = dir.path().join(format!(
                        ".prepared-sessions.json.tmp.{pid}.{}",
                        base_seq + offset
                    ));
                    symlink(&tmp_victim, &link).expect("plant tmp symlink");
                    link
                })
                .collect();

            let mut file = PreparedSessionLedgerFile::default();
            file.entries.push(PreparedSessionEntry {
                native_session_id: "sess-symlink-safe".to_string(),
                agent_id: "claude".to_string(),
                transcript_path: None,
                created_at_ms: 1_000,
            });
            ledger.save_file(&file);
        }

        assert_eq!(
            fs::read(&tmp_victim).expect("read tmp victim"),
            b"untouched-tmp",
            "save_file must never write through a planted .tmp symlink"
        );
        for link in &planted {
            assert!(
                fs::symlink_metadata(link)
                    .expect("planted symlink metadata")
                    .file_type()
                    .is_symlink()
            );
            let _ = fs::remove_file(link);
        }
        assert_eq!(ledger.entries().len(), 1);
        assert_eq!(ledger.entries()[0].native_session_id, "sess-symlink-safe");
        let mode = fs::metadata(&ledger_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert!(tmp_entries(dir.path()).is_empty());

        // 2. Plant a symlink at the target ledger path and verify atomic rename
        // replaces the symlink without modifying its target.
        let target_victim = dir.path().join("target-victim.txt");
        fs::write(&target_victim, b"untouched-target").expect("seed target victim");
        let link_ledger_path = dir.path().join("linked-prepared-sessions.json");
        symlink(&target_victim, &link_ledger_path).expect("plant target symlink");

        let linked_ledger = PreparedSessionLedger::new(link_ledger_path.clone());
        linked_ledger.register(PreparedSessionEntry {
            native_session_id: "sess-target-link".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 2_000,
        });

        assert_eq!(
            fs::read(&target_victim).expect("read target victim"),
            b"untouched-target",
            "save_file must replace target symlink rather than writing through it"
        );
        assert!(
            !fs::symlink_metadata(&link_ledger_path)
                .expect("replaced metadata")
                .file_type()
                .is_symlink(),
            "target symlink must be atomically replaced by a regular file"
        );
        let mode = fs::metadata(&link_ledger_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(linked_ledger.entries().len(), 1);
        assert_eq!(
            linked_ledger.entries()[0].native_session_id,
            "sess-target-link"
        );
        assert!(tmp_entries(dir.path()).is_empty());
    }

    #[test]
    fn save_file_handles_bare_relative_filename_with_empty_parent() {
        if std::env::var_os("VIBEX_ACP_PREPARED_BARE_RELATIVE").is_some() {
            let path = PathBuf::from("bare-prepared-sessions.json");
            assert_eq!(path.parent(), Some(Path::new("")));
            let ledger = PreparedSessionLedger::new(path);
            ledger.register(PreparedSessionEntry {
                native_session_id: "sess-bare-rel".to_string(),
                agent_id: "claude".to_string(),
                transcript_path: None,
                created_at_ms: 1_000,
            });
            assert_eq!(ledger.entries().len(), 1);
            return;
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "prepared_sessions::tests::save_file_handles_bare_relative_filename_with_empty_parent",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_ACP_PREPARED_BARE_RELATIVE", "1")
            .output()
            .expect("run bare relative subprocess test");
        assert!(
            output.status.success(),
            "bare relative subprocess failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let target = dir.path().join("bare-prepared-sessions.json");
        assert!(target.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(tmp_entries(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn unix_kill_zero_is_alive_handles_live_invalid_and_reaped_pids() {
        assert!(unix_kill_zero_is_alive(std::process::id()));
        assert!(!unix_kill_zero_is_alive(0));
        assert!(!unix_kill_zero_is_alive(u32::MAX));
        assert!(!unix_kill_zero_is_alive((i32::MAX as u32) + 1));

        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("spawn short-lived child");
        let exited_pid = child.id();
        let status = child.wait().expect("reap short-lived child");
        assert!(status.success());
        assert!(
            !unix_kill_zero_is_alive(exited_pid),
            "reaped child PID {exited_pid} must be reported dead"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bounded_stdout_command_caps_output_drains_remainder_and_enforces_timeout() {
        // 1. Noisy output exceeding the 64 KiB cap is truncated cleanly while draining.
        let mut noisy = std::process::Command::new("/bin/sh");
        noisy.args(["-c", "dd if=/dev/zero bs=1024 count=128 2>/dev/null"]);
        let captured = run_command_bounded_stdout(
            noisy,
            WINDOWS_TASKLIST_TIMEOUT,
            WINDOWS_TASKLIST_MAX_STDOUT_BYTES,
        )
        .expect("bounded noisy command should succeed");
        assert_eq!(captured.len(), WINDOWS_TASKLIST_MAX_STDOUT_BYTES);

        // 2. Hanging child is terminated promptly once the deadline expires.
        let mut hanging = std::process::Command::new("/bin/sh");
        hanging.args(["-c", "exec sleep 30"]);
        let start = std::time::Instant::now();
        let timed_out = run_command_bounded_stdout(
            hanging,
            std::time::Duration::from_millis(120),
            WINDOWS_TASKLIST_MAX_STDOUT_BYTES,
        );
        assert!(timed_out.is_none());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "timed-out child must be killed promptly"
        );

        // 3. Non-zero exit returns None so callers conservatively keep the entry.
        let mut failing = std::process::Command::new("/bin/sh");
        failing.args(["-c", "exit 1"]);
        assert!(
            run_command_bounded_stdout(
                failing,
                WINDOWS_TASKLIST_TIMEOUT,
                WINDOWS_TASKLIST_MAX_STDOUT_BYTES,
            )
            .is_none()
        );

        // 4. CSV PID matching checks exact quoted PID column.
        assert!(parse_tasklist_csv_contains_pid(
            br#""vibex.exe","4242","Console","1","12,345 K""#,
            4242,
        ));
        assert!(!parse_tasklist_csv_contains_pid(
            br#""vibex.exe","42420","Console","1","12,345 K""#,
            4242,
        ));
        assert!(!parse_tasklist_csv_contains_pid(
            b"INFO: No tasks are running which match the specified criteria.",
            4242,
        ));
    }

    #[test]
    fn load_file_rejects_directories_and_oversized_files_and_handles_missing() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Missing file -> NotFound -> empty default ledger.
        let missing = dir.path().join("does-not-exist.json");
        let missing_err = read_regular_file_utf8_bounded(&missing, MAX_PREPARED_LEDGER_BYTES)
            .expect_err("missing ledger must return NotFound");
        assert_eq!(missing_err.kind(), io::ErrorKind::NotFound);
        assert!(PreparedSessionLedger::new(missing).entries().is_empty());

        // Directory at ledger path -> rejected cleanly.
        let as_dir = dir.path().join("dir-ledger.json");
        fs::create_dir(&as_dir).expect("mkdir");
        let dir_err = read_regular_file_utf8_bounded(&as_dir, MAX_PREPARED_LEDGER_BYTES)
            .expect_err("directory must be rejected");
        assert_eq!(dir_err.kind(), io::ErrorKind::InvalidInput);
        assert!(PreparedSessionLedger::new(as_dir).entries().is_empty());

        // Oversized (> 4 MiB) valid JSON ledger -> rejected without slurping.
        let oversized = dir.path().join("oversized.json");
        let prefix =
            r#"{"entries":[{"nativeSessionId":"big-1","agentId":"claude","createdAtMs":1000}]}"#;
        let mut padded = Vec::with_capacity(MAX_PREPARED_LEDGER_BYTES + 128);
        padded.extend_from_slice(prefix.as_bytes());
        padded.resize(MAX_PREPARED_LEDGER_BYTES + 1, b' ');
        fs::write(&oversized, &padded).expect("write oversized ledger");
        let size_err = read_regular_file_utf8_bounded(&oversized, MAX_PREPARED_LEDGER_BYTES)
            .expect_err("oversized ledger must be rejected");
        assert_eq!(size_err.kind(), io::ErrorKind::InvalidData);
        assert!(PreparedSessionLedger::new(oversized).entries().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn load_file_rejects_symlinks_and_fifos_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("tempdir");

        // Symlink pointing to a valid ledger JSON must not be followed.
        let real_ledger = dir.path().join("real.json");
        fs::write(
            &real_ledger,
            r#"{"entries":[{"nativeSessionId":"via-symlink","agentId":"claude","createdAtMs":1000}]}"#,
        )
        .expect("write real ledger");
        let link_path = dir.path().join("symlink.json");
        symlink(&real_ledger, &link_path).expect("create symlink");

        let link_err = read_regular_file_utf8_bounded(&link_path, MAX_PREPARED_LEDGER_BYTES)
            .expect_err("symlink ledger must be rejected");
        assert_eq!(link_err.kind(), io::ErrorKind::InvalidInput);
        assert!(PreparedSessionLedger::new(link_path).entries().is_empty());

        // Named pipe (FIFO) must be rejected immediately without blocking.
        let fifo_path = dir.path().join("ledger.fifo");
        let c_path = CString::new(fifo_path.as_os_str().as_bytes()).expect("cstr");
        // SAFETY: `c_path` is a valid NUL-terminated path for creating a test FIFO.
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed: {}", io::Error::last_os_error());

        let start = std::time::Instant::now();
        let fifo_err = read_regular_file_utf8_bounded(&fifo_path, MAX_PREPARED_LEDGER_BYTES)
            .expect_err("FIFO ledger must be rejected");
        assert_eq!(fifo_err.kind(), io::ErrorKind::InvalidInput);
        assert!(PreparedSessionLedger::new(fifo_path).entries().is_empty());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "FIFO rejection must not block"
        );
    }
}
