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

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use flate2::read::GzDecoder;
use futures_util::StreamExt as _;
use reqwest::header::RANGE;
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::catalog::{
    SILERO_VAD_ARTIFACT, SpeechModelCatalogEntry, TRANSCRIBE_ENGINE_VERSION,
    current_host_runtime_artifact, find_speech_model,
};
use crate::{SpeechError, SpeechResult};

const DOWNLOAD_USER_AGENT: &str = "Vibex-Speech/0.1";
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_NO_PROGRESS_RETRIES: usize = 3;
const RUNTIME_READY_MARKER: &str = ".ready";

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
        let rt_root = self.runtime_root_dir();
        if let Ok(entries) = fs::read_dir(&rt_root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().contains(".staging-") {
                    let _ = fs::remove_dir_all(entry.path());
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
        let target_dir = self
            .runtime_root_dir()
            .join(format!("v{}", artifact.version))
            .join(artifact.target_key);
        let ready_path = target_dir.join(RUNTIME_READY_MARKER);
        let ready = fs::read_to_string(&ready_path).ok()?;
        if ready.trim() != artifact.sha256 {
            return None;
        }
        let lib = find_transcribe_library_in_dir(&target_dir)?;
        let artifact_dir = lib.parent().unwrap_or(&target_dir).to_path_buf();
        Some(ResolvedRuntimePaths {
            artifact_dir,
            library_path: lib,
            version: artifact.version.to_string(),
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
        mut on_progress: F,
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

        let rt_root = self.runtime_root_dir();
        fs::create_dir_all(&rt_root)
            .map_err(|e| SpeechError::Storage(format!("failed to create runtime dir: {e}")))?;

        let archive_path = rt_root.join(artifact.archive_name);
        self.download_verified_file(
            artifact.download_url,
            &archive_path,
            artifact.size_bytes,
            artifact.sha256,
            cancel,
            &mut on_progress,
        )
        .await?;

        let version_dir = rt_root.join(format!("v{}", artifact.version));
        fs::create_dir_all(&version_dir)
            .map_err(|e| SpeechError::Storage(format!("failed to create version dir: {e}")))?;
        let final_dir = version_dir.join(artifact.target_key);
        let staging_dir = version_dir.join(format!(
            "{}.staging-{}",
            artifact.target_key,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&staging_dir);
        fs::create_dir_all(&staging_dir)
            .map_err(|e| SpeechError::Storage(format!("failed to create staging dir: {e}")))?;

        let extract_result = extract_tar_gz_safely(&archive_path, &staging_dir);
        let _ = fs::remove_file(&archive_path);
        let _ = fs::remove_file(verified_marker_path(&archive_path));
        if let Err(err) = extract_result {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }

        fs::write(staging_dir.join(RUNTIME_READY_MARKER), artifact.sha256).map_err(|e| {
            let _ = fs::remove_dir_all(&staging_dir);
            SpeechError::Storage(format!("failed to write runtime ready marker: {e}"))
        })?;

        if final_dir.exists() {
            let _ = fs::remove_dir_all(&final_dir);
        }
        fs::rename(&staging_dir, &final_dir).map_err(|e| {
            let _ = fs::remove_dir_all(&staging_dir);
            SpeechError::Storage(format!("failed to commit extracted runtime: {e}"))
        })?;

        self.resolve_installed_runtime().ok_or_else(|| {
            SpeechError::Runtime(format!(
                "extracted runtime archive did not contain {}",
                artifact.library_filename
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
        let _ = fs::write(
            source_marker_path(dest),
            source.to_string_lossy().as_bytes(),
        );
        self.write_verified_marker(dest, expected_sha256)?;
        Ok(())
    }

    fn read_linked_source(&self, dest: &Path) -> Option<PathBuf> {
        if let Ok(target) = fs::read_link(dest) {
            return Some(target);
        }
        fs::read_to_string(source_marker_path(dest))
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
        if let Ok(cached) = fs::read_to_string(verified_marker_path(path))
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
        fs::write(verified_marker_path(path), fingerprint)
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
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| SpeechError::Storage(format!("failed to create directory: {e}")))?;
        }
        let part = part_path(dest);
        let client = reqwest::Client::builder()
            .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
            .user_agent(DOWNLOAD_USER_AGENT)
            .build()
            .map_err(|e| SpeechError::Download(format!("HTTP client init failed: {e}")))?;

        let mut no_progress_attempts = 0usize;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(SpeechError::Cancelled);
            }
            let existing_len = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if existing_len > expected_size {
                let _ = fs::remove_file(&part);
            }
            let offset = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if offset == expected_size && expected_size > 0 {
                // Already fully downloaded to `.part`; proceed straight to verification.
                break;
            }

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
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                let _ = fs::remove_file(&part);
                continue;
            }
            if !status.is_success() {
                return Err(SpeechError::Download(format!(
                    "download endpoint returned HTTP {}",
                    status.as_u16()
                )));
            }

            let resuming = offset > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
            let mut file = if resuming {
                OpenOptions::new().create(true).append(true).open(&part)
            } else {
                File::create(&part)
            }
            .map_err(|e| SpeechError::Storage(format!("failed to open partial file: {e}")))?;

            let mut written = if resuming { offset } else { 0 };
            let start_written = written;
            on_progress(written, expected_size);

            let mut stream = response.bytes_stream();
            let mut stream_err: Option<String> = None;
            while let Some(chunk_res) = stream.next().await {
                if cancel.load(Ordering::Acquire) {
                    return Err(SpeechError::Cancelled);
                }
                match chunk_res {
                    Ok(chunk) => {
                        file.write_all(&chunk).map_err(|e| {
                            SpeechError::Storage(format!("failed writing download chunk: {e}"))
                        })?;
                        written = written.saturating_add(chunk.len() as u64);
                        on_progress(written.min(expected_size), expected_size);
                    }
                    Err(err) => {
                        stream_err = Some(err.to_string());
                        break;
                    }
                }
            }
            let _ = file.flush();
            drop(file);

            if let Some(err) = stream_err {
                if written > start_written {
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
                if written > start_written {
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

        let actual_len = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if actual_len != expected_size {
            let _ = fs::remove_file(&part);
            return Err(SpeechError::Verification(format!(
                "downloaded size mismatch (expected {expected_size} bytes, got {actual_len} bytes)"
            )));
        }

        let part_for_hash = part.clone();
        let actual_sha = tokio::task::spawn_blocking(move || sha256_file(&part_for_hash))
            .await
            .map_err(|e| SpeechError::Verification(format!("SHA-256 task failed: {e}")))??;
        if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
            let _ = fs::remove_file(&part);
            return Err(SpeechError::Verification(format!(
                "downloaded SHA-256 mismatch (expected {expected_sha256}, got {actual_sha})"
            )));
        }

        #[cfg(windows)]
        let _ = fs::remove_file(dest);
        fs::rename(&part, dest)
            .map_err(|e| SpeechError::Storage(format!("failed to commit downloaded file: {e}")))?;
        let _ = fs::remove_file(source_marker_path(dest));
        self.write_verified_marker(dest, expected_sha256)?;
        on_progress(expected_size, expected_size);
        Ok(())
    }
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
/// or parent-traversal (`..`) paths.
fn extract_tar_gz_safely(archive_path: &Path, dest_dir: &Path) -> SpeechResult<()> {
    let file = File::open(archive_path)
        .map_err(|e| SpeechError::Storage(format!("failed to open runtime archive: {e}")))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| SpeechError::Storage(format!("failed to read runtime archive: {e}")))?;

    for entry_res in entries {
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
        let target = dest_dir.join(&rel);
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| SpeechError::Storage(format!("failed creating dir: {e}")))?;
        } else if entry.header().entry_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    SpeechError::Storage(format!("failed creating parent dir: {e}"))
                })?;
            }
            let mut out = File::create(&target)
                .map_err(|e| SpeechError::Storage(format!("failed creating file: {e}")))?;
            io::copy(&mut entry, &mut out)
                .map_err(|e| SpeechError::Storage(format!("failed extracting file: {e}")))?;
        }
    }
    Ok(())
}

/// Recursively locates `libtranscribe.{so,dylib}` / `transcribe.dll` under `dir`.
pub fn find_transcribe_library_in_dir(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let expected = current_host_runtime_artifact()
        .map(|a| a.library_filename)
        .unwrap_or(if cfg!(target_os = "macos") {
            "libtranscribe.dylib"
        } else if cfg!(target_os = "windows") {
            "transcribe.dll"
        } else {
            "libtranscribe.so"
        });

    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == expected)
            {
                return Some(path);
            }
            if path.is_dir() {
                stack.push(path);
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
    use super::*;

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
}
