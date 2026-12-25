//! Local offline speech model & `transcribe.cpp` runtime storage under
//! `<home_dir>/speech/`.
//!
//! Features:
//! - Resumable HTTP Range downloads into `.part` files with bounded retries,
//!   live byte progress callbacks, and cooperative cancellation;
//! - Complete SHA-256 verification before atomic `rename`;
//! - Fast `.verified` stat fingerprint (`sha256:size:mtime_sec:mtime_nsec`)
//!   avoiding repeated 250–850 MB hashing on every status refresh;
//! - Zero-copy discovery & symlinking (hardlink fallback on Windows) from local
//!   HuggingFace / Handy / T3 Code caches or user-linked `.gguf` paths;
//! - Deleting a linked model removes only the link and never touches the source.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::{Duration, UNIX_EPOCH};

use flate2::read::GzDecoder;
use futures_util::StreamExt as _;
use reqwest::header::{CONTENT_RANGE, RANGE};
use sha2::{Digest, Sha256};
use tar::Archive;
use tokio::io::AsyncWriteExt as _;

use crate::catalog::{
    SILERO_VAD_ARTIFACT, SpeechModelCatalogEntry, TRANSCRIBE_ENGINE_VERSION,
    current_host_runtime_artifact, find_speech_model,
};
use crate::{SpeechError, SpeechResult};

const DOWNLOAD_USER_AGENT: &str = "Vibex-Speech/0.1";
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(200);
const MAX_DOWNLOAD_REDIRECTS: usize = 5;
const MAX_NO_PROGRESS_RETRIES: usize = 3;
const RUNTIME_READY_MARKER: &str = ".ready";
const MAX_RUNTIME_ARCHIVE_ENTRIES: usize = 4_096;
const MAX_RUNTIME_ARCHIVE_SINGLE_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_RUNTIME_ARCHIVE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DIR_SCAN_ENTRIES: usize = 8_192;
const MAX_STAGING_CLEANUP_SCAN_ENTRIES: usize = 512;
const MAX_SPEECH_MARKER_BYTES: usize = 64 * 1024;

/// Opens a small UTF-8 marker file (`.ready`, `.source`, `.verified`) without
/// following symlinks on Unix (`O_NOFOLLOW | O_NONBLOCK`), verifying it is a
/// regular file and reading at most `MAX_SPEECH_MARKER_BYTES` (64 KiB).
fn read_marker_file_bounded(path: &Path) -> io::Result<String> {
    #[cfg(not(unix))]
    {
        let sym = fs::symlink_metadata(path)?;
        if sym.file_type().is_symlink() || !sym.file_type().is_file() {
            return Err(io::Error::other("speech marker is not a regular file"));
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("speech marker is not a regular file"));
    }
    let max_bytes = MAX_SPEECH_MARKER_BYTES as u64;
    if meta.len() > max_bytes {
        return Err(io::Error::other("speech marker exceeds size limit"));
    }
    let mut raw = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(max_bytes + 1).read_to_end(&mut raw)?;
    if raw.len() > MAX_SPEECH_MARKER_BYTES {
        return Err(io::Error::other("speech marker exceeds size limit"));
    }
    String::from_utf8(raw).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "speech marker is not valid UTF-8",
        )
    })
}

async fn read_marker_file_bounded_async(path: &Path) -> io::Result<String> {
    use tokio::io::AsyncReadExt as _;

    #[cfg(not(unix))]
    {
        let sym = tokio::fs::symlink_metadata(path).await?;
        if sym.file_type().is_symlink() || !sym.file_type().is_file() {
            return Err(io::Error::other("speech marker is not a regular file"));
        }
    }
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        return Err(io::Error::other("speech marker is not a regular file"));
    }
    let max_bytes = MAX_SPEECH_MARKER_BYTES as u64;
    if meta.len() > max_bytes {
        return Err(io::Error::other("speech marker exceeds size limit"));
    }
    let mut raw = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(max_bytes + 1).read_to_end(&mut raw).await?;
    if raw.len() > MAX_SPEECH_MARKER_BYTES {
        return Err(io::Error::other("speech marker exceeds size limit"));
    }
    String::from_utf8(raw).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "speech marker is not valid UTF-8",
        )
    })
}

/// On-disk state of one curated GGUF speech model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelInstallState {
    NotInstalled,
    Installed {
        path: PathBuf,
        linked_source: Option<PathBuf>,
    },
}

/// Resolved paths for a loaded `transcribe.cpp` native runtime directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRuntimePaths {
    pub artifact_dir: PathBuf,
    pub library_path: PathBuf,
    pub version: String,
}

/// Authoritative store managing `<home_dir>/speech/{models,runtime}`.
#[derive(Debug, Clone)]
pub struct SpeechModelStore {
    root_dir: PathBuf,
}

impl SpeechModelStore {
    pub fn new(home_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: home_dir.as_ref().join("speech"),
        }
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn models_dir(&self) -> PathBuf {
        self.root_dir.join("models")
    }

    pub fn runtime_root_dir(&self) -> PathBuf {
        self.root_dir.join("runtime")
    }

    /// Removes orphaned temporary extraction directories on startup while
    /// preserving resumable `.part` downloads.
    pub fn cleanup_stale_staging(&self) {
        self.cleanup_stale_staging_with_limit(MAX_STAGING_CLEANUP_SCAN_ENTRIES);
    }

    fn cleanup_stale_staging_with_limit(&self, max_entries: usize) {
        let rt_root = self.runtime_root_dir();
        let Ok(rt_meta) = fs::symlink_metadata(&rt_root) else {
            return;
        };
        if rt_meta.file_type().is_symlink() || !rt_meta.file_type().is_dir() {
            return;
        }
        if let Ok(entries) = fs::read_dir(&rt_root) {
            for entry in entries.take(max_entries).flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() || !ft.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                if name.to_string_lossy().contains(".staging-") {
                    let _ = fs::remove_dir_all(entry.path());
                } else if let Ok(sub_entries) = fs::read_dir(entry.path()) {
                    for sub in sub_entries.take(max_entries).flatten() {
                        let Ok(sub_ft) = sub.file_type() else {
                            continue;
                        };
                        if !sub_ft.is_symlink()
                            && sub_ft.is_dir()
                            && sub.file_name().to_string_lossy().contains(".staging-")
                        {
                            let _ = fs::remove_dir_all(sub.path());
                        }
                    }
                }
            }
        }
    }

    pub fn model_path(&self, filename: &str) -> PathBuf {
        self.models_dir().join(filename)
    }

    pub fn vad_model_path(&self) -> PathBuf {
        self.models_dir().join(SILERO_VAD_ARTIFACT.filename)
    }

    /// Checks whether the `transcribe.cpp` native runtime is installed and ready.
    pub fn resolve_installed_runtime(&self) -> Option<ResolvedRuntimePaths> {
        // Explicit override for local development or custom-built libraries.
        if let Ok(raw) = std::env::var("VIBEX_TRANSCRIBE_RUNTIME_DIR") {
            let dir = PathBuf::from(raw.trim());
            if let Some(lib) = find_transcribe_library_in_dir(&dir) {
                let artifact_dir = lib.parent().unwrap_or(&dir).to_path_buf();
                return Some(ResolvedRuntimePaths {
                    artifact_dir,
                    library_path: lib,
                    version: TRANSCRIBE_ENGINE_VERSION.to_string(),
                });
            }
        }

        let artifact = current_host_runtime_artifact()?;
        self.resolve_installed_runtime_for(
            artifact.version,
            artifact.target_key,
            artifact.sha256,
            artifact.library_filename,
        )
    }

    fn resolve_installed_runtime_for(
        &self,
        version: &str,
        target_key: &str,
        expected_sha256: &str,
        library_filename: &str,
    ) -> Option<ResolvedRuntimePaths> {
        let target_dir = self
            .runtime_root_dir()
            .join(format!("v{version}"))
            .join(target_key);
        let ready_path = target_dir.join(RUNTIME_READY_MARKER);
        let ready = read_marker_file_bounded(&ready_path).ok()?;
        if ready.trim() != expected_sha256 {
            return None;
        }
        let lib = find_named_file_in_dir(&target_dir, library_filename)?;
        let artifact_dir = lib.parent().unwrap_or(&target_dir).to_path_buf();
        Some(ResolvedRuntimePaths {
            artifact_dir,
            library_path: lib,
            version: version.to_string(),
        })
    }

    /// Checks whether Silero VAD v6.2 GGUF is installed and verified on disk.
    pub fn resolve_installed_vad(&self) -> Option<PathBuf> {
        let path = self.vad_model_path();
        if self.is_file_verified(
            &path,
            SILERO_VAD_ARTIFACT.size_bytes,
            SILERO_VAD_ARTIFACT.sha256,
        ) {
            Some(path)
        } else {
            None
        }
    }

    /// Checks install status of one curated GGUF model without re-hashing cached files.
    pub fn model_state(&self, entry: &SpeechModelCatalogEntry) -> ModelInstallState {
        let path = self.model_path(&entry.filename);
        if self.is_file_verified(&path, entry.size_bytes, &entry.sha256) {
            let linked_source = self.read_linked_source(&path);
            ModelInstallState::Installed {
                path,
                linked_source,
            }
        } else {
            ModelInstallState::NotInstalled
        }
    }

    /// Links a user-provided local `.gguf` file into the model store without copying.
    ///
    /// Verifies that the target file exists, is readable, and matches the pinned
    /// catalog file size and SHA-256 digest (or links any valid GGUF magic header
    /// when exact digest verification succeeds).
    pub fn link_local_model(&self, model_id: &str, source_path: &Path) -> SpeechResult<PathBuf> {
        let entry = find_speech_model(model_id).ok_or_else(|| {
            SpeechError::InvalidConfig(format!("unknown speech model `{model_id}`"))
        })?;
        let canonical = fs::canonicalize(source_path).map_err(|e| {
            SpeechError::Storage(format!(
                "local model file `{}` is not accessible: {e}",
                source_path.display()
            ))
        })?;
        let meta = fs::metadata(&canonical)
            .map_err(|e| SpeechError::Storage(format!("failed to read file metadata: {e}")))?;
        if !meta.is_file() {
            return Err(SpeechError::InvalidConfig(
                "selected path is not a regular file".to_string(),
            ));
        }
        if meta.len() != entry.size_bytes {
            return Err(SpeechError::Verification(format!(
                "file size mismatch for {} (expected {} bytes, got {} bytes)",
                entry.name,
                entry.size_bytes,
                meta.len()
            )));
        }
        let actual_sha = sha256_file(&canonical)?;
        if !actual_sha.eq_ignore_ascii_case(&entry.sha256) {
            return Err(SpeechError::Verification(format!(
                "SHA-256 mismatch for {} (expected {}, got {actual_sha})",
                entry.name, entry.sha256
            )));
        }
        let dest = self.model_path(&entry.filename);
        self.install_link(&canonical, &dest, &entry.sha256)?;
        Ok(dest)
    }

    /// Removes a downloaded model or symlink from the store. For linked models,
    /// only the link and metadata markers are removed; the original file is untouched.
    pub fn delete_model(&self, model_id: &str) -> SpeechResult<bool> {
        let entry = find_speech_model(model_id).ok_or_else(|| {
            SpeechError::InvalidConfig(format!("unknown speech model `{model_id}`"))
        })?;
        let dest = self.model_path(&entry.filename);
        let existed = dest.exists() || fs::symlink_metadata(&dest).is_ok();
        if existed {
            fs::remove_file(&dest)
                .map_err(|e| SpeechError::Storage(format!("failed to remove model file: {e}")))?;
        }
        let _ = fs::remove_file(part_path(&dest));
        let _ = fs::remove_file(verified_marker_path(&dest));
        let _ = fs::remove_file(source_marker_path(&dest));
        Ok(existed)
    }

    /// Ensures the prebuilt `transcribe.cpp` v0.6.0 native runtime is downloaded,
    /// SHA-256 verified, and extracted for the current platform.
    pub async fn ensure_runtime<F>(
        &self,
        cancel: &AtomicBool,
        on_progress: F,
    ) -> SpeechResult<ResolvedRuntimePaths>
    where
        F: FnMut(u64, u64),
    {
        if let Some(existing) = self.resolve_installed_runtime() {
            return Ok(existing);
        }
        let artifact = current_host_runtime_artifact().ok_or_else(|| {
            SpeechError::UnsupportedPlatform(format!(
                "no prebuilt transcribe.cpp runtime for {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        })?;
        self.ensure_runtime_for_artifact(
            artifact.target_key,
            artifact.version,
            artifact.archive_name,
            artifact.library_filename,
            artifact.download_url,
            artifact.size_bytes,
            artifact.sha256,
            cancel,
            on_progress,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn ensure_runtime_for_artifact<F>(
        &self,
        target_key: &str,
        version: &str,
        archive_name: &str,
        library_filename: &str,
        download_url: &str,
        size_bytes: u64,
        expected_sha256: &str,
        cancel: &AtomicBool,
        mut on_progress: F,
    ) -> SpeechResult<ResolvedRuntimePaths>
    where
        F: FnMut(u64, u64),
    {
        let rt_root = self.runtime_root_dir();
        let version_dir = rt_root.join(format!("v{version}"));
        tokio::fs::create_dir_all(&version_dir)
            .await
            .map_err(|e| SpeechError::Storage(format!("failed to create version dir: {e}")))?;

        let final_dir = version_dir.join(target_key);
        let runtime_lock = destination_lock(&final_dir);
        let _runtime_guard = runtime_lock.lock().await;

        if cancel.load(Ordering::Acquire) {
            return Err(SpeechError::Cancelled);
        }
        if let Some(existing) = self.resolve_installed_runtime_for(
            version,
            target_key,
            expected_sha256,
            library_filename,
        ) {
            on_progress(size_bytes, size_bytes);
            return Ok(existing);
        }

        let archive_path = rt_root.join(archive_name);
        self.download_verified_file(
            download_url,
            &archive_path,
            size_bytes,
            expected_sha256,
            cancel,
            &mut on_progress,
        )
        .await?;

        let staging_dir = next_staging_dir(&version_dir, target_key);
        let _ = tokio::fs::remove_dir_all(&staging_dir).await;
        tokio::fs::create_dir_all(&staging_dir)
            .await
            .map_err(|e| SpeechError::Storage(format!("failed to create staging dir: {e}")))?;

        let archive_for_extract = archive_path.clone();
        let staging_for_extract = staging_dir.clone();
        let extract_result = match tokio::task::spawn_blocking(move || {
            extract_tar_gz_safely(&archive_for_extract, &staging_for_extract)
        })
        .await
        {
            Ok(res) => res,
            Err(e) => Err(SpeechError::Storage(format!(
                "runtime extraction task failed: {e}"
            ))),
        };
        let _ = tokio::fs::remove_file(&archive_path).await;
        let _ = tokio::fs::remove_file(verified_marker_path(&archive_path)).await;
        if let Err(err) = extract_result {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
            return Err(err);
        }

        if let Err(err) = write_marker_atomic_async(
            staging_dir.join(RUNTIME_READY_MARKER),
            expected_sha256.as_bytes().to_vec(),
        )
        .await
        {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
            return Err(SpeechError::Storage(format!(
                "failed to write runtime ready marker: {err}"
            )));
        }

        if tokio::fs::try_exists(&final_dir).await.unwrap_or(false) {
            let _ = tokio::fs::remove_dir_all(&final_dir).await;
        }
        if let Err(err) = tokio::fs::rename(&staging_dir, &final_dir).await {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
            return Err(SpeechError::Storage(format!(
                "failed to commit extracted runtime: {err}"
            )));
        }

        self.resolve_installed_runtime_for(version, target_key, expected_sha256, library_filename)
            .ok_or_else(|| {
                SpeechError::Runtime(format!(
                    "extracted runtime archive did not contain {library_filename}"
                ))
            })
    }

    /// Ensures the 1.24 MB MIT-licensed Silero VAD v6.2 GGUF model is installed.
    pub async fn ensure_vad_model<F>(
        &self,
        cancel: &AtomicBool,
        mut on_progress: F,
    ) -> SpeechResult<PathBuf>
    where
        F: FnMut(u64, u64),
    {
        if let Some(existing) = self.resolve_installed_vad() {
            return Ok(existing);
        }
        let dest = self.vad_model_path();
        if self.try_link_known_local_caches(
            SILERO_VAD_ARTIFACT.repository,
            SILERO_VAD_ARTIFACT.revision,
            SILERO_VAD_ARTIFACT.filename,
            SILERO_VAD_ARTIFACT.size_bytes,
            SILERO_VAD_ARTIFACT.sha256,
            &dest,
        )? {
            on_progress(
                SILERO_VAD_ARTIFACT.size_bytes,
                SILERO_VAD_ARTIFACT.size_bytes,
            );
            return Ok(dest);
        }
        let url = SILERO_VAD_ARTIFACT.download_url();
        self.download_verified_file(
            &url,
            &dest,
            SILERO_VAD_ARTIFACT.size_bytes,
            SILERO_VAD_ARTIFACT.sha256,
            cancel,
            &mut on_progress,
        )
        .await?;
        Ok(dest)
    }

    /// Ensures one curated GGUF ASR model is installed (linking from local caches
    /// when available, or resuming HTTP download with SHA-256 verification).
    pub async fn ensure_model<F>(
        &self,
        entry: &SpeechModelCatalogEntry,
        cancel: &AtomicBool,
        mut on_progress: F,
    ) -> SpeechResult<PathBuf>
    where
        F: FnMut(u64, u64),
    {
        if let ModelInstallState::Installed { path, .. } = self.model_state(entry) {
            on_progress(entry.size_bytes, entry.size_bytes);
            return Ok(path);
        }
        let dest = self.model_path(&entry.filename);
        if self.try_link_known_local_caches(
            &entry.repository,
            &entry.revision,
            &entry.filename,
            entry.size_bytes,
            &entry.sha256,
            &dest,
        )? {
            on_progress(entry.size_bytes, entry.size_bytes);
            return Ok(dest);
        }
        let url = entry.download_url();
        self.download_verified_file(
            &url,
            &dest,
            entry.size_bytes,
            &entry.sha256,
            cancel,
            &mut on_progress,
        )
        .await?;
        Ok(dest)
    }

    fn try_link_known_local_caches(
        &self,
        repository: &str,
        revision: &str,
        filename: &str,
        expected_size: u64,
        expected_sha256: &str,
        dest: &Path,
    ) -> SpeechResult<bool> {
        for candidate in discover_external_cache_candidates(repository, revision, filename) {
            let Ok(meta) = fs::metadata(&candidate) else {
                continue;
            };
            if !meta.is_file() || meta.len() != expected_size {
                continue;
            }
            let Ok(canonical) = fs::canonicalize(&candidate) else {
                continue;
            };
            let Ok(actual_sha) = sha256_file(&canonical) else {
                continue;
            };
            if actual_sha.eq_ignore_ascii_case(expected_sha256) {
                self.install_link(&canonical, dest, expected_sha256)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn install_link(&self, source: &Path, dest: &Path, expected_sha256: &str) -> SpeechResult<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| SpeechError::Storage(format!("failed to create model dir: {e}")))?;
        }
        if dest.exists() || fs::symlink_metadata(dest).is_ok() {
            let _ = fs::remove_file(dest);
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(source, dest)
                .map_err(|e| SpeechError::Storage(format!("failed to symlink local model: {e}")))?;
        }
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(source, dest).is_err() {
                fs::hard_link(source, dest).map_err(|e| {
                    SpeechError::Storage(format!("failed to symlink or hardlink local model: {e}"))
                })?;
            }
        }
        let _ = write_marker_atomic(
            &source_marker_path(dest),
            source.to_string_lossy().as_bytes(),
        );
        self.write_verified_marker(dest, expected_sha256)?;
        Ok(())
    }

    fn read_linked_source(&self, dest: &Path) -> Option<PathBuf> {
        if let Ok(target) = fs::read_link(dest) {
            return Some(target);
        }
        read_marker_file_bounded(&source_marker_path(dest))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    fn is_file_verified(&self, path: &Path, expected_size: u64, expected_sha256: &str) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() || meta.len() != expected_size {
            return false;
        }
        let fingerprint = format_stat_fingerprint(&meta, expected_sha256);
        if let Ok(cached) = read_marker_file_bounded(&verified_marker_path(path))
            && cached.trim() == fingerprint
        {
            return true;
        }
        // Fallback: compute SHA-256 once and persist the `.verified` stat fingerprint.
        if let Ok(actual) = sha256_file(path)
            && actual.eq_ignore_ascii_case(expected_sha256)
        {
            let _ = self.write_verified_marker(path, expected_sha256);
            return true;
        }
        false
    }

    fn write_verified_marker(&self, path: &Path, sha256: &str) -> SpeechResult<()> {
        let meta = fs::metadata(path)
            .map_err(|e| SpeechError::Storage(format!("failed to stat verified file: {e}")))?;
        let fingerprint = format_stat_fingerprint(&meta, sha256);
        write_marker_atomic(&verified_marker_path(path), fingerprint.as_bytes())
            .map_err(|e| SpeechError::Storage(format!("failed to write verified marker: {e}")))
    }

    async fn is_file_verified_async(
        &self,
        path: &Path,
        expected_size: u64,
        expected_sha256: &str,
    ) -> bool {
        let Ok(meta) = tokio::fs::metadata(path).await else {
            return false;
        };
        if !meta.is_file() || meta.len() != expected_size {
            return false;
        }
        let fingerprint = format_stat_fingerprint(&meta, expected_sha256);
        if let Ok(cached) = read_marker_file_bounded_async(&verified_marker_path(path)).await
            && cached.trim() == fingerprint
        {
            return true;
        }
        let path_owned = path.to_path_buf();
        let actual = tokio::task::spawn_blocking(move || sha256_file(&path_owned))
            .await
            .ok()
            .and_then(Result::ok);
        if let Some(actual) = actual
            && actual.eq_ignore_ascii_case(expected_sha256)
        {
            let _ = self
                .write_verified_marker_async(path, expected_sha256)
                .await;
            return true;
        }
        false
    }

    async fn write_verified_marker_async(&self, path: &Path, sha256: &str) -> SpeechResult<()> {
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|e| SpeechError::Storage(format!("failed to stat verified file: {e}")))?;
        let fingerprint = format_stat_fingerprint(&meta, sha256);
        write_marker_atomic_async(verified_marker_path(path), fingerprint.into_bytes())
            .await
            .map_err(|e| SpeechError::Storage(format!("failed to write verified marker: {e}")))
    }

    async fn download_verified_file<F>(
        &self,
        url: &str,
        dest: &Path,
        expected_size: u64,
        expected_sha256: &str,
        cancel: &AtomicBool,
        on_progress: &mut F,
    ) -> SpeechResult<()>
    where
        F: FnMut(u64, u64),
    {
        self.download_verified_file_with_idle_timeout(
            url,
            dest,
            expected_size,
            expected_sha256,
            cancel,
            DOWNLOAD_CHUNK_IDLE_TIMEOUT,
            on_progress,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_verified_file_with_idle_timeout<F>(
        &self,
        url: &str,
        dest: &Path,
        expected_size: u64,
        expected_sha256: &str,
        cancel: &AtomicBool,
        chunk_idle_timeout: Duration,
        on_progress: &mut F,
    ) -> SpeechResult<()>
    where
        F: FnMut(u64, u64),
    {
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SpeechError::Storage(format!("failed to create directory: {e}")))?;
        }

        let dest_lock = destination_lock(dest);
        let _dest_guard = dest_lock.lock().await;

        if cancel.load(Ordering::Acquire) {
            return Err(SpeechError::Cancelled);
        }
        if self
            .is_file_verified_async(dest, expected_size, expected_sha256)
            .await
        {
            on_progress(expected_size, expected_size);
            return Ok(());
        }

        let part = part_path(dest);
        let client = download_http_client()?;

        let mut no_progress_attempts = 0usize;
        let mut best_written = 0u64;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(SpeechError::Cancelled);
            }
            let existing_len = check_part_path_regular(&part)
                .await?
                .map(|m| m.len())
                .unwrap_or(0);
            if expected_size > 0 && existing_len > expected_size {
                let _ = tokio::fs::remove_file(&part).await;
            }
            let offset = check_part_path_regular(&part)
                .await?
                .map(|m| m.len())
                .unwrap_or(0);
            if offset == expected_size && expected_size > 0 {
                // Already fully downloaded to `.part`; proceed straight to verification.
                break;
            }
            best_written = best_written.max(offset);

            let mut req = client.get(url);
            if offset > 0 {
                req = req.header(RANGE, format!("bytes={offset}-"));
            }

            let response = match req.send().await {
                Ok(resp) => resp,
                Err(err) => {
                    no_progress_attempts += 1;
                    if no_progress_attempts >= MAX_NO_PROGRESS_RETRIES {
                        return Err(SpeechError::Download(format!(
                            "download request failed: {err}"
                        )));
                    }
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    continue;
                }
            };

            let status = response.status();
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && offset > 0 {
                let _ = tokio::fs::remove_file(&part).await;
                best_written = 0;
                continue;
            }
            if !status.is_success() {
                return Err(SpeechError::Download(format!(
                    "download endpoint returned HTTP {}",
                    status.as_u16()
                )));
            }

            let resuming = offset > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
            if resuming
                && content_range_start(response.headers()).is_some_and(|start| start != offset)
            {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(SpeechError::Download(format!(
                    "download server resumed at unexpected range offset (expected {offset})"
                )));
            }

            let mut written = if resuming { offset } else { 0 };
            if expected_size > 0
                && let Some(content_len) = response.content_length()
                && written
                    .checked_add(content_len)
                    .is_none_or(|total| total > expected_size)
            {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(SpeechError::Download(format!(
                    "download content-length exceeds expected size (expected {expected_size} bytes, server announced {} bytes)",
                    written.saturating_add(content_len)
                )));
            }

            let mut file = open_part_file(&part, resuming).await?;

            on_progress(written, expected_size);

            let mut stream = response.bytes_stream();
            let mut stream_err: Option<String> = None;
            loop {
                match next_chunk_with_timeout_and_cancel(&mut stream, cancel, chunk_idle_timeout)
                    .await
                {
                    Ok(Some(Ok(chunk))) => {
                        let next_written = written.checked_add(chunk.len() as u64);
                        if expected_size > 0
                            && next_written.is_none_or(|total| total > expected_size)
                        {
                            drop(file);
                            let _ = tokio::fs::remove_file(&part).await;
                            return Err(SpeechError::Download(format!(
                                "download exceeded expected size (expected {expected_size} bytes, received {} bytes)",
                                written.saturating_add(chunk.len() as u64)
                            )));
                        }
                        file.write_all(&chunk).await.map_err(|e| {
                            SpeechError::Storage(format!("failed writing download chunk: {e}"))
                        })?;
                        written = next_written.unwrap_or(u64::MAX);
                        on_progress(
                            if expected_size > 0 {
                                written.min(expected_size)
                            } else {
                                written
                            },
                            expected_size,
                        );
                    }
                    Ok(Some(Err(err))) => {
                        stream_err = Some(err.to_string());
                        break;
                    }
                    Ok(None) => break,
                    Err(ChunkWaitError::Cancelled) => {
                        let _ = file.flush().await;
                        drop(file);
                        return Err(SpeechError::Cancelled);
                    }
                    Err(ChunkWaitError::TimedOut) => {
                        stream_err = Some(format!(
                            "download stream stalled for {}s",
                            chunk_idle_timeout.as_secs()
                        ));
                        break;
                    }
                }
            }
            file.flush()
                .await
                .map_err(|e| SpeechError::Storage(format!("failed flushing download file: {e}")))?;
            if stream_err.is_none() && (expected_size == 0 || written >= expected_size) {
                file.sync_all().await.map_err(|e| {
                    SpeechError::Storage(format!("failed syncing download file: {e}"))
                })?;
            }
            drop(file);

            if let Some(err) = stream_err {
                if written > best_written {
                    best_written = written;
                    no_progress_attempts = 0;
                } else {
                    no_progress_attempts += 1;
                }
                if no_progress_attempts >= MAX_NO_PROGRESS_RETRIES {
                    return Err(SpeechError::Download(format!(
                        "download stream interrupted: {err}"
                    )));
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
                continue;
            }

            if written < expected_size {
                if written > best_written {
                    best_written = written;
                    no_progress_attempts = 0;
                    continue;
                }
                no_progress_attempts += 1;
                if no_progress_attempts >= MAX_NO_PROGRESS_RETRIES {
                    return Err(SpeechError::Download(format!(
                        "incomplete download ({written}/{expected_size} bytes)"
                    )));
                }
                continue;
            }
            break;
        }

        if cancel.load(Ordering::Acquire) {
            return Err(SpeechError::Cancelled);
        }

        let actual_len = check_part_path_regular(&part)
            .await?
            .map(|m| m.len())
            .unwrap_or(0);
        if actual_len != expected_size {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(SpeechError::Verification(format!(
                "downloaded size mismatch (expected {expected_size} bytes, got {actual_len} bytes)"
            )));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            tokio::fs::set_permissions(&part, fs::Permissions::from_mode(0o600))
                .await
                .map_err(|e| {
                    SpeechError::Storage(format!("failed to set partial file permissions: {e}"))
                })?;
        }

        let part_for_hash = part.clone();
        let actual_sha = tokio::task::spawn_blocking(move || sha256_file(&part_for_hash))
            .await
            .map_err(|e| SpeechError::Verification(format!("SHA-256 task failed: {e}")))??;
        if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(SpeechError::Verification(format!(
                "downloaded SHA-256 mismatch (expected {expected_sha256}, got {actual_sha})"
            )));
        }

        #[cfg(windows)]
        let _ = tokio::fs::remove_file(dest).await;
        tokio::fs::rename(&part, dest)
            .await
            .map_err(|e| SpeechError::Storage(format!("failed to commit downloaded file: {e}")))?;
        let _ = tokio::fs::remove_file(source_marker_path(dest)).await;
        self.write_verified_marker_async(dest, expected_sha256)
            .await?;
        on_progress(expected_size, expected_size);
        Ok(())
    }
}

fn is_local_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || a == 0
        || ip.is_broadcast()
        || ip.is_multicast()
        || (a == 100 && (64..=127).contains(&b))
}

fn is_local_or_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_local_or_private_ipv4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
}

fn is_local_or_private_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || host == "internal"
                || host.ends_with(".internal")
                || matches!(host.as_str(), "metadata.goog" | "instance-data")
        }
        Some(url::Host::Ipv4(ip)) => is_local_or_private_ipv4(ip),
        Some(url::Host::Ipv6(ip)) => is_local_or_private_ipv6(ip),
        None => false,
    }
}

fn speech_download_redirect_allowed(
    previous: &[url::Url],
    target: &url::Url,
) -> Result<(), &'static str> {
    // `previous` includes the initial request URL, so `previous.len()` equals
    // the 1-based redirect hop count (1..=MAX_DOWNLOAD_REDIRECTS are allowed).
    if previous.len() > MAX_DOWNLOAD_REDIRECTS {
        return Err("too many redirects");
    }
    if !matches!(target.scheme(), "http" | "https") || target.host().is_none() {
        return Err("unsupported download redirect scheme");
    }
    if previous.is_empty() {
        return Err("missing download redirect origin");
    }
    if previous.iter().any(|url| url.scheme() == "https") && target.scheme() == "http" {
        return Err("HTTPS-to-HTTP download redirect blocked");
    }
    if previous.iter().any(|url| !is_local_or_private_host(url)) && is_local_or_private_host(target)
    {
        return Err("cross-network download redirect to local or private host blocked");
    }
    Ok(())
}

fn speech_download_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match speech_download_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

fn download_http_client() -> SpeechResult<&'static reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let built = reqwest::Client::builder()
        .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
        .redirect(speech_download_redirect_policy())
        .user_agent(DOWNLOAD_USER_AGENT)
        .build()
        .map_err(|e| SpeechError::Download(format!("HTTP client init failed: {e}")))?;
    Ok(CLIENT.get_or_init(|| built))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkWaitError {
    Cancelled,
    TimedOut,
}

async fn next_chunk_with_timeout_and_cancel<S, T>(
    stream: &mut S,
    cancel: &AtomicBool,
    idle_timeout: Duration,
) -> Result<Option<T>, ChunkWaitError>
where
    S: futures_util::Stream<Item = T> + Unpin,
{
    let deadline = tokio::time::Instant::now() + idle_timeout;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ChunkWaitError::Cancelled);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(ChunkWaitError::TimedOut);
        }
        let step = deadline
            .saturating_duration_since(now)
            .min(DOWNLOAD_CANCEL_POLL_INTERVAL);
        match tokio::time::timeout(step, stream.next()).await {
            Ok(item) => {
                if cancel.load(Ordering::Acquire) {
                    return Err(ChunkWaitError::Cancelled);
                }
                return Ok(item);
            }
            Err(_) => {
                // Poll slice elapsed; loop re-checks cancel flag and overall idle deadline.
            }
        }
    }
}

async fn check_part_path_regular(part: &Path) -> SpeechResult<Option<fs::Metadata>> {
    match tokio::fs::symlink_metadata(part).await {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(SpeechError::Storage(
                    "refusing non-regular partial download path".into(),
                ));
            }
            Ok(Some(meta))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(SpeechError::Storage(format!(
            "failed to inspect partial download path: {err}"
        ))),
    }
}

async fn open_part_file(part: &Path, resuming: bool) -> SpeechResult<tokio::fs::File> {
    check_part_path_regular(part).await?;

    let mut std_opts = OpenOptions::new();
    if resuming {
        std_opts.create(true).append(true);
    } else {
        std_opts.write(true).create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        std_opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }

    let file = tokio::fs::OpenOptions::from(std_opts)
        .open(part)
        .await
        .map_err(|err| {
            #[cfg(unix)]
            if err.raw_os_error() == Some(libc::ELOOP) {
                return SpeechError::Storage("refusing non-regular partial download path".into());
            }
            SpeechError::Storage(format!("failed to open partial file: {err}"))
        })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let meta = file.metadata().await.map_err(|e| {
            SpeechError::Storage(format!("failed to inspect opened partial file: {e}"))
        })?;
        if !meta.file_type().is_file() {
            return Err(SpeechError::Storage(
                "refusing non-regular partial download path".into(),
            ));
        }
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .await
            .map_err(|e| {
                SpeechError::Storage(format!("failed to set partial file permissions: {e}"))
            })?;
    }

    Ok(file)
}

fn normalize_lock_key(path: &Path) -> PathBuf {
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name())
        && let Ok(canonical_parent) = fs::canonicalize(parent)
    {
        return canonical_parent.join(file_name);
    }
    path.to_path_buf()
}

fn destination_lock(path: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let key = normalize_lock_key(path);
    let mut map = LOCKS
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    map.insert(key, Arc::downgrade(&lock));
    map.retain(|_, weak| weak.strong_count() > 0);
    lock
}

fn next_staging_dir(version_dir: &Path, target_key: &str) -> PathBuf {
    static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    version_dir.join(format!("{target_key}.staging-{}-{seq}", std::process::id()))
}

fn content_range_start(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let value = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let rest = value.trim().strip_prefix("bytes ")?;
    let (start, _) = rest.split_once('-')?;
    start.trim().parse().ok()
}

fn part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn verified_marker_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".verified");
    PathBuf::from(os)
}

fn source_marker_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".source");
    PathBuf::from(os)
}

static MARKER_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

fn is_hidden_temp_marker_name(name: &OsStr) -> bool {
    let lossy = name.to_string_lossy();
    lossy.starts_with('.') && lossy.contains(".tmp.")
}

fn write_marker_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().filter(|n| !n.is_empty()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "marker path must have a file name",
        )
    })?;
    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = MARKER_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = path.with_file_name(tmp_name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&tmp_path);
                        return Err(err);
                    }
                }
                opened = Some((tmp_path, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    let Some((tmp_path, mut file)) = opened else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temp file for marker write",
        ));
    };
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

async fn write_marker_atomic_async(path: PathBuf, bytes: Vec<u8>) -> io::Result<()> {
    tokio::task::spawn_blocking(move || write_marker_atomic(&path, &bytes))
        .await
        .map_err(|err| io::Error::other(format!("marker write task failed: {err}")))?
}

fn format_stat_fingerprint(meta: &fs::Metadata, sha256: &str) -> String {
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    format!(
        "{}:{}:{}:{}",
        sha256.to_ascii_lowercase(),
        meta.len(),
        secs,
        nanos
    )
}

pub fn sha256_file(path: &Path) -> SpeechResult<String> {
    let mut file = File::open(path)
        .map_err(|e| SpeechError::Storage(format!("failed to open file for SHA-256: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| SpeechError::Storage(format!("failed reading file for SHA-256: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Safely extracts a `.tar.gz` archive into `dest_dir`, rejecting any absolute
/// or parent-traversal (`..`) paths, tar link entries, on-disk symlink ancestors
/// or targets under `dest_dir`, and archives exceeding entry/byte budgets.
fn extract_tar_gz_safely(archive_path: &Path, dest_dir: &Path) -> SpeechResult<()> {
    extract_tar_gz_safely_with_limits(
        archive_path,
        dest_dir,
        MAX_RUNTIME_ARCHIVE_ENTRIES,
        MAX_RUNTIME_ARCHIVE_SINGLE_FILE_BYTES,
        MAX_RUNTIME_ARCHIVE_TOTAL_BYTES,
    )
}

fn ensure_dest_dir_not_symlink(dest_dir: &Path) -> SpeechResult<()> {
    match fs::symlink_metadata(dest_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(SpeechError::Verification(format!(
                    "refused symlink extraction destination `{}`",
                    dest_dir.display()
                )));
            }
            if !meta.is_dir() {
                return Err(SpeechError::Verification(format!(
                    "extraction destination `{}` is not a directory",
                    dest_dir.display()
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(SpeechError::Storage(format!(
            "failed inspecting extraction destination `{}`: {err}",
            dest_dir.display()
        ))),
    }
}

fn ensure_no_symlink_components(dest_dir: &Path, rel: &Path) -> SpeechResult<()> {
    ensure_dest_dir_not_symlink(dest_dir)?;
    let mut current = dest_dir.to_path_buf();
    for component in rel.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(SpeechError::Verification(format!(
                            "refused symlink path component `{}` under extraction destination",
                            current.display()
                        )));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => break,
                    Err(err) => {
                        return Err(SpeechError::Storage(format!(
                            "failed inspecting extraction path `{}`: {err}",
                            current.display()
                        )));
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SpeechError::Verification(format!(
                    "refused unsafe tar entry path `{}`",
                    rel.display()
                )));
            }
        }
    }
    Ok(())
}

fn create_dir_all_no_symlinks(dest_dir: &Path, rel: &Path) -> SpeechResult<()> {
    ensure_dest_dir_not_symlink(dest_dir)?;
    if matches!(fs::symlink_metadata(dest_dir), Err(ref err) if err.kind() == io::ErrorKind::NotFound)
    {
        fs::create_dir_all(dest_dir)
            .map_err(|e| SpeechError::Storage(format!("failed creating extraction dir: {e}")))?;
        ensure_dest_dir_not_symlink(dest_dir)?;
    }

    let mut current = dest_dir.to_path_buf();
    for component in rel.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(SpeechError::Verification(format!(
                            "refused symlink directory component `{}` under extraction destination",
                            current.display()
                        )));
                    }
                    Ok(meta) if !meta.is_dir() => {
                        return Err(SpeechError::Verification(format!(
                            "refused non-directory path component `{}` under extraction destination",
                            current.display()
                        )));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        fs::create_dir(&current).map_err(|e| {
                            SpeechError::Storage(format!("failed creating dir: {e}"))
                        })?;
                        let meta = fs::symlink_metadata(&current).map_err(|e| {
                            SpeechError::Storage(format!(
                                "failed verifying created dir `{}`: {e}",
                                current.display()
                            ))
                        })?;
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return Err(SpeechError::Verification(format!(
                                "refused symlink directory component `{}` under extraction destination",
                                current.display()
                            )));
                        }
                    }
                    Err(err) => {
                        return Err(SpeechError::Storage(format!(
                            "failed inspecting directory component `{}`: {err}",
                            current.display()
                        )));
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SpeechError::Verification(format!(
                    "refused unsafe tar entry path `{}`",
                    rel.display()
                )));
            }
        }
    }
    Ok(())
}

fn open_extracted_file_nofollow(target: &Path) -> SpeechResult<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(target).map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return SpeechError::Verification(format!(
                "refused symlink extraction target `{}`",
                target.display()
            ));
        }
        SpeechError::Storage(format!("failed creating file: {err}"))
    })?;
    let meta = file
        .metadata()
        .map_err(|e| SpeechError::Storage(format!("failed inspecting extracted file: {e}")))?;
    if !meta.file_type().is_file() {
        return Err(SpeechError::Verification(format!(
            "refused non-regular extraction target `{}`",
            target.display()
        )));
    }
    Ok(file)
}

fn copy_bounded_to_file(
    reader: &mut dyn Read,
    target: &Path,
    rel: &Path,
    entry_limit: u64,
) -> SpeechResult<u64> {
    let mut out = open_extracted_file_nofollow(target)?;
    let mut limited = reader.take(entry_limit.saturating_add(1));
    let copy_res = io::copy(&mut limited, &mut out);
    drop(out);
    let copied = match copy_res {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_file(target);
            return Err(SpeechError::Storage(format!(
                "failed extracting file `{}`: {err}",
                rel.display()
            )));
        }
    };
    if copied > entry_limit {
        let _ = fs::remove_file(target);
        return Err(SpeechError::Verification(format!(
            "runtime archive entry `{}` exceeded extraction byte limit ({entry_limit} bytes)",
            rel.display()
        )));
    }
    Ok(copied)
}

fn extract_tar_gz_safely_with_limits(
    archive_path: &Path,
    dest_dir: &Path,
    max_entries: usize,
    max_single_file_bytes: u64,
    max_total_bytes: u64,
) -> SpeechResult<()> {
    ensure_dest_dir_not_symlink(dest_dir)?;

    let file = File::open(archive_path)
        .map_err(|e| SpeechError::Storage(format!("failed to open runtime archive: {e}")))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| SpeechError::Storage(format!("failed to read runtime archive: {e}")))?;

    let mut entry_count = 0usize;
    let mut total_bytes = 0u64;

    for entry_res in entries {
        entry_count = entry_count.saturating_add(1);
        if entry_count > max_entries {
            return Err(SpeechError::Verification(format!(
                "runtime archive exceeded maximum entry budget ({max_entries})"
            )));
        }

        let mut entry =
            entry_res.map_err(|e| SpeechError::Storage(format!("corrupt tar entry: {e}")))?;
        let rel = entry
            .path()
            .map_err(|e| SpeechError::Storage(format!("invalid tar entry path: {e}")))?
            .into_owned();
        if rel.is_absolute()
            || rel.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(SpeechError::Verification(format!(
                "refused unsafe tar entry path `{}`",
                rel.display()
            )));
        }

        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(SpeechError::Verification(format!(
                "refused unsafe tar link entry `{}`",
                rel.display()
            )));
        }

        if entry_type.is_dir() {
            ensure_no_symlink_components(dest_dir, &rel)?;
            create_dir_all_no_symlinks(dest_dir, &rel)?;
        } else if entry_type.is_file() {
            if !rel.components().any(|c| matches!(c, Component::Normal(_))) {
                return Err(SpeechError::Verification(format!(
                    "refused empty tar file entry path `{}`",
                    rel.display()
                )));
            }
            ensure_no_symlink_components(dest_dir, &rel)?;
            let rel_parent = rel.parent().unwrap_or_else(|| Path::new(""));
            create_dir_all_no_symlinks(dest_dir, rel_parent)?;
            ensure_no_symlink_components(dest_dir, &rel)?;

            let remaining_total = max_total_bytes.saturating_sub(total_bytes);
            let declared_size = entry.size();
            if declared_size > max_single_file_bytes {
                return Err(SpeechError::Verification(format!(
                    "runtime archive entry `{}` ({declared_size} bytes) exceeds single-file limit ({max_single_file_bytes} bytes)",
                    rel.display()
                )));
            }
            if declared_size > remaining_total {
                return Err(SpeechError::Verification(format!(
                    "runtime archive entry `{}` ({declared_size} bytes) exceeds total extraction limit ({max_total_bytes} bytes)",
                    rel.display()
                )));
            }

            let entry_limit = max_single_file_bytes.min(remaining_total);
            let target = dest_dir.join(&rel);
            let copied = copy_bounded_to_file(&mut entry, &target, &rel, entry_limit)?;
            total_bytes = total_bytes.saturating_add(copied);
        }
    }
    Ok(())
}

/// Recursively locates `libtranscribe.{so,dylib}` / `transcribe.dll` under `dir`.
pub fn find_transcribe_library_in_dir(dir: &Path) -> Option<PathBuf> {
    let expected = current_host_runtime_artifact()
        .map(|a| a.library_filename)
        .unwrap_or(if cfg!(target_os = "macos") {
            "libtranscribe.dylib"
        } else if cfg!(target_os = "windows") {
            "transcribe.dll"
        } else {
            "libtranscribe.so"
        });
    find_named_file_in_dir(dir, expected)
}

fn find_named_file_in_dir(dir: &Path, expected_filename: &str) -> Option<PathBuf> {
    find_named_file_in_dir_with_limit(dir, expected_filename, MAX_DIR_SCAN_ENTRIES)
}

fn find_named_file_in_dir_with_limit(
    dir: &Path,
    expected_filename: &str,
    max_entries: usize,
) -> Option<PathBuf> {
    let Ok(root_meta) = fs::symlink_metadata(dir) else {
        return None;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return None;
    }

    let mut stack = vec![dir.to_path_buf()];
    let mut visited = 0usize;
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            if visited >= max_entries {
                return None;
            }
            visited += 1;

            let file_name = entry.file_name();
            if is_hidden_temp_marker_name(&file_name) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_file() && file_name.to_str().is_some_and(|n| n == expected_filename) {
                return Some(entry.path());
            }
            if ft.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    None
}

fn discover_external_cache_candidates(
    repository: &str,
    revision: &str,
    filename: &str,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    else {
        return out;
    };

    // HuggingFace hub cache: ~/.cache/huggingface/hub/models--<owner>--<repo>/snapshots/<rev>/<file>
    let hf_hub = std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache").join("huggingface").join("hub"));
    let hf_dir_name = format!("models--{}", repository.replace('/', "--"));
    out.push(
        hf_hub
            .join(&hf_dir_name)
            .join("snapshots")
            .join(revision)
            .join(filename),
    );

    // T3 Code / Handy local speech model directories (zero-copy reuse).
    out.push(
        home.join(".t3")
            .join("userdata")
            .join("speech")
            .join("models")
            .join(filename),
    );
    out.push(
        home.join(".t3code")
            .join("speech")
            .join("models")
            .join(filename),
    );
    out.push(
        home.join(".local")
            .join("share")
            .join("handy")
            .join("models")
            .join(filename),
    );
    #[cfg(target_os = "macos")]
    {
        out.push(
            home.join("Library")
                .join("Application Support")
                .join("com.pais.handy")
                .join("models")
                .join(filename),
        );
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            out.push(appdata.join("com.pais.handy").join("models").join(filename));
            out.push(
                appdata
                    .join("t3code")
                    .join("speech")
                    .join("models")
                    .join(filename),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tokio::io::AsyncReadExt as _;
    use tokio::net::TcpListener;

    use super::*;

    fn sha256_bytes(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 512];
        loop {
            let n = socket.read(&mut tmp).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 16 * 1024 {
                break;
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn build_test_runtime_tar_gz(library_rel_path: &str, library_bytes: &[u8]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(library_bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, library_rel_path, library_bytes)
            .unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn link_local_model_and_delete_preserves_original_source_file() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));

        let source_dir = tmp.path().join("external");
        fs::create_dir_all(&source_dir).unwrap();
        let src_file = source_dir.join("test.gguf");
        let payload = b"GGUF-synthetic-test-payload";
        fs::write(&src_file, payload).unwrap();
        let digest = sha256_file(&src_file).unwrap();

        let dest = store.model_path("test.gguf");
        store.install_link(&src_file, &dest, &digest).unwrap();
        assert!(store.is_file_verified(&dest, payload.len() as u64, &digest));
        assert_eq!(store.read_linked_source(&dest), Some(src_file.clone()));

        // Removing the link must NOT delete the original user file.
        fs::remove_file(&dest).unwrap();
        assert!(src_file.exists());
    }

    #[tokio::test]
    async fn download_rejects_oversized_chunked_stream_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let chunks_sent = Arc::new(AtomicUsize::new(0));
        let chunks_sent_server = Arc::clone(&chunks_sent);

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _req = read_http_request(&mut socket).await;
            let header =
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            socket.write_all(header.as_bytes()).await.unwrap();

            // Expected size is 1024 bytes; send 1024 bytes then attempt 64 extra 1 KiB chunks.
            let chunk = vec![b'A'; 512];
            for _ in 0..66 {
                let frame = format!("{:x}\r\n", chunk.len());
                if socket.write_all(frame.as_bytes()).await.is_err()
                    || socket.write_all(&chunk).await.is_err()
                    || socket.write_all(b"\r\n").await.is_err()
                {
                    break;
                }
                chunks_sent_server.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        let dest = store.model_path("oversized-chunked.gguf");
        let expected_payload = vec![b'A'; 1024];
        let expected_sha = sha256_bytes(&expected_payload);
        let cancel = AtomicBool::new(false);

        let err = store
            .download_verified_file(
                &format!("http://{addr}/model.gguf"),
                &dest,
                expected_payload.len() as u64,
                &expected_sha,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect_err("oversized stream must fail immediately");

        match err {
            SpeechError::Download(msg) => {
                assert!(
                    msg.contains("exceeded expected size"),
                    "unexpected download error: {msg}"
                );
            }
            other => panic!("expected SpeechError::Download, got {other:?}"),
        }
        assert!(!dest.exists(), "destination must not exist after abort");
        assert!(
            !part_path(&dest).exists(),
            ".part file must be removed after oversized abort"
        );
        assert!(
            chunks_sent.load(Ordering::SeqCst) < 20,
            "client should abort promptly instead of draining oversized stream (sent {} chunks)",
            chunks_sent.load(Ordering::SeqCst)
        );
        let _ = server.await;
    }

    #[tokio::test]
    async fn download_rejects_oversized_content_length_upfront() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _req = read_http_request(&mut socket).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(&vec![b'B'; 4096]).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        let dest = store.model_path("oversized-cl.gguf");
        let expected_payload = vec![b'B'; 1024];
        let expected_sha = sha256_bytes(&expected_payload);
        let cancel = AtomicBool::new(false);

        let err = store
            .download_verified_file(
                &format!("http://{addr}/model.gguf"),
                &dest,
                expected_payload.len() as u64,
                &expected_sha,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect_err("oversized content-length must fail upfront");

        assert!(matches!(err, SpeechError::Download(_)));
        assert!(!dest.exists());
        assert!(!part_path(&dest).exists());
        let _ = server.await;
    }

    #[tokio::test]
    async fn download_rejects_oversized_206_resume_stream_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _req = read_http_request(&mut socket).await;
            // Client already has 512 bytes and expects 1024 total; server sends 206 with 1024 more bytes (1536 total).
            let header = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 512-1535/1536\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(header.as_bytes()).await;
            let chunk = vec![b'C'; 1024];
            let frame = format!("{:x}\r\n", chunk.len());
            let _ = socket.write_all(frame.as_bytes()).await;
            let _ = socket.write_all(&chunk).await;
            let _ = socket.write_all(b"\r\n0\r\n\r\n").await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        let dest = store.model_path("oversized-206.gguf");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(part_path(&dest), vec![b'C'; 512]).unwrap();

        let expected_payload = vec![b'C'; 1024];
        let expected_sha = sha256_bytes(&expected_payload);
        let cancel = AtomicBool::new(false);

        let err = store
            .download_verified_file(
                &format!("http://{addr}/model.gguf"),
                &dest,
                expected_payload.len() as u64,
                &expected_sha,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect_err("oversized 206 resume stream must fail immediately");

        assert!(matches!(err, SpeechError::Download(_)));
        assert!(!dest.exists());
        assert!(!part_path(&dest).exists());
        let _ = server.await;
    }

    #[tokio::test]
    async fn download_truncates_part_and_resets_written_when_resume_returns_200_ok() {
        let payload: Vec<u8> = (0u32..2048).map(|i| (i % 251) as u8).collect();
        let digest = sha256_bytes(&payload);
        let payload_server = payload.clone();
        let saw_range = Arc::new(AtomicBool::new(false));
        let saw_range_server = Arc::clone(&saw_range);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut socket).await;
            if req.to_ascii_lowercase().contains("range: bytes=512-") {
                saw_range_server.store(true, Ordering::SeqCst);
            }
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload_server.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&payload_server).await.unwrap();
        });

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        let dest = store.model_path("resume-200.gguf");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        // Pre-populate stale `.part` bytes; server will ignore Range and reply 200 OK.
        fs::write(part_path(&dest), vec![0xAAu8; 512]).unwrap();

        let cancel = AtomicBool::new(false);
        let mut progress_points = Vec::new();
        store
            .download_verified_file(
                &format!("http://{addr}/model.gguf"),
                &dest,
                payload.len() as u64,
                &digest,
                &cancel,
                &mut |done, total| progress_points.push((done, total)),
            )
            .await
            .unwrap();

        assert!(saw_range.load(Ordering::SeqCst));
        assert_eq!(progress_points.first().copied(), Some((0, 2048)));
        assert_eq!(fs::read(&dest).unwrap(), payload);
        assert!(!part_path(&dest).exists());
        let _ = server.await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_download_verified_file_calls_serialize_cleanly() {
        let payload: Vec<u8> = (0u32..8192).map(|i| ((i * 31) % 256) as u8).collect();
        let digest = sha256_bytes(&payload);
        let request_count = Arc::new(AtomicUsize::new(0));
        let request_count_server = Arc::clone(&request_count);
        let payload_server = Arc::new(payload.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                request_count_server.fetch_add(1, Ordering::SeqCst);
                let payload = Arc::clone(&payload_server);
                tokio::spawn(async move {
                    let _req = read_http_request(&mut socket).await;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    if socket.write_all(header.as_bytes()).await.is_err() {
                        return;
                    }
                    for chunk in payload.chunks(1024) {
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(12)).await;
                    }
                });
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let home_dir = tmp.path().join("home");
        let url = format!("http://{addr}/concurrent.gguf");
        let barrier = Arc::new(tokio::sync::Barrier::new(4));

        let mut tasks = Vec::new();
        for _ in 0..4 {
            let store = SpeechModelStore::new(&home_dir);
            let url = url.clone();
            let digest = digest.clone();
            let barrier = Arc::clone(&barrier);
            let expected_len = payload.len() as u64;
            tasks.push(tokio::spawn(async move {
                let dest = store.model_path("concurrent.gguf");
                let cancel = AtomicBool::new(false);
                barrier.wait().await;
                store
                    .download_verified_file(
                        &url,
                        &dest,
                        expected_len,
                        &digest,
                        &cancel,
                        &mut |_, _| {},
                    )
                    .await
            }));
        }

        for task in tasks {
            task.await.unwrap().unwrap();
        }

        let store = SpeechModelStore::new(&home_dir);
        let dest = store.model_path("concurrent.gguf");
        assert_eq!(fs::read(&dest).unwrap(), payload);
        assert!(store.is_file_verified(&dest, payload.len() as u64, &digest));
        assert!(!part_path(&dest).exists());
        assert_eq!(
            request_count.load(Ordering::SeqCst),
            1,
            "concurrent callers for the same destination should serialize and share one download"
        );
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_ensure_runtime_calls_serialize_and_use_unique_staging_dirs() {
        let lib_bytes = b"fake-transcribe-native-library-payload";
        let archive = build_test_runtime_tar_gz("nested/libtranscribe_test.so", lib_bytes);
        let archive_sha = sha256_bytes(&archive);
        let request_count = Arc::new(AtomicUsize::new(0));
        let request_count_server = Arc::clone(&request_count);
        let archive_server = Arc::new(archive.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                request_count_server.fetch_add(1, Ordering::SeqCst);
                let archive = Arc::clone(&archive_server);
                tokio::spawn(async move {
                    let _req = read_http_request(&mut socket).await;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        archive.len()
                    );
                    if socket.write_all(header.as_bytes()).await.is_err() {
                        return;
                    }
                    for chunk in archive.chunks(64) {
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(8)).await;
                    }
                });
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let home_dir = tmp.path().join("home");
        let url = format!("http://{addr}/runtime.tar.gz");
        let barrier = Arc::new(tokio::sync::Barrier::new(4));

        // Verify staging dir names are unique even within the same process.
        let s1 = next_staging_dir(tmp.path(), "linux-x86_64");
        let s2 = next_staging_dir(tmp.path(), "linux-x86_64");
        assert_ne!(s1, s2);

        let mut tasks = Vec::new();
        for _ in 0..4 {
            let store = SpeechModelStore::new(&home_dir);
            let url = url.clone();
            let archive_sha = archive_sha.clone();
            let barrier = Arc::clone(&barrier);
            let archive_len = archive.len() as u64;
            tasks.push(tokio::spawn(async move {
                let cancel = AtomicBool::new(false);
                barrier.wait().await;
                store
                    .ensure_runtime_for_artifact(
                        "test-target",
                        "0.6.0-test",
                        "runtime-test.tar.gz",
                        "libtranscribe_test.so",
                        &url,
                        archive_len,
                        &archive_sha,
                        &cancel,
                        |_, _| {},
                    )
                    .await
            }));
        }

        let mut results = Vec::new();
        for task in tasks {
            results.push(task.await.unwrap().unwrap());
        }

        let first = &results[0];
        assert!(results.iter().all(|r| r == first));
        assert_eq!(fs::read(&first.library_path).unwrap(), lib_bytes);
        assert_eq!(
            request_count.load(Ordering::SeqCst),
            1,
            "concurrent ensure_runtime calls should serialize and download/extract once"
        );

        let version_dir = SpeechModelStore::new(&home_dir)
            .runtime_root_dir()
            .join("v0.6.0-test");
        for entry in fs::read_dir(&version_dir).unwrap().flatten() {
            assert!(
                !entry.file_name().to_string_lossy().contains(".staging-"),
                "stale staging directory left behind: {}",
                entry.path().display()
            );
        }
        server.abort();
    }

    fn collect_tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[tokio::test]
    async fn atomic_verified_source_and_runtime_markers_leave_no_tmp_files() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));

        let source_dir = tmp.path().join("external");
        fs::create_dir_all(&source_dir).unwrap();
        let src_file = source_dir.join("atomic-test.gguf");
        let payload = b"GGUF-atomic-marker-test";
        fs::write(&src_file, payload).unwrap();
        let digest = sha256_file(&src_file).unwrap();

        // `.source` and sync `.verified` written via `install_link`.
        let dest = store.model_path("atomic-test.gguf");
        store.install_link(&src_file, &dest, &digest).unwrap();
        assert_eq!(
            fs::read_to_string(source_marker_path(&dest)).unwrap(),
            src_file.to_string_lossy()
        );
        assert!(store.is_file_verified(&dest, payload.len() as u64, &digest));

        // Async `.verified` overwrite and runtime `.ready` marker write.
        store
            .write_verified_marker_async(&dest, &digest)
            .await
            .unwrap();
        assert!(
            store
                .is_file_verified_async(&dest, payload.len() as u64, &digest)
                .await
        );

        let rt_dir = store
            .runtime_root_dir()
            .join("v0.6.0-atomic")
            .join("test-target");
        let ready_path = rt_dir.join(RUNTIME_READY_MARKER);
        write_marker_atomic_async(ready_path.clone(), digest.as_bytes().to_vec())
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&ready_path).unwrap(), digest);

        // Overwriting existing `.ready` marker atomically replaces it.
        let updated_digest = "deadbeef".repeat(8);
        write_marker_atomic_async(ready_path.clone(), updated_digest.as_bytes().to_vec())
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&ready_path).unwrap(), updated_digest);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for marker in [
                verified_marker_path(&dest),
                source_marker_path(&dest),
                ready_path.clone(),
            ] {
                let mode = fs::metadata(&marker).unwrap().permissions().mode() & 0o777;
                assert_eq!(
                    mode,
                    0o600,
                    "marker {} must be owner-only 0600",
                    marker.display()
                );
            }
        }

        assert!(
            collect_tmp_entries(&store.models_dir()).is_empty(),
            "no .tmp. files may remain in models dir"
        );
        assert!(
            collect_tmp_entries(&rt_dir).is_empty(),
            "no .tmp. files may remain in runtime dir"
        );

        // Hidden `.tmp.` files must not confuse directory scans.
        let fake_tmp_dir = rt_dir.join(".libtranscribe.so.tmp.123.0");
        fs::create_dir_all(&fake_tmp_dir).unwrap();
        fs::write(fake_tmp_dir.join("libtranscribe_test.so"), b"fake").unwrap();
        assert_eq!(
            find_named_file_in_dir(&rt_dir, "libtranscribe_test.so"),
            None
        );
    }

    #[tokio::test]
    async fn atomic_marker_write_cleans_up_temp_file_on_rename_error() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        fs::create_dir_all(store.models_dir()).unwrap();

        let model_path = store.model_path("rename-fail.gguf");
        fs::write(&model_path, b"payload").unwrap();
        let digest = sha256_file(&model_path).unwrap();

        // Placing directories at the marker paths forces fs::rename(file, dir) to fail.
        let verified_dir = verified_marker_path(&model_path);
        let source_dir = source_marker_path(&model_path);
        fs::create_dir_all(&verified_dir).unwrap();
        fs::create_dir_all(&source_dir).unwrap();

        assert!(store.write_verified_marker(&model_path, &digest).is_err());
        assert!(
            store
                .write_verified_marker_async(&model_path, &digest)
                .await
                .is_err()
        );
        assert!(write_marker_atomic(&source_dir, b"/some/source").is_err());
        assert!(
            collect_tmp_entries(&store.models_dir()).is_empty(),
            "failed marker renames must clean up sibling .tmp. files in models dir"
        );

        let rt_dir = store.runtime_root_dir().join("v0.6.0-err").join("target");
        let ready_dir = rt_dir.join(RUNTIME_READY_MARKER);
        fs::create_dir_all(&ready_dir).unwrap();
        assert!(
            write_marker_atomic_async(ready_dir, digest.into_bytes())
                .await
                .is_err()
        );
        assert!(
            collect_tmp_entries(&rt_dir).is_empty(),
            "failed runtime ready marker rename must clean up sibling .tmp. files"
        );
    }

    #[test]
    fn download_http_client_reuses_same_pooled_instance() {
        let first = download_http_client().expect("init pooled client");
        let second = download_http_client().expect("reuse pooled client");
        assert!(
            std::ptr::eq(first, second),
            "download_http_client must return the same OnceLock-pooled reqwest::Client"
        );
    }

    #[tokio::test]
    async fn stalled_chunked_download_aborts_promptly_on_cancel_and_on_idle_timeout() {
        // 1. Cancel promptly wakes a stalled stream without waiting for the full 30s idle timeout.
        let listener_cancel = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_cancel = listener_cancel.local_addr().unwrap();
        let server_cancel = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener_cancel.accept().await else {
                return;
            };
            let _req = read_http_request(&mut socket).await;
            let header =
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(b"4\r\npart\r\n").await;
            let _ = socket.flush().await;
            // Hold the TCP connection open indefinitely without sending more chunks.
            tokio::time::sleep(Duration::from_secs(60)).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        let dest_cancel = store.model_path("stalled-cancel.gguf");
        let expected_payload = vec![b'X'; 512];
        let expected_sha = sha256_bytes(&expected_payload);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_trigger = Arc::clone(&cancel);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            cancel_trigger.store(true, Ordering::Release);
        });

        let started = tokio::time::Instant::now();
        let err = store
            .download_verified_file(
                &format!("http://{addr_cancel}/model.gguf"),
                &dest_cancel,
                expected_payload.len() as u64,
                &expected_sha,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect_err("stalled stream must abort when cancelled");
        assert!(
            matches!(err, SpeechError::Cancelled),
            "expected Cancelled, got {err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cancel polling took too long: {:?}",
            started.elapsed()
        );
        server_cancel.abort();

        // 2. Without cancel, an injectable short idle timeout aborts cleanly after bounded retries.
        let listener_timeout = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_timeout = listener_timeout.local_addr().unwrap();
        let server_timeout = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener_timeout.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let req = read_http_request(&mut socket).await;
                    if req.to_ascii_lowercase().contains("range: bytes=4-") {
                        let header = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-511/512\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(header.as_bytes()).await;
                    } else {
                        let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(b"4\r\npart\r\n").await;
                    }
                    let _ = socket.flush().await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                });
            }
        });

        let dest_timeout = store.model_path("stalled-timeout.gguf");
        let never_cancel = AtomicBool::new(false);
        let started_timeout = tokio::time::Instant::now();
        let err = store
            .download_verified_file_with_idle_timeout(
                &format!("http://{addr_timeout}/model.gguf"),
                &dest_timeout,
                expected_payload.len() as u64,
                &expected_sha,
                &never_cancel,
                Duration::from_millis(120),
                &mut |_, _| {},
            )
            .await
            .expect_err("stalled stream must time out");
        match err {
            SpeechError::Download(msg) => {
                assert!(
                    msg.contains("stalled"),
                    "expected stall timeout diagnostic, got: {msg}"
                );
            }
            other => panic!("expected SpeechError::Download, got {other:?}"),
        }
        assert!(
            started_timeout.elapsed() < Duration::from_secs(6),
            "idle timeout took too long: {:?}",
            started_timeout.elapsed()
        );
        server_timeout.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn download_rejects_symlink_part_target_and_enforces_0600_permissions() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        fs::create_dir_all(store.models_dir()).unwrap();

        // 1. Pre-existing symlink at <dest>.part is rejected without touching symlink target.
        let victim = tmp.path().join("victim.txt");
        fs::write(&victim, b"do-not-clobber").unwrap();
        let dest_symlink = store.model_path("symlink-part.gguf");
        symlink(&victim, part_path(&dest_symlink)).unwrap();

        let payload = b"GGUF-downloaded-model-bytes";
        let digest = sha256_bytes(payload);
        let cancel = AtomicBool::new(false);

        let err = store
            .download_verified_file(
                "http://127.0.0.1:9/unused.gguf",
                &dest_symlink,
                payload.len() as u64,
                &digest,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect_err("symlink .part path must be rejected");
        match err {
            SpeechError::Storage(msg) => {
                assert!(
                    msg.contains("non-regular partial download path"),
                    "unexpected storage error: {msg}"
                );
            }
            other => panic!("expected SpeechError::Storage, got {other:?}"),
        }
        assert_eq!(
            fs::read(&victim).unwrap(),
            b"do-not-clobber",
            "symlink target must never be clobbered"
        );
        assert!(
            fs::symlink_metadata(part_path(&dest_symlink))
                .unwrap()
                .file_type()
                .is_symlink(),
            "rejected symlink should not be followed or clobbered"
        );

        // Dangling symlink at <dest>.part is also rejected without creating its target.
        let dangling_victim = tmp.path().join("dangling-victim.txt");
        let dest_dangling = store.model_path("dangling-part.gguf");
        symlink(&dangling_victim, part_path(&dest_dangling)).unwrap();
        let err = store
            .download_verified_file(
                "http://127.0.0.1:9/unused.gguf",
                &dest_dangling,
                payload.len() as u64,
                &digest,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect_err("dangling symlink .part path must be rejected");
        assert!(matches!(err, SpeechError::Storage(_)));
        assert!(!dangling_victim.exists());

        // 2. Normal download writes with 0600 permissions on Unix.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_payload = payload.to_vec();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _req = read_http_request(&mut socket).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                server_payload.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&server_payload).await.unwrap();
        });

        let dest_ok = store.model_path("private-perms.gguf");
        store
            .download_verified_file(
                &format!("http://{addr}/model.gguf"),
                &dest_ok,
                payload.len() as u64,
                &digest,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .unwrap();
        assert_eq!(fs::read(&dest_ok).unwrap(), payload);
        let mode = fs::metadata(&dest_ok).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "downloaded model file must have 0600 mode on Unix"
        );
        let _ = server.await;
    }

    #[test]
    fn extract_tar_gz_safely_rejects_tar_symlink_and_hardlink_entries() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Archive containing a tar symlink entry.
        let symlink_archive_path = tmp.path().join("symlink.tar.gz");
        {
            let encoder = GzEncoder::new(Vec::new(), Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_cksum();
            builder
                .append_link(&mut header, "evil-link", "/etc/passwd")
                .unwrap();
            let bytes = builder.into_inner().unwrap().finish().unwrap();
            fs::write(&symlink_archive_path, bytes).unwrap();
        }
        let dest_symlink = tmp.path().join("out-symlink");
        fs::create_dir_all(&dest_symlink).unwrap();
        let err = extract_tar_gz_safely(&symlink_archive_path, &dest_symlink)
            .expect_err("tar symlink entry must be rejected");
        assert!(
            matches!(err, SpeechError::Verification(ref msg) if msg.contains("link")),
            "expected Verification error for symlink entry, got {err:?}"
        );
        assert!(fs::symlink_metadata(dest_symlink.join("evil-link")).is_err());

        // 2. Archive containing a tar hardlink entry.
        let hardlink_archive_path = tmp.path().join("hardlink.tar.gz");
        {
            let encoder = GzEncoder::new(Vec::new(), Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut file_header = tar::Header::new_gnu();
            file_header.set_size(4);
            file_header.set_mode(0o644);
            file_header.set_cksum();
            builder
                .append_data(&mut file_header, "real.bin", &b"data"[..])
                .unwrap();
            let mut link_header = tar::Header::new_gnu();
            link_header.set_entry_type(tar::EntryType::Link);
            link_header.set_size(0);
            link_header.set_cksum();
            builder
                .append_link(&mut link_header, "hard.bin", "real.bin")
                .unwrap();
            let bytes = builder.into_inner().unwrap().finish().unwrap();
            fs::write(&hardlink_archive_path, bytes).unwrap();
        }
        let dest_hardlink = tmp.path().join("out-hardlink");
        fs::create_dir_all(&dest_hardlink).unwrap();
        let err = extract_tar_gz_safely(&hardlink_archive_path, &dest_hardlink)
            .expect_err("tar hardlink entry must be rejected");
        assert!(
            matches!(err, SpeechError::Verification(ref msg) if msg.contains("link")),
            "expected Verification error for hardlink entry, got {err:?}"
        );
        assert!(fs::symlink_metadata(dest_hardlink.join("hard.bin")).is_err());
    }

    #[test]
    fn extract_tar_gz_safely_enforces_entry_single_file_and_total_byte_budgets() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Single-file cap exceeded.
        let single_archive = tmp.path().join("single-big.tar.gz");
        fs::write(
            &single_archive,
            build_test_runtime_tar_gz("lib/big.so", &[b'X'; 65]),
        )
        .unwrap();
        let dest_single = tmp.path().join("out-single");
        let err = extract_tar_gz_safely_with_limits(&single_archive, &dest_single, 16, 64, 256)
            .expect_err("single-file cap breach must fail");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert!(!dest_single.join("lib/big.so").exists());

        // 2. Cumulative total byte cap exceeded across multiple smaller files.
        let total_archive = tmp.path().join("total-big.tar.gz");
        {
            let encoder = GzEncoder::new(Vec::new(), Compression::default());
            let mut builder = tar::Builder::new(encoder);
            for idx in 0..3 {
                let payload = vec![b'Y'; 40];
                let mut header = tar::Header::new_gnu();
                header.set_size(payload.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, format!("chunk-{idx}.bin"), payload.as_slice())
                    .unwrap();
            }
            let bytes = builder.into_inner().unwrap().finish().unwrap();
            fs::write(&total_archive, bytes).unwrap();
        }
        let dest_total = tmp.path().join("out-total");
        let err = extract_tar_gz_safely_with_limits(&total_archive, &dest_total, 16, 64, 100)
            .expect_err("total byte cap breach must fail");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert!(!dest_total.join("chunk-2.bin").exists());

        // 3. Entry-count cap exceeded.
        let entries_archive = tmp.path().join("many-entries.tar.gz");
        {
            let encoder = GzEncoder::new(Vec::new(), Compression::default());
            let mut builder = tar::Builder::new(encoder);
            for idx in 0..5 {
                let mut header = tar::Header::new_gnu();
                header.set_size(1);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, format!("f-{idx}.txt"), &b"a"[..])
                    .unwrap();
            }
            let bytes = builder.into_inner().unwrap().finish().unwrap();
            fs::write(&entries_archive, bytes).unwrap();
        }
        let dest_entries = tmp.path().join("out-entries");
        let err = extract_tar_gz_safely_with_limits(&entries_archive, &dest_entries, 4, 64, 256)
            .expect_err("entry count cap breach must fail");
        assert!(matches!(err, SpeechError::Verification(_)));

        // 4. Streaming copy removes partial output file when stream exceeds byte limit.
        let partial_target = tmp.path().join("partial.bin");
        let oversized_stream = vec![b'Z'; 65];
        let mut cursor = io::Cursor::new(oversized_stream);
        let err = copy_bounded_to_file(&mut cursor, &partial_target, Path::new("partial.bin"), 64)
            .expect_err("streaming copy exceeding limit must fail");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert!(
            !partial_target.exists(),
            "partial output file must be removed on size-cap error"
        );

        // 5. Production extract_tar_gz_safely rejects header exceeding 256 MiB single-file budget.
        let prod_oversized = tmp.path().join("prod-oversized.tar.gz");
        {
            let mut header = tar::Header::new_gnu();
            header.set_path("huge.bin").unwrap();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_size(MAX_RUNTIME_ARCHIVE_SINGLE_FILE_BYTES + 1);
            header.set_cksum();
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(header.as_bytes()).unwrap();
            encoder.write_all(&[0u8; 1024]).unwrap();
            let bytes = encoder.finish().unwrap();
            fs::write(&prod_oversized, bytes).unwrap();
        }
        let dest_prod = tmp.path().join("out-prod");
        let err = extract_tar_gz_safely(&prod_oversized, &dest_prod)
            .expect_err("archive exceeding 256 MiB single-file limit must fail");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert!(!dest_prod.join("huge.bin").exists());
    }

    #[cfg(unix)]
    #[test]
    fn extract_tar_gz_safely_rejects_symlink_dest_ancestor_and_target() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("runtime.tar.gz");
        fs::write(
            &archive,
            build_test_runtime_tar_gz("nested/libtranscribe.so", b"safe-payload"),
        )
        .unwrap();

        // 1. Symlinked dest_dir is rejected.
        let real_outside = tmp.path().join("real-outside");
        fs::create_dir_all(&real_outside).unwrap();
        let symlink_dest = tmp.path().join("symlink-dest");
        symlink(&real_outside, &symlink_dest).unwrap();
        let err = extract_tar_gz_safely(&archive, &symlink_dest)
            .expect_err("symlinked dest_dir must be rejected");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert!(!real_outside.join("nested/libtranscribe.so").exists());

        // 2. Symlinked ancestor directory inside dest_dir is rejected.
        let dest_ancestor = tmp.path().join("dest-ancestor");
        fs::create_dir_all(&dest_ancestor).unwrap();
        let escaped_dir = tmp.path().join("escaped-dir");
        fs::create_dir_all(&escaped_dir).unwrap();
        symlink(&escaped_dir, dest_ancestor.join("nested")).unwrap();
        let err = extract_tar_gz_safely(&archive, &dest_ancestor)
            .expect_err("symlinked ancestor dir under dest_dir must be rejected");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert!(!escaped_dir.join("libtranscribe.so").exists());

        // 3. Symlinked target file inside dest_dir is rejected without clobbering target.
        let dest_target = tmp.path().join("dest-target");
        fs::create_dir_all(dest_target.join("nested")).unwrap();
        let victim = tmp.path().join("victim.so");
        fs::write(&victim, b"original-victim").unwrap();
        symlink(&victim, dest_target.join("nested/libtranscribe.so")).unwrap();
        let err = extract_tar_gz_safely(&archive, &dest_target)
            .expect_err("symlinked target file under dest_dir must be rejected");
        assert!(matches!(err, SpeechError::Verification(_)));
        assert_eq!(fs::read(&victim).unwrap(), b"original-victim");
    }

    #[cfg(unix)]
    #[test]
    fn find_named_file_in_dir_survives_symlink_cycles_and_enforces_entry_budget() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("scan-root");
        fs::create_dir_all(root.join("sub")).unwrap();

        // Create self-referential symlink cycle (`ln -s . loop`) and a sibling target file.
        symlink(".", root.join("loop")).unwrap();
        symlink(&root, root.join("sub/back-to-root")).unwrap();
        let target_file = root.join("sub/libtranscribe.so");
        fs::write(&target_file, b"binary").unwrap();

        // Must terminate cleanly without looping and find the real sibling file.
        let found = find_named_file_in_dir(&root, "libtranscribe.so");
        assert_eq!(found, Some(target_file.clone()));

        // Symlinked root dir itself is refused.
        let symlink_root = tmp.path().join("symlink-root");
        symlink(&root, &symlink_root).unwrap();
        assert_eq!(
            find_named_file_in_dir(&symlink_root, "libtranscribe.so"),
            None
        );

        // Symlinked file matching the expected name is ignored.
        let symlink_file_dir = tmp.path().join("symlink-file-only");
        fs::create_dir_all(&symlink_file_dir).unwrap();
        symlink(&target_file, symlink_file_dir.join("libtranscribe.so")).unwrap();
        assert_eq!(
            find_named_file_in_dir(&symlink_file_dir, "libtranscribe.so"),
            None
        );

        // Visited-entry budget caps scanning cleanly on large trees.
        let crowded = tmp.path().join("crowded");
        fs::create_dir_all(&crowded).unwrap();
        for idx in 0..20 {
            fs::write(crowded.join(format!("decoy-{idx}.txt")), b"x").unwrap();
        }
        assert_eq!(
            find_named_file_in_dir_with_limit(&crowded, "missing.so", 5),
            None
        );
    }

    #[test]
    fn cleanup_stale_staging_skips_symlinks_files_and_enforces_entry_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path());
        let rt_root = store.runtime_root_dir();
        fs::create_dir_all(rt_root.join("v1/target.staging-nested")).unwrap();
        fs::create_dir_all(rt_root.join("top.staging-orphan")).unwrap();
        let regular_staging_file = rt_root.join("keep.staging-file");
        fs::write(&regular_staging_file, b"not-a-dir").unwrap();

        #[cfg(unix)]
        let (outside_direct, outside_version) = {
            use std::os::unix::fs::symlink;

            let outside_direct = tmp.path().join("outside-direct");
            fs::create_dir_all(&outside_direct).unwrap();
            fs::write(outside_direct.join("sentinel.txt"), b"keep").unwrap();
            symlink(&outside_direct, rt_root.join("link.staging-direct")).unwrap();

            let outside_version = tmp.path().join("outside-version");
            fs::create_dir_all(outside_version.join("child.staging-victim")).unwrap();
            symlink(&outside_version, rt_root.join("v-link")).unwrap();

            (outside_direct, outside_version)
        };

        store.cleanup_stale_staging();

        // Real staging directories are removed.
        assert!(!rt_root.join("top.staging-orphan").exists());
        assert!(!rt_root.join("v1/target.staging-nested").exists());
        // Regular file matching `.staging-` is not removed.
        assert!(regular_staging_file.is_file());

        #[cfg(unix)]
        {
            assert!(
                outside_direct.join("sentinel.txt").is_file(),
                "symlinked .staging- entry must not delete target"
            );
            assert!(
                fs::symlink_metadata(rt_root.join("link.staging-direct"))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert!(
                outside_version.join("child.staging-victim").is_dir(),
                "symlinked version dir must not be traversed for .staging- cleanup"
            );

            // Symlinked runtime root itself is never traversed.
            let linked_home = tmp.path().join("linked-home");
            fs::create_dir_all(linked_home.join("speech")).unwrap();
            let outside_rt = tmp.path().join("outside-runtime");
            fs::create_dir_all(outside_rt.join("real.staging-outside")).unwrap();
            std::os::unix::fs::symlink(&outside_rt, linked_home.join("speech/runtime")).unwrap();
            SpeechModelStore::new(&linked_home).cleanup_stale_staging();
            assert!(
                outside_rt.join("real.staging-outside").is_dir(),
                "symlinked runtime root must not be traversed"
            );
        }

        // Entry scan cap limits how many directories cleanup visits in one pass.
        let capped_home = tmp.path().join("capped-home");
        let capped_store = SpeechModelStore::new(&capped_home);
        let capped_rt = capped_store.runtime_root_dir();
        for idx in 0..12 {
            fs::create_dir_all(capped_rt.join(format!("item-{idx:02}.staging-cap"))).unwrap();
        }
        capped_store.cleanup_stale_staging_with_limit(4);
        let remaining = fs::read_dir(&capped_rt).unwrap().count();
        assert_eq!(
            remaining, 8,
            "cleanup_stale_staging must stop after max_entries (4 of 12 removed)"
        );
    }

    #[tokio::test]
    async fn speech_markers_reject_symlinks_dirs_and_oversized_files() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path());

        // 1. `.ready` marker in resolve_installed_runtime_for.
        let rt_dir = store.runtime_root_dir().join("v1.0.0").join("linux-x86_64");
        fs::create_dir_all(&rt_dir).unwrap();
        fs::write(rt_dir.join("libtranscribe.so"), b"elf").unwrap();
        let ready_path = rt_dir.join(RUNTIME_READY_MARKER);
        let digest = "deadbeef";

        fs::write(&ready_path, digest).unwrap();
        assert!(
            store
                .resolve_installed_runtime_for("1.0.0", "linux-x86_64", digest, "libtranscribe.so")
                .is_some()
        );

        // Oversized `.ready` (> 64 KiB) is rejected.
        let mut oversized_ready = format!("{digest}\n").into_bytes();
        oversized_ready.resize(MAX_SPEECH_MARKER_BYTES + 1, b' ');
        fs::write(&ready_path, &oversized_ready).unwrap();
        assert!(
            store
                .resolve_installed_runtime_for("1.0.0", "linux-x86_64", digest, "libtranscribe.so")
                .is_none()
        );
        fs::remove_file(&ready_path).unwrap();

        #[cfg(unix)]
        {
            let outside_ready = tmp.path().join("outside-ready");
            fs::write(&outside_ready, digest).unwrap();
            std::os::unix::fs::symlink(&outside_ready, &ready_path).unwrap();
            assert!(
                store
                    .resolve_installed_runtime_for(
                        "1.0.0",
                        "linux-x86_64",
                        digest,
                        "libtranscribe.so"
                    )
                    .is_none(),
                "symlinked .ready marker must be rejected"
            );
        }

        // 2. `.source` marker in read_linked_source.
        let model_path = store.model_path("demo.gguf");
        fs::create_dir_all(model_path.parent().unwrap()).unwrap();
        fs::write(&model_path, b"gguf-bytes").unwrap();
        let src_marker = source_marker_path(&model_path);

        fs::write(&src_marker, "/opt/models/demo.gguf").unwrap();
        assert_eq!(
            store.read_linked_source(&model_path),
            Some(PathBuf::from("/opt/models/demo.gguf"))
        );

        let mut oversized_src = b"/opt/models/demo.gguf".to_vec();
        oversized_src.resize(MAX_SPEECH_MARKER_BYTES + 1, b' ');
        fs::write(&src_marker, &oversized_src).unwrap();
        assert_eq!(store.read_linked_source(&model_path), None);
        fs::remove_file(&src_marker).unwrap();

        #[cfg(unix)]
        {
            let outside_src = tmp.path().join("outside-src");
            fs::write(&outside_src, "/opt/models/demo.gguf").unwrap();
            std::os::unix::fs::symlink(&outside_src, &src_marker).unwrap();
            assert_eq!(
                store.read_linked_source(&model_path),
                None,
                "symlinked .source marker must be rejected"
            );
        }

        // 3. `.verified` marker in both sync and async is_file_verified.
        // Use a non-matching expected_sha256 so returning `true` is ONLY possible
        // if the `.verified` marker was trusted.
        let model_meta = fs::metadata(&model_path).unwrap();
        let fake_sha = "0".repeat(64);
        let forged_fp = format_stat_fingerprint(&model_meta, &fake_sha);
        let verified_path = verified_marker_path(&model_path);

        // Baseline: valid small regular `.verified` marker matches fingerprint.
        fs::write(&verified_path, &forged_fp).unwrap();
        assert!(store.is_file_verified(&model_path, model_meta.len(), &fake_sha));
        assert!(
            store
                .is_file_verified_async(&model_path, model_meta.len(), &fake_sha)
                .await
        );

        // Oversized `.verified` (> 64 KiB) must be rejected by both sync and async readers.
        let mut oversized_verified = forged_fp.as_bytes().to_vec();
        oversized_verified.resize(MAX_SPEECH_MARKER_BYTES + 1, b' ');
        fs::write(&verified_path, &oversized_verified).unwrap();
        assert!(!store.is_file_verified(&model_path, model_meta.len(), &fake_sha));
        assert!(
            !store
                .is_file_verified_async(&model_path, model_meta.len(), &fake_sha)
                .await
        );
        fs::remove_file(&verified_path).unwrap();

        #[cfg(unix)]
        {
            let outside_verified = tmp.path().join("outside-verified");
            fs::write(&outside_verified, &forged_fp).unwrap();
            std::os::unix::fs::symlink(&outside_verified, &verified_path).unwrap();
            assert!(
                !store.is_file_verified(&model_path, model_meta.len(), &fake_sha),
                "symlinked .verified marker must be rejected by sync reader"
            );
            assert!(
                !store
                    .is_file_verified_async(&model_path, model_meta.len(), &fake_sha)
                    .await,
                "symlinked .verified marker must be rejected by async reader"
            );
        }
    }

    #[test]
    fn speech_download_redirect_policy_blocks_downgrades_ssrf_and_excess_hops() {
        let public_https =
            url::Url::parse("https://huggingface.co/owner/repo/resolve/main/model.gguf").unwrap();
        let public_cdn = url::Url::parse("https://cdn-lfs-us-1.hf.co/objects/model.gguf").unwrap();
        let public_http = url::Url::parse("http://public.example/model.gguf").unwrap();
        let public_https_other = url::Url::parse("https://public.example/model.gguf").unwrap();
        let local_a = url::Url::parse("http://127.0.0.1:18080/a.gguf").unwrap();
        let local_b = url::Url::parse("http://127.0.0.1:18080/b.gguf").unwrap();

        // Allowed: public HTTPS -> public HTTPS CDN and local -> local.
        assert!(
            speech_download_redirect_allowed(std::slice::from_ref(&public_https), &public_cdn)
                .is_ok()
        );
        assert!(speech_download_redirect_allowed(std::slice::from_ref(&local_a), &local_b).is_ok());

        // Allowed: up to 5 hops (`previous.len() == 5`).
        let five_hops = vec![
            public_https.clone(),
            public_cdn.clone(),
            public_https.clone(),
            public_cdn.clone(),
            public_https.clone(),
        ];
        assert!(speech_download_redirect_allowed(&five_hops, &public_cdn).is_ok());

        // Blocked: >5 hops (`previous.len() == 6`).
        let mut six_hops = five_hops.clone();
        six_hops.push(public_cdn.clone());
        assert!(speech_download_redirect_allowed(&six_hops, &public_https).is_err());

        // Blocked: HTTPS -> HTTP protocol downgrade.
        assert!(
            speech_download_redirect_allowed(
                std::slice::from_ref(&public_https_other),
                &public_http,
            )
            .is_err()
        );

        // Blocked: non-HTTP(S) schemes.
        let file_url = url::Url::parse("file:///etc/passwd").unwrap();
        let ftp_url = url::Url::parse("ftp://public.example/model.gguf").unwrap();
        assert!(
            speech_download_redirect_allowed(std::slice::from_ref(&public_https), &file_url)
                .is_err()
        );
        assert!(
            speech_download_redirect_allowed(std::slice::from_ref(&public_https), &ftp_url)
                .is_err()
        );

        // Blocked: public -> local/private/link-local/CGNAT/unspecified/broadcast/multicast/metadata.
        let prohibited_targets = [
            "http://127.0.0.1:8080/secret",
            "https://127.0.0.1:8443/secret",
            "http://169.254.169.254/latest/meta-data/",
            "https://169.254.169.254/latest/meta-data/",
            "http://[::ffff:127.0.0.1]/secret",
            "https://[::ffff:127.0.0.1]/secret",
            "https://[::ffff:169.254.169.254]/latest/meta-data/",
            "https://10.0.0.1/internal",
            "https://172.16.0.1/internal",
            "https://192.168.1.1/internal",
            "https://100.64.0.1/cgnat",
            "https://0.0.0.0/unspecified",
            "https://0.1.2.3/unspecified",
            "https://255.255.255.255/broadcast",
            "https://224.0.0.1/multicast",
            "https://[::1]/loopback",
            "https://[::]/unspecified",
            "https://[fc00::1]/ula",
            "https://[fe80::1]/link-local",
            "https://[ff02::1]/multicast",
            "https://localhost/secret",
            "https://api.localhost/secret",
            "https://printer.local/secret",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://metadata.goog/computeMetadata/v1/",
            "https://instance-data/latest/meta-data/",
        ];
        for raw in prohibited_targets {
            let target = url::Url::parse(raw).unwrap_or_else(|e| panic!("valid URL {raw}: {e}"));
            assert!(
                speech_download_redirect_allowed(std::slice::from_ref(&public_https), &target)
                    .is_err(),
                "public HTTPS -> {raw} must be blocked"
            );
            assert!(
                speech_download_redirect_allowed(std::slice::from_ref(&public_http), &target)
                    .is_err(),
                "public HTTP -> {raw} must be blocked"
            );
        }

        // Blocked: local -> public -> local bounce.
        assert!(
            speech_download_redirect_allowed(&[local_a.clone(), public_https.clone()], &local_b)
                .is_err()
        );
    }

    #[tokio::test]
    async fn download_http_client_follows_bounded_local_redirects_and_blocks_ssrf_and_excess_hops()
    {
        use std::sync::atomic::AtomicUsize;

        // 1. Local -> local 5-hop redirect chain succeeds via `download_verified_file`.
        let payload = b"redirected-speech-model-payload";
        let digest = sha256_bytes(payload);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_payload = payload.to_vec();
        let server = tokio::spawn(async move {
            for _ in 0..16 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let req = read_http_request(&mut socket).await;
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let resp = if let Some(step) = path
                    .strip_prefix("/hop/")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    if step < 5 {
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://{addr}/hop/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            step + 1
                        )
                    } else {
                        let mut full = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            server_payload.len()
                        )
                        .into_bytes();
                        full.extend_from_slice(&server_payload);
                        let _ = socket.write_all(&full).await;
                        let _ = socket.shutdown().await;
                        continue;
                    }
                } else if let Some(step) = path
                    .strip_prefix("/too-many/")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{addr}/too-many/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        step + 1
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let store = SpeechModelStore::new(tmp.path().join("home"));
        let dest = store.model_path("redirected.gguf");
        let cancel = AtomicBool::new(false);
        store
            .download_verified_file(
                &format!("http://{addr}/hop/0"),
                &dest,
                payload.len() as u64,
                &digest,
                &cancel,
                &mut |_, _| {},
            )
            .await
            .expect("5-hop local redirect must succeed");
        assert_eq!(fs::read(&dest).unwrap(), payload);

        // 2. >5 hops is rejected by the pooled download client.
        let err = download_http_client()
            .unwrap()
            .get(format!("http://{addr}/too-many/0"))
            .send()
            .await
            .expect_err(">5 redirect hops must be rejected");
        assert!(err.is_redirect(), "expected redirect error, got {err}");
        server.abort();

        // 3. End-to-end public host redirecting -> loopback IP is blocked before connecting.
        let victim_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let victim_addr = victim_listener.local_addr().unwrap();
        let victim_hits = Arc::new(AtomicUsize::new(0));
        let victim_hits_task = Arc::clone(&victim_hits);
        let victim_server = tokio::spawn(async move {
            while victim_listener.accept().await.is_ok() {
                victim_hits_task.fetch_add(1, Ordering::SeqCst);
            }
        });

        let attacker_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let attacker_addr = attacker_listener.local_addr().unwrap();
        let attacker_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = attacker_listener.accept().await {
                let _req = read_http_request(&mut socket).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{victim_addr}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let public_client = reqwest::Client::builder()
            .no_proxy()
            .resolve("public.example", attacker_addr)
            .redirect(speech_download_redirect_policy())
            .build()
            .unwrap();
        let err = public_client
            .get(format!(
                "http://public.example:{}/model.gguf",
                attacker_addr.port()
            ))
            .send()
            .await
            .expect_err("public -> loopback redirect must be blocked");
        assert!(err.is_redirect(), "expected redirect error, got {err}");
        assert_eq!(
            victim_hits.load(Ordering::SeqCst),
            0,
            "blocked SSRF redirect must never connect to loopback target"
        );

        attacker_server.abort();
        victim_server.abort();
    }
}
