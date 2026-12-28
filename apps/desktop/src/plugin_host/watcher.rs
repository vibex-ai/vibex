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

use super::router::{
    BoundedPluginUtf8ReadError, read_regular_file_bounded, read_regular_file_utf8_bounded,
};

const DEV_WATCH_DEBOUNCE: Duration = Duration::from_millis(250);
const MAX_PLUGIN_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_DEV_WATCH_DEPTH: usize = 8;
const MAX_DEV_WATCH_FILES: usize = 400;
const MAX_DEV_WATCH_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEV_WATCH_TOTAL_BYTES: usize = 32 * 1024 * 1024;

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
    let raw_manifest = match read_regular_file_utf8_bounded(
        &manifest_path,
        MAX_PLUGIN_MANIFEST_BYTES,
    ) {
        Ok(raw) => raw,
        Err(err) => {
            let (code, message) = match err {
                BoundedPluginUtf8ReadError::TooLarge => (
                    "plugin_manifest_invalid",
                    format!(
                        "vibex-plugin.json exceeds maximum size of {MAX_PLUGIN_MANIFEST_BYTES} bytes"
                    ),
                ),
                BoundedPluginUtf8ReadError::NotRegularFile => (
                    "plugin_manifest_invalid",
                    "vibex-plugin.json must be a regular non-symlink file".to_owned(),
                ),
                BoundedPluginUtf8ReadError::InvalidUtf8(utf8_err) => (
                    "plugin_manifest_invalid",
                    format!("vibex-plugin.json is not valid UTF-8: {utf8_err}"),
                ),
                BoundedPluginUtf8ReadError::Io(io_err) => (
                    "plugin_manifest_missing",
                    format!("failed to read vibex-plugin.json: {io_err}"),
                ),
            };
            return Some((
                PluginDevWatchEvent::CheckFailed {
                    plugin_id: plugin_id.clone(),
                    findings: vec![PluginCheckFinding::error(
                        code,
                        Some("vibex-plugin.json"),
                        message,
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

#[derive(Default)]
struct WatcherInner {
    stopped: bool,
    entries: HashMap<String, WatchedPluginEntry>,
    #[cfg(test)]
    worker_wakeups: usize,
}

/// Manages `notify` recursive watches for attached local development plugins.
///
/// The OS filesystem watcher and background debounce thread are started lazily
/// on the first [`Self::watch_plugin`] call so windows and deterministic GPUI
/// tests without attached local dev plugins spawn no background OS thread.
pub struct PluginDevWatcher {
    state: Arc<(Mutex<WatcherInner>, Condvar)>,
    watcher: Option<RecommendedWatcher>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Kept on the owning thread so `close_channel` fires synchronously on the
    /// owner's thread after the worker thread exits and drops its clone.
    event_tx: UnboundedSender<PluginDevWatchEvent>,
}

impl PluginDevWatcher {
    pub fn start(event_tx: UnboundedSender<PluginDevWatchEvent>) -> Self {
        Self {
            state: Arc::new((Mutex::new(WatcherInner::default()), Condvar::new())),
            watcher: None,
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
            if event.paths.is_empty()
                || matches!(
                    event.kind,
                    notify::EventKind::Access(kind)
                        if !matches!(
                            kind,
                            notify::event::AccessKind::Close(notify::event::AccessMode::Write)
                        )
                )
            {
                return;
            }
            let now = Instant::now();
            let (lock, cvar) = &*notify_state;
            let mut changed = false;
            {
                let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
                for entry in inner.entries.values_mut() {
                    if event.paths.iter().any(|p| p.starts_with(&entry.directory)) {
                        entry.pending_since = Some(now);
                        changed = true;
                    }
                }
            }
            if changed {
                cvar.notify_all();
            }
        })
        .ok();

        // Background debounce worker sleeps via `Condvar::wait` with zero
        // periodic wakeups while idle, and wakes immediately on notify events,
        // state changes, or stop.
        let worker_state = self.state.clone();
        let worker_tx = self.event_tx.clone();
        self.worker = std::thread::Builder::new()
            .name("vibex-plugin-dev-watch".to_owned())
            .spawn(move || {
                let (lock, cvar) = &*worker_state;
                loop {
                    let due: Vec<(String, WatchedPluginEntry)> = {
                        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if inner.stopped {
                                return;
                            }
                            let now = Instant::now();
                            let next_due = inner
                                .entries
                                .values()
                                .filter_map(|e| e.pending_since.map(|s| s + DEV_WATCH_DEBOUNCE))
                                .min();
                            match next_due {
                                None => {
                                    inner = cvar.wait(inner).unwrap_or_else(|e| e.into_inner());
                                    #[cfg(test)]
                                    {
                                        inner.worker_wakeups += 1;
                                    }
                                }
                                Some(deadline) if deadline > now => {
                                    let wait_dur = deadline.saturating_duration_since(now);
                                    let (next_inner, _) = cvar
                                        .wait_timeout(inner, wait_dur)
                                        .unwrap_or_else(|e| e.into_inner());
                                    inner = next_inner;
                                    #[cfg(test)]
                                    {
                                        inner.worker_wakeups += 1;
                                    }
                                }
                                Some(_) => {
                                    let mut ready = Vec::new();
                                    for (key, entry) in inner.entries.iter_mut() {
                                        if let Some(since) = entry.pending_since
                                            && since + DEV_WATCH_DEBOUNCE <= now
                                        {
                                            entry.pending_since = None;
                                            ready.push((key.clone(), entry.clone()));
                                        }
                                    }
                                    if !ready.is_empty() {
                                        break ready;
                                    }
                                }
                            }
                        }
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
                                let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(entry) = inner.entries.get_mut(&key) {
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
            let inner = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = inner.entries.get(&key) {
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
        {
            let mut inner = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries.insert(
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
        self.state.1.notify_all();
    }

    /// Unwatches any previously tracked plugin IDs that are no longer in
    /// `active_ids` (e.g. uninstalled or disabled local dev plugins).
    pub fn retain_plugins(&mut self, active_ids: &HashSet<&str>) {
        let removed_dirs: Vec<PathBuf> = {
            let mut inner = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            let stale_keys: Vec<String> = inner
                .entries
                .keys()
                .filter(|k| !active_ids.contains(k.as_str()))
                .cloned()
                .collect();
            stale_keys
                .into_iter()
                .filter_map(|k| inner.entries.remove(&k).map(|e| e.directory))
                .collect()
        };
        if !removed_dirs.is_empty() {
            self.state.1.notify_all();
        }
        if let Some(watcher) = &mut self.watcher {
            for dir in removed_dirs {
                let _ = watcher.unwatch(&dir);
            }
        }
    }

    pub fn unwatch_plugin(&mut self, plugin_id: &PluginId) {
        let removed = {
            let mut inner = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries.remove(plugin_id.as_str())
        };
        if let Some(entry) = removed {
            self.state.1.notify_all();
            if let Some(watcher) = &mut self.watcher {
                let _ = watcher.unwatch(&entry.directory);
            }
        }
    }

    pub fn approve_manifest(&self, plugin_id: &PluginId, manifest: PluginManifest) {
        let mut updated = false;
        {
            let mut inner = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = inner.entries.get_mut(plugin_id.as_str()) {
                let (digest, theme_digest) = compute_directory_digests(&entry.directory, &manifest);
                entry.approved_manifest = manifest;
                entry.last_digest = digest;
                entry.last_theme_digest = theme_digest;
                updated = true;
            }
        }
        if updated {
            self.state.1.notify_all();
        }
    }
}

impl Drop for PluginDevWatcher {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            inner.stopped = true;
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

fn hash_theme_asset_ref(
    directory: &Path,
    files: &BTreeMap<String, Vec<u8>>,
    rel: &str,
    theme_hasher: &mut Sha256,
) {
    theme_hasher.update(rel.as_bytes());
    theme_hasher.update([0u8]);
    if let Some(bytes) = files.get(rel) {
        theme_hasher.update(bytes);
    } else if vibex_core::is_safe_plugin_relative_path(rel)
        && let Ok(meta) = fs::symlink_metadata(directory.join(rel))
        && !meta.file_type().is_symlink()
        && meta.is_file()
    {
        // Large theme assets (for example >2 MiB wallpapers) exceed
        // `MAX_DEV_WATCH_FILE_BYTES` and are omitted from `files`; hash their
        // length and mtime so edits still trigger `themes_changed`.
        theme_hasher.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified()
            && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            theme_hasher.update(dur.as_nanos().to_le_bytes());
        }
    }
    theme_hasher.update([0xffu8]);
}

fn compute_directory_digests(directory: &Path, manifest: &PluginManifest) -> (String, String) {
    let mut files = BTreeMap::new();
    let mut total_bytes = 0usize;
    collect_files_bounded(directory, directory, &mut files, &mut total_bytes, 0);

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
        // Hash full Theme Pack v2 contribution metadata (wallpaper settings,
        // icon overrides, decorations, composer border & ambient effects) plus
        // the referenced palette JSON and visual asset files.
        if let Ok(meta_json) = serde_json::to_vec(contrib) {
            theme_hasher.update(&meta_json);
        }
        theme_hasher.update([0xfeu8]);
        hash_theme_asset_ref(directory, &files, &contrib.path, &mut theme_hasher);
        if let Some(wp) = contrib.wallpaper.as_ref() {
            if let Some(light) = wp.light.as_deref() {
                hash_theme_asset_ref(directory, &files, light, &mut theme_hasher);
            }
            if let Some(dark) = wp.dark.as_deref() {
                hash_theme_asset_ref(directory, &files, dark, &mut theme_hasher);
            }
        }
        for rel in contrib.icon_overrides.values() {
            hash_theme_asset_ref(directory, &files, rel, &mut theme_hasher);
        }
        for deco in &contrib.decorations {
            hash_theme_asset_ref(directory, &files, &deco.asset, &mut theme_hasher);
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
    total_bytes: &mut usize,
    depth: usize,
) {
    if depth > MAX_DEV_WATCH_DEPTH
        || out.len() >= MAX_DEV_WATCH_FILES
        || *total_bytes >= MAX_DEV_WATCH_TOTAL_BYTES
    {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_DEV_WATCH_FILES || *total_bytes >= MAX_DEV_WATCH_TOTAL_BYTES {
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
            collect_files_bounded(root, &path, out, total_bytes, depth + 1);
        } else if meta.is_file() {
            let remaining = MAX_DEV_WATCH_TOTAL_BYTES.saturating_sub(*total_bytes);
            if remaining == 0 {
                break;
            }
            let file_cap = MAX_DEV_WATCH_FILE_BYTES.min(remaining);
            if let Ok(rel) = path.strip_prefix(root)
                && let Ok(bytes) = read_regular_file_bounded(&path, file_cap)
            {
                *total_bytes = total_bytes.saturating_add(bytes.len());
                let rel_key = rel.to_string_lossy().replace('\\', "/");
                out.insert(rel_key, bytes);
            }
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
        assert!(
            watcher
                .state
                .0
                .lock()
                .unwrap()
                .entries
                .contains_key(pid.as_str())
        );

        // Simulate an in-flight debounce timer and re-sync identical plugin state;
        // watch_plugin must short-circuit without wiping pending_since.
        let marked = Instant::now();
        watcher
            .state
            .0
            .lock()
            .unwrap()
            .entries
            .get_mut(pid.as_str())
            .unwrap()
            .pending_since = Some(marked);
        watcher.watch_plugin(pid.clone(), dir.path().to_path_buf(), manifest);
        assert_eq!(
            watcher
                .state
                .0
                .lock()
                .unwrap()
                .entries
                .get(pid.as_str())
                .unwrap()
                .pending_since,
            Some(marked)
        );

        // Removing the plugin from the active set unwatches & prunes it cleanly.
        let empty = HashSet::new();
        watcher.retain_plugins(&empty);
        assert!(
            !watcher
                .state
                .0
                .lock()
                .unwrap()
                .entries
                .contains_key(pid.as_str())
        );
    }

    #[test]
    fn dev_watcher_sleeps_idle_without_wakeups_and_wakes_on_change_and_stop() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-watch-idle-")
            .tempdir_in(base)
            .expect("tempdir");

        let manifest_json = serde_json::json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "acme.watch-idle",
            "slug": "watch-idle",
            "name": "Watch Idle Demo",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "acme",
            "license": "MIT",
            "description": "idle wait test",
            "category": "native_ui",
            "contributes": {},
            "capabilities": { "storage": true }
        });
        fs::write(
            dir.path().join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest_json).unwrap(),
        )
        .expect("write manifest");
        fs::write(dir.path().join("entry.js"), "export const v = 1;").expect("write entry");
        let manifest: PluginManifest =
            serde_json::from_value(manifest_json).expect("parse manifest");
        let pid = manifest.id.clone();

        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        let mut watcher = PluginDevWatcher::start(tx);
        watcher.watch_plugin(pid.clone(), dir.path().to_path_buf(), manifest);

        // Wait until the worker enters idle `Condvar::wait` and any initial OS
        // filesystem events from fixture creation (e.g. macOS FSEvents replay)
        // have finished debouncing.
        let wait_for_idle_settle = |state: &Arc<(Mutex<WatcherInner>, Condvar)>| {
            let settle_deadline = Instant::now() + Duration::from_secs(2);
            let mut last = state.0.lock().unwrap().worker_wakeups;
            let mut quiet_since = Instant::now();
            while Instant::now() < settle_deadline {
                std::thread::sleep(Duration::from_millis(50));
                let inner = state.0.lock().unwrap();
                let busy = inner.entries.values().any(|e| e.pending_since.is_some());
                if busy || inner.worker_wakeups != last {
                    last = inner.worker_wakeups;
                    quiet_since = Instant::now();
                } else if quiet_since.elapsed() >= Duration::from_millis(200) {
                    return last;
                }
            }
            state.0.lock().unwrap().worker_wakeups
        };

        let wakeups_before = wait_for_idle_settle(&watcher.state);

        // While idle for 350ms, the worker must suffer ZERO periodic wakeups.
        std::thread::sleep(Duration::from_millis(350));
        let wakeups_after_idle = watcher.state.0.lock().unwrap().worker_wakeups;
        assert_eq!(
            wakeups_after_idle, wakeups_before,
            "idle watcher must not perform periodic wakeups"
        );

        // Modify a watched file and verify the notify callback immediately wakes the worker
        // and emits a debounced HotReload event.
        fs::write(dir.path().join("entry.js"), "export const v = 2;").expect("update entry");

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received = None;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(ev) => {
                    received = Some(ev);
                    break;
                }
                Err(futures_channel::mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(futures_channel::mpsc::TryRecvError::Closed) => break,
            }
        }
        assert!(
            matches!(
                received,
                Some(PluginDevWatchEvent::HotReload { ref plugin_id, .. }) if *plugin_id == pid
            ),
            "expected HotReload event after modifying watched file, got: {received:?}"
        );

        let wakeups_after_reload = watcher.state.0.lock().unwrap().worker_wakeups;
        assert!(
            wakeups_after_reload > wakeups_before,
            "worker should have woken to process notify event"
        );

        // Once settled back to idle, verify zero additional periodic wakeups.
        let settled_wakeups = wait_for_idle_settle(&watcher.state);
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(
            watcher.state.0.lock().unwrap().worker_wakeups,
            settled_wakeups,
            "worker must return to zero-wakeup idle wait after processing changes"
        );

        // Dropping the watcher must wake the sleeping worker and join immediately.
        let drop_start = Instant::now();
        drop(watcher);
        assert!(
            drop_start.elapsed() < Duration::from_millis(300),
            "dropping watcher must wake and join immediately"
        );
    }

    #[test]
    fn evaluate_local_plugin_change_rejects_symlink_and_oversized_manifests() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manifest_json = serde_json::json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "acme.watch-bounds",
            "slug": "watch-bounds",
            "name": "Watch Bounds",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "acme",
            "license": "MIT",
            "description": "bounds test",
            "category": "native_ui",
            "contributes": {},
            "capabilities": {}
        });
        let approved: PluginManifest =
            serde_json::from_value(manifest_json.clone()).expect("approved manifest");

        // Missing manifest reports plugin_manifest_missing.
        let (ev, _, _) = evaluate_local_plugin_change(&approved.id, dir.path(), &approved, "", "")
            .expect("missing manifest event");
        match ev {
            PluginDevWatchEvent::CheckFailed { findings, .. } => {
                assert_eq!(findings[0].code, "plugin_manifest_missing");
            }
            other => panic!("expected CheckFailed for missing manifest, got {other:?}"),
        }

        // Oversized manifest (> 1 MiB) reports plugin_manifest_invalid without reading unbounded bytes.
        let manifest_path = dir.path().join("vibex-plugin.json");
        let oversized = fs::File::create(&manifest_path).expect("create oversized manifest");
        oversized
            .set_len((MAX_PLUGIN_MANIFEST_BYTES as u64) + 1)
            .expect("extend manifest");
        drop(oversized);
        let (ev, _, _) = evaluate_local_plugin_change(&approved.id, dir.path(), &approved, "", "")
            .expect("oversized manifest event");
        match ev {
            PluginDevWatchEvent::CheckFailed { findings, .. } => {
                assert_eq!(findings[0].code, "plugin_manifest_invalid");
            }
            other => panic!("expected CheckFailed for oversized manifest, got {other:?}"),
        }

        #[cfg(unix)]
        {
            fs::remove_file(&manifest_path).expect("remove oversized manifest");
            let outside = dir.path().join("outside.json");
            fs::write(
                &outside,
                serde_json::to_string(&manifest_json).expect("serialize"),
            )
            .expect("write outside manifest");
            std::os::unix::fs::symlink(&outside, &manifest_path).expect("symlink manifest");
            let (ev, _, _) =
                evaluate_local_plugin_change(&approved.id, dir.path(), &approved, "", "")
                    .expect("symlink manifest event");
            match ev {
                PluginDevWatchEvent::CheckFailed { findings, .. } => {
                    assert_eq!(findings[0].code, "plugin_manifest_invalid");
                }
                other => panic!("expected CheckFailed for symlink manifest, got {other:?}"),
            }
        }
    }

    #[test]
    fn collect_files_bounded_enforces_per_file_cap_symlinks_and_cumulative_budget() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        // File exceeding per-file 2 MiB cap must be skipped.
        let over_single = root.join("over-single.bin");
        let f = fs::File::create(&over_single).expect("create over-single");
        f.set_len((MAX_DEV_WATCH_FILE_BYTES as u64) + 1)
            .expect("extend over-single");
        drop(f);

        // Symlinked file must be skipped.
        #[cfg(unix)]
        {
            let target = root.join("regular-small.txt");
            fs::write(&target, b"small").expect("write small");
            std::os::unix::fs::symlink(&target, root.join("symlinked.txt"))
                .expect("create symlink");
        }

        // 20 files of exactly 2 MiB each (40 MiB total) must stop within 32 MiB cumulative budget.
        for idx in 0..20 {
            let chunk = root.join(format!("chunk-{idx:02}.bin"));
            let f = fs::File::create(&chunk).expect("create chunk");
            f.set_len(MAX_DEV_WATCH_FILE_BYTES as u64)
                .expect("size chunk");
        }

        let mut out = BTreeMap::new();
        let mut total_bytes = 0usize;
        collect_files_bounded(root, root, &mut out, &mut total_bytes, 0);

        assert!(!out.contains_key("over-single.bin"));
        assert!(!out.contains_key("symlinked.txt"));
        let actual_sum: usize = out.values().map(Vec::len).sum();
        assert_eq!(actual_sum, total_bytes);
        assert!(
            actual_sum <= MAX_DEV_WATCH_TOTAL_BYTES,
            "cumulative bytes {actual_sum} exceeded budget {MAX_DEV_WATCH_TOTAL_BYTES}"
        );
        // At least 15 full 2 MiB chunks (or 16 if small file came after) were collected, and never all 20.
        let chunk_count = out.keys().filter(|k| k.starts_with("chunk-")).count();
        assert!(
            (15..=16).contains(&chunk_count),
            "expected 15..=16 2 MiB chunks within 32 MiB budget, got {chunk_count}"
        );
    }

    #[test]
    fn evaluate_local_plugin_change_detects_theme_v2_manifest_and_asset_edits() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-watch-theme-v2-")
            .tempdir_in(base)
            .expect("tempdir");
        fs::create_dir_all(dir.path().join("themes")).expect("themes");
        fs::create_dir_all(dir.path().join("assets")).expect("assets");
        fs::write(
            dir.path().join("themes/demo.json"),
            r#"{"schemaVersion":"vibex-theme-file.v1","themes":[]}"#,
        )
        .expect("theme json");
        fs::write(
            dir.path().join("assets/send.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="4"/></svg>"#,
        )
        .expect("svg v1");

        let manifest_v1 = serde_json::json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "local.watch-theme-v2",
            "slug": "watch-theme-v2",
            "name": "Watch Theme V2",
            "version": "0.1.0",
            "minVibexVersion": "0.2.0",
            "publisher": "local",
            "license": "MIT",
            "description": "progressive theme test",
            "category": "theme",
            "contributes": {
                "themes": [{
                    "path": "themes/demo.json",
                    "iconOverrides": { "composer_send": "assets/send.svg" }
                }]
            },
            "capabilities": { "theme": ["provide"] }
        });
        fs::write(
            dir.path().join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest_v1).unwrap(),
        )
        .expect("manifest v1");
        let approved: PluginManifest = serde_json::from_value(manifest_v1).expect("parse v1");
        let (digest_v1, theme_digest_v1) = compute_directory_digests(dir.path(), &approved);

        // 1. Adding ambient effects in `vibex-plugin.json` without editing `themes/demo.json`
        // must still set `themes_changed = true`.
        let manifest_v2 = serde_json::json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "local.watch-theme-v2",
            "slug": "watch-theme-v2",
            "name": "Watch Theme V2",
            "version": "0.1.0",
            "minVibexVersion": "0.2.0",
            "publisher": "local",
            "license": "MIT",
            "description": "progressive theme test",
            "category": "theme",
            "contributes": {
                "themes": [{
                    "path": "themes/demo.json",
                    "iconOverrides": { "composer_send": "assets/send.svg" },
                    "effects": {
                        "ambient": { "kind": "snowfall", "colors": ["#ffffff"], "density": 0.5 }
                    }
                }]
            },
            "capabilities": { "theme": ["provide"] }
        });
        fs::write(
            dir.path().join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest_v2).unwrap(),
        )
        .expect("manifest v2");
        let (ev_v2, digest_v2, theme_digest_v2) = evaluate_local_plugin_change(
            &approved.id,
            dir.path(),
            &approved,
            &digest_v1,
            &theme_digest_v1,
        )
        .expect("v2 event");
        assert!(matches!(
            ev_v2,
            PluginDevWatchEvent::HotReload {
                themes_changed: true,
                ..
            }
        ));

        // 2. Updating a referenced SVG icon asset in place must also set `themes_changed = true`.
        fs::write(
            dir.path().join("assets/send.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#,
        )
        .expect("svg v2");
        let (ev_v3, _, _) = evaluate_local_plugin_change(
            &approved.id,
            dir.path(),
            &approved,
            &digest_v2,
            &theme_digest_v2,
        )
        .expect("v3 event");
        assert!(matches!(
            ev_v3,
            PluginDevWatchEvent::HotReload {
                themes_changed: true,
                ..
            }
        ));
    }
}
