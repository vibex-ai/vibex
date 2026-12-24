//! Local development directory file watcher (`notify`) with debounced hot
//! reload and mandatory permission-expansion re-approval gating.
//!
//! When a `LocalDirectory` or `AiAuthored` plugin is modified on disk:
//! - Manifest validation runs via `PluginManifest::validate()`.
//! - `compute_plugin_update_delta(&approved_manifest, &next_manifest)` checks
//!   whether permissions, MCP servers, or agent tools expanded.
//! - Unchanged permissions trigger [`PluginDevWatchEvent::HotReload`] in place.
//! - Expanded permissions emit [`PluginDevWatchEvent::PermissionsChanged`] so
//!   mounted views pause behind `PendingApproval` until the user explicitly
//!   approves the delta.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_channel::mpsc::UnboundedSender;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};
use sha2::{Digest as _, Sha256};
use vibex_core::{
    PluginCheckFinding, PluginCheckSeverity, PluginId, PluginManifest, PluginUpdateDelta,
    compute_plugin_update_delta,
};

const DEV_WATCH_DEBOUNCE: Duration = Duration::from_millis(250);

/// Result emitted when a watched local plugin directory changes on disk.
#[derive(Debug, Clone)]
pub enum PluginDevWatchEvent {
    HotReload {
        plugin_id: PluginId,
        manifest: Box<PluginManifest>,
        content_sha256: String,
        themes_changed: bool,
    },
    PermissionsChanged {
        plugin_id: PluginId,
        delta: Box<PluginUpdateDelta>,
        next_manifest: Box<PluginManifest>,
    },
    CheckFailed {
        plugin_id: PluginId,
        findings: Vec<PluginCheckFinding>,
    },
}

#[derive(Clone)]
struct WatchedPluginEntry {
    plugin_id: PluginId,
    directory: PathBuf,
    approved_manifest: PluginManifest,
    last_digest: String,
    last_theme_digest: String,
    pending_since: Option<Instant>,
}

/// Evaluates one local plugin directory against its last approved manifest and
/// digests. Exposed as a pure helper so both the live `notify` watcher and
/// deterministic unit tests share identical logic.
pub fn evaluate_local_plugin_change(
    plugin_id: &PluginId,
    directory: &Path,
    approved_manifest: &PluginManifest,
    previous_digest: &str,
    previous_theme_digest: &str,
) -> Option<(PluginDevWatchEvent, String, String)> {
    let manifest_path = directory.join("vibex-plugin.json");
    let raw_manifest = match fs::read_to_string(&manifest_path) {
        Ok(raw) => raw,
        Err(err) => {
            return Some((
                PluginDevWatchEvent::CheckFailed {
                    plugin_id: plugin_id.clone(),
                    findings: vec![PluginCheckFinding::error(
                        "plugin_manifest_missing",
                        Some("vibex-plugin.json"),
                        format!("failed to read vibex-plugin.json: {err}"),
                    )],
                },
                previous_digest.to_owned(),
                previous_theme_digest.to_owned(),
            ));
        }
    };

    let next_manifest: PluginManifest = match serde_json::from_str(&raw_manifest) {
        Ok(m) => m,
        Err(err) => {
            return Some((
                PluginDevWatchEvent::CheckFailed {
                    plugin_id: plugin_id.clone(),
                    findings: vec![PluginCheckFinding::error(
                        "plugin_manifest_invalid",
                        Some("vibex-plugin.json"),
                        format!("invalid manifest JSON: {err}"),
                    )],
                },
                previous_digest.to_owned(),
                previous_theme_digest.to_owned(),
            ));
        }
    };

    let findings = next_manifest.validate();
    if findings
        .iter()
        .any(|f| f.severity == PluginCheckSeverity::Error)
    {
        return Some((
            PluginDevWatchEvent::CheckFailed {
                plugin_id: plugin_id.clone(),
                findings,
            },
            previous_digest.to_owned(),
            previous_theme_digest.to_owned(),
        ));
    }

    let (digest, theme_digest) = compute_directory_digests(directory, &next_manifest);
    let delta = compute_plugin_update_delta(approved_manifest, &next_manifest);
    if delta.has_escalated_permissions {
        return Some((
            PluginDevWatchEvent::PermissionsChanged {
                plugin_id: plugin_id.clone(),
                delta: Box::new(delta),
                next_manifest: Box::new(next_manifest),
            },
            digest,
            theme_digest,
        ));
    }

    if digest == previous_digest && theme_digest == previous_theme_digest {
        return None;
    }

    let themes_changed = theme_digest != previous_theme_digest;
    Some((
        PluginDevWatchEvent::HotReload {
            plugin_id: plugin_id.clone(),
            manifest: Box::new(next_manifest),
            content_sha256: digest.clone(),
            themes_changed,
        },
        digest,
        theme_digest,
    ))
}

/// Manages `notify` recursive watches for attached local development plugins.
pub struct PluginDevWatcher {
    state: Arc<Mutex<HashMap<String, WatchedPluginEntry>>>,
    watcher: Option<RecommendedWatcher>,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
}

impl PluginDevWatcher {
    pub fn start(event_tx: UnboundedSender<PluginDevWatchEvent>) -> Self {
        let state: Arc<Mutex<HashMap<String, WatchedPluginEntry>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let notify_state = state.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                return;
            };
            if event.paths.is_empty() {
                return;
            }
            let now = Instant::now();
            let mut guard = notify_state.lock().unwrap_or_else(|e| e.into_inner());
            for entry in guard.values_mut() {
                if event.paths.iter().any(|p| p.starts_with(&entry.directory)) {
                    entry.pending_since = Some(now);
                }
            }
        })
        .ok();

        // Background debounce worker checks dirty plugins every 100ms.
        let poll_state = state.clone();
        let poll_stop = stop_flag.clone();
        let _ = std::thread::Builder::new()
            .name("vibex-plugin-dev-watch".to_owned())
            .spawn(move || {
                while !poll_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                    let due: Vec<(String, WatchedPluginEntry)> = {
                        let mut guard = poll_state.lock().unwrap_or_else(|e| e.into_inner());
                        let now = Instant::now();
                        let mut ready = Vec::new();
                        for (key, entry) in guard.iter_mut() {
                            if let Some(since) = entry.pending_since
                                && now.duration_since(since) >= DEV_WATCH_DEBOUNCE
                            {
                                entry.pending_since = None;
                                ready.push((key.clone(), entry.clone()));
                            }
                        }
                        ready
                    };
                    for (key, snapshot) in due {
                        if let Some((ev, next_digest, next_theme_digest)) =
                            evaluate_local_plugin_change(
                                &snapshot.plugin_id,
                                &snapshot.directory,
                                &snapshot.approved_manifest,
                                &snapshot.last_digest,
                                &snapshot.last_theme_digest,
                            )
                        {
                            {
                                let mut guard =
                                    poll_state.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(entry) = guard.get_mut(&key) {
                                    entry.last_digest = next_digest;
                                    entry.last_theme_digest = next_theme_digest;
                                }
                            }
                            if event_tx.unbounded_send(ev).is_err() {
                                return;
                            }
                        }
                    }
                }
            });

        Self {
            state,
            watcher,
            stop_flag,
        }
    }

    pub fn watch_plugin(
        &mut self,
        plugin_id: PluginId,
        directory: PathBuf,
        approved_manifest: PluginManifest,
    ) {
        if !directory.is_dir() {
            return;
        }
        let key = plugin_id.as_str().to_owned();
        let (last_digest, last_theme_digest) =
            compute_directory_digests(&directory, &approved_manifest);
        let already_same_dir = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get(&key)
                .is_some_and(|existing| existing.directory == directory)
        };
        if !already_same_dir && let Some(watcher) = &mut self.watcher {
            let _ = watcher.watch(&directory, RecursiveMode::Recursive);
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            key,
            WatchedPluginEntry {
                plugin_id,
                directory,
                approved_manifest,
                last_digest,
                last_theme_digest,
                pending_since: None,
            },
        );
    }

    pub fn unwatch_plugin(&mut self, plugin_id: &PluginId) {
        let removed = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(plugin_id.as_str())
        };
        if let (Some(entry), Some(watcher)) = (removed, &mut self.watcher) {
            let _ = watcher.unwatch(&entry.directory);
        }
    }

    pub fn approve_manifest(&self, plugin_id: &PluginId, manifest: PluginManifest) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(plugin_id.as_str()) {
            let (digest, theme_digest) = compute_directory_digests(&entry.directory, &manifest);
            entry.approved_manifest = manifest;
            entry.last_digest = digest;
            entry.last_theme_digest = theme_digest;
        }
    }
}

impl Drop for PluginDevWatcher {
    fn drop(&mut self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn compute_directory_digests(directory: &Path, manifest: &PluginManifest) -> (String, String) {
    let mut files = BTreeMap::new();
    collect_files_bounded(directory, directory, &mut files, 0);

    let mut all_hasher = Sha256::new();
    for (rel, bytes) in &files {
        all_hasher.update(rel.as_bytes());
        all_hasher.update([0u8]);
        all_hasher.update(bytes);
        all_hasher.update([0xffu8]);
    }
    let all_digest = hex_digest(all_hasher.finalize());

    let mut theme_hasher = Sha256::new();
    for contrib in &manifest.contributes.themes {
        theme_hasher.update(contrib.path.as_bytes());
        theme_hasher.update([0u8]);
        if let Some(bytes) = files.get(&contrib.path) {
            theme_hasher.update(bytes);
        }
        theme_hasher.update([0xffu8]);
    }
    let theme_digest = hex_digest(theme_hasher.finalize());
    (all_digest, theme_digest)
}

fn collect_files_bounded(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<u8>>,
    depth: usize,
) {
    if depth > 8 || out.len() >= 400 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 400 {
            break;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "node_modules" | "target" | ".DS_Store"
        ) {
            continue;
        }
        if meta.is_dir() {
            collect_files_bounded(root, &path, out, depth + 1);
        } else if meta.is_file()
            && meta.len() <= 2 * 1024 * 1024
            && let Ok(rel) = path.strip_prefix(root)
            && let Ok(bytes) = fs::read(&path)
        {
            let rel_key = rel.to_string_lossy().replace('\\', "/");
            out.insert(rel_key, bytes);
        }
    }
}

fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
