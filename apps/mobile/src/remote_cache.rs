//! What the phone keeps of one runtime between runs (#61 P3).
//!
//! Two things live here, in a directory of the app's own data per paired
//! runtime:
//!
//! - **The catalogue**: the committed session catalogue with its
//!   `(catalog_epoch, revision)`, the workspace list and the sidebar
//!   organisation it was installed with. A cold start renders from it and
//!   asks the runtime only for what changed since (`ListSessionsSince`).
//!   It is written only after the catalogue sync behind it was committed, so
//!   the revision on disk never claims a projection the phone did not install.
//! - **Transcript windows**: the newest window of recently opened sessions,
//!   one file each, evicted least recently used first once there are more
//!   than [`TIMELINE_CACHE_SESSIONS`] or they hold more than
//!   [`TIMELINE_CACHE_MAX_BYTES`].
//!
//! The app's key-value storage is capped at a few MB for everything the app
//! keeps, which is why this is files rather than storage entries.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use vibex_backend::{SessionCatalogSnapshot, WorkspaceSummary};
use vibex_core::RemoteSidebarOrganizationSnapshot;

/// At most this many transcript windows are kept.
pub(crate) const TIMELINE_CACHE_SESSIONS: usize = 30;
/// At most this many bytes of transcript windows are kept, together.
pub(crate) const TIMELINE_CACHE_MAX_BYTES: u64 = 20 * 1024 * 1024;

const CATALOG_FILE: &str = "catalog.json";
const BOT_OVERVIEW_FILE: &str = "bot-overview.json";
const TIMELINE_DIR: &str = "timeline";
/// Beside the `timeline/` directory rather than in it, so no session's file
/// name can ever collide with it.
const TIMELINE_INDEX_FILE: &str = "timeline-index.json";
/// Bumped when the persisted shape changes; an older file is ignored.
const CATALOG_VERSION: u32 = 1;
const BOT_OVERVIEW_VERSION: u32 = 1;

/// Where every runtime's cache directory lives: under the running engine's
/// own data directory, so two engines (two windows, parallel tests) never
/// share one. A host without app data (the web, headless tests) keeps none.
fn root() -> Option<PathBuf> {
    nsh_core::data_dir().map(|data| data.join("remote-cache"))
}

/// Resolves the per-host subdirectory under `base_root`, returning `None` when
/// `host_id` is empty or whitespace so callers can never resolve to `base_root`
/// itself and accidentally wipe sibling hosts' caches.
fn host_cache_dir(base_root: &Path, host_id: &str) -> Option<PathBuf> {
    let trimmed = host_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(base_root.join(file_name(trimmed)))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedCatalog {
    pub(crate) version: u32,
    pub(crate) catalog: SessionCatalogSnapshot,
    pub(crate) workspaces: Vec<WorkspaceSummary>,
    pub(crate) sidebar: RemoteSidebarOrganizationSnapshot,
}

impl PersistedCatalog {
    pub(crate) fn new(
        catalog: SessionCatalogSnapshot,
        workspaces: Vec<WorkspaceSummary>,
        sidebar: RemoteSidebarOrganizationSnapshot,
    ) -> Self {
        Self {
            version: CATALOG_VERSION,
            catalog,
            workspaces,
            sidebar,
        }
    }
}

/// Persisted Bot sidebar overview kept per paired runtime so cold starts render
/// Full Bot Mode (Bots, group rooms, topics, tags, favorites) on frame 0 without
/// flashing Project sessions while waiting for live RPCs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedBotOverview {
    pub(crate) version: u32,
    pub(crate) statuses: Vec<vibex_core::BotStatusSnapshot>,
    #[serde(default)]
    pub(crate) rooms: Vec<vibex_core::BotRoomRecord>,
    #[serde(default)]
    pub(crate) topics_by_bot: BTreeMap<vibex_core::BotId, Vec<vibex_core::BotHomeSessionSummary>>,
    #[serde(default)]
    pub(crate) topics_supported: bool,
    #[serde(default)]
    pub(crate) session_to_bot: BTreeMap<String, vibex_core::BotId>,
}

impl PersistedBotOverview {
    pub(crate) fn new(
        statuses: Vec<vibex_core::BotStatusSnapshot>,
        rooms: Vec<vibex_core::BotRoomRecord>,
        topics_by_bot: BTreeMap<vibex_core::BotId, Vec<vibex_core::BotHomeSessionSummary>>,
        topics_supported: bool,
        session_to_bot: BTreeMap<String, vibex_core::BotId>,
    ) -> Self {
        Self {
            version: BOT_OVERVIEW_VERSION,
            statuses,
            rooms,
            topics_by_bot,
            topics_supported,
            session_to_bot,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimelineIndexEntry {
    bytes: u64,
    /// A logical clock: higher was used more recently.
    used: u64,
}

#[derive(Debug)]
pub(crate) struct RemoteCache {
    root: PathBuf,
    max_sessions: usize,
    max_bytes: u64,
    /// Serialises the index's read-modify-write.
    index: Mutex<()>,
}

impl RemoteCache {
    /// The cache of one paired runtime, when the app keeps one.
    pub(crate) fn for_host(host_id: &str) -> Option<Self> {
        let base_root = root()?;
        host_cache_dir(&base_root, host_id).map(Self::at)
    }

    pub(crate) fn at(root: PathBuf) -> Self {
        Self::with_limits(root, TIMELINE_CACHE_SESSIONS, TIMELINE_CACHE_MAX_BYTES)
    }

    pub(crate) fn with_limits(root: PathBuf, max_sessions: usize, max_bytes: u64) -> Self {
        Self {
            root,
            max_sessions: max_sessions.max(1),
            max_bytes,
            index: Mutex::new(()),
        }
    }

    pub(crate) fn load_catalog(&self) -> Option<PersistedCatalog> {
        read_json::<PersistedCatalog>(&self.root.join(CATALOG_FILE))
            .filter(|catalog| catalog.version == CATALOG_VERSION)
    }

    pub(crate) fn save_catalog(&self, catalog: &PersistedCatalog) -> io::Result<()> {
        write_json(&self.root.join(CATALOG_FILE), catalog)
    }

    pub(crate) fn load_bot_overview(&self) -> Option<PersistedBotOverview> {
        read_json::<PersistedBotOverview>(&self.root.join(BOT_OVERVIEW_FILE))
            .filter(|overview| overview.version == BOT_OVERVIEW_VERSION)
    }

    pub(crate) fn save_bot_overview(&self, overview: &PersistedBotOverview) -> io::Result<()> {
        write_json(&self.root.join(BOT_OVERVIEW_FILE), overview)
    }

    /// One session's window, marking it recently used.
    pub(crate) fn load_timeline<T: DeserializeOwned>(&self, session_id: &str) -> Option<T> {
        let value = read_json(&self.timeline_path(session_id))?;
        let _guard = self.index.lock().ok()?;
        let mut index = self.read_index();
        let tick = next_use(&index);
        if let Some(entry) = index.get_mut(session_id) {
            entry.used = tick;
            let _ = self.write_index(&index);
        }
        Some(value)
    }

    /// Keeps one session's window, then evicts the least recently used others
    /// until the cache is within its limits. Returns the sessions evicted.
    pub(crate) fn save_timeline<T: Serialize>(
        &self,
        session_id: &str,
        value: &T,
    ) -> io::Result<Vec<String>> {
        let text = serde_json::to_vec(value).map_err(io::Error::other)?;
        let _guard = self
            .index
            .lock()
            .map_err(|_| io::Error::other("cache index lock poisoned"))?;
        let mut index = self.read_index();
        write_atomic(&self.timeline_path(session_id), &text)?;
        let used = next_use(&index);
        index.insert(
            session_id.to_owned(),
            TimelineIndexEntry {
                bytes: text.len() as u64,
                used,
            },
        );
        let mut evicted = Vec::new();
        loop {
            let total = index.values().map(|entry| entry.bytes).sum::<u64>();
            if index.len() <= self.max_sessions && total <= self.max_bytes {
                break;
            }
            let Some(oldest) = index
                .iter()
                .filter(|(key, _)| key.as_str() != session_id)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            index.remove(&oldest);
            let _ = std::fs::remove_file(self.timeline_path(&oldest));
            evicted.push(oldest);
        }
        self.write_index(&index)?;
        Ok(evicted)
    }

    /// Forgets everything kept for one paired runtime: on unpair, and when
    /// the runtime revoked this phone. The cache is plaintext.
    pub(crate) fn remove_host(host_id: &str) {
        if let Some(base_root) = root() {
            Self::remove_host_under(&base_root, host_id);
        }
    }

    fn remove_host_under(base_root: &Path, host_id: &str) {
        if let Some(dir) = host_cache_dir(base_root, host_id) {
            Self::at(dir).remove_all();
        }
    }

    pub(crate) fn remove_all(&self) {
        let Ok(_guard) = self.index.lock() else {
            return;
        };
        let _ = std::fs::remove_dir_all(&self.root);
    }

    /// Drops the windows of every session `keep` rejects: a catalogue that no
    /// longer lists a session (deleted while this phone was away) keeps no
    /// transcript of it.
    pub(crate) fn retain_timelines(&self, keep: impl Fn(&str) -> bool) {
        let Ok(_guard) = self.index.lock() else {
            return;
        };
        let mut index = self.read_index();
        let dropped = index
            .keys()
            .filter(|session_id| !keep(session_id))
            .cloned()
            .collect::<Vec<_>>();
        if dropped.is_empty() {
            return;
        }
        for session_id in &dropped {
            index.remove(session_id);
            let _ = std::fs::remove_file(self.timeline_path(session_id));
        }
        let _ = self.write_index(&index);
    }

    pub(crate) fn remove_timeline(&self, session_id: &str) {
        let Ok(_guard) = self.index.lock() else {
            return;
        };
        let mut index = self.read_index();
        if index.remove(session_id).is_some() {
            let _ = self.write_index(&index);
        }
        let _ = std::fs::remove_file(self.timeline_path(session_id));
    }

    fn timeline_path(&self, session_id: &str) -> PathBuf {
        self.root
            .join(TIMELINE_DIR)
            .join(format!("{}.json", file_name(session_id)))
    }

    fn read_index(&self) -> BTreeMap<String, TimelineIndexEntry> {
        let path = self.root.join(TIMELINE_INDEX_FILE);
        match read_json(&path) {
            Some(index) => index,
            None => {
                // No index (or an unreadable one) cannot account for the files
                // beside it; start over rather than keep what can't be evicted.
                if path.exists() || self.root.join(TIMELINE_DIR).exists() {
                    let _ = std::fs::remove_dir_all(self.root.join(TIMELINE_DIR));
                }
                BTreeMap::new()
            }
        }
    }

    fn write_index(&self, index: &BTreeMap<String, TimelineIndexEntry>) -> io::Result<()> {
        write_json(&self.root.join(TIMELINE_INDEX_FILE), index)
    }
}

/// A file name for an id: ids are ASCII words, but nothing on disk should
/// trust that.
fn file_name(id: &str) -> String {
    if id.is_empty() {
        return "_empty".to_owned();
    }
    id.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn next_use(index: &BTreeMap<String, TimelineIndexEntry>) -> u64 {
    index
        .values()
        .map(|entry| entry.used)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}

static NEXT_ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Writes beside the target into a unique temporary file and renames over it,
/// so concurrent writers never collide on `.partial` and a failure leaves no
/// torn target or leftover temporary file.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let base_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("cache");
    let seq = NEXT_ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let partial = parent.join(format!(".{base_name}.partial.{}.{seq}", std::process::id()));

    if let Err(err) = std::fs::write(&partial, bytes) {
        let _ = std::fs::remove_file(&partial);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&partial, path) {
        let _ = std::fs::remove_file(&partial);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(directory: &tempfile::TempDir, sessions: usize, bytes: u64) -> RemoteCache {
        RemoteCache::with_limits(directory.path().join("host"), sessions, bytes)
    }

    fn window(bytes: usize) -> String {
        "x".repeat(bytes)
    }

    /// Windows are evicted least recently used first once the cache holds
    /// more bytes than its cap, and a window just opened counts as used.
    #[test]
    fn transcript_windows_are_evicted_by_bytes_least_recently_used_first() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(&directory, 30, 3_500);
        for session in ["session_a", "session_b", "session_c"] {
            assert!(
                cache
                    .save_timeline(session, &window(1_000))
                    .unwrap()
                    .is_empty()
            );
        }
        // Reading `a` makes `b` the least recently used.
        assert_eq!(
            cache.load_timeline::<String>("session_a"),
            Some(window(1_000))
        );
        let evicted = cache.save_timeline("session_d", &window(1_000)).unwrap();
        assert_eq!(evicted, vec!["session_b".to_owned()]);
        assert_eq!(cache.load_timeline::<String>("session_b"), None);
        assert!(cache.load_timeline::<String>("session_c").is_some());

        // One window larger than the cap stays alone.
        let evicted = cache.save_timeline("session_e", &window(5_000)).unwrap();
        assert_eq!(evicted.len(), 3);
        assert_eq!(
            cache.load_timeline::<String>("session_e"),
            Some(window(5_000))
        );
    }

    #[test]
    fn transcript_windows_are_evicted_by_count() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(&directory, 2, u64::MAX);
        cache.save_timeline("session_a", &window(10)).unwrap();
        cache.save_timeline("session_b", &window(10)).unwrap();
        // Saving a window again does not count it twice.
        assert!(
            cache
                .save_timeline("session_b", &window(20))
                .unwrap()
                .is_empty()
        );
        let evicted = cache.save_timeline("session_c", &window(10)).unwrap();
        assert_eq!(evicted, vec!["session_a".to_owned()]);
        cache.remove_timeline("session_b");
        assert_eq!(cache.load_timeline::<String>("session_b"), None);
    }

    #[test]
    fn stale_windows_and_whole_hosts_are_removed() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(&directory, 30, u64::MAX);
        for session in ["session_a", "session_b", "session_c"] {
            cache.save_timeline(session, &window(10)).unwrap();
        }
        cache.retain_timelines(|session| session != "session_b");
        assert_eq!(cache.load_timeline::<String>("session_b"), None);
        assert!(
            !directory
                .path()
                .join("host")
                .join(TIMELINE_DIR)
                .join("session_b.json")
                .exists()
        );
        assert!(cache.load_timeline::<String>("session_a").is_some());
        // A session named like the index cannot collide with it.
        cache.save_timeline("timeline-index", &window(10)).unwrap();
        assert!(cache.load_timeline::<String>("session_c").is_some());

        cache.remove_all();
        assert!(!directory.path().join("host").exists());
        assert_eq!(cache.load_timeline::<String>("session_a"), None);
    }

    #[test]
    fn a_catalogue_from_another_version_is_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(&directory, 2, u64::MAX);
        assert_eq!(cache.load_catalog(), None);
        let mut catalog = PersistedCatalog::new(
            SessionCatalogSnapshot {
                catalog_epoch: 2,
                revision: 7,
                sessions: Vec::new(),
            },
            Vec::new(),
            RemoteSidebarOrganizationSnapshot::default(),
        );
        cache.save_catalog(&catalog).unwrap();
        assert_eq!(cache.load_catalog(), Some(catalog.clone()));
        catalog.version += 1;
        cache.save_catalog(&catalog).unwrap();
        assert_eq!(cache.load_catalog(), None);
    }

    #[test]
    fn bot_overview_round_trips_and_ignores_stale_version() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(&directory, 2, u64::MAX);
        assert_eq!(cache.load_bot_overview(), None);
        let mut overview = PersistedBotOverview::new(
            Vec::new(),
            Vec::new(),
            BTreeMap::new(),
            true,
            BTreeMap::new(),
        );
        cache.save_bot_overview(&overview).unwrap();
        assert_eq!(cache.load_bot_overview(), Some(overview.clone()));
        overview.version += 1;
        cache.save_bot_overview(&overview).unwrap();
        assert_eq!(cache.load_bot_overview(), None);
    }

    #[test]
    fn empty_or_whitespace_host_id_never_resolves_to_cache_root() {
        let directory = tempfile::tempdir().unwrap();
        let base_root = directory.path().join("remote-cache");

        assert_eq!(host_cache_dir(&base_root, ""), None);
        assert_eq!(host_cache_dir(&base_root, "   \t\n "), None);
        assert_eq!(
            host_cache_dir(&base_root, "  host-a  "),
            Some(base_root.join("host-a"))
        );
        assert_eq!(file_name(""), "_empty");
        assert_eq!(file_name("session_a"), "session_a");
        assert_eq!(file_name("timeline-index"), "timeline-index");

        // Populate two sibling host caches under base_root.
        let host_a = RemoteCache::at(host_cache_dir(&base_root, "host-a").unwrap());
        let host_b = RemoteCache::at(host_cache_dir(&base_root, "host-b").unwrap());
        host_a.save_timeline("session_a", &window(16)).unwrap();
        host_b.save_timeline("session_b", &window(16)).unwrap();

        // Removing an empty/whitespace host_id must be a no-op and never wipe base_root.
        RemoteCache::remove_host_under(&base_root, "");
        RemoteCache::remove_host_under(&base_root, "   ");
        assert_eq!(
            host_a.load_timeline::<String>("session_a"),
            Some(window(16))
        );
        assert_eq!(
            host_b.load_timeline::<String>("session_b"),
            Some(window(16))
        );

        // Removing a specific valid host removes only that host's cache directory.
        RemoteCache::remove_host_under(&base_root, "host-a");
        assert_eq!(host_a.load_timeline::<String>("session_a"), None);
        assert_eq!(
            host_b.load_timeline::<String>("session_b"),
            Some(window(16))
        );
    }

    #[test]
    fn concurrent_write_atomic_and_save_catalog_avoid_partial_collisions() {
        let directory = tempfile::tempdir().unwrap();
        let host_root = directory.path().join("host-concurrent");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));

        let mut handles = Vec::new();
        for worker in 0..8_u64 {
            let root_clone = host_root.clone();
            let barrier_clone = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                // Separate RemoteCache instances mirror `RemoteCache::for_host` callers.
                let cache = RemoteCache::at(root_clone);
                barrier_clone.wait();
                for iter in 0..25_u64 {
                    let catalog = PersistedCatalog::new(
                        SessionCatalogSnapshot {
                            catalog_epoch: worker + 1,
                            revision: iter + 1,
                            sessions: Vec::new(),
                        },
                        Vec::new(),
                        RemoteSidebarOrganizationSnapshot::default(),
                    );
                    cache
                        .save_catalog(&catalog)
                        .expect("concurrent save_catalog must not collide on .partial");
                }
            }));
        }
        for handle in handles {
            handle.join().expect("worker thread panicked");
        }

        // The resulting catalog is valid JSON and no leftover `.partial` files remain.
        let cache = RemoteCache::at(host_root.clone());
        let loaded = cache
            .load_catalog()
            .expect("final catalog must deserialize cleanly");
        assert!((1..=8).contains(&loaded.catalog.catalog_epoch));
        let leftover_partials: Vec<_> = std::fs::read_dir(&host_root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".partial"))
            .collect();
        assert!(
            leftover_partials.is_empty(),
            "unexpected leftover partial files: {leftover_partials:?}"
        );

        // If rename fails (e.g. target is a directory), write_atomic returns Err and cleans up.
        let blocking_dir = host_root.join("occupied-dir");
        std::fs::create_dir_all(&blocking_dir).unwrap();
        assert!(write_atomic(&blocking_dir, b"{}").is_err());
        let leftover_after_err: Vec<_> = std::fs::read_dir(&host_root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".partial"))
            .collect();
        assert!(
            leftover_after_err.is_empty(),
            "failed write_atomic must clean up its temp file: {leftover_after_err:?}"
        );
    }
}
