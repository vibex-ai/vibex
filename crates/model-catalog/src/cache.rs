//! Persisting the fetched catalogue.
//!
//! The cache is advisory state, so it is stored as one JSON document beside the
//! runtime's other caches rather than in the database. A missing, unreadable, or
//! stale file is not an error: it means "no suggestions", and the editor must
//! work exactly as well without it.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{BufReader, Read as _, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime};

use crate::fetch::{CatalogFetchError, catalog_url, parse_catalog};
use crate::suggest::{Catalog, CatalogModel, SuggestSource};
use crate::{CATALOG_SCHEMA_VERSION, CATALOG_TTL_MS};

/// Maximum response payload accepted when fetching the upstream model catalog.
pub const MAX_CATALOG_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CATALOG_CACHE_BYTES: u64 = 16 * 1024 * 1024;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileFingerprint {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    len: u64,
    modified: Option<SystemTime>,
}

impl FileFingerprint {
    fn from_metadata(meta: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Self {
                dev: meta.dev(),
                ino: meta.ino(),
                len: meta.len(),
                modified: meta.modified().ok(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                len: meta.len(),
                modified: meta.modified().ok(),
            }
        }
    }
}

fn open_regular_cache_file_nofollow(
    path: &Path,
    max_bytes: u64,
) -> Option<(File, FileFingerprint)> {
    let lstat = std::fs::symlink_metadata(path).ok()?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return None;
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }

    let file = options.open(path).ok()?;
    let fstat = file.metadata().ok()?;
    if !fstat.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return None;
        }
    }
    if fstat.len() > max_bytes {
        return None;
    }
    Some((file, FileFingerprint::from_metadata(&fstat)))
}

/// What a cache read produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogState {
    /// A fresh document was read from disk.
    Fresh(Arc<Catalog>),
    /// A document exists but is older than the TTL.
    Stale(Arc<Catalog>),
    /// Nothing usable is stored, so the compiled fallback is used.
    Bundled(Arc<Catalog>),
    /// Nothing usable is stored and the fallback did not parse.
    Missing,
}

impl CatalogState {
    pub fn catalog(&self) -> Option<&Catalog> {
        match self {
            Self::Fresh(catalog) | Self::Stale(catalog) | Self::Bundled(catalog) => {
                Some(catalog.as_ref())
            }
            Self::Missing => None,
        }
    }

    pub const fn is_fresh(&self) -> bool {
        matches!(self, Self::Fresh(_))
    }
}

/// The on-disk envelope, versioned so an older file is ignored rather than
/// misread.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Envelope {
    schema_version: u32,
    fetched_at_ms: i64,
    catalog: Catalog,
}

/// Borrowing serialization view of [`Envelope`] to avoid cloning the full
/// catalog tree during [`CatalogCache::store`].
#[derive(serde::Serialize)]
struct EnvelopeRef<'a> {
    schema_version: u32,
    fetched_at_ms: i64,
    catalog: &'a Catalog,
}

/// Lightweight header-only view of [`Envelope`] that validates full JSON syntax
/// while discarding the 5+ MB `catalog` subtree without heap allocations.
#[derive(Debug, serde::Deserialize)]
struct EnvelopeHeader {
    schema_version: u32,
    fetched_at_ms: i64,
    #[serde(rename = "catalog")]
    _catalog: serde::de::IgnoredAny,
}

static BUNDLED_CATALOG: OnceLock<Option<Arc<Catalog>>> = OnceLock::new();

fn bundled_state() -> CatalogState {
    match BUNDLED_CATALOG.get_or_init(|| {
        parse_catalog(include_str!("../assets/models-dev-bundled.json"))
            .ok()
            .map(Arc::new)
    }) {
        Some(catalog) => CatalogState::Bundled(Arc::clone(catalog)),
        None => CatalogState::Missing,
    }
}

#[derive(Debug, Clone)]
struct CachedDiskCatalog {
    fingerprint: FileFingerprint,
    fetched_at_ms: i64,
    catalog: Arc<Catalog>,
}

/// A catalogue cache rooted at one directory.
#[derive(Debug, Clone)]
pub struct CatalogCache {
    path: PathBuf,
    cached: Arc<Mutex<Option<CachedDiskCatalog>>>,
}

impl CatalogCache {
    pub const FILE_NAME: &'static str = "model-catalog.json";

    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            cached: Arc::new(Mutex::new(None)),
        }
    }

    pub fn for_home(home: impl AsRef<Path>) -> Self {
        Self::new(home.as_ref().join(Self::FILE_NAME))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the cache. Every failure falls back to the compiled catalogue.
    pub fn load(&self, now_ms: i64) -> CatalogState {
        let clear_cached = || {
            *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = None;
        };
        let Some((file, fingerprint)) =
            open_regular_cache_file_nofollow(&self.path, MAX_CATALOG_CACHE_BYTES)
        else {
            clear_cached();
            return bundled_state();
        };

        {
            let guard = self.cached.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref()
                && entry.fingerprint == fingerprint
            {
                let age = now_ms.saturating_sub(entry.fetched_at_ms);
                return if age <= CATALOG_TTL_MS {
                    CatalogState::Fresh(Arc::clone(&entry.catalog))
                } else {
                    CatalogState::Stale(Arc::clone(&entry.catalog))
                };
            }
        }

        let initial_cap = usize::try_from(
            fingerprint
                .len
                .min(MAX_CATALOG_CACHE_BYTES)
                .min(1024 * 1024),
        )
        .unwrap_or(0);
        let mut encoded = Vec::with_capacity(initial_cap);
        if file
            .take(MAX_CATALOG_CACHE_BYTES.saturating_add(1))
            .read_to_end(&mut encoded)
            .is_err()
            || (encoded.len() as u64) > MAX_CATALOG_CACHE_BYTES
        {
            clear_cached();
            return bundled_state();
        }
        let Ok(envelope) = serde_json::from_slice::<Envelope>(&encoded) else {
            clear_cached();
            return bundled_state();
        };
        if envelope.schema_version != CATALOG_SCHEMA_VERSION {
            clear_cached();
            return bundled_state();
        }
        let catalog = Arc::new(envelope.catalog);
        *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = Some(CachedDiskCatalog {
            fingerprint,
            fetched_at_ms: envelope.fetched_at_ms,
            catalog: Arc::clone(&catalog),
        });
        let age = now_ms.saturating_sub(envelope.fetched_at_ms);
        if age <= CATALOG_TTL_MS {
            CatalogState::Fresh(catalog)
        } else {
            CatalogState::Stale(catalog)
        }
    }

    /// Reports the cache's freshness and fetch time without returning the
    /// document. This is what the Config Center shows beside its refresh
    /// control; a missing or unreadable cache is `Bundled`, not an error.
    pub fn status(&self, now_ms: i64) -> vibex_core::ModelCatalogStatus {
        let bundled = || vibex_core::ModelCatalogStatus {
            availability: vibex_core::ModelCatalogAvailability::Bundled,
            fetched_at_ms: None,
        };
        let Some((file, fingerprint)) =
            open_regular_cache_file_nofollow(&self.path, MAX_CATALOG_CACHE_BYTES)
        else {
            return bundled();
        };
        {
            let guard = self.cached.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref()
                && entry.fingerprint == fingerprint
            {
                let age = now_ms.saturating_sub(entry.fetched_at_ms);
                return vibex_core::ModelCatalogStatus {
                    availability: if age <= CATALOG_TTL_MS {
                        vibex_core::ModelCatalogAvailability::Fresh
                    } else {
                        vibex_core::ModelCatalogAvailability::Stale
                    },
                    fetched_at_ms: Some(entry.fetched_at_ms),
                };
            }
        }
        let mut limited = file.take(MAX_CATALOG_CACHE_BYTES.saturating_add(1));
        let reader = BufReader::new(&mut limited);
        let Ok(header) = serde_json::from_reader::<_, EnvelopeHeader>(reader) else {
            return bundled();
        };
        if limited.limit() == 0 {
            return bundled();
        }
        if header.schema_version != CATALOG_SCHEMA_VERSION {
            return bundled();
        }
        let age = now_ms.saturating_sub(header.fetched_at_ms);
        vibex_core::ModelCatalogStatus {
            availability: if age <= CATALOG_TTL_MS {
                vibex_core::ModelCatalogAvailability::Fresh
            } else {
                vibex_core::ModelCatalogAvailability::Stale
            },
            fetched_at_ms: Some(header.fetched_at_ms),
        }
    }

    /// Writes the cache, creating its directory. A failed write is ignored:
    /// a cache that cannot be written is not a reason to fail a refresh.
    pub fn store(&self, catalog: &Catalog, fetched_at_ms: i64) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let envelope = EnvelopeRef {
            schema_version: CATALOG_SCHEMA_VERSION,
            fetched_at_ms,
            catalog,
        };
        let encoded = serde_json::to_vec(&envelope).map_err(std::io::Error::other)?;

        // Write to a unique sibling temp file, fsync, and atomically rename so
        // concurrent writers never collide and readers never see partial writes.
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(Self::FILE_NAME);
        let pid = std::process::id();
        let (temporary, mut file) = loop {
            let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = self
                .path
                .with_file_name(format!(".{file_name}.{pid}.{seq}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => break (candidate, file),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        };

        let write_result = (|| -> std::io::Result<FileFingerprint> {
            file.write_all(&encoded)?;
            file.sync_all()?;
            let metadata = file.metadata()?;
            Ok(FileFingerprint::from_metadata(&metadata))
        })();
        drop(file);
        let fingerprint = match write_result {
            Ok(fp) => fp,
            Err(err) => {
                let _ = std::fs::remove_file(&temporary);
                return Err(err);
            }
        };
        if let Err(err) = std::fs::rename(&temporary, &self.path) {
            let _ = std::fs::remove_file(&temporary);
            return Err(err);
        }
        *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = Some(CachedDiskCatalog {
            fingerprint,
            fetched_at_ms,
            catalog: Arc::new(catalog.clone()),
        });
        Ok(())
    }

    /// Fetches the catalogue and stores it.
    ///
    /// `client` is passed in so the caller owns the timeout and proxy policy,
    /// exactly as it does for every other outbound request.
    pub async fn refresh(
        &self,
        client: &reqwest::Client,
        now_ms: i64,
    ) -> Result<Catalog, CatalogFetchError> {
        self.refresh_from_url(client, catalog_url(), now_ms, MAX_CATALOG_RESPONSE_BYTES)
            .await
    }

    async fn refresh_from_url(
        &self,
        client: &reqwest::Client,
        url: &str,
        now_ms: i64,
        max_response_bytes: usize,
    ) -> Result<Catalog, CatalogFetchError> {
        let mut response = client
            .get(url)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|_| CatalogFetchError::Unreachable)?;
        if !response.status().is_success() {
            return Err(CatalogFetchError::Unreachable);
        }
        if response
            .content_length()
            .is_some_and(|len| len > max_response_bytes as u64)
        {
            return Err(CatalogFetchError::Unreachable);
        }
        let initial_cap = response.content_length().map_or(0, |len| {
            (len as usize).min(max_response_bytes).min(1024 * 1024)
        });
        let mut body = Vec::with_capacity(initial_cap);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| CatalogFetchError::Unreachable)?
        {
            if body.len().saturating_add(chunk.len()) > max_response_bytes {
                return Err(CatalogFetchError::Unreachable);
            }
            body.extend_from_slice(&chunk);
        }
        let body = String::from_utf8(body).map_err(|_| CatalogFetchError::InvalidJson)?;
        let catalog = parse_catalog(&body)?;
        // A failed write does not fail the refresh: the freshly parsed document
        // is still worth returning to the caller that asked for it. Run disk
        // I/O on Tokio's blocking pool so async worker threads are never stalled.
        let cache = self.clone();
        let catalog_for_store = catalog.clone();
        let _ = tokio::task::spawn_blocking(move || cache.store(&catalog_for_store, now_ms)).await;
        Ok(catalog)
    }

    /// The suggestions for one model, from the cache only.
    ///
    /// This is the shape the editor uses: it never blocks on the network, and
    /// it answers `None` for every reason a catalogue cannot help.
    pub fn suggest(
        &self,
        provider_id: &str,
        model_id: &str,
        now_ms: i64,
    ) -> Option<crate::suggest::CapabilitySuggestion> {
        let state = self.load(now_ms);
        let catalog = state.catalog()?;
        catalog
            .suggestion(provider_id, model_id)
            .map(|mut suggestion| {
                // A stale document still suggests, but an approximate match on stale
                // data is the weakest evidence the editor can offer.
                if !state.is_fresh() {
                    suggestion.source = SuggestSource::Approximate;
                }
                suggestion
            })
    }

    /// The models a Provider starts out offering, from the cache only.
    ///
    /// A Provider is configured against one catalogue entry, so this is what
    /// keeps its model list from being a table in the binary: the ids come from
    /// the same document the capability suggestions do, and a vendor's new
    /// model appears the next time the catalogue is refreshed.
    pub fn offered_models(&self, provider_id: &str, now_ms: i64) -> Vec<CatalogModel> {
        let state = self.load(now_ms);
        state
            .catalog()
            .map(|catalog| {
                catalog
                    .offered_models(provider_id)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::parse_catalog;

    fn document() -> &'static str {
        r#"{"deepseek":{"name":"DeepSeek","models":{"deepseek-chat":{"limit":{"context":128000}}}}}"#
    }

    fn cache() -> (PathBuf, CatalogCache) {
        let directory = std::env::temp_dir().join(format!(
            "vibex-catalog-{}",
            vibex_core::RequestId::new().as_str()
        ));
        let cache = CatalogCache::for_home(&directory);
        (directory, cache)
    }

    #[test]
    fn a_missing_cache_reads_the_bundled_fallback_not_an_error() {
        let (directory, cache) = cache();
        assert!(matches!(cache.load(1), CatalogState::Bundled(_)));
        assert!(cache.suggest("deepseek", "deepseek-v4-pro", 1).is_some());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn status_reports_bundled_fresh_and_stale_with_the_fetch_time() {
        let (directory, cache) = cache();
        assert_eq!(
            cache.status(1_000).availability,
            vibex_core::ModelCatalogAvailability::Bundled
        );
        let catalog = parse_catalog(document()).unwrap();
        cache.store(&catalog, 1_000).unwrap();
        let fresh = cache.status(1_000 + CATALOG_TTL_MS);
        assert_eq!(
            fresh.availability,
            vibex_core::ModelCatalogAvailability::Fresh
        );
        assert_eq!(fresh.fetched_at_ms, Some(1_000));
        let stale = cache.status(1_000 + CATALOG_TTL_MS + 1);
        assert_eq!(
            stale.availability,
            vibex_core::ModelCatalogAvailability::Stale
        );
        assert_eq!(stale.fetched_at_ms, Some(1_000));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_stored_catalog_is_fresh_within_the_ttl_and_stale_after_it() {
        let (directory, cache) = cache();
        let catalog = parse_catalog(document()).unwrap();
        cache.store(&catalog, 1_000).unwrap();

        let fresh = cache.load(1_000 + CATALOG_TTL_MS);
        assert!(fresh.is_fresh(), "the file is exactly at its TTL");
        assert_eq!(fresh.catalog(), Some(&catalog));

        let stale = cache.load(1_000 + CATALOG_TTL_MS + 1);
        assert!(!stale.is_fresh());
        assert_eq!(stale.catalog(), Some(&catalog));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_stale_suggestion_is_marked_approximate() {
        let (directory, cache) = cache();
        cache
            .store(&parse_catalog(document()).unwrap(), 1_000)
            .unwrap();
        let fresh = cache.suggest("deepseek", "deepseek-chat", 1_000).unwrap();
        assert_eq!(fresh.source, SuggestSource::Exact);
        let stale = cache
            .suggest("deepseek", "deepseek-chat", 1_000 + CATALOG_TTL_MS + 1)
            .unwrap();
        assert!(stale.source.is_approximate());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_corrupt_or_older_schema_reads_the_bundled_fallback() {
        let (directory, cache) = cache();
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(cache.path(), "{not json").unwrap();
        assert!(matches!(cache.load(1), CatalogState::Bundled(_)));

        std::fs::write(
            cache.path(),
            r#"{"schema_version":0,"fetched_at_ms":1,"catalog":{"providers":{}}}"#,
        )
        .unwrap();
        assert!(matches!(cache.load(1), CatalogState::Bundled(_)));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn storing_replaces_atomically() {
        let (directory, cache) = cache();
        let first = parse_catalog(document()).unwrap();
        cache.store(&first, 1).unwrap();
        let second = parse_catalog(
            r#"{"openai":{"name":"OpenAI","models":{"gpt-5":{"limit":{"context":400000}}}}}"#,
        )
        .unwrap();
        cache.store(&second, 2).unwrap();
        assert_eq!(cache.load(2).catalog(), Some(&second));
        // No temporary file is left behind.
        assert!(!cache.path().with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn the_cache_never_carries_money_fields() {
        let (directory, cache) = cache();
        cache.store(&parse_catalog(document()).unwrap(), 1).unwrap();
        let encoded = std::fs::read_to_string(cache.path())
            .unwrap()
            .to_lowercase();
        for forbidden in ["price", "cost", "currency", "amount"] {
            assert!(!encoded.contains(forbidden), "cache leaked `{forbidden}`");
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn status_matches_load_across_valid_corrupt_and_schema_mismatch_files() {
        let (directory, cache) = cache();
        let assert_matches = |now_ms: i64| {
            let status = cache.status(now_ms);
            let loaded = cache.load(now_ms);
            let expected_availability = match loaded {
                CatalogState::Fresh(_) => vibex_core::ModelCatalogAvailability::Fresh,
                CatalogState::Stale(_) => vibex_core::ModelCatalogAvailability::Stale,
                CatalogState::Bundled(_) => vibex_core::ModelCatalogAvailability::Bundled,
                CatalogState::Missing => vibex_core::ModelCatalogAvailability::Missing,
            };
            assert_eq!(status.availability, expected_availability);
        };

        // Missing file
        assert_matches(1_000);

        // Fresh and stale valid cache
        let catalog = parse_catalog(document()).unwrap();
        cache.store(&catalog, 5_000).unwrap();
        assert_matches(5_000 + CATALOG_TTL_MS);
        assert_eq!(cache.status(5_000).fetched_at_ms, Some(5_000));
        assert_matches(5_000 + CATALOG_TTL_MS + 1);
        assert_eq!(
            cache.status(5_000 + CATALOG_TTL_MS + 1).fetched_at_ms,
            Some(5_000)
        );

        // Older schema version
        std::fs::write(
            cache.path(),
            r#"{"schema_version":0,"fetched_at_ms":5000,"catalog":{"providers":{}}}"#,
        )
        .unwrap();
        assert_matches(5_000);
        assert_eq!(cache.status(5_000).fetched_at_ms, None);

        // Missing catalog field
        std::fs::write(
            cache.path(),
            format!(r#"{{"schema_version":{CATALOG_SCHEMA_VERSION},"fetched_at_ms":5000}}"#),
        )
        .unwrap();
        assert_matches(5_000);
        assert_eq!(cache.status(5_000).fetched_at_ms, None);

        // Truncated/corrupt JSON inside the skipped catalog payload
        std::fs::write(
            cache.path(),
            format!(
                r#"{{"schema_version":{CATALOG_SCHEMA_VERSION},"fetched_at_ms":5000,"catalog":{{"providers":{{"bad":"#
            ),
        )
        .unwrap();
        assert_matches(5_000);
        assert_eq!(cache.status(5_000).fetched_at_ms, None);

        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn refresh_rejects_oversized_responses_and_stores_valid_catalog() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn spawn_one_shot(response_bytes: Vec<u8>) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut req_buf = [0u8; 1024];
                    let _ = stream.read(&mut req_buf).await;
                    let _ = stream.write_all(&response_bytes).await;
                    let _ = stream.shutdown().await;
                }
            });
            format!("http://{addr}/api.json")
        }

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (directory, cache) = cache();

        // 1. Oversized Content-Length rejected immediately before reading the body.
        let oversized_header_url = spawn_one_shot(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1024\r\nConnection: close\r\n\r\n"
                .to_vec(),
        )
        .await;
        let err = cache
            .refresh_from_url(&client, &oversized_header_url, 10_000, 256)
            .await
            .unwrap_err();
        assert_eq!(err, CatalogFetchError::Unreachable);
        assert!(!cache.path().exists());

        // 2. Chunked response without Content-Length exceeding the streaming cap is rejected.
        let chunk_payload = "a".repeat(200);
        let chunked = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
             {:x}\r\n{chunk_payload}\r\n\
             {:x}\r\n{chunk_payload}\r\n\
             0\r\n\r\n",
            chunk_payload.len(),
            chunk_payload.len(),
        );
        let oversized_stream_url = spawn_one_shot(chunked.into_bytes()).await;
        let err = cache
            .refresh_from_url(&client, &oversized_stream_url, 10_000, 256)
            .await
            .unwrap_err();
        assert_eq!(err, CatalogFetchError::Unreachable);
        assert!(!cache.path().exists());

        // 3. Valid response within cap succeeds and persists via spawn_blocking.
        let body = document();
        let ok_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let valid_url = spawn_one_shot(ok_response.into_bytes()).await;
        let fetched = cache
            .refresh_from_url(&client, &valid_url, 20_000, 4096)
            .await
            .expect("valid catalog refresh succeeds");
        assert!(fetched.provider("deepseek").is_some());
        assert_eq!(
            cache.status(20_000).availability,
            vibex_core::ModelCatalogAvailability::Fresh
        );
        assert_eq!(cache.status(20_000).fetched_at_ms, Some(20_000));
        assert_eq!(cache.load(20_000).catalog(), Some(&fetched));

        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn concurrent_stores_use_unique_temp_files_without_collisions() {
        let (directory, cache) = cache();
        let catalog_a = parse_catalog(document()).unwrap();
        let catalog_b = parse_catalog(
            r#"{"openai":{"name":"OpenAI","models":{"gpt-5":{"limit":{"context":400000}}}}}"#,
        )
        .unwrap();

        std::thread::scope(|scope| {
            for worker in 0..8usize {
                let cache = cache.clone();
                let catalog = if worker % 2 == 0 {
                    catalog_a.clone()
                } else {
                    catalog_b.clone()
                };
                scope.spawn(move || {
                    for iter in 0..10i64 {
                        cache
                            .store(&catalog, (worker as i64) * 100 + iter)
                            .expect("concurrent atomic store must not collide");
                    }
                });
            }
        });

        let loaded = cache.load(1_000);
        assert!(loaded.is_fresh());
        let stored_catalog = loaded.catalog().expect("stored catalog readable");
        assert!(stored_catalog == &catalog_a || stored_catalog == &catalog_b);

        let leftover_entries: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(
            leftover_entries,
            vec![std::ffi::OsString::from(CatalogCache::FILE_NAME)],
            "atomic stores must not leave any temporary files behind"
        );

        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn load_and_status_fall_back_to_bundled_for_symlinks_directories_and_oversized_files() {
        // Directory in place of cache file falls back to bundled.
        let (dir_root, dir_cache) = cache();
        std::fs::create_dir_all(dir_cache.path()).unwrap();
        assert!(matches!(dir_cache.load(1_000), CatalogState::Bundled(_)));
        let dir_status = dir_cache.status(1_000);
        assert_eq!(
            dir_status.availability,
            vibex_core::ModelCatalogAvailability::Bundled
        );
        assert_eq!(dir_status.fetched_at_ms, None);
        let _ = std::fs::remove_dir_all(dir_root);

        // Oversized (> 16 MiB) regular file falls back to bundled even with valid JSON prefix.
        let (big_root, big_cache) = cache();
        std::fs::create_dir_all(&big_root).unwrap();
        let big_file = File::create(big_cache.path()).unwrap();
        big_file.set_len(MAX_CATALOG_CACHE_BYTES + 1).unwrap();
        drop(big_file);
        assert!(matches!(big_cache.load(1_000), CatalogState::Bundled(_)));
        let big_status = big_cache.status(1_000);
        assert_eq!(
            big_status.availability,
            vibex_core::ModelCatalogAvailability::Bundled
        );
        assert_eq!(big_status.fetched_at_ms, None);
        let _ = std::fs::remove_dir_all(big_root);

        #[cfg(unix)]
        {
            let (link_root, link_cache) = cache();
            std::fs::create_dir_all(&link_root).unwrap();
            let real_path = link_root.join("real-catalog.json");
            let real_cache = CatalogCache::new(&real_path);
            real_cache
                .store(&parse_catalog(document()).unwrap(), 5_000)
                .unwrap();
            std::os::unix::fs::symlink(&real_path, link_cache.path()).unwrap();
            assert!(matches!(link_cache.load(5_000), CatalogState::Bundled(_)));
            let link_status = link_cache.status(5_000);
            assert_eq!(
                link_status.availability,
                vibex_core::ModelCatalogAvailability::Bundled
            );
            assert_eq!(link_status.fetched_at_ms, None);
            let _ = std::fs::remove_dir_all(link_root);
        }
    }

    #[test]
    fn bundled_fallback_shares_memoized_arc_across_loads() {
        let (directory, cache) = cache();
        let first = cache.load(1_000);
        let second = cache.load(2_000);
        match (first, second) {
            (CatalogState::Bundled(a), CatalogState::Bundled(b)) => {
                assert!(
                    Arc::ptr_eq(&a, &b),
                    "bundled fallback must reuse the OnceLock Arc<Catalog>"
                );
            }
            other => panic!("expected Bundled states, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn in_memory_disk_memoization_shares_arc_and_invalidates_on_mutations() {
        let (directory, cache) = cache();
        let catalog_a = parse_catalog(document()).unwrap();
        cache.store(&catalog_a, 10_000).unwrap();

        // Repeated loads on unchanged disk file reuse the exact same Arc<Catalog>,
        // including across fresh -> stale TTL transition without re-parsing.
        let fresh_1 = match cache.load(10_000) {
            CatalogState::Fresh(arc) => arc,
            other => panic!("expected Fresh, got {other:?}"),
        };
        let fresh_2 = match cache.load(10_000 + CATALOG_TTL_MS) {
            CatalogState::Fresh(arc) => arc,
            other => panic!("expected Fresh at TTL boundary, got {other:?}"),
        };
        let stale = match cache.load(10_000 + CATALOG_TTL_MS + 1) {
            CatalogState::Stale(arc) => arc,
            other => panic!("expected Stale past TTL, got {other:?}"),
        };
        assert!(Arc::ptr_eq(&fresh_1, &fresh_2));
        assert!(Arc::ptr_eq(&fresh_1, &stale));

        // A second independent CatalogCache pointing at the same file populates its
        // own in-memory cache on first load and shares across subsequent loads.
        let reader_cache = CatalogCache::new(cache.path());
        let read_1 = match reader_cache.load(10_000) {
            CatalogState::Fresh(arc) => arc,
            other => panic!("expected Fresh, got {other:?}"),
        };
        let read_2 = match reader_cache.load(10_001) {
            CatalogState::Fresh(arc) => arc,
            other => panic!("expected Fresh, got {other:?}"),
        };
        assert!(Arc::ptr_eq(&read_1, &read_2));
        assert_eq!(*read_1, catalog_a);

        // Rapid back-to-back store() updates the cache immediately without stale reads.
        let catalog_b = parse_catalog(
            r#"{"openai":{"name":"OpenAI","models":{"gpt-5":{"limit":{"context":400000}}}}}"#,
        )
        .unwrap();
        cache.store(&catalog_b, 20_000).unwrap();
        let after_store = match cache.load(20_000) {
            CatalogState::Fresh(arc) => arc,
            other => panic!("expected Fresh after store, got {other:?}"),
        };
        assert_eq!(*after_store, catalog_b);
        assert!(!Arc::ptr_eq(&fresh_1, &after_store));

        // Corruption clears the memoized entry and falls back to bundled.
        std::fs::write(cache.path(), "{corrupt").unwrap();
        assert!(matches!(cache.load(20_000), CatalogState::Bundled(_)));

        // Deletion clears the memoized entry and falls back to bundled.
        cache.store(&catalog_b, 30_000).unwrap();
        assert!(matches!(cache.load(30_000), CatalogState::Fresh(_)));
        std::fs::remove_file(cache.path()).unwrap();
        assert!(matches!(cache.load(30_000), CatalogState::Bundled(_)));

        // Replacing with a symlink is caught by O_NOFOLLOW even after a warm cache.
        #[cfg(unix)]
        {
            cache.store(&catalog_b, 40_000).unwrap();
            assert!(matches!(cache.load(40_000), CatalogState::Fresh(_)));
            let target = directory.join("symlink-target.json");
            std::fs::rename(cache.path(), &target).unwrap();
            std::os::unix::fs::symlink(&target, cache.path()).unwrap();
            assert!(matches!(cache.load(40_000), CatalogState::Bundled(_)));
        }

        let _ = std::fs::remove_dir_all(directory);
    }
}
