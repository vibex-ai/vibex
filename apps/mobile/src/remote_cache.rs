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
pub(crate) const TIMELINE_CACHE_SESSIONS: usize = 50;
/// At most this many bytes of transcript windows are kept, together.
pub(crate) const TIMELINE_CACHE_MAX_BYTES: u64 = 48 * 1024 * 1024;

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
    #[serde(default)]
    pub(crate) session_kinds: BTreeMap<String, vibex_core::BotSessionKind>,
    #[serde(default)]
    pub(crate) peer_instances: Vec<vibex_core::PeerInstanceSummary>,
    #[serde(default)]
    pub(crate) remote_peer_bots: BTreeMap<String, Vec<vibex_core::DiscoverablePeerBotSummary>>,
}

impl PersistedBotOverview {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        statuses: Vec<vibex_core::BotStatusSnapshot>,
        rooms: Vec<vibex_core::BotRoomRecord>,
        topics_by_bot: BTreeMap<vibex_core::BotId, Vec<vibex_core::BotHomeSessionSummary>>,
        topics_supported: bool,
        session_to_bot: BTreeMap<String, vibex_core::BotId>,
        session_kinds: BTreeMap<String, vibex_core::BotSessionKind>,
        peer_instances: Vec<vibex_core::PeerInstanceSummary>,
        remote_peer_bots: BTreeMap<String, Vec<vibex_core::DiscoverablePeerBotSummary>>,
    ) -> Self {
        Self {
            version: BOT_OVERVIEW_VERSION,
            statuses,
            rooms,
            topics_by_bot,
            topics_supported,
            session_to_bot,
            session_kinds,
            peer_instances,
            remote_peer_bots,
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
    /// Serialises index mutations and caches the loaded index in memory so
    /// cold-start `load_timeline` reads update LRU order without synchronous
    /// disk writes / `fsync` on the UI thread.
    index: Mutex<Option<BTreeMap<String, TimelineIndexEntry>>>,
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
            index: Mutex::new(None),
        }
    }

    pub(crate) fn load_catalog(&self) -> Option<PersistedCatalog> {
        read_json::<PersistedCatalog>(&self.root.join(CATALOG_FILE))
            .filter(|catalog| catalog.version == CATALOG_VERSION)
    }

    pub(crate) fn save_catalog(&self, catalog: &PersistedCatalog) -> io::Result<()> {
        ensure_private_dir(&self.root)?;
        write_json(&self.root.join(CATALOG_FILE), catalog)
    }

    pub(crate) fn load_bot_overview(&self) -> Option<PersistedBotOverview> {
        read_json::<PersistedBotOverview>(&self.root.join(BOT_OVERVIEW_FILE))
            .filter(|overview| overview.version == BOT_OVERVIEW_VERSION)
    }

    pub(crate) fn save_bot_overview(&self, overview: &PersistedBotOverview) -> io::Result<()> {
        ensure_private_dir(&self.root)?;
        write_json(&self.root.join(BOT_OVERVIEW_FILE), overview)
    }

    /// One session's window, marking it recently used in memory without
    /// blocking the reader on an index `fsync`.
    pub(crate) fn load_timeline<T: DeserializeOwned>(&self, session_id: &str) -> Option<T> {
        let value = read_json(&self.timeline_path(session_id))?;
        let mut guard = self.index.lock().unwrap_or_else(|error| error.into_inner());
        let index = guard.get_or_insert_with(|| self.read_index());
        let tick = next_use(index);
        if let Some(entry) = index.get_mut(session_id) {
            entry.used = tick;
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
        let mut guard = self.index.lock().unwrap_or_else(|error| error.into_inner());
        let mut index = guard.take().unwrap_or_else(|| self.read_index());
        ensure_private_dir(&self.root)?;
        ensure_private_dir(&self.root.join(TIMELINE_DIR))?;
        if let Err(err) = write_atomic(&self.timeline_path(session_id), &text) {
            *guard = Some(index);
            return Err(err);
        }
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
        let write_res = self.write_index(&index);
        *guard = Some(index);
        write_res?;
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
        let mut guard = self.index.lock().unwrap_or_else(|error| error.into_inner());
        *guard = None;
        let _ = std::fs::remove_dir_all(&self.root);
    }

    /// Drops the windows of every session `keep` rejects: a catalogue that no
    /// longer lists a session (deleted while this phone was away) keeps no
    /// transcript of it.
    pub(crate) fn retain_timelines(&self, keep: impl Fn(&str) -> bool) {
        let mut guard = self.index.lock().unwrap_or_else(|error| error.into_inner());
        let index = guard.get_or_insert_with(|| self.read_index());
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
        let _ = self.write_index(index);
    }

    pub(crate) fn remove_timeline(&self, session_id: &str) {
        let mut guard = self.index.lock().unwrap_or_else(|error| error.into_inner());
        let index = guard.get_or_insert_with(|| self.read_index());
        if index.remove(session_id).is_some() {
            let _ = self.write_index(index);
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
        ensure_private_dir(&self.root)?;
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

/// Maximum JSON file size accepted when reading local cache files (16 MiB).
const MAX_REMOTE_CACHE_JSON_BYTES: usize = 16 * 1024 * 1024;

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes =
        crate::session::read_bounded_regular_file(path, MAX_REMOTE_CACHE_JSON_BYTES).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}

static NEXT_ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);
const MAX_ATOMIC_WRITE_ATTEMPTS: usize = 64;

/// Creates `dir` (and any missing ancestors) with `0700` permissions on Unix.
///
/// Leaves pre-existing ancestor directories and `"."` untouched so callers
/// never tighten unrelated directories outside the cache.
fn create_dir_all_private(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Ensures cache directory `dir` exists and is restricted to `0700` on Unix.
///
/// Skips `"."` and avoids following symlinks when tightening permissions.
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        return Ok(());
    }
    create_dir_all_private(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Ok(meta) = std::fs::symlink_metadata(dir)
            && meta.file_type().is_dir()
        {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Writes beside the target into a unique temporary file (`create_new`, `0600`
/// on Unix), flushes it with `sync_all`, and renames it over `path`, so
/// concurrent writers never collide on `.partial`, planted symlinks are never
/// followed, and failures leave no torn target or leftover temporary file.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with_seq(path, bytes, &NEXT_ATOMIC_WRITE_SEQ)
}

fn write_atomic_with_seq(path: &Path, bytes: &[u8], seq_counter: &AtomicU64) -> io::Result<()> {
    use std::io::Write as _;

    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if parent != Path::new(".") {
        create_dir_all_private(parent)?;
    }

    let base_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("cache");
    let pid = std::process::id();

    let mut opened = None;
    for _ in 0..MAX_ATOMIC_WRITE_ATTEMPTS {
        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
        let partial = parent.join(format!(".{base_name}.partial.{pid}.{seq}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&partial) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(err) = file.set_permissions(std::fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = std::fs::remove_file(&partial);
                        return Err(err);
                    }
                }
                opened = Some((partial, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    let Some((partial, mut file)) = opened else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temporary file for atomic cache write",
        ));
    };

    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&partial);
        return Err(err);
    }
    if let Err(err) = rename_replacing(&partial, path) {
        let _ = std::fs::remove_file(&partial);
        return Err(err);
    }
    Ok(())
}

#[cfg(not(windows))]
fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if std::fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
                    return Err(err);
                }
                let retryable = matches!(
                    err.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
                ) || err.raw_os_error() == Some(32);
                if !retryable || attempt >= 32 {
                    return Err(err);
                }
                if err.kind() == io::ErrorKind::AlreadyExists {
                    let _ = std::fs::remove_file(to);
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
            }
        }
    }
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
            BTreeMap::new(),
            vec![vibex_core::PeerInstanceSummary {
                instance_id: "peer_mac".to_owned(),
                server_id: "srv_peer_mac".to_owned(),
                display_name: "Colleague Mac".to_owned(),
                transport_kind: vibex_core::PeerTransportKind::Relay,
                trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                online: true,
                capabilities: Vec::new(),
                last_seen_at_ms: Some(1_700_000_000_000),
            }],
            BTreeMap::from([(
                "peer_mac".to_owned(),
                vec![vibex_core::DiscoverablePeerBotSummary {
                    bot_id: vibex_core::BotId::parse("bot_01J000000000000000000000P").unwrap(),
                    slug: "backend-bot".to_owned(),
                    name: "Backend Bot".to_owned(),
                    description: "API specialist".to_owned(),
                    avatar: None,
                    avatar_id: Some("clover".to_owned()),
                    avatar_color: Some("emerald".to_owned()),
                    paused: false,
                    autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                    execution_policy: vibex_core::BotExecutionPolicy::default(),
                }],
            )]),
        );
        cache.save_bot_overview(&overview).unwrap();
        assert_eq!(cache.load_bot_overview(), Some(overview.clone()));

        // Legacy persisted JSON without peerInstances/remotePeerBots still loads cleanly.
        let legacy_json = serde_json::json!({
            "version": BOT_OVERVIEW_VERSION,
            "statuses": [],
            "rooms": [],
            "topicsByBot": {},
            "topicsSupported": true,
            "sessionToBot": {},
            "sessionKinds": {}
        });
        std::fs::write(
            cache.root.join(BOT_OVERVIEW_FILE),
            serde_json::to_vec(&legacy_json).unwrap(),
        )
        .unwrap();
        let legacy_loaded = cache.load_bot_overview().expect("legacy overview loads");
        assert!(legacy_loaded.peer_instances.is_empty());
        assert!(legacy_loaded.remote_peer_bots.is_empty());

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

    #[cfg(unix)]
    #[test]
    fn unix_cache_directories_are_0700_and_cached_files_are_0600() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = tempfile::tempdir().unwrap();
        let base_root = directory.path().join("remote-cache");
        let host_root = base_root.join("host-private");
        let cache = RemoteCache::at(host_root.clone());

        let catalog = PersistedCatalog::new(
            SessionCatalogSnapshot {
                catalog_epoch: 1,
                revision: 2,
                sessions: Vec::new(),
            },
            Vec::new(),
            RemoteSidebarOrganizationSnapshot::default(),
        );
        let overview = PersistedBotOverview::new(
            Vec::new(),
            Vec::new(),
            BTreeMap::new(),
            false,
            BTreeMap::new(),
            BTreeMap::new(),
            Vec::new(),
            BTreeMap::new(),
        );
        cache.save_catalog(&catalog).unwrap();
        cache.save_bot_overview(&overview).unwrap();
        cache.save_timeline("session_a", &window(32)).unwrap();

        let timeline_dir = host_root.join(TIMELINE_DIR);
        for dir in [&base_root, &host_root, &timeline_dir] {
            let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "directory {dir:?} must have mode 0700");
        }
        for file in [
            host_root.join(CATALOG_FILE),
            host_root.join(BOT_OVERVIEW_FILE),
            host_root.join(TIMELINE_INDEX_FILE),
            timeline_dir.join("session_a.json"),
        ] {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "cached file {file:?} must have mode 0600");
        }

        // Pre-existing world-readable directories/files are tightened on write.
        let legacy_root = directory.path().join("legacy-host");
        let legacy_timeline_dir = legacy_root.join(TIMELINE_DIR);
        std::fs::create_dir_all(&legacy_timeline_dir).unwrap();
        std::fs::set_permissions(&legacy_root, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&legacy_timeline_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let legacy_file = legacy_timeline_dir.join("session_legacy.json");
        std::fs::write(&legacy_file, b"\"old\"").unwrap();
        std::fs::set_permissions(&legacy_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let legacy_cache = RemoteCache::at(legacy_root.clone());
        legacy_cache
            .save_timeline("session_legacy", &window(16))
            .unwrap();
        assert_eq!(
            std::fs::metadata(&legacy_root)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&legacy_timeline_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&legacy_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(legacy_root.join(TIMELINE_INDEX_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_skips_colliding_partial_symlinks_and_cleans_up_on_rename_error() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let directory = tempfile::tempdir().unwrap();
        let host_root = directory.path().join("symlink-guard");
        std::fs::create_dir_all(&host_root).unwrap();

        let victim = directory.path().join("victim.txt");
        std::fs::write(&victim, b"untouched").unwrap();
        let dangling_victim = directory.path().join("dangling-victim.txt");

        let pid = std::process::id();
        let target = host_root.join("target.json");
        let live_symlink = host_root.join(format!(".target.json.partial.{pid}.100"));
        let dangling_symlink = host_root.join(format!(".target.json.partial.{pid}.101"));
        symlink(&victim, &live_symlink).unwrap();
        symlink(&dangling_victim, &dangling_symlink).unwrap();

        let seq = AtomicU64::new(100);
        write_atomic_with_seq(&target, b"{\"ok\":true}", &seq).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"{\"ok\":true}");
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read(&victim).unwrap(),
            b"untouched",
            "write_atomic must never traverse a planted .partial symlink"
        );
        assert!(
            !dangling_victim.exists(),
            "write_atomic must never create a dangling .partial symlink target"
        );
        assert_eq!(seq.load(Ordering::Relaxed), 103);

        // Exhausting all 64 unique temp candidates fails cleanly with AlreadyExists.
        let exhausted_target = host_root.join("exhausted.json");
        for offset in 0..MAX_ATOMIC_WRITE_ATTEMPTS as u64 {
            let blocker = host_root.join(format!(".exhausted.json.partial.{pid}.{offset}"));
            symlink(&victim, &blocker).unwrap();
        }
        let exhausted_seq = AtomicU64::new(0);
        let err = write_atomic_with_seq(&exhausted_target, b"{}", &exhausted_seq)
            .expect_err("exhausted candidates must return error");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(!exhausted_target.exists());
        assert_eq!(std::fs::read(&victim).unwrap(), b"untouched");

        // Rename failure (target is a directory) removes the newly allocated temp file.
        let dir_target = host_root.join("rename-fail-dir");
        std::fs::create_dir_all(&dir_target).unwrap();
        let fail_seq = AtomicU64::new(500);
        assert!(write_atomic_with_seq(&dir_target, b"{\"fail\":true}", &fail_seq).is_err());
        assert!(
            !host_root
                .join(format!(".rename-fail-dir.partial.{pid}.500"))
                .exists(),
            "failed rename must remove its allocated .partial temp file"
        );
    }

    #[test]
    fn timeline_operations_recover_from_poisoned_index_mutex() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(&directory, 10, u64::MAX);
        cache.save_timeline("session_initial", &window(16)).unwrap();

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.index.lock().unwrap();
            panic!("intentional index mutex poison");
        }));
        assert!(cache.index.is_poisoned());

        assert_eq!(
            cache.load_timeline::<String>("session_initial"),
            Some(window(16))
        );
        assert!(
            cache
                .save_timeline("session_after_poison", &window(24))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            cache.load_timeline::<String>("session_after_poison"),
            Some(window(24))
        );

        cache.retain_timelines(|id| id == "session_after_poison");
        assert_eq!(cache.load_timeline::<String>("session_initial"), None);
        assert_eq!(
            cache.load_timeline::<String>("session_after_poison"),
            Some(window(24))
        );

        cache.remove_timeline("session_after_poison");
        assert_eq!(cache.load_timeline::<String>("session_after_poison"), None);

        cache.save_timeline("session_final", &window(8)).unwrap();
        cache.remove_all();
        assert!(!directory.path().join("host").exists());
    }

    #[test]
    fn read_json_rejects_symlinks_non_regular_and_oversized_cache_files() {
        let directory = tempfile::tempdir().unwrap();
        let valid = directory.path().join("valid.json");
        std::fs::write(&valid, br#""ok""#).unwrap();
        assert_eq!(read_json::<String>(&valid).as_deref(), Some("ok"));

        // Directories are non-regular and rejected.
        assert_eq!(read_json::<String>(directory.path()), None);

        // Oversized cache file (> 16 MiB) is rejected without OOM.
        let oversized = directory.path().join("oversized.json");
        {
            let f = std::fs::File::create(&oversized).unwrap();
            f.set_len((MAX_REMOTE_CACHE_JSON_BYTES + 1) as u64).unwrap();
        }
        assert_eq!(read_json::<String>(&oversized), None);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = directory.path().join("link.json");
            symlink(&valid, &link).unwrap();
            assert_eq!(read_json::<String>(&link), None);

            // Symlinked catalog.json inside a RemoteCache directory is ignored.
            let cache_root = directory.path().join("host-symlink");
            let cache = RemoteCache::at(cache_root.clone());
            let catalog = PersistedCatalog::new(
                SessionCatalogSnapshot {
                    catalog_epoch: 1,
                    revision: 1,
                    sessions: Vec::new(),
                },
                Vec::new(),
                RemoteSidebarOrganizationSnapshot::default(),
            );
            let outside = directory.path().join("outside-catalog.json");
            std::fs::write(&outside, serde_json::to_vec(&catalog).unwrap()).unwrap();
            std::fs::create_dir_all(&cache_root).unwrap();
            symlink(&outside, cache_root.join(CATALOG_FILE)).unwrap();
            assert_eq!(cache.load_catalog(), None);
        }
    }
}
