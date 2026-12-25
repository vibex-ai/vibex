//! Bounded Markdown memory service for Vibex Bots with secret redaction,
//! automatic overflow archiving, append-only Undo journal, and anti-accidental
//! deletion turn baselines.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Hard upper bound on any single Bot memory, topic, or journal file read.
const MAX_BOT_MEMORY_READ_BYTES: u64 = 8 * 1024 * 1024;

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

fn create_private_parent_dir(path: &Path, err_code: &'static str) -> VibexResult<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|err| {
                VibexError::storage(
                    err_code,
                    format!("failed to create directory {}: {err}", parent.display()),
                )
            })
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(parent).map_err(|err| {
            VibexError::storage(
                err_code,
                format!("failed to create directory {}: {err}", parent.display()),
            )
        })
    }
}

fn open_private_append_file(path: &Path, err_code: &'static str) -> VibexResult<fs::File> {
    create_private_parent_dir(path, err_code)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(VibexError::storage(
                err_code,
                format!("refusing to append to symlink {}", path.display()),
            ));
        }
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(VibexError::storage(
                err_code,
                format!("refusing to append to non-regular file {}", path.display()),
            ));
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(VibexError::storage(
                err_code,
                format!("failed to inspect {}: {err}", path.display()),
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(unix_o_nofollow_flag());
    }

    let file = options.open(path).map_err(|err| {
        VibexError::storage(
            err_code,
            format!("failed to open {}: {err}", path.display()),
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|err| {
                VibexError::storage(
                    err_code,
                    format!(
                        "failed to enforce 0600 permissions on {}: {err}",
                        path.display()
                    ),
                )
            })?;
    }

    Ok(file)
}

fn read_bounded_file(
    path: &Path,
    err_code: &'static str,
    allow_missing: bool,
) -> VibexResult<String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(VibexError::storage(
                err_code,
                format!("refusing to read symlink {}", path.display()),
            ));
        }
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(VibexError::storage(
                err_code,
                format!("refusing to read non-regular file {}", path.display()),
            ));
        }
        Ok(_) => {}
        Err(err) if allow_missing && err.kind() == io::ErrorKind::NotFound => {
            return Ok(String::new());
        }
        Err(err) => {
            return Err(VibexError::storage(
                err_code,
                format!("failed to inspect {}: {err}", path.display()),
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(unix_o_nofollow_flag());
    }

    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) if allow_missing && err.kind() == io::ErrorKind::NotFound => {
            return Ok(String::new());
        }
        Err(err) => {
            return Err(VibexError::storage(
                err_code,
                format!("failed to read {}: {err}", path.display()),
            ));
        }
    };

    let metadata = file.metadata().map_err(|err| {
        VibexError::storage(
            err_code,
            format!("failed to inspect {}: {err}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(VibexError::storage(
            err_code,
            format!("refusing to read non-regular file {}", path.display()),
        ));
    }

    let mut buf = Vec::new();
    file.take(MAX_BOT_MEMORY_READ_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|err| {
            VibexError::storage(
                err_code,
                format!("failed to read {}: {err}", path.display()),
            )
        })?;
    if buf.len() as u64 > MAX_BOT_MEMORY_READ_BYTES {
        return Err(VibexError::storage(
            err_code,
            format!(
                "file {} exceeds maximum readable size of {MAX_BOT_MEMORY_READ_BYTES} bytes",
                path.display()
            ),
        ));
    }

    String::from_utf8(buf).map_err(|err| {
        VibexError::storage(
            err_code,
            format!("file {} is not valid UTF-8: {err}", path.display()),
        )
    })
}

use vibex_core::{
    BOT_MEMORY_MAX_BYTES, BOT_MEMORY_MAX_LINES, BOT_THREAD_MEMORY_MAX_BYTES,
    BOT_THREAD_MEMORY_MAX_LINES, BotId, BotMemoryJournalEntry, BotMemoryScope, BotMemorySnapshot,
    BotMemoryTopicSummary, BotRecord, VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};

use crate::home_fs::{BotHomeFs, BotHomePaths, atomic_write, is_reserved_memory_topic};
use crate::redaction::redact_secrets;

/// Request to save a durable fact/preference/note into a Bot's Markdown memory.
#[derive(Debug, Clone)]
pub struct MemorySaveRequest {
    pub scope: BotMemoryScope,
    pub session_id: Option<VibexSessionId>,
    pub topic: Option<String>,
    pub section: Option<String>,
    pub content: String,
    pub until: Option<String>,
}

/// Snapshot captured before a Bot turn begins so the host can detect accidental
/// mass deletion of `MEMORY.md` if a tool edited the file directly.
#[derive(Debug, Clone)]
pub struct MemoryTurnBaseline {
    pub bot_id: BotId,
    pub captured_at_ms: i64,
    pub global_content: String,
    pub global_lines: usize,
}

/// Summary of memory mutations made by other sessions of the same Bot since the
/// last turn in the current session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryDelta {
    pub timestamp_ms: i64,
    pub action: String,
    pub summary: String,
}

/// Thread-safe per-Bot memory manager.
#[derive(Debug, Clone)]
pub struct BotMemoryService {
    home_fs: BotHomeFs,
    locks: Arc<Mutex<HashMap<BotId, Arc<Mutex<()>>>>>,
}

impl BotMemoryService {
    pub fn new(home_fs: BotHomeFs) -> Self {
        Self {
            home_fs,
            locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn bot_lock(&self, bot_id: &BotId) -> Arc<Mutex<()>> {
        let mut map = self
            .locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.entry(bot_id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Removes the per-Bot mutex entry when a Bot is permanently deleted.
    pub fn remove_bot_lock(&self, bot_id: &BotId) {
        self.locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(bot_id);
    }

    /// Saves a redacted entry into `MEMORY.md`, a thread note, or a topic file,
    /// enforcing line/byte budgets and recording an undoable journal entry.
    pub fn save_memory(
        &self,
        bot_id: &BotId,
        slug: &str,
        request: MemorySaveRequest,
    ) -> VibexResult<BotMemoryJournalEntry> {
        let lock = self.bot_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let paths = self.home_fs.paths_for_slug(slug);
        let (target_path, target_label, max_lines, max_bytes) = resolve_memory_target(
            &paths,
            request.scope,
            request.session_id.as_ref(),
            request.topic.as_deref(),
        )?;

        let redacted = redact_secrets(request.content.trim());
        let clean_body = redacted.sanitized.replace('\r', "");
        if clean_body.trim().is_empty() {
            return Err(VibexError::validation(
                "bot_memory_empty",
                "memory content must not be empty",
            ));
        }

        let mut bullet = format!("- {}", clean_body.trim().trim_start_matches("- ").trim());
        if let Some(until) = request
            .until
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            validate_iso_date(until)?;
            bullet.push_str(&format!(" · until {until}"));
        }

        let previous_content = read_optional_file(&target_path)?;
        let merged =
            append_bullet_to_markdown(&previous_content, request.section.as_deref(), &bullet);
        let (bounded, archived_lines) = enforce_budget(&merged, max_lines, max_bytes);

        atomic_write(&target_path, bounded.as_bytes())?;
        if !archived_lines.is_empty() {
            append_to_archive(&paths.memory_archive_path, &target_label, &archived_lines)?;
        }

        let entry = BotMemoryJournalEntry {
            id: format!("mem_{}", uuid::Uuid::new_v4().simple()),
            bot_id: bot_id.clone(),
            timestamp_ms: unix_timestamp_ms(),
            action: "save".to_string(),
            scope: request.scope,
            target_file: target_label,
            summary: truncate_summary(&bullet, 120),
            previous_content,
            new_content: bounded,
            archived_lines,
            undone: false,
        };
        append_journal_entry(&paths.journal_path, &entry)?;
        Ok(entry)
    }

    /// Removes lines matching `query` (case-insensitive substring) from the
    /// target memory file and records an undoable journal entry.
    pub fn forget_memory(
        &self,
        bot_id: &BotId,
        slug: &str,
        scope: BotMemoryScope,
        session_id: Option<&VibexSessionId>,
        topic: Option<&str>,
        query: &str,
    ) -> VibexResult<Option<BotMemoryJournalEntry>> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Err(VibexError::validation(
                "bot_memory_forget_empty",
                "forget query must not be empty",
            ));
        }

        let lock = self.bot_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let paths = self.home_fs.paths_for_slug(slug);
        let (target_path, target_label, _, _) =
            resolve_memory_target(&paths, scope, session_id, topic)?;
        let previous_content = read_optional_file(&target_path)?;
        if previous_content.is_empty() {
            return Ok(None);
        }

        let mut kept = Vec::new();
        let mut removed = Vec::new();
        for line in previous_content.lines() {
            if !line.trim_start().starts_with('#') && line.to_lowercase().contains(&needle) {
                removed.push(line.to_string());
            } else {
                kept.push(line.to_string());
            }
        }
        if removed.is_empty() {
            return Ok(None);
        }

        let mut new_content = kept.join("\n");
        if !new_content.ends_with('\n') {
            new_content.push('\n');
        }
        atomic_write(&target_path, new_content.as_bytes())?;

        let entry = BotMemoryJournalEntry {
            id: format!("mem_{}", uuid::Uuid::new_v4().simple()),
            bot_id: bot_id.clone(),
            timestamp_ms: unix_timestamp_ms(),
            action: "forget".to_string(),
            scope,
            target_file: target_label,
            summary: format!(
                "Removed {} line(s) matching '{}'",
                removed.len(),
                truncate_summary(query.trim(), 60)
            ),
            previous_content,
            new_content,
            archived_lines: removed,
            undone: false,
        };
        append_journal_entry(&paths.journal_path, &entry)?;
        Ok(Some(entry))
    }

    /// Reverts a previous memory journal entry, restoring its `previous_content`.
    pub fn undo_memory_entry(
        &self,
        bot_id: &BotId,
        slug: &str,
        journal_id: &str,
    ) -> VibexResult<BotMemoryJournalEntry> {
        let lock = self.bot_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let paths = self.home_fs.paths_for_slug(slug);
        let mut entries = read_journal_entries(&paths.journal_path)?;
        let Some(pos) = entries.iter().position(|e| e.id == journal_id) else {
            return Err(VibexError::validation(
                "bot_memory_journal_not_found",
                format!("memory journal entry '{journal_id}' not found"),
            ));
        };
        if entries[pos].undone {
            return Ok(entries[pos].clone());
        }

        let target_path = resolve_safe_memory_undo_path(&paths, &entries[pos].target_file)?;
        atomic_write(&target_path, entries[pos].previous_content.as_bytes())?;
        entries[pos].undone = true;
        let updated = entries[pos].clone();
        write_journal_entries(&paths.journal_path, &entries)?;
        Ok(updated)
    }

    /// Saves a memory entry after checking the 14-day `Readd Guard` (`P2-T07`).
    ///
    /// When a global memory write matches a line forgotten or archived within
    /// the past 14 days (`similarity >= 0.8`) and the current user turn does
    /// not cover at least 50% of its tokens, the write is diverted to
    /// `memory/archive.md` instead of reviving into active `MEMORY.md`.
    pub fn save_memory_guarded(
        &self,
        bot_id: &BotId,
        slug: &str,
        request: MemorySaveRequest,
        current_user_turn: Option<&str>,
    ) -> VibexResult<(BotMemoryJournalEntry, bool)> {
        if request.scope == BotMemoryScope::Global {
            let paths = self.home_fs.paths_for_slug(slug);
            let journal = read_journal_entries(&paths.journal_path)?;
            let now_ms = unix_timestamp_ms();
            if let crate::readd_guard::ReaddGuardDecision::DivertToArchive {
                matched_line, ..
            } = crate::readd_guard::evaluate_readd_guard(
                &request.content,
                current_user_turn,
                &journal,
                now_ms,
            ) {
                let lock = self.bot_lock(bot_id);
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let redacted = redact_secrets(request.content.trim());
                let line = format!(
                    "- {}",
                    redacted.sanitized.trim().trim_start_matches("- ").trim()
                );
                append_to_archive(
                    &paths.memory_archive_path,
                    "readd_guard_diverted",
                    std::slice::from_ref(&line),
                )?;
                let previous_content = read_optional_file(&paths.memory_md_path)?;
                let entry = BotMemoryJournalEntry {
                    id: format!("mem_{}", uuid::Uuid::new_v4().simple()),
                    bot_id: bot_id.clone(),
                    timestamp_ms: now_ms,
                    action: "readd_guard_divert".to_string(),
                    scope: BotMemoryScope::Global,
                    target_file: "memory/MEMORY.md".to_string(),
                    summary: format!(
                        "Diverted previously archived fact to archive.md (matched: {})",
                        truncate_summary(&matched_line, 60)
                    ),
                    previous_content: previous_content.clone(),
                    new_content: previous_content,
                    archived_lines: vec![line],
                    undone: false,
                };
                append_journal_entry(&paths.journal_path, &entry)?;
                return Ok((entry, true));
            }
        }
        let entry = self.save_memory(bot_id, slug, request)?;
        Ok((entry, false))
    }

    /// Validates and applies a tool-free overnight memory `Tidy-up` proposal,
    /// recording a whole-run journal entry so `undo_memory_entry` reverts the
    /// entire pass cleanly (`P2-T07`).
    pub fn apply_tidy_up(
        &self,
        bot_id: &BotId,
        slug: &str,
        proposal: &vibex_core::BotTidyUpProposal,
    ) -> VibexResult<vibex_core::BotTidyUpOutcome> {
        let lock = self.bot_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let paths = self.home_fs.paths_for_slug(slug);
        let previous_content = read_optional_file(&paths.memory_md_path)?;
        let plan = crate::tidy_up::validate_tidy_up_proposal(&previous_content, proposal)?;
        let (outcome, entry) =
            crate::tidy_up::apply_validated_tidy_up(bot_id, &paths, previous_content, plan)?;
        append_journal_entry(&paths.journal_path, &entry)?;
        Ok(outcome)
    }

    /// Captures a baseline snapshot of `MEMORY.md` before a Bot turn executes.
    pub fn capture_turn_baseline(
        &self,
        bot_id: &BotId,
        slug: &str,
    ) -> VibexResult<MemoryTurnBaseline> {
        let paths = self.home_fs.paths_for_slug(slug);
        let global_content = read_optional_file(&paths.memory_md_path)?;
        let global_lines = global_content.lines().count();
        Ok(MemoryTurnBaseline {
            bot_id: bot_id.clone(),
            captured_at_ms: unix_timestamp_ms(),
            global_content,
            global_lines,
        })
    }

    /// Guards against accidental mass deletion of `MEMORY.md` during a turn when
    /// no explicit `vibex_bot_memory_forget` call occurred.
    pub fn reconcile_turn_baseline(
        &self,
        slug: &str,
        baseline: &MemoryTurnBaseline,
        explicit_forget_called: bool,
    ) -> VibexResult<bool> {
        if explicit_forget_called || baseline.global_lines < 6 {
            return Ok(false);
        }
        let lock = self.bot_lock(&baseline.bot_id);
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let paths = self.home_fs.paths_for_slug(slug);
        let current = read_optional_file(&paths.memory_md_path)?;
        let current_lines = current.lines().count();
        if current_lines * 2 < baseline.global_lines {
            atomic_write(&paths.memory_md_path, baseline.global_content.as_bytes())?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Returns memory mutations recorded after `since_ms` for cross-session delta injection.
    pub fn recent_deltas_since(
        &self,
        slug: &str,
        since_ms: i64,
        limit: usize,
    ) -> VibexResult<Vec<MemoryDelta>> {
        let paths = self.home_fs.paths_for_slug(slug);
        let entries = read_journal_entries(&paths.journal_path)?;
        Ok(entries
            .into_iter()
            .filter(|e| !e.undone && e.timestamp_ms > since_ms)
            .rev()
            .take(limit)
            .map(|e| MemoryDelta {
                timestamp_ms: e.timestamp_ms,
                action: e.action,
                summary: e.summary,
            })
            .collect())
    }

    /// Loads the full `BotMemorySnapshot` for UI Memory & Persona panels.
    pub fn load_memory_snapshot(
        &self,
        bot: &BotRecord,
        thread_session_id: Option<&VibexSessionId>,
    ) -> VibexResult<BotMemorySnapshot> {
        let paths = self.home_fs.paths_for_slug(&bot.slug);
        let soul_drift = self.home_fs.detect_soul_drift(&paths, &bot.soul_sha256)?;
        let global_markdown = read_optional_file(&paths.memory_md_path)?;
        let global_lines = global_markdown.lines().count();
        let global_bytes = global_markdown.len();

        let (thread_markdown, thread_lines, thread_bytes) = if let Some(sid) = thread_session_id {
            let content = read_optional_file(&paths.thread_memory_path(sid.as_str()))?;
            if content.is_empty() {
                (None, 0, 0)
            } else {
                let lines = content.lines().count();
                let bytes = content.len();
                (Some(content), lines, bytes)
            }
        } else {
            (None, 0, 0)
        };

        let topic_files = list_topic_files(&paths)?;
        let mut recent_journal = read_journal_entries(&paths.journal_path)?;
        recent_journal.reverse();
        recent_journal.truncate(30);

        Ok(BotMemorySnapshot {
            bot_id: bot.id.clone(),
            home_dir: paths.home_dir.to_string_lossy().to_string(),
            soul: bot.soul.clone(),
            soul_drift,
            global_markdown,
            global_lines,
            global_bytes,
            global_max_lines: BOT_MEMORY_MAX_LINES,
            global_max_bytes: BOT_MEMORY_MAX_BYTES,
            thread_session_id: thread_session_id.cloned(),
            thread_markdown,
            thread_lines,
            thread_bytes,
            topic_files,
            recent_journal,
        })
    }
}

fn resolve_memory_target(
    paths: &BotHomePaths,
    scope: BotMemoryScope,
    session_id: Option<&VibexSessionId>,
    topic: Option<&str>,
) -> VibexResult<(PathBuf, String, usize, usize)> {
    match scope {
        BotMemoryScope::Global => Ok((
            paths.memory_md_path.clone(),
            "memory/MEMORY.md".to_string(),
            BOT_MEMORY_MAX_LINES,
            BOT_MEMORY_MAX_BYTES,
        )),
        BotMemoryScope::Thread => {
            let sid = session_id.ok_or_else(|| {
                VibexError::validation(
                    "bot_thread_memory_missing_session",
                    "thread-scoped memory requires a session_id",
                )
            })?;
            let path = paths.thread_memory_path(sid.as_str());
            let label = format!(
                "memory/threads/{}",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("thread.md")
            );
            Ok((
                path,
                label,
                BOT_THREAD_MEMORY_MAX_LINES,
                BOT_THREAD_MEMORY_MAX_BYTES,
            ))
        }
        BotMemoryScope::Topic => {
            let topic = topic
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| {
                    VibexError::validation(
                        "bot_topic_memory_missing_topic",
                        "topic-scoped memory requires a non-empty topic name",
                    )
                })?;
            if is_reserved_memory_topic(topic) {
                return Err(VibexError::validation(
                    "bot_topic_memory_reserved_name",
                    format!("topic name '{topic}' is reserved and cannot be used for topic memory"),
                ));
            }
            let path = paths.topic_memory_path(topic);
            let label = format!(
                "memory/topics/{}",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("topic.md")
            );
            Ok((
                path,
                label,
                BOT_MEMORY_MAX_LINES * 2,
                BOT_MEMORY_MAX_BYTES * 2,
            ))
        }
    }
}

fn resolve_safe_memory_undo_path(paths: &BotHomePaths, rel_target: &str) -> VibexResult<PathBuf> {
    let trimmed = rel_target.trim();
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(VibexError::validation(
            "bot_memory_undo_invalid_path",
            "memory journal entry references an invalid target path",
        ));
    }
    let rel = Path::new(trimmed);
    let mut normal_segments: Vec<&std::ffi::OsStr> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => normal_segments.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(VibexError::validation(
                    "bot_memory_undo_path_traversal",
                    format!("unsafe memory undo path `{trimmed}` rejected"),
                ));
            }
        }
    }
    if normal_segments.len() < 2 || normal_segments[0] != "memory" {
        return Err(VibexError::validation(
            "bot_memory_undo_outside_memory_dir",
            format!("memory undo target `{trimmed}` must stay inside memory/"),
        ));
    }
    let mut resolved = paths.home_dir.clone();
    for seg in &normal_segments {
        resolved.push(seg);
    }
    if paths.memory_dir.exists()
        && let Ok(canon_mem) = fs::canonicalize(&paths.memory_dir)
    {
        // Verify any existing ancestor does not symlink outside `memory_dir`.
        let mut cursor = resolved.parent();
        while let Some(dir) = cursor {
            if dir.exists() {
                let canon_dir = fs::canonicalize(dir).map_err(|err| {
                    VibexError::storage(
                        "bot_memory_undo_canonicalize_failed",
                        format!("failed to verify undo directory: {err}"),
                    )
                })?;
                if !canon_dir.starts_with(&canon_mem) {
                    return Err(VibexError::validation(
                        "bot_memory_undo_symlink_escape",
                        format!("memory undo target `{trimmed}` escapes Bot memory directory"),
                    ));
                }
                break;
            }
            cursor = dir.parent();
        }
    }
    Ok(resolved)
}

fn read_optional_file(path: &Path) -> VibexResult<String> {
    read_bounded_file(path, "bot_memory_read_failed", true)
}

fn append_bullet_to_markdown(existing: &str, section: Option<&str>, bullet: &str) -> String {
    let base = if existing.trim().is_empty() {
        "# Memory\n".to_string()
    } else {
        existing.to_string()
    };

    // Deduplicate identical bullet lines
    if base.lines().any(|line| line.trim() == bullet.trim()) {
        return base;
    }

    if let Some(sec) = section.map(str::trim).filter(|s| !s.is_empty()) {
        let heading = format!("## {sec}");
        let lines: Vec<&str> = base.lines().collect();
        if let Some(idx) = lines
            .iter()
            .position(|l| l.trim().eq_ignore_ascii_case(&heading))
        {
            let mut insert_at = idx + 1;
            while insert_at < lines.len() && !lines[insert_at].trim_start().starts_with("## ") {
                insert_at += 1;
            }
            let mut out: Vec<String> = lines[..insert_at].iter().map(|s| s.to_string()).collect();
            out.push(bullet.to_string());
            out.extend(lines[insert_at..].iter().map(|s| s.to_string()));
            let mut joined = out.join("\n");
            if !joined.ends_with('\n') {
                joined.push('\n');
            }
            return joined;
        }
        let mut out = base;
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&heading);
        out.push('\n');
        out.push_str(bullet);
        out.push('\n');
        return out;
    }

    let mut out = base;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(bullet);
    out.push('\n');
    out
}

fn enforce_budget(content: &str, max_lines: usize, max_bytes: usize) -> (String, Vec<String>) {
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let mut archived = Vec::new();

    while lines.len() > max_lines || joined_len(&lines) > max_bytes {
        // Evict the oldest non-heading bullet line first so document structure stays intact
        if let Some(idx) = lines
            .iter()
            .position(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        {
            archived.push(lines.remove(idx));
        } else if lines.len() > 1 {
            archived.push(lines.remove(0));
        } else {
            break;
        }
    }

    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    (out, archived)
}

fn joined_len(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

fn append_to_archive(archive_path: &Path, source_label: &str, lines: &[String]) -> VibexResult<()> {
    let mut file = open_private_append_file(archive_path, "bot_memory_archive_failed")?;
    writeln!(
        file,
        "\n<!-- archived from {source_label} at {} -->",
        unix_timestamp_ms()
    )
    .map_err(|err| {
        VibexError::storage("bot_memory_archive_failed", format!("write error: {err}"))
    })?;
    for line in lines {
        writeln!(file, "{line}").map_err(|err| {
            VibexError::storage("bot_memory_archive_failed", format!("write error: {err}"))
        })?;
    }
    Ok(())
}

fn append_journal_entry(path: &Path, entry: &BotMemoryJournalEntry) -> VibexResult<()> {
    let line = serde_json::to_string(entry).map_err(|err| {
        VibexError::storage(
            "bot_journal_serialize_failed",
            format!("failed to serialize memory journal entry: {err}"),
        )
    })?;
    let mut file = open_private_append_file(path, "bot_journal_write_failed")?;
    writeln!(file, "{line}").map_err(|err| {
        VibexError::storage(
            "bot_journal_write_failed",
            format!("failed to write journal line: {err}"),
        )
    })
}

fn read_journal_entries(path: &Path) -> VibexResult<Vec<BotMemoryJournalEntry>> {
    let raw = read_bounded_file(path, "bot_journal_read_failed", true)?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<BotMemoryJournalEntry>(trimmed) {
            out.push(entry);
        }
    }
    Ok(out)
}

fn write_journal_entries(path: &Path, entries: &[BotMemoryJournalEntry]) -> VibexResult<()> {
    let mut buf = String::new();
    for entry in entries {
        let line = serde_json::to_string(entry).map_err(|err| {
            VibexError::storage(
                "bot_journal_serialize_failed",
                format!("failed to serialize journal: {err}"),
            )
        })?;
        buf.push_str(&line);
        buf.push('\n');
    }
    atomic_write(path, buf.as_bytes())
}

fn list_topic_files(paths: &BotHomePaths) -> VibexResult<Vec<BotMemoryTopicSummary>> {
    let mut topics = Vec::new();
    let mut seen_slugs = HashSet::new();
    for dir in [&paths.memory_topics_dir, &paths.memory_dir] {
        if !dir.exists() {
            continue;
        }
        let entries = fs::read_dir(dir).map_err(|err| {
            VibexError::storage(
                "bot_memory_topics_failed",
                format!("failed to list memory topics: {err}"),
            )
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".md")
                || name.eq_ignore_ascii_case("MEMORY.md")
                || name.eq_ignore_ascii_case("archive.md")
            {
                continue;
            }
            let slug = name.trim_end_matches(".md").to_string();
            if is_reserved_memory_topic(&slug) || !seen_slugs.insert(slug.to_ascii_lowercase()) {
                continue;
            }
            let Ok(content) = read_bounded_file(&path, "bot_memory_topics_failed", true) else {
                continue;
            };
            let title = content
                .lines()
                .find(|l| l.trim_start().starts_with("# "))
                .map(|l| l.trim_start_matches("# ").trim().to_string())
                .unwrap_or_else(|| slug.clone());
            topics.push(BotMemoryTopicSummary {
                slug,
                title,
                lines: content.lines().count(),
                bytes: content.len(),
            });
        }
    }
    topics.sort_by(|a, b| a.slug.cmp(&b.slug));
    Ok(topics)
}

fn validate_iso_date(date: &str) -> VibexResult<()> {
    let bytes = date.as_bytes();
    let valid = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit());
    if !valid {
        return Err(VibexError::validation(
            "bot_memory_invalid_until_date",
            "until date must use YYYY-MM-DD format",
        ));
    }
    Ok(())
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_redacts_enforces_budget_and_undoes() {
        let root = std::env::temp_dir().join(format!("vibex-bot-mem-{}", uuid::Uuid::new_v4()));
        let home_fs = BotHomeFs::new(root.clone());
        home_fs
            .ensure_bot_layout("partner", "Partner", "# Partner\n")
            .unwrap();
        let svc = BotMemoryService::new(home_fs.clone());
        let bot_id = BotId::new();

        let entry = svc
            .save_memory(
                &bot_id,
                "partner",
                MemorySaveRequest {
                    scope: BotMemoryScope::Global,
                    session_id: None,
                    topic: None,
                    section: Some("Preferences".to_string()),
                    content: "Prefer cargo nextest, never store sk-proj-abcdefghijklmnopqrstuvwx"
                        .to_string(),
                    until: Some("2027-01-01".to_string()),
                },
            )
            .expect("save memory");

        assert!(entry.new_content.contains("## Preferences"));
        assert!(entry.new_content.contains("· until 2027-01-01"));
        assert!(!entry.new_content.contains("sk-proj-"));
        assert!(entry.new_content.contains("[REDACTED "));

        // Undo restores the original content
        let undone = svc
            .undo_memory_entry(&bot_id, "partner", &entry.id)
            .expect("undo");
        assert!(undone.undone);
        let paths = home_fs.paths_for_slug("partner");
        let after_undo = fs::read_to_string(&paths.memory_md_path).unwrap();
        assert_eq!(after_undo, "# Memory\n");

        // Anti-accidental deletion guard
        for idx in 0..10 {
            svc.save_memory(
                &bot_id,
                "partner",
                MemorySaveRequest {
                    scope: BotMemoryScope::Global,
                    session_id: None,
                    topic: None,
                    section: None,
                    content: format!("Fact #{idx}"),
                    until: None,
                },
            )
            .unwrap();
        }
        let baseline = svc.capture_turn_baseline(&bot_id, "partner").unwrap();
        fs::write(&paths.memory_md_path, "# Memory\n").unwrap();
        let restored = svc
            .reconcile_turn_baseline("partner", &baseline, false)
            .unwrap();
        assert!(restored);
        assert!(
            fs::read_to_string(&paths.memory_md_path)
                .unwrap()
                .contains("Fact #9")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_reserved_topic_names_and_isolates_topics_under_memory_topics() {
        let root = std::env::temp_dir().join(format!("vibex-bot-topic-{}", uuid::Uuid::new_v4()));
        let home_fs = BotHomeFs::new(root.clone());
        let paths = home_fs
            .ensure_bot_layout("partner", "Partner", "# Partner\n")
            .unwrap();
        let svc = BotMemoryService::new(home_fs.clone());
        let bot_id = BotId::new();

        for (reserved, expected_code) in [
            ("MEMORY", "bot_topic_memory_reserved_name"),
            ("memory", "bot_topic_memory_reserved_name"),
            ("archive", "bot_topic_memory_reserved_name"),
            ("ARCHIVE", "bot_topic_memory_reserved_name"),
            ("..", "bot_topic_memory_reserved_name"),
            ("", "bot_topic_memory_missing_topic"),
        ] {
            let err = svc
                .save_memory(
                    &bot_id,
                    "partner",
                    MemorySaveRequest {
                        scope: BotMemoryScope::Topic,
                        session_id: None,
                        topic: Some(reserved.to_string()),
                        section: None,
                        content: "attempted overwrite".to_string(),
                        until: None,
                    },
                )
                .expect_err(&format!("expected reserved topic `{reserved}` to fail"));
            assert_eq!(err.code, expected_code);
        }

        let entry = svc
            .save_memory(
                &bot_id,
                "partner",
                MemorySaveRequest {
                    scope: BotMemoryScope::Topic,
                    session_id: None,
                    topic: Some("deploy-notes".to_string()),
                    section: None,
                    content: "Use canary rollout first".to_string(),
                    until: None,
                },
            )
            .expect("save topic memory");
        assert_eq!(entry.target_file, "memory/topics/deploy-notes.md");
        assert!(paths.topic_memory_path("deploy-notes").exists());
        assert_eq!(
            fs::read_to_string(&paths.memory_md_path).unwrap(),
            "# Memory\n"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn undo_memory_entry_rejects_path_traversal_and_outside_memory_dir() {
        let root = std::env::temp_dir().join(format!("vibex-bot-undo-{}", uuid::Uuid::new_v4()));
        let home_fs = BotHomeFs::new(root.clone());
        let paths = home_fs
            .ensure_bot_layout("partner", "Partner", "# Original Soul\n")
            .unwrap();
        let svc = BotMemoryService::new(home_fs);
        let bot_id = BotId::new();

        for (id, bad_path, expected_code) in [
            ("evil-1", "../SOUL.md", "bot_memory_undo_path_traversal"),
            (
                "evil-2",
                "memory/../SOUL.md",
                "bot_memory_undo_path_traversal",
            ),
            ("evil-3", "/etc/passwd", "bot_memory_undo_path_traversal"),
            ("evil-4", "SOUL.md", "bot_memory_undo_outside_memory_dir"),
        ] {
            let forged = BotMemoryJournalEntry {
                id: id.to_string(),
                bot_id: bot_id.clone(),
                timestamp_ms: 1,
                action: "save".to_string(),
                scope: BotMemoryScope::Global,
                target_file: bad_path.to_string(),
                summary: "forged".to_string(),
                previous_content: "# PWNED\n".to_string(),
                new_content: "# PWNED\n".to_string(),
                archived_lines: Vec::new(),
                undone: false,
            };
            let line = serde_json::to_string(&forged).unwrap();
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&paths.journal_path)
                .unwrap();
            use std::io::Write;
            writeln!(file, "{line}").unwrap();

            let err = svc
                .undo_memory_entry(&bot_id, "partner", id)
                .expect_err(&format!("expected undo for `{bad_path}` to be rejected"));
            assert_eq!(err.code, expected_code);
        }
        assert_eq!(
            fs::read_to_string(&paths.soul_path).unwrap(),
            "# Original Soul\n"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn memory_mutations_preserve_0600_and_reject_symlinks_and_oversized_reads() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let root = std::env::temp_dir().join(format!("vibex-bot-sec-{}", uuid::Uuid::new_v4()));
        let home_fs = BotHomeFs::new(root.clone());
        let paths = home_fs
            .ensure_bot_layout("sec-bot", "Sec Bot", "# Soul\n")
            .unwrap();
        let svc = BotMemoryService::new(home_fs);
        let bot_id = BotId::new();

        // Pre-existing loosened 0644 files must be tightened back to 0600.
        fs::set_permissions(&paths.memory_md_path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&paths.memory_archive_path, "# Archive\n").unwrap();
        fs::set_permissions(
            &paths.memory_archive_path,
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        fs::write(&paths.journal_path, "").unwrap();
        fs::set_permissions(&paths.journal_path, fs::Permissions::from_mode(0o644)).unwrap();

        let saved = svc
            .save_memory(
                &bot_id,
                "sec-bot",
                MemorySaveRequest {
                    scope: BotMemoryScope::Global,
                    session_id: None,
                    topic: None,
                    section: None,
                    content: "Keep secrets private".to_string(),
                    until: None,
                },
            )
            .expect("save memory");
        assert_eq!(
            fs::metadata(&paths.memory_md_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&paths.journal_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        append_to_archive(
            &paths.memory_archive_path,
            "memory/MEMORY.md",
            &["- archived fact".to_string()],
        )
        .expect("append archive");
        assert_eq!(
            fs::metadata(&paths.memory_archive_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let forgotten = svc
            .forget_memory(
                &bot_id,
                "sec-bot",
                BotMemoryScope::Global,
                None,
                None,
                "Keep secrets",
            )
            .expect("forget memory")
            .expect("matching entry removed");
        assert_eq!(
            fs::metadata(&paths.memory_md_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        svc.undo_memory_entry(&bot_id, "sec-bot", &forgotten.id)
            .expect("undo forget");
        assert_eq!(
            fs::metadata(&paths.memory_md_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&paths.journal_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        // Symlinked archive, journal, and topic files are rejected / skipped.
        let outside = root.join("outside.md");
        fs::write(&outside, "# Outside\n").unwrap();
        let sym_archive = root.join("sym-archive.md");
        symlink(&outside, &sym_archive).unwrap();
        let archive_err = append_to_archive(&sym_archive, "src", &["- x".to_string()])
            .expect_err("symlink archive must be rejected");
        assert_eq!(archive_err.code, "bot_memory_archive_failed");

        let sym_journal = root.join("sym-journal.jsonl");
        symlink(&outside, &sym_journal).unwrap();
        let journal_err = append_journal_entry(&sym_journal, &saved)
            .expect_err("symlink journal append must be rejected");
        assert_eq!(journal_err.code, "bot_journal_write_failed");
        let read_sym_err =
            read_optional_file(&sym_journal).expect_err("symlink read must be rejected");
        assert_eq!(read_sym_err.code, "bot_memory_read_failed");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "# Outside\n");

        let sym_topic = paths.memory_topics_dir.join("escape.md");
        symlink(&outside, &sym_topic).unwrap();
        let topics = list_topic_files(&paths).expect("list topics");
        assert!(
            topics.iter().all(|t| t.slug != "escape"),
            "symlinked topic file must not be read or listed"
        );

        // Oversized file read is rejected without reading past the limit.
        let oversized_path = root.join("oversized.md");
        let oversized_file = fs::File::create(&oversized_path).unwrap();
        oversized_file
            .set_len(MAX_BOT_MEMORY_READ_BYTES + 16)
            .unwrap();
        let oversized_err =
            read_optional_file(&oversized_path).expect_err("oversized read must fail");
        assert_eq!(oversized_err.code, "bot_memory_read_failed");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bot_memory_service_recovers_from_poisoned_mutexes() {
        let root = std::env::temp_dir().join(format!("vibex-bot-poison-{}", uuid::Uuid::new_v4()));
        let home_fs = BotHomeFs::new(root.clone());
        home_fs
            .ensure_bot_layout("poison-bot", "Poison Bot", "# Soul\n")
            .unwrap();
        let svc = BotMemoryService::new(home_fs);
        let bot_id = BotId::new();

        // Poison the per-bot mutex first.
        let per_bot_lock = svc.bot_lock(&bot_id);
        let per_bot_clone = Arc::clone(&per_bot_lock);
        let _ = std::thread::spawn(move || {
            let _guard = per_bot_clone.lock().unwrap();
            panic!("poison per-bot lock");
        })
        .join();
        assert!(per_bot_lock.is_poisoned());

        // Poison the top-level locks map mutex as well.
        let map_clone = Arc::clone(&svc.locks);
        let _ = std::thread::spawn(move || {
            let _guard = map_clone.lock().unwrap();
            panic!("poison locks map");
        })
        .join();
        assert!(svc.locks.is_poisoned());

        let saved = svc
            .save_memory(
                &bot_id,
                "poison-bot",
                MemorySaveRequest {
                    scope: BotMemoryScope::Global,
                    session_id: None,
                    topic: None,
                    section: None,
                    content: "Recovered from poisoned mutexes".to_string(),
                    until: None,
                },
            )
            .expect("save_memory must recover from poisoned locks");
        assert!(
            saved
                .new_content
                .contains("Recovered from poisoned mutexes")
        );

        let forgotten = svc
            .forget_memory(
                &bot_id,
                "poison-bot",
                BotMemoryScope::Global,
                None,
                None,
                "Recovered",
            )
            .expect("forget_memory must recover")
            .expect("line removed");
        svc.undo_memory_entry(&bot_id, "poison-bot", &forgotten.id)
            .expect("undo_memory_entry must recover");
        svc.remove_bot_lock(&bot_id);

        let _ = fs::remove_dir_all(&root);
    }
}
