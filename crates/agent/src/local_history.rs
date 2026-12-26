//! Source-specific import of local Agent session history.
//!
//! The picker performs a lightweight metadata pass for every known local
//! layout.  It never walks arbitrary files below an Agent home, and it keeps a
//! short-lived locator for each listed session so normal import selection opens
//! the exact transcript or database row that was already discovered.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Map, Value};
use vibex_core::{
    AgentMessagePayload, AgentSession, AgentSessionSafety, AgentSessionState,
    LocalHistoryImportRecord, LocalHistoryImportStatus, LocalHistoryKey,
    LocalHistoryMaterializedSession, LocalHistoryScanDiagnostic, LocalHistoryScanFolder,
    LocalHistoryScanResult, LocalHistoryScanSession, LocalHistorySelection,
    LocalHistorySessionSummary, LocalHistorySource, LocalHistoryTimelineEntry, MessageAttachment,
    ReasoningPayload, SystemNoticeLevel, SystemNoticePayload, TimelinePayload, TimelineSource,
    ToolCallPayload, ToolCallStatus, UserMessagePayload, VibexError, VibexResult,
};

const MAX_SESSIONS_PER_SOURCE: usize = 10_000;
const MAX_DIAGNOSTICS: usize = 64;
const MAX_TITLE_CHARS: usize = 240;
const MAX_TEXT_CHARS: usize = 100_000;
const MAX_TOOL_SUMMARY_CHARS: usize = 4_000;
const MAX_SUMMARY_CACHE_ENTRIES: usize = 16_384;
const MAX_LOCATOR_CACHE_ENTRIES: usize = 32_768;
const MAX_JSONL_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_JSON_DOCUMENT_BYTES: usize = 32 * 1024 * 1024;
const MAX_GEMINI_PROJECT_ROOT_BYTES: usize = 16 * 1024;
const MAX_KIMI_LOG_SCAN_BYTES: usize = 4 * 1024 * 1024;
const MAX_KIMI_LOG_LINE_BYTES: usize = 64 * 1024;
const MAX_DEEPSEEK_EVENTS_BYTES: usize = 64 * 1024 * 1024;
const MAX_DEEPSEEK_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
const DEEPSEEK_ZSTD_WINDOW_LOG_MAX: u32 = 25;

#[derive(Debug, Clone)]
pub struct LocalHistorySourceRoot {
    pub source: LocalHistorySource,
    /// Agent-owned state home. Each scanner chooses its own documented child
    /// directories from this root rather than treating it as a generic tree.
    pub root: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    modified: Option<SystemTime>,
    size: u64,
}

#[derive(Debug, Clone)]
struct CachedSummary {
    fingerprint: Fingerprint,
    summary: LocalHistorySessionSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SummaryCacheKey {
    source: LocalHistorySource,
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LocatorKey {
    source: LocalHistorySource,
    root: PathBuf,
    external_id: String,
}

#[derive(Debug, Clone)]
enum LocalHistoryLocator {
    Transcript(PathBuf),
    Cline {
        data_root: PathBuf,
        task_id: String,
    },
    OpenCode {
        database: PathBuf,
        session_id: String,
    },
    Zcode {
        database: PathBuf,
        session_id: String,
    },
    Hermes {
        database: PathBuf,
        session_id: String,
    },
    DeepSeek {
        session_dir: PathBuf,
        attachments_root: PathBuf,
    },
    Cursor {
        database: PathBuf,
        session_id: String,
    },
    Antigravity {
        database: PathBuf,
        metadata: Option<PathBuf>,
    },
    QwenProjectTranscript(PathBuf),
    GooseSqlite {
        database: PathBuf,
        session_id: String,
    },
    Cagent {
        database: PathBuf,
        session_id: String,
    },
}

#[derive(Debug, Clone)]
struct FoundSession {
    summary: LocalHistorySessionSummary,
    locator: LocalHistoryLocator,
}

#[derive(Debug, Default)]
struct ScanBatch {
    found: Vec<FoundSession>,
    diagnostics: Vec<LocalHistoryScanDiagnostic>,
}

struct LruNode<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Fixed-capacity LRU cache with O(1) lookup, refresh, and incremental tail eviction.
struct BoundedLruCache<K, V> {
    max_entries: usize,
    nodes: Vec<LruNode<K, V>>,
    index: HashMap<K, usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Eq + std::hash::Hash + Clone, V> BoundedLruCache<K, V> {
    fn new(max_entries: usize) -> Self {
        Self {
            max_entries,
            nodes: Vec::new(),
            index: HashMap::new(),
            head: None,
            tail: None,
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.index.len()
    }

    #[cfg(test)]
    fn contains_key(&self, key: &K) -> bool {
        self.index.contains_key(key)
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        let prev = self.nodes[idx].prev;
        let next = self.nodes[idx].next;
        if let Some(prev_idx) = prev {
            self.nodes[prev_idx].next = next;
        }
        if let Some(next_idx) = next {
            self.nodes[next_idx].prev = prev;
        } else {
            self.tail = prev;
        }
        self.nodes[idx].prev = None;
        self.nodes[idx].next = self.head;
        if let Some(old_head) = self.head {
            self.nodes[old_head].prev = Some(idx);
        } else {
            self.tail = Some(idx);
        }
        self.head = Some(idx);
    }

    fn get(&mut self, key: &K) -> Option<&V> {
        let &idx = self.index.get(key)?;
        self.move_to_front(idx);
        Some(&self.nodes[idx].value)
    }

    fn insert(&mut self, key: K, value: V) {
        if self.max_entries == 0 {
            return;
        }
        if let Some(&idx) = self.index.get(&key) {
            self.nodes[idx].value = value;
            self.move_to_front(idx);
            return;
        }
        if self.nodes.len() < self.max_entries {
            let idx = self.nodes.len();
            let old_head = self.head;
            self.nodes.push(LruNode {
                key: key.clone(),
                value,
                prev: None,
                next: old_head,
            });
            if let Some(head_idx) = old_head {
                self.nodes[head_idx].prev = Some(idx);
            } else {
                self.tail = Some(idx);
            }
            self.head = Some(idx);
            self.index.insert(key, idx);
        } else if let Some(evict_idx) = self.tail {
            let old_key = std::mem::replace(&mut self.nodes[evict_idx].key, key.clone());
            self.nodes[evict_idx].value = value;
            self.index.remove(&old_key);
            self.index.insert(key, evict_idx);
            self.move_to_front(evict_idx);
        }
    }
}

fn summary_cache() -> &'static Mutex<BoundedLruCache<SummaryCacheKey, CachedSummary>> {
    static CACHE: OnceLock<Mutex<BoundedLruCache<SummaryCacheKey, CachedSummary>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BoundedLruCache::new(MAX_SUMMARY_CACHE_ENTRIES)))
}

fn locator_cache() -> &'static Mutex<BoundedLruCache<LocatorKey, LocalHistoryLocator>> {
    static CACHE: OnceLock<Mutex<BoundedLruCache<LocatorKey, LocalHistoryLocator>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BoundedLruCache::new(MAX_LOCATOR_CACHE_ENTRIES)))
}

fn fingerprint(path: &Path) -> Option<Fingerprint> {
    let metadata = fs::metadata(path).ok()?;
    Some(Fingerprint {
        modified: metadata.modified().ok(),
        size: metadata.len(),
    })
}

fn cacheable(source: LocalHistorySource) -> bool {
    matches!(
        source,
        LocalHistorySource::Claude
            | LocalHistorySource::Codex
            | LocalHistorySource::CodeBuddy
            | LocalHistorySource::Pi
            | LocalHistorySource::QwenCode
            | LocalHistorySource::Omp
            | LocalHistorySource::Kimchi
            | LocalHistorySource::Goose
            | LocalHistorySource::FactoryDroid
            | LocalHistorySource::Qoder
            | LocalHistorySource::QoderCn
    )
}

fn cached_file_summary(
    source: LocalHistorySource,
    path: &Path,
    parse: impl FnOnce() -> Result<Option<LocalHistorySessionSummary>, String>,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    if !cacheable(source) {
        return parse();
    }
    let key = SummaryCacheKey {
        source,
        path: path.to_path_buf(),
    };
    let before = fingerprint(path);
    if let Some(before) = before
        && let Ok(mut cache) = summary_cache().lock()
        && let Some(cached) = cache
            .get(&key)
            .filter(|cached| cached.fingerprint == before)
    {
        return Ok(Some(cached.summary.clone()));
    }
    let parsed = parse()?;
    if let (Some(before), Some(summary)) = (before, parsed.as_ref())
        && fingerprint(path) == Some(before)
        && let Ok(mut cache) = summary_cache().lock()
    {
        cache.insert(
            key,
            CachedSummary {
                fingerprint: before,
                summary: summary.clone(),
            },
        );
    }
    Ok(parsed)
}

fn source_root(source: LocalHistorySource) -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let env_path = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let xdg_data = || std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty());
    let xdg_config = || std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty());

    Some(match source {
        LocalHistorySource::Claude => {
            env_path("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"))
        }
        LocalHistorySource::Codex => env_path("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
        LocalHistorySource::OpenCode => env_path("OPENCODE_DATA_DIR")
            .or_else(|| xdg_data().map(|path| PathBuf::from(path).join("opencode")))
            .unwrap_or_else(|| home.join(".local").join("share").join("opencode")),
        LocalHistorySource::Gemini => {
            resolve_gemini_base_dir_from(std::env::var_os("GEMINI_CLI_HOME"), Some(home.clone()))
        }
        LocalHistorySource::Cline => {
            env_path("CLINE_DIR").unwrap_or_else(|| home.join(".cline").join("data"))
        }
        LocalHistorySource::Hermes => {
            env_path("HERMES_HOME").unwrap_or_else(|| home.join(".hermes"))
        }
        LocalHistorySource::CodeBuddy => {
            env_path("CODEBUDDY_CONFIG_DIR").unwrap_or_else(|| home.join(".codebuddy"))
        }
        LocalHistorySource::Kimi => {
            env_path("KIMI_CODE_HOME").unwrap_or_else(|| home.join(".kimi-code"))
        }
        LocalHistorySource::Pi => env_path("PI_CODING_AGENT_SESSION_DIR")
            .or_else(|| env_path("PI_CODING_AGENT_DIR").map(|path| path.join("sessions")))
            .unwrap_or_else(|| home.join(".pi").join("agent").join("sessions")),
        LocalHistorySource::Grok => env_path("GROK_HOME").unwrap_or_else(|| home.join(".grok")),
        LocalHistorySource::Cursor => env_path("CURSOR_CONFIG_DIR")
            .or_else(|| xdg_config().map(|path| PathBuf::from(path).join("cursor")))
            .unwrap_or_else(|| home.join(".cursor")),
        LocalHistorySource::DeepSeek => resolve_deepseek_sessions_root_from(
            std::env::var_os("DEEPSEEK_ACP_SESSIONS_ROOT"),
            std::env::var_os("DSH_HOME"),
            Some(home.clone()),
        ),
        LocalHistorySource::Zcode => env_path("ZCODE_HOME").unwrap_or_else(|| home.join(".zcode")),
        LocalHistorySource::Antigravity => {
            resolve_antigravity_acp_dir_from(std::env::var_os("GEMINI_HOME"), Some(home))
        }
        LocalHistorySource::QwenCode => env_path("QWEN_HOME")
            .or_else(|| env_path("QWEN_RUNTIME_DIR"))
            .unwrap_or_else(|| home.join(".qwen")),
        LocalHistorySource::Omp => env_path("OMP_CONFIG_DIR")
            .map(|path| path.join("sessions"))
            .unwrap_or_else(|| home.join(".omp").join("agent").join("sessions")),
        LocalHistorySource::Kimchi => env_path("KIMCHI_CODING_AGENT_DIR")
            .map(|path| path.join("sessions"))
            .unwrap_or_else(|| home.join(".kimchi").join("sessions")),
        LocalHistorySource::Kilo => env_path("KILO_DATA_DIR")
            .or_else(|| xdg_data().map(|path| PathBuf::from(path).join("kilo")))
            .unwrap_or_else(|| home.join(".local").join("share").join("kilo")),
        LocalHistorySource::Goose => env_path("GOOSE_HOME")
            .map(|path| path.join("sessions"))
            .or_else(|| xdg_data().map(|path| PathBuf::from(path).join("goose").join("sessions")))
            .unwrap_or_else(|| {
                home.join(".local")
                    .join("share")
                    .join("goose")
                    .join("sessions")
            }),
        LocalHistorySource::Cagent => {
            env_path("DOCKER_AGENT_DATA_DIR").unwrap_or_else(|| home.join(".cagent"))
        }
        LocalHistorySource::FactoryDroid => {
            env_path("FACTORY_HOME").unwrap_or_else(|| home.join(".factory"))
        }
        LocalHistorySource::Qoder => {
            env_path("QODER_CONFIG_DIR").unwrap_or_else(|| home.join(".qoder"))
        }
        LocalHistorySource::QoderCn => {
            env_path("QODERCN_CONFIG_DIR").unwrap_or_else(|| home.join(".qoder-cn"))
        }
    })
}

/// Gemini CLI treats its override as a parent directory and appends `.gemini`.
fn resolve_gemini_base_dir_from(
    gemini_cli_home_env: Option<OsString>,
    home_dir: Option<PathBuf>,
) -> PathBuf {
    gemini_cli_home_env
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or(home_dir)
        .unwrap_or_default()
        .join(".gemini")
}

/// Expand only the `~` and `~/...` forms used by the local Agent stores.
/// `~user/...` is intentionally left untouched because it is not expanded by
/// the source clients either.
fn expand_home_prefix(value: &str, home_dir: Option<&Path>) -> PathBuf {
    if value == "~" {
        if let Some(home) = home_dir {
            return home.to_path_buf();
        }
    } else if let Some(rest) = value.strip_prefix("~/")
        && let Some(home) = home_dir
    {
        return home.join(rest);
    }
    PathBuf::from(value)
}

fn resolve_dsh_home_from(dsh_home_env: Option<OsString>, home_dir: Option<PathBuf>) -> PathBuf {
    if let Some(value) = dsh_home_env.filter(|value| !value.to_string_lossy().trim().is_empty()) {
        return expand_home_prefix(&value.to_string_lossy(), home_dir.as_deref());
    }
    home_dir.unwrap_or_default().join(".dsh")
}

fn resolve_deepseek_sessions_root_from(
    sessions_env: Option<OsString>,
    dsh_home_env: Option<OsString>,
    home_dir: Option<PathBuf>,
) -> PathBuf {
    sessions_env
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| resolve_dsh_home_from(dsh_home_env, home_dir).join("sessions"))
}

fn resolve_antigravity_acp_dir_from(
    gemini_home_env: Option<OsString>,
    home_dir: Option<PathBuf>,
) -> PathBuf {
    let gemini_home = gemini_home_env
        .filter(|value| !value.is_empty())
        .map(|value| expand_home_prefix(&value.to_string_lossy(), home_dir.as_deref()))
        .or_else(|| home_dir.map(|home| home.join(".gemini")))
        .unwrap_or_default();
    gemini_home.join("antigravity-acp")
}

/// Return every known local store root. Missing paths are retained because a
/// scan of an unavailable source is a cheap no-op and keeps the registry stable.
pub fn local_history_source_roots() -> Vec<LocalHistorySourceRoot> {
    LocalHistorySource::ALL
        .into_iter()
        .filter_map(|source| {
            source_root(source).map(|root| LocalHistorySourceRoot { source, root })
        })
        .collect()
}

pub fn scan_local_history() -> LocalHistoryScanResult {
    scan_local_history_from(&local_history_source_roots(), &[])
}

pub fn scan_local_history_from(
    roots: &[LocalHistorySourceRoot],
    imported: &[LocalHistoryImportRecord],
) -> LocalHistoryScanResult {
    let imported = imported
        .iter()
        .cloned()
        .map(|record| (record.key.clone(), record))
        .collect::<HashMap<_, _>>();
    let mut workers = Vec::with_capacity(roots.len());
    for root in roots.iter().cloned() {
        workers.push((root.source, std::thread::spawn(move || scan_source(root))));
    }

    let mut found = Vec::new();
    let mut diagnostics = Vec::new();
    for (source, worker) in workers {
        match worker.join() {
            Ok(mut batch) => {
                found.append(&mut batch.found);
                diagnostics.append(&mut batch.diagnostics);
            }
            Err(_) => diagnostics.push(diagnostic(
                source,
                "local_history_scan_worker_failed",
                "A local history scanner stopped unexpectedly",
            )),
        }
    }

    // Keep the first source-specific location for each stable external id.
    let mut seen = HashSet::new();
    found.retain(|item| seen.insert(item.summary.key.clone()));
    found.sort_by(|left, right| summary_sort(&left.summary, &right.summary));

    let mut folders: BTreeMap<String, LocalHistoryScanFolder> = BTreeMap::new();
    let mut unassigned_count = 0u32;
    for item in found {
        let key = item.summary.key.clone();
        let status = imported
            .get(&key)
            .map(|record| {
                if record.deleted {
                    LocalHistoryImportStatus::Deleted
                } else {
                    LocalHistoryImportStatus::Imported
                }
            })
            .unwrap_or(LocalHistoryImportStatus::New);
        let Some(workspace_root) = item
            .summary
            .workspace_root
            .as_deref()
            .map(normalize_workspace_root)
            .filter(|path| !path.is_empty())
        else {
            unassigned_count = unassigned_count.saturating_add(1);
            continue;
        };
        let folder =
            folders
                .entry(workspace_root.clone())
                .or_insert_with(|| LocalHistoryScanFolder {
                    workspace_root,
                    sources: Vec::new(),
                    sessions: Vec::new(),
                });
        if !folder.sources.contains(&key.source) {
            folder.sources.push(key.source);
            folder.sources.sort_by_key(|source| source.key());
        }
        folder.sessions.push(LocalHistoryScanSession {
            summary: item.summary,
            status,
        });
    }

    let mut folders = folders.into_values().collect::<Vec<_>>();
    for folder in &mut folders {
        folder
            .sessions
            .sort_by(|left, right| summary_sort(&left.summary, &right.summary));
    }
    let listed_count = folders
        .iter()
        .map(|folder| folder.sessions.len() as u32)
        .sum::<u32>();
    let importable_count = folders
        .iter()
        .flat_map(|folder| &folder.sessions)
        .filter(|session| session.status == LocalHistoryImportStatus::New)
        .count() as u32;
    diagnostics.truncate(MAX_DIAGNOSTICS);
    LocalHistoryScanResult {
        folders,
        total_sessions: listed_count.saturating_add(unassigned_count),
        importable_count,
        unassigned_count,
        diagnostics,
    }
}

fn scan_source(root: LocalHistorySourceRoot) -> ScanBatch {
    let batch = match root.source {
        LocalHistorySource::Claude => scan_claude(&root),
        LocalHistorySource::Codex => scan_codex(&root),
        LocalHistorySource::Gemini => scan_gemini(&root),
        LocalHistorySource::Cline => scan_cline(&root),
        LocalHistorySource::OpenCode => scan_opencode(&root),
        LocalHistorySource::Zcode => scan_zcode(&root),
        LocalHistorySource::Hermes => scan_hermes(&root),
        LocalHistorySource::CodeBuddy => scan_codebuddy(&root),
        LocalHistorySource::Kimi => scan_kimi(&root),
        LocalHistorySource::Pi => scan_pi(&root),
        LocalHistorySource::Grok => scan_grok(&root),
        LocalHistorySource::Cursor => scan_cursor(&root),
        LocalHistorySource::DeepSeek => scan_deepseek(&root),
        LocalHistorySource::Antigravity => scan_antigravity(&root),
        LocalHistorySource::QwenCode => scan_qwen(&root),
        LocalHistorySource::Omp => scan_pi_with_source(&root, LocalHistorySource::Omp),
        LocalHistorySource::Kimchi => scan_pi_with_source(&root, LocalHistorySource::Kimchi),
        LocalHistorySource::Kilo => {
            scan_opencode_with_source(&root, LocalHistorySource::Kilo, &["kilo.db", "opencode.db"])
        }
        LocalHistorySource::Goose => scan_goose(&root),
        LocalHistorySource::Cagent => scan_cagent(&root),
        LocalHistorySource::FactoryDroid => scan_factory_droid(&root),
        LocalHistorySource::Qoder => scan_claude_with_source(&root, LocalHistorySource::Qoder),
        LocalHistorySource::QoderCn => scan_claude_with_source(&root, LocalHistorySource::QoderCn),
    };
    if let Ok(mut cache) = locator_cache().lock() {
        for item in &batch.found {
            cache.insert(
                LocatorKey {
                    source: root.source,
                    root: root.root.clone(),
                    external_id: item.summary.key.external_id.clone(),
                },
                item.locator.clone(),
            );
        }
    }
    batch
}

fn summary_sort(
    left: &LocalHistorySessionSummary,
    right: &LocalHistorySessionSummary,
) -> std::cmp::Ordering {
    right
        .updated_at_ms
        .or(right.started_at_ms)
        .cmp(&left.updated_at_ms.or(left.started_at_ms))
        .then_with(|| left.key.source.key().cmp(right.key.source.key()))
        .then_with(|| left.key.external_id.cmp(&right.key.external_id))
}

fn diagnostic(source: LocalHistorySource, code: &str, message: &str) -> LocalHistoryScanDiagnostic {
    LocalHistoryScanDiagnostic {
        source,
        code: code.to_string(),
        message: bounded_text(message, 180),
    }
}

fn append_summary(
    batch: &mut ScanBatch,
    source: LocalHistorySource,
    parsed: Result<Option<LocalHistorySessionSummary>, String>,
    locator: LocalHistoryLocator,
) {
    match parsed {
        Ok(Some(summary)) => batch.found.push(FoundSession { summary, locator }),
        Ok(None) => {}
        Err(_) => batch.diagnostics.push(diagnostic(
            source,
            "local_history_file_unreadable",
            "A local history file could not be read",
        )),
    }
}

fn root_child(root: &Path, child: &str) -> PathBuf {
    if root.file_name().and_then(|name| name.to_str()) == Some(child) {
        root.to_path_buf()
    } else {
        root.join(child)
    }
}

fn direct_subdirs(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

fn direct_files(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

fn is_jsonl(path: &Path) -> bool {
    path.extension().and_then(|extension| extension.to_str()) == Some("jsonl")
}

fn for_each_jsonl(path: &Path, visit: impl FnMut(Value)) -> Result<(), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    for_each_jsonl_bounded(BufReader::new(file), MAX_JSONL_LINE_BYTES, visit)
}

fn for_each_jsonl_bounded<R: BufRead>(
    mut reader: R,
    max_line_bytes: usize,
    mut visit: impl FnMut(Value),
) -> Result<(), String> {
    const RETAINED_BUF_CAP: usize = 64 * 1024;
    let mut line_buf = Vec::new();
    let mut discarding = false;

    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        };
        if available.is_empty() {
            if !discarding && !line_buf.is_empty() {
                if line_buf.last() == Some(&b'\r') {
                    line_buf.pop();
                }
                if let Ok(value) = serde_json::from_slice::<Value>(&line_buf) {
                    visit(value);
                }
            }
            break;
        }

        let mut offset = 0;
        while offset < available.len() {
            let remaining = &available[offset..];
            let (chunk, found_newline) = match remaining.iter().position(|&byte| byte == b'\n') {
                Some(pos) => (&remaining[..pos], true),
                None => (remaining, false),
            };
            let advance = if found_newline {
                chunk.len() + 1
            } else {
                chunk.len()
            };

            if !discarding {
                let content = if found_newline && chunk.ends_with(b"\r") {
                    &chunk[..chunk.len() - 1]
                } else {
                    chunk
                };
                if line_buf.len().saturating_add(content.len()) > max_line_bytes {
                    discarding = true;
                    line_buf.clear();
                    if line_buf.capacity() > RETAINED_BUF_CAP {
                        line_buf.shrink_to(RETAINED_BUF_CAP);
                    }
                } else {
                    line_buf.extend_from_slice(content);
                }
            }

            if found_newline {
                if !discarding {
                    if line_buf.last() == Some(&b'\r') {
                        line_buf.pop();
                    }
                    if !line_buf.is_empty()
                        && let Ok(value) = serde_json::from_slice::<Value>(&line_buf)
                    {
                        visit(value);
                    }
                }
                line_buf.clear();
                discarding = false;
            }

            offset += advance;
        }

        let consumed = available.len();
        reader.consume(consumed);
    }

    Ok(())
}

fn json_file(path: &Path) -> Result<Value, String> {
    let bytes = read_regular_file_bytes_bounded(path, MAX_JSON_DOCUMENT_BYTES, false)?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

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

#[cfg(unix)]
const fn unix_o_nonblock_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0004
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        0x0800
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "arm",
                target_arch = "aarch64",
                target_arch = "riscv64",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        )
    )))]
    {
        0
    }
}

fn open_regular_file_nonblocking(
    path: &Path,
    follow_symlinks: bool,
) -> Result<(File, fs::Metadata), String> {
    let pre_meta = if follow_symlinks {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    }
    .map_err(|error| error.to_string())?;
    if (!follow_symlinks && pre_meta.file_type().is_symlink()) || !pre_meta.file_type().is_file() {
        return Err(format!(
            "refusing symlink or non-regular file: {}",
            path.display()
        ));
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut flags = unix_o_nonblock_flag();
        if !follow_symlinks {
            flags |= unix_o_nofollow_flag();
        }
        if flags != 0 {
            options.custom_flags(flags);
        }
    }
    let file = options.open(path).map_err(|error| error.to_string())?;
    let opened_meta = file.metadata().map_err(|error| error.to_string())?;
    if !opened_meta.file_type().is_file() {
        return Err(format!("path is not a regular file: {}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
            return Err(format!("file changed while opening: {}", path.display()));
        }
    }
    Ok((file, opened_meta))
}

fn read_regular_file_bytes_bounded(
    path: &Path,
    max_bytes: usize,
    follow_symlinks: bool,
) -> Result<Vec<u8>, String> {
    let (file, meta) = open_regular_file_nonblocking(path, follow_symlinks)?;
    if meta.len() > max_bytes as u64 {
        return Err(format!(
            "file exceeds maximum allowed size of {max_bytes} bytes"
        ));
    }
    let initial_cap = usize::try_from(meta.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "file exceeds maximum allowed size of {max_bytes} bytes"
        ));
    }
    Ok(bytes)
}

fn read_regular_file_to_string_bounded(
    path: &Path,
    max_bytes: usize,
    follow_symlinks: bool,
) -> Result<String, String> {
    let bytes = read_regular_file_bytes_bounded(path, max_bytes, follow_symlinks)?;
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn timestamp_value(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_i64() {
        return Some(if number.unsigned_abs() < 100_000_000_000 {
            number.saturating_mul(1000)
        } else {
            number
        });
    }
    if let Some(number) = value.as_f64() {
        let millis = if number.abs() < 100_000_000_000.0 {
            number * 1000.0
        } else {
            number
        };
        return (millis.is_finite() && millis >= i64::MIN as f64 && millis <= i64::MAX as f64)
            .then_some(millis as i64);
    }
    let text = value.as_str()?.trim();
    if let Ok(number) = text.parse::<i64>() {
        return timestamp_value(&Value::Number(number.into()));
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|timestamp| timestamp.timestamp_millis())
}

fn field_timestamp(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(timestamp_value)
}

fn set_first_string(slot: &mut Option<String>, candidate: Option<String>) {
    if slot.is_none() {
        *slot = candidate;
    }
}

fn set_last_string(slot: &mut Option<String>, candidate: Option<String>) {
    if candidate.is_some() {
        *slot = candidate;
    }
}

fn set_first_i64(slot: &mut Option<i64>, candidate: Option<i64>) {
    if slot.is_none() {
        *slot = candidate;
    }
}

fn set_last_i64(slot: &mut Option<i64>, candidate: Option<i64>) {
    if candidate.is_some() {
        *slot = candidate;
    }
}

fn title_from_text(text: &str) -> String {
    bounded_text(
        text.lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or(text),
        MAX_TITLE_CHARS,
    )
}

fn bounded_text(value: &str, max: usize) -> String {
    value.trim().chars().take(max).collect()
}

fn normalize_workspace_root(value: &str) -> String {
    let mut normalized = value.trim().replace('\\', "/");
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

struct SummaryCandidate<'a> {
    source: LocalHistorySource,
    external_id: String,
    title: Option<String>,
    workspace_root: Option<String>,
    source_path: &'a Path,
    started_at_ms: Option<i64>,
    updated_at_ms: Option<i64>,
    message_count: u32,
    model: Option<String>,
}

fn build_summary(candidate: SummaryCandidate<'_>) -> Option<LocalHistorySessionSummary> {
    let SummaryCandidate {
        source,
        external_id,
        title,
        workspace_root,
        source_path,
        started_at_ms,
        updated_at_ms,
        message_count,
        model,
    } = candidate;
    if external_id.trim().is_empty() || message_count == 0 {
        return None;
    }
    Some(LocalHistorySessionSummary {
        key: LocalHistoryKey {
            source,
            external_id,
        },
        agent_id: source.agent_id(),
        title: title
            .filter(|title| !title.trim().is_empty())
            .map(|title| bounded_text(&title, MAX_TITLE_CHARS))
            .unwrap_or_else(|| format!("{} session", source.label())),
        workspace_root: workspace_root
            .map(|path| normalize_workspace_root(&path))
            .filter(|path| !path.is_empty()),
        source_path: path_string(source_path),
        started_at_ms,
        updated_at_ms,
        message_count,
        model: model
            .map(|model| bounded_text(&model, MAX_TITLE_CHARS))
            .filter(|model| !model.is_empty()),
    })
}

fn user_entry(text: String, timestamp_ms: Option<i64>) -> Option<LocalHistoryTimelineEntry> {
    user_entry_with_attachments(text, Vec::new(), timestamp_ms)
}

fn user_entry_with_attachments(
    text: String,
    attachments: Vec<MessageAttachment>,
    timestamp_ms: Option<i64>,
) -> Option<LocalHistoryTimelineEntry> {
    let text = bounded_text(&text, MAX_TEXT_CHARS);
    (!text.is_empty() || !attachments.is_empty()).then_some(LocalHistoryTimelineEntry {
        source: TimelineSource::User,
        payload: TimelinePayload::UserMessage(UserMessagePayload {
            text,
            attachments,
            ..Default::default()
        }),
        timestamp_ms,
    })
}

fn agent_entry(text: String, timestamp_ms: Option<i64>) -> Option<LocalHistoryTimelineEntry> {
    let text = bounded_text(&text, MAX_TEXT_CHARS);
    (!text.is_empty()).then_some(LocalHistoryTimelineEntry {
        source: TimelineSource::Agent,
        payload: TimelinePayload::AgentMessage(AgentMessagePayload {
            text,
            is_final: true,
        }),
        timestamp_ms,
    })
}

fn reasoning_entry(text: String, timestamp_ms: Option<i64>) -> Option<LocalHistoryTimelineEntry> {
    let text = bounded_text(&text, MAX_TEXT_CHARS);
    (!text.is_empty()).then_some(LocalHistoryTimelineEntry {
        source: TimelineSource::Agent,
        payload: TimelinePayload::Reasoning(ReasoningPayload {
            text,
            is_final: true,
        }),
        timestamp_ms,
    })
}

fn tool_entry(
    id: Option<String>,
    name: Option<String>,
    input: Option<String>,
    output: Option<String>,
    failed: bool,
    timestamp_ms: Option<i64>,
) -> LocalHistoryTimelineEntry {
    LocalHistoryTimelineEntry {
        source: TimelineSource::Agent,
        payload: TimelinePayload::ToolCall(ToolCallPayload {
            tool_call_id: id.unwrap_or_else(|| "local-tool".to_string()),
            tool_name: name.unwrap_or_else(|| "tool".to_string()),
            status: if failed {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            },
            summary: if failed {
                "Imported tool failure".to_string()
            } else {
                "Imported tool call".to_string()
            },
            input_summary: input
                .map(|value| bounded_text(&value, MAX_TOOL_SUMMARY_CHARS))
                .filter(|value| !value.is_empty()),
            output_summary: output
                .map(|value| bounded_text(&value, MAX_TOOL_SUMMARY_CHARS))
                .filter(|value| !value.is_empty()),
            raw_extension: None,
        }),
        timestamp_ms,
    }
}

fn require_timeline(
    timeline: Vec<LocalHistoryTimelineEntry>,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    if timeline.is_empty() {
        Err(VibexError::validation(
            "local_history_timeline_empty",
            "selected local history has no readable messages",
        ))
    } else {
        Ok(timeline)
    }
}

fn text_string_or_parts(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                part.as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| string_field(part, "text"))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn json_preview(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if value.is_null() {
        return None;
    }
    if let Some(text) = value.as_str() {
        return (!text.trim().is_empty()).then(|| text.trim().to_string());
    }
    serde_json::to_string(value).ok()
}

const CLAUDE_SYSTEM_TAGS: [&str; 8] = [
    "system-reminder",
    "local-command-caveat",
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "user-prompt-submit-hook",
    "fast_mode_info",
];
const CLAUDE_CONTEXT_CONTINUATION_PREFIX: &str =
    "This session is being continued from a previous conversation";

/// Remove provider-injected XML blocks without relying on a regular-expression
/// engine. A malformed or unterminated tag is left visible so a truncated
/// transcript does not silently lose user text.
fn strip_claude_system_tags(text: &str) -> Option<String> {
    let mut output = text.to_string();
    for tag in CLAUDE_SYSTEM_TAGS {
        let open = format!("<{tag}");
        while let Some(start) = output.find(&open) {
            let Some(open_end) = output[start..].find('>') else {
                break;
            };
            let close = format!("</{tag}>");
            let body_start = start + open_end + 1;
            let Some(close_offset) = output[body_start..].find(&close) else {
                break;
            };
            let end = body_start + close_offset + close.len();
            output.replace_range(start..end, "");
        }
    }
    let output = output.trim();
    (!output.is_empty()).then(|| output.to_string())
}

fn claude_tag_value(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = start + text[start..].find(&close)?;
    let value = text[start..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn claude_slash_command_display(text: &str) -> Option<String> {
    let name = claude_tag_value(text, "command-name")?;
    if !name.starts_with('/') {
        return None;
    }
    let args = claude_tag_value(text, "command-args");
    Some(match args {
        Some(args) => format!("{name} {args}"),
        None => name,
    })
}

fn claude_message_content(value: &Value) -> Option<&Value> {
    value.pointer("/message/content")
}

fn claude_user_text(value: &Value) -> String {
    let Some(content) = claude_message_content(value) else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return claude_slash_command_display(text)
            .or_else(|| strip_claude_system_tags(text))
            .unwrap_or_default();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .filter_map(strip_claude_system_tags)
        .collect::<Vec<_>>()
        .join("\n")
}

fn claude_assistant_text(value: &Value) -> String {
    let Some(content) = claude_message_content(value) else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.trim().to_string();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn claude_context_continuation(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("user")
        && claude_user_text(value).starts_with(CLAUDE_CONTEXT_CONTINUATION_PREFIX)
}

fn claude_tool_result_only(value: &Value) -> bool {
    claude_message_content(value)
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            !parts.is_empty()
                && parts.iter().all(|part| {
                    matches!(
                        part.get("type").and_then(Value::as_str),
                        Some("tool_result" | "server_tool_result")
                    )
                })
        })
}

fn claude_interrupt_marker(value: &Value) -> bool {
    if value.get("type").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let Some(content) = claude_message_content(value) else {
        return false;
    };
    let text = match content {
        Value::String(text) => Some(text.as_str()),
        Value::Array(parts) if parts.len() == 1 => parts[0]
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| *kind == "text")
            .and_then(|_| parts[0].get("text"))
            .and_then(Value::as_str),
        _ => None,
    };
    matches!(
        text,
        Some("[Request interrupted by user]" | "[Request interrupted by user for tool use]")
    )
}

fn system_entry(text: String, timestamp_ms: Option<i64>) -> Option<LocalHistoryTimelineEntry> {
    let text = bounded_text(&text, MAX_TEXT_CHARS);
    (!text.is_empty()).then_some(LocalHistoryTimelineEntry {
        source: TimelineSource::System,
        payload: TimelinePayload::SystemNotice(SystemNoticePayload {
            level: SystemNoticeLevel::Info,
            message: text,
        }),
        timestamp_ms,
    })
}

// ---------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------

fn scan_claude(root: &LocalHistorySourceRoot) -> ScanBatch {
    scan_claude_with_source(root, LocalHistorySource::Claude)
}

fn scan_claude_with_source(root: &LocalHistorySourceRoot, source: LocalHistorySource) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let projects = root_child(&root.root, "projects");
    for project in direct_subdirs(&projects) {
        let fallback_workspace = project
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.replace('-', "/"));
        for path in direct_files(&project)
            .into_iter()
            .filter(|path| is_jsonl(path))
        {
            let parsed = cached_file_summary(source, &path, || {
                parse_claude_summary_for(&path, fallback_workspace.clone(), source)
            });
            append_summary(
                &mut batch,
                source,
                parsed,
                LocalHistoryLocator::Transcript(path),
            );
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    batch
}

fn claude_message_text(value: &Value) -> String {
    match value.get("type").and_then(Value::as_str) {
        Some("user") => claude_user_text(value),
        Some("assistant") => claude_assistant_text(value),
        _ => String::new(),
    }
}

fn parse_claude_summary(
    path: &Path,
    fallback_workspace: Option<String>,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    parse_claude_summary_for(path, fallback_workspace, LocalHistorySource::Claude)
}

fn parse_claude_summary_for(
    path: &Path,
    fallback_workspace: Option<String>,
    source: LocalHistorySource,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let fallback_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut id = None;
    let mut workspace = None;
    let mut model = None;
    let mut first_user = None;
    let mut custom_title = None;
    let mut ai_title = None;
    let mut started = None;
    let mut updated = None;
    let mut message_count = 0u32;
    for_each_jsonl(path, |value| {
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(record_type, "file-history-snapshot" | "progress")
            || bool_field(&value, "isMeta")
            || claude_interrupt_marker(&value)
        {
            return;
        }
        if record_type == "custom-title" {
            custom_title = string_field(&value, "customTitle").or(custom_title.take());
        } else if record_type == "ai-title" {
            ai_title = string_field(&value, "aiTitle").or(ai_title.take());
        }
        if id.is_none() {
            id = string_field(&value, "sessionId");
        }
        set_first_string(&mut workspace, string_field(&value, "cwd"));
        let timestamp = field_timestamp(&value, "timestamp");
        set_first_i64(&mut started, timestamp);
        set_last_i64(&mut updated, timestamp);
        if matches!(record_type, "user" | "assistant") {
            if record_type == "assistant"
                && (bool_field(&value, "isSynthetic")
                    || string_field(&value, "model").as_deref() == Some("<synthetic>")
                    || value.pointer("/message/model").and_then(Value::as_str)
                        == Some("<synthetic>"))
            {
                return;
            }
            let text = claude_message_text(&value);
            if record_type == "user" {
                if claude_tool_result_only(&value) || text.is_empty() {
                    return;
                }
                message_count = message_count.saturating_add(1);
                if !text.is_empty() {
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                }
            } else {
                if text.is_empty()
                    && value
                        .pointer("/message/content")
                        .and_then(Value::as_array)
                        .is_none_or(|parts| {
                            !parts.iter().any(|part| {
                                matches!(
                                    part.get("type").and_then(Value::as_str),
                                    Some("thinking" | "tool_use")
                                )
                            })
                        })
                {
                    return;
                }
                message_count = message_count.saturating_add(1);
                set_first_string(&mut model, string_field(&value, "model"));
                set_first_string(
                    &mut model,
                    value
                        .pointer("/message/model")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                );
            }
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source,
        external_id: id.unwrap_or(fallback_id),
        title: custom_title.or(ai_title).or(first_user),
        workspace_root: workspace.or(fallback_workspace),
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_claude_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(record_type, "file-history-snapshot" | "progress")
            || bool_field(&value, "isMeta")
            || claude_interrupt_marker(&value)
            || (record_type == "assistant"
                && (bool_field(&value, "isSynthetic")
                    || value.pointer("/message/model").and_then(Value::as_str)
                        == Some("<synthetic>")))
        {
            return;
        }
        let timestamp = field_timestamp(&value, "timestamp");
        match record_type {
            "user" => {
                if claude_context_continuation(&value) {
                    if let Some(entry) = system_entry(claude_user_text(&value), timestamp) {
                        timeline.push(entry);
                    }
                    return;
                }
                let text = claude_user_text(&value);
                if !claude_tool_result_only(&value)
                    && let Some(entry) = user_entry(text, timestamp)
                {
                    timeline.push(entry);
                }
                if let Some(parts) = claude_message_content(&value).and_then(Value::as_array) {
                    for part in parts {
                        if matches!(
                            part.get("type").and_then(Value::as_str),
                            Some("tool_result" | "server_tool_result")
                        ) {
                            timeline.push(tool_entry(
                                string_field(part, "tool_use_id"),
                                Some("tool result".to_string()),
                                None,
                                json_preview(part.get("content")),
                                bool_field(part, "is_error"),
                                timestamp,
                            ));
                        }
                    }
                }
            }
            "assistant" => {
                let text = claude_assistant_text(&value);
                if let Some(entry) = agent_entry(text, timestamp) {
                    timeline.push(entry);
                }
                if let Some(parts) = claude_message_content(&value).and_then(Value::as_array) {
                    for part in parts {
                        match part.get("type").and_then(Value::as_str) {
                            Some("thinking") => {
                                if let Some(entry) = reasoning_entry(
                                    string_field(part, "thinking")
                                        .or_else(|| string_field(part, "text"))
                                        .unwrap_or_default(),
                                    timestamp,
                                ) {
                                    timeline.push(entry);
                                }
                            }
                            Some("tool_use") => timeline.push(tool_entry(
                                string_field(part, "id"),
                                string_field(part, "name"),
                                json_preview(part.get("input")),
                                None,
                                false,
                                timestamp,
                            )),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------

fn scan_codex(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let titles = load_codex_titles(&root.root);
    let mut paths = Vec::new();
    collect_codex_rollouts(&root_child(&root.root, "sessions"), 0, &mut paths);
    for path in paths.into_iter().take(MAX_SESSIONS_PER_SOURCE) {
        let parsed = cached_file_summary(LocalHistorySource::Codex, &path, || {
            parse_codex_summary(&path)
        })
        .map(|summary| {
            summary.map(|mut summary| {
                if let Some(title) = titles.get(&summary.key.external_id) {
                    summary.title = title.clone();
                }
                summary
            })
        });
        append_summary(
            &mut batch,
            LocalHistorySource::Codex,
            parsed,
            LocalHistoryLocator::Transcript(path),
        );
    }
    batch
}

fn collect_codex_rollouts(directory: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 || out.len() >= MAX_SESSIONS_PER_SOURCE {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_codex_rollouts(&path, depth + 1, out);
        } else if path.is_file()
            && path.extension().and_then(|extension| extension.to_str()) == Some("jsonl")
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-"))
        {
            out.push(path);
        }
    }
}

fn load_codex_titles(home: &Path) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    let path = home.join("session_index.jsonl");
    let _ = for_each_jsonl(&path, |value| {
        if let (Some(id), Some(name)) = (
            string_field(&value, "id"),
            string_field(&value, "thread_name"),
        ) {
            titles.insert(id, bounded_text(&name, MAX_TITLE_CHARS));
        }
    });
    titles
}

fn parse_codex_summary(path: &Path) -> Result<Option<LocalHistorySessionSummary>, String> {
    let mut id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut workspace = None;
    let mut model = None;
    let mut title = None;
    let mut started = None;
    let mut updated = None;
    let mut message_count = 0u32;
    for_each_jsonl(path, |value| {
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "timestamp");
        match record_type {
            "session_meta" => {
                let Some(payload) = value.get("payload") else {
                    return;
                };
                id = string_field(payload, "id").unwrap_or(id.clone());
                set_first_string(&mut workspace, string_field(payload, "cwd"));
                set_first_i64(&mut started, timestamp);
                set_last_i64(&mut updated, timestamp);
            }
            "turn_context" => {
                set_first_string(
                    &mut model,
                    value
                        .pointer("/payload/model")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                );
            }
            "event_msg" => {
                let Some(payload) = value.get("payload") else {
                    return;
                };
                match payload.get("type").and_then(Value::as_str) {
                    Some("user_message") => {
                        let text = string_field(payload, "message").unwrap_or_default();
                        if !text.is_empty() {
                            message_count = message_count.saturating_add(1);
                            set_first_string(&mut title, Some(title_from_text(&text)));
                            set_first_i64(&mut started, timestamp);
                            set_last_i64(&mut updated, timestamp);
                        }
                    }
                    Some("agent_message") => {
                        message_count = message_count.saturating_add(1);
                        set_first_i64(&mut started, timestamp);
                        set_last_i64(&mut updated, timestamp);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Codex,
        external_id: id,
        title,
        workspace_root: workspace,
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_codex_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        if value.get("type").and_then(Value::as_str) != Some("event_msg") {
            return;
        }
        let Some(payload) = value.get("payload") else {
            return;
        };
        let timestamp = field_timestamp(&value, "timestamp");
        match payload.get("type").and_then(Value::as_str) {
            Some("user_message") => {
                if let Some(entry) = user_entry(
                    string_field(payload, "message").unwrap_or_default(),
                    timestamp,
                ) {
                    timeline.push(entry);
                }
            }
            Some("agent_message") => {
                if let Some(entry) = agent_entry(
                    string_field(payload, "message").unwrap_or_default(),
                    timestamp,
                ) {
                    timeline.push(entry);
                }
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Gemini CLI
// ---------------------------------------------------------------------------

fn scan_gemini(root: &LocalHistorySourceRoot) -> ScanBatch {
    scan_gemini_with_source(root, LocalHistorySource::Gemini)
}

fn scan_gemini_with_source(root: &LocalHistorySourceRoot, source: LocalHistorySource) -> ScanBatch {
    let mut batch = ScanBatch::default();
    for store in [root.root.join("tmp"), root.root.join("history")] {
        for alias_dir in direct_subdirs(&store) {
            let chats = alias_dir.join("chats");
            for path in direct_files(&chats) {
                let is_session = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("session-"));
                let supported = matches!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("json") | Some("jsonl")
                );
                if !is_session || !supported {
                    continue;
                }
                let parsed = parse_gemini_document(&path).and_then(|document| {
                    parse_gemini_summary_for(&root.root, &alias_dir, &path, &document, source)
                });
                append_summary(
                    &mut batch,
                    source,
                    parsed,
                    LocalHistoryLocator::Transcript(path),
                );
                if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                    return batch;
                }
            }
        }
    }
    batch
}

fn parse_gemini_document(path: &Path) -> Result<Value, String> {
    parse_gemini_document_with_limit(path, MAX_JSON_DOCUMENT_BYTES)
}

fn parse_gemini_document_with_limit(path: &Path, max_bytes: usize) -> Result<Value, String> {
    let raw = read_regular_file_to_string_bounded(path, max_bytes, false)?;
    if path.extension().and_then(|extension| extension.to_str()) == Some("json") {
        return serde_json::from_str(&raw).map_err(|error| error.to_string());
    }
    let mut root = Map::new();
    let mut messages = Vec::new();
    let mut indices = HashMap::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let value = serde_json::from_str::<Value>(line).map_err(|error| error.to_string())?;
        let Some(object) = value.as_object() else {
            continue;
        };
        for key in [
            "kind",
            "sessionId",
            "projectHash",
            "startTime",
            "lastUpdated",
        ] {
            if let Some(field) = object.get(key) {
                root.insert(key.to_string(), field.clone());
            }
        }
        if let Some(set) = object.get("$set").and_then(Value::as_object)
            && let Some(last_updated) = set.get("lastUpdated")
        {
            root.insert("lastUpdated".to_string(), last_updated.clone());
        }
        if object.get("type").and_then(Value::as_str).is_none() {
            continue;
        }
        if let Some(id) = object.get("id").and_then(Value::as_str) {
            if let Some(index) = indices.get(id).copied() {
                merge_json_object(&mut messages[index], value);
                continue;
            }
            indices.insert(id.to_string(), messages.len());
        }
        messages.push(value);
    }
    root.insert("messages".to_string(), Value::Array(messages));
    Ok(Value::Object(root))
}

fn merge_json_object(existing: &mut Value, update: Value) {
    if let (Some(existing), Some(update)) = (existing.as_object_mut(), update.as_object()) {
        for (key, value) in update {
            existing.insert(key.clone(), value.clone());
        }
    } else {
        *existing = update;
    }
}

fn gemini_workspace(root: &Path, alias_dir: &Path) -> Option<String> {
    let alias = alias_dir.file_name()?.to_str()?;
    for candidate in [
        root.join("tmp").join(alias).join(".project_root"),
        root.join("history").join(alias).join(".project_root"),
    ] {
        if let Ok(value) =
            read_regular_file_to_string_bounded(&candidate, MAX_GEMINI_PROJECT_ROOT_BYTES, false)
        {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    let projects = json_file(&root.join("projects.json")).ok()?;
    projects
        .get("projects")
        .and_then(Value::as_object)
        .and_then(|projects| {
            projects.iter().find_map(|(path, mapped_alias)| {
                (mapped_alias.as_str() == Some(alias)).then(|| path.clone())
            })
        })
}

fn parse_gemini_summary(
    root: &Path,
    alias_dir: &Path,
    path: &Path,
    document: &Value,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    parse_gemini_summary_for(root, alias_dir, path, document, LocalHistorySource::Gemini)
}

fn parse_gemini_summary_for(
    root: &Path,
    alias_dir: &Path,
    path: &Path,
    document: &Value,
    source: LocalHistorySource,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let id = string_field(document, "sessionId").or_else(|| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(ToOwned::to_owned)
    });
    let Some(id) = id else {
        return Ok(None);
    };
    let messages = document
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut title = None;
    let mut first_user = None;
    let mut model = None;
    let mut started = field_timestamp(document, "startTime");
    let mut updated = field_timestamp(document, "lastUpdated");
    let mut message_count = 0u32;
    for message in &messages {
        let timestamp = field_timestamp(message, "timestamp");
        set_first_i64(&mut started, timestamp);
        set_last_i64(&mut updated, timestamp);
        match message.get("type").and_then(Value::as_str) {
            Some("user") => {
                let text = text_string_or_parts(message.get("content"));
                if !text.is_empty() {
                    message_count = message_count.saturating_add(1);
                    if !text.trim_start().starts_with("<session_context") {
                        set_first_string(&mut first_user, Some(title_from_text(&text)));
                    }
                }
            }
            Some("gemini" | "assistant" | "model") => {
                message_count = message_count.saturating_add(1);
                set_last_string(&mut model, string_field(message, "model"));
            }
            _ => {}
        }
    }
    for message in messages.iter().rev() {
        let Some(tool_calls) = message.get("toolCalls").and_then(Value::as_array) else {
            continue;
        };
        if let Some(found) = tool_calls.iter().rev().find_map(|call| {
            (call.get("name").and_then(Value::as_str) == Some("update_topic"))
                .then(|| call.pointer("/args/title").and_then(Value::as_str))
                .flatten()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToOwned::to_owned)
        }) {
            title = Some(found);
            break;
        }
    }
    Ok(build_summary(SummaryCandidate {
        source,
        external_id: id,
        title: title.or(first_user),
        workspace_root: gemini_workspace(root, alias_dir),
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_gemini_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let document = parse_gemini_document(path).map_err(local_history_read_error)?;
    let mut timeline = Vec::new();
    for message in document
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let timestamp = field_timestamp(message, "timestamp");
        match message.get("type").and_then(Value::as_str) {
            Some("user") => {
                let text = text_string_or_parts(message.get("content"));
                if !text.trim_start().starts_with("<session_context")
                    && let Some(entry) = user_entry(text, timestamp)
                {
                    timeline.push(entry);
                }
            }
            Some("gemini" | "assistant" | "model") => {
                if let Some(entry) =
                    agent_entry(text_string_or_parts(message.get("content")), timestamp)
                {
                    timeline.push(entry);
                }
                for call in message
                    .get("toolCalls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let failed = matches!(
                        call.get("status").and_then(Value::as_str),
                        Some("error" | "failed")
                    );
                    timeline.push(tool_entry(
                        string_field(call, "id"),
                        string_field(call, "name"),
                        json_preview(call.get("args")),
                        json_preview(call.get("result"))
                            .or_else(|| json_preview(call.get("resultDisplay"))),
                        failed,
                        timestamp,
                    ));
                }
            }
            _ => {}
        }
    }
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Cline
// ---------------------------------------------------------------------------

fn scan_cline(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let history = root.root.join("state").join("taskHistory.json");
    let Ok(entries) = json_file(&history).and_then(|value| {
        value
            .as_array()
            .cloned()
            .ok_or_else(|| "task history is not an array".to_string())
    }) else {
        return batch;
    };
    for entry in entries.into_iter().take(MAX_SESSIONS_PER_SOURCE) {
        let Some(task_id) = string_field(&entry, "id") else {
            continue;
        };
        let transcript = root
            .root
            .join("tasks")
            .join(&task_id)
            .join("api_conversation_history.json");
        if !transcript.is_file() {
            continue;
        }
        append_summary(
            &mut batch,
            LocalHistorySource::Cline,
            parse_cline_summary(&root.root, &entry, &transcript),
            LocalHistoryLocator::Cline {
                data_root: root.root.clone(),
                task_id,
            },
        );
    }
    batch
}

fn cline_user_texts(content: Option<&Value>) -> Vec<String> {
    let texts = match content {
        Some(Value::String(text)) => vec![text.clone()],
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                (part.get("type").and_then(Value::as_str).is_none()
                    || part.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| string_field(part, "text"))
                .flatten()
            })
            .collect(),
        _ => Vec::new(),
    };
    texts
        .into_iter()
        .filter_map(|text| {
            if let (Some(start), Some(end)) = (text.find("<feedback>"), text.find("</feedback>")) {
                let start = start + "<feedback>".len();
                return (end > start).then(|| text[start..end].trim().to_string());
            }
            let trimmed = text.trim();
            (!trimmed.starts_with('[') || !trimmed.contains("] Result:"))
                .then(|| trimmed.to_string())
        })
        .filter(|text| !text.is_empty())
        .collect()
}

/// Cline's task ids and `ts` fields are already Unix milliseconds. They are
/// intentionally kept separate from the generic timestamp normalizer, which
/// treats small numeric values as seconds for other providers.
fn cline_timestamp(value: &Value, key: &str) -> Option<i64> {
    let value = value.get(key)?;
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|value| i64::try_from(value).ok()))
        .or_else(|| value.as_str()?.trim().parse::<i64>().ok())
}

fn parse_cline_summary(
    data_root: &Path,
    history_entry: &Value,
    transcript: &Path,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let task_id = string_field(history_entry, "id").unwrap_or_default();
    let messages = json_file(transcript)?
        .as_array()
        .cloned()
        .ok_or_else(|| "conversation history is not an array".to_string())?;
    let message_count = messages.len().min(u32::MAX as usize) as u32;
    let mut first_user = None;
    let mut model = string_field(history_entry, "modelId");
    let started = task_id
        .parse::<i64>()
        .ok()
        .or_else(|| cline_timestamp(history_entry, "ts"));
    let updated = cline_timestamp(history_entry, "ts");
    for message in &messages {
        match message.get("role").and_then(Value::as_str) {
            Some("assistant") => {
                set_first_string(
                    &mut model,
                    message
                        .pointer("/modelInfo/modelId")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                );
            }
            Some("user") => {
                for text in cline_user_texts(message.get("content")) {
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                }
            }
            _ => {}
        }
    }
    let title = string_field(history_entry, "task")
        .map(|title| title_from_text(&title))
        .or(first_user);
    let workspace = string_field(history_entry, "cwdOnTaskInitialization");
    let metadata = data_root
        .join("tasks")
        .join(&task_id)
        .join("task_metadata.json");
    if model.is_none() {
        model = json_file(&metadata).ok().and_then(|value| {
            value
                .pointer("/modelUsage/0/modelId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        });
    }
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Cline,
        external_id: task_id,
        title,
        workspace_root: workspace,
        source_path: transcript,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_cline_timeline(
    data_root: &Path,
    task_id: &str,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let transcript = data_root
        .join("tasks")
        .join(task_id)
        .join("api_conversation_history.json");
    let messages = json_file(&transcript)
        .map_err(local_history_read_error)?
        .as_array()
        .cloned()
        .ok_or_else(|| {
            local_history_read_error("conversation history is not an array".to_string())
        })?;
    let mut timeline = Vec::new();
    for message in messages {
        let timestamp = cline_timestamp(&message, "ts");
        match message.get("role").and_then(Value::as_str) {
            Some("assistant") => {
                if let Some(entry) =
                    agent_entry(text_string_or_parts(message.get("content")), timestamp)
                {
                    timeline.push(entry);
                }
                for part in message
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if part.get("type").and_then(Value::as_str) == Some("tool_use") {
                        timeline.push(tool_entry(
                            string_field(part, "id"),
                            string_field(part, "name"),
                            json_preview(part.get("input")),
                            None,
                            false,
                            timestamp,
                        ));
                    }
                }
            }
            Some("user") => {
                for text in cline_user_texts(message.get("content")) {
                    if let Some(entry) = user_entry(text, timestamp) {
                        timeline.push(entry);
                    }
                }
            }
            _ => {}
        }
    }
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// OpenCode (SQLite)
// ---------------------------------------------------------------------------

fn scan_opencode(root: &LocalHistorySourceRoot) -> ScanBatch {
    scan_opencode_with_source(root, LocalHistorySource::OpenCode, &["opencode.db"])
}

fn scan_opencode_with_source(
    root: &LocalHistorySourceRoot,
    source: LocalHistorySource,
    db_candidates: &[&str],
) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let database = if root.root.is_file() {
        root.root.clone()
    } else {
        db_candidates
            .iter()
            .map(|name| root.root.join(name))
            .find(|path| path.is_file())
            .unwrap_or_else(|| root.root.join(db_candidates[0]))
    };
    let Ok(connection) = open_readonly(&database) else {
        return batch;
    };
    let query = r#"
        SELECT
            s.id,
            s.directory,
            s.title,
            s.time_created,
            s.time_updated,
            COALESCE((SELECT COUNT(*) FROM message m WHERE m.session_id = s.id), 0),
            (SELECT json_extract(m2.data, '$.modelID')
               FROM message m2
              WHERE m2.session_id = s.id
                AND json_extract(m2.data, '$.role') = 'assistant'
              ORDER BY m2.time_created DESC LIMIT 1),
            s.parent_id
          FROM session s
         ORDER BY s.time_created DESC
    "#;
    let Ok(mut statement) = connection.prepare(query) else {
        return batch;
    };
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
        ))
    });
    let Ok(rows) = rows else {
        return batch;
    };
    for row in rows.flatten().take(MAX_SESSIONS_PER_SOURCE) {
        let (id, directory, title, created, updated, count, model, parent_id) = row;
        // Child rows represent delegated work and are not root import choices.
        if parent_id
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || count <= 0
        {
            continue;
        }
        let Some(summary) = build_summary(SummaryCandidate {
            source,
            external_id: id.clone(),
            title,
            workspace_root: directory,
            source_path: &database,
            started_at_ms: Some(timestamp_number_to_ms(created)),
            updated_at_ms: Some(timestamp_number_to_ms(updated)),
            message_count: count.min(u32::MAX as i64) as u32,
            model,
        }) else {
            continue;
        };
        batch.found.push(FoundSession {
            summary,
            locator: LocalHistoryLocator::OpenCode {
                database: database.clone(),
                session_id: id,
            },
        });
    }
    batch
}

fn parse_opencode_summary(
    database: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    parse_opencode_summary_for(database, session_id, LocalHistorySource::OpenCode)
}

fn parse_opencode_summary_for(
    database: &Path,
    session_id: &str,
    source: LocalHistorySource,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let connection = open_readonly(database).map_err(|error| error.to_string())?;
    let query = r#"
        SELECT
            s.id,
            s.directory,
            s.title,
            s.time_created,
            s.time_updated,
            COALESCE((SELECT COUNT(*) FROM message m WHERE m.session_id = s.id), 0),
            (SELECT json_extract(m2.data, '$.modelID')
               FROM message m2
              WHERE m2.session_id = s.id
                AND json_extract(m2.data, '$.role') = 'assistant'
              ORDER BY m2.time_created DESC LIMIT 1),
            s.parent_id
          FROM session s
         WHERE s.id = ?1
         LIMIT 1
    "#;
    let row = connection
        .query_row(query, params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((id, directory, title, created, updated, count, model, parent_id)) = row else {
        return Ok(None);
    };
    if parent_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Ok(None);
    }
    Ok(build_summary(SummaryCandidate {
        source,
        external_id: id,
        title,
        workspace_root: directory,
        source_path: database,
        started_at_ms: Some(timestamp_number_to_ms(created)),
        updated_at_ms: Some(timestamp_number_to_ms(updated)),
        message_count: count.max(0).min(u32::MAX as i64) as u32,
        model,
    }))
}

fn parse_opencode_timeline(
    database: &Path,
    session_id: &str,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let connection = open_readonly(database).map_err(|error| {
        VibexError::storage(
            "local_history_database_unreadable",
            "failed to open local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let message_columns = sqlite_table_columns(&connection, "message");
    let has_message_id = message_columns.contains("id");
    let part_columns = sqlite_table_columns(&connection, "part");
    let has_part_table =
        has_message_id && part_columns.contains("message_id") && part_columns.contains("data");
    let query = if has_message_id {
        "SELECT id, data, time_created FROM message WHERE session_id = ?1 ORDER BY time_created ASC"
    } else {
        "SELECT '' AS id, data, time_created FROM message WHERE session_id = ?1 ORDER BY time_created ASC"
    };
    let mut statement = connection.prepare(query).map_err(|error| {
        VibexError::storage(
            "local_history_timeline_query_failed",
            "failed to query local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let rows = statement
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|error| {
            VibexError::storage(
                "local_history_timeline_query_failed",
                "failed to query local history database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let mut timeline = Vec::new();
    for row in rows.flatten() {
        let (message_id, raw_data, created) = row;
        let Ok(value) = serde_json::from_str::<Value>(&raw_data) else {
            continue;
        };
        let timestamp = Some(timestamp_number_to_ms(created));
        let role = string_field(&value, "role").or_else(|| {
            value
                .pointer("/message/role")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        });
        let content = value
            .get("content")
            .or_else(|| value.get("parts"))
            .or_else(|| value.pointer("/message/content"));
        let before_len = timeline.len();
        match role.as_deref() {
            Some("user") => {
                if let Some(entry) = user_entry(text_string_or_parts(content), timestamp) {
                    timeline.push(entry);
                }
            }
            Some("assistant") | Some("model") => {
                if let Some(entry) = agent_entry(text_string_or_parts(content), timestamp) {
                    timeline.push(entry);
                }
                if let Some(calls) = value
                    .get("tool_calls")
                    .or_else(|| value.get("toolCalls"))
                    .and_then(Value::as_array)
                {
                    for call in calls {
                        timeline.push(tool_entry(
                            string_field(call, "id"),
                            call.pointer("/function/name")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned)
                                .or_else(|| string_field(call, "name")),
                            call.pointer("/function/arguments")
                                .and_then(|value| json_preview(Some(value)))
                                .or_else(|| json_preview(call.get("input"))),
                            None,
                            false,
                            timestamp,
                        ));
                    }
                }
            }
            Some("tool") => {
                timeline.push(tool_entry(
                    string_field(&value, "tool_call_id"),
                    string_field(&value, "name"),
                    None,
                    json_preview(content),
                    false,
                    timestamp,
                ));
            }
            _ => {}
        }
        // Modern OpenCode and Kilo store message content blocks in the `part`
        // table instead of inlining `content` inside `message.data`.
        if timeline.len() == before_len && has_part_table && !message_id.is_empty() {
            append_opencode_message_parts(
                &connection,
                &message_id,
                role.as_deref(),
                timestamp,
                &part_columns,
                &mut timeline,
            );
        }
    }
    require_timeline(timeline)
}

fn append_opencode_message_parts(
    connection: &Connection,
    message_id: &str,
    role: Option<&str>,
    timestamp: Option<i64>,
    part_columns: &HashSet<String>,
    timeline: &mut Vec<LocalHistoryTimelineEntry>,
) {
    let order_by = if part_columns.contains("time_created") {
        "ORDER BY time_created ASC, rowid ASC"
    } else {
        "ORDER BY rowid ASC"
    };
    let query = format!("SELECT data FROM part WHERE message_id = ?1 {order_by}");
    let Ok(mut statement) = connection.prepare(&query) else {
        return;
    };
    let Ok(rows) = statement.query_map(params![message_id], |row| row.get::<_, String>(0)) else {
        return;
    };
    let mut texts = Vec::new();
    for raw in rows.flatten() {
        let Ok(part) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        match part.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = string_field(&part, "text") {
                    texts.push(text);
                }
            }
            Some("reasoning") => {
                if let Some(text) = string_field(&part, "text")
                    && let Some(entry) = reasoning_entry(text, timestamp)
                {
                    timeline.push(entry);
                }
            }
            Some("tool") => {
                let state = part.get("state");
                let failed = state
                    .and_then(|s| string_field(s, "status"))
                    .is_some_and(|status| matches!(status.as_str(), "error" | "failed"));
                timeline.push(tool_entry(
                    string_field(&part, "callID").or_else(|| string_field(&part, "id")),
                    string_field(&part, "tool").or_else(|| string_field(&part, "name")),
                    state.and_then(|s| json_preview(s.get("input"))),
                    state.and_then(|s| json_preview(s.get("output").or_else(|| s.get("error")))),
                    failed,
                    timestamp,
                ));
            }
            _ => {}
        }
    }
    if !texts.is_empty() {
        let joined = texts.join("\n");
        match role {
            Some("user") => {
                if let Some(entry) = user_entry(joined, timestamp) {
                    timeline.push(entry);
                }
            }
            Some("assistant") | Some("model") => {
                if let Some(entry) = agent_entry(joined, timestamp) {
                    timeline.push(entry);
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Hermes (SQLite)
// ---------------------------------------------------------------------------

/// Hermes stores multimodal message content as a NUL-prefixed JSON parts
/// array. Keep the decoder local to the importer so malformed or future parts
/// degrade to readable text instead of making the whole session unavailable.
const HERMES_CONTENT_JSON_PREFIX: &str = "\0json:";

#[derive(Debug, Clone)]
enum HermesContentBlock {
    Text(String),
    Image,
}

fn decode_hermes_content(raw: Option<&str>) -> Vec<HermesContentBlock> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    if let Some(rest) = raw.strip_prefix(HERMES_CONTENT_JSON_PREFIX) {
        if let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(rest) {
            return parts.iter().filter_map(hermes_content_part).collect();
        }
        let text = rest.trim();
        return (!text.is_empty())
            .then(|| HermesContentBlock::Text(text.to_string()))
            .into_iter()
            .collect();
    }
    let text = raw.trim();
    (!text.is_empty())
        .then(|| HermesContentBlock::Text(text.to_string()))
        .into_iter()
        .collect()
}

fn hermes_content_part(part: &Value) -> Option<HermesContentBlock> {
    if let Some(text) = part.as_str() {
        let text = text.trim();
        return (!text.is_empty()).then(|| HermesContentBlock::Text(text.to_string()));
    }
    let object = part.as_object()?;
    match object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "text" => object
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| HermesContentBlock::Text(text.to_string())),
        "image_url" | "image" | "input_image" => Some(HermesContentBlock::Image),
        _ => object
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| HermesContentBlock::Text(text.to_string())),
    }
}

fn content_to_text(raw: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    for block in decode_hermes_content(raw) {
        match block {
            HermesContentBlock::Text(text) => parts.push(text),
            HermesContentBlock::Image => parts.push("[image]".to_string()),
        }
    }
    let text = parts.join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn normalize_tool_arguments(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        value => serde_json::to_string(value).ok(),
    }
}

fn parse_hermes_tool_calls(raw: &str) -> Vec<(Option<String>, String, Option<String>)> {
    let raw = raw
        .strip_prefix(HERMES_CONTENT_JSON_PREFIX)
        .unwrap_or(raw)
        .trim();
    let Ok(Value::Array(calls)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    calls
        .iter()
        .filter_map(|call| {
            let object = call.as_object()?;
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let function = object.get("function").and_then(Value::as_object);
            let name = function
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .or_else(|| object.get("name").and_then(Value::as_str))
                .unwrap_or("tool")
                .trim();
            if name.is_empty() {
                return None;
            }
            let input = function
                .and_then(|function| function.get("arguments"))
                .or_else(|| object.get("arguments"))
                .or_else(|| object.get("input"))
                .and_then(normalize_tool_arguments);
            Some((id, name.to_string(), input))
        })
        .collect()
}

fn scan_hermes(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let database = if root.root.is_file() {
        root.root.clone()
    } else {
        root.root.join("state.db")
    };
    let Ok(connection) = open_readonly(&database) else {
        return batch;
    };
    let query = r#"
        SELECT
            s.id,
            COALESCE(NULLIF(s.cwd, ''),
                CASE WHEN json_valid(s.model_config)
                     THEN json_extract(s.model_config, '$.cwd') END),
            s.title,
            s.model,
            s.started_at,
            s.ended_at,
            (SELECT COUNT(*) FROM messages m
              WHERE m.session_id = s.id AND m.active = 1 AND m.role <> 'system')
          FROM sessions s
         WHERE COALESCE(s.archived, 0) = 0
         ORDER BY s.started_at DESC
    "#;
    let Ok(mut statement) = connection.prepare(query) else {
        return batch;
    };
    let Ok(rows) = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<f64>>(4)?,
            row.get::<_, Option<f64>>(5)?,
            row.get::<_, i64>(6)?,
        ))
    }) else {
        return batch;
    };
    for row in rows.flatten().take(MAX_SESSIONS_PER_SOURCE) {
        let (id, cwd, title, model, started, ended, count) = row;
        if count <= 0 {
            continue;
        }
        let Some(summary) = build_summary(SummaryCandidate {
            source: LocalHistorySource::Hermes,
            external_id: id.clone(),
            title,
            workspace_root: cwd,
            source_path: &database,
            started_at_ms: started.map(seconds_number_to_ms),
            updated_at_ms: ended.map(seconds_number_to_ms),
            message_count: count.min(u32::MAX as i64) as u32,
            model,
        }) else {
            continue;
        };
        batch.found.push(FoundSession {
            summary,
            locator: LocalHistoryLocator::Hermes {
                database: database.clone(),
                session_id: id,
            },
        });
    }
    batch
}

fn parse_hermes_summary(
    database: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let connection = open_readonly(database).map_err(|error| error.to_string())?;
    let query = r#"
        SELECT
            s.id,
            COALESCE(NULLIF(s.cwd, ''),
                CASE WHEN json_valid(s.model_config)
                     THEN json_extract(s.model_config, '$.cwd') END),
            s.title,
            s.model,
            s.started_at,
            s.ended_at,
            (SELECT COUNT(*) FROM messages m
              WHERE m.session_id = s.id AND m.active = 1 AND m.role <> 'system')
          FROM sessions s
         WHERE s.id = ?1
         LIMIT 1
    "#;
    let row = connection
        .query_row(query, params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<f64>>(4)?,
                row.get::<_, Option<f64>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((id, cwd, title, model, started, ended, count)) = row else {
        return Ok(None);
    };
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Hermes,
        external_id: id,
        title,
        workspace_root: cwd,
        source_path: database,
        started_at_ms: started.map(seconds_number_to_ms),
        updated_at_ms: ended.map(seconds_number_to_ms),
        message_count: count.max(0).min(u32::MAX as i64) as u32,
        model,
    }))
}

fn parse_hermes_timeline(
    database: &Path,
    session_id: &str,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let connection = open_readonly(database).map_err(|error| {
        VibexError::storage(
            "local_history_database_unreadable",
            "failed to open local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let mut statement = connection
        .prepare(
            "SELECT role, content, tool_call_id, tool_calls, tool_name, reasoning, reasoning_content, timestamp, finish_reason FROM messages WHERE session_id = ?1 AND active = 1 AND role <> 'system' ORDER BY id ASC",
        )
        .map_err(|error| {
            VibexError::storage("local_history_timeline_query_failed", "failed to query local history database")
                .with_diagnostic("error", error.to_string())
        })?;
    let rows = statement
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<f64>>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })
        .map_err(|error| {
            VibexError::storage(
                "local_history_timeline_query_failed",
                "failed to query local history database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let mut timeline = Vec::new();
    for row in rows.flatten() {
        let (
            role,
            content,
            tool_call_id,
            tool_calls,
            tool_name,
            reasoning,
            reasoning_content,
            timestamp,
            finish_reason,
        ) = row;
        let timestamp = timestamp.map(seconds_number_to_ms);
        match role.as_str() {
            "user" => {
                if let Some(entry) = user_entry(
                    content_to_text(content.as_deref()).unwrap_or_default(),
                    timestamp,
                ) {
                    timeline.push(entry);
                }
            }
            "assistant" => {
                if let Some(reasoning) = reasoning_content
                    .or(reasoning)
                    .and_then(|text| content_to_text(Some(&text)))
                    .and_then(|text| reasoning_entry(text, timestamp))
                {
                    timeline.push(reasoning);
                }
                if let Some(entry) = agent_entry(
                    content_to_text(content.as_deref()).unwrap_or_default(),
                    timestamp,
                ) {
                    timeline.push(entry);
                }
                if let Some(raw_calls) = tool_calls {
                    for (id, name, input) in parse_hermes_tool_calls(&raw_calls) {
                        timeline.push(tool_entry(
                            id.or_else(|| tool_call_id.clone()),
                            Some(name).or_else(|| tool_name.clone()),
                            input,
                            None,
                            false,
                            timestamp,
                        ));
                    }
                }
            }
            "tool" => timeline.push(tool_entry(
                tool_call_id,
                tool_name,
                None,
                content_to_text(content.as_deref()),
                finish_reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("error")),
                timestamp,
            )),
            _ => {}
        }
    }
    require_timeline(timeline)
}

fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn sqlite_table_columns(connection: &Connection, table: &str) -> HashSet<String> {
    let query = format!("PRAGMA table_info({table})");
    let Ok(mut statement) = connection.prepare(&query) else {
        return HashSet::new();
    };
    let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(1)) else {
        return HashSet::new();
    };
    rows.flatten().collect()
}

fn sqlite_timestamp_value(value: rusqlite::types::Value) -> Option<i64> {
    match value {
        rusqlite::types::Value::Integer(number) => Some(timestamp_number_to_ms(number)),
        rusqlite::types::Value::Real(number) => {
            if number.abs() < 100_000_000_000.0 {
                Some(seconds_number_to_ms(number))
            } else if number.is_finite() && number >= i64::MIN as f64 && number <= i64::MAX as f64 {
                Some(number as i64)
            } else {
                None
            }
        }
        rusqlite::types::Value::Text(text) => parse_flexible_timestamp(&text),
        _ => None,
    }
}

fn parse_flexible_timestamp(raw: &str) -> Option<i64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<i64>() {
        return Some(timestamp_number_to_ms(number));
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(dt.timestamp_millis());
    }
    for format in [
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(dt) = chrono::DateTime::parse_from_str(text, format) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(text, format) {
            return Some(dt.and_utc().timestamp_millis());
        }
    }
    None
}

fn timestamp_number_to_ms(value: i64) -> i64 {
    if value.unsigned_abs() < 100_000_000_000 {
        value.saturating_mul(1000)
    } else {
        value
    }
}

fn seconds_number_to_ms(value: f64) -> i64 {
    let millis = value * 1000.0;
    if millis.is_finite() && millis >= i64::MIN as f64 && millis <= i64::MAX as f64 {
        millis as i64
    } else {
        0
    }
}

fn local_history_read_error(error: impl ToString) -> VibexError {
    VibexError::storage(
        "local_history_timeline_read_failed",
        "failed to read local history",
    )
    .with_diagnostic("error", bounded_text(&error.to_string(), 180))
}

// The local stores used by the database-backed Agents contain small protobuf
// messages, but Vibex only needs a handful of fields from each schema. This
// defensive reader keeps unknown fields aligned and lets the import remain
// compatible when a source adds fields without requiring generated code.
mod proto {
    #[derive(Clone, Debug)]
    pub enum Value {
        Varint(u64),
        Fixed64(u64),
        Bytes(Vec<u8>),
        Fixed32,
    }

    impl Value {
        pub fn bytes(&self) -> Option<&[u8]> {
            match self {
                Self::Bytes(value) => Some(value),
                _ => None,
            }
        }

        pub fn string(&self) -> Option<&str> {
            std::str::from_utf8(self.bytes()?).ok()
        }

        pub fn u64(&self) -> Option<u64> {
            match self {
                Self::Varint(value) => Some(*value),
                _ => None,
            }
        }

        pub fn f64(&self) -> Option<f64> {
            match self {
                Self::Fixed64(value) => Some(f64::from_bits(*value)),
                _ => None,
            }
        }
    }

    pub fn fields(mut bytes: &[u8]) -> Vec<(u32, Value)> {
        let mut output = Vec::new();
        while !bytes.is_empty() {
            let Some((key, rest)) = varint(bytes) else {
                break;
            };
            bytes = rest;
            let field = (key >> 3) as u32;
            if field == 0 {
                break;
            }
            match key & 7 {
                0 => {
                    let Some((value, rest)) = varint(bytes) else {
                        break;
                    };
                    bytes = rest;
                    output.push((field, Value::Varint(value)));
                }
                1 => {
                    if bytes.len() < 8 {
                        break;
                    }
                    let (value, rest) = bytes.split_at(8);
                    bytes = rest;
                    output.push((
                        field,
                        Value::Fixed64(u64::from_le_bytes(value.try_into().unwrap())),
                    ));
                }
                2 => {
                    let Some((length, rest)) = varint(bytes) else {
                        break;
                    };
                    bytes = rest;
                    let Ok(length) = usize::try_from(length) else {
                        break;
                    };
                    if length > bytes.len() {
                        break;
                    }
                    let (value, rest) = bytes.split_at(length);
                    bytes = rest;
                    output.push((field, Value::Bytes(value.to_vec())));
                }
                5 => {
                    if bytes.len() < 4 {
                        break;
                    }
                    bytes = &bytes[4..];
                    output.push((field, Value::Fixed32));
                }
                _ => break,
            }
        }
        output
    }

    fn varint(mut bytes: &[u8]) -> Option<(u64, &[u8])> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = *bytes.first()?;
            bytes = &bytes[1..];
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some((value, bytes));
            }
        }
        None
    }

    pub fn first_bytes(bytes: &[u8], field: u32) -> Option<Vec<u8>> {
        fields(bytes).into_iter().find_map(|(number, value)| {
            (number == field)
                .then(|| value.bytes().map(ToOwned::to_owned))
                .flatten()
        })
    }

    pub fn first_string(bytes: &[u8], field: u32) -> Option<String> {
        fields(bytes).into_iter().find_map(|(number, value)| {
            (number == field)
                .then(|| value.string().map(ToOwned::to_owned))
                .flatten()
        })
    }

    pub fn first_u64(bytes: &[u8], field: u32) -> Option<u64> {
        fields(bytes)
            .into_iter()
            .find_map(|(number, value)| (number == field).then(|| value.u64()).flatten())
    }

    pub fn messages(bytes: &[u8], field: u32) -> impl Iterator<Item = Vec<u8>> {
        fields(bytes)
            .into_iter()
            .filter_map(move |(number, value)| {
                (number == field)
                    .then(|| value.bytes().map(ToOwned::to_owned))
                    .flatten()
            })
    }
}

// ---------------------------------------------------------------------------
// Codebuddy
// ---------------------------------------------------------------------------

fn scan_codebuddy(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let projects = root_child(&root.root, "projects");
    for project in direct_subdirs(&projects) {
        // Top-level files are sessions.  A session's nested `subagents/`
        // directory is intentionally never entered.
        for path in direct_files(&project)
            .into_iter()
            .filter(|path| is_jsonl(path))
        {
            let parsed = cached_file_summary(LocalHistorySource::CodeBuddy, &path, || {
                parse_codebuddy_summary(&path)
            });
            append_summary(
                &mut batch,
                LocalHistorySource::CodeBuddy,
                parsed,
                LocalHistoryLocator::Transcript(path),
            );
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    batch
}

fn codebuddy_record_text(value: &Value, block_type: &str) -> String {
    let Some(content) = value.get("content") else {
        return String::new();
    };
    match content {
        Value::String(text) => text.trim().to_string(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some(block_type))
            .filter_map(|part| string_field(part, "text"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn codebuddy_title(value: &Value, key: &str) -> Option<String> {
    string_field(value, key).or_else(|| {
        value
            .pointer("/payload")
            .and_then(|payload| string_field(payload, key))
    })
}

fn parse_codebuddy_summary(path: &Path) -> Result<Option<LocalHistorySessionSummary>, String> {
    let mut id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut workspace = None;
    let mut model = None;
    let mut custom = None;
    let mut ai = None;
    let mut topic = None;
    let mut first_user = None;
    let mut started = None;
    let mut updated = None;
    let mut message_count = 0u32;
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "timestamp");
        if let Some(value_id) = string_field(&value, "sessionId") {
            id = value_id;
        }
        set_first_string(&mut workspace, string_field(&value, "cwd"));
        set_first_string(&mut model, string_field(&value, "model"));
        match kind {
            "custom-title" => custom = codebuddy_title(&value, "customTitle").or(custom.take()),
            "ai-title" => ai = codebuddy_title(&value, "aiTitle").or(ai.take()),
            "topic" => topic = codebuddy_title(&value, "topic").or(topic.take()),
            "message" => match value.get("role").and_then(Value::as_str) {
                Some("user") => {
                    let text = codebuddy_record_text(&value, "input_text");
                    if !text.is_empty() {
                        message_count = message_count.saturating_add(1);
                        set_first_string(&mut first_user, Some(title_from_text(&text)));
                        set_first_i64(&mut started, timestamp);
                        set_last_i64(&mut updated, timestamp);
                    }
                }
                Some("assistant") => {
                    message_count = message_count.saturating_add(1);
                    set_first_i64(&mut started, timestamp);
                    set_last_i64(&mut updated, timestamp);
                    set_first_string(&mut model, string_field(&value, "model"));
                }
                _ => {}
            },
            _ => {}
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::CodeBuddy,
        external_id: id,
        title: custom.or(ai).or(topic).or(first_user),
        workspace_root: workspace,
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_codebuddy_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "timestamp");
        match kind {
            "message" => match value.get("role").and_then(Value::as_str) {
                Some("user") => {
                    if let Some(entry) =
                        user_entry(codebuddy_record_text(&value, "input_text"), timestamp)
                    {
                        timeline.push(entry);
                    }
                }
                Some("assistant") => {
                    if let Some(entry) =
                        agent_entry(codebuddy_record_text(&value, "output_text"), timestamp)
                    {
                        timeline.push(entry);
                    }
                }
                _ => {}
            },
            "reasoning" => {
                let reasoning_text = codebuddy_record_text(&value, "reasoning_text");
                let reasoning_text = if reasoning_text.is_empty() {
                    string_field(&value, "text").unwrap_or_default()
                } else {
                    reasoning_text
                };
                if let Some(entry) = reasoning_entry(reasoning_text, timestamp) {
                    timeline.push(entry);
                }
            }
            "function_call" => timeline.push(tool_entry(
                string_field(&value, "callId").or_else(|| string_field(&value, "id")),
                string_field(&value, "name").or_else(|| {
                    value
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                }),
                json_preview(value.get("arguments").or_else(|| value.get("input"))),
                None,
                false,
                timestamp,
            )),
            "function_call_result" => timeline.push(tool_entry(
                string_field(&value, "callId").or_else(|| string_field(&value, "id")),
                Some("tool result".to_string()),
                None,
                json_preview(value.get("output").or_else(|| value.get("result"))),
                bool_field(&value, "isError"),
                timestamp,
            )),
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Kimi Code
// ---------------------------------------------------------------------------

fn scan_kimi(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let sessions = root_child(&root.root, "sessions");
    let work_dirs = direct_subdirs(&sessions);
    let index = load_kimi_work_dirs(&sessions);
    for bucket in work_dirs {
        for session_dir in direct_subdirs(&bucket) {
            let Some(session_id) = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            let wire = session_dir.join("agents").join("main").join("wire.jsonl");
            if !wire.is_file() {
                continue;
            }
            let cwd = index.get(&session_id).cloned();
            let parsed = parse_kimi_summary(&session_dir, &session_id, cwd);
            append_summary(
                &mut batch,
                LocalHistorySource::Kimi,
                parsed,
                LocalHistoryLocator::Transcript(wire),
            );
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    batch
}

fn load_kimi_work_dirs(sessions: &Path) -> HashMap<String, String> {
    let mut index = HashMap::new();
    let Some(home) = sessions.parent() else {
        return index;
    };
    let index_path = home.join("session_index.jsonl");
    let _ = for_each_jsonl(&index_path, |value| {
        if let (Some(id), Some(work_dir)) = (
            string_field(&value, "sessionId"),
            string_field(&value, "workDir"),
        ) {
            index.insert(id, work_dir);
        }
    });
    index
}

fn kimi_event_object(value: &Value) -> &Value {
    value.get("event").unwrap_or(value)
}

fn kimi_prompt_text(value: &Value) -> String {
    text_string_or_parts(value.pointer("/input"))
}

fn parse_kimi_summary(
    session_dir: &Path,
    session_id: &str,
    workspace: Option<String>,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let wire = session_dir.join("agents").join("main").join("wire.jsonl");
    let mut started = None;
    let mut updated = None;
    let mut first_user = None;
    let mut title = None;
    let mut model = None;
    let mut model_alias = None;
    let mut count = 0u32;
    for_each_jsonl(&wire, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "time");
        match kind {
            "config.update" => {
                set_first_string(&mut model_alias, string_field(&value, "modelAlias"));
            }
            "turn.prompt" => {
                let text = kimi_prompt_text(&value);
                if !text.is_empty() {
                    count = count.saturating_add(1);
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                    set_first_i64(&mut started, timestamp);
                    set_last_i64(&mut updated, timestamp);
                }
            }
            "context.append_loop_event" => {
                let event = kimi_event_object(&value);
                match event.get("type").and_then(Value::as_str) {
                    Some("content.part") => {
                        let part = event.get("part").unwrap_or(event);
                        if part.get("type").and_then(Value::as_str) == Some("text")
                            && !string_field(part, "text").is_none_or(|text| text.is_empty())
                        {
                            count = count.saturating_add(1);
                            set_first_i64(&mut started, timestamp);
                            set_last_i64(&mut updated, timestamp);
                        }
                    }
                    Some("session.title") => title = string_field(event, "title").or(title.take()),
                    Some("request.header") => model = string_field(event, "model").or(model.take()),
                    _ => {}
                }
            }
            "session.title" => title = string_field(&value, "title").or(title.take()),
            "request.header" => model = string_field(&value, "model").or(model.take()),
            _ => {}
        }
    })?;
    let title = read_kimi_state_title(session_dir).or(title).or(first_user);
    let model = read_kimi_session_log_model(session_dir)
        .or(model)
        .or(model_alias);
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Kimi,
        external_id: session_id.to_string(),
        title,
        workspace_root: workspace,
        source_path: &wire,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count: count,
        model,
    }))
}

fn read_kimi_state_title(session_dir: &Path) -> Option<String> {
    let value = json_file(&session_dir.join("state.json")).ok()?;
    string_field(&value, "title").filter(|title| title != "New Session")
}

fn extract_kimi_log_model_from_line(line: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(line).ok()?;
    if !text.contains("llm config") {
        return None;
    }
    text.split_whitespace()
        .find_map(|token| token.strip_prefix("model=").map(str::trim))
        .filter(|model| !model.is_empty())
        .map(ToOwned::to_owned)
}

fn scan_kimi_log_model_bounded<R: BufRead>(
    mut reader: R,
    max_scan_bytes: usize,
    max_line_bytes: usize,
) -> Option<String> {
    let mut line_buf = Vec::new();
    let mut discarding = false;
    let mut scanned_bytes = 0usize;

    while scanned_bytes < max_scan_bytes {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        if available.is_empty() {
            if !discarding && !line_buf.is_empty() {
                if line_buf.last() == Some(&b'\r') {
                    line_buf.pop();
                }
                return extract_kimi_log_model_from_line(&line_buf);
            }
            return None;
        }

        let remaining_budget = max_scan_bytes - scanned_bytes;
        let window_len = available.len().min(remaining_budget);
        let window = &available[..window_len];
        let mut offset = 0usize;
        let mut found_model = None;

        while offset < window.len() {
            let remaining = &window[offset..];
            let (chunk, found_newline) = match remaining.iter().position(|&byte| byte == b'\n') {
                Some(pos) => (&remaining[..pos], true),
                None => (remaining, false),
            };
            let advance = if found_newline {
                chunk.len() + 1
            } else {
                chunk.len()
            };

            if !discarding {
                let content = if found_newline && chunk.ends_with(b"\r") {
                    &chunk[..chunk.len() - 1]
                } else {
                    chunk
                };
                if line_buf.len().saturating_add(content.len()) > max_line_bytes {
                    discarding = true;
                    line_buf.clear();
                } else {
                    line_buf.extend_from_slice(content);
                }
            }

            if found_newline {
                if !discarding && !line_buf.is_empty() {
                    if line_buf.last() == Some(&b'\r') {
                        line_buf.pop();
                    }
                    if let Some(model) = extract_kimi_log_model_from_line(&line_buf) {
                        found_model = Some(model);
                        offset += advance;
                        break;
                    }
                }
                line_buf.clear();
                discarding = false;
            }

            offset += advance;
        }

        scanned_bytes = scanned_bytes.saturating_add(offset);
        reader.consume(offset);

        if found_model.is_some() {
            return found_model;
        }
    }

    None
}

fn read_kimi_session_log_model(session_dir: &Path) -> Option<String> {
    let log_path = session_dir.join("logs").join("kimi-code.log");
    let (file, _) = open_regular_file_nonblocking(&log_path, false).ok()?;
    scan_kimi_log_model_bounded(
        BufReader::new(file),
        MAX_KIMI_LOG_SCAN_BYTES,
        MAX_KIMI_LOG_LINE_BYTES,
    )
}

fn parse_kimi_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "time");
        match kind {
            "turn.prompt" => {
                if let Some(entry) = user_entry(kimi_prompt_text(&value), timestamp) {
                    timeline.push(entry);
                }
            }
            "context.append_loop_event" => {
                let event = kimi_event_object(&value);
                match event.get("type").and_then(Value::as_str) {
                    Some("content.part") => {
                        let part = event.get("part").unwrap_or(event);
                        match part.get("type").and_then(Value::as_str) {
                            Some("text") => {
                                if let Some(entry) = agent_entry(
                                    string_field(part, "text").unwrap_or_default(),
                                    timestamp,
                                ) {
                                    timeline.push(entry);
                                }
                            }
                            Some("think") => {
                                if let Some(entry) = reasoning_entry(
                                    string_field(part, "think").unwrap_or_default(),
                                    timestamp,
                                ) {
                                    timeline.push(entry);
                                }
                            }
                            _ => {}
                        }
                    }
                    Some("tool.call") => timeline.push(tool_entry(
                        string_field(event, "toolCallId"),
                        string_field(event, "name"),
                        json_preview(event.get("args")),
                        None,
                        false,
                        timestamp,
                    )),
                    Some("tool.result") => timeline.push(tool_entry(
                        string_field(event, "toolCallId"),
                        Some("tool result".to_string()),
                        None,
                        json_preview(event.pointer("/result/output")),
                        event
                            .pointer("/result/isError")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        timestamp,
                    )),
                    _ => {}
                }
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Pi coding agent
// ---------------------------------------------------------------------------

fn scan_pi(root: &LocalHistorySourceRoot) -> ScanBatch {
    scan_pi_with_source(root, LocalHistorySource::Pi)
}

fn scan_pi_with_source(root: &LocalHistorySourceRoot, source: LocalHistorySource) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let mut paths = Vec::new();
    collect_jsonl_files(&root.root, 0, 6, &mut paths);
    for path in paths.into_iter().take(MAX_SESSIONS_PER_SOURCE) {
        let parsed = cached_file_summary(source, &path, || parse_pi_summary_for(&path, source));
        append_summary(
            &mut batch,
            source,
            parsed,
            LocalHistoryLocator::Transcript(path),
        );
    }
    batch
}

fn collect_jsonl_files(directory: &Path, depth: usize, max_depth: usize, out: &mut Vec<PathBuf>) {
    if depth > max_depth || out.len() >= MAX_SESSIONS_PER_SOURCE {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_files(&path, depth + 1, max_depth, out);
        } else if path.is_file() && is_jsonl(&path) {
            out.push(path);
        }
    }
}

fn pi_message_text(message: &Value) -> String {
    text_string_or_parts(message.get("content"))
}

fn parse_pi_summary(path: &Path) -> Result<Option<LocalHistorySessionSummary>, String> {
    parse_pi_summary_for(path, LocalHistorySource::Pi)
}

fn parse_pi_summary_for(
    path: &Path,
    source: LocalHistorySource,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let mut id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut workspace = None;
    let mut title = None;
    let mut first_user = None;
    let mut model = None;
    let mut started = None;
    let mut updated = None;
    let mut count = 0u32;
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "timestamp");
        match kind {
            "session" => {
                id = string_field(&value, "id").unwrap_or(id.clone());
                set_first_string(&mut workspace, string_field(&value, "cwd"));
                set_first_i64(&mut started, timestamp);
                set_last_i64(&mut updated, timestamp);
            }
            "session_info" => title = string_field(&value, "name").or(title.take()),
            "model_change" => {
                model = string_field(&value, "modelId")
                    .or_else(|| string_field(&value, "model"))
                    .or(model.take());
            }
            "message" => {
                // Pi wraps `{message: {role, content}}`; OMP v2 can emit flat
                // `{type: "message", role, content}` records as well.
                let message = value.get("message").unwrap_or(&value);
                match message.get("role").and_then(Value::as_str) {
                    Some("user") | Some("assistant") => {
                        let text = pi_message_text(message);
                        if !text.is_empty() || message.get("content").is_some() {
                            count = count.saturating_add(1);
                            set_first_i64(&mut started, timestamp);
                            set_last_i64(&mut updated, timestamp);
                            if message.get("role").and_then(Value::as_str) == Some("user")
                                && !text.is_empty()
                            {
                                set_first_string(&mut first_user, Some(title_from_text(&text)));
                            }
                        }
                    }
                    _ => {}
                }
                set_first_string(&mut model, string_field(message, "model"));
            }
            _ => {}
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source,
        external_id: id,
        title: title.or(first_user),
        workspace_root: workspace,
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count: count,
        model,
    }))
}

fn parse_pi_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&value, "timestamp");
        match kind {
            "message" => {
                let message = value.get("message").unwrap_or(&value);
                match message.get("role").and_then(Value::as_str) {
                    Some("user") => {
                        if let Some(entry) = user_entry(pi_message_text(message), timestamp) {
                            timeline.push(entry);
                        }
                    }
                    Some("assistant") => {
                        if let Some(entry) = agent_entry(pi_message_text(message), timestamp) {
                            timeline.push(entry);
                        }
                        for part in message
                            .get("content")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            match part.get("type").and_then(Value::as_str) {
                                Some("thinking") => {
                                    if let Some(entry) = reasoning_entry(
                                        string_field(part, "text").unwrap_or_default(),
                                        timestamp,
                                    ) {
                                        timeline.push(entry);
                                    }
                                }
                                Some("toolCall") => timeline.push(tool_entry(
                                    string_field(part, "id")
                                        .or_else(|| string_field(part, "toolCallId")),
                                    string_field(part, "name"),
                                    json_preview(
                                        part.get("arguments").or_else(|| part.get("input")),
                                    ),
                                    None,
                                    false,
                                    timestamp,
                                )),
                                _ => {}
                            }
                        }
                    }
                    Some("toolResult") => timeline.push(tool_entry(
                        string_field(message, "toolCallId"),
                        string_field(message, "toolName")
                            .or_else(|| Some("tool result".to_string())),
                        None,
                        json_preview(message.get("content")),
                        bool_field(message, "isError"),
                        timestamp,
                    )),
                    _ => {}
                }
            }
            "bashExecution" => {
                timeline.push(tool_entry(
                    string_field(&value, "id"),
                    Some("bash".to_string()),
                    string_field(&value, "command"),
                    string_field(&value, "output"),
                    value
                        .get("exitCode")
                        .and_then(Value::as_i64)
                        .is_some_and(|code| code != 0),
                    timestamp,
                ));
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Grok
// ---------------------------------------------------------------------------

fn scan_grok(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let sessions = root_child(&root.root, "sessions");
    for group in direct_subdirs(&sessions) {
        for session_dir in direct_subdirs(&group) {
            let summary_file = session_dir.join("summary.json");
            let updates = session_dir.join("updates.jsonl");
            if !summary_file.is_file() || !updates.is_file() {
                continue;
            }
            let Some(id) = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            let parsed = parse_grok_summary(&session_dir, &id);
            append_summary(
                &mut batch,
                LocalHistorySource::Grok,
                parsed,
                LocalHistoryLocator::Transcript(updates),
            );
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    batch
}

fn grok_meta(session_dir: &Path) -> Option<Value> {
    json_file(&session_dir.join("summary.json")).ok()
}

fn grok_update_value(value: &Value) -> Option<&Value> {
    value
        .pointer("/params/update")
        .or_else(|| value.get("update"))
}

fn grok_update_kind(value: &Value) -> Option<&str> {
    grok_update_value(value)
        .and_then(|update| update.get("sessionUpdate"))
        .and_then(Value::as_str)
}

fn grok_update_text(value: &Value) -> String {
    grok_update_value(value)
        .and_then(|update| update.pointer("/content/text"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn parse_grok_summary(
    session_dir: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let meta =
        grok_meta(session_dir).ok_or_else(|| "summary metadata is unreadable".to_string())?;
    if string_field(&meta, "session_kind").as_deref() == Some("subagent") {
        return Ok(None);
    }
    let mut title =
        string_field(&meta, "generated_title").or_else(|| string_field(&meta, "session_summary"));
    let mut workspace = meta
        .pointer("/info/cwd")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let mut model = string_field(&meta, "current_model_id");
    let mut started = field_timestamp(&meta, "created_at");
    let mut updated = field_timestamp(&meta, "updated_at");
    let mut first_user = None;
    let mut count = 0u32;
    for_each_jsonl(&session_dir.join("updates.jsonl"), |value| {
        let kind = grok_update_kind(&value).unwrap_or_default();
        let timestamp = field_timestamp(&value, "timestamp");
        match kind {
            "user_message_chunk" => {
                let text = grok_update_text(&value);
                let hidden = grok_update_value(&value)
                    .and_then(|update| update.pointer("/_meta/hideFromScrollback"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !hidden && !text.is_empty() {
                    count = count.saturating_add(1);
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                    set_first_i64(&mut started, timestamp);
                    set_last_i64(&mut updated, timestamp);
                }
            }
            "agent_message_chunk" => {
                if !grok_update_text(&value).is_empty() {
                    count = count.saturating_add(1);
                    set_first_i64(&mut started, timestamp);
                    set_last_i64(&mut updated, timestamp);
                }
            }
            "tool_call" | "tool_call_update" => {
                set_first_i64(&mut started, timestamp);
                set_last_i64(&mut updated, timestamp);
            }
            _ => {}
        }
        if model.is_none() {
            set_first_string(
                &mut model,
                grok_update_value(&value)
                    .and_then(|update| update.pointer("/_meta/modelId"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            );
        }
        if workspace.is_none() {
            set_first_string(
                &mut workspace,
                grok_update_value(&value)
                    .and_then(|update| update.get("cwd"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            );
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Grok,
        external_id: session_id.to_string(),
        title: title.take().or(first_user),
        workspace_root: workspace,
        source_path: &session_dir.join("updates.jsonl"),
        started_at_ms: started,
        updated_at_ms: updated,
        message_count: count,
        model,
    }))
}

fn parse_grok_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let kind = grok_update_kind(&value).unwrap_or_default();
        let update = grok_update_value(&value);
        let timestamp = field_timestamp(&value, "timestamp");
        match kind {
            "user_message_chunk" => {
                let hidden = update
                    .and_then(|update| update.pointer("/_meta/hideFromScrollback"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !hidden && let Some(entry) = user_entry(grok_update_text(&value), timestamp) {
                    timeline.push(entry);
                }
            }
            "agent_message_chunk" => {
                if let Some(entry) = agent_entry(grok_update_text(&value), timestamp) {
                    timeline.push(entry);
                }
            }
            "agent_thought_chunk" => {
                if let Some(entry) = reasoning_entry(grok_update_text(&value), timestamp) {
                    timeline.push(entry);
                }
            }
            "tool_call" => {
                if let Some(update) = update {
                    timeline.push(tool_entry(
                        string_field(update, "toolCallId"),
                        string_field(update, "title").or_else(|| {
                            update
                                .pointer("/_meta/x.ai/tool/name")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned)
                        }),
                        json_preview(update.get("rawInput")),
                        None,
                        false,
                        timestamp,
                    ));
                }
            }
            "tool_call_update" => {
                if let Some(update) = update {
                    let status = string_field(update, "status");
                    let output = update_tool_output(update);
                    timeline.push(tool_entry(
                        string_field(update, "toolCallId"),
                        string_field(update, "title").or_else(|| Some("tool result".to_string())),
                        None,
                        output,
                        status
                            .as_deref()
                            .is_some_and(|status| matches!(status, "failed" | "error")),
                        timestamp,
                    ));
                }
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

fn update_tool_output(update: &Value) -> Option<String> {
    if let Some(raw) = update.get("rawOutput") {
        return json_preview(Some(raw));
    }
    update
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.pointer("/content/text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|text| !text.trim().is_empty())
}

// ---------------------------------------------------------------------------
// DeepSeek Harness
// ---------------------------------------------------------------------------

fn scan_deepseek(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let attachments_root = deepseek_attachments_root_for_scan(&root.root);
    for bucket in direct_subdirs(&root.root) {
        for session_dir in direct_subdirs(&bucket) {
            let plain = session_dir.join("session.jsonl");
            let compressed = session_dir.join("session.jsonl.zstd");
            let path = if compressed.is_file() {
                compressed
            } else if plain.is_file() {
                plain
            } else {
                continue;
            };
            let Some(id) = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            let parsed = parse_deepseek_summary(&path, &id);
            append_summary(
                &mut batch,
                LocalHistorySource::DeepSeek,
                parsed,
                LocalHistoryLocator::DeepSeek {
                    session_dir,
                    attachments_root: attachments_root.clone(),
                },
            );
        }
    }
    batch
}

/// Resolve the attachment store for a scan root. Production DeepSeek moves
/// its logs with `DEEPSEEK_ACP_SESSIONS_ROOT` but keeps attachments below
/// `DSH_HOME`; test and caller-supplied roots are self-contained fixtures and
/// therefore keep their attachment objects beside the supplied sessions root.
fn deepseek_attachments_root_for_scan(sessions_root: &Path) -> PathBuf {
    let configured_sessions_root = resolve_deepseek_sessions_root_from(
        std::env::var_os("DEEPSEEK_ACP_SESSIONS_ROOT"),
        std::env::var_os("DSH_HOME"),
        dirs::home_dir(),
    );
    if sessions_root == configured_sessions_root {
        resolve_dsh_home_from(std::env::var_os("DSH_HOME"), dirs::home_dir())
            .join("attachments")
            .join("v1")
    } else {
        sessions_root.join("attachments").join("v1")
    }
}

fn deepseek_is_user(value: &Value) -> bool {
    value.pointer("/data/source/kind").and_then(Value::as_str) == Some("user")
        || value.pointer("/data/source").and_then(Value::as_str) == Some("user")
}

fn deepseek_user_content_from_event(
    event: &Value,
    attachments: Option<&Path>,
) -> (String, Vec<MessageAttachment>) {
    let content = event
        .pointer("/data/content")
        .or_else(|| event.pointer("/data/message/content"));
    deepseek_user_content(content, attachments)
}

fn parse_deepseek_event_line(line: &[u8]) -> Option<Value> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        return None;
    }
    match std::str::from_utf8(line) {
        Ok(text) => serde_json::from_str::<Value>(text).ok(),
        Err(_) => {
            let text = String::from_utf8_lossy(line);
            serde_json::from_str::<Value>(&text).ok()
        }
    }
}

fn read_deepseek_events_bounded<R: Read>(
    mut reader: R,
    allow_torn_tail: bool,
    max_total_bytes: usize,
    max_line_bytes: usize,
) -> Result<Vec<Value>, String> {
    const READ_CHUNK_BYTES: usize = 32 * 1024;
    const RETAINED_BUF_CAP: usize = 64 * 1024;

    let mut chunk = vec![0u8; READ_CHUNK_BYTES];
    let mut line_buf = Vec::new();
    let mut events = Vec::new();
    let mut total_bytes = 0usize;
    let mut discarding = false;
    let mut hit_budget = false;

    loop {
        let remaining_budget = max_total_bytes.saturating_sub(total_bytes);
        if remaining_budget == 0 {
            hit_budget = true;
            break;
        }
        let to_read = remaining_budget.min(chunk.len());
        let read = match reader.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                if allow_torn_tail && total_bytes > 0 {
                    // A torn tail frame corrupts the last partial line it
                    // touches; keep only the lines the decoder completed
                    // before the error.
                    return Ok(events);
                }
                return Err(error.to_string());
            }
        };
        total_bytes = total_bytes.saturating_add(read);

        let mut offset = 0usize;
        while offset < read {
            let slice = &chunk[offset..read];
            let (part, found_newline) = match slice.iter().position(|&byte| byte == b'\n') {
                Some(pos) => (&slice[..pos], true),
                None => (slice, false),
            };
            let advance = if found_newline {
                part.len() + 1
            } else {
                part.len()
            };

            if !discarding {
                let content = if found_newline {
                    part.strip_suffix(b"\r").unwrap_or(part)
                } else {
                    part
                };
                if line_buf.len().saturating_add(content.len()) > max_line_bytes {
                    discarding = true;
                    line_buf.clear();
                    if line_buf.capacity() > RETAINED_BUF_CAP {
                        line_buf.shrink_to(RETAINED_BUF_CAP);
                    }
                } else {
                    line_buf.extend_from_slice(content);
                }
            }

            if found_newline {
                if !discarding && let Some(value) = parse_deepseek_event_line(&line_buf) {
                    events.push(value);
                }
                line_buf.clear();
                if line_buf.capacity() > RETAINED_BUF_CAP {
                    line_buf.shrink_to(RETAINED_BUF_CAP);
                }
                discarding = false;
            }

            offset += advance;
        }
    }

    if !hit_budget
        && !discarding
        && let Some(value) = parse_deepseek_event_line(&line_buf)
    {
        events.push(value);
    }

    Ok(events)
}

fn deepseek_events(path: &Path) -> Result<Vec<Value>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("deepseek events path is not a regular file".to_string());
    }
    if path.extension().and_then(|extension| extension.to_str()) == Some("zstd") {
        let mut decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
            .map_err(|error| error.to_string())?;
        decoder
            .window_log_max(DEEPSEEK_ZSTD_WINDOW_LOG_MAX)
            .map_err(|error| error.to_string())?;
        read_deepseek_events_bounded(
            decoder,
            true,
            MAX_DEEPSEEK_EVENTS_BYTES,
            MAX_JSONL_LINE_BYTES,
        )
    } else {
        read_deepseek_events_bounded(
            BufReader::new(file),
            false,
            MAX_DEEPSEEK_EVENTS_BYTES,
            MAX_JSONL_LINE_BYTES,
        )
    }
}

fn deepseek_image_attachment(
    item: &Value,
    attachments: Option<&Path>,
) -> Option<MessageAttachment> {
    let attachment = item.get("attachment").unwrap_or(item);
    let mime = string_field(attachment, "mediaType");
    let name = string_field(attachment, "name");
    let label = name
        .clone()
        .or_else(|| mime.clone())
        .unwrap_or_else(|| "image".to_string());
    let mut uri = None;
    if let (Some(root), Some(id), Some(mime)) = (
        attachments,
        string_field(attachment, "attachmentId"),
        mime.as_deref(),
    ) && let Some(hex) = id
        .strip_prefix("sha256:")
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        let object = root.join("objects").join(&hex[..2]).join(hex);
        if let Ok(bytes) =
            read_regular_file_bytes_bounded(&object, MAX_DEEPSEEK_ATTACHMENT_BYTES, false)
            && !bytes.is_empty()
        {
            use base64::{Engine as _, engine::general_purpose::STANDARD};
            uri = Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
        }
    }
    Some(MessageAttachment {
        label,
        mime_type: mime,
        uri,
        inline_text_offset: None,
    })
}

fn deepseek_user_content(
    content: Option<&Value>,
    attachments: Option<&Path>,
) -> (String, Vec<MessageAttachment>) {
    let mut text = String::new();
    let mut images = Vec::new();
    if let Some(items) = content.and_then(Value::as_array) {
        for item in items {
            match item.get("type").and_then(Value::as_str).unwrap_or_default() {
                "text" => {
                    if let Some(value) = item.get("text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(value);
                    }
                }
                "image" => {
                    if let Some(image) = deepseek_image_attachment(item, attachments) {
                        images.push(image);
                    }
                }
                _ => {}
            }
        }
    } else {
        text = text_string_or_parts(content);
    }
    (text.trim().to_string(), images)
}

fn deepseek_assistant_has_text(event: &Value) -> bool {
    event
        .pointer("/data/message/content")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block.get("type").and_then(Value::as_str) == Some("text")
                    && string_field(block, "text").is_some()
            })
        })
}

fn deepseek_tool_result(value: &Value) -> (Option<String>, Option<String>, bool) {
    let data = value.get("data").unwrap_or(value);
    let result = data
        .pointer("/message/content")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find(|item| {
                matches!(
                    item.get("type").and_then(Value::as_str),
                    Some("tool-result") | Some("tool_result")
                )
            })
        });
    let output = result
        .and_then(|item| item.get("content"))
        .map(|value| text_string_or_parts(Some(value)))
        .or_else(|| {
            data.get("output")
                .map(|value| text_string_or_parts(Some(value)))
        })
        .filter(|text| !text.trim().is_empty());
    let id = result
        .and_then(|item| string_field(item, "toolCallId"))
        .or_else(|| {
            data.pointer("/message/source/callId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .or_else(|| string_field(data, "toolCallId"));
    let failed = result
        .and_then(|item| item.get("isError").and_then(Value::as_bool))
        .unwrap_or(false)
        || data.get("error").is_some_and(|error| !error.is_null());
    (id, output, failed)
}

fn parse_deepseek_summary(
    path: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let events = deepseek_events(path)?;
    let mut workspace = None;
    let mut model = None;
    let mut title = None;
    let mut first_user = None;
    let mut started = None;
    let mut updated = None;
    let mut count = 0u32;
    let mut delegation_depth = 0u64;
    for event in &events {
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(event, "time");
        if kind == "session" {
            set_last_string(&mut workspace, string_field(event, "cwd"));
            delegation_depth = event
                .get("delegationDepth")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            set_first_i64(&mut started, timestamp);
            continue;
        }
        if kind == "session/title" {
            title = string_field(event, "title").or(title.take());
            continue;
        }
        if kind == "request/header" {
            model = event
                .pointer("/data/header/config/model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
                .or(model.take());
            continue;
        }
        if kind != "user/message" && kind != "assistant/message" {
            continue;
        }
        if kind == "user/message" && !deepseek_is_user(event) {
            continue;
        }
        let (text, images) = deepseek_user_content_from_event(event, None);
        let has_content = !text.is_empty() || !images.is_empty();
        if !has_content {
            continue;
        }
        if kind == "user/message" && has_content {
            count = count.saturating_add(1);
            if !text.is_empty() {
                set_first_string(&mut first_user, Some(title_from_text(&text)));
            }
        } else if kind == "assistant/message" && deepseek_assistant_has_text(event) {
            count = count.saturating_add(1);
        }
        set_first_i64(&mut started, timestamp);
        set_last_i64(&mut updated, timestamp);
        set_first_string(
            &mut model,
            event
                .pointer("/data/message/source/model")
                .or_else(|| event.pointer("/data/message/model"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
        );
    }
    if delegation_depth > 0 {
        return Ok(None);
    }
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::DeepSeek,
        external_id: session_id.to_string(),
        title: title.or(first_user),
        workspace_root: workspace,
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count: count,
        model,
    }))
}

fn parse_deepseek_timeline(
    session_dir: &Path,
    attachments_root: &Path,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let path = if session_dir.join("session.jsonl.zstd").is_file() {
        session_dir.join("session.jsonl.zstd")
    } else {
        session_dir.join("session.jsonl")
    };
    let events = deepseek_events(&path).map_err(local_history_read_error)?;
    let mut timeline = Vec::new();
    for event in events {
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let timestamp = field_timestamp(&event, "time");
        match kind {
            "user/message" if deepseek_is_user(&event) => {
                let (text, images) =
                    deepseek_user_content_from_event(&event, Some(attachments_root));
                if let Some(entry) = user_entry_with_attachments(text, images, timestamp) {
                    timeline.push(entry);
                }
            }
            "assistant/message" => {
                let Some(blocks) = event
                    .pointer("/data/message/content")
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for block in blocks {
                    match block
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                    {
                        "text" => {
                            if let Some(entry) = agent_entry(
                                string_field(block, "text").unwrap_or_default(),
                                timestamp,
                            ) {
                                timeline.push(entry);
                            }
                        }
                        "reasoning" => {
                            if let Some(entry) = reasoning_entry(
                                string_field(block, "text").unwrap_or_default(),
                                timestamp,
                            ) {
                                timeline.push(entry);
                            }
                        }
                        "tool-call" | "tool_call" => timeline.push(tool_entry(
                            string_field(block, "id"),
                            string_field(block, "name"),
                            block
                                .get("arguments")
                                .and_then(|value| value.as_str())
                                .map(ToOwned::to_owned)
                                .or_else(|| json_preview(block.get("arguments"))),
                            None,
                            false,
                            timestamp,
                        )),
                        _ => {}
                    }
                }
            }
            "tool/result" => {
                let (id, output, failed) = deepseek_tool_result(&event);
                timeline.push(tool_entry(
                    id,
                    Some("tool result".to_string()),
                    None,
                    output,
                    failed,
                    timestamp,
                ));
            }
            "compaction/end" => {
                let id = event
                    .pointer("/data/compactionId")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                timeline.push(tool_entry(
                    id,
                    Some("context_compaction".to_string()),
                    None,
                    None,
                    event
                        .pointer("/data/error")
                        .is_some_and(|error| !error.is_null()),
                    timestamp,
                ));
            }
            _ => {}
        }
    }
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// ZCode (SQLite)
// ---------------------------------------------------------------------------

fn scan_zcode(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let database = if root.root.is_file() {
        root.root.clone()
    } else {
        root.root.join("cli").join("db").join("db.sqlite")
    };
    let Ok(connection) = open_readonly(&database) else {
        return batch;
    };
    let Ok(mut statement) = connection.prepare(&format!(
        "{ZCODE_SESSION_QUERY} ORDER BY s.time_created DESC"
    )) else {
        return batch;
    };
    let Ok(rows) = statement.query_map([], zcode_session_row) else {
        return batch;
    };
    for row in rows.flatten().take(MAX_SESSIONS_PER_SOURCE) {
        let (id, directory, title, created, updated, count, model, parent_id) = row;
        // Child rows represent delegated work and are not root import choices.
        if parent_id
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || count <= 0
        {
            continue;
        }
        let Some(summary) = build_summary(SummaryCandidate {
            source: LocalHistorySource::Zcode,
            external_id: id.clone(),
            title,
            workspace_root: directory,
            source_path: &database,
            started_at_ms: Some(timestamp_number_to_ms(created)),
            updated_at_ms: Some(timestamp_number_to_ms(updated)),
            message_count: count.min(u32::MAX as i64) as u32,
            model,
        }) else {
            continue;
        };
        batch.found.push(FoundSession {
            summary,
            locator: LocalHistoryLocator::Zcode {
                database: database.clone(),
                session_id: id,
            },
        });
    }
    batch
}

const ZCODE_SESSION_QUERY: &str = r#"
    SELECT
        s.id,
        s.directory,
        s.title,
        s.time_created,
        s.time_updated,
        COALESCE((SELECT COUNT(*) FROM message m WHERE m.session_id = s.id), 0),
        (SELECT json_extract(m2.data, '$.modelID')
           FROM message m2
          WHERE m2.session_id = s.id
            AND json_extract(m2.data, '$.role') = 'assistant'
          ORDER BY m2.time_created DESC LIMIT 1),
        s.parent_id
      FROM session s
"#;

fn zcode_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ZcodeSessionRecord> {
    Ok((
        row.get::<_, String>(0)?,
        row.get::<_, Option<String>>(1)?,
        row.get::<_, Option<String>>(2)?,
        row.get::<_, i64>(3)?,
        row.get::<_, i64>(4)?,
        row.get::<_, i64>(5)?,
        row.get::<_, Option<String>>(6)?,
        row.get::<_, Option<String>>(7)?,
    ))
}

type ZcodeSessionRecord = (
    String,
    Option<String>,
    Option<String>,
    i64,
    i64,
    i64,
    Option<String>,
    Option<String>,
);

fn parse_zcode_summary(
    database: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let connection = open_readonly(database).map_err(|error| error.to_string())?;
    let query = format!("{ZCODE_SESSION_QUERY} WHERE s.id = ?1 LIMIT 1");
    let row = connection
        .query_row(&query, params![session_id], zcode_session_row)
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((id, directory, title, created, updated, count, model, parent_id)) = row else {
        return Ok(None);
    };
    if parent_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Ok(None);
    }
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Zcode,
        external_id: id,
        title,
        workspace_root: directory,
        source_path: database,
        started_at_ms: Some(timestamp_number_to_ms(created)),
        updated_at_ms: Some(timestamp_number_to_ms(updated)),
        message_count: count.max(0).min(u32::MAX as i64) as u32,
        model,
    }))
}

fn parse_zcode_timeline(
    database: &Path,
    session_id: &str,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let connection = open_readonly(database).map_err(|error| {
        VibexError::storage(
            "local_history_database_unreadable",
            "failed to open local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let mut statement = connection
        .prepare(
            "SELECT m.data, p.data, p.time_created
               FROM part p
               JOIN message m ON m.id = p.message_id
              WHERE p.session_id = ?1
              ORDER BY p.time_created ASC, p.sequence ASC, p.id ASC",
        )
        .map_err(|error| {
            VibexError::storage(
                "local_history_timeline_query_failed",
                "failed to query local history database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let rows = statement
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|error| {
            VibexError::storage(
                "local_history_timeline_query_failed",
                "failed to query local history database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let mut timeline = Vec::new();
    for row in rows.flatten() {
        let Ok(message) = serde_json::from_str::<Value>(&row.0) else {
            continue;
        };
        let Ok(part) = serde_json::from_str::<Value>(&row.1) else {
            continue;
        };
        let timestamp = Some(timestamp_number_to_ms(row.2));
        let role = message.get("role").and_then(Value::as_str);
        match (role, string_field(&part, "type").as_deref()) {
            (Some("user"), Some("text")) => {
                if let Some(entry) = user_entry(text_string_or_parts(part.get("text")), timestamp) {
                    timeline.push(entry);
                }
            }
            (Some("assistant" | "model"), Some("text")) => {
                if let Some(entry) = agent_entry(text_string_or_parts(part.get("text")), timestamp)
                {
                    timeline.push(entry);
                }
            }
            (Some("assistant" | "model"), Some("reasoning")) => {
                if let Some(entry) =
                    reasoning_entry(text_string_or_parts(part.get("text")), timestamp)
                {
                    timeline.push(entry);
                }
            }
            (Some("assistant" | "model"), Some("tool")) => {
                timeline.push(tool_entry(
                    string_field(&part, "callID"),
                    string_field(&part, "tool"),
                    json_preview(part.pointer("/state/input")),
                    json_preview(part.pointer("/state/output")),
                    part.pointer("/state/status").and_then(Value::as_str) == Some("error"),
                    timestamp,
                ));
            }
            _ => {}
        }
    }
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Cursor
// ---------------------------------------------------------------------------

fn scan_cursor(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let chats = root_child(&root.root, "chats");
    let acp = if root.root.file_name().and_then(|name| name.to_str()) == Some("acp-sessions") {
        root.root.clone()
    } else {
        root.root.join("acp-sessions")
    };
    for group in direct_subdirs(&chats) {
        for session_dir in direct_subdirs(&group) {
            append_cursor_summary(&mut batch, &session_dir);
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    for session_dir in direct_subdirs(&acp) {
        append_cursor_summary(&mut batch, &session_dir);
        if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
            break;
        }
    }
    batch
}

fn append_cursor_summary(batch: &mut ScanBatch, session_dir: &Path) {
    let database = session_dir.join("store.db");
    if !database.is_file() {
        return;
    }
    let Some(id) = session_dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(ToOwned::to_owned)
    else {
        return;
    };
    match parse_cursor_summary(&database, session_dir, &id) {
        Ok(Some(summary)) => batch.found.push(FoundSession {
            summary,
            locator: LocalHistoryLocator::Cursor {
                database,
                session_id: id,
            },
        }),
        Ok(None) => {}
        Err(_) => batch.diagnostics.push(diagnostic(
            LocalHistorySource::Cursor,
            "local_history_database_unreadable",
            "A local history database could not be opened or queried",
        )),
    }
}

fn decode_hex(value: &[u8]) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(value.len() / 2);
    for pair in value.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)? as u8;
        let low = (pair[1] as char).to_digit(16)? as u8;
        out.push((high << 4) | low);
    }
    Some(out)
}

fn encode_hex(value: &[u8]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn cursor_json_bytes(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes)
        .ok()
        .or_else(|| decode_hex(bytes).and_then(|decoded| serde_json::from_slice(&decoded).ok()))
}

fn cursor_open_store(path: &Path) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)
        .or_else(|_| {
            Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
        })
        .map_err(|error| error.to_string())?;
    let _ = connection.busy_timeout(std::time::Duration::from_millis(200));
    connection
        .query_row("SELECT count(*) FROM meta", [], |row| row.get::<_, i64>(0))
        .map_err(|error| error.to_string())?;
    Ok(connection)
}

fn cursor_meta(connection: &Connection) -> Result<Value, String> {
    let raw = connection
        .query_row(
            "SELECT value FROM meta WHERE key = '0' LIMIT 1",
            [],
            |row| {
                row.get_ref(0).map(|value| match value {
                    rusqlite::types::ValueRef::Blob(bytes) => bytes.to_vec(),
                    rusqlite::types::ValueRef::Text(text) => text.to_vec(),
                    _ => Vec::new(),
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "local history metadata row is missing".to_string())?;
    cursor_json_bytes(&raw).ok_or_else(|| "local history metadata is invalid".to_string())
}

fn cursor_blob(connection: &Connection, blob_id: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let encoded = encode_hex(blob_id);
    let bytes = connection
        .query_row(
            "SELECT data FROM blobs WHERE id = ?1 LIMIT 1",
            params![encoded],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if bytes.is_some() {
        return Ok(bytes);
    }
    let Some(as_text) = std::str::from_utf8(blob_id).ok() else {
        return Ok(None);
    };
    connection
        .query_row(
            "SELECT data FROM blobs WHERE id = ?1 LIMIT 1",
            params![as_text],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(|error| error.to_string())
}

#[derive(Default)]
struct CursorExtract {
    events: Vec<CursorEvent>,
    used_tokens: Option<u64>,
    max_tokens: Option<u64>,
    workspace: Option<String>,
    git_branch: Option<String>,
    started_at: Option<i64>,
    first_timestamp: Option<i64>,
    last_timestamp: Option<i64>,
}

enum CursorEvent {
    User {
        text: String,
        timestamp: Option<i64>,
        attachments: Vec<MessageAttachment>,
    },
    Agent {
        text: String,
        timestamp: Option<i64>,
    },
    Reasoning {
        text: String,
        timestamp: Option<i64>,
    },
    Tool {
        id: Option<String>,
        name: Option<String>,
        input: Option<String>,
        output: Option<String>,
        failed: bool,
        timestamp: Option<i64>,
    },
}

fn cursor_sidecar(session_dir: &Path) -> Result<Option<Value>, String> {
    let path = session_dir.join("meta.json");
    if !path.is_file() {
        return Ok(None);
    }
    json_file(&path).map(Some)
}

fn parse_cursor_store(database: &Path) -> Result<(Value, CursorExtract), String> {
    let connection = cursor_open_store(database)?;
    let meta = cursor_meta(&connection)?;
    let mut extract = CursorExtract::default();
    let root_id =
        string_field(&meta, "latestRootBlobId").and_then(|value| decode_hex(value.as_bytes()));
    let Some(root_id) = root_id else {
        return Ok((meta, extract));
    };
    let Some(root) = cursor_blob(&connection, &root_id)? else {
        return Ok((meta, extract));
    };
    let mut turn_index = 0usize;
    for (field, value) in proto::fields(&root) {
        match field {
            8 => {
                let current_turn_index = turn_index;
                turn_index = turn_index.saturating_add(1);
                let Some(turn_id) = value.bytes() else {
                    continue;
                };
                let Some(turn) = cursor_blob(&connection, turn_id)? else {
                    continue;
                };
                if let Some(agent_turn) = proto::first_bytes(&turn, 1) {
                    if let Some(user_id) = proto::first_bytes(&agent_turn, 1) {
                        let message = cursor_blob(&connection, &user_id)?.unwrap_or(user_id);
                        let text = cursor_user_text(&connection, &message).unwrap_or_default();
                        let attachments = cursor_user_images(&connection, &message);
                        if !text.trim().is_empty() || !attachments.is_empty() {
                            extract.events.push(CursorEvent::User {
                                text,
                                timestamp: None,
                                attachments,
                            });
                        }
                    }
                    for step_id in proto::messages(&agent_turn, 2) {
                        let step = cursor_blob(&connection, &step_id)?.unwrap_or(step_id);
                        if let Some(message) = proto::first_bytes(&step, 1)
                            && let Some(text) = proto::first_string(&message, 1)
                                .filter(|text| !text.trim().is_empty())
                        {
                            extract.events.push(CursorEvent::Agent {
                                text,
                                timestamp: None,
                            });
                        }
                        if let Some(message) = proto::first_bytes(&step, 3)
                            && let Some(text) = proto::first_string(&message, 1)
                                .filter(|text| !text.trim().is_empty())
                        {
                            extract.events.push(CursorEvent::Reasoning {
                                text,
                                timestamp: None,
                            });
                        }
                        if let Some(call) = proto::first_bytes(&step, 2) {
                            if extract.workspace.is_none() && cursor_shell_cwd(&call).is_some() {
                                extract.workspace = cursor_shell_cwd(&call);
                            }
                            extract.events.push(cursor_tool_event(&connection, &call));
                        }
                    }
                } else if let Some(shell_turn) = proto::first_bytes(&turn, 2) {
                    let command = proto::first_bytes(&shell_turn, 1)
                        .and_then(|id| cursor_blob(&connection, &id).ok().flatten().or(Some(id)))
                        .and_then(|message| proto::first_string(&message, 1))
                        .unwrap_or_default();
                    if command.trim().is_empty() {
                        continue;
                    }
                    extract.events.push(CursorEvent::User {
                        text: format!("! {command}"),
                        timestamp: None,
                        attachments: Vec::new(),
                    });
                    let (output, failed) = proto::first_bytes(&shell_turn, 2)
                        .and_then(|id| cursor_blob(&connection, &id).ok().flatten().or(Some(id)))
                        .map(|message| {
                            let stdout = proto::first_string(&message, 1);
                            let stderr = proto::first_string(&message, 2);
                            let exit_code = proto::first_u64(&message, 3).unwrap_or(0);
                            (cursor_join_streams(stdout, stderr), exit_code != 0)
                        })
                        .unwrap_or((None, false));
                    extract.events.push(CursorEvent::Tool {
                        id: Some(format!("cursor-shell-{current_turn_index}")),
                        name: Some("shell".to_string()),
                        input: Some(serde_json::json!({"command": command}).to_string()),
                        output,
                        failed,
                        timestamp: None,
                    });
                }
            }
            5 => {
                if let Some(details) = value.bytes() {
                    extract.used_tokens = proto::first_u64(details, 1);
                    extract.max_tokens = proto::first_u64(details, 2);
                }
            }
            9 => {
                if let Some(uri) = value.string().filter(|value| !value.trim().is_empty()) {
                    extract.workspace = Some(vibex_core::decode_file_uri_or_str(uri));
                }
            }
            14 => {
                if let Some(timing) = value.bytes() {
                    let duration = proto::first_u64(timing, 1).unwrap_or(0);
                    let timestamp = proto::first_u64(timing, 2);
                    extract.first_timestamp = extract
                        .first_timestamp
                        .or(timestamp.map(|value| timestamp_number_to_ms(value as i64)));
                    extract.last_timestamp = timestamp
                        .map(|value| timestamp_number_to_ms(value.saturating_add(duration) as i64));
                }
            }
            21 => {
                if let Some(repo) = value.bytes() {
                    extract.workspace = extract.workspace.or_else(|| proto::first_string(repo, 1));
                    extract.git_branch = proto::first_string(repo, 2);
                }
            }
            26 => {
                extract.started_at = value
                    .u64()
                    .map(|value| timestamp_number_to_ms(value as i64))
            }
            _ => {}
        }
    }
    let turn_timestamp = extract.first_timestamp.or(extract.started_at);
    for event in &mut extract.events {
        match event {
            CursorEvent::User { timestamp, .. }
            | CursorEvent::Agent { timestamp, .. }
            | CursorEvent::Reasoning { timestamp, .. }
            | CursorEvent::Tool { timestamp, .. } => *timestamp = turn_timestamp,
        }
    }
    Ok((meta, extract))
}

fn cursor_user_text(connection: &Connection, message: &[u8]) -> Option<String> {
    proto::first_string(message, 1)
        .or_else(|| {
            proto::first_bytes(message, 18)
                .and_then(|id| cursor_blob(connection, &id).ok().flatten())
                .and_then(|bytes| String::from_utf8(bytes).ok())
        })
        .or_else(|| proto::first_string(message, 8))
}

fn cursor_shell_cwd(call: &[u8]) -> Option<String> {
    let shell_call = proto::first_bytes(call, 1)?;
    let args = proto::first_bytes(&shell_call, 1)?;
    proto::first_string(&args, 2).filter(|value| !value.trim().is_empty())
}

fn cursor_user_images(connection: &Connection, message: &[u8]) -> Vec<MessageAttachment> {
    let mut images = Vec::new();
    for attachment in proto::messages(message, 3) {
        let Some(image) = proto::first_bytes(&attachment, 1) else {
            continue;
        };
        let Some(mime) = proto::first_string(&image, 7).filter(|mime| mime.starts_with("image/"))
        else {
            continue;
        };
        let label = proto::first_string(&image, 2).unwrap_or_else(|| "image".to_string());
        let uri = proto::first_bytes(&image, 1)
            .and_then(|id| cursor_blob(connection, &id).ok().flatten())
            .filter(|bytes| !bytes.is_empty())
            .map(|bytes| {
                use base64::{Engine as _, engine::general_purpose::STANDARD};
                format!("data:{mime};base64,{}", STANDARD.encode(bytes))
            });
        images.push(MessageAttachment {
            label,
            mime_type: Some(mime),
            uri,
            inline_text_offset: None,
        });
    }
    images
}

fn cursor_json_object(
    entries: impl IntoIterator<Item = (&'static str, Option<Value>)>,
) -> Option<String> {
    let mut object = Map::new();
    for (key, value) in entries {
        if let Some(value) = value {
            object.insert(key.to_string(), value);
        }
    }
    (!object.is_empty()).then(|| Value::Object(object).to_string())
}

fn cursor_join_streams(stdout: Option<String>, stderr: Option<String>) -> Option<String> {
    let stdout = stdout.unwrap_or_default();
    let stderr = stderr.unwrap_or_default();
    match (stdout.trim(), stderr.trim()) {
        ("", "") => None,
        ("", stderr) => Some(stderr.to_string()),
        (stdout, "") => Some(stdout.to_string()),
        (stdout, stderr) => Some(format!("{stdout}\n{stderr}")),
    }
}

fn cursor_decode_proto_value(bytes: &[u8]) -> Value {
    for (field, value) in proto::fields(bytes) {
        match field {
            1 => return Value::Null,
            2 => {
                if let Some(number) = value.f64().and_then(serde_json::Number::from_f64) {
                    return Value::Number(number);
                }
            }
            3 => {
                if let Some(text) = value.string() {
                    return Value::String(text.to_string());
                }
            }
            4 => {
                if let Some(flag) = value.u64() {
                    return Value::Bool(flag != 0);
                }
            }
            5 => {
                if let Some(structure) = value.bytes() {
                    return cursor_decode_value_map(structure, 1);
                }
            }
            6 => {
                if let Some(items) = value.bytes() {
                    return Value::Array(
                        proto::messages(items, 1)
                            .map(|item| cursor_decode_proto_value(&item))
                            .collect(),
                    );
                }
            }
            _ => {}
        }
    }
    Value::Null
}

fn cursor_decode_value_map(bytes: &[u8], entry_field: u32) -> Value {
    let mut object = Map::new();
    for (field, value) in proto::fields(bytes) {
        if field != entry_field {
            continue;
        }
        let Some(entry) = value.bytes() else { continue };
        let Some(key) = proto::first_string(entry, 1) else {
            continue;
        };
        let value = proto::first_bytes(entry, 2)
            .map(|value| cursor_decode_proto_value(&value))
            .unwrap_or(Value::Null);
        object.insert(key, value);
    }
    Value::Object(object)
}

fn cursor_result_text(result: &[u8]) -> Option<String> {
    proto::first_string(result, 1)
        .or_else(|| proto::first_string(result, 2))
        .or_else(|| proto::first_string(result, 5))
        .or_else(|| proto::first_string(result, 8))
}

fn cursor_tool_event(connection: &Connection, call: &[u8]) -> CursorEvent {
    let id = proto::first_string(call, 57);
    let mut variant = None;
    for (field, value) in proto::fields(call) {
        if field == 57 {
            continue;
        }
        let Some(payload) = value.bytes() else {
            continue;
        };
        variant = Some((field, payload.to_vec()));
        break;
    }
    let Some((field, payload)) = variant else {
        return CursorEvent::Tool {
            id,
            name: None,
            input: None,
            output: None,
            failed: false,
            timestamp: None,
        };
    };
    let mut name = cursor_tool_name(field).unwrap_or("tool").to_string();
    let args = proto::first_bytes(&payload, 1);
    let result = proto::first_bytes(&payload, 2);
    let mut input = None;
    let mut output = None;
    let mut failed = false;
    match field {
        1 => {
            if let Some(args) = args.as_deref() {
                input = cursor_json_object([
                    ("command", proto::first_string(args, 1).map(Value::String)),
                    ("cwd", proto::first_string(args, 2).map(Value::String)),
                    (
                        "description",
                        proto::first_string(args, 15).map(Value::String),
                    ),
                ]);
            }
            if let Some(result) = result.as_deref() {
                for (kind, body) in proto::fields(result) {
                    let Some(body) = body.bytes() else { continue };
                    match kind {
                        1 | 2 => {
                            let interleaved = if kind == 1 { 10 } else { 9 };
                            output = proto::first_string(body, interleaved).or_else(|| {
                                cursor_join_streams(
                                    proto::first_string(body, 5),
                                    proto::first_string(body, 6),
                                )
                            });
                            failed = kind == 2
                                || proto::first_u64(body, 3).is_some_and(|code| code != 0);
                            break;
                        }
                        3 => {
                            output = Some("Command timed out".to_string());
                            failed = true;
                            break;
                        }
                        4 => {
                            output = Some("Command rejected".to_string());
                            failed = true;
                            break;
                        }
                        5 | 7 => {
                            output = proto::first_string(body, 1);
                            failed = true;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
        3 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("file_path", proto::first_string(args, 1).map(Value::String))])
            });
            if let Some(result) = result.as_deref() {
                output = cursor_result_text(result);
                failed = proto::first_bytes(result, 2).is_some();
            }
        }
        4 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([
                    ("path", proto::first_string(args, 1).map(Value::String)),
                    ("pattern", proto::first_string(args, 2).map(Value::String)),
                ])
            });
            if let Some(result) = result.as_deref()
                && let Some(success) = proto::first_bytes(result, 1)
            {
                let files = proto::fields(&success)
                    .into_iter()
                    .filter(|(field, _)| *field == 3)
                    .filter_map(|(_, value)| value.string().map(str::to_string))
                    .collect::<Vec<_>>();
                if !files.is_empty() {
                    output = Some(files.join("\n"));
                }
            }
        }
        5 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([
                    ("pattern", proto::first_string(args, 1).map(Value::String)),
                    ("path", proto::first_string(args, 2).map(Value::String)),
                    ("glob", proto::first_string(args, 3).map(Value::String)),
                ])
            });
            output = result.as_deref().and_then(cursor_result_text);
        }
        8 => {
            if let Some(args) = args.as_deref() {
                let mut object = Map::new();
                if let Some(path) = proto::first_string(args, 1) {
                    object.insert("file_path".to_string(), Value::String(path));
                }
                for (key, number) in [("offset", 2), ("limit", 3)] {
                    if let Some(number) = proto::first_u64(args, number) {
                        object.insert(key.to_string(), Value::Number(number.into()));
                    }
                }
                if !object.is_empty() {
                    input = Some(Value::Object(object).to_string());
                }
            }
            if let Some(result) = result.as_deref() {
                if let Some(success) = proto::first_bytes(result, 1) {
                    output = proto::first_string(&success, 1)
                        .or_else(|| {
                            proto::first_bytes(&success, 10)
                                .and_then(|id| cursor_blob(connection, &id).ok().flatten())
                                .and_then(|bytes| String::from_utf8(bytes).ok())
                        })
                        .or_else(|| {
                            (proto::first_bytes(&success, 6).is_some()
                                || proto::first_bytes(&success, 9).is_some())
                            .then(|| "<binary file content>".to_string())
                        });
                } else if let Some(error) = proto::first_bytes(result, 2) {
                    output = cursor_result_text(&error);
                    failed = true;
                }
            }
        }
        9 => {
            if let Some(args) = args.as_deref() {
                let todos = proto::messages(args, 1)
                    .map(|todo| {
                        cursor_json_object([
                            ("content", proto::first_string(&todo, 2).map(Value::String)),
                            ("status", proto::first_string(&todo, 3).map(Value::String)),
                        ])
                        .and_then(|value| serde_json::from_str::<Value>(&value).ok())
                        .unwrap_or(Value::Object(Map::new()))
                    })
                    .collect::<Vec<_>>();
                input = Some(serde_json::json!({"todos": todos}).to_string());
            }
        }
        12 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("file_path", proto::first_string(args, 1).map(Value::String))])
            });
            if let Some(result) = result.as_deref() {
                for (kind, body) in proto::fields(result) {
                    let Some(body) = body.bytes() else { continue };
                    if kind == 1 {
                        output =
                            proto::first_string(body, 5).or_else(|| proto::first_string(body, 8));
                        break;
                    }
                    if (2..=7).contains(&kind) {
                        output = cursor_result_text(body);
                        failed = true;
                        break;
                    }
                }
            }
        }
        13 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("path", proto::first_string(args, 1).map(Value::String))])
            });
            output = result.as_deref().and_then(cursor_result_text);
        }
        15 => {
            if let Some(args) = args.as_deref() {
                let tool = proto::first_string(args, 5).or_else(|| proto::first_string(args, 1));
                let server = proto::first_string(args, 9).or_else(|| proto::first_string(args, 4));
                if let Some(tool) = tool {
                    name = server
                        .map(|server| format!("{server}__{tool}"))
                        .unwrap_or(tool);
                }
                let decoded = cursor_decode_value_map(args, 2);
                if decoded.as_object().is_some_and(|object| !object.is_empty()) {
                    input = Some(decoded.to_string());
                }
            }
            if let Some(result) = result.as_deref() {
                if let Some(success) = proto::first_bytes(result, 1) {
                    let mut texts = Vec::new();
                    for (kind, value) in proto::fields(&success) {
                        if kind == 1 {
                            if let Some(item) = value.bytes()
                                && let Some(text) = proto::first_string(item, 1)
                            {
                                texts.push(text);
                            }
                        } else if kind == 2 {
                            failed = value.u64() == Some(1);
                        }
                    }
                    output = (!texts.is_empty()).then(|| texts.join("\n"));
                } else if let Some(error) = proto::first_bytes(result, 2) {
                    output = cursor_result_text(&error);
                    failed = true;
                }
            }
        }
        16 => {
            output = result
                .as_deref()
                .and_then(|result| proto::first_bytes(result, 1))
                .and_then(|success| proto::first_string(&success, 1));
        }
        17 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("name", proto::first_string(args, 4).map(Value::String))])
            });
            output = args
                .as_deref()
                .and_then(|args| proto::first_string(args, 1));
        }
        18 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("query", proto::first_string(args, 1).map(Value::String))])
            });
            output = result.as_deref().and_then(cursor_result_text);
        }
        19 => {
            if let Some(args) = args.as_deref() {
                let subagent_type = proto::first_bytes(args, 3).and_then(|body| {
                    proto::fields(&body).into_iter().next().map(|(field, _)| {
                        str::to_string(match field {
                            1 => "generalPurpose",
                            2 => "cursor-guide",
                            3 => "best-of-n-runner",
                            _ => "subagent",
                        })
                    })
                });
                input = cursor_json_object([
                    (
                        "description",
                        proto::first_string(args, 1).map(Value::String),
                    ),
                    ("prompt", proto::first_string(args, 2).map(Value::String)),
                    ("subagent_type", subagent_type.map(Value::String)),
                    ("model", proto::first_string(args, 4).map(Value::String)),
                ]);
            }
            if let Some(result) = result.as_deref() {
                if let Some(success) = proto::first_bytes(result, 1) {
                    output = proto::first_string(&success, 1).or_else(|| {
                        proto::first_bytes(&success, 1)
                            .and_then(|body| proto::first_string(&body, 1))
                    });
                } else if let Some(error) = proto::first_bytes(result, 2) {
                    output = cursor_result_text(&error);
                    failed = true;
                }
            }
        }
        23 => {
            if let Some(args) = args.as_deref() {
                let questions = proto::messages(args, 2)
                    .filter_map(|question| proto::first_string(&question, 2).map(Value::String))
                    .collect::<Vec<_>>();
                let mut object = Map::new();
                if let Some(title) = proto::first_string(args, 1) {
                    object.insert("title".to_string(), Value::String(title));
                }
                object.insert("questions".to_string(), Value::Array(questions));
                input = Some(Value::Object(object).to_string());
            }
        }
        24 | 37 => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("url", proto::first_string(args, 1).map(Value::String))])
            });
            output = result.as_deref().and_then(cursor_result_text);
        }
        _ => {
            input = args.as_deref().and_then(|args| {
                cursor_json_object([("value", proto::first_string(args, 1).map(Value::String))])
            });
            output = result.as_deref().and_then(cursor_result_text);
        }
    }
    CursorEvent::Tool {
        id,
        name: Some(name),
        input,
        output,
        failed,
        timestamp: None,
    }
}

fn cursor_tool_name(field: u32) -> Option<&'static str> {
    Some(match field {
        1 => "shell",
        3 => "delete",
        4 => "glob",
        5 => "grep",
        8 => "read",
        9 => "update_todos",
        10 => "read_todos",
        12 => "edit",
        13 => "ls",
        14 => "read_lints",
        15 => "mcp",
        16 => "sem_search",
        17 => "create_plan",
        18 => "web_search",
        19 => "task",
        20 => "list_mcp_resources",
        21 => "read_mcp_resource",
        22 => "apply_agent_diff",
        23 => "ask_question",
        24 => "fetch",
        25 => "switch_mode",
        28 => "generate_image",
        29 => "record_screen",
        30 => "computer_use",
        31 => "write_shell_stdin",
        32 => "reflect",
        33 => "setup_vm_environment",
        34 => "truncated_tool_call",
        35 => "start_grind_execution",
        36 => "start_grind_planning",
        37 => "web_fetch",
        38 => "report_bugfix_results",
        39 => "ai_attribution",
        40 => "pr_management",
        41 => "mcp_auth",
        42 => "await",
        43 => "blame_by_file_path",
        44 => "get_mcp_tools",
        45 => "report_bug",
        46 => "set_active_branch",
        48 => "communicate_update",
        49 => "send_final_summary",
        50 => "update_pr_code_tour",
        51 => "replace_env",
        52 => "edit_pr_labels",
        53 => "record_ci_investigation_findings",
        55 => "send_message",
        56 => "fetch_cloud_agent_data",
        58 => "send_to_user",
        61 => "pi_read",
        62 => "pi_bash",
        63 => "pi_edit",
        64 => "pi_write",
        65 => "pi_grep",
        66 => "pi_find",
        67 => "pi_ls",
        68 => "connect_scm",
        69 => "search_conversations",
        _ => return None,
    })
}

fn parse_cursor_summary(
    database: &Path,
    session_dir: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let (meta, extract) = parse_cursor_store(database)?;
    if bool_field(&meta, "isSubagent")
        || meta
            .get("subagentInfo")
            .is_some_and(|value| !value.is_null())
    {
        return Ok(None);
    }
    let sidecar = cursor_sidecar(session_dir)?;
    let workspace = sidecar
        .as_ref()
        .and_then(|value| string_field(value, "cwd"))
        .or(extract.workspace.clone())
        .or_else(|| string_field(&meta, "cwd"))
        .or_else(|| string_field(&meta, "workspacePath"));
    let title = string_field(&meta, "name")
        .or_else(|| {
            sidecar
                .as_ref()
                .and_then(|value| string_field(value, "title"))
        })
        .or_else(|| {
            extract.events.iter().find_map(|event| match event {
                CursorEvent::User { text, .. } => Some(title_from_text(text)),
                _ => None,
            })
        });
    let created = meta
        .get("createdAt")
        .and_then(timestamp_value)
        .or(extract.started_at)
        .or(extract.first_timestamp);
    let updated = meta
        .get("updatedAt")
        .and_then(timestamp_value)
        .or(extract.last_timestamp);
    let count = extract
        .events
        .iter()
        .filter(|event| matches!(event, CursorEvent::User { .. } | CursorEvent::Agent { .. }))
        .count() as u32;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Cursor,
        external_id: session_id.to_string(),
        title,
        workspace_root: workspace,
        source_path: database,
        started_at_ms: created,
        updated_at_ms: updated,
        message_count: count,
        model: string_field(&meta, "lastUsedModel").or_else(|| string_field(&meta, "model")),
    }))
}

fn parse_cursor_timeline(database: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let (_meta, extract) = parse_cursor_store(database).map_err(local_history_read_error)?;
    let mut timeline = Vec::new();
    for event in extract.events {
        match event {
            CursorEvent::User {
                text,
                timestamp,
                attachments,
            } => {
                if let Some(entry) = user_entry_with_attachments(text, attachments, timestamp) {
                    timeline.push(entry);
                }
            }
            CursorEvent::Agent { text, timestamp } => {
                if let Some(entry) = agent_entry(text, timestamp) {
                    timeline.push(entry);
                }
            }
            CursorEvent::Reasoning { text, timestamp } => {
                if let Some(entry) = reasoning_entry(text, timestamp) {
                    timeline.push(entry);
                }
            }
            CursorEvent::Tool {
                id,
                name,
                input,
                output,
                failed,
                timestamp,
            } => timeline.push(tool_entry(id, name, input, output, failed, timestamp)),
        }
    }
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Google Antigravity
// ---------------------------------------------------------------------------

fn antigravity_conversation_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let (Some(name), Some(parent)) = (
        root.file_name().and_then(|name| name.to_str()),
        root.parent(),
    ) {
        if name == "antigravity-acp" {
            // Antigravity 1.5.x unified CLI (`antigravity acp` / `agy acp`)
            // stores conversations under `antigravity-cli/conversations`, while
            // legacy `agy_acp_server` (`<= 1.5.2`) stored them under
            // `antigravity-acp/conversations`. Prefer `antigravity-cli` first
            // so newer trajectories take precedence on id collision.
            dirs.push(root_child(&parent.join("antigravity-cli"), "conversations"));
            dirs.push(root_child(root, "conversations"));
            return dirs;
        }
        if name == "antigravity-cli" {
            dirs.push(root_child(root, "conversations"));
            dirs.push(root_child(&parent.join("antigravity-acp"), "conversations"));
            return dirs;
        }
    }
    dirs.push(root_child(root, "conversations"));
    dirs
}

#[derive(Clone, Debug, Default)]
struct AntigravityIndexedSummary {
    title: Option<String>,
    workspace_root: Option<String>,
    updated_at_ms: Option<i64>,
    is_subagent: bool,
}

fn percent_decode_uri_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

fn antigravity_file_uri_to_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rest = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("file://") {
        let after_scheme = &trimmed[7..];
        let path_part = if let Some(after_host) = after_scheme.strip_prefix("localhost/") {
            format!("/{after_host}")
        } else {
            after_scheme.to_string()
        };
        let decoded = percent_decode_uri_path(&path_part);
        let decoded_bytes = decoded.as_bytes();
        // Convert Windows file URIs like `/C:/work` -> `C:/work`.
        if decoded_bytes.len() >= 4
            && decoded_bytes[0] == b'/'
            && decoded_bytes[1].is_ascii_alphabetic()
            && decoded_bytes[2] == b':'
            && (decoded_bytes[3] == b'/' || decoded_bytes[3] == b'\\')
        {
            decoded[1..].to_string()
        } else {
            decoded
        }
    } else if trimmed.starts_with('/')
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && (trimmed.as_bytes()[2] == b'/' || trimmed.as_bytes()[2] == b'\\'))
    {
        trimmed.to_string()
    } else {
        return None;
    };
    let trimmed_path = rest.trim();
    (!trimmed_path.is_empty()).then(|| trimmed_path.to_string())
}

fn parse_antigravity_workspace_uris(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(trimmed) {
        for item in items {
            if let Some(uri) = item.as_str()
                && let Some(path) = antigravity_file_uri_to_path(uri)
            {
                return Some(path);
            }
        }
        return None;
    }
    antigravity_file_uri_to_path(trimmed)
}

fn parse_antigravity_summary_timestamp(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = chrono::DateTime::parse_from_rfc3339(trimmed)
        .or_else(|_| chrono::DateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f%:z"))
        .or_else(|_| chrono::DateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%:z"))
        .ok()?;
    let ms = parsed.timestamp_millis();
    // Ignore Go zero time (`0001-01-01 00:00:00+00:00`) and non-positive epochs.
    (ms > 0).then_some(ms)
}

fn parse_antigravity_indexed_summary_row(
    title: Option<String>,
    workspace_uris: Option<String>,
    last_modified_time: Option<String>,
    parent_conversation_id: Option<String>,
    nesting_depth: Option<i64>,
) -> AntigravityIndexedSummary {
    let title = title
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let workspace_root = workspace_uris
        .as_deref()
        .and_then(parse_antigravity_workspace_uris);
    let updated_at_ms = last_modified_time
        .as_deref()
        .and_then(parse_antigravity_summary_timestamp);
    let has_parent = parent_conversation_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let is_subagent = has_parent || nesting_depth.unwrap_or(0) > 0;
    AntigravityIndexedSummary {
        title,
        workspace_root,
        updated_at_ms,
        is_subagent,
    }
}

fn open_antigravity_summaries_readonly(antigravity_dir: &Path) -> Option<Connection> {
    let db_path = antigravity_dir.join("conversation_summaries.db");
    if !db_path.is_file() {
        return None;
    }
    if fs::metadata(&db_path)
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(true)
    {
        return None;
    }
    let connection = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = connection.busy_timeout(std::time::Duration::from_millis(200));
    Some(connection)
}

fn load_antigravity_indexed_summaries(
    antigravity_dir: &Path,
) -> std::collections::HashMap<String, AntigravityIndexedSummary> {
    let mut map = std::collections::HashMap::new();
    let Some(connection) = open_antigravity_summaries_readonly(antigravity_dir) else {
        return map;
    };
    let Ok(mut statement) = connection.prepare(
        "SELECT conversation_id, title, workspace_uris, last_modified_time, \
         parent_conversation_id, nesting_depth \
         FROM conversation_summaries",
    ) else {
        return map;
    };
    let Ok(rows) = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1).ok().flatten(),
            row.get::<_, Option<String>>(2).ok().flatten(),
            row.get::<_, Option<String>>(3).ok().flatten(),
            row.get::<_, Option<String>>(4).ok().flatten(),
            row.get::<_, Option<i64>>(5).ok().flatten(),
        ))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (id, title, workspace_uris, last_modified_time, parent_id, nesting_depth) = row;
        if id.trim().is_empty() {
            continue;
        }
        map.insert(
            id,
            parse_antigravity_indexed_summary_row(
                title,
                workspace_uris,
                last_modified_time,
                parent_id,
                nesting_depth,
            ),
        );
    }
    map
}

fn load_antigravity_indexed_summary(
    antigravity_dir: &Path,
    conversation_id: &str,
) -> Option<AntigravityIndexedSummary> {
    let connection = open_antigravity_summaries_readonly(antigravity_dir)?;
    let mut statement = connection
        .prepare(
            "SELECT title, workspace_uris, last_modified_time, \
             parent_conversation_id, nesting_depth \
             FROM conversation_summaries WHERE conversation_id = ?1 LIMIT 1",
        )
        .ok()?;
    statement
        .query_row(params![conversation_id], |row| {
            Ok(parse_antigravity_indexed_summary_row(
                row.get::<_, Option<String>>(0).ok().flatten(),
                row.get::<_, Option<String>>(1).ok().flatten(),
                row.get::<_, Option<String>>(2).ok().flatten(),
                row.get::<_, Option<String>>(3).ok().flatten(),
                row.get::<_, Option<i64>>(4).ok().flatten(),
            ))
        })
        .ok()
}

fn antigravity_workspace_from_metadata_blob(blob: &[u8]) -> Option<String> {
    if let Some(uri) = proto::first_string(blob, 7)
        && let Some(path) = antigravity_file_uri_to_path(&uri)
    {
        return Some(path);
    }
    if let Some(nested) = proto::first_bytes(blob, 1)
        && let Some(uri) = proto::first_string(&nested, 1)
        && let Some(path) = antigravity_file_uri_to_path(&uri)
    {
        return Some(path);
    }
    None
}

fn scan_antigravity(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let mut seen_ids = std::collections::HashSet::new();
    for conversations in antigravity_conversation_dirs(&root.root) {
        let indexed_summaries = conversations
            .parent()
            .map(load_antigravity_indexed_summaries)
            .unwrap_or_default();
        for path in direct_files(&conversations) {
            if path.extension().and_then(|extension| extension.to_str()) != Some("db") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let indexed = indexed_summaries.get(&id);
            if indexed.is_some_and(|entry| entry.is_subagent) {
                continue;
            }
            let metadata = path.with_extension("meta");
            let metadata_path = metadata.is_file().then_some(metadata.clone());
            match parse_antigravity_summary(&path, metadata_path.clone(), indexed, &id) {
                Ok(Some(summary)) => batch.found.push(FoundSession {
                    summary,
                    locator: LocalHistoryLocator::Antigravity {
                        database: path,
                        metadata: metadata_path,
                    },
                }),
                Ok(None) => {}
                Err(_) => batch.diagnostics.push(diagnostic(
                    LocalHistorySource::Antigravity,
                    "local_history_database_unreadable",
                    "A local history database could not be opened or queried",
                )),
            }
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    batch
}

fn open_antigravity_conversation_db(database: &Path) -> Result<Option<Connection>, String> {
    if fs::metadata(database)
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(true)
    {
        return Ok(None);
    }
    let connection = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .or_else(|_| {
        Connection::open_with_flags(
            database,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    })
    .map_err(|error| error.to_string())?;
    let _ = connection.busy_timeout(std::time::Duration::from_millis(200));
    Ok(Some(connection))
}

fn antigravity_steps_from_connection(connection: &Connection) -> Result<Vec<Vec<u8>>, String> {
    let mut statement = match connection.prepare("SELECT step_payload FROM steps ORDER BY idx ASC")
    {
        Ok(statement) => statement,
        Err(error) if error.to_string().contains("no such table") => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let rows = statement
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .map_err(|error| error.to_string())?;
    Ok(rows.flatten().collect())
}

fn antigravity_steps(database: &Path) -> Result<Vec<Vec<u8>>, String> {
    let Some(connection) = open_antigravity_conversation_db(database)? else {
        return Ok(Vec::new());
    };
    antigravity_steps_from_connection(&connection)
}

fn antigravity_steps_and_workspace(
    database: &Path,
) -> Result<(Vec<Vec<u8>>, Option<String>), String> {
    let Some(connection) = open_antigravity_conversation_db(database)? else {
        return Ok((Vec::new(), None));
    };
    let steps = antigravity_steps_from_connection(&connection)?;
    let workspace = connection
        .prepare("SELECT data FROM trajectory_metadata_blob WHERE id = 'main' LIMIT 1")
        .ok()
        .and_then(|mut statement| statement.query_row([], |row| row.get::<_, Vec<u8>>(0)).ok())
        .and_then(|blob| antigravity_workspace_from_metadata_blob(&blob));
    Ok((steps, workspace))
}

fn antigravity_metadata(path: Option<&Path>) -> Result<Option<Value>, String> {
    path.map(json_file).transpose()
}

fn antigravity_timestamp(step: &[u8]) -> Option<i64> {
    let metadata = proto::first_bytes(step, 5)?;
    let created = proto::first_bytes(&metadata, 1)?;
    let seconds = proto::first_u64(&created, 1)? as i64;
    let nanos = proto::first_u64(&created, 2).unwrap_or(0) as i64;
    Some(
        seconds
            .saturating_mul(1000)
            .saturating_add(nanos / 1_000_000),
    )
}

fn antigravity_completed_timestamp(step: &[u8]) -> Option<i64> {
    let metadata = proto::first_bytes(step, 5)?;
    let completed = proto::first_bytes(&metadata, 8)?;
    let seconds = proto::first_u64(&completed, 1)? as i64;
    let nanos = proto::first_u64(&completed, 2).unwrap_or(0) as i64;
    Some(
        seconds
            .saturating_mul(1000)
            .saturating_add(nanos / 1_000_000),
    )
}

fn antigravity_call_from_bytes(bytes: &[u8]) -> Option<(String, String, Option<String>)> {
    let id = proto::first_string(bytes, 1).filter(|value| !value.trim().is_empty())?;
    let name = proto::first_string(bytes, 2).unwrap_or_else(|| "tool".to_string());
    let args = proto::first_string(bytes, 3).filter(|value| !value.trim().is_empty());
    Some((id, name, args))
}

fn antigravity_call(step: &[u8]) -> Option<(String, String, Option<String>)> {
    let metadata = proto::first_bytes(step, 5)?;
    proto::first_bytes(&metadata, 4).and_then(|bytes| antigravity_call_from_bytes(&bytes))
}

fn antigravity_mcp_call(name: String, args: Option<String>) -> (String, Option<String>) {
    let Some(args) = args else {
        return (name, None);
    };
    let Ok(value) = serde_json::from_str::<Value>(&args) else {
        return (name, Some(args));
    };
    let Some(object) = value.as_object() else {
        return (name, Some(args));
    };
    let Some(tool) = object
        .get("ToolName")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    else {
        return (name, Some(args));
    };
    let server = object
        .get("ServerName")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    let display = server
        .map(|server| format!("{server}_{tool}"))
        .unwrap_or_else(|| tool.to_string());
    let mut input = Map::new();
    if let Some(arguments) = object.get("Arguments") {
        input.insert("arguments".to_string(), arguments.clone());
    }
    for key in [
        "prompt",
        "Description",
        "description",
        "toolAction",
        "toolSummary",
    ] {
        if let Some(prompt) = object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            input.insert("prompt".to_string(), Value::String(prompt.to_string()));
            break;
        }
    }
    (display, Some(Value::Object(input).to_string()))
}

fn antigravity_tool_name(step: &[u8]) -> Option<&'static str> {
    proto::fields(step).into_iter().find_map(|(field, value)| {
        value.bytes().and(match field {
            13 => Some("grep"),
            14 => Some("view_file"),
            15 => Some("list_directory"),
            23 => Some("write_to_file"),
            24 => Some("error"),
            28 => Some("run_command"),
            40 => Some("read_url_content"),
            42 => Some("search_web"),
            47 => Some("mcp"),
            94 => Some("notify_user"),
            98 => Some("file_change"),
            116 => Some("agency_tool_call"),
            _ => None,
        })
    })
}

fn antigravity_tool_outcome(step: &[u8]) -> Option<(Option<String>, bool)> {
    let status_error = proto::first_u64(step, 4) == Some(7);
    for (field, value) in proto::fields(step) {
        let Some(body) = value.bytes() else { continue };
        let outcome = match field {
            13 => {
                let error = proto::first_string(body, 5);
                let output = error
                    .or_else(|| proto::first_string(body, 3))
                    .or_else(|| proto::first_string(body, 1));
                (
                    output,
                    status_error || proto::first_string(body, 5).is_some(),
                )
            }
            14 => {
                let path = proto::first_string(body, 1);
                let content = proto::first_string(body, 4);
                let output = match (path, content) {
                    (Some(path), Some(content)) => Some(format!("{path}\n{content}")),
                    (None, content) => content,
                    (Some(path), None) => Some(path),
                };
                (output, status_error)
            }
            15 => {
                let output = proto::messages(body, 2)
                    .filter_map(|entry| proto::first_string(&entry, 1))
                    .collect::<Vec<_>>()
                    .join("\n");
                let output = (!output.is_empty())
                    .then_some(output)
                    .or_else(|| proto::first_string(body, 1));
                (output, status_error)
            }
            23 => {
                let path = proto::first_string(body, 1).unwrap_or_default();
                let created = proto::first_u64(body, 4).unwrap_or(0) != 0;
                (
                    Some(format!(
                        "{} {path}",
                        if created { "Created" } else { "Wrote" }
                    )),
                    status_error,
                )
            }
            24 => {
                let nested = proto::first_bytes(body, 3).unwrap_or(body.to_vec());
                (
                    proto::first_string(&nested, 1).or_else(|| proto::first_string(&nested, 2)),
                    true,
                )
            }
            28 => {
                let command =
                    proto::first_string(body, 23).or_else(|| proto::first_string(body, 1));
                let output = proto::first_bytes(body, 21)
                    .and_then(|combined| {
                        proto::first_string(&combined, 1)
                            .or_else(|| proto::first_string(&combined, 2))
                    })
                    .or_else(|| proto::first_string(body, 4))
                    .or_else(|| proto::first_string(body, 5));
                let output = match (command, output) {
                    (Some(command), Some(output)) => Some(format!("$ {command}\n{output}")),
                    (Some(command), None) => Some(format!("$ {command}")),
                    (None, output) => output,
                };
                (
                    output,
                    status_error || proto::first_u64(body, 6).is_some_and(|code| code != 0),
                )
            }
            40 => (
                proto::first_string(body, 3).or_else(|| proto::first_string(body, 1)),
                status_error,
            ),
            42 => {
                let query = proto::first_string(body, 1);
                let summary = proto::first_string(body, 5);
                let output = match (query, summary) {
                    (Some(query), Some(summary)) => Some(format!("{query}\n{summary}")),
                    (None, summary) => summary,
                    (Some(query), None) => Some(query),
                };
                (output, status_error)
            }
            47 => {
                let rejected = proto::first_u64(body, 7).unwrap_or(0) != 0;
                (proto::first_string(body, 3), status_error || rejected)
            }
            98 => {
                let path = proto::first_string(body, 1).unwrap_or_default();
                let instruction = proto::first_string(body, 5).unwrap_or_default();
                (
                    Some(if instruction.is_empty() {
                        format!("Edited {path}")
                    } else {
                        format!("Edited {path}\n{instruction}")
                    }),
                    status_error,
                )
            }
            116 => {
                let output = proto::messages(body, 4).find_map(|any| {
                    let type_url = proto::first_string(&any, 1)?;
                    if type_url.rsplit('/').next() != Some("antigravity.localharness.ToolResponse")
                    {
                        return None;
                    }
                    let value = proto::first_bytes(&any, 2)?;
                    proto::first_string(&value, 2).or_else(|| proto::first_string(&value, 5))
                });
                (output, status_error)
            }
            _ => continue,
        };
        return Some(outcome);
    }
    None
}

fn antigravity_projection(
    steps: &[Vec<u8>],
) -> (
    Vec<LocalHistoryTimelineEntry>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    u32,
) {
    let mut timeline = Vec::new();
    let mut model = None;
    let mut first = None;
    let mut last = None;
    let mut count = 0u32;
    for step in steps {
        let timestamp = antigravity_timestamp(step);
        first = first.or(timestamp);
        last = antigravity_completed_timestamp(step).or(timestamp).or(last);
        if let Some(info) =
            proto::first_bytes(step, 5).and_then(|metadata| proto::first_bytes(&metadata, 24))
        {
            model = proto::first_string(&info, 8)
                .or_else(|| proto::first_string(&info, 20))
                .or(model);
        }
        if let Some(input) = proto::first_bytes(step, 19) {
            let text = proto::first_string(&input, 1)
                .or_else(|| proto::first_string(&input, 2))
                .or_else(|| {
                    let joined = proto::messages(&input, 3)
                        .filter_map(|item| proto::first_string(&item, 1))
                        .collect::<Vec<_>>()
                        .join("");
                    (!joined.is_empty()).then_some(joined)
                })
                .unwrap_or_default();
            if let Some(entry) = user_entry(text, timestamp) {
                timeline.push(entry);
                count = count.saturating_add(1);
            }
            continue;
        }
        if let Some(planner) = proto::first_bytes(step, 20) {
            if let Some(text) =
                proto::first_string(&planner, 3).filter(|text| !text.trim().is_empty())
                && let Some(entry) = reasoning_entry(text, timestamp)
            {
                timeline.push(entry);
            }
            if let Some(text) =
                proto::first_string(&planner, 1).filter(|text| !text.trim().is_empty())
                && let Some(entry) = agent_entry(text, timestamp)
            {
                timeline.push(entry);
                count = count.saturating_add(1);
            }
            for raw_call in proto::messages(&planner, 7) {
                if let Some((id, raw_name, args)) = antigravity_call_from_bytes(&raw_call) {
                    let (name, args) = if raw_name == "call_mcp_tool" {
                        antigravity_mcp_call(raw_name, args)
                    } else {
                        (raw_name, args)
                    };
                    timeline.push(tool_entry(
                        Some(id),
                        Some(name),
                        args,
                        None,
                        false,
                        timestamp,
                    ));
                }
            }
            continue;
        }
        let call = antigravity_call(step);
        let outcome = antigravity_tool_outcome(step);
        if let Some((id, raw_name, raw_args)) = call {
            let (name, input) = if raw_name == "call_mcp_tool" {
                antigravity_mcp_call(raw_name, raw_args)
            } else {
                (raw_name, raw_args)
            };
            let (output, failed) = outcome.unwrap_or((None, proto::first_u64(step, 4) == Some(7)));
            let mut replaced = false;
            for item in timeline.iter_mut().rev() {
                if let TimelinePayload::ToolCall(tool) = &mut item.payload
                    && tool.tool_call_id == id
                {
                    tool.input_summary = tool.input_summary.clone().or(input.clone());
                    tool.output_summary = output.clone();
                    tool.status = if failed {
                        ToolCallStatus::Failed
                    } else {
                        ToolCallStatus::Completed
                    };
                    replaced = true;
                    break;
                }
            }
            if !replaced {
                timeline.push(tool_entry(
                    Some(id),
                    Some(name),
                    input,
                    output,
                    failed,
                    timestamp,
                ));
            }
        } else if let Some((output, failed)) = outcome {
            timeline.push(tool_entry(
                None,
                antigravity_tool_name(step).map(ToOwned::to_owned),
                None,
                output,
                failed,
                timestamp,
            ));
        }
    }
    (timeline, model, first, last, count)
}

fn parse_antigravity_summary(
    database: &Path,
    metadata_path: Option<PathBuf>,
    indexed: Option<&AntigravityIndexedSummary>,
    id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let (steps, blob_workspace) = antigravity_steps_and_workspace(database)?;
    let meta = antigravity_metadata(metadata_path.as_deref())?;
    let workspace = meta
        .as_ref()
        .and_then(|value| string_field(value, "cwd").or_else(|| string_field(value, "workspace")))
        .or_else(|| indexed.and_then(|entry| entry.workspace_root.clone()))
        .or(blob_workspace);
    let (timeline, parsed_model, started, updated, count) = antigravity_projection(&steps);
    let first_user = timeline.iter().find_map(|entry| match &entry.payload {
        TimelinePayload::UserMessage(message) => Some(title_from_text(&message.text)),
        _ => None,
    });
    let title = indexed
        .and_then(|entry| entry.title.as_deref())
        .map(title_from_text)
        .filter(|value| !value.is_empty())
        .or(first_user);
    let updated_at_ms = updated.or_else(|| indexed.and_then(|entry| entry.updated_at_ms));
    let model = parsed_model.or_else(|| {
        meta.as_ref().and_then(|value| {
            string_field(value, "model").or_else(|| string_field(value, "model_id"))
        })
    });
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Antigravity,
        external_id: id.to_string(),
        title,
        workspace_root: workspace,
        source_path: database,
        started_at_ms: started,
        updated_at_ms,
        message_count: count,
        model,
    }))
}

fn parse_antigravity_timeline(database: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let steps = antigravity_steps(database).map_err(local_history_read_error)?;
    let (timeline, _, _, _, _) = antigravity_projection(&steps);
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Selection and materialization
// ---------------------------------------------------------------------------

pub fn materialize_local_history(
    selection: &LocalHistorySelection,
) -> VibexResult<LocalHistoryMaterializedSession> {
    let roots = local_history_source_roots();
    materialize_local_history_from(selection, &roots)
}

pub fn materialize_local_history_from(
    selection: &LocalHistorySelection,
    roots: &[LocalHistorySourceRoot],
) -> VibexResult<LocalHistoryMaterializedSession> {
    if selection.external_id.trim().is_empty() {
        return Err(VibexError::validation(
            "local_history_session_not_found",
            "selected local history session is no longer available",
        ));
    }
    let root = roots
        .iter()
        .find(|root| root.source == selection.source)
        .ok_or_else(|| {
            VibexError::validation(
                "local_history_source_unavailable",
                "local history source is unavailable",
            )
        })?;
    let key = LocatorKey {
        source: selection.source,
        root: root.root.clone(),
        external_id: selection.external_id.clone(),
    };
    let locator = locator_cache()
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(&key).cloned())
        .or_else(|| {
            // This path is used only when a caller did not come from the
            // picker. It still runs the source-specific scanner and never falls
            // back to an arbitrary recursive file search.
            let batch = scan_source(root.clone());
            batch
                .found
                .into_iter()
                .find(|item| item.summary.key.external_id == selection.external_id)
                .map(|item| item.locator)
        })
        .ok_or_else(|| {
            VibexError::validation(
                "local_history_session_not_found",
                "selected local history session is no longer available",
            )
        })?;

    materialize_with_locator(root, selection, &locator)
}

// ---------------------------------------------------------------------------
// Qwen Code (~/.qwen/projects/<sanitized>/chats/*.jsonl + legacy Gemini format)
// ---------------------------------------------------------------------------

fn scan_qwen(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let projects = root_child(&root.root, "projects");
    for project in direct_subdirs(&projects) {
        let fallback_workspace = project
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.replace('-', "/"));
        let chats = project.join("chats");
        for dir in [chats.clone(), chats.join("archive")] {
            for path in direct_files(&dir).into_iter().filter(|path| is_jsonl(path)) {
                let parsed = cached_file_summary(LocalHistorySource::QwenCode, &path, || {
                    parse_qwen_project_jsonl_summary(&path, fallback_workspace.clone())
                });
                append_summary(
                    &mut batch,
                    LocalHistorySource::QwenCode,
                    parsed,
                    LocalHistoryLocator::QwenProjectTranscript(path),
                );
                if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                    return batch;
                }
            }
        }
    }
    // Also scan legacy Gemini-derived `~/.qwen/{tmp,history}/<alias>/chats/session-*.json[l]`.
    let legacy = scan_gemini_with_source(root, LocalHistorySource::QwenCode);
    for item in legacy.found {
        if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
            break;
        }
        batch.found.push(item);
    }
    batch.diagnostics.extend(legacy.diagnostics);
    batch
}

fn qwen_record_role(value: &Value) -> Option<&str> {
    value
        .get("type")
        .and_then(Value::as_str)
        .filter(|kind| matches!(*kind, "user" | "assistant" | "model" | "gemini" | "tool"))
        .or_else(|| value.get("role").and_then(Value::as_str))
        .or_else(|| value.pointer("/message/role").and_then(Value::as_str))
}

fn qwen_record_content(value: &Value) -> Option<&Value> {
    value
        .pointer("/message/content")
        .or_else(|| value.pointer("/message/parts"))
        .or_else(|| value.get("content"))
        .or_else(|| value.get("parts"))
}

fn parse_qwen_project_jsonl_summary(
    path: &Path,
    fallback_workspace: Option<String>,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let fallback_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut id = None;
    let mut workspace = None;
    let mut title = None;
    let mut first_user = None;
    let mut model = None;
    let mut started = None;
    let mut updated = None;
    let mut message_count = 0u32;
    for_each_jsonl(path, |value| {
        if id.is_none() {
            id = string_field(&value, "sessionId").or_else(|| string_field(&value, "session_id"));
        }
        set_first_string(&mut workspace, string_field(&value, "cwd"));
        if let Some(custom) = string_field(&value, "title") {
            title = Some(custom);
        }
        let timestamp = field_timestamp(&value, "timestamp")
            .or_else(|| field_timestamp(&value, "createdAt"))
            .or_else(|| field_timestamp(&value, "created_at"));
        set_first_i64(&mut started, timestamp);
        set_last_i64(&mut updated, timestamp);
        match qwen_record_role(&value) {
            Some("user") => {
                let text = text_string_or_parts(qwen_record_content(&value));
                if !text.is_empty() && !text.trim_start().starts_with("<session_context") {
                    message_count = message_count.saturating_add(1);
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                }
            }
            Some("assistant" | "model" | "gemini") => {
                let text = text_string_or_parts(qwen_record_content(&value));
                let has_tools = value
                    .get("toolCalls")
                    .or_else(|| value.get("tool_calls"))
                    .or_else(|| value.pointer("/message/toolCalls"))
                    .and_then(Value::as_array)
                    .is_some_and(|calls| !calls.is_empty());
                if !text.is_empty() || has_tools {
                    message_count = message_count.saturating_add(1);
                }
                set_last_string(
                    &mut model,
                    string_field(&value, "model").or_else(|| {
                        value
                            .pointer("/message/model")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned)
                    }),
                );
            }
            _ => {}
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::QwenCode,
        external_id: id.unwrap_or(fallback_id),
        title: title.or(first_user),
        workspace_root: workspace.or(fallback_workspace),
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_qwen_project_jsonl_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let timestamp = field_timestamp(&value, "timestamp")
            .or_else(|| field_timestamp(&value, "createdAt"))
            .or_else(|| field_timestamp(&value, "created_at"));
        match qwen_record_role(&value) {
            Some("user") => {
                let text = text_string_or_parts(qwen_record_content(&value));
                if !text.trim_start().starts_with("<session_context")
                    && let Some(entry) = user_entry(text, timestamp)
                {
                    timeline.push(entry);
                }
            }
            Some("assistant" | "model" | "gemini") => {
                let text = text_string_or_parts(qwen_record_content(&value));
                if let Some(entry) = agent_entry(text, timestamp) {
                    timeline.push(entry);
                }
                if let Some(parts) = qwen_record_content(&value).and_then(Value::as_array) {
                    for part in parts {
                        if matches!(
                            part.get("type").and_then(Value::as_str),
                            Some("thinking" | "thought")
                        ) && let Some(entry) = reasoning_entry(
                            string_field(part, "thinking")
                                .or_else(|| string_field(part, "text"))
                                .unwrap_or_default(),
                            timestamp,
                        ) {
                            timeline.push(entry);
                        }
                        if let Some(call) = part.get("functionCall") {
                            timeline.push(tool_entry(
                                string_field(call, "id"),
                                string_field(call, "name"),
                                json_preview(call.get("args")),
                                None,
                                false,
                                timestamp,
                            ));
                        }
                    }
                }
                for call in value
                    .get("toolCalls")
                    .or_else(|| value.get("tool_calls"))
                    .or_else(|| value.pointer("/message/toolCalls"))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let failed = matches!(
                        call.get("status").and_then(Value::as_str),
                        Some("error" | "failed")
                    );
                    timeline.push(tool_entry(
                        string_field(call, "id"),
                        string_field(call, "name").or_else(|| {
                            call.pointer("/function/name")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned)
                        }),
                        json_preview(call.get("args").or_else(|| call.get("input")))
                            .or_else(|| json_preview(call.pointer("/function/arguments"))),
                        json_preview(call.get("result"))
                            .or_else(|| json_preview(call.get("resultDisplay"))),
                        failed,
                        timestamp,
                    ));
                }
            }
            Some("tool") => {
                timeline.push(tool_entry(
                    string_field(&value, "toolCallId")
                        .or_else(|| string_field(&value, "tool_call_id")),
                    string_field(&value, "name"),
                    None,
                    json_preview(qwen_record_content(&value)),
                    bool_field(&value, "isError") || bool_field(&value, "is_error"),
                    timestamp,
                ));
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Goose (SQLite sessions.db + legacy JSONL transcripts)
// ---------------------------------------------------------------------------

fn scan_goose(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let sessions_dir = root_child(&root.root, "sessions");
    let database = if root.root.is_file() {
        root.root.clone()
    } else if root.root.join("sessions.db").is_file() {
        root.root.join("sessions.db")
    } else {
        sessions_dir.join("sessions.db")
    };
    if database.is_file() {
        scan_goose_sqlite(&database, &mut batch);
    }
    let mut jsonl_dirs = vec![root.root.clone()];
    if sessions_dir != root.root {
        jsonl_dirs.push(sessions_dir);
    }
    for dir in jsonl_dirs {
        for path in direct_files(&dir).into_iter().filter(|path| is_jsonl(path)) {
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
            let parsed = cached_file_summary(LocalHistorySource::Goose, &path, || {
                parse_goose_jsonl_summary(&path)
            });
            append_summary(
                &mut batch,
                LocalHistorySource::Goose,
                parsed,
                LocalHistoryLocator::Transcript(path),
            );
        }
    }
    batch
}

fn goose_model_from_row(
    provider: Option<String>,
    model_config_json: Option<String>,
) -> Option<String> {
    if let Some(raw) = model_config_json
        && let Ok(value) = serde_json::from_str::<Value>(&raw)
        && let Some(model) =
            string_field(&value, "model_name").or_else(|| string_field(&value, "model"))
    {
        return Some(model);
    }
    provider
}

fn goose_title_sql(columns: &HashSet<String>) -> &'static str {
    match (columns.contains("name"), columns.contains("description")) {
        (true, true) => "COALESCE(NULLIF(TRIM(s.name), ''), NULLIF(TRIM(s.description), ''))",
        (true, false) => "NULLIF(TRIM(s.name), '')",
        (false, true) => "NULLIF(TRIM(s.description), '')",
        (false, false) => "NULL",
    }
}

fn scan_goose_sqlite(database: &Path, batch: &mut ScanBatch) {
    let Ok(connection) = open_readonly(database) else {
        return;
    };
    let session_cols = sqlite_table_columns(&connection, "sessions");
    let message_cols = sqlite_table_columns(&connection, "messages");
    if !session_cols.contains("id") || !message_cols.contains("session_id") {
        return;
    }
    let title_expr = goose_title_sql(&session_cols);
    let working_dir_expr = if session_cols.contains("working_dir") {
        "s.working_dir"
    } else {
        "NULL"
    };
    let provider_expr = if session_cols.contains("provider_name") {
        "s.provider_name"
    } else {
        "NULL"
    };
    let model_cfg_expr = if session_cols.contains("model_config_json") {
        "s.model_config_json"
    } else {
        "NULL"
    };
    let created_expr = if session_cols.contains("created_at") {
        "s.created_at"
    } else {
        "NULL"
    };
    let updated_expr = if session_cols.contains("updated_at") {
        "s.updated_at"
    } else {
        created_expr
    };
    let query = format!(
        "SELECT s.id, {title_expr}, {working_dir_expr}, {provider_expr}, {model_cfg_expr}, \
                {created_expr}, {updated_expr}, \
                COALESCE((SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id), 0) \
           FROM sessions s \
          ORDER BY {updated_expr} DESC"
    );
    let Ok(mut statement) = connection.prepare(&query) else {
        return;
    };
    let Ok(rows) = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, rusqlite::types::Value>(5)?,
            row.get::<_, rusqlite::types::Value>(6)?,
            row.get::<_, i64>(7)?,
        ))
    }) else {
        return;
    };
    for row in rows.flatten().take(MAX_SESSIONS_PER_SOURCE) {
        let (id, title, working_dir, provider, model_cfg, created, updated, count) = row;
        if count <= 0 {
            continue;
        }
        let started_at_ms = sqlite_timestamp_value(created);
        let updated_at_ms = sqlite_timestamp_value(updated).or(started_at_ms);
        let Some(summary) = build_summary(SummaryCandidate {
            source: LocalHistorySource::Goose,
            external_id: id.clone(),
            title,
            workspace_root: working_dir,
            source_path: database,
            started_at_ms,
            updated_at_ms,
            message_count: count.min(u32::MAX as i64) as u32,
            model: goose_model_from_row(provider, model_cfg),
        }) else {
            continue;
        };
        batch.found.push(FoundSession {
            summary,
            locator: LocalHistoryLocator::GooseSqlite {
                database: database.to_path_buf(),
                session_id: id,
            },
        });
    }
}

fn parse_goose_sqlite_summary(
    database: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let connection = open_readonly(database).map_err(|error| error.to_string())?;
    let session_cols = sqlite_table_columns(&connection, "sessions");
    let title_expr = goose_title_sql(&session_cols);
    let working_dir_expr = if session_cols.contains("working_dir") {
        "s.working_dir"
    } else {
        "NULL"
    };
    let provider_expr = if session_cols.contains("provider_name") {
        "s.provider_name"
    } else {
        "NULL"
    };
    let model_cfg_expr = if session_cols.contains("model_config_json") {
        "s.model_config_json"
    } else {
        "NULL"
    };
    let created_expr = if session_cols.contains("created_at") {
        "s.created_at"
    } else {
        "NULL"
    };
    let updated_expr = if session_cols.contains("updated_at") {
        "s.updated_at"
    } else {
        created_expr
    };
    let query = format!(
        "SELECT s.id, {title_expr}, {working_dir_expr}, {provider_expr}, {model_cfg_expr}, \
                {created_expr}, {updated_expr}, \
                COALESCE((SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id), 0) \
           FROM sessions s \
          WHERE s.id = ?1 \
          LIMIT 1"
    );
    let row = connection
        .query_row(&query, params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, rusqlite::types::Value>(5)?,
                row.get::<_, rusqlite::types::Value>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((id, title, working_dir, provider, model_cfg, created, updated, count)) = row else {
        return Ok(None);
    };
    let started_at_ms = sqlite_timestamp_value(created);
    let updated_at_ms = sqlite_timestamp_value(updated).or(started_at_ms);
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Goose,
        external_id: id,
        title,
        workspace_root: working_dir,
        source_path: database,
        started_at_ms,
        updated_at_ms,
        message_count: count.max(0).min(u32::MAX as i64) as u32,
        model: goose_model_from_row(provider, model_cfg),
    }))
}

fn append_goose_content_entries(
    role: &str,
    content: &Value,
    timestamp: Option<i64>,
    timeline: &mut Vec<LocalHistoryTimelineEntry>,
) {
    if let Some(text) = content.as_str() {
        match role {
            "user" => {
                if let Some(entry) = user_entry(text.to_string(), timestamp) {
                    timeline.push(entry);
                }
            }
            "assistant" => {
                if let Some(entry) = agent_entry(text.to_string(), timestamp) {
                    timeline.push(entry);
                }
            }
            _ => {}
        }
        return;
    }
    let Some(items) = content.as_array() else {
        return;
    };
    let mut texts = Vec::new();
    for item in items {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = string_field(item, "text") {
                    texts.push(text);
                }
            }
            Some("thinking") => {
                if let Some(entry) = reasoning_entry(
                    string_field(item, "thinking")
                        .or_else(|| string_field(item, "text"))
                        .unwrap_or_default(),
                    timestamp,
                ) {
                    timeline.push(entry);
                }
            }
            Some("toolRequest") => {
                let call = item
                    .pointer("/toolCall/value")
                    .or_else(|| item.get("toolCall"));
                timeline.push(tool_entry(
                    string_field(item, "id"),
                    call.and_then(|c| string_field(c, "name")),
                    call.and_then(|c| json_preview(c.get("arguments"))),
                    None,
                    false,
                    timestamp,
                ));
            }
            Some("toolResponse") => {
                let result = item.get("toolResult");
                let failed = result
                    .and_then(|r| string_field(r, "status"))
                    .is_some_and(|status| status == "error");
                timeline.push(tool_entry(
                    string_field(item, "id"),
                    Some("tool result".to_string()),
                    None,
                    result.and_then(|r| json_preview(r.get("value").or_else(|| r.get("error")))),
                    failed,
                    timestamp,
                ));
            }
            _ => {
                if let Some(text) = string_field(item, "text") {
                    texts.push(text);
                }
            }
        }
    }
    if !texts.is_empty() {
        let joined = texts.join("\n");
        match role {
            "user" => {
                if let Some(entry) = user_entry(joined, timestamp) {
                    timeline.push(entry);
                }
            }
            "assistant" => {
                if let Some(entry) = agent_entry(joined, timestamp) {
                    timeline.push(entry);
                }
            }
            _ => {}
        }
    }
}

fn parse_goose_sqlite_timeline(
    database: &Path,
    session_id: &str,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let connection = open_readonly(database).map_err(|error| {
        VibexError::storage(
            "local_history_database_unreadable",
            "failed to open local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let cols = sqlite_table_columns(&connection, "messages");
    let content_col = if cols.contains("content_json") {
        "content_json"
    } else if cols.contains("content") {
        "content"
    } else {
        "metadata_json"
    };
    let time_col = if cols.contains("timestamp") {
        "timestamp"
    } else if cols.contains("created_at") {
        "created_at"
    } else {
        "NULL"
    };
    let order_col = if cols.contains("id") { "id" } else { "rowid" };
    let query = format!(
        "SELECT role, {content_col}, {time_col} FROM messages WHERE session_id = ?1 ORDER BY {order_col} ASC"
    );
    let mut statement = connection.prepare(&query).map_err(|error| {
        VibexError::storage(
            "local_history_timeline_query_failed",
            "failed to query local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let rows = statement
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, rusqlite::types::Value>(2)?,
            ))
        })
        .map_err(|error| {
            VibexError::storage(
                "local_history_timeline_query_failed",
                "failed to query local history database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let mut timeline = Vec::new();
    for row in rows.flatten() {
        let (role, raw_content, raw_ts) = row;
        let timestamp = sqlite_timestamp_value(raw_ts);
        let value = match serde_json::from_str::<Value>(&raw_content) {
            Ok(value) => value,
            Err(_) => Value::String(raw_content),
        };
        append_goose_content_entries(&role, &value, timestamp, &mut timeline);
    }
    require_timeline(timeline)
}

fn parse_goose_jsonl_summary(path: &Path) -> Result<Option<LocalHistorySessionSummary>, String> {
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut workspace = None;
    let mut title = None;
    let mut first_user = None;
    let mut started = None;
    let mut updated = None;
    let mut message_count = 0u32;
    for_each_jsonl(path, |value| {
        if value.get("role").is_none() {
            set_first_string(&mut workspace, string_field(&value, "working_dir"));
            title = string_field(&value, "description")
                .or_else(|| string_field(&value, "name"))
                .or(title.take());
            set_first_i64(
                &mut started,
                field_timestamp(&value, "created_at")
                    .or_else(|| field_timestamp(&value, "created")),
            );
            set_last_i64(
                &mut updated,
                field_timestamp(&value, "updated_at")
                    .or_else(|| field_timestamp(&value, "created_at")),
            );
            return;
        }
        let timestamp =
            field_timestamp(&value, "created").or_else(|| field_timestamp(&value, "timestamp"));
        set_first_i64(&mut started, timestamp);
        set_last_i64(&mut updated, timestamp);
        match value.get("role").and_then(Value::as_str) {
            Some("user") => {
                message_count = message_count.saturating_add(1);
                let text = text_string_or_parts(value.get("content"));
                if !text.is_empty() {
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                }
            }
            Some("assistant") => {
                message_count = message_count.saturating_add(1);
            }
            _ => {}
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Goose,
        external_id: id,
        title: title.or(first_user),
        workspace_root: workspace,
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model: None,
    }))
}

fn parse_goose_jsonl_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let Some(role) = value.get("role").and_then(Value::as_str) else {
            return;
        };
        let timestamp =
            field_timestamp(&value, "created").or_else(|| field_timestamp(&value, "timestamp"));
        if let Some(content) = value.get("content") {
            append_goose_content_entries(role, content, timestamp, &mut timeline);
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Docker Agent / cagent (~/.cagent/session.db)
// ---------------------------------------------------------------------------

fn cagent_model_from_overrides(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let value = serde_json::from_str::<Value>(&raw).ok()?;
    match value {
        Value::Object(map) => map.values().find_map(|entry| {
            entry
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToOwned::to_owned)
        }),
        Value::Array(items) => items.iter().find_map(|entry| {
            entry
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToOwned::to_owned)
        }),
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        _ => None,
    }
}

fn scan_cagent(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let database = if root.root.is_file() {
        root.root.clone()
    } else {
        root.root.join("session.db")
    };
    let Ok(connection) = open_readonly(&database) else {
        return batch;
    };
    let session_cols = sqlite_table_columns(&connection, "sessions");
    if !session_cols.contains("id") {
        return batch;
    }
    let item_cols = sqlite_table_columns(&connection, "session_items");
    let has_items = item_cols.contains("session_id") && item_cols.contains("message_data");
    let has_legacy_messages = session_cols.contains("messages");
    if !has_items && !has_legacy_messages {
        return batch;
    }
    let parent_expr = if session_cols.contains("parent_id") {
        "s.parent_id"
    } else {
        "NULL"
    };
    let working_dir_expr = if session_cols.contains("working_dir") {
        "s.working_dir"
    } else {
        "NULL"
    };
    let title_expr = if session_cols.contains("title") {
        "s.title"
    } else {
        "NULL"
    };
    let created_expr = if session_cols.contains("created_at") {
        "s.created_at"
    } else {
        "NULL"
    };
    let model_expr = if session_cols.contains("agent_model_overrides") {
        "s.agent_model_overrides"
    } else if session_cols.contains("custom_models_used") {
        "s.custom_models_used"
    } else {
        "NULL"
    };
    let count_expr = if has_items {
        "COALESCE((SELECT COUNT(*) FROM session_items i WHERE i.session_id = s.id), 0)"
    } else {
        "CASE WHEN s.messages IS NOT NULL AND TRIM(s.messages) != '' AND TRIM(s.messages) != '[]' THEN 1 ELSE 0 END"
    };
    let updated_expr = if has_items && item_cols.contains("created_at") {
        "COALESCE((SELECT MAX(i.created_at) FROM session_items i WHERE i.session_id = s.id), s.created_at)"
    } else {
        created_expr
    };
    let query = format!(
        "SELECT s.id, {title_expr}, {working_dir_expr}, {created_expr}, {updated_expr}, \
                {parent_expr}, {model_expr}, {count_expr} \
           FROM sessions s \
          ORDER BY {updated_expr} DESC"
    );
    let Ok(mut statement) = connection.prepare(&query) else {
        return batch;
    };
    let Ok(rows) = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, rusqlite::types::Value>(3)?,
            row.get::<_, rusqlite::types::Value>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, i64>(7)?,
        ))
    }) else {
        return batch;
    };
    for row in rows.flatten().take(MAX_SESSIONS_PER_SOURCE) {
        let (id, title, working_dir, created, updated, parent_id, model_raw, count) = row;
        if parent_id
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || count <= 0
        {
            continue;
        }
        let started_at_ms = sqlite_timestamp_value(created);
        let updated_at_ms = sqlite_timestamp_value(updated).or(started_at_ms);
        let Some(summary) = build_summary(SummaryCandidate {
            source: LocalHistorySource::Cagent,
            external_id: id.clone(),
            title,
            workspace_root: working_dir,
            source_path: &database,
            started_at_ms,
            updated_at_ms,
            message_count: count.min(u32::MAX as i64) as u32,
            model: cagent_model_from_overrides(model_raw),
        }) else {
            continue;
        };
        batch.found.push(FoundSession {
            summary,
            locator: LocalHistoryLocator::Cagent {
                database: database.clone(),
                session_id: id,
            },
        });
    }
    batch
}

fn parse_cagent_summary(
    database: &Path,
    session_id: &str,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let connection = open_readonly(database).map_err(|error| error.to_string())?;
    let session_cols = sqlite_table_columns(&connection, "sessions");
    let item_cols = sqlite_table_columns(&connection, "session_items");
    let has_items = item_cols.contains("session_id") && item_cols.contains("message_data");
    let parent_expr = if session_cols.contains("parent_id") {
        "s.parent_id"
    } else {
        "NULL"
    };
    let working_dir_expr = if session_cols.contains("working_dir") {
        "s.working_dir"
    } else {
        "NULL"
    };
    let title_expr = if session_cols.contains("title") {
        "s.title"
    } else {
        "NULL"
    };
    let created_expr = if session_cols.contains("created_at") {
        "s.created_at"
    } else {
        "NULL"
    };
    let model_expr = if session_cols.contains("agent_model_overrides") {
        "s.agent_model_overrides"
    } else if session_cols.contains("custom_models_used") {
        "s.custom_models_used"
    } else {
        "NULL"
    };
    let count_expr = if has_items {
        "COALESCE((SELECT COUNT(*) FROM session_items i WHERE i.session_id = s.id), 0)"
    } else {
        "1"
    };
    let updated_expr = if has_items && item_cols.contains("created_at") {
        "COALESCE((SELECT MAX(i.created_at) FROM session_items i WHERE i.session_id = s.id), s.created_at)"
    } else {
        created_expr
    };
    let query = format!(
        "SELECT s.id, {title_expr}, {working_dir_expr}, {created_expr}, {updated_expr}, \
                {parent_expr}, {model_expr}, {count_expr} \
           FROM sessions s \
          WHERE s.id = ?1 \
          LIMIT 1"
    );
    let row = connection
        .query_row(&query, params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, rusqlite::types::Value>(3)?,
                row.get::<_, rusqlite::types::Value>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((id, title, working_dir, created, updated, parent_id, model_raw, count)) = row else {
        return Ok(None);
    };
    if parent_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Ok(None);
    }
    let started_at_ms = sqlite_timestamp_value(created);
    let updated_at_ms = sqlite_timestamp_value(updated).or(started_at_ms);
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::Cagent,
        external_id: id,
        title,
        workspace_root: working_dir,
        source_path: database,
        started_at_ms,
        updated_at_ms,
        message_count: count.max(0).min(u32::MAX as i64) as u32,
        model: cagent_model_from_overrides(model_raw),
    }))
}

fn append_cagent_message_value(
    value: &Value,
    fallback_timestamp: Option<i64>,
    timeline: &mut Vec<LocalHistoryTimelineEntry>,
) {
    let message = value.get("message").unwrap_or(value);
    let timestamp = field_timestamp(message, "created_at")
        .or_else(|| field_timestamp(value, "created_at"))
        .or(fallback_timestamp);
    let role = string_field(message, "role");
    let content = message
        .get("content")
        .or_else(|| message.get("multi_content"));
    match role.as_deref() {
        Some("user") => {
            if let Some(entry) = user_entry(text_string_or_parts(content), timestamp) {
                timeline.push(entry);
            }
        }
        Some("assistant") => {
            if let Some(reasoning) = string_field(message, "reasoning_content")
                && let Some(entry) = reasoning_entry(reasoning, timestamp)
            {
                timeline.push(entry);
            }
            if let Some(entry) = agent_entry(text_string_or_parts(content), timestamp) {
                timeline.push(entry);
            }
            if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    timeline.push(tool_entry(
                        string_field(call, "id"),
                        call.pointer("/function/name")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned)
                            .or_else(|| string_field(call, "name")),
                        call.pointer("/function/arguments")
                            .and_then(|v| json_preview(Some(v)))
                            .or_else(|| json_preview(call.get("arguments"))),
                        None,
                        false,
                        timestamp,
                    ));
                }
            }
        }
        Some("tool") => {
            timeline.push(tool_entry(
                string_field(message, "tool_call_id"),
                string_field(message, "name"),
                None,
                json_preview(content),
                false,
                timestamp,
            ));
        }
        _ => {}
    }
}

fn parse_cagent_timeline(
    database: &Path,
    session_id: &str,
) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let connection = open_readonly(database).map_err(|error| {
        VibexError::storage(
            "local_history_database_unreadable",
            "failed to open local history database",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let item_cols = sqlite_table_columns(&connection, "session_items");
    let mut timeline = Vec::new();
    if item_cols.contains("session_id") && item_cols.contains("message_data") {
        let time_col = if item_cols.contains("created_at") {
            "created_at"
        } else {
            "NULL"
        };
        let order_col = if item_cols.contains("id") {
            "id"
        } else {
            "rowid"
        };
        let query = format!(
            "SELECT message_data, {time_col} FROM session_items WHERE session_id = ?1 ORDER BY {order_col} ASC"
        );
        let mut statement = connection.prepare(&query).map_err(|error| {
            VibexError::storage(
                "local_history_timeline_query_failed",
                "failed to query local history database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let rows = statement
            .query_map(params![session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, rusqlite::types::Value>(1)?,
                ))
            })
            .map_err(|error| {
                VibexError::storage(
                    "local_history_timeline_query_failed",
                    "failed to query local history database",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        for row in rows.flatten() {
            let Ok(value) = serde_json::from_str::<Value>(&row.0) else {
                continue;
            };
            append_cagent_message_value(&value, sqlite_timestamp_value(row.1), &mut timeline);
        }
    } else {
        let raw_messages: Option<String> = connection
            .query_row(
                "SELECT messages FROM sessions WHERE id = ?1 LIMIT 1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| {
                VibexError::storage(
                    "local_history_timeline_query_failed",
                    "failed to query local history database",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if let Some(raw) = raw_messages
            && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw)
        {
            for item in items {
                append_cagent_message_value(&item, None, &mut timeline);
            }
        }
    }
    require_timeline(timeline)
}

// ---------------------------------------------------------------------------
// Factory Droid (~/.factory/sessions/<encoded-cwd>/<uuid>.jsonl)
// ---------------------------------------------------------------------------

fn scan_factory_droid(root: &LocalHistorySourceRoot) -> ScanBatch {
    let mut batch = ScanBatch::default();
    let sessions = root_child(&root.root, "sessions");
    for project in direct_subdirs(&sessions) {
        let fallback_workspace = project
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.replace('-', "/"));
        for path in direct_files(&project)
            .into_iter()
            .filter(|path| is_jsonl(path))
        {
            let parsed = cached_file_summary(LocalHistorySource::FactoryDroid, &path, || {
                parse_factory_droid_summary(&path, fallback_workspace.clone())
            });
            append_summary(
                &mut batch,
                LocalHistorySource::FactoryDroid,
                parsed,
                LocalHistoryLocator::Transcript(path),
            );
            if batch.found.len() >= MAX_SESSIONS_PER_SOURCE {
                return batch;
            }
        }
    }
    batch
}

fn factory_droid_settings_model(transcript_path: &Path) -> Option<String> {
    let stem = transcript_path.file_stem()?.to_str()?;
    let settings_path = transcript_path.with_file_name(format!("{stem}.settings.json"));
    let settings = json_file(&settings_path).ok()?;
    string_field(&settings, "model").or_else(|| string_field(&settings, "modelId"))
}

fn parse_factory_droid_summary(
    path: &Path,
    fallback_workspace: Option<String>,
) -> Result<Option<LocalHistorySessionSummary>, String> {
    let fallback_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let mut id = None;
    let mut workspace = None;
    let mut title = None;
    let mut first_user = None;
    let mut model = factory_droid_settings_model(path);
    let mut started = None;
    let mut updated = None;
    let mut message_count = 0u32;
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "session_start" || (id.is_none() && value.get("cwd").is_some()) {
            id = id
                .take()
                .or_else(|| string_field(&value, "id"))
                .or_else(|| string_field(&value, "sessionId"));
            set_first_string(&mut workspace, string_field(&value, "cwd"));
            if let Some(session_title) = string_field(&value, "title") {
                title = Some(session_title);
            }
        }
        let timestamp = field_timestamp(&value, "timestamp");
        set_first_i64(&mut started, timestamp);
        set_last_i64(&mut updated, timestamp);
        let message = value.get("message").unwrap_or(&value);
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .or_else(|| matches!(kind, "user" | "assistant").then_some(kind));
        match role {
            Some("user") => {
                let text = text_string_or_parts(message.get("content"));
                if !text.is_empty() {
                    message_count = message_count.saturating_add(1);
                    set_first_string(&mut first_user, Some(title_from_text(&text)));
                }
            }
            Some("assistant") => {
                let text = text_string_or_parts(message.get("content"));
                if !text.is_empty() || message.get("content").is_some() {
                    message_count = message_count.saturating_add(1);
                }
                set_first_string(
                    &mut model,
                    string_field(message, "model").or_else(|| string_field(&value, "model")),
                );
            }
            _ => {}
        }
    })?;
    Ok(build_summary(SummaryCandidate {
        source: LocalHistorySource::FactoryDroid,
        external_id: id.unwrap_or(fallback_id),
        title: title.or(first_user),
        workspace_root: workspace.or(fallback_workspace),
        source_path: path,
        started_at_ms: started,
        updated_at_ms: updated,
        message_count,
        model,
    }))
}

fn parse_factory_droid_timeline(path: &Path) -> VibexResult<Vec<LocalHistoryTimelineEntry>> {
    let mut timeline = Vec::new();
    for_each_jsonl(path, |value| {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "session_start" {
            return;
        }
        let timestamp = field_timestamp(&value, "timestamp");
        let message = value.get("message").unwrap_or(&value);
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .or_else(|| matches!(kind, "user" | "assistant").then_some(kind));
        match role {
            Some("user") => {
                if let Some(entry) =
                    user_entry(text_string_or_parts(message.get("content")), timestamp)
                {
                    timeline.push(entry);
                }
            }
            Some("assistant") => {
                if let Some(entry) =
                    agent_entry(text_string_or_parts(message.get("content")), timestamp)
                {
                    timeline.push(entry);
                }
                if let Some(parts) = message.get("content").and_then(Value::as_array) {
                    for part in parts {
                        match part.get("type").and_then(Value::as_str) {
                            Some("thinking") => {
                                if let Some(entry) = reasoning_entry(
                                    string_field(part, "thinking")
                                        .or_else(|| string_field(part, "text"))
                                        .unwrap_or_default(),
                                    timestamp,
                                ) {
                                    timeline.push(entry);
                                }
                            }
                            Some("tool_use") => timeline.push(tool_entry(
                                string_field(part, "id"),
                                string_field(part, "name"),
                                json_preview(part.get("input")),
                                None,
                                false,
                                timestamp,
                            )),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    })
    .map_err(local_history_read_error)?;
    require_timeline(timeline)
}

fn materialize_with_locator(
    root: &LocalHistorySourceRoot,
    selection: &LocalHistorySelection,
    locator: &LocalHistoryLocator,
) -> VibexResult<LocalHistoryMaterializedSession> {
    let source = selection.source;
    let (summary, timeline) = match (source, locator) {
        (LocalHistorySource::Claude, LocalHistoryLocator::Transcript(path)) => {
            let fallback = path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                .map(|name| name.replace('-', "/"));
            (
                parse_claude_summary(path, fallback)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_claude_timeline(path)?,
            )
        }
        (LocalHistorySource::Codex, LocalHistoryLocator::Transcript(path)) => {
            let mut summary = parse_codex_summary(path)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?;
            if let Some(title) = load_codex_titles(&root.root).get(&summary.key.external_id) {
                summary.title = title.clone();
            }
            (summary, parse_codex_timeline(path)?)
        }
        (LocalHistorySource::Gemini, LocalHistoryLocator::Transcript(path)) => {
            let document = parse_gemini_document(path).map_err(materialize_error)?;
            let alias_dir = path.parent().and_then(Path::parent).ok_or_else(not_found)?;
            (
                parse_gemini_summary(&root.root, alias_dir, path, &document)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_gemini_timeline(path)?,
            )
        }
        (LocalHistorySource::Cline, LocalHistoryLocator::Cline { data_root, task_id }) => {
            let history = json_file(&data_root.join("state").join("taskHistory.json"))
                .map_err(materialize_error)?;
            let entry = history
                .as_array()
                .and_then(|entries| {
                    entries
                        .iter()
                        .find(|entry| string_field(entry, "id").as_deref() == Some(task_id))
                })
                .ok_or_else(not_found)?;
            let transcript = data_root
                .join("tasks")
                .join(task_id)
                .join("api_conversation_history.json");
            (
                parse_cline_summary(data_root, entry, &transcript)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_cline_timeline(data_root, task_id)?,
            )
        }
        (
            LocalHistorySource::OpenCode,
            LocalHistoryLocator::OpenCode {
                database,
                session_id,
            },
        ) => (
            parse_opencode_summary(database, session_id)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_opencode_timeline(database, session_id)?,
        ),
        (
            LocalHistorySource::Hermes,
            LocalHistoryLocator::Hermes {
                database,
                session_id,
            },
        ) => (
            parse_hermes_summary(database, session_id)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_hermes_timeline(database, session_id)?,
        ),
        (LocalHistorySource::CodeBuddy, LocalHistoryLocator::Transcript(path)) => (
            parse_codebuddy_summary(path)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_codebuddy_timeline(path)?,
        ),
        (LocalHistorySource::Kimi, LocalHistoryLocator::Transcript(path)) => {
            let session_dir = path
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .ok_or_else(not_found)?;
            let index = load_kimi_work_dirs(&root_child(&root.root, "sessions"));
            let session_id = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(not_found)?;
            (
                parse_kimi_summary(session_dir, session_id, index.get(session_id).cloned())
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_kimi_timeline(path)?,
            )
        }
        (LocalHistorySource::Pi, LocalHistoryLocator::Transcript(path)) => (
            parse_pi_summary(path)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_pi_timeline(path)?,
        ),
        (LocalHistorySource::Grok, LocalHistoryLocator::Transcript(path)) => {
            let session_dir = path.parent().ok_or_else(not_found)?;
            let session_id = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(not_found)?;
            (
                parse_grok_summary(session_dir, session_id)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_grok_timeline(path)?,
            )
        }
        (
            LocalHistorySource::DeepSeek,
            LocalHistoryLocator::DeepSeek {
                session_dir,
                attachments_root,
            },
        ) => {
            let path = if session_dir.join("session.jsonl.zstd").is_file() {
                session_dir.join("session.jsonl.zstd")
            } else {
                session_dir.join("session.jsonl")
            };
            let session_id = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(not_found)?;
            (
                parse_deepseek_summary(&path, session_id)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_deepseek_timeline(session_dir, attachments_root)?,
            )
        }
        (
            LocalHistorySource::Zcode,
            LocalHistoryLocator::Zcode {
                database,
                session_id,
            },
        ) => (
            parse_zcode_summary(database, session_id)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_zcode_timeline(database, session_id)?,
        ),
        (
            LocalHistorySource::Cursor,
            LocalHistoryLocator::Cursor {
                database,
                session_id,
            },
        ) => (
            parse_cursor_summary(
                database,
                database.parent().ok_or_else(not_found)?,
                session_id,
            )
            .map_err(materialize_error)?
            .ok_or_else(not_found)?,
            parse_cursor_timeline(database)?,
        ),
        (
            LocalHistorySource::Antigravity,
            LocalHistoryLocator::Antigravity { database, metadata },
        ) => {
            let indexed = database
                .parent()
                .and_then(Path::parent)
                .and_then(|dir| load_antigravity_indexed_summary(dir, &selection.external_id));
            (
                parse_antigravity_summary(
                    database,
                    metadata.clone(),
                    indexed.as_ref(),
                    &selection.external_id,
                )
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
                parse_antigravity_timeline(database)?,
            )
        }
        (LocalHistorySource::QwenCode, LocalHistoryLocator::QwenProjectTranscript(path)) => {
            let fallback = path
                .parent()
                .and_then(Path::parent)
                .and_then(|project| project.file_name())
                .and_then(|name| name.to_str())
                .map(|name| name.replace('-', "/"));
            (
                parse_qwen_project_jsonl_summary(path, fallback)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_qwen_project_jsonl_timeline(path)?,
            )
        }
        (LocalHistorySource::QwenCode, LocalHistoryLocator::Transcript(path)) => {
            let document = parse_gemini_document(path).map_err(materialize_error)?;
            let alias_dir = path.parent().and_then(Path::parent).ok_or_else(not_found)?;
            (
                parse_gemini_summary_for(
                    &root.root,
                    alias_dir,
                    path,
                    &document,
                    LocalHistorySource::QwenCode,
                )
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
                parse_gemini_timeline(path)?,
            )
        }
        (
            source @ (LocalHistorySource::Omp | LocalHistorySource::Kimchi),
            LocalHistoryLocator::Transcript(path),
        ) => (
            parse_pi_summary_for(path, source)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_pi_timeline(path)?,
        ),
        (
            LocalHistorySource::Kilo,
            LocalHistoryLocator::OpenCode {
                database,
                session_id,
            },
        ) => (
            parse_opencode_summary_for(database, session_id, LocalHistorySource::Kilo)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_opencode_timeline(database, session_id)?,
        ),
        (
            LocalHistorySource::Goose,
            LocalHistoryLocator::GooseSqlite {
                database,
                session_id,
            },
        ) => (
            parse_goose_sqlite_summary(database, session_id)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_goose_sqlite_timeline(database, session_id)?,
        ),
        (LocalHistorySource::Goose, LocalHistoryLocator::Transcript(path)) => (
            parse_goose_jsonl_summary(path)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_goose_jsonl_timeline(path)?,
        ),
        (
            LocalHistorySource::Cagent,
            LocalHistoryLocator::Cagent {
                database,
                session_id,
            },
        ) => (
            parse_cagent_summary(database, session_id)
                .map_err(materialize_error)?
                .ok_or_else(not_found)?,
            parse_cagent_timeline(database, session_id)?,
        ),
        (LocalHistorySource::FactoryDroid, LocalHistoryLocator::Transcript(path)) => {
            let fallback = path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                .map(|name| name.replace('-', "/"));
            (
                parse_factory_droid_summary(path, fallback)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_factory_droid_timeline(path)?,
            )
        }
        (
            source @ (LocalHistorySource::Qoder | LocalHistorySource::QoderCn),
            LocalHistoryLocator::Transcript(path),
        ) => {
            let fallback = path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                .map(|name| name.replace('-', "/"));
            (
                parse_claude_summary_for(path, fallback, source)
                    .map_err(materialize_error)?
                    .ok_or_else(not_found)?,
                parse_claude_timeline(path)?,
            )
        }
        _ => return Err(not_found()),
    };
    let expected_key: LocalHistoryKey = selection.clone().into();
    if summary.key != expected_key {
        return Err(not_found());
    }
    Ok(LocalHistoryMaterializedSession { summary, timeline })
}

fn materialize_error(error: impl ToString) -> VibexError {
    VibexError::storage(
        "local_history_materialize_failed",
        "failed to read local history",
    )
    .with_diagnostic("error", bounded_text(&error.to_string(), 180))
}

fn not_found() -> VibexError {
    VibexError::validation(
        "local_history_session_not_found",
        "selected local history session is no longer available",
    )
}

/// Build a new Vibex session shell for an imported transcript. The database
/// layer owns insertion and timeline sequence assignment.
pub fn session_shell_for_materialized(
    materialized: &LocalHistoryMaterializedSession,
    project_id: vibex_core::ProjectId,
    workspace_id: vibex_core::WorkspaceId,
    now_ms: i64,
) -> AgentSession {
    AgentSession {
        id: vibex_core::VibexSessionId::new(),
        title: materialized.summary.title.clone(),
        project_id,
        workspace_id,
        workspace_root: materialized
            .summary
            .workspace_root
            .clone()
            .unwrap_or_default(),
        workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
        agent_id: materialized.summary.agent_id.clone(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: materialized.summary.started_at_ms.unwrap_or(now_ms),
        updated_at_ms: materialized.summary.updated_at_ms.unwrap_or(now_ms),
        last_message_at_ms: materialized.summary.updated_at_ms.unwrap_or(now_ms),
        archived_at_ms: None,
        deleted_at_ms: None,
        // An imported history has no recorded answer; it follows the Agent
        // like every session that predates the field.
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn claude_layout_is_shallow_and_titles_are_latest() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("projects").join("-work-demo");
        fs::create_dir_all(&project).unwrap();
        let path = project.join("session.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(file, r#"{{"type":"user","sessionId":"s1","timestamp":"2026-01-01T00:00:00Z","message":{{"content":"hello"}}}}"#).unwrap();
        writeln!(file, r#"{{"type":"assistant","timestamp":"2026-01-01T00:00:01Z","message":{{"model":"m","content":"ok"}}}}"#).unwrap();
        writeln!(file, r#"{{"type":"custom-title","customTitle":"renamed","timestamp":"2026-01-01T00:00:02Z"}}"#).unwrap();
        let result = scan_local_history_from(
            &[LocalHistorySourceRoot {
                source: LocalHistorySource::Claude,
                root: temp.path().to_path_buf(),
            }],
            &[],
        );
        let session = &result.folders[0].sessions[0].summary;
        assert_eq!(session.title, "renamed");
        assert_eq!(session.workspace_root.as_deref(), Some("/work/demo"));
    }

    #[test]
    fn materialization_uses_the_cached_transcript_locator() {
        let temp = tempfile::tempdir().unwrap();
        let sessions = temp.path().join("sessions").join("2026");
        fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join("rollout-s1.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session_meta\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"payload\":{\"id\":\"s1\",\"cwd\":\"/work\"}}\n{\"type\":\"event_msg\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"payload\":{\"type\":\"user_message\",\"message\":\"hello\"}}\n{\"type\":\"event_msg\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"payload\":{\"type\":\"agent_message\",\"message\":\"hi\"}}\n",
        )
        .unwrap();
        let roots = vec![LocalHistorySourceRoot {
            source: LocalHistorySource::Codex,
            root: temp.path().to_path_buf(),
        }];
        let result = scan_local_history_from(&roots, &[]);
        let selection: LocalHistorySelection =
            result.folders[0].sessions[0].summary.key.clone().into();
        let materialized = materialize_local_history_from(&selection, &roots).unwrap();
        assert_eq!(materialized.timeline.len(), 2);
    }

    #[test]
    fn local_history_root_resolvers_match_agent_environment_precedence() {
        let home = PathBuf::from("/home/demo");
        assert_eq!(
            resolve_gemini_base_dir_from(Some(OsString::from("/sandbox")), Some(home.clone())),
            PathBuf::from("/sandbox/.gemini")
        );
        assert_eq!(
            resolve_gemini_base_dir_from(None, Some(home.clone())),
            PathBuf::from("/home/demo/.gemini")
        );

        assert_eq!(
            resolve_dsh_home_from(Some(OsString::from("~/custom")), Some(home.clone())),
            PathBuf::from("/home/demo/custom")
        );
        assert_eq!(
            resolve_dsh_home_from(Some(OsString::from("   ")), Some(home.clone())),
            PathBuf::from("/home/demo/.dsh")
        );
        assert_eq!(
            resolve_dsh_home_from(Some(OsString::from("~other/custom")), Some(home.clone())),
            PathBuf::from("~other/custom")
        );
        assert_eq!(
            resolve_deepseek_sessions_root_from(
                None,
                Some(OsString::from("~/custom")),
                Some(home.clone()),
            ),
            PathBuf::from("/home/demo/custom/sessions")
        );
        assert_eq!(
            resolve_antigravity_acp_dir_from(Some(OsString::from("~/gemini")), Some(home),),
            PathBuf::from("/home/demo/gemini/antigravity-acp")
        );
    }

    #[test]
    fn hermes_content_decoder_handles_prefixed_parts_and_tool_calls() {
        let raw = format!(
            "{HERMES_CONTENT_JSON_PREFIX}[{{\"type\":\"text\",\"text\":\"hello\"}},{{\"type\":\"image_url\",\"image_url\":{{\"url\":\"data:image/png;base64,AA\"}}}}]"
        );
        assert_eq!(
            content_to_text(Some(&raw)).as_deref(),
            Some("hello\n[image]")
        );
        assert_eq!(
            content_to_text(Some("plain text")).as_deref(),
            Some("plain text")
        );
        assert_eq!(
            content_to_text(Some("\0json:not-json")).as_deref(),
            Some("not-json")
        );

        let calls = parse_hermes_tool_calls(
            r#"[{"id":"call-1","function":{"name":"read","arguments":{"path":"a"}}},{"name":"write","arguments":" {\"ok\":true} "}]"#,
        );
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0.as_deref(), Some("call-1"));
        assert_eq!(calls[0].1, "read");
        assert_eq!(calls[0].2.as_deref(), Some(r#"{"path":"a"}"#));
        assert_eq!(calls[1].1, "write");
        assert_eq!(calls[1].2.as_deref(), Some(r#"{"ok":true}"#));
    }

    #[test]
    fn cline_summary_uses_raw_history_count_and_millisecond_times() {
        let temp = tempfile::tempdir().unwrap();
        let task_id = "1700000000123";
        let task_dir = temp.path().join("tasks").join(task_id);
        fs::create_dir_all(&task_dir).unwrap();
        let transcript = task_dir.join("api_conversation_history.json");
        fs::write(
            &transcript,
            r#"[{"role":"user","ts":1700000000999,"content":"hello"},{"role":"assistant","ts":1700000001999,"content":"ok"},{"role":"tool","ts":1700000002999,"content":"result"}]"#,
        )
        .unwrap();
        let entry = serde_json::json!({
            "id": task_id,
            "ts": 1700000003999_i64,
            "task": "hello",
            "cwdOnTaskInitialization": "/work"
        });
        let summary = parse_cline_summary(temp.path(), &entry, &transcript)
            .unwrap()
            .unwrap();
        assert_eq!(summary.message_count, 3);
        assert_eq!(summary.started_at_ms, Some(1700000000123));
        assert_eq!(summary.updated_at_ms, Some(1700000003999));
    }

    #[test]
    fn damaged_cursor_and_antigravity_databases_report_scan_diagnostics() {
        let temp = tempfile::tempdir().unwrap();
        let cursor_session = temp.path().join("chats").join("group").join("cursor-1");
        fs::create_dir_all(&cursor_session).unwrap();
        fs::write(cursor_session.join("store.db"), b"not sqlite").unwrap();
        let antigravity_dir = temp.path().join("conversations");
        fs::create_dir_all(&antigravity_dir).unwrap();
        fs::write(antigravity_dir.join("ag-1.db"), b"not sqlite").unwrap();

        let result = scan_local_history_from(
            &[
                LocalHistorySourceRoot {
                    source: LocalHistorySource::Cursor,
                    root: temp.path().to_path_buf(),
                },
                LocalHistorySourceRoot {
                    source: LocalHistorySource::Antigravity,
                    root: temp.path().to_path_buf(),
                },
            ],
            &[],
        );
        assert!(result.folders.is_empty());
        assert!(result.diagnostics.iter().any(|diagnostic| {
            diagnostic.source == LocalHistorySource::Cursor
                && diagnostic.code == "local_history_database_unreadable"
        }));
        assert!(result.diagnostics.iter().any(|diagnostic| {
            diagnostic.source == LocalHistorySource::Antigravity
                && diagnostic.code == "local_history_database_unreadable"
        }));
    }

    fn deepseek_test_event(event_type: &str, time: i64, data: Value) -> String {
        serde_json::json!({
            "type": event_type,
            "time": time,
            "data": data,
        })
        .to_string()
    }

    fn deepseek_test_header(cwd: &str) -> String {
        serde_json::json!({
            "type": "session",
            "id": "deepseek-test",
            "createdAt": 1_700_000_000_000_i64,
            "cwd": cwd,
            "delegationDepth": 0,
        })
        .to_string()
    }

    #[test]
    fn deepseek_image_only_sessions_are_importable_and_use_fixture_attachments() {
        let temp = tempfile::tempdir().unwrap();
        let sessions_root = temp.path().join("sessions-root");
        let session_dir = sessions_root.join("bucket").join("deepseek-image");
        fs::create_dir_all(&session_dir).unwrap();

        let digest = "a".repeat(64);
        let image_bytes = b"fixture-image";
        let attachment_root = sessions_root.join("attachments").join("v1");
        let object_dir = attachment_root.join("objects").join(&digest[..2]);
        fs::create_dir_all(&object_dir).unwrap();
        fs::write(object_dir.join(&digest), image_bytes).unwrap();

        let log = [
            deepseek_test_header("/work/image"),
            deepseek_test_event(
                "user/message",
                1_700_000_001_000,
                serde_json::json!({
                    "source": {"kind": "user"},
                    "content": [{
                        "type": "image",
                        "attachment": {
                            "attachmentId": format!("sha256:{digest}"),
                            "mediaType": "image/png",
                            "bytes": image_bytes.len(),
                            "name": "screen.png"
                        }
                    }]
                }),
            ),
        ]
        .join("\n");
        fs::write(session_dir.join("session.jsonl"), log).unwrap();

        let roots = vec![LocalHistorySourceRoot {
            source: LocalHistorySource::DeepSeek,
            root: sessions_root.clone(),
        }];
        let scan = scan_local_history_from(&roots, &[]);
        assert_eq!(scan.total_sessions, 1);
        assert_eq!(scan.importable_count, 1);
        assert_eq!(scan.folders[0].sessions[0].summary.message_count, 1);

        let selection: LocalHistorySelection =
            scan.folders[0].sessions[0].summary.key.clone().into();
        let materialized = materialize_local_history_from(&selection, &roots).unwrap();
        let TimelinePayload::UserMessage(user) = &materialized.timeline[0].payload else {
            panic!("expected user message")
        };
        assert!(user.text.is_empty());
        assert_eq!(user.attachments.len(), 1);
        assert!(
            user.attachments[0]
                .uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("data:image/png;base64,"))
        );
    }

    #[test]
    fn deepseek_prefers_zstd_and_keeps_complete_prefix_after_a_torn_tail() {
        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("bucket").join("deepseek-zstd");
        fs::create_dir_all(&session_dir).unwrap();
        let plain = [
            deepseek_test_header("/plain"),
            deepseek_test_event(
                "user/message",
                1_000,
                serde_json::json!({
                    "source": {"kind": "user"},
                    "content": [{"type": "text", "text": "plain"}]
                }),
            ),
        ]
        .join("\n");
        fs::write(session_dir.join("session.jsonl"), plain).unwrap();
        let mut compressed_log = [
            deepseek_test_header("/compressed"),
            deepseek_test_event(
                "user/message",
                2_000,
                serde_json::json!({
                    "source": {"kind": "user"},
                    "content": [{"type": "text", "text": "compressed"}]
                }),
            ),
        ]
        .join("\n");
        compressed_log.push('\n');
        let first = zstd::stream::encode_all(compressed_log.as_bytes(), 0).unwrap();
        let tail = zstd::stream::encode_all(
            deepseek_test_event("turn/start", 3_000, serde_json::json!({"turn": 2})).as_bytes(),
            0,
        )
        .unwrap();
        let mut bytes = first.clone();
        bytes.extend_from_slice(&tail[..tail.len() / 2]);
        fs::write(session_dir.join("session.jsonl.zstd"), bytes).unwrap();

        let parsed =
            parse_deepseek_summary(&session_dir.join("session.jsonl.zstd"), "deepseek-zstd")
                .unwrap()
                .unwrap();
        assert_eq!(parsed.title, "compressed");
        assert_eq!(parsed.workspace_root.as_deref(), Some("/compressed"));
    }

    #[test]
    fn deepseek_events_reads_plain_jsonl_including_final_line_without_newline_and_valid_zstd() {
        let temp = tempfile::tempdir().unwrap();
        let plain_path = temp.path().join("session.jsonl");
        let plain_content = "{\"seq\":1}\nnot-json\n{\"seq\":2}";
        fs::write(&plain_path, plain_content).unwrap();

        let plain_events = deepseek_events(&plain_path).unwrap();
        assert_eq!(plain_events.len(), 2);
        assert_eq!(plain_events[0]["seq"], 1);
        assert_eq!(plain_events[1]["seq"], 2);

        let zstd_path = temp.path().join("session.jsonl.zstd");
        let encoded = zstd::stream::encode_all(plain_content.as_bytes(), 0).unwrap();
        fs::write(&zstd_path, encoded).unwrap();

        let zstd_events = deepseek_events(&zstd_path).unwrap();
        assert_eq!(zstd_events, plain_events);

        // Directories (non-regular files) are rejected cleanly.
        assert!(deepseek_events(temp.path()).is_err());
    }

    #[test]
    fn deepseek_events_zstd_torn_tail_recovery_and_zero_byte_failure() {
        let temp = tempfile::tempdir().unwrap();

        // 1. Valid prefix with completed lines + unterminated partial line + torn second frame:
        //    must keep completed newline-terminated lines and drop the partial line.
        let prefix = "{\"seq\":1}\n{\"seq\":2}\n{\"seq\":3}";
        let first = zstd::stream::encode_all(prefix.as_bytes(), 0).unwrap();
        let second = zstd::stream::encode_all(b"{\"seq\":4}\n".as_slice(), 0).unwrap();
        let mut torn_with_lines = first;
        torn_with_lines.extend_from_slice(&second[..second.len() / 2]);
        let torn_path = temp.path().join("torn-with-lines.jsonl.zstd");
        fs::write(&torn_path, torn_with_lines).unwrap();

        let recovered = deepseek_events(&torn_path).unwrap();
        assert_eq!(recovered.len(), 2);
        assert_eq!(recovered[0]["seq"], 1);
        assert_eq!(recovered[1]["seq"], 2);

        // 2. Decoded bytes before torn tail with NO newline at all -> Ok(vec![]).
        let no_newline_first = zstd::stream::encode_all(b"{\"seq\":1}".as_slice(), 0).unwrap();
        let mut torn_no_newline = no_newline_first;
        torn_no_newline.extend_from_slice(&second[..second.len() / 2]);
        let torn_no_nl_path = temp.path().join("torn-no-nl.jsonl.zstd");
        fs::write(&torn_no_nl_path, torn_no_newline).unwrap();

        let empty_recovered = deepseek_events(&torn_no_nl_path).unwrap();
        assert!(empty_recovered.is_empty());

        // 3. First frame itself fails with zero decoded bytes -> Err(...).
        let corrupt_path = temp.path().join("corrupt.jsonl.zstd");
        fs::write(&corrupt_path, b"not-a-valid-zstd-frame").unwrap();
        assert!(deepseek_events(&corrupt_path).is_err());
    }

    #[test]
    fn deepseek_events_rejects_zstd_window_log_above_25() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("huge-window.jsonl.zstd");

        // Hand-crafted minimal valid RFC 8878 zstd frame with Window_Descriptor
        // set to windowLog = 26 (64 MiB > 32 MiB cap at windowLog 25) and one
        // tiny raw block containing `{"a":1}\n`.
        let payload = b"{\"a\":1}\n";
        let block_header = ((payload.len() as u32) << 3) | 1; // Last_Block=1, Raw_Block=0
        let mut frame = Vec::new();
        frame.extend_from_slice(&0xFD2F_B528u32.to_le_bytes()); // zstd magic
        frame.push(0x00); // FHD: Single_Segment_Flag=0 (Window_Descriptor follows)
        frame.push((26 - 10) << 3); // Window_Descriptor: exponent=16 => windowLog=26 (64 MiB)
        frame.extend_from_slice(&block_header.to_le_bytes()[..3]);
        frame.extend_from_slice(payload);
        fs::write(&path, &frame).unwrap();

        // Sanity-check that the frame itself is valid zstd when windowLog=26 is permitted.
        let mut permissive = zstd::stream::read::Decoder::with_buffer(frame.as_slice()).unwrap();
        permissive.window_log_max(26).unwrap();
        let mut decoded = Vec::new();
        permissive.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, payload);

        // `deepseek_events` enforces `.window_log_max(25)` and rejects the frame.
        assert!(deepseek_events(&path).is_err());
    }

    #[test]
    fn deepseek_events_enforces_line_and_total_byte_caps_without_oom() {
        // 1. Small-budget unit check covering oversized line draining, budget
        //    accounting for discarded bytes, and clean cutoff without parsing
        //    truncated lines at the cap boundary.
        let input = format!(
            "{{\"seq\":1}}\n{{\"pad\":\"{}\"}}\n{{\"seq\":2}}\n{{\"pad\":\"{}\"}}\n{{\"seq\":3}}\n",
            "x".repeat(80),
            "y".repeat(200),
        );
        let events = read_deepseek_events_bounded(input.as_bytes(), false, 180, 64).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["seq"], 1);
        assert_eq!(events[1]["seq"], 2);

        // 2. End-to-end streaming check on a real `.jsonl.zstd` file whose
        //    decompressed stream exceeds both the 16 MiB line cap and the
        //    64 MiB total cap while compressing down to a few KiB on disk.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("huge.jsonl.zstd");
        {
            use std::io::Write as _;
            let file = File::create(&path).unwrap();
            let mut encoder = zstd::stream::write::Encoder::new(file, 1).unwrap();
            let chunk = vec![b'a'; 64 * 1024];

            encoder.write_all(b"{\"seq\":1}\n").unwrap();
            // One 17 MiB oversized line (> 16 MiB per-line cap) that must be
            // drained and skipped while still counting toward the 64 MiB cap.
            encoder.write_all(b"{\"pad\":\"").unwrap();
            for _ in 0..272 {
                encoder.write_all(&chunk).unwrap();
            }
            encoder.write_all(b"\"}\n").unwrap();
            // Valid line after the oversized line, still well inside 64 MiB.
            encoder.write_all(b"{\"seq\":2}\n").unwrap();
            // Push past the 64 MiB total decompressed budget with 3 more 17 MiB lines.
            for _ in 0..3 {
                encoder.write_all(b"{\"pad\":\"").unwrap();
                for _ in 0..272 {
                    encoder.write_all(&chunk).unwrap();
                }
                encoder.write_all(b"\"}\n").unwrap();
            }
            // Sentinel past the 64 MiB cap that must never be reached.
            encoder.write_all(b"{\"seq\":999}\n").unwrap();
            encoder.finish().unwrap();
        }

        let events = deepseek_events(&path).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["seq"], 1);
        assert_eq!(events[1]["seq"], 2);
    }

    #[test]
    fn deepseek_null_compaction_error_is_a_successful_marker() {
        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("bucket").join("deepseek-compaction");
        fs::create_dir_all(&session_dir).unwrap();
        let log = [
            deepseek_test_header("/work"),
            deepseek_test_event(
                "compaction/end",
                2_000,
                serde_json::json!({"compactionId": "compact-1", "error": null}),
            ),
        ]
        .join("\n");
        fs::write(session_dir.join("session.jsonl"), log).unwrap();
        let timeline =
            parse_deepseek_timeline(&session_dir, &temp.path().join("attachments").join("v1"))
                .unwrap();
        assert!(matches!(
            &timeline[0].payload,
            TimelinePayload::ToolCall(tool)
                if tool.tool_name == "context_compaction"
                    && tool.status == ToolCallStatus::Completed
        ));
    }

    #[test]
    fn zcode_sqlite_sessions_scan_and_materialize_parts() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("cli").join("db").join("db.sqlite");
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        let connection = Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE session (
                    id text primary key,
                    parent_id text,
                    directory text not null,
                    title text not null,
                    time_created integer not null,
                    time_updated integer not null
                );
                CREATE TABLE message (
                    id text primary key,
                    session_id text not null,
                    time_created integer not null,
                    data text not null
                );
                CREATE TABLE part (
                    id text primary key,
                    message_id text not null,
                    session_id text not null,
                    time_created integer not null,
                    sequence integer,
                    data text not null
                );",
            )
            .unwrap();
        let message_data = |role: &str, model: Option<&str>| {
            serde_json::json!({
                "role": role,
                "modelID": model,
            })
            .to_string()
        };
        connection
            .execute(
                "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
                 VALUES ('sess_root', NULL, '/work/repo', 'root session', 1700000000000, 1700000003000),
                        ('sess_child', 'sess_root', '/work/repo', 'delegated', 1700000001000, 1700000001500)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO message (id, session_id, time_created, data)
                 VALUES ('m1', 'sess_root', 1700000000000, ?1),
                        ('m2', 'sess_root', 1700000001000, ?2)",
                params![
                    message_data("user", None),
                    message_data("assistant", Some("GLM-5")),
                ],
            )
            .unwrap();
        let parts = [
            serde_json::json!({"type": "text", "text": "hello"}),
            serde_json::json!({"type": "reasoning", "text": "thinking"}),
            serde_json::json!({"type": "text", "text": "answer"}),
            serde_json::json!({
                "type": "tool",
                "callID": "call-1",
                "tool": "Bash",
                "state": {
                    "status": "completed",
                    "input": {"command": "ls"},
                    "output": "ok"
                }
            }),
            serde_json::json!({"type": "step-start"}),
        ];
        for (index, data) in parts.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO part (id, message_id, session_id, time_created, sequence, data)
                     VALUES (?1, ?2, 'sess_root', ?3, ?4, ?5)",
                    params![
                        format!("p{index}"),
                        if index == 0 { "m1" } else { "m2" },
                        1700000000000i64 + index as i64 * 100,
                        index as i64,
                        data.to_string(),
                    ],
                )
                .unwrap();
        }

        let roots = vec![LocalHistorySourceRoot {
            source: LocalHistorySource::Zcode,
            root: temp.path().to_path_buf(),
        }];
        let scan = scan_local_history_from(&roots, &[]);
        assert_eq!(scan.total_sessions, 1);
        let summary = &scan.folders[0].sessions[0].summary;
        assert_eq!(summary.title, "root session");
        assert_eq!(summary.workspace_root.as_deref(), Some("/work/repo"));
        assert_eq!(summary.message_count, 2);
        assert_eq!(summary.model.as_deref(), Some("GLM-5"));

        let selection: LocalHistorySelection = summary.key.clone().into();
        let materialized = materialize_local_history_from(&selection, &roots).unwrap();
        assert_eq!(materialized.timeline.len(), 4);
        assert!(matches!(
            &materialized.timeline[0].payload,
            TimelinePayload::UserMessage(_)
        ));
        assert!(matches!(
            &materialized.timeline[1].payload,
            TimelinePayload::Reasoning(_)
        ));
        assert!(matches!(
            &materialized.timeline[2].payload,
            TimelinePayload::AgentMessage(_)
        ));
        let TimelinePayload::ToolCall(tool) = &materialized.timeline[3].payload else {
            panic!("expected tool call");
        };
        assert_eq!(tool.tool_call_id, "call-1");
        assert_eq!(tool.tool_name, "Bash");
        assert_eq!(tool.status, ToolCallStatus::Completed);
    }

    fn append_pb_varint(value: u64, out: &mut Vec<u8>) {
        let mut value = value;
        while value >= 0x80 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn pb_varint(field: u32, value: u64, out: &mut Vec<u8>) {
        append_pb_varint(u64::from(field) << 3, out);
        append_pb_varint(value, out);
    }

    fn pb_bytes(field: u32, value: &[u8], out: &mut Vec<u8>) {
        append_pb_varint((u64::from(field) << 3) | 2, out);
        append_pb_varint(value.len() as u64, out);
        out.extend(value);
    }

    fn pb_string(field: u32, value: &str, out: &mut Vec<u8>) {
        pb_bytes(field, value.as_bytes(), out);
    }

    #[test]
    fn cursor_sqlite_dag_decodes_messages_and_read_tool_results() {
        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("cursor-1");
        fs::create_dir_all(&session_dir).unwrap();
        let database = session_dir.join("store.db");
        let connection = Connection::open(&database).unwrap();
        connection
            .execute(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "CREATE TABLE blobs (id TEXT PRIMARY KEY, data BLOB NOT NULL)",
                [],
            )
            .unwrap();

        let put_blob = |id: &[u8], data: &[u8]| {
            connection
                .execute(
                    "INSERT INTO blobs (id, data) VALUES (?1, ?2)",
                    params![encode_hex(id), data],
                )
                .unwrap();
        };
        let user_id = b"user-1";
        let mut user = Vec::new();
        pb_string(1, "read the file", &mut user);
        put_blob(user_id, &user);

        let mut args = Vec::new();
        pb_string(1, "src/main.rs", &mut args);
        let mut success = Vec::new();
        pb_string(1, "file contents", &mut success);
        let mut result = Vec::new();
        pb_bytes(1, &success, &mut result);
        let mut read_payload = Vec::new();
        pb_bytes(1, &args, &mut read_payload);
        pb_bytes(2, &result, &mut read_payload);
        let mut call = Vec::new();
        pb_bytes(8, &read_payload, &mut call);
        pb_string(57, "call-1", &mut call);

        let mut assistant = Vec::new();
        pb_string(1, "I checked it.", &mut assistant);
        let mut step = Vec::new();
        pb_bytes(1, &assistant, &mut step);
        pb_bytes(2, &call, &mut step);
        put_blob(b"step-1", &step);

        let mut agent_turn = Vec::new();
        pb_bytes(1, user_id, &mut agent_turn);
        pb_bytes(2, b"step-1", &mut agent_turn);
        let mut turn = Vec::new();
        pb_bytes(1, &agent_turn, &mut turn);
        put_blob(b"turn-1", &turn);

        let mut root = Vec::new();
        pb_bytes(8, b"turn-1", &mut root);
        pb_string(9, "file:///work/cursor", &mut root);
        pb_varint(26, 1_700_000_000_000, &mut root);
        put_blob(b"root-1", &root);
        connection
            .execute(
                "INSERT INTO meta (key, value) VALUES ('0', ?1)",
                params![
                    serde_json::json!({
                        "latestRootBlobId": encode_hex(b"root-1"),
                        "createdAt": 1_700_000_000_000_i64,
                        "lastUsedModel": "cursor-model"
                    })
                    .to_string()
                    .as_bytes()
                ],
            )
            .unwrap();
        drop(connection);

        let summary = parse_cursor_summary(&database, &session_dir, "cursor-1")
            .unwrap()
            .unwrap();
        assert_eq!(summary.workspace_root.as_deref(), Some("/work/cursor"));
        assert_eq!(summary.message_count, 2);
        let timeline = parse_cursor_timeline(&database).unwrap();
        assert_eq!(timeline.len(), 3);
        assert!(matches!(
            &timeline[2].payload,
            TimelinePayload::ToolCall(tool)
                if tool.tool_name == "read"
                    && tool.input_summary.as_deref().is_some_and(|input| input.contains("src/main.rs"))
                    && tool.output_summary.as_deref() == Some("file contents")
                    && tool.status == ToolCallStatus::Completed
        ));
    }

    #[test]
    fn antigravity_1_5_32_imports_without_meta_uses_summaries_and_filters_subagents() {
        let temp = tempfile::tempdir().unwrap();
        let cli_root = temp.path().join("antigravity-cli");
        let conv_dir = cli_root.join("conversations");
        fs::create_dir_all(&conv_dir).unwrap();

        let create_conv_db = |name: &str, prompt: &str, blob: Option<&[u8]>| {
            let db_path = conv_dir.join(format!("{name}.db"));
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_payload BLOB NOT NULL);
                 CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB NOT NULL);",
            )
            .unwrap();
            let mut input = Vec::new();
            pb_string(1, prompt, &mut input);
            let mut user_step = Vec::new();
            pb_bytes(19, &input, &mut user_step);
            let mut planner = Vec::new();
            pb_string(1, "done", &mut planner);
            let mut agent_step = Vec::new();
            pb_bytes(20, &planner, &mut agent_step);
            conn.execute(
                "INSERT INTO steps (idx, step_payload) VALUES (0, ?1), (1, ?2)",
                params![user_step, agent_step],
            )
            .unwrap();
            if let Some(blob) = blob {
                conn.execute(
                    "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
                    params![blob],
                )
                .unwrap();
            }
        };

        // root-1: no .meta file, enriched by conversation_summaries.db
        let mut blob_root_1 = Vec::new();
        pb_string(7, "file:///work/from-blob", &mut blob_root_1);
        create_conv_db("root-1", "raw first prompt", Some(&blob_root_1));

        // root-2: no .meta file and absent from conversation_summaries.db; recovers
        // percent-encoded workspace from trajectory_metadata_blob field 1 -> field 1.
        let mut nested_workspace = Vec::new();
        pb_string(1, "file:///work/my%20repo", &mut nested_workspace);
        let mut blob_root_2 = Vec::new();
        pb_bytes(1, &nested_workspace, &mut blob_root_2);
        create_conv_db("root-2", "inspect blob fallback", Some(&blob_root_2));

        // sub-1: subagent trajectory that must be filtered out of the picker.
        create_conv_db("sub-1", "subagent task", Some(&blob_root_1));

        let summaries_db = cli_root.join("conversation_summaries.db");
        {
            let conn = Connection::open(&summaries_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversation_summaries (
                    conversation_id TEXT PRIMARY KEY,
                    title TEXT,
                    workspace_uris TEXT,
                    last_modified_time TEXT,
                    parent_conversation_id TEXT,
                    nesting_depth INTEGER
                );
                INSERT INTO conversation_summaries VALUES (
                    'root-1',
                    'Refactor Auth Flow',
                    '[\"file:///work/from-summary\"]',
                    '2026-12-19 10:00:00.123456+00:00',
                    '',
                    0
                );
                INSERT INTO conversation_summaries VALUES (
                    'sub-1',
                    'Worker',
                    '[\"file:///work/from-summary\"]',
                    '2026-12-19 10:01:00+00:00',
                    'root-1',
                    1
                );",
            )
            .unwrap();
        }

        // Point scanner at legacy `antigravity-acp` root; dual-dir scanning must
        // pick up `antigravity-cli` alongside it.
        let roots = vec![LocalHistorySourceRoot {
            source: LocalHistorySource::Antigravity,
            root: temp.path().join("antigravity-acp"),
        }];
        let scan = scan_local_history_from(&roots, &[]);
        assert_eq!(scan.total_sessions, 2);

        let sessions: std::collections::HashMap<String, LocalHistorySessionSummary> = scan
            .folders
            .iter()
            .flat_map(|folder| folder.sessions.iter())
            .map(|item| (item.summary.key.external_id.clone(), item.summary.clone()))
            .collect();
        assert!(!sessions.contains_key("sub-1"));

        let root1 = sessions.get("root-1").expect("root-1 present");
        assert_eq!(root1.title, "Refactor Auth Flow");
        assert_eq!(root1.workspace_root.as_deref(), Some("/work/from-summary"));
        assert!(root1.updated_at_ms.is_some());

        let root2 = sessions.get("root-2").expect("root-2 present");
        assert_eq!(root2.title, "inspect blob fallback");
        assert_eq!(root2.workspace_root.as_deref(), Some("/work/my repo"));

        // Materializing root-1 and root-2 preserves workspace_root and timeline.
        let mat1 = materialize_local_history_from(&root1.key.clone().into(), &roots).unwrap();
        assert_eq!(mat1.summary.title, "Refactor Auth Flow");
        assert_eq!(
            mat1.summary.workspace_root.as_deref(),
            Some("/work/from-summary")
        );
        assert_eq!(mat1.timeline.len(), 2);

        let mat2 = materialize_local_history_from(&root2.key.clone().into(), &roots).unwrap();
        assert_eq!(
            mat2.summary.workspace_root.as_deref(),
            Some("/work/my repo")
        );
        assert_eq!(mat2.timeline.len(), 2);

        // Zero Go timestamp is ignored; Windows file URI decodes cleanly.
        assert_eq!(
            parse_antigravity_summary_timestamp("0001-01-01 00:00:00+00:00"),
            None
        );
        assert_eq!(
            antigravity_file_uri_to_path("file:///C:/Users/dev/vibex"),
            Some("C:/Users/dev/vibex".to_string())
        );
    }

    #[test]
    fn high_frequency_new_sources_scan_and_materialize() {
        let temp = tempfile::tempdir().unwrap();

        // 1. Qwen Code (modern projects/<sanitized>/chats/*.jsonl + legacy tmp/*/chats/session-*.json)
        let qwen_root = temp.path().join("qwen");
        let qwen_chats = qwen_root.join("projects").join("-work-qwen").join("chats");
        fs::create_dir_all(&qwen_chats).unwrap();
        fs::write(
            qwen_chats.join("qwen-sess-1.jsonl"),
            concat!(
                "{\"sessionId\":\"qwen-sess-1\",\"cwd\":\"/work/qwen\",\"timestamp\":\"2026-12-20T10:00:00Z\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"fix qwen parser\"}}\n",
                "{\"sessionId\":\"qwen-sess-1\",\"cwd\":\"/work/qwen\",\"timestamp\":\"2026-12-20T10:01:00Z\",\"type\":\"assistant\",\"model\":\"qwen3-coder\",\"message\":{\"role\":\"assistant\",\"content\":\"done\"}}\n"
            ),
        )
        .unwrap();

        // 2. OMP (flat v2 Pi-family JSONL) & 3. Kimchi (nested Pi-family JSONL)
        let omp_root = temp.path().join("omp");
        fs::create_dir_all(&omp_root).unwrap();
        fs::write(
            omp_root.join("omp-1.jsonl"),
            concat!(
                "{\"type\":\"session\",\"id\":\"omp-sess-1\",\"cwd\":\"/work/omp\",\"timestamp\":1766224800000}\n",
                "{\"type\":\"model_change\",\"model\":\"claude-sonnet-4-6\"}\n",
                "{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"check omp\"}],\"timestamp\":1766224810000}\n",
                "{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"checked\"}],\"timestamp\":1766224820000}\n"
            ),
        )
        .unwrap();
        let kimchi_root = temp.path().join("kimchi");
        fs::create_dir_all(&kimchi_root).unwrap();
        fs::write(
            kimchi_root.join("kimchi-1.jsonl"),
            concat!(
                "{\"type\":\"session\",\"id\":\"kimchi-sess-1\",\"cwd\":\"/work/kimchi\",\"timestamp\":1766224800000}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hello kimchi\"},\"timestamp\":1766224810000}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":\"hi\"},\"timestamp\":1766224820000}\n"
            ),
        )
        .unwrap();

        // 4. Kilo (OpenCode-family kilo.db with `part` table)
        let kilo_root = temp.path().join("kilo");
        fs::create_dir_all(&kilo_root).unwrap();
        {
            let conn = Connection::open(kilo_root.join("kilo.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER, parent_id TEXT);
                 CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT, time_created INTEGER);
                 CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT, data TEXT, time_created INTEGER);
                 INSERT INTO session VALUES ('kilo-1', '/work/kilo', 'Kilo Task', 1766224800, 1766224860, NULL);
                 INSERT INTO message VALUES ('m1', 'kilo-1', '{\"role\":\"user\"}', 1766224810);
                 INSERT INTO message VALUES ('m2', 'kilo-1', '{\"role\":\"assistant\",\"modelID\":\"kilo/claude\"}', 1766224820);
                 INSERT INTO part VALUES ('p1', 'm1', 'kilo-1', '{\"type\":\"text\",\"text\":\"add tests\"}', 1766224810);
                 INSERT INTO part VALUES ('p2', 'm2', 'kilo-1', '{\"type\":\"text\",\"text\":\"tests added\"}', 1766224820);",
            )
            .unwrap();
        }

        // 5. Goose (SQLite sessions.db + legacy JSONL)
        let goose_root = temp.path().join("goose");
        fs::create_dir_all(&goose_root).unwrap();
        {
            let conn = Connection::open(goose_root.join("sessions.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, description TEXT, working_dir TEXT, provider_name TEXT, model_config_json TEXT, created_at TEXT, updated_at TEXT);
                 CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, role TEXT, content_json TEXT, timestamp TEXT);
                 INSERT INTO sessions VALUES ('goose-1', 'Goose Migration', '/work/goose', 'anthropic', '{\"model_name\":\"claude-sonnet-4-6\"}', '2026-12-20 10:00:00', '2026-12-20 10:05:00');
                 INSERT INTO messages (session_id, role, content_json, timestamp) VALUES ('goose-1', 'user', '[{\"type\":\"text\",\"text\":\"migrate schema\"}]', '2026-12-20 10:00:10');
                 INSERT INTO messages (session_id, role, content_json, timestamp) VALUES ('goose-1', 'assistant', '[{\"type\":\"text\",\"text\":\"migrated\"}]', '2026-12-20 10:00:20');",
            )
            .unwrap();
        }

        // 6. Cagent / Docker Agent (session.db with sessions + session_items)
        let cagent_root = temp.path().join("cagent");
        fs::create_dir_all(&cagent_root).unwrap();
        {
            let conn = Connection::open(cagent_root.join("session.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, working_dir TEXT, created_at TEXT, parent_id TEXT, agent_model_overrides TEXT);
                 CREATE TABLE session_items (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, message_data TEXT, created_at TEXT);
                 INSERT INTO sessions VALUES ('cagent-1', 'Docker Build Fix', '/work/cagent', '2026-12-20T10:00:00Z', NULL, '{\"root\":\"openai/gpt-5\"}');
                 INSERT INTO session_items (session_id, message_data, created_at) VALUES ('cagent-1', '{\"role\":\"user\",\"content\":\"fix dockerfile\"}', '2026-12-20T10:00:05Z');
                 INSERT INTO session_items (session_id, message_data, created_at) VALUES ('cagent-1', '{\"role\":\"assistant\",\"content\":\"fixed\"}', '2026-12-20T10:00:10Z');",
            )
            .unwrap();
        }

        // 7. Factory Droid (~/.factory/sessions/<encoded>/<uuid>.jsonl + .settings.json)
        let droid_root = temp.path().join("factory");
        let droid_dir = droid_root.join("sessions").join("-work-droid");
        fs::create_dir_all(&droid_dir).unwrap();
        fs::write(
            droid_dir.join("droid-1.settings.json"),
            "{\"model\":\"claude-opus-4-6\"}",
        )
        .unwrap();
        fs::write(
            droid_dir.join("droid-1.jsonl"),
            concat!(
                "{\"type\":\"session_start\",\"id\":\"droid-1\",\"title\":\"Droid Audit\",\"cwd\":\"/work/droid\",\"timestamp\":\"2026-12-20T10:00:00Z\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"audit crate\"},\"timestamp\":\"2026-12-20T10:00:05Z\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"all clear\"},\"timestamp\":\"2026-12-20T10:00:10Z\"}\n"
            ),
        )
        .unwrap();

        // 8. Qoder & 9. Qoder CN (Claude-style ~/.qoder/projects/<project>/*.jsonl)
        let qoder_root = temp.path().join("qoder");
        let qoder_proj = qoder_root.join("projects").join("-work-qoder");
        fs::create_dir_all(&qoder_proj).unwrap();
        fs::write(
            qoder_proj.join("qoder-1.jsonl"),
            concat!(
                "{\"type\":\"user\",\"sessionId\":\"qoder-1\",\"cwd\":\"/work/qoder\",\"timestamp\":\"2026-12-20T10:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"hello qoder\"}}\n",
                "{\"type\":\"assistant\",\"sessionId\":\"qoder-1\",\"cwd\":\"/work/qoder\",\"timestamp\":\"2026-12-20T10:00:05Z\",\"message\":{\"role\":\"assistant\",\"model\":\"qwen-max\",\"content\":\"hi\"}}\n"
            ),
        )
        .unwrap();
        let qoder_cn_root = temp.path().join("qoder-cn");
        let qoder_cn_proj = qoder_cn_root.join("projects").join("-work-qodercn");
        fs::create_dir_all(&qoder_cn_proj).unwrap();
        fs::write(
            qoder_cn_proj.join("qodercn-1.jsonl"),
            concat!(
                "{\"type\":\"user\",\"sessionId\":\"qodercn-1\",\"cwd\":\"/work/qodercn\",\"timestamp\":\"2026-12-20T10:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"hello qoder cn\"}}\n",
                "{\"type\":\"assistant\",\"sessionId\":\"qodercn-1\",\"cwd\":\"/work/qodercn\",\"timestamp\":\"2026-12-20T10:00:05Z\",\"message\":{\"role\":\"assistant\",\"model\":\"qwen-max\",\"content\":\"hi cn\"}}\n"
            ),
        )
        .unwrap();

        let roots = vec![
            LocalHistorySourceRoot {
                source: LocalHistorySource::QwenCode,
                root: qwen_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::Omp,
                root: omp_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::Kimchi,
                root: kimchi_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::Kilo,
                root: kilo_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::Goose,
                root: goose_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::Cagent,
                root: cagent_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::FactoryDroid,
                root: droid_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::Qoder,
                root: qoder_root,
            },
            LocalHistorySourceRoot {
                source: LocalHistorySource::QoderCn,
                root: qoder_cn_root,
            },
        ];

        let scan = scan_local_history_from(&roots, &[]);
        assert_eq!(scan.total_sessions, 9);
        assert_eq!(scan.unassigned_count, 0);
        for folder in &scan.folders {
            for item in &folder.sessions {
                let mat = materialize_local_history_from(&item.summary.key.clone().into(), &roots)
                    .unwrap_or_else(|err| {
                        panic!("failed to materialize {:?}: {err:?}", item.summary.key)
                    });
                assert_eq!(
                    mat.timeline.len(),
                    2,
                    "expected 2 timeline entries for {:?}",
                    item.summary.key
                );
            }
        }
    }

    #[test]
    fn bounded_lru_cache_evicts_least_recently_used_and_retains_hot_entries() {
        let mut cache = BoundedLruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("c", 3);
        assert_eq!(cache.len(), 3);

        // Touching "a" makes it the most recently used, so "b" is now LRU.
        assert_eq!(cache.get(&"a"), Some(&1));
        cache.insert("d", 4);
        assert_eq!(cache.len(), 3);
        assert!(cache.contains_key(&"a"));
        assert!(!cache.contains_key(&"b"));
        assert!(cache.contains_key(&"c"));
        assert!(cache.contains_key(&"d"));

        // Re-inserting "c" refreshes its recency and updates its value, making "a" LRU.
        cache.insert("c", 30);
        assert_eq!(cache.get(&"c"), Some(&30));
        cache.insert("e", 5);
        assert_eq!(cache.len(), 3);
        assert!(!cache.contains_key(&"a"));
        assert!(cache.contains_key(&"c"));
        assert!(cache.contains_key(&"d"));
        assert!(cache.contains_key(&"e"));

        // Capacity 1 replaces cleanly without corrupting head/tail links.
        let mut single = BoundedLruCache::new(1);
        single.insert("x", 10);
        single.insert("y", 20);
        assert_eq!(single.len(), 1);
        assert!(!single.contains_key(&"x"));
        assert_eq!(single.get(&"y"), Some(&20));
    }

    #[test]
    fn for_each_jsonl_bounded_skips_oversized_lines_and_parses_surrounding_records() {
        let mut payload = Vec::new();
        payload.extend_from_slice(br#"{"seq":1,"text":"before"}"#);
        payload.push(b'\n');
        // Oversized valid JSON line exceeding the 128-byte cap across many BufReader chunks.
        payload.extend_from_slice(br#"{"seq":99,"blob":""#);
        payload.extend(std::iter::repeat_n(b'x', 4_096));
        payload.extend_from_slice(br#""}"#);
        payload.push(b'\n');
        // Valid CRLF line immediately after the oversized line.
        payload.extend_from_slice(br#"{"seq":2,"text":"after-crlf"}"#);
        payload.extend_from_slice(b"\r\n");
        // Oversized binary/non-UTF-8 line must also drain safely without erroring.
        payload.extend(std::iter::repeat_n(0xFFu8, 1_024));
        payload.push(b'\n');
        // Final valid line at EOF with no trailing newline.
        payload.extend_from_slice(br#"{"seq":3,"text":"eof"}"#);

        let reader = BufReader::with_capacity(32, std::io::Cursor::new(payload));
        let mut seqs = Vec::new();
        for_each_jsonl_bounded(reader, 128, |value| {
            if let Some(seq) = value.get("seq").and_then(Value::as_i64) {
                seqs.push(seq);
            }
        })
        .expect("bounded JSONL reader succeeds");
        assert_eq!(seqs, vec![1, 2, 3]);

        // An oversized line with no trailing newline at EOF is discarded cleanly.
        let mut eof_oversized = Vec::new();
        eof_oversized.extend_from_slice(br#"{"seq":10}"#);
        eof_oversized.push(b'\n');
        eof_oversized.extend(std::iter::repeat_n(b'a', 512));
        let mut eof_seqs = Vec::new();
        for_each_jsonl_bounded(
            BufReader::with_capacity(16, std::io::Cursor::new(eof_oversized)),
            64,
            |value| {
                if let Some(seq) = value.get("seq").and_then(Value::as_i64) {
                    eof_seqs.push(seq);
                }
            },
        )
        .expect("oversized EOF line does not error");
        assert_eq!(eof_seqs, vec![10]);
    }

    #[test]
    fn read_kimi_session_log_model_streams_bounded_and_rejects_symlinks_and_fifos() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        let log_path = logs.join("kimi-code.log");

        // Early extraction after an overlong (> 64 KiB) line and an empty `model=` entry.
        let mut payload = Vec::new();
        payload.extend_from_slice(b"2026-01-01 INFO boot ");
        payload.extend(std::iter::repeat_n(b'x', MAX_KIMI_LOG_LINE_BYTES + 2_048));
        payload.push(b'\n');
        payload.extend_from_slice(b"2026-01-01 INFO llm config model=   \n");
        payload
            .extend_from_slice(b"2026-01-01 INFO llm config model=kimi-k2-thinking temp=0.2\r\n");
        payload.extend_from_slice(b"2026-01-01 INFO llm config model=should-not-override\n");
        fs::write(&log_path, &payload).unwrap();
        assert_eq!(
            read_kimi_session_log_model(dir.path()).as_deref(),
            Some("kimi-k2-thinking")
        );

        // Stops cleanly once past the 4 MiB scan cap without scanning the rest of the file.
        let mut capped_payload = Vec::with_capacity(MAX_KIMI_LOG_SCAN_BYTES + 128);
        let filler_line = b"2026-01-01 INFO heartbeat 0123456789abcdef0123456789abcdef\n";
        while capped_payload.len() <= MAX_KIMI_LOG_SCAN_BYTES {
            capped_payload.extend_from_slice(filler_line);
        }
        capped_payload.extend_from_slice(b"2026-01-01 INFO llm config model=past-4mib-cap\n");
        fs::write(&log_path, &capped_payload).unwrap();
        assert_eq!(read_kimi_session_log_model(dir.path()), None);

        // Directory at log path is rejected.
        fs::remove_file(&log_path).unwrap();
        fs::create_dir(&log_path).unwrap();
        assert_eq!(read_kimi_session_log_model(dir.path()), None);
        fs::remove_dir(&log_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            assert_ne!(unix_o_nofollow_flag(), 0);
            assert_ne!(unix_o_nonblock_flag(), 0);

            // Symlinked log file must be rejected.
            let outside = dir.path().join("outside.log");
            fs::write(
                &outside,
                "2026-01-01 INFO llm config model=symlink-target\n",
            )
            .unwrap();
            symlink(&outside, &log_path).unwrap();
            assert_eq!(read_kimi_session_log_model(dir.path()), None);
            fs::remove_file(&log_path).unwrap();

            // FIFO at log path must be rejected immediately without blocking.
            if std::process::Command::new("mkfifo")
                .arg(&log_path)
                .status()
                .is_ok_and(|status| status.success())
            {
                assert_eq!(read_kimi_session_log_model(dir.path()), None);
                fs::remove_file(&log_path).unwrap();
            }
        }
    }

    #[test]
    fn gemini_document_and_workspace_reject_oversized_dirs_symlinks_and_fifos() {
        let root = tempfile::tempdir().unwrap();
        let alias_dir = root.path().join("tmp").join("proj-a");
        let chats = alias_dir.join("chats");
        fs::create_dir_all(&chats).unwrap();

        // Valid JSON and JSONL Gemini transcripts still parse cleanly.
        let valid_json = chats.join("session-1.json");
        fs::write(
            &valid_json,
            r#"{"sessionId":"s1","messages":[{"id":"m1","type":"user","content":"hi"}]}"#,
        )
        .unwrap();
        let parsed_json = parse_gemini_document(&valid_json).expect("valid gemini json");
        assert_eq!(parsed_json["sessionId"], "s1");

        let valid_jsonl = chats.join("session-2.jsonl");
        fs::write(
            &valid_jsonl,
            "{\"sessionId\":\"s2\"}\n{\"id\":\"m1\",\"type\":\"user\",\"content\":\"hello\"}\n",
        )
        .unwrap();
        let parsed_jsonl = parse_gemini_document(&valid_jsonl).expect("valid gemini jsonl");
        assert_eq!(parsed_jsonl["sessionId"], "s2");
        assert_eq!(parsed_jsonl["messages"].as_array().unwrap().len(), 1);

        // Directory and oversized files are rejected by parse_gemini_document.
        let dir_as_doc = chats.join("session-dir.json");
        fs::create_dir(&dir_as_doc).unwrap();
        assert!(parse_gemini_document(&dir_as_doc).is_err());

        let oversized_doc = chats.join("session-huge.json");
        fs::File::create(&oversized_doc)
            .unwrap()
            .set_len(MAX_JSON_DOCUMENT_BYTES as u64 + 1)
            .unwrap();
        assert!(parse_gemini_document(&oversized_doc).is_err());
        assert!(parse_gemini_document_with_limit(&valid_jsonl, 16).is_err());

        // Valid .project_root resolves workspace; oversized or directory .project_root is ignored.
        let project_root = alias_dir.join(".project_root");
        fs::write(&project_root, "/workspace/demo\n").unwrap();
        assert_eq!(
            gemini_workspace(root.path(), &alias_dir).as_deref(),
            Some("/workspace/demo")
        );

        fs::write(&project_root, "x".repeat(MAX_GEMINI_PROJECT_ROOT_BYTES + 1)).unwrap();
        assert_eq!(gemini_workspace(root.path(), &alias_dir), None);

        fs::remove_file(&project_root).unwrap();
        fs::create_dir(&project_root).unwrap();
        assert_eq!(gemini_workspace(root.path(), &alias_dir), None);
        fs::remove_dir(&project_root).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlinks are rejected for both parse_gemini_document and .project_root.
            let linked_doc = chats.join("session-link.json");
            symlink(&valid_json, &linked_doc).unwrap();
            assert!(parse_gemini_document(&linked_doc).is_err());

            let outside_root = root.path().join("outside-project-root");
            fs::write(&outside_root, "/workspace/leaked\n").unwrap();
            symlink(&outside_root, &project_root).unwrap();
            assert_eq!(gemini_workspace(root.path(), &alias_dir), None);
            fs::remove_file(&project_root).unwrap();

            // FIFOs are rejected immediately without blocking.
            let fifo_doc = chats.join("session-fifo.json");
            if std::process::Command::new("mkfifo")
                .arg(&fifo_doc)
                .status()
                .is_ok_and(|status| status.success())
            {
                assert!(parse_gemini_document(&fifo_doc).is_err());
            }
            if std::process::Command::new("mkfifo")
                .arg(&project_root)
                .status()
                .is_ok_and(|status| status.success())
            {
                assert_eq!(gemini_workspace(root.path(), &alias_dir), None);
            }
        }
    }

    #[test]
    fn json_file_and_deepseek_attachment_reject_oversize_directories_symlinks_and_fifos() {
        let root = tempfile::tempdir().unwrap();

        // 1. read_regular_file_bytes_bounded exact-limit check.
        let exact = root.path().join("exact.bin");
        fs::write(&exact, vec![b'k'; 32]).unwrap();
        assert_eq!(
            read_regular_file_bytes_bounded(&exact, 32, false).unwrap(),
            vec![b'k'; 32]
        );
        assert!(read_regular_file_bytes_bounded(&exact, 31, false).is_err());

        // 2. json_file: valid regular file, oversized (> 32 MiB), directory, symlink, FIFO.
        let valid_json = root.path().join("valid.json");
        fs::write(&valid_json, br#"{"ok":true,"count":7}"#).unwrap();
        let parsed = json_file(&valid_json).expect("valid json_file");
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["count"], 7);

        let oversized_json = root.path().join("oversized.json");
        fs::File::create(&oversized_json)
            .unwrap()
            .set_len(MAX_JSON_DOCUMENT_BYTES as u64 + 1)
            .unwrap();
        assert!(json_file(&oversized_json).is_err());

        let dir_json = root.path().join("dir.json");
        fs::create_dir(&dir_json).unwrap();
        assert!(json_file(&dir_json).is_err());

        // 3. DeepSeek attachment object reader: valid, empty, oversized (> 8 MiB), dir, symlink, FIFO.
        let attachments_root = root.path().join("attachments");
        let hex = "a".repeat(64);
        let object_dir = attachments_root.join("objects").join(&hex[..2]);
        fs::create_dir_all(&object_dir).unwrap();
        let object_path = object_dir.join(&hex);
        let item = serde_json::json!({
            "type": "image",
            "attachment": {
                "attachmentId": format!("sha256:{hex}"),
                "mediaType": "image/png",
                "name": "shot.png"
            }
        });

        fs::write(&object_path, b"png-bytes").unwrap();
        let loaded = deepseek_image_attachment(&item, Some(&attachments_root)).unwrap();
        assert_eq!(
            loaded.uri.as_deref(),
            Some("data:image/png;base64,cG5nLWJ5dGVz")
        );

        fs::write(&object_path, b"").unwrap();
        let empty = deepseek_image_attachment(&item, Some(&attachments_root)).unwrap();
        assert_eq!(empty.uri, None);

        fs::File::create(&object_path)
            .unwrap()
            .set_len(MAX_DEEPSEEK_ATTACHMENT_BYTES as u64 + 1)
            .unwrap();
        let oversized = deepseek_image_attachment(&item, Some(&attachments_root)).unwrap();
        assert_eq!(oversized.uri, None);
        fs::remove_file(&object_path).unwrap();

        fs::create_dir(&object_path).unwrap();
        let dir_attachment = deepseek_image_attachment(&item, Some(&attachments_root)).unwrap();
        assert_eq!(dir_attachment.uri, None);
        fs::remove_dir(&object_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let linked_json = root.path().join("link.json");
            symlink(&valid_json, &linked_json).unwrap();
            assert!(json_file(&linked_json).is_err());

            let outside_object = root.path().join("outside.png");
            fs::write(&outside_object, b"secret-png").unwrap();
            symlink(&outside_object, &object_path).unwrap();
            let linked_attachment =
                deepseek_image_attachment(&item, Some(&attachments_root)).unwrap();
            assert_eq!(linked_attachment.uri, None);
            fs::remove_file(&object_path).unwrap();

            let fifo_json = root.path().join("fifo.json");
            if std::process::Command::new("mkfifo")
                .arg(&fifo_json)
                .status()
                .is_ok_and(|status| status.success())
            {
                assert!(json_file(&fifo_json).is_err());
            }

            if std::process::Command::new("mkfifo")
                .arg(&object_path)
                .status()
                .is_ok_and(|status| status.success())
            {
                let fifo_attachment =
                    deepseek_image_attachment(&item, Some(&attachments_root)).unwrap();
                assert_eq!(fifo_attachment.uri, None);
            }
        }
    }
}
