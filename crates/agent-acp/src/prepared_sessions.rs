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

use std::fs;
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
        if entry.native_session_id.trim().is_empty() {
            return;
        }
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        file.entries
            .retain(|existing| existing.native_session_id != entry.native_session_id);
        file.entries.push(entry);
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
        if file.entries.len() == before {
            return false;
        }
        self.save_file(&file);
        true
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
        let Some(entry) = removed else {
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
        let entry = removed.unwrap_or_else(|| PreparedSessionEntry {
            native_session_id: native_session_id.to_string(),
            agent_id: agent_id.to_string(),
            transcript_path: None,
            created_at_ms: 0,
        });
        let deleted = cleanup_entry_transcript(&entry, home_dir);
        if had_entry {
            self.save_file(&file);
        }
        deleted
    }

    /// Sweeps stale prepared-session entries older than `max_age_ms`, deleting
    /// any safe native probe transcripts left behind by a previous crash.
    ///
    /// Returns the number of stale entries removed from the ledger.
    pub fn sweep_stale(&self, max_age_ms: i64, now_ms: i64, home_dir: Option<&Path>) -> usize {
        let _guard = lock_ledger_io();
        let mut file = self.load_file();
        if file.entries.is_empty() {
            return 0;
        }
        let mut kept = Vec::with_capacity(file.entries.len());
        let mut swept = 0usize;
        for entry in file.entries {
            if now_ms.saturating_sub(entry.created_at_ms) >= max_age_ms {
                let _ = cleanup_entry_transcript(&entry, home_dir);
                swept += 1;
            } else {
                kept.push(entry);
            }
        }
        if swept > 0 {
            file.entries = kept;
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

impl PreparedSessionLedger {
    fn load_file(&self) -> PreparedSessionLedgerFile {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return PreparedSessionLedgerFile::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn save_file(&self, file: &PreparedSessionLedgerFile) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(bytes) = serde_json::to_vec_pretty(file) else {
            return;
        };
        let seq = LEDGER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(
            ".{}.tmp-{}-{}",
            self.path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("prepared-sessions.json"),
            std::process::id(),
            seq,
        );
        let tmp_path = self.path.with_file_name(tmp_name);
        if fs::write(&tmp_path, &bytes).is_ok() && fs::rename(&tmp_path, &self.path).is_err() {
            // On Windows, `rename` can fail if the target exists and is
            // briefly held; fall back to direct overwrite and remove temp.
            let _ = fs::write(&self.path, &bytes);
            let _ = fs::remove_file(&tmp_path);
        }
    }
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

        ledger.register(PreparedSessionEntry {
            native_session_id: "stale-1".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: Some(stale_transcript.clone()),
            created_at_ms: 1_000,
        });
        ledger.register(PreparedSessionEntry {
            native_session_id: "fresh-2".to_string(),
            agent_id: "claude".to_string(),
            transcript_path: None,
            created_at_ms: 950_000,
        });

        let swept = ledger.sweep_stale(600_000, 1_000_000, Some(&fake_home));
        assert_eq!(swept, 1);
        assert!(!stale_transcript.exists());
        let remaining = ledger.entries();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].native_session_id, "fresh-2");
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
}
