use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256, Sha512};
use tokio::sync::{Notify, watch};

use crate::manifest::hex_lower;
use crate::{
    AppUpdateError, AppUpdateResult, GitHubReleaseSource, InstallMode, Installation,
    UpdateArtifact, UpdateChannel, UpdateSource, verify_manifest,
};

const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(30);
const STABLE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const PRERELEASE_CHECK_INTERVAL: Duration = Duration::from_secs(2 * 60 * 60);
/// Notes are decoration; a slow notes request must not stall a check.
const RELEASE_NOTES_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(60 * 60),
];

#[derive(Debug, Clone)]
pub struct AppUpdateConfig {
    pub current_version: Version,
    pub channel: UpdateChannel,
    pub os: String,
    pub arch: String,
    pub installation: Installation,
    pub updates_dir: PathBuf,
    pub public_key_base64: Option<String>,
    pub automatic_checks: bool,
}

impl AppUpdateConfig {
    pub fn for_current_build(
        current_version: &str,
        channel: UpdateChannel,
        runtime_home: impl AsRef<Path>,
    ) -> AppUpdateResult<Self> {
        let current_version = Version::parse(current_version).map_err(|_| {
            AppUpdateError::new(
                "app_update_current_version_invalid",
                "the installed Vibex version is invalid",
            )
        })?;
        Ok(Self {
            current_version,
            channel,
            os: std::env::consts::OS.to_string(),
            arch: normalized_arch(effective_host_arch()).to_string(),
            installation: Installation::detect(),
            updates_dir: runtime_home.as_ref().join("updates"),
            public_key_base64: option_env!("VIBEX_UPDATE_PUBLIC_KEY").map(str::to_string),
            automatic_checks: true,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckReason {
    Automatic,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateFailure {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl From<&AppUpdateError> for UpdateFailure {
    fn from(error: &AppUpdateError) -> Self {
        Self {
            code: error.code.to_string(),
            message: error.message.clone(),
            retryable: error.retryable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRelease {
    pub version: Version,
    pub tag: String,
    pub published_at: String,
    pub notes_url: url::Url,
    pub artifact: Option<UpdateArtifact>,
    /// Raw Markdown notes published with the release, when it ships any.
    ///
    /// Informational only: the document is not covered by the manifest
    /// signature and never influences update decisions.
    pub notes: Option<String>,
}

impl UpdateRelease {
    /// The URL a user-facing "download" action opens.
    ///
    /// The signed artifact is the package itself; a release with no artifact
    /// for this device still has its page, where the user can read the notes
    /// and pick a package.
    pub fn download_url(&self) -> &str {
        self.artifact
            .as_ref()
            .map(|artifact| artifact.url.as_str())
            .unwrap_or_else(|| self.notes_url.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    Available {
        release: UpdateRelease,
    },
    Downloading {
        release: UpdateRelease,
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Verifying {
        release: UpdateRelease,
    },
    Staged {
        release: UpdateRelease,
        path: PathBuf,
    },
    Installing {
        release: UpdateRelease,
    },
    RestartRequired {
        release: UpdateRelease,
    },
    Unsupported {
        release: UpdateRelease,
        reason: String,
    },
    Error {
        failure: UpdateFailure,
        release: Option<UpdateRelease>,
    },
}

impl UpdateState {
    pub fn release(&self) -> Option<&UpdateRelease> {
        match self {
            Self::Available { release }
            | Self::Downloading { release, .. }
            | Self::Verifying { release }
            | Self::Staged { release, .. }
            | Self::Installing { release }
            | Self::RestartRequired { release }
            | Self::Unsupported { release, .. } => Some(release),
            Self::Error { release, .. } => release.as_ref(),
            Self::Idle | Self::Checking => None,
        }
    }

    pub fn should_show_update_entry(&self) -> bool {
        self.release().is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSnapshot {
    pub seq: u64,
    pub state: UpdateState,
    pub last_successful_check_ms: Option<i64>,
    pub last_automatic_failure: Option<UpdateFailure>,
    /// Notes published for the installed version, when its release ships any.
    ///
    /// Informational only, exactly like [`UpdateRelease::notes`]: the document
    /// is not covered by the manifest signature. A check that finds no newer
    /// release refreshes it; one that finds an update clears it, because the
    /// release carries its own notes.
    pub current_notes: Option<String>,
}

impl Default for UpdateSnapshot {
    fn default() -> Self {
        Self {
            seq: 0,
            state: UpdateState::Idle,
            last_successful_check_ms: None,
            last_automatic_failure: None,
            current_notes: None,
        }
    }
}

/// One manifest check: the state to publish plus the notes that belong to the
/// installed version when no newer release exists.
struct CheckOutcome {
    state: UpdateState,
    current_notes: Option<String>,
}

impl CheckOutcome {
    const fn new(state: UpdateState) -> Self {
        Self {
            state,
            current_notes: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    Check,
    Download,
    Install,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

struct ServiceInner {
    config: AppUpdateConfig,
    channel: std::sync::RwLock<UpdateChannel>,
    source: Arc<dyn UpdateSource>,
    initial_target_identity: Option<FileIdentity>,
    snapshot: Mutex<UpdateSnapshot>,
    snapshot_tx: watch::Sender<UpdateSnapshot>,
    operation: tokio::sync::Mutex<Option<Operation>>,
    operation_notify: Notify,
}

#[derive(Clone)]
pub struct AppUpdateService {
    inner: Arc<ServiceInner>,
}

impl AppUpdateService {
    pub fn new(config: AppUpdateConfig) -> AppUpdateResult<Self> {
        let source = Arc::new(GitHubReleaseSource::official()?);
        Self::with_source(config, source)
    }

    pub fn with_source(
        config: AppUpdateConfig,
        source: Arc<dyn UpdateSource>,
    ) -> AppUpdateResult<Self> {
        fs::create_dir_all(&config.updates_dir).map_err(|_| {
            AppUpdateError::new(
                "app_update_directory_create_failed",
                "the update directory could not be created",
            )
        })?;
        if let Err(error) = config
            .installation
            .confirm_current_version(&config.current_version.to_string(), &config.updates_dir)
        {
            tracing_warning(&error);
        }
        prune_installed_update_downloads(&config.updates_dir, &config.current_version);
        let initial_target_identity = config
            .installation
            .target_path
            .as_deref()
            .and_then(file_identity);
        let channel = config.channel;
        let snapshot = UpdateSnapshot::default();
        let (snapshot_tx, _) = watch::channel(snapshot.clone());
        Ok(Self {
            inner: Arc::new(ServiceInner {
                config,
                channel: std::sync::RwLock::new(channel),
                source,
                initial_target_identity,
                snapshot: Mutex::new(snapshot),
                snapshot_tx,
                operation: tokio::sync::Mutex::new(None),
                operation_notify: Notify::new(),
            }),
        })
    }

    pub fn unavailable(mut config: AppUpdateConfig, error: AppUpdateError) -> Self {
        config.automatic_checks = false;
        let initial_target_identity = config
            .installation
            .target_path
            .as_deref()
            .and_then(file_identity);
        let channel = config.channel;
        let snapshot = UpdateSnapshot {
            seq: 1,
            state: UpdateState::Error {
                failure: UpdateFailure::from(&error),
                release: None,
            },
            last_successful_check_ms: None,
            last_automatic_failure: None,
            current_notes: None,
        };
        let (snapshot_tx, _) = watch::channel(snapshot.clone());
        Self {
            inner: Arc::new(ServiceInner {
                config,
                channel: std::sync::RwLock::new(channel),
                source: Arc::new(UnavailableSource { error }),
                initial_target_identity,
                snapshot: Mutex::new(snapshot),
                snapshot_tx,
                operation: tokio::sync::Mutex::new(None),
                operation_notify: Notify::new(),
            }),
        }
    }

    pub fn channel(&self) -> UpdateChannel {
        *self
            .inner
            .channel
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Switches the active update channel at runtime.
    ///
    /// Returns `true` when the channel actually changed. Any idle/available/staged/error
    /// state belonging to the previous channel is cleared back to `Idle` so a pending
    /// download from the old channel cannot be installed after switching.
    pub fn set_channel(&self, next_channel: UpdateChannel) -> bool {
        {
            let mut guard = self
                .inner
                .channel
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *guard == next_channel {
                return false;
            }
            *guard = next_channel;
        }
        let should_reset = !matches!(
            self.snapshot().state,
            UpdateState::Downloading { .. }
                | UpdateState::Verifying { .. }
                | UpdateState::Installing { .. }
                | UpdateState::RestartRequired { .. }
        );
        if should_reset {
            self.publish_state(UpdateState::Idle);
        }
        true
    }

    pub fn installation(&self) -> &Installation {
        &self.inner.config.installation
    }

    pub fn current_version(&self) -> &Version {
        &self.inner.config.current_version
    }

    pub fn snapshot(&self) -> UpdateSnapshot {
        self.inner
            .snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<UpdateSnapshot> {
        self.inner.snapshot_tx.subscribe()
    }

    pub fn automatic_checks_enabled(&self) -> bool {
        self.inner.config.automatic_checks && self.inner.config.public_key_base64.is_some()
    }

    pub async fn run_automatic_checks(self) {
        if !self.automatic_checks_enabled() {
            return;
        }
        tokio::time::sleep(STARTUP_CHECK_DELAY).await;
        let mut retry_index = 0usize;
        loop {
            let result = self.check(CheckReason::Automatic).await;
            let delay = if result.is_ok() {
                retry_index = 0;
                jittered(self.check_interval(), &self.inner.config.current_version)
            } else {
                let delay = RETRY_DELAYS
                    .get(retry_index)
                    .copied()
                    .unwrap_or(STABLE_CHECK_INTERVAL);
                retry_index = retry_index.saturating_add(1);
                delay
            };
            tokio::time::sleep(delay).await;
        }
    }

    /// Transitions an active release state to `RestartRequired` when the
    /// installed binary on disk has already been replaced externally (for
    /// example via AUR, `apt`, or `dnf`), avoiding stale downloads or
    /// re-launching a system installer.
    pub fn reconcile_external_upgrade(&self) -> bool {
        if !self.is_target_replaced_on_disk() {
            return false;
        }
        let next = {
            let mut snapshot = self
                .inner
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(snapshot.state, UpdateState::RestartRequired { .. }) {
                return true;
            }
            let Some(release) = snapshot.state.release().cloned() else {
                return false;
            };
            snapshot.state = UpdateState::RestartRequired { release };
            snapshot.seq = snapshot.seq.saturating_add(1);
            snapshot.clone()
        };
        let _ = self.inner.snapshot_tx.send(next);
        true
    }

    fn is_target_replaced_on_disk(&self) -> bool {
        let Some(initial) = self.inner.initial_target_identity else {
            return false;
        };
        self.inner
            .config
            .installation
            .target_path
            .as_deref()
            .and_then(file_identity)
            .is_some_and(|current| current != initial)
    }

    pub async fn check(&self, reason: CheckReason) -> AppUpdateResult<UpdateSnapshot> {
        if self.reconcile_external_upgrade() {
            return Ok(self.snapshot());
        }
        if reason == CheckReason::Automatic
            && matches!(
                self.snapshot().state,
                UpdateState::Downloading { .. }
                    | UpdateState::Verifying { .. }
                    | UpdateState::Staged { .. }
                    | UpdateState::Installing { .. }
                    | UpdateState::RestartRequired { .. }
            )
        {
            return Ok(self.snapshot());
        }
        if !self.claim_or_wait(Operation::Check).await {
            return Ok(self.snapshot());
        }
        let previous_state = self.snapshot().state;
        if reason == CheckReason::Manual {
            self.publish_state(UpdateState::Checking);
        }
        let result = self.check_inner().await;
        match &result {
            Ok(outcome) => {
                self.publish_successful_check(outcome.state.clone(), outcome.current_notes.clone());
            }
            Err(error) if reason == CheckReason::Automatic => {
                self.publish_automatic_failure(error, previous_state);
            }
            Err(error) => {
                self.publish_state(UpdateState::Error {
                    failure: UpdateFailure::from(error),
                    release: previous_state.release().cloned(),
                });
            }
        }
        self.release_operation().await;
        result.map(|_| self.snapshot())
    }

    pub async fn download(&self) -> AppUpdateResult<UpdateSnapshot> {
        if self.reconcile_external_upgrade() {
            return Ok(self.snapshot());
        }
        if !self.claim_or_wait(Operation::Download).await {
            return Ok(self.snapshot());
        }
        let result = self.download_inner().await;
        if let Err(error) = &result {
            let release = self.snapshot().state.release().cloned();
            self.publish_state(UpdateState::Error {
                failure: UpdateFailure::from(error),
                release,
            });
        }
        self.release_operation().await;
        result.map(|_| self.snapshot())
    }

    pub async fn install(&self) -> AppUpdateResult<UpdateSnapshot> {
        if self.reconcile_external_upgrade() {
            return Ok(self.snapshot());
        }
        if !self.claim_or_wait(Operation::Install).await {
            return Ok(self.snapshot());
        }
        let result = self.install_inner().await;
        if let Err(error) = &result {
            let release = self.snapshot().state.release().cloned();
            self.publish_state(UpdateState::Error {
                failure: UpdateFailure::from(error),
                release,
            });
        }
        self.release_operation().await;
        result.map(|_| self.snapshot())
    }

    pub fn restart(&self) -> AppUpdateResult<()> {
        if !matches!(self.snapshot().state, UpdateState::RestartRequired { .. }) {
            return Err(AppUpdateError::new(
                "app_update_restart_not_ready",
                "the update is not ready to restart",
            ));
        }
        self.inner.config.installation.restart()
    }

    /// Fetches and verifies the latest signed release manifest without applying
    /// the desktop-update version filter. SSH provisioning uses this to find
    /// server artifacts for the current release, including releases that are
    /// not newer than the installed desktop.
    pub async fn latest_verified_manifest(
        &self,
    ) -> AppUpdateResult<Option<crate::VerifiedManifest>> {
        let public_key = self
            .inner
            .config
            .public_key_base64
            .as_deref()
            .ok_or_else(|| {
                AppUpdateError::new(
                    "app_update_verification_key_unavailable",
                    "this Vibex build does not contain an update verification key",
                )
            })?;
        let channel = self.channel();
        let Some(signed) = self.inner.source.latest_signed_manifest(channel).await? else {
            return Ok(None);
        };
        verify_manifest(
            &signed.manifest,
            &signed.signature_base64,
            public_key,
            channel,
            &signed.tag,
        )
        .map(Some)
    }

    async fn check_inner(&self) -> AppUpdateResult<CheckOutcome> {
        let public_key = self
            .inner
            .config
            .public_key_base64
            .as_deref()
            .ok_or_else(|| {
                AppUpdateError::new(
                    "app_update_verification_key_unavailable",
                    "this Vibex build does not contain an update verification key",
                )
            })?;
        let channel = self.channel();
        let Some(signed) = self.inner.source.latest_signed_manifest(channel).await? else {
            return Ok(CheckOutcome {
                state: UpdateState::Idle,
                current_notes: self.current_version_notes().await,
            });
        };
        let verified = verify_manifest(
            &signed.manifest,
            &signed.signature_base64,
            public_key,
            channel,
            &signed.tag,
        )?;
        if verified.manifest.version <= self.inner.config.current_version {
            return Ok(CheckOutcome {
                state: UpdateState::Idle,
                current_notes: self.current_version_notes().await,
            });
        }
        let artifact = verified
            .matching_artifact(
                &self.inner.config.os,
                &self.inner.config.arch,
                &self.inner.config.installation.package,
            )
            .cloned();
        let mut release = UpdateRelease {
            version: verified.manifest.version,
            tag: verified.manifest.tag,
            published_at: verified.manifest.published_at,
            notes_url: verified.manifest.notes_url,
            artifact,
            notes: None,
        };
        release.notes = self.release_notes(&release.tag).await;
        if self.is_target_replaced_on_disk() {
            return Ok(CheckOutcome::new(UpdateState::RestartRequired { release }));
        }
        let Some(install_mode) = release
            .artifact
            .as_ref()
            .map(|artifact| artifact.install_mode)
        else {
            let reason = if self.inner.config.installation.is_store() {
                external_install_reason(InstallMode::Store)
            } else if self.inner.config.installation.is_external_package_manager() {
                external_install_reason(InstallMode::External)
            } else {
                "No signed update package matches this operating system, architecture, and installation source."
            };
            return Ok(CheckOutcome::new(UpdateState::Unsupported {
                release,
                reason: reason.to_string(),
            }));
        };
        if !self.inner.config.installation.supports(install_mode) {
            return Ok(CheckOutcome::new(UpdateState::Unsupported {
                release,
                reason: external_install_reason(install_mode).to_string(),
            }));
        }
        Ok(CheckOutcome::new(UpdateState::Available { release }))
    }

    /// Notes for the installed version, so About can show a changelog even when
    /// nothing newer exists.
    ///
    /// Notes for a published tag never change, so the first successful fetch is
    /// reused for the rest of the process; a missing document is retried by the
    /// next check rather than cached as absent.
    async fn current_version_notes(&self) -> Option<String> {
        if let Some(notes) = self.snapshot().current_notes {
            return Some(notes);
        }
        let tag = format!("v{}", self.inner.config.current_version);
        self.release_notes(&tag).await
    }

    /// Fetch informational notes without letting them fail or stall a check.
    ///
    /// The signed manifest stays the only source of update truth, so a missing
    /// document, a transport error, or a slow response simply leaves the About
    /// page without notes.
    async fn release_notes(&self, tag: &str) -> Option<String> {
        match tokio::time::timeout(RELEASE_NOTES_TIMEOUT, self.inner.source.release_notes(tag))
            .await
        {
            Ok(Ok(notes)) => notes,
            Ok(Err(_)) | Err(_) => None,
        }
    }

    async fn download_inner(&self) -> AppUpdateResult<()> {
        let release = match self.snapshot().state {
            UpdateState::Available { release }
            | UpdateState::Error {
                release: Some(release),
                ..
            } => release,
            UpdateState::Staged { .. } | UpdateState::RestartRequired { .. } => return Ok(()),
            _ => {
                return Err(AppUpdateError::new(
                    "app_update_download_not_available",
                    "no installable update is available",
                ));
            }
        };
        let artifact = release.artifact.clone().ok_or_else(|| {
            AppUpdateError::new(
                "app_update_artifact_unavailable",
                "no signed update package matches this installation",
            )
        })?;
        let file_name = artifact_file_name(&artifact)?;
        let version_dir = self
            .inner
            .config
            .updates_dir
            .join(release.version.to_string());
        tokio::fs::create_dir_all(&version_dir).await.map_err(|_| {
            AppUpdateError::new(
                "app_update_download_directory_create_failed",
                "the update download directory could not be created",
            )
        })?;
        let final_path = version_dir.join(file_name);
        if verify_artifact(&final_path, &artifact).await.is_ok() {
            self.publish_state(UpdateState::Staged {
                release,
                path: final_path,
            });
            return Ok(());
        }
        let temporary = final_path.with_extension("part");
        // A partial file from a failed attempt is kept: the next download resumes
        // from it instead of restarting. Those bytes stay untrusted until the
        // signed size and hash check below succeeds.
        let resumed = crate::source::resumable_offset(&temporary, artifact.size).await;
        self.publish_state(UpdateState::Downloading {
            release: release.clone(),
            downloaded_bytes: resumed,
            total_bytes: artifact.size,
        });
        let service = self.clone();
        let progress_release = release.clone();
        let progress_state = Arc::new(Mutex::new((Instant::now(), 0u64)));
        let progress = Arc::new(move |downloaded_bytes: u64, total_bytes: u64| {
            let mut last = progress_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            if downloaded_bytes != total_bytes
                && downloaded_bytes.saturating_sub(last.1) < 1024 * 1024
                && now.duration_since(last.0) < Duration::from_millis(100)
            {
                return;
            }
            *last = (now, downloaded_bytes);
            service.publish_state(UpdateState::Downloading {
                release: progress_release.clone(),
                downloaded_bytes,
                total_bytes,
            });
        });
        if let Err(error) = self
            .inner
            .source
            .download_artifact(&artifact, &temporary, progress)
            .await
        {
            if !error.retryable {
                // A permanent failure leaves bytes the next attempt must not
                // resume from; drop them so the next download starts over.
                let _ = tokio::fs::remove_file(&temporary).await;
            }
            return Err(error);
        }
        self.publish_state(UpdateState::Verifying {
            release: release.clone(),
        });
        if let Err(error) = verify_artifact(&temporary, &artifact).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        let _ = tokio::fs::remove_file(&final_path).await;
        tokio::fs::rename(&temporary, &final_path)
            .await
            .map_err(|_| {
                AppUpdateError::new(
                    "app_update_download_commit_failed",
                    "the verified update could not be staged",
                )
            })?;
        self.publish_state(UpdateState::Staged {
            release,
            path: final_path,
        });
        Ok(())
    }

    async fn install_inner(&self) -> AppUpdateResult<()> {
        let (release, path) = match self.snapshot().state {
            UpdateState::Staged { release, path } => (release, path),
            UpdateState::RestartRequired { .. } => return Ok(()),
            _ => {
                return Err(AppUpdateError::new(
                    "app_update_install_not_staged",
                    "the update has not been downloaded and verified",
                ));
            }
        };
        let artifact = release.artifact.clone().ok_or_else(|| {
            AppUpdateError::new(
                "app_update_artifact_unavailable",
                "no signed update package matches this installation",
            )
        })?;
        verify_artifact(&path, &artifact).await?;
        self.publish_state(UpdateState::Installing {
            release: release.clone(),
        });
        let installation = self.inner.config.installation.clone();
        let updates_dir = self.inner.config.updates_dir.clone();
        let version = release.version.to_string();
        let outcome = tokio::task::spawn_blocking(move || {
            installation.install(&artifact, &path, &version, &updates_dir)
        })
        .await
        .map_err(|_| {
            AppUpdateError::new(
                "app_update_install_task_failed",
                "the update installer stopped unexpectedly",
            )
        })??;
        match outcome {
            crate::install::InstallOutcome::RestartRequired => {
                self.publish_state(UpdateState::RestartRequired { release });
            }
            crate::install::InstallOutcome::InstallerLaunched => {
                self.publish_state(UpdateState::Installing { release });
            }
        }
        Ok(())
    }

    async fn claim_or_wait(&self, operation: Operation) -> bool {
        loop {
            let notified = self.inner.operation_notify.notified();
            {
                let mut current = self.inner.operation.lock().await;
                match *current {
                    None => {
                        *current = Some(operation);
                        return true;
                    }
                    Some(active) if active != operation => return false,
                    Some(_) => {}
                }
            }
            notified.await;
            if self.inner.operation.lock().await.is_none() {
                return false;
            }
        }
    }

    async fn release_operation(&self) {
        *self.inner.operation.lock().await = None;
        self.inner.operation_notify.notify_waiters();
    }

    fn publish_state(&self, state: UpdateState) {
        self.update_snapshot(|snapshot| snapshot.state = state);
    }

    fn publish_successful_check(&self, state: UpdateState, current_notes: Option<String>) {
        self.update_snapshot(|snapshot| {
            snapshot.state = state;
            snapshot.current_notes = current_notes;
            snapshot.last_successful_check_ms = Some(now_ms());
            snapshot.last_automatic_failure = None;
        });
    }

    fn publish_automatic_failure(&self, error: &AppUpdateError, previous_state: UpdateState) {
        self.update_snapshot(|snapshot| {
            snapshot.last_automatic_failure = Some(UpdateFailure::from(error));
            snapshot.state = previous_state;
        });
    }

    fn update_snapshot(&self, update: impl FnOnce(&mut UpdateSnapshot)) {
        let next = {
            let mut snapshot = self
                .inner
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            update(&mut snapshot);
            snapshot.seq = snapshot.seq.saturating_add(1);
            snapshot.clone()
        };
        let _ = self.inner.snapshot_tx.send(next);
    }

    fn check_interval(&self) -> Duration {
        match self.channel() {
            UpdateChannel::Stable => STABLE_CHECK_INTERVAL,
            UpdateChannel::Rc | UpdateChannel::Preview | UpdateChannel::Nightly => {
                PRERELEASE_CHECK_INTERVAL
            }
        }
    }
}

struct UnavailableSource {
    error: AppUpdateError,
}

#[async_trait]
impl UpdateSource for UnavailableSource {
    async fn latest_signed_manifest(
        &self,
        _channel: UpdateChannel,
    ) -> AppUpdateResult<Option<crate::SignedManifest>> {
        Err(self.error.clone())
    }

    async fn release_notes(&self, _tag: &str) -> AppUpdateResult<Option<String>> {
        Err(self.error.clone())
    }

    async fn download_artifact(
        &self,
        _artifact: &UpdateArtifact,
        _destination: &Path,
        _progress: crate::UpdateDownloadProgress,
    ) -> AppUpdateResult<()> {
        Err(self.error.clone())
    }
}

async fn verify_artifact(path: &Path, artifact: &UpdateArtifact) -> AppUpdateResult<()> {
    let mut file = tokio::fs::File::open(path).await.map_err(|_| {
        AppUpdateError::new(
            "app_update_artifact_read_failed",
            "the downloaded update could not be read",
        )
    })?;
    let metadata = file.metadata().await.map_err(|_| {
        AppUpdateError::new(
            "app_update_artifact_read_failed",
            "the downloaded update metadata could not be read",
        )
    })?;
    if metadata.len() != artifact.size {
        return Err(AppUpdateError::new(
            "app_update_artifact_size_mismatch",
            "the downloaded update size does not match the signed manifest",
        ));
    }
    let mut sha256 = Sha256::new();
    let mut sha512 = artifact.sha512.as_ref().map(|_| Sha512::new());
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        use tokio::io::AsyncReadExt as _;
        let count = file.read(&mut buffer).await.map_err(|_| {
            AppUpdateError::new(
                "app_update_artifact_read_failed",
                "the downloaded update could not be verified",
            )
        })?;
        if count == 0 {
            break;
        }
        sha256.update(&buffer[..count]);
        if let Some(sha512) = sha512.as_mut() {
            sha512.update(&buffer[..count]);
        }
    }
    if hex_lower(&sha256.finalize()) != artifact.sha256
        || sha512
            .map(|digest| hex_lower(&digest.finalize()))
            .zip(artifact.sha512.as_ref())
            .is_some_and(|(actual, expected)| &actual != expected)
    {
        return Err(AppUpdateError::new(
            "app_update_artifact_hash_mismatch",
            "the downloaded update failed signed hash verification",
        ));
    }
    Ok(())
}

fn artifact_file_name(artifact: &UpdateArtifact) -> AppUpdateResult<&str> {
    artifact
        .url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 180
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
        .ok_or_else(|| {
            AppUpdateError::new(
                "app_update_artifact_name_invalid",
                "the update artifact file name is invalid",
            )
        })
}

fn external_install_reason(mode: InstallMode) -> &'static str {
    match mode {
        InstallMode::Store => "This Vibex installation is updated by its application store.",
        InstallMode::External => {
            "This Vibex installation is updated by its package manager or distribution source."
        }
        InstallMode::SelfReplace | InstallMode::SystemInstaller => {
            "This update package cannot replace the current installation."
        }
    }
}

fn file_identity(path: &Path) -> Option<FileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let metadata = fs::metadata(path).ok()?;
        Some(FileIdentity {
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Drops staged or partial downloads for versions already running or older, so
/// an external upgrade (for example via AUR or a system package manager) does
/// not leave stale installer packages behind in `updates_dir`.
fn prune_installed_update_downloads(updates_dir: &Path, current_version: &Version) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Ok(version) = Version::parse(&name)
            && version <= *current_version
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn effective_host_arch() -> &'static str {
    resolve_host_arch(
        std::env::consts::OS,
        std::env::consts::ARCH,
        is_macos_rosetta_translated(),
    )
}

fn resolve_host_arch(
    os: &str,
    compile_arch: &'static str,
    rosetta_translated: bool,
) -> &'static str {
    if os == "macos" && compile_arch == "x86_64" && rosetta_translated {
        "aarch64"
    } else {
        compile_arch
    }
}

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
fn is_macos_rosetta_translated() -> bool {
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut usize,
            newp: *mut std::ffi::c_void,
            newlen: usize,
        ) -> std::ffi::c_int;
    }

    let mut translated: i32 = 0;
    let mut size = std::mem::size_of::<i32>();
    // SAFETY: `sysctlbyname` writes at most `size` bytes into `translated`
    // and updates `size` with the number of bytes written.
    let status = unsafe {
        sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&mut translated as *mut i32).cast::<std::ffi::c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    status == 0 && translated == 1
}

#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
fn is_macos_rosetta_translated() -> bool {
    false
}

fn normalized_arch(arch: &str) -> &str {
    match arch {
        "aarch64" => "arm64",
        other => other,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

fn jittered(base: Duration, version: &Version) -> Duration {
    let spread = base.as_secs() / 20;
    if spread == 0 {
        return base;
    }
    let seed = version
        .to_string()
        .bytes()
        .fold(now_ms() as u64, |seed, byte| {
            seed.rotate_left(5) ^ u64::from(byte)
        });
    let offset = seed % (spread * 2 + 1);
    Duration::from_secs(base.as_secs() - spread + offset)
}

fn tracing_warning(error: &AppUpdateError) {
    tracing::warn!(
        target: "vibex_app_update",
        error_code = error.code,
        "Previous update cleanup failed"
    );
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
    use ed25519_dalek::{Signer as _, SigningKey};
    use serde_json::json;
    use tempfile::tempdir;
    use tokio::io::AsyncWriteExt as _;

    use super::*;
    use crate::{SignedManifest, UpdateDownloadProgress};

    struct FakeSource {
        signed: SignedManifest,
        artifact_bytes: Vec<u8>,
        notes: AppUpdateResult<Option<String>>,
    }

    #[async_trait]
    impl UpdateSource for FakeSource {
        async fn latest_signed_manifest(
            &self,
            _channel: UpdateChannel,
        ) -> AppUpdateResult<Option<SignedManifest>> {
            Ok(Some(self.signed.clone()))
        }

        async fn release_notes(&self, _tag: &str) -> AppUpdateResult<Option<String>> {
            self.notes.clone()
        }

        async fn download_artifact(
            &self,
            artifact: &UpdateArtifact,
            destination: &Path,
            progress: UpdateDownloadProgress,
        ) -> AppUpdateResult<()> {
            tokio::fs::write(destination, &self.artifact_bytes)
                .await
                .unwrap();
            progress(artifact.size, artifact.size);
            Ok(())
        }
    }

    fn fixture() -> (AppUpdateConfig, Arc<dyn UpdateSource>) {
        fixture_for(
            "0.2.0",
            "0.1.0",
            Ok(Some(
                "## English\n\n### Highlights\n\n- A verified change.\n".to_string(),
            )),
        )
    }

    fn fixture_for(
        manifest_version: &str,
        current_version: &str,
        notes: AppUpdateResult<Option<String>>,
    ) -> (AppUpdateConfig, Arc<dyn UpdateSource>) {
        let (config, signed, artifact_bytes) = fixture_parts(manifest_version, current_version);
        let source: Arc<dyn UpdateSource> = Arc::new(FakeSource {
            signed,
            artifact_bytes,
            notes,
        });
        (config, source)
    }

    /// The config and signed release behind the fake source, without the source
    /// itself, so a test can build a source with its own download behaviour.
    fn fixture_parts(
        manifest_version: &str,
        current_version: &str,
    ) -> (AppUpdateConfig, SignedManifest, Vec<u8>) {
        let directory = tempdir().unwrap().keep();
        let bytes = b"verified package".to_vec();
        let sha256 = hex_lower(&Sha256::digest(&bytes));
        let tag = format!("v{manifest_version}");
        let manifest = json!({
            "schema": 1,
            "channel": "stable",
            "version": manifest_version,
            "tag": tag,
            "published_at": "2026-08-16T00:00:00Z",
            "minimum_updater_version": "1",
            "notes_url": format!("https://github.com/vibex-ai/vibex/releases/tag/{tag}"),
            "artifacts": [{
                "os": "linux",
                "arch": "x86_64",
                "package": "deb",
                "install_mode": "system_installer",
                "url": format!("https://github.com/vibex-ai/vibex/releases/download/{tag}/vibex-{manifest_version}-linux-x86_64-deb.deb"),
                "size": bytes.len(),
                "sha256": sha256
            }]
        });
        let raw = serde_json::to_vec(&manifest).unwrap();
        let key = SigningKey::from_bytes(&[4; 32]);
        let signature = BASE64_STANDARD.encode(key.sign(&raw).to_bytes());
        let config = AppUpdateConfig {
            current_version: Version::parse(current_version).unwrap(),
            channel: UpdateChannel::Stable,
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            installation: Installation {
                kind: crate::InstallationKind::Deb,
                package: "deb".to_string(),
                target_path: None,
            },
            updates_dir: directory,
            public_key_base64: Some(BASE64_STANDARD.encode(key.verifying_key().to_bytes())),
            automatic_checks: false,
        };
        let signed = SignedManifest {
            tag,
            manifest: raw,
            signature_base64: signature,
        };
        (config, signed, bytes)
    }

    fn release_of(state: &UpdateState) -> &UpdateRelease {
        state.release().expect("state should carry a release")
    }

    #[tokio::test]
    async fn latest_verified_manifest_ignores_the_update_version_filter() {
        let (config, source) = fixture_for("0.1.0", "0.1.0", Ok(None));
        let service = AppUpdateService::with_source(config, source).unwrap();
        let verified = service
            .latest_verified_manifest()
            .await
            .unwrap()
            .expect("the release manifest should be returned");
        assert_eq!(verified.manifest.version, Version::parse("0.1.0").unwrap());
        assert_eq!(verified.manifest.tag, "v0.1.0");
    }

    #[tokio::test]
    async fn check_download_and_verify_publish_monotonic_snapshots() {
        let (config, source) = fixture();
        let service = AppUpdateService::with_source(config, source).unwrap();
        let checked = service.check(CheckReason::Manual).await.unwrap();
        assert!(matches!(checked.state, UpdateState::Available { .. }));
        let staged = service.download().await.unwrap();
        assert!(matches!(staged.state, UpdateState::Staged { .. }));
        assert!(staged.seq > checked.seq);
    }

    #[tokio::test]
    async fn check_attaches_published_release_notes() {
        let (config, source) = fixture();
        let service = AppUpdateService::with_source(config, source).unwrap();
        let checked = service.check(CheckReason::Manual).await.unwrap();
        let notes = release_of(&checked.state)
            .notes
            .as_deref()
            .expect("a published document should reach the release");
        assert!(notes.contains("A verified change."));
        assert_eq!(
            checked.current_notes, None,
            "an available release must not keep the installed version's notes"
        );
    }

    #[tokio::test]
    async fn up_to_date_check_attaches_the_installed_version_notes() {
        let (config, source) = fixture_for(
            "0.1.0",
            "0.1.0",
            Ok(Some(
                "## English\n\n### Fixes\n\n- A shipped fix.\n".to_string(),
            )),
        );
        let service = AppUpdateService::with_source(config, source).unwrap();

        let checked = service.check(CheckReason::Manual).await.unwrap();

        assert!(matches!(checked.state, UpdateState::Idle));
        let notes = checked
            .current_notes
            .as_deref()
            .expect("the installed version's notes should reach the snapshot");
        assert!(notes.contains("A shipped fix."));
    }

    #[tokio::test]
    async fn up_to_date_check_survives_missing_or_failed_installed_notes() {
        for notes in [
            Ok(None),
            Err(AppUpdateError::new(
                "app_update_network_failed",
                "the update service could not be reached",
            )),
        ] {
            let (config, source) = fixture_for("0.1.0", "0.1.0", notes);
            let service = AppUpdateService::with_source(config, source).unwrap();

            let checked = service.check(CheckReason::Manual).await.unwrap();

            assert!(matches!(checked.state, UpdateState::Idle));
            assert_eq!(checked.current_notes, None);
        }
    }

    #[tokio::test]
    async fn notes_failure_never_fails_or_blocks_a_check() {
        for notes in [
            Ok(None),
            Err(AppUpdateError::new(
                "app_update_network_failed",
                "the update service could not be reached",
            )),
        ] {
            let (config, source) = fixture();
            let signed = source
                .latest_signed_manifest(UpdateChannel::Stable)
                .await
                .unwrap()
                .unwrap();
            let source: Arc<dyn UpdateSource> = Arc::new(FakeSource {
                signed,
                artifact_bytes: b"verified package".to_vec(),
                notes,
            });
            let service = AppUpdateService::with_source(config, source).unwrap();
            let checked = service.check(CheckReason::Manual).await.unwrap();
            assert!(matches!(checked.state, UpdateState::Available { .. }));
            assert_eq!(release_of(&checked.state).notes, None);
        }
    }

    #[tokio::test]
    async fn modified_download_is_rejected_and_not_staged() {
        let (config, source) = fixture();
        let bad_source: Arc<dyn UpdateSource> = Arc::new(FakeSource {
            signed: source
                .latest_signed_manifest(UpdateChannel::Stable)
                .await
                .unwrap()
                .unwrap(),
            artifact_bytes: b"tampered package".to_vec(),
            notes: Ok(None),
        });
        let service = AppUpdateService::with_source(config, bad_source).unwrap();
        service.check(CheckReason::Manual).await.unwrap();
        let error = service.download().await.unwrap_err();
        assert_eq!(error.code, "app_update_artifact_hash_mismatch");
        assert!(matches!(
            service.snapshot().state,
            UpdateState::Error { .. }
        ));
    }

    #[tokio::test]
    async fn automatic_check_does_not_replace_a_staged_update() {
        let (config, source) = fixture();
        let service = AppUpdateService::with_source(config, source).unwrap();
        service.check(CheckReason::Manual).await.unwrap();
        let staged = service.download().await.unwrap();

        let checked = service.check(CheckReason::Automatic).await.unwrap();

        assert_eq!(checked, staged);
        assert!(matches!(checked.state, UpdateState::Staged { .. }));
    }

    /// An Android install selects the APK out of the same signed manifest and
    /// offers it, so the phone reaches the download the desktop already has.
    #[tokio::test]
    async fn android_installation_selects_the_signed_apk_artifact() {
        let directory = tempdir().unwrap().keep();
        let bytes = b"verified apk".to_vec();
        let sha256 = hex_lower(&Sha256::digest(&bytes));
        let tag = "v0.2.0";
        let raw = serde_json::to_vec(&json!({
            "schema": 1,
            "channel": "stable",
            "version": "0.2.0",
            "tag": tag,
            "published_at": "2026-08-16T00:00:00Z",
            "minimum_updater_version": "1",
            "notes_url": format!("https://github.com/vibex-ai/vibex/releases/tag/{tag}"),
            "artifacts": [{
                "os": "android",
                "arch": "arm64",
                "package": "apk",
                "install_mode": "system_installer",
                "url": format!("https://github.com/vibex-ai/vibex/releases/download/{tag}/vibex-0.2.0-android-arm64.apk"),
                "size": bytes.len(),
                "sha256": sha256
            }]
        }))
        .unwrap();
        let key = SigningKey::from_bytes(&[5; 32]);
        let signature = BASE64_STANDARD.encode(key.sign(&raw).to_bytes());
        let config = AppUpdateConfig {
            current_version: Version::parse("0.1.0").unwrap(),
            channel: UpdateChannel::Stable,
            os: "android".to_string(),
            arch: "arm64".to_string(),
            installation: Installation {
                kind: crate::InstallationKind::AndroidApk,
                package: "apk".to_string(),
                target_path: None,
            },
            updates_dir: directory,
            public_key_base64: Some(BASE64_STANDARD.encode(key.verifying_key().to_bytes())),
            automatic_checks: false,
        };
        let source: Arc<dyn UpdateSource> = Arc::new(FakeSource {
            signed: SignedManifest {
                tag: tag.to_string(),
                manifest: raw,
                signature_base64: signature,
            },
            artifact_bytes: bytes,
            notes: Ok(None),
        });
        let service = AppUpdateService::with_source(config, source).unwrap();

        let checked = service.check(CheckReason::Manual).await.unwrap();

        let UpdateState::Available { release } = &checked.state else {
            panic!("expected an available update, got {:?}", checked.state);
        };
        let artifact = release.artifact.as_ref().expect("the APK artifact");
        assert_eq!(artifact.install_mode, InstallMode::SystemInstaller);
        assert!(artifact.url.as_str().ends_with("-android-arm64.apk"));
    }

    /// A source whose download stops after writing a prefix.
    struct FailingDownloadSource {
        signed: SignedManifest,
        prefix: Vec<u8>,
        error: AppUpdateError,
    }

    #[async_trait]
    impl UpdateSource for FailingDownloadSource {
        async fn latest_signed_manifest(
            &self,
            _channel: UpdateChannel,
        ) -> AppUpdateResult<Option<SignedManifest>> {
            Ok(Some(self.signed.clone()))
        }

        async fn release_notes(&self, _tag: &str) -> AppUpdateResult<Option<String>> {
            Ok(None)
        }

        async fn download_artifact(
            &self,
            _artifact: &UpdateArtifact,
            destination: &Path,
            _progress: UpdateDownloadProgress,
        ) -> AppUpdateResult<()> {
            tokio::fs::write(destination, &self.prefix).await.unwrap();
            Err(self.error.clone())
        }
    }

    /// A source that fails the first download retryably and resumes on the next.
    struct ResumingSource {
        signed: SignedManifest,
        artifact_bytes: Vec<u8>,
        failed_once: Arc<Mutex<bool>>,
    }

    #[async_trait]
    impl UpdateSource for ResumingSource {
        async fn latest_signed_manifest(
            &self,
            _channel: UpdateChannel,
        ) -> AppUpdateResult<Option<SignedManifest>> {
            Ok(Some(self.signed.clone()))
        }

        async fn release_notes(&self, _tag: &str) -> AppUpdateResult<Option<String>> {
            Ok(None)
        }

        async fn download_artifact(
            &self,
            artifact: &UpdateArtifact,
            destination: &Path,
            progress: UpdateDownloadProgress,
        ) -> AppUpdateResult<()> {
            let should_fail = {
                let mut guard = self.failed_once.lock().unwrap();
                if *guard {
                    false
                } else {
                    *guard = true;
                    true
                }
            };
            if should_fail {
                let prefix = &self.artifact_bytes[..artifact.size as usize / 2];
                tokio::fs::write(destination, prefix).await.unwrap();
                progress(prefix.len() as u64, artifact.size);
                return Err(AppUpdateError::retryable(
                    "app_update_download_failed",
                    "the update request could not be completed",
                ));
            }
            let existing = tokio::fs::metadata(destination)
                .await
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            let mut file = tokio::fs::OpenOptions::new()
                .append(true)
                .open(destination)
                .await
                .unwrap();
            file.write_all(&self.artifact_bytes[existing as usize..])
                .await
                .unwrap();
            file.flush().await.unwrap();
            file.sync_all().await.unwrap();
            progress(artifact.size, artifact.size);
            Ok(())
        }
    }

    fn partial_path(updates_dir: &Path, version: &str, file_name: &str) -> PathBuf {
        updates_dir
            .join(version)
            .join(file_name)
            .with_extension("part")
    }

    fn artifact_path(updates_dir: &Path, version: &str, file_name: &str) -> PathBuf {
        updates_dir.join(version).join(file_name)
    }

    #[tokio::test]
    async fn a_retryable_download_failure_keeps_the_partial_file() {
        let (config, signed, artifact_bytes) = fixture_parts("0.2.0", "0.1.0");
        let updates_dir = config.updates_dir.clone();
        let failing: Arc<dyn UpdateSource> = Arc::new(FailingDownloadSource {
            signed,
            prefix: artifact_bytes[..8].to_vec(),
            error: AppUpdateError::retryable(
                "app_update_download_failed",
                "the update request could not be completed",
            ),
        });
        let service = AppUpdateService::with_source(config, failing).unwrap();
        service.check(CheckReason::Manual).await.unwrap();

        let error = service.download().await.unwrap_err();
        assert!(error.retryable);

        let release = service.snapshot().state.release().unwrap().clone();
        let artifact = release.artifact.unwrap();
        let file_name = artifact_file_name(&artifact).unwrap().to_string();
        let partial = partial_path(&updates_dir, "0.2.0", &file_name);
        assert_eq!(
            tokio::fs::read(&partial).await.unwrap(),
            artifact_bytes[..8]
        );
    }

    #[tokio::test]
    async fn a_permanent_download_failure_removes_the_partial_file() {
        let (config, signed, artifact_bytes) = fixture_parts("0.2.0", "0.1.0");
        let updates_dir = config.updates_dir.clone();
        let failing: Arc<dyn UpdateSource> = Arc::new(FailingDownloadSource {
            signed,
            prefix: artifact_bytes[..8].to_vec(),
            error: AppUpdateError::new(
                "app_update_download_failed",
                "the update server rejected the request",
            ),
        });
        let service = AppUpdateService::with_source(config, failing).unwrap();
        service.check(CheckReason::Manual).await.unwrap();

        let error = service.download().await.unwrap_err();
        assert!(!error.retryable);

        let release = service.snapshot().state.release().unwrap().clone();
        let artifact = release.artifact.unwrap();
        let file_name = artifact_file_name(&artifact).unwrap().to_string();
        let partial = partial_path(&updates_dir, "0.2.0", &file_name);
        assert!(
            !partial.exists(),
            "a non-retryable failure must not leave a partial file behind"
        );
    }

    #[tokio::test]
    async fn download_resumes_from_a_partial_file_after_a_retryable_failure() {
        let (config, signed, artifact_bytes) = fixture_parts("0.2.0", "0.1.0");
        let updates_dir = config.updates_dir.clone();
        let resuming: Arc<dyn UpdateSource> = Arc::new(ResumingSource {
            signed,
            artifact_bytes,
            failed_once: Arc::new(Mutex::new(false)),
        });
        let service = AppUpdateService::with_source(config, resuming).unwrap();
        service.check(CheckReason::Manual).await.unwrap();

        // The first attempt stops partway and is retryable, so the partial
        // bytes survive for the next attempt.
        let error = service.download().await.unwrap_err();
        assert!(error.retryable);

        // The second attempt resumes and the service verifies the assembled file.
        let staged = service.download().await.unwrap();
        assert!(matches!(staged.state, UpdateState::Staged { .. }));

        let release = service.snapshot().state.release().unwrap().clone();
        let artifact = release.artifact.unwrap();
        let file_name = artifact_file_name(&artifact).unwrap().to_string();
        assert_eq!(
            tokio::fs::read(artifact_path(&updates_dir, "0.2.0", &file_name))
                .await
                .unwrap(),
            b"verified package"
        );
        assert!(
            !partial_path(&updates_dir, "0.2.0", &file_name).exists(),
            "the verified download should be renamed out of its .part file"
        );
    }

    #[test]
    fn resolve_host_arch_prefers_arm64_under_macos_rosetta() {
        assert_eq!(
            normalized_arch(resolve_host_arch("macos", "x86_64", true)),
            "arm64"
        );
        assert_eq!(
            normalized_arch(resolve_host_arch("macos", "x86_64", false)),
            "x86_64"
        );
        assert_eq!(
            normalized_arch(resolve_host_arch("macos", "aarch64", false)),
            "arm64"
        );
        assert_eq!(
            normalized_arch(resolve_host_arch("linux", "x86_64", true)),
            "x86_64"
        );
    }

    #[test]
    fn startup_prunes_stale_update_downloads_at_or_below_current_version() {
        let (config, source) = fixture_for("0.2.0", "0.2.0", Ok(None));
        let updates_dir = config.updates_dir.clone();
        fs::create_dir_all(updates_dir.join("0.1.9")).unwrap();
        fs::write(updates_dir.join("0.1.9").join("old.rpm"), b"old").unwrap();
        fs::create_dir_all(updates_dir.join("0.2.0")).unwrap();
        fs::write(updates_dir.join("0.2.0").join("current.rpm"), b"current").unwrap();
        fs::create_dir_all(updates_dir.join("0.3.0")).unwrap();
        fs::write(updates_dir.join("0.3.0").join("future.rpm"), b"future").unwrap();
        fs::write(updates_dir.join("notes.txt"), b"keep").unwrap();

        let _service = AppUpdateService::with_source(config, source).unwrap();

        assert!(!updates_dir.join("0.1.9").exists());
        assert!(!updates_dir.join("0.2.0").exists());
        assert!(updates_dir.join("0.3.0").join("future.rpm").exists());
        assert!(updates_dir.join("notes.txt").exists());
    }

    #[tokio::test]
    async fn external_package_manager_reports_unsupported_instead_of_staging_updates() {
        let (mut config, source) = fixture();
        config.installation = Installation {
            kind: crate::InstallationKind::ExternalPackage,
            package: "pacman".to_string(),
            target_path: None,
        };
        let service = AppUpdateService::with_source(config, source).unwrap();

        let checked = service.check(CheckReason::Manual).await.unwrap();
        match checked.state {
            UpdateState::Unsupported { release, reason } => {
                assert_eq!(release.version, Version::new(0, 2, 0));
                assert_eq!(
                    reason,
                    "This Vibex installation is updated by its package manager or distribution source."
                );
            }
            other => panic!("expected Unsupported for external package manager, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_binary_replacement_transitions_staged_update_to_restart_required() {
        let (mut config, source) = fixture();
        let bin_dir = tempdir().unwrap();
        let installed_bin = bin_dir.path().join("vibex-desktop");
        fs::write(&installed_bin, b"v0.1.0").unwrap();
        config.installation = Installation {
            kind: crate::InstallationKind::Deb,
            package: "deb".to_string(),
            target_path: Some(installed_bin.clone()),
        };

        let service = AppUpdateService::with_source(config, source).unwrap();
        service.check(CheckReason::Manual).await.unwrap();
        let staged = service.download().await.unwrap();
        assert!(matches!(staged.state, UpdateState::Staged { .. }));
        assert!(!service.reconcile_external_upgrade());

        // Simulate an external package manager (AUR/apt/dnf) atomically
        // replacing the binary on disk with a new inode.
        let replacement = bin_dir.path().join("vibex-desktop.new");
        fs::write(&replacement, b"v0.2.0").unwrap();
        fs::rename(&replacement, &installed_bin).unwrap();

        // Calling install (e.g. from on_app_quit or the UI button) must not
        // launch the stale system installer or enter `Installing`.
        let installed = service.install().await.unwrap();
        assert!(
            matches!(installed.state, UpdateState::RestartRequired { .. }),
            "expected RestartRequired after external upgrade, got {:?}",
            installed.state
        );
    }

    #[tokio::test]
    async fn set_channel_switches_active_channel_and_resets_available_state() {
        let (config, source) = fixture();
        let service = AppUpdateService::with_source(config, source).unwrap();
        assert_eq!(service.channel(), UpdateChannel::Stable);

        let checked = service.check(CheckReason::Manual).await.unwrap();
        assert!(matches!(checked.state, UpdateState::Available { .. }));

        assert!(service.set_channel(UpdateChannel::Nightly));
        assert_eq!(service.channel(), UpdateChannel::Nightly);
        assert!(matches!(service.snapshot().state, UpdateState::Idle));

        // Setting the same channel again is a no-op.
        assert!(!service.set_channel(UpdateChannel::Nightly));
    }
}
