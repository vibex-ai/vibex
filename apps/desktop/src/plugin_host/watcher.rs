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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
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
///
/// The OS filesystem watcher and background debounce thread are started lazily
/// on the first [`Self::watch_plugin`] call so windows and deterministic GPUI
/// tests without attached local dev plugins spawn no background OS thread.
pub struct PluginDevWatcher {
    state: Arc<Mutex<HashMap<String, WatchedPluginEntry>>>,
    watcher: Option<RecommendedWatcher>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Kept on the owning thread so `close_channel` fires synchronously on the
    /// owner's thread after the worker thread exits and drops its clone.
    event_tx: UnboundedSender<PluginDevWatchEvent>,
}

impl PluginDevWatcher {
    pub fn start(event_tx: UnboundedSender<PluginDevWatchEvent>) -> Self {
        Self {
            state: Arc::new(Mutex::new(HashMap::new())),
            watcher: None,
            stop: Arc::new((Mutex::new(false), Condvar::new())),
            worker: None,
            event_tx,
        }
    }

    fn ensure_started(&mut self) {
        if self.worker.is_some() {
            return;
        }
        let notify_state = self.state.clone();
        self.watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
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

        // Background debounce worker checks dirty plugins every 100ms until
        // signaled to stop via `self.stop`.
        let poll_state = self.state.clone();
        let poll_stop = self.stop.clone();
        let worker_tx = self.event_tx.clone();
        self.worker = std::thread::Builder::new()
            .name("vibex-plugin-dev-watch".to_owned())
            .spawn(move || {
                let (lock, cvar) = &*poll_stop;
                loop {
                    let stopped = {
                        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if *guard {
                            true
                        } else {
                            let (guard, _) = cvar
                                .wait_timeout(guard, Duration::from_millis(100))
                                .unwrap_or_else(|e| e.into_inner());
                            *guard
                        }
                    };
                    if stopped {
                        return;
                    }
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
                            if worker_tx.unbounded_send(ev).is_err() {
                                return;
                            }
                        }
                    }
                }
            })
            .ok();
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
        let existing_dir = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.get(&key) {
                if existing.directory == directory
                    && existing.approved_manifest == approved_manifest
                {
                    return;
                }
                Some(existing.directory.clone())
            } else {
                None
            }
        };
        self.ensure_started();
        let (last_digest, last_theme_digest) =
            compute_directory_digests(&directory, &approved_manifest);
        if let Some(prev_dir) = existing_dir.as_ref()
            && prev_dir != &directory
            && let Some(watcher) = &mut self.watcher
        {
            let _ = watcher.unwatch(prev_dir);
        }
        if existing_dir.as_ref() != Some(&directory)
            && let Some(watcher) = &mut self.watcher
        {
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

    /// Unwatches any previously tracked plugin IDs that are no longer in
    /// `active_ids` (e.g. uninstalled or disabled local dev plugins).
    pub fn retain_plugins(&mut self, active_ids: &HashSet<&str>) {
        let removed_dirs: Vec<PathBuf> = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let stale_keys: Vec<String> = guard
                .keys()
                .filter(|k| !active_ids.contains(k.as_str()))
                .cloned()
                .collect();
            stale_keys
                .into_iter()
                .filter_map(|k| guard.remove(&k).map(|e| e.directory))
                .collect()
        };
        if let Some(watcher) = &mut self.watcher {
            for dir in removed_dirs {
                let _ = watcher.unwatch(&dir);
            }
        }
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
        let (lock, cvar) = &*self.stop;
        {
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
        }
        cvar.notify_all();
        // Drop the OS watcher first so no further notify callbacks fire.
        self.watcher.take();
        // Join the worker before `self.event_tx` drops so the worker's sender
        // clone drops while `self.event_tx` still holds the channel open; the
        // final `close_channel` then runs deterministically on the owner thread.
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_watcher_starts_lazily_and_closes_channel_on_owner_thread() {
        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        let watcher = PluginDevWatcher::start(tx);
        assert!(
            watcher.worker.is_none(),
            "idle watcher must not spawn an OS thread before watch_plugin is called"
        );
        assert!(watcher.watcher.is_none());
        drop(watcher);
        // Channel must already be closed synchronously on the owner thread.
        assert!(matches!(
            rx.try_recv(),
            Err(futures_channel::mpsc::TryRecvError::Closed)
        ));
    }

    #[test]
    fn dev_watcher_retains_active_plugins_and_preserves_pending_debounce_on_resync() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-watch-test-")
            .tempdir_in(base)
            .expect("tempdir");
        let manifest: PluginManifest = serde_json::from_value(serde_json::json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "acme.watch-demo",
            "slug": "watch-demo",
            "name": "Watch Demo",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "acme",
            "license": "MIT",
            "description": "demo",
            "category": "native_ui",
            "contributes": {},
            "capabilities": { "storage": true }
        }))
        .expect("manifest");
        let pid = manifest.id.clone();

        let (tx, _rx) = futures_channel::mpsc::unbounded();
        let mut watcher = PluginDevWatcher::start(tx);
        watcher.watch_plugin(pid.clone(), dir.path().to_path_buf(), manifest.clone());
        assert!(watcher.state.lock().unwrap().contains_key(pid.as_str()));

        // Simulate an in-flight debounce timer and re-sync identical plugin state;
        // watch_plugin must short-circuit without wiping pending_since.
        let marked = Instant::now();
        watcher
            .state
            .lock()
            .unwrap()
            .get_mut(pid.as_str())
            .unwrap()
            .pending_since = Some(marked);
        watcher.watch_plugin(pid.clone(), dir.path().to_path_buf(), manifest);
        assert_eq!(
            watcher
                .state
                .lock()
                .unwrap()
                .get(pid.as_str())
                .unwrap()
                .pending_since,
            Some(marked)
        );

        // Removing the plugin from the active set unwatches & prunes it cleanly.
        let empty = HashSet::new();
        watcher.retain_plugins(&empty);
        assert!(!watcher.state.lock().unwrap().contains_key(pid.as_str()));
    }
}
