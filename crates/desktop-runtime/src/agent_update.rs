//! Desktop-only managed Agent update monitor, Active-Session Guard, and
//! notification deduplication state.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use vibex_core::{
    AgentAutoUpdateMode, AgentId, AgentManagedDistributionKind, AgentManagedInstallState,
    AgentManagedInstallStatus, AgentSession, AgentSessionState, AgentUpdateBatchNotice,
    AgentUpdateCheckReason, AgentUpdateItem, AgentUpdateItemLifecycle, AgentUpdateSettings,
    AgentUpdateSummarySnapshot, TerminalId, VibexError, VibexResult, acp_agent_verified_version,
    unix_timestamp_ms,
};

use crate::AgentHandle;
use crate::agent_install::{ManagedInstallTarget, agent_requires_node_24, version_is_newer};

const AGENT_UPDATE_STATE_FILE: &str = "agent-update-state.json";
const AGENT_UPDATE_SETTINGS_FILE: &str = "agent-update-settings.json";
const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(45);
const PENDING_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(10);
const PENDING_IDLE_SETTLE_WINDOW: Duration = Duration::from_secs(5);
const PER_AGENT_CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const REGISTRY_REFRESH_TIMEOUT: Duration = Duration::from_secs(20);
const CHECK_CONCURRENCY_LIMIT: usize = 3;
const FAILURE_BACKOFF_SECS: [u64; 3] = [15 * 60, 30 * 60, 60 * 60];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedAgentUpdateState {
    #[serde(default)]
    last_checked_at_ms: Option<i64>,
    #[serde(default)]
    last_notified_versions: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct PendingIdleUpdate {
    target: ManagedInstallTarget,
    target_version: String,
    idle_since: Option<Instant>,
    automatic: bool,
}

struct MonitorRuntimeState {
    settings: AgentUpdateSettings,
    persisted: PersistedAgentUpdateState,
    pending_idle: BTreeMap<AgentId, PendingIdleUpdate>,
    consecutive_failures: u32,
    next_retry_after_ms: Option<i64>,
    notice_seq: u64,
}

/// Authoritative background monitor for Vibex-managed Agent updates on Desktop.
///
/// The monitor never checks or mutates externally installed binaries on `PATH`,
/// never kills active sessions, and persists its notification watermark under
/// `<vibex_home>/agent-update-state.json` so restarts do not re-alert on the
/// same version.
pub struct AgentUpdateMonitor {
    state_path: PathBuf,
    settings_path: PathBuf,
    agent: AgentHandle,
    inner: Mutex<MonitorRuntimeState>,
    check_lock: tokio::sync::Mutex<()>,
    wakeup: Arc<Notify>,
    started: AtomicBool,
    stopped: AtomicBool,
    snapshot_seq: AtomicU64,
    snapshot_tx: watch::Sender<AgentUpdateSummarySnapshot>,
}

impl AgentUpdateMonitor {
    pub fn new(home_dir: PathBuf, agent: AgentHandle) -> Self {
        let state_path = home_dir.join(AGENT_UPDATE_STATE_FILE);
        let settings_path = home_dir.join(AGENT_UPDATE_SETTINGS_FILE);
        let persisted = read_persisted_state(&state_path).unwrap_or_default();
        let settings = read_persisted_settings(&settings_path).unwrap_or_default();
        let initial_snapshot = AgentUpdateSummarySnapshot {
            seq: 1,
            checking: false,
            last_checked_at_ms: persisted.last_checked_at_ms,
            managed_installed_count: 0,
            items: Vec::new(),
            last_notice: None,
        };
        let (snapshot_tx, _) = watch::channel(initial_snapshot);
        Self {
            state_path,
            settings_path,
            agent,
            inner: Mutex::new(MonitorRuntimeState {
                settings,
                persisted,
                pending_idle: BTreeMap::new(),
                consecutive_failures: 0,
                next_retry_after_ms: None,
                notice_seq: 0,
            }),
            check_lock: tokio::sync::Mutex::new(()),
            wakeup: Arc::new(Notify::new()),
            started: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            snapshot_seq: AtomicU64::new(1),
            snapshot_tx,
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<AgentUpdateSummarySnapshot> {
        self.snapshot_tx.subscribe()
    }

    pub fn snapshot(&self) -> AgentUpdateSummarySnapshot {
        self.snapshot_tx.borrow().clone()
    }

    pub fn settings(&self) -> AgentUpdateSettings {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .settings
            .clone()
    }

    pub fn set_settings(&self, settings: AgentUpdateSettings) {
        let mut current = self.snapshot();
        let mut snapshot_changed = false;
        let auto_candidates = collect_auto_update_candidates(&settings, &current.items);
        let mut reverted_to_available = BTreeSet::new();
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.settings = settings.clone();
            // Drop pending idle entries for agents that were pinned, ignored at
            // their target version, or had automatic updates turned back off
            // (preserving explicit user-triggered PendingIdle updates).
            guard.pending_idle.retain(|agent_id, pending| {
                let suppressed = settings.is_pinned(agent_id.as_str())
                    || settings.is_version_ignored(agent_id.as_str(), &pending.target_version);
                if suppressed {
                    return false;
                }
                if pending.automatic
                    && settings.effective_mode(agent_id.as_str()) == AgentAutoUpdateMode::Off
                {
                    reverted_to_available.insert(agent_id.clone());
                    return false;
                }
                true
            });
            for (agent_id, target, target_version) in auto_candidates {
                guard
                    .pending_idle
                    .entry(agent_id)
                    .or_insert(PendingIdleUpdate {
                        target,
                        target_version,
                        idle_since: None,
                        automatic: true,
                    });
            }
        }
        let before = current.items.len();
        current.items.retain(|item| {
            !settings.is_pinned(item.agent_id.as_str())
                && !settings.is_version_ignored(item.agent_id.as_str(), &item.available_version)
        });
        if current.items.len() != before {
            snapshot_changed = true;
        }
        if !reverted_to_available.is_empty() {
            for item in &mut current.items {
                if reverted_to_available.contains(&item.agent_id)
                    && matches!(item.lifecycle, AgentUpdateItemLifecycle::PendingIdle { .. })
                {
                    item.lifecycle = AgentUpdateItemLifecycle::UpdateAvailable;
                    snapshot_changed = true;
                }
            }
        }
        if snapshot_changed {
            self.publish_snapshot(current);
        }
        if let Err(error) = write_persisted_json(&self.settings_path, &settings) {
            tracing::warn!(
                target: "vibex_desktop",
                error = %error,
                "failed to persist managed Agent update settings"
            );
        }
        self.wakeup.notify_one();
    }

    /// Hydrates `managed_installed_count` and pending `UpdateAvailable` items
    /// directly from SQLite without issuing any network requests.
    ///
    /// Called on desktop startup (so pending updates survive restarts even when
    /// `last_checked_at_ms` is still within `check_interval`) and after Undo in
    /// Settings restores `agent_overrides`.
    pub fn reconcile_all_from_db(&self) {
        let Ok(records) = self
            .agent
            .install_service()
            .list_installed_managed_records()
        else {
            return;
        };
        let settings = self.settings();
        let previous = self.snapshot();
        let managed_installed_count = u32::try_from(records.len()).unwrap_or(u32::MAX);

        let mut previous_by_id: BTreeMap<AgentId, AgentUpdateItem> = previous
            .items
            .iter()
            .cloned()
            .map(|item| (item.agent_id.clone(), item))
            .collect();
        let active_ids: BTreeSet<AgentId> = records
            .iter()
            .map(|record| record.agent_id.clone())
            .collect();

        let mut next_items = Vec::new();
        for record in records {
            let agent_id = record.agent_id;
            let prior = previous_by_id.remove(&agent_id);
            if let Some(prior_item) = prior.as_ref()
                && matches!(
                    prior_item.lifecycle,
                    AgentUpdateItemLifecycle::Updating | AgentUpdateItemLifecycle::Updated { .. }
                )
            {
                next_items.push(prior_item.clone());
                continue;
            }
            if record.state.status != AgentManagedInstallStatus::UpdateAvailable {
                self.remove_pending_idle(&agent_id);
                continue;
            }
            let Some(installed_version) = record.state.installed_version else {
                continue;
            };
            let Some(available_version) = record.state.available_version else {
                continue;
            };
            if settings.is_pinned(agent_id.as_str())
                || settings.is_version_ignored(agent_id.as_str(), &available_version)
            {
                self.remove_pending_idle(&agent_id);
                continue;
            }
            let verified_version =
                acp_agent_verified_version(agent_id.as_str()).map(str::to_string);
            let supports_rollback = distribution_supports_rollback(
                record.state.distribution_kind,
                verified_version.as_deref(),
            );
            let is_verified_target = verified_version
                .as_deref()
                .is_some_and(|verified| !version_is_newer(verified, &available_version));
            let lifecycle = match prior {
                Some(item)
                    if matches!(item.lifecycle, AgentUpdateItemLifecycle::PendingIdle { .. }) =>
                {
                    item.lifecycle
                }
                _ => AgentUpdateItemLifecycle::UpdateAvailable,
            };
            next_items.push(AgentUpdateItem {
                agent_id: agent_id.clone(),
                label: self.agent.install_service().agent_display_label(&agent_id),
                installed_version,
                available_version,
                verified_version,
                is_verified_target,
                supports_rollback,
                requires_node_24: agent_requires_node_24(&agent_id),
                lifecycle,
            });
        }
        next_items.sort_by(|left, right| left.label.cmp(&right.label));

        let auto_candidates = collect_auto_update_candidates(&settings, &next_items);
        let mut enqueued_any = false;
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .pending_idle
                .retain(|agent_id, _| active_ids.contains(agent_id));
            for (agent_id, target, target_version) in auto_candidates {
                guard.pending_idle.entry(agent_id).or_insert_with(|| {
                    enqueued_any = true;
                    PendingIdleUpdate {
                        target,
                        target_version,
                        idle_since: None,
                        automatic: true,
                    }
                });
            }
        }
        if enqueued_any {
            self.wakeup.notify_one();
        }

        if previous.managed_installed_count != managed_installed_count
            || previous.items != next_items
        {
            let mut next = previous;
            next.managed_installed_count = managed_installed_count;
            next.items = next_items;
            self.publish_snapshot(next);
        }
    }

    /// Removes completed `Updated` rows once the user dismisses the title-bar
    /// panel so the green title-bar arrow does not stay lit indefinitely.
    pub fn dismiss_completed(&self) {
        let mut snapshot = self.snapshot();
        let before = snapshot.items.len();
        snapshot
            .items
            .retain(|item| !matches!(item.lifecycle, AgentUpdateItemLifecycle::Updated { .. }));
        if snapshot.items.len() != before {
            self.publish_snapshot(snapshot);
        }
    }

    /// Starts the desktop-only background check & idle-drain loop on the given
    /// Tokio runtime handle.
    ///
    /// Calling this more than once is a no-op. Headless server, mobile, and
    /// TUI never start this loop.
    pub fn start_background_loop(
        self: &Arc<Self>,
        runtime: &tokio::runtime::Handle,
    ) -> Option<JoinHandle<()>> {
        if self.stopped.load(Ordering::Acquire) {
            return None;
        }
        if self
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let monitor = Arc::clone(self);
        Some(runtime.spawn(async move {
            monitor.run_background_loop().await;
        }))
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.wakeup.notify_waiters();
    }

    /// Runs a batch check across all usable Vibex-managed Agent installations.
    pub async fn check_all(
        &self,
        reason: AgentUpdateCheckReason,
    ) -> VibexResult<AgentUpdateSummarySnapshot> {
        let _guard = self.check_lock.lock().await;
        let from_manual_check = matches!(
            reason,
            AgentUpdateCheckReason::ManualAll | AgentUpdateCheckReason::ManualSingle
        );
        self.set_checking(true);

        let install_service = self.agent.install_service().clone();
        let records =
            tokio::task::spawn_blocking(move || install_service.list_installed_managed_records())
                .await
                .map_err(|error| {
                    VibexError::process(
                        "agent_update_list_failed",
                        format!("managed Agent list task failed: {error}"),
                    )
                })?;

        let records = match records {
            Ok(records) => records,
            Err(error) => {
                self.set_checking(false);
                return Err(error);
            }
        };

        let managed_installed_count = u32::try_from(records.len()).unwrap_or(u32::MAX);
        let now = unix_timestamp_ms();
        if records.is_empty() {
            let notice = from_manual_check
                .then(|| self.next_notice(true, Vec::new(), Vec::new(), Vec::new()));
            let snapshot = self.finalize_empty_check(now, notice);
            return Ok(snapshot);
        }

        // Refresh the shared ACP Registry index once before checking Agents in
        // parallel. If the refresh fails (for example offline), per-Agent npm /
        // PyPI / cached registry checks can still proceed cleanly.
        let _ = timeout(
            REGISTRY_REFRESH_TIMEOUT,
            self.agent.install_service().refresh_registry_cache(),
        )
        .await;

        let settings = self.settings();
        let semaphore = Arc::new(Semaphore::new(CHECK_CONCURRENCY_LIMIT));
        let mut join_set = JoinSet::new();
        for record in records {
            if settings.is_pinned(record.agent_id.as_str()) {
                continue;
            }
            let permit_sem = Arc::clone(&semaphore);
            let install_service = self.agent.install_service().clone();
            let agent_id = record.agent_id.clone();
            let fallback_installed = record.state.installed_version.clone();
            let fallback_kind = record.state.distribution_kind;
            join_set.spawn(async move {
                let Ok(_permit) = permit_sem.acquire_owned().await else {
                    return (
                        agent_id,
                        fallback_installed,
                        fallback_kind,
                        Err(VibexError::process(
                            "agent_update_semaphore_closed",
                            "managed Agent update check cancelled",
                        )),
                    );
                };
                let checked = timeout(
                    PER_AGENT_CHECK_TIMEOUT,
                    install_service.check_update_with_options(
                        agent_id.clone(),
                        false,
                        ManagedInstallTarget::Latest,
                    ),
                )
                .await
                .unwrap_or_else(|_| {
                    Err(VibexError::process(
                        "agent_update_check_timeout",
                        "Checking for a managed Agent update timed out",
                    ))
                });
                (agent_id, fallback_installed, fallback_kind, checked)
            });
        }

        let mut check_results = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            if let Ok(entry) = joined {
                check_results.push(entry);
            }
        }
        check_results.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));

        let mut items = Vec::new();
        let mut newly_available = Vec::new();
        let mut auto_updated = Vec::new();
        let mut failed = Vec::new();
        let mut any_succeeded = false;
        let mut any_failed = false;

        let mut active_agent_ids = BTreeSet::new();
        let previous_notified = self.snapshot_notified_versions();
        let mut updated_notified = previous_notified.clone();

        for (agent_id, fallback_installed, fallback_kind, checked) in check_results {
            active_agent_ids.insert(agent_id.as_str().to_string());
            let label = self.agent.install_service().agent_display_label(&agent_id);
            let state = match checked {
                Ok(state) => {
                    any_succeeded = true;
                    state
                }
                Err(error) => {
                    any_failed = true;
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %agent_id,
                        error_code = %error.code,
                        "managed Agent update check failed"
                    );
                    if from_manual_check && let Some(installed_version) = fallback_installed {
                        let verified_version =
                            acp_agent_verified_version(agent_id.as_str()).map(str::to_string);
                        let supports_rollback = distribution_supports_rollback(
                            fallback_kind,
                            verified_version.as_deref(),
                        );
                        let failed_item = AgentUpdateItem {
                            agent_id: agent_id.clone(),
                            label,
                            installed_version: installed_version.clone(),
                            available_version: installed_version,
                            verified_version,
                            is_verified_target: false,
                            supports_rollback,
                            requires_node_24: agent_requires_node_24(&agent_id),
                            lifecycle: AgentUpdateItemLifecycle::Failed {
                                code: error.code,
                                message: error.message,
                            },
                        };
                        failed.push(failed_item.clone());
                        items.push(failed_item);
                    }
                    continue;
                }
            };

            if state.status != AgentManagedInstallStatus::UpdateAvailable {
                self.remove_pending_idle(&agent_id);
                continue;
            }

            let Some(installed_version) = state.installed_version.clone() else {
                continue;
            };
            let Some(available_version) = state.available_version.clone() else {
                continue;
            };

            if settings.is_version_ignored(agent_id.as_str(), &available_version) {
                self.remove_pending_idle(&agent_id);
                continue;
            }

            let verified_version =
                acp_agent_verified_version(agent_id.as_str()).map(str::to_string);
            let supports_rollback = distribution_supports_rollback(
                state.distribution_kind,
                verified_version.as_deref(),
            );
            let is_verified_target = verified_version
                .as_deref()
                .is_some_and(|verified| !version_is_newer(verified, &available_version));
            let requires_node_24 = agent_requires_node_24(&agent_id);
            let effective_mode = settings.effective_mode(agent_id.as_str());

            if let Some((target, target_version)) = decide_auto_update_target(
                effective_mode,
                &installed_version,
                &available_version,
                verified_version.as_deref(),
                supports_rollback,
            ) {
                let target_is_verified = verified_version
                    .as_deref()
                    .is_some_and(|verified| !version_is_newer(verified, &target_version));
                let active_sessions = self.active_sessions_for_agent(&agent_id).await;
                if active_sessions > 0 {
                    self.record_pending_idle(
                        &agent_id,
                        target,
                        target_version.clone(),
                        false,
                        true,
                    );
                    items.push(AgentUpdateItem {
                        agent_id: agent_id.clone(),
                        label,
                        installed_version,
                        available_version: target_version,
                        verified_version,
                        is_verified_target: target_is_verified,
                        supports_rollback,
                        requires_node_24,
                        lifecycle: AgentUpdateItemLifecycle::PendingIdle { active_sessions },
                    });
                } else {
                    self.remove_pending_idle(&agent_id);
                    let mut item = AgentUpdateItem {
                        agent_id: agent_id.clone(),
                        label,
                        installed_version: installed_version.clone(),
                        available_version: target_version.clone(),
                        verified_version,
                        is_verified_target: target_is_verified,
                        supports_rollback,
                        requires_node_24,
                        lifecycle: AgentUpdateItemLifecycle::Updating,
                    };
                    match self.install_and_refresh_catalog(&agent_id, target).await {
                        Ok(installed_state) => {
                            let new_version =
                                installed_state.installed_version.unwrap_or(target_version);
                            item.installed_version = new_version.clone();
                            item.available_version = new_version.clone();
                            item.lifecycle = AgentUpdateItemLifecycle::Updated {
                                previous_version: installed_version,
                            };
                            updated_notified.insert(agent_id.as_str().to_string(), new_version);
                            auto_updated.push(item.clone());
                            items.push(item);
                        }
                        Err(error) => {
                            item.lifecycle = AgentUpdateItemLifecycle::Failed {
                                code: error.code,
                                message: error.message,
                            };
                            failed.push(item.clone());
                            items.push(item);
                        }
                    }
                }
            } else {
                self.remove_pending_idle(&agent_id);
                let item = AgentUpdateItem {
                    agent_id: agent_id.clone(),
                    label,
                    installed_version,
                    available_version: available_version.clone(),
                    verified_version,
                    is_verified_target,
                    supports_rollback,
                    requires_node_24,
                    lifecycle: AgentUpdateItemLifecycle::UpdateAvailable,
                };
                if should_notify_for_version(
                    &previous_notified,
                    agent_id.as_str(),
                    &available_version,
                ) {
                    updated_notified.insert(agent_id.as_str().to_string(), available_version);
                    newly_available.push(item.clone());
                }
                items.push(item);
            }
        }

        // Prune stale watermarks for agents that are no longer managed-installed.
        updated_notified.retain(|agent_id, _| active_agent_ids.contains(agent_id));
        items.sort_by(|left, right| left.label.cmp(&right.label));

        let completed_at = unix_timestamp_ms();
        let notice = if from_manual_check
            || !newly_available.is_empty()
            || !auto_updated.is_empty()
            || !failed.is_empty()
        {
            Some(self.next_notice(from_manual_check, newly_available, auto_updated, failed))
        } else {
            None
        };

        let persisted_to_write = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.persisted.last_checked_at_ms = Some(completed_at);
            guard.persisted.last_notified_versions = updated_notified;
            if !any_succeeded && any_failed {
                guard.consecutive_failures = guard.consecutive_failures.saturating_add(1);
                let backoff_idx = (guard.consecutive_failures.saturating_sub(1) as usize)
                    .min(FAILURE_BACKOFF_SECS.len() - 1);
                guard.next_retry_after_ms = Some(
                    completed_at.saturating_add(FAILURE_BACKOFF_SECS[backoff_idx] as i64 * 1_000),
                );
            } else {
                guard.consecutive_failures = 0;
                guard.next_retry_after_ms = None;
            }
            guard.persisted.clone()
        };
        self.write_persisted_state_best_effort(&persisted_to_write);

        let snapshot = AgentUpdateSummarySnapshot {
            seq: self.next_seq(),
            checking: false,
            last_checked_at_ms: Some(completed_at),
            managed_installed_count,
            items,
            last_notice: notice,
        };
        self.publish_snapshot(snapshot.clone());
        Ok(snapshot)
    }

    /// Updates a single managed Agent to its available target.
    ///
    /// If the Agent currently has an active ACP or terminal session, the update
    /// is safely queued as `PendingIdle` and applied automatically once all
    /// sessions for that Agent become idle.
    pub async fn update_agent(&self, agent_id: AgentId) -> VibexResult<AgentUpdateSummarySnapshot> {
        let active_sessions = self.active_sessions_for_agent(&agent_id).await;
        if active_sessions > 0 {
            let mut snapshot = self.snapshot();
            if let Some(item) = snapshot
                .items
                .iter_mut()
                .find(|item| item.agent_id == agent_id)
            {
                let target_version = item.available_version.clone();
                item.lifecycle = AgentUpdateItemLifecycle::PendingIdle { active_sessions };
                self.record_pending_idle(
                    &agent_id,
                    ManagedInstallTarget::Latest,
                    target_version,
                    false,
                    false,
                );
                self.publish_snapshot(snapshot.clone());
                self.wakeup.notify_one();
            }
            return Ok(snapshot);
        }
        self.execute_single_install(agent_id, ManagedInstallTarget::Latest, false)
            .await
    }

    /// Updates all managed Agents currently marked `UpdateAvailable`.
    pub async fn update_all(&self) -> VibexResult<AgentUpdateSummarySnapshot> {
        let targets: Vec<AgentId> = self
            .snapshot()
            .items
            .into_iter()
            .filter(|item| matches!(item.lifecycle, AgentUpdateItemLifecycle::UpdateAvailable))
            .map(|item| item.agent_id)
            .collect();
        let mut latest = self.snapshot();
        for agent_id in targets {
            latest = self.update_agent(agent_id).await?;
        }
        Ok(latest)
    }

    /// Rolls a managed Agent back to Vibex's verified Adapter version pin.
    pub async fn rollback_agent(
        &self,
        agent_id: AgentId,
    ) -> VibexResult<AgentUpdateSummarySnapshot> {
        let active_sessions = self.active_sessions_for_agent(&agent_id).await;
        if active_sessions > 0 {
            let mut snapshot = self.snapshot();
            if let Some(item) = snapshot
                .items
                .iter_mut()
                .find(|item| item.agent_id == agent_id)
            {
                let target_version = item
                    .verified_version
                    .clone()
                    .unwrap_or_else(|| item.available_version.clone());
                item.lifecycle = AgentUpdateItemLifecycle::PendingIdle { active_sessions };
                self.record_pending_idle(
                    &agent_id,
                    ManagedInstallTarget::Verified,
                    target_version,
                    false,
                    false,
                );
                self.publish_snapshot(snapshot.clone());
                self.wakeup.notify_one();
            }
            return Ok(snapshot);
        }
        self.execute_single_install(agent_id, ManagedInstallTarget::Verified, false)
            .await
    }

    /// Suppresses notifications and prompts for a specific version of an Agent
    /// until a newer release is published.
    pub fn skip_version(&self, agent_id: &AgentId, version: String) -> AgentUpdateSummarySnapshot {
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .settings
                .ignore_version(agent_id.as_str(), version.clone());
            guard.pending_idle.remove(agent_id);
        }
        let mut snapshot = self.snapshot();
        snapshot
            .items
            .retain(|item| !(item.agent_id == *agent_id && item.available_version == version));
        self.publish_snapshot(snapshot.clone());
        snapshot
    }

    /// Cancels a deferred `PendingIdle` update and returns the item to
    /// `UpdateAvailable`.
    pub fn cancel_pending(&self, agent_id: &AgentId) -> AgentUpdateSummarySnapshot {
        self.remove_pending_idle(agent_id);
        let mut snapshot = self.snapshot();
        if let Some(item) = snapshot
            .items
            .iter_mut()
            .find(|item| item.agent_id == *agent_id)
            && matches!(item.lifecycle, AgentUpdateItemLifecycle::PendingIdle { .. })
        {
            item.lifecycle = AgentUpdateItemLifecycle::UpdateAvailable;
        }
        self.publish_snapshot(snapshot.clone());
        snapshot
    }

    /// Reconciles an individual Agent's entry in the monitor snapshot after an
    /// out-of-band install, rollback, update check, or uninstall (for example
    /// from the Management -> Agents page).
    pub fn reconcile_agent(&self, agent_id: &AgentId) {
        let Ok(record) = self.agent.install_service().read_managed_record(agent_id) else {
            return;
        };
        let mut snapshot = self.snapshot();
        let settings = self.settings();
        match record {
            Some(record)
                if record.state.status == AgentManagedInstallStatus::UpdateAvailable
                    && record.state.installed_version.is_some()
                    && record.state.available_version.is_some() =>
            {
                let installed_version = record.state.installed_version.unwrap_or_default();
                let available_version = record.state.available_version.unwrap_or_default();
                if settings.is_pinned(agent_id.as_str())
                    || settings.is_version_ignored(agent_id.as_str(), &available_version)
                {
                    snapshot.items.retain(|item| item.agent_id != *agent_id);
                } else {
                    let verified_version =
                        acp_agent_verified_version(agent_id.as_str()).map(str::to_string);
                    let supports_rollback = distribution_supports_rollback(
                        record.state.distribution_kind,
                        verified_version.as_deref(),
                    );
                    let is_verified_target = verified_version
                        .as_deref()
                        .is_some_and(|verified| !version_is_newer(verified, &available_version));
                    let updated_item = AgentUpdateItem {
                        agent_id: agent_id.clone(),
                        label: self.agent.install_service().agent_display_label(agent_id),
                        installed_version,
                        available_version,
                        verified_version,
                        is_verified_target,
                        supports_rollback,
                        requires_node_24: agent_requires_node_24(agent_id),
                        lifecycle: AgentUpdateItemLifecycle::UpdateAvailable,
                    };
                    if let Some(existing) = snapshot
                        .items
                        .iter_mut()
                        .find(|item| item.agent_id == *agent_id)
                    {
                        *existing = updated_item;
                    } else {
                        snapshot.items.push(updated_item);
                        snapshot
                            .items
                            .sort_by(|left, right| left.label.cmp(&right.label));
                    }
                }
            }
            _ => {
                self.remove_pending_idle(agent_id);
                snapshot.items.retain(|item| item.agent_id != *agent_id);
            }
        }
        if let Ok(records) = self
            .agent
            .install_service()
            .list_installed_managed_records()
        {
            snapshot.managed_installed_count = u32::try_from(records.len()).unwrap_or(u32::MAX);
        }
        self.publish_snapshot(snapshot);
    }

    async fn execute_single_install(
        &self,
        agent_id: AgentId,
        target: ManagedInstallTarget,
        is_automatic: bool,
    ) -> VibexResult<AgentUpdateSummarySnapshot> {
        let previous_version = self
            .snapshot()
            .items
            .iter()
            .find(|item| item.agent_id == agent_id)
            .map(|item| item.installed_version.clone())
            .or_else(|| {
                self.agent
                    .install_service()
                    .read_managed_record(&agent_id)
                    .ok()
                    .flatten()
                    .and_then(|record| record.state.installed_version)
            })
            .unwrap_or_default();

        self.set_item_lifecycle(&agent_id, AgentUpdateItemLifecycle::Updating);
        let outcome = self.install_and_refresh_catalog(&agent_id, target).await;
        self.remove_pending_idle(&agent_id);

        let mut snapshot = self.snapshot();
        match outcome {
            Ok(state) => {
                let new_version = state
                    .installed_version
                    .clone()
                    .unwrap_or_else(|| previous_version.clone());
                let verified_version =
                    acp_agent_verified_version(agent_id.as_str()).map(str::to_string);
                let supports_rollback = distribution_supports_rollback(
                    state.distribution_kind,
                    verified_version.as_deref(),
                );
                let is_verified_target = verified_version
                    .as_deref()
                    .is_some_and(|verified| !version_is_newer(verified, &new_version));
                let updated_item = if let Some(existing) = snapshot
                    .items
                    .iter_mut()
                    .find(|item| item.agent_id == agent_id)
                {
                    existing.installed_version = new_version.clone();
                    existing.available_version = new_version.clone();
                    existing.verified_version = verified_version;
                    existing.is_verified_target = is_verified_target;
                    existing.supports_rollback = supports_rollback;
                    existing.lifecycle = AgentUpdateItemLifecycle::Updated {
                        previous_version: previous_version.clone(),
                    };
                    existing.clone()
                } else {
                    let item = AgentUpdateItem {
                        agent_id: agent_id.clone(),
                        label: self.agent.install_service().agent_display_label(&agent_id),
                        installed_version: new_version.clone(),
                        available_version: new_version.clone(),
                        verified_version,
                        is_verified_target,
                        supports_rollback,
                        requires_node_24: agent_requires_node_24(&agent_id),
                        lifecycle: AgentUpdateItemLifecycle::Updated {
                            previous_version: previous_version.clone(),
                        },
                    };
                    snapshot.items.push(item.clone());
                    item
                };
                self.record_notified_version(agent_id.as_str(), new_version);
                if is_automatic {
                    snapshot.last_notice =
                        Some(self.next_notice(false, Vec::new(), vec![updated_item], Vec::new()));
                }
                self.publish_snapshot(snapshot.clone());
                Ok(snapshot)
            }
            Err(error) => {
                let failed_lifecycle = AgentUpdateItemLifecycle::Failed {
                    code: error.code.clone(),
                    message: error.message.clone(),
                };
                let failed_item = if let Some(existing) = snapshot
                    .items
                    .iter_mut()
                    .find(|item| item.agent_id == agent_id)
                {
                    existing.lifecycle = failed_lifecycle;
                    Some(existing.clone())
                } else {
                    None
                };
                if let Some(item) = failed_item {
                    snapshot.last_notice =
                        Some(self.next_notice(false, Vec::new(), Vec::new(), vec![item]));
                }
                self.publish_snapshot(snapshot);
                Err(error)
            }
        }
    }

    async fn install_and_refresh_catalog(
        &self,
        agent_id: &AgentId,
        target: ManagedInstallTarget,
    ) -> VibexResult<AgentManagedInstallState> {
        let state = self
            .agent
            .install_service()
            .install_target(agent_id.clone(), target)
            .await?;
        self.agent.refresh_agent_model_catalog(agent_id).await;
        Ok(state)
    }

    async fn run_background_loop(self: Arc<Self>) {
        // Initial startup delay so we never contend with workspace recovery or
        // Vibex self-update checks (30s).
        if self.sleep_interruptible(STARTUP_CHECK_DELAY).await {
            return;
        }
        let mut startup_done = false;

        loop {
            if self.stopped.load(Ordering::Acquire) {
                return;
            }

            // 1. Drain any pending-idle deferred updates when their Agent has
            //    been completely idle for the settle window.
            self.process_pending_idle_updates().await;

            if self.stopped.load(Ordering::Acquire) {
                return;
            }

            // 2. Check whether a startup or scheduled check is due now.
            let should_check = self.should_run_scheduled_check(startup_done, unix_timestamp_ms());
            if let Some(reason) = should_check {
                startup_done = true;
                if let Err(error) = self.check_all(reason).await {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "scheduled managed Agent update check failed"
                    );
                }
            } else {
                startup_done = true;
            }

            let wait = self.compute_next_wakeup_duration(unix_timestamp_ms());
            if self.sleep_interruptible(wait).await {
                return;
            }
        }
    }

    async fn process_pending_idle_updates(&self) {
        let pending_entries: Vec<(AgentId, PendingIdleUpdate)> = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .pending_idle
                .iter()
                .map(|(id, entry)| (id.clone(), entry.clone()))
                .collect()
        };

        for (agent_id, entry) in pending_entries {
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            let active_sessions = self.active_sessions_for_agent(&agent_id).await;
            if active_sessions > 0 {
                self.record_pending_idle(
                    &agent_id,
                    entry.target,
                    entry.target_version,
                    false,
                    entry.automatic,
                );
                self.set_item_lifecycle(
                    &agent_id,
                    AgentUpdateItemLifecycle::PendingIdle { active_sessions },
                );
                continue;
            }

            match entry.idle_since {
                None => {
                    self.record_pending_idle(
                        &agent_id,
                        entry.target,
                        entry.target_version,
                        true,
                        entry.automatic,
                    );
                }
                Some(since) if since.elapsed() < PENDING_IDLE_SETTLE_WINDOW => {}
                Some(_) => {
                    let _guard = self.check_lock.lock().await;
                    // Re-verify right before mutating files on disk.
                    let recheck_active = self.active_sessions_for_agent(&agent_id).await;
                    if recheck_active > 0 {
                        self.record_pending_idle(
                            &agent_id,
                            entry.target,
                            entry.target_version,
                            false,
                            entry.automatic,
                        );
                        self.set_item_lifecycle(
                            &agent_id,
                            AgentUpdateItemLifecycle::PendingIdle {
                                active_sessions: recheck_active,
                            },
                        );
                        continue;
                    }
                    let _ = self
                        .execute_single_install(agent_id, entry.target, entry.automatic)
                        .await;
                }
            }
        }
    }

    fn should_run_scheduled_check(
        &self,
        startup_done: bool,
        now_ms: i64,
    ) -> Option<AgentUpdateCheckReason> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !guard.settings.auto_check_enabled {
            return None;
        }
        if let Some(retry_after) = guard.next_retry_after_ms
            && now_ms < retry_after
        {
            return None;
        }
        let interval_ms = guard.settings.check_interval.duration_secs() as i64 * 1_000;
        let due = match guard.persisted.last_checked_at_ms {
            None => true,
            Some(last_checked) => now_ms.saturating_sub(last_checked) >= interval_ms,
        };
        if !due {
            return None;
        }
        Some(if startup_done {
            AgentUpdateCheckReason::Scheduled
        } else {
            AgentUpdateCheckReason::Startup
        })
    }

    fn compute_next_wakeup_duration(&self, now_ms: i64) -> Duration {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !guard.pending_idle.is_empty() {
            let has_settling = guard
                .pending_idle
                .values()
                .any(|entry| entry.idle_since.is_some());
            return if has_settling {
                PENDING_IDLE_SETTLE_WINDOW
            } else {
                PENDING_IDLE_POLL_INTERVAL
            };
        }
        if !guard.settings.auto_check_enabled {
            // Sleep quietly until settings change or shutdown wakes us.
            return Duration::from_secs(24 * 60 * 60);
        }
        if let Some(retry_after) = guard.next_retry_after_ms {
            let remaining_ms = retry_after.saturating_sub(now_ms).max(1_000) as u64;
            return Duration::from_millis(remaining_ms);
        }
        let interval_ms = guard.settings.check_interval.duration_secs() as i64 * 1_000;
        match guard.persisted.last_checked_at_ms {
            None => Duration::from_secs(1),
            Some(last_checked) => {
                let target_ms = last_checked.saturating_add(interval_ms);
                let remaining_ms = target_ms.saturating_sub(now_ms).max(1_000) as u64;
                Duration::from_millis(remaining_ms)
            }
        }
    }

    /// Sleeps for `duration` or until `wakeup` fires. Returns `true` if the
    /// monitor is shutting down.
    async fn sleep_interruptible(&self, duration: Duration) -> bool {
        let notified = self.wakeup.notified();
        tokio::pin!(notified);
        // Register the waiter before checking `stopped` so a concurrent
        // `shutdown()` (`stopped = true` + `notify_waiters()`) can never lose
        // its wakeup between the check and entering `select!`.
        notified.as_mut().enable();
        if self.stopped.load(Ordering::SeqCst) {
            return true;
        }
        tokio::select! {
            _ = tokio::time::sleep(duration) => {},
            _ = &mut notified => {},
        }
        self.stopped.load(Ordering::SeqCst)
    }

    async fn active_sessions_for_agent(&self, agent_id: &AgentId) -> u32 {
        let sessions = match self.agent.manager().list_sessions(false).await {
            Ok(sessions) => sessions,
            Err(error) => {
                tracing::warn!(
                    target: "vibex_desktop",
                    agent_id = %agent_id,
                    error_code = %error.code,
                    "active session check failed; conservatively deferring managed Agent update"
                );
                return 1;
            }
        };
        let launcher = self.agent.manager().session_terminal_launcher();
        count_active_sessions_for_agent(agent_id, &sessions, |terminal_id| {
            launcher
                .as_ref()
                .is_some_and(|launcher| launcher.is_running(terminal_id))
        })
    }

    fn record_pending_idle(
        &self,
        agent_id: &AgentId,
        target: ManagedInstallTarget,
        target_version: String,
        mark_idle_now: bool,
        automatic: bool,
    ) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let idle_since = if mark_idle_now {
            guard
                .pending_idle
                .get(agent_id)
                .and_then(|existing| existing.idle_since)
                .or_else(|| Some(Instant::now()))
        } else {
            None
        };
        guard.pending_idle.insert(
            agent_id.clone(),
            PendingIdleUpdate {
                target,
                target_version,
                idle_since,
                automatic,
            },
        );
    }

    fn remove_pending_idle(&self, agent_id: &AgentId) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending_idle
            .remove(agent_id);
    }

    fn snapshot_notified_versions(&self) -> BTreeMap<String, String> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .persisted
            .last_notified_versions
            .clone()
    }

    fn record_notified_version(&self, agent_id: &str, version: String) {
        let persisted = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .persisted
                .last_notified_versions
                .insert(agent_id.to_string(), version);
            guard.persisted.clone()
        };
        self.write_persisted_state_best_effort(&persisted);
    }

    fn set_checking(&self, checking: bool) {
        let mut snapshot = self.snapshot();
        snapshot.checking = checking;
        self.publish_snapshot(snapshot);
    }

    fn set_item_lifecycle(&self, agent_id: &AgentId, lifecycle: AgentUpdateItemLifecycle) {
        let mut snapshot = self.snapshot();
        if let Some(item) = snapshot
            .items
            .iter_mut()
            .find(|item| item.agent_id == *agent_id)
        {
            item.lifecycle = lifecycle;
            self.publish_snapshot(snapshot);
        }
    }

    fn finalize_empty_check(
        &self,
        now_ms: i64,
        notice: Option<AgentUpdateBatchNotice>,
    ) -> AgentUpdateSummarySnapshot {
        let persisted = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.pending_idle.clear();
            guard.persisted.last_checked_at_ms = Some(now_ms);
            guard.persisted.last_notified_versions.clear();
            guard.consecutive_failures = 0;
            guard.next_retry_after_ms = None;
            guard.persisted.clone()
        };
        self.write_persisted_state_best_effort(&persisted);
        let snapshot = AgentUpdateSummarySnapshot {
            seq: self.next_seq(),
            checking: false,
            last_checked_at_ms: Some(now_ms),
            managed_installed_count: 0,
            items: Vec::new(),
            last_notice: notice,
        };
        self.publish_snapshot(snapshot.clone());
        snapshot
    }

    fn next_notice(
        &self,
        from_manual_check: bool,
        newly_available: Vec<AgentUpdateItem>,
        auto_updated: Vec<AgentUpdateItem>,
        failed: Vec<AgentUpdateItem>,
    ) -> AgentUpdateBatchNotice {
        let notice_seq = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.notice_seq = guard.notice_seq.saturating_add(1);
            guard.notice_seq
        };
        AgentUpdateBatchNotice {
            notice_seq,
            from_manual_check,
            newly_available,
            auto_updated,
            failed,
        }
    }

    fn next_seq(&self) -> u64 {
        self.snapshot_seq.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn publish_snapshot(&self, mut snapshot: AgentUpdateSummarySnapshot) {
        snapshot.seq = self.next_seq();
        let _ = self.snapshot_tx.send(snapshot);
    }

    fn write_persisted_state_best_effort(&self, state: &PersistedAgentUpdateState) {
        if let Err(error) = write_persisted_state(&self.state_path, state) {
            tracing::warn!(
                target: "vibex_desktop",
                error = %error,
                "failed to persist managed Agent update watermark state"
            );
        }
    }
}

fn collect_auto_update_candidates(
    settings: &AgentUpdateSettings,
    items: &[AgentUpdateItem],
) -> Vec<(AgentId, ManagedInstallTarget, String)> {
    let mut out = Vec::new();
    for item in items {
        if !matches!(item.lifecycle, AgentUpdateItemLifecycle::UpdateAvailable) {
            continue;
        }
        if settings.is_pinned(item.agent_id.as_str())
            || settings.is_version_ignored(item.agent_id.as_str(), &item.available_version)
        {
            continue;
        }
        let mode = settings.effective_mode(item.agent_id.as_str());
        if let Some((target, target_version)) = decide_auto_update_target(
            mode,
            &item.installed_version,
            &item.available_version,
            item.verified_version.as_deref(),
            item.supports_rollback,
        ) {
            out.push((item.agent_id.clone(), target, target_version));
        }
    }
    out
}

fn distribution_supports_rollback(
    kind: Option<AgentManagedDistributionKind>,
    verified_version: Option<&str>,
) -> bool {
    verified_version.is_some()
        && matches!(
            kind,
            Some(AgentManagedDistributionKind::Npm | AgentManagedDistributionKind::Uvx)
        )
}

fn decide_auto_update_target(
    mode: AgentAutoUpdateMode,
    installed_version: &str,
    available_version: &str,
    verified_version: Option<&str>,
    supports_rollback: bool,
) -> Option<(ManagedInstallTarget, String)> {
    match mode {
        AgentAutoUpdateMode::Off => None,
        AgentAutoUpdateMode::Latest => {
            Some((ManagedInstallTarget::Latest, available_version.to_string()))
        }
        AgentAutoUpdateMode::VerifiedOnly => {
            let verified = verified_version?;
            if !version_is_newer(installed_version, verified) {
                return None;
            }
            if available_version == verified {
                Some((ManagedInstallTarget::Latest, verified.to_string()))
            } else if supports_rollback {
                Some((ManagedInstallTarget::Verified, verified.to_string()))
            } else {
                None
            }
        }
    }
}

fn should_notify_for_version(
    previous_notified: &BTreeMap<String, String>,
    agent_id: &str,
    available_version: &str,
) -> bool {
    previous_notified.get(agent_id).map(String::as_str) != Some(available_version)
}

fn count_active_sessions_for_agent(
    agent_id: &AgentId,
    sessions: &[AgentSession],
    is_terminal_running: impl Fn(&TerminalId) -> bool,
) -> u32 {
    let mut active = 0u32;
    for session in sessions {
        if session.agent_id != *agent_id {
            continue;
        }
        if session.archived_at_ms.is_some() || session.deleted_at_ms.is_some() {
            continue;
        }
        let acp_active = matches!(
            session.state,
            AgentSessionState::Initializing
                | AgentSessionState::Running
                | AgentSessionState::NeedsInput
        );
        let terminal_active = session.transport.is_terminal()
            && session
                .terminal
                .as_ref()
                .and_then(|facts| facts.terminal_id.as_ref())
                .is_some_and(&is_terminal_running);
        if acp_active || terminal_active {
            active = active.saturating_add(1);
        }
    }
    active
}

const MAX_AGENT_UPDATE_STATE_BYTES: usize = 512 * 1024;

fn read_persisted_state(path: &Path) -> Option<PersistedAgentUpdateState> {
    let bytes =
        crate::bounded_fs::read_regular_file_nofollow_bounded(path, MAX_AGENT_UPDATE_STATE_BYTES)
            .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn read_persisted_settings(path: &Path) -> Option<AgentUpdateSettings> {
    let bytes =
        crate::bounded_fs::read_regular_file_nofollow_bounded(path, MAX_AGENT_UPDATE_STATE_BYTES)
            .ok()?;
    serde_json::from_slice(&bytes).ok()
}

static AGENT_UPDATE_STATE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_private_state_temp(path: &Path) -> std::io::Result<(PathBuf, File)> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "agent update state path must include a file name",
            )
        })?;
    let pid = std::process::id();

    for _ in 0..64 {
        let seq = AGENT_UPDATE_STATE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary agent update state file",
    ))
}

fn rename_state_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_persisted_state(path: &Path, state: &PersistedAgentUpdateState) -> std::io::Result<()> {
    write_persisted_json(path, state)
}

fn write_persisted_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let (tmp_path, mut file) = create_unique_private_state_temp(path)?;
    let write_result = file.write_all(&payload).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_state_file_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, ProjectId, SessionToolSettings, SessionTransport, TerminalSessionFacts,
        VibexSessionId, WorkspaceId, WorkspaceMode,
    };

    fn sample_session(
        id: &str,
        agent_id: &str,
        state: AgentSessionState,
        transport: SessionTransport,
        terminal_id: Option<&str>,
    ) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(id).expect("valid session id"),
            title: "Test".to_string(),
            project_id: ProjectId::parse("project_1").expect("valid project id"),
            workspace_id: WorkspaceId::parse("workspace_1").expect("valid workspace id"),
            workspace_root: "/tmp/ws".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse(agent_id).expect("valid agent id"),
            state,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 1,
            last_message_at_ms: 1,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: SessionToolSettings::default(),
            transport,
            terminal: terminal_id.map(|tid| {
                Box::new(TerminalSessionFacts {
                    terminal_id: Some(TerminalId::parse(tid).expect("valid terminal id")),
                    ..TerminalSessionFacts::default()
                })
            }),
        }
    }

    #[test]
    fn active_session_guard_counts_running_acp_and_live_terminal_sessions_only() {
        let codex = AgentId::parse("codex").unwrap();
        let running_pty = TerminalId::parse("terminal_live").unwrap();

        let mut archived = sample_session(
            "session_archived",
            "codex",
            AgentSessionState::Running,
            SessionTransport::Acp,
            None,
        );
        archived.archived_at_ms = Some(100);

        let sessions = vec![
            sample_session(
                "session_running",
                "codex",
                AgentSessionState::Running,
                SessionTransport::Acp,
                None,
            ),
            sample_session(
                "session_needs_input",
                "codex",
                AgentSessionState::NeedsInput,
                SessionTransport::Acp,
                None,
            ),
            sample_session(
                "session_idle",
                "codex",
                AgentSessionState::Idle,
                SessionTransport::Acp,
                None,
            ),
            sample_session(
                "session_other_agent",
                "claude",
                AgentSessionState::Running,
                SessionTransport::Acp,
                None,
            ),
            sample_session(
                "session_term_live",
                "codex",
                AgentSessionState::Idle,
                SessionTransport::Terminal,
                Some("terminal_live"),
            ),
            sample_session(
                "session_term_ended",
                "codex",
                AgentSessionState::Idle,
                SessionTransport::Terminal,
                Some("terminal_ended"),
            ),
            archived,
        ];

        let active = count_active_sessions_for_agent(&codex, &sessions, |tid| *tid == running_pty);
        assert_eq!(active, 3);
    }

    #[test]
    fn auto_update_target_respects_off_verified_only_and_latest_modes() {
        assert_eq!(
            decide_auto_update_target(
                AgentAutoUpdateMode::Off,
                "0.10.0",
                "0.11.0",
                Some("0.11.0"),
                true,
            ),
            None
        );

        assert_eq!(
            decide_auto_update_target(
                AgentAutoUpdateMode::VerifiedOnly,
                "0.10.0",
                "0.11.0",
                Some("0.11.0"),
                false,
            ),
            Some((ManagedInstallTarget::Latest, "0.11.0".to_string()))
        );

        // Upstream moved ahead of Vibex verified pin: npm/uvx upgrades to the
        // verified pin; binary distribution stays notify-only.
        assert_eq!(
            decide_auto_update_target(
                AgentAutoUpdateMode::VerifiedOnly,
                "0.10.0",
                "0.12.0",
                Some("0.11.0"),
                true,
            ),
            Some((ManagedInstallTarget::Verified, "0.11.0".to_string()))
        );
        assert_eq!(
            decide_auto_update_target(
                AgentAutoUpdateMode::VerifiedOnly,
                "0.10.0",
                "0.12.0",
                Some("0.11.0"),
                false,
            ),
            None
        );

        // Already at verified pin -> VerifiedOnly does not auto-upgrade to unverified 0.12.0.
        assert_eq!(
            decide_auto_update_target(
                AgentAutoUpdateMode::VerifiedOnly,
                "0.11.0",
                "0.12.0",
                Some("0.11.0"),
                true,
            ),
            None
        );

        // Latest mode upgrades straight to upstream 0.12.0.
        assert_eq!(
            decide_auto_update_target(
                AgentAutoUpdateMode::Latest,
                "0.11.0",
                "0.12.0",
                Some("0.11.0"),
                true,
            ),
            Some((ManagedInstallTarget::Latest, "0.12.0".to_string()))
        );
    }

    #[test]
    fn notification_deduplication_and_state_file_roundtrip() {
        let mut notified = BTreeMap::new();
        assert!(should_notify_for_version(&notified, "claude", "0.118.1"));
        notified.insert("claude".to_string(), "0.118.1".to_string());
        assert!(!should_notify_for_version(&notified, "claude", "0.118.1"));
        assert!(should_notify_for_version(&notified, "claude", "0.119.0"));

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let state_path = temp_dir.path().join(AGENT_UPDATE_STATE_FILE);
        let state = PersistedAgentUpdateState {
            last_checked_at_ms: Some(1_700_000_000_000),
            last_notified_versions: notified,
        };
        write_persisted_state(&state_path, &state).expect("write persisted state");
        let loaded = read_persisted_state(&state_path).expect("read persisted state");
        assert_eq!(loaded, state);
    }

    fn state_tmp_entries(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .expect("read state dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".tmp."))
            })
            .collect()
    }

    #[test]
    fn write_persisted_state_enforces_0600_and_cleans_up_temp_on_rename_failure() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let state_path = temp_dir.path().join(AGENT_UPDATE_STATE_FILE);
        let state = PersistedAgentUpdateState {
            last_checked_at_ms: Some(1_700_000_000_123),
            last_notified_versions: BTreeMap::from([("codex".to_string(), "0.2.0".to_string())]),
        };

        write_persisted_state(&state_path, &state).expect("write persisted state");
        assert_eq!(read_persisted_state(&state_path), Some(state.clone()));
        assert!(
            state_tmp_entries(temp_dir.path()).is_empty(),
            "successful write must leave no sibling .tmp. files"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&state_path)
                .expect("state metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "persisted state file must be 0600");
        }

        // Rename onto an existing directory fails; sibling .tmp. file must be cleaned up.
        let blocked_dir = temp_dir.path().join("blocked-state.json");
        fs::create_dir_all(&blocked_dir).expect("create blocking dir");
        let err = write_persisted_state(&blocked_dir, &state)
            .expect_err("rename over directory must fail");
        assert_ne!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(
            state_tmp_entries(temp_dir.path()).is_empty(),
            "failed rename must clean up sibling .tmp. file"
        );

        let invalid =
            write_persisted_state(Path::new(""), &state).expect_err("empty path must be rejected");
        assert_eq!(invalid.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by write_persisted_state_supports_bare_relative_filename"]
    fn write_persisted_state_bare_relative_helper() {
        if std::env::var_os("VIBEX_AGENT_UPDATE_BARE_RELATIVE_TEST").is_none() {
            return;
        }
        let path = Path::new(AGENT_UPDATE_STATE_FILE);
        assert_eq!(path.parent(), Some(Path::new("")));
        let state = PersistedAgentUpdateState {
            last_checked_at_ms: Some(1_700_000_000_456),
            last_notified_versions: BTreeMap::from([("claude".to_string(), "1.2.3".to_string())]),
        };
        write_persisted_state(path, &state).expect("bare relative filename write must succeed");
    }

    #[test]
    fn write_persisted_state_supports_bare_relative_filename() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(temp_dir.path())
            .args([
                "--exact",
                "agent_update::tests::write_persisted_state_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_AGENT_UPDATE_BARE_RELATIVE_TEST", "1")
            .output()
            .expect("run bare relative helper");
        assert!(
            output.status.success(),
            "bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let written_path = temp_dir.path().join(AGENT_UPDATE_STATE_FILE);
        assert_eq!(
            read_persisted_state(&written_path),
            Some(PersistedAgentUpdateState {
                last_checked_at_ms: Some(1_700_000_000_456),
                last_notified_versions: BTreeMap::from([(
                    "claude".to_string(),
                    "1.2.3".to_string(),
                )]),
            })
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&written_path)
                .expect("bare relative state metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "bare relative state file must be 0600");
        }
        assert!(
            state_tmp_entries(temp_dir.path()).is_empty(),
            "bare relative write must leave no sibling .tmp. files"
        );
    }

    #[test]
    fn switching_policy_collects_already_discovered_auto_update_candidates() {
        let items = vec![
            AgentUpdateItem {
                agent_id: AgentId::parse("claude").unwrap(),
                label: "Claude Code".to_string(),
                installed_version: "0.10.0".to_string(),
                available_version: "0.12.0".to_string(),
                verified_version: Some("0.11.0".to_string()),
                is_verified_target: false,
                supports_rollback: true,
                requires_node_24: false,
                lifecycle: AgentUpdateItemLifecycle::UpdateAvailable,
            },
            AgentUpdateItem {
                agent_id: AgentId::parse("codex").unwrap(),
                label: "Codex".to_string(),
                installed_version: "0.11.0".to_string(),
                available_version: "0.12.0".to_string(),
                verified_version: Some("0.11.0".to_string()),
                is_verified_target: false,
                supports_rollback: true,
                requires_node_24: false,
                lifecycle: AgentUpdateItemLifecycle::UpdateAvailable,
            },
            AgentUpdateItem {
                agent_id: AgentId::parse("qwen-code").unwrap(),
                label: "Qwen Code".to_string(),
                installed_version: "0.30.0".to_string(),
                available_version: "0.31.0".to_string(),
                verified_version: Some("0.31.0".to_string()),
                is_verified_target: true,
                supports_rollback: true,
                requires_node_24: false,
                lifecycle: AgentUpdateItemLifecycle::Updated {
                    previous_version: "0.29.0".to_string(),
                },
            },
        ];

        // Default Off mode produces no automatic candidates.
        let mut settings = AgentUpdateSettings::default();
        assert!(collect_auto_update_candidates(&settings, &items).is_empty());

        // VerifiedOnly enqueues claude -> 0.11.0 (verified), skips codex (already at verified 0.11.0),
        // and skips already-Updated qwen-code.
        settings.auto_update_mode = AgentAutoUpdateMode::VerifiedOnly;
        assert_eq!(
            collect_auto_update_candidates(&settings, &items),
            vec![(
                AgentId::parse("claude").unwrap(),
                ManagedInstallTarget::Verified,
                "0.11.0".to_string(),
            )]
        );

        // Pinning claude excludes it even under Latest mode, while codex gets Latest.
        settings.auto_update_mode = AgentAutoUpdateMode::Latest;
        settings.agent_overrides.insert(
            "claude".to_string(),
            vibex_core::AgentPerAgentUpdatePolicy {
                mode_override: None,
                pinned: true,
                ignored_version: None,
            },
        );
        assert_eq!(
            collect_auto_update_candidates(&settings, &items),
            vec![(
                AgentId::parse("codex").unwrap(),
                ManagedInstallTarget::Latest,
                "0.12.0".to_string(),
            )]
        );
    }

    #[test]
    fn start_background_loop_succeeds_from_non_tokio_thread_with_explicit_handle() {
        use crate::DesktopRuntimeFacade as _;

        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("build tokio runtime");
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let runtime = tokio_rt
            .block_on(crate::DesktopRuntime::start(
                crate::DesktopRuntimeConfig::isolated_test(temp_dir.path()),
            ))
            .expect("start desktop runtime");
        let monitor = runtime.agent_updates();

        // Simulate GPUI's main thread, which does not have a Tokio runtime entered.
        assert!(tokio::runtime::Handle::try_current().is_err());
        monitor.set_settings(AgentUpdateSettings::default());
        monitor.reconcile_all_from_db();

        let handle = monitor
            .start_background_loop(tokio_rt.handle())
            .expect("first background loop start should spawn on handle");
        assert!(
            monitor.start_background_loop(tokio_rt.handle()).is_none(),
            "second background loop start must be a no-op"
        );

        monitor.shutdown();
        tokio_rt
            .block_on(async { timeout(Duration::from_secs(2), handle).await })
            .expect("background loop should stop promptly on shutdown")
            .expect("background loop task should not panic");
        assert!(
            monitor.start_background_loop(tokio_rt.handle()).is_none(),
            "background loop must not start after shutdown"
        );

        tokio_rt
            .block_on(runtime.shutdown())
            .expect("shutdown desktop runtime");
    }

    #[test]
    fn read_persisted_state_rejects_symlinks_directories_and_oversize_files() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let path = temp_dir.path().join(AGENT_UPDATE_STATE_FILE);

        // Directory rejected.
        fs::create_dir_all(&path).unwrap();
        assert!(read_persisted_state(&path).is_none());
        fs::remove_dir_all(&path).unwrap();

        // Oversize file (> MAX_AGENT_UPDATE_STATE_BYTES) rejected.
        let mut huge = String::from(r#"{"lastCheckedAtMs":123,"lastNotifiedVersions":{}}"#);
        huge.push_str(&" ".repeat(MAX_AGENT_UPDATE_STATE_BYTES + 16));
        fs::write(&path, huge).unwrap();
        assert!(read_persisted_state(&path).is_none());
        fs::remove_file(&path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let external = temp_dir.path().join("external-state.json");
            fs::write(
                &external,
                r#"{"lastCheckedAtMs":999,"lastNotifiedVersions":{}}"#,
            )
            .unwrap();
            symlink(&external, &path).unwrap();
            assert!(
                read_persisted_state(&path).is_none(),
                "symlinked agent update state must be rejected via O_NOFOLLOW"
            );
        }
    }

    #[tokio::test]
    async fn agent_update_monitor_recovers_from_poisoned_inner_mutex() {
        use crate::DesktopRuntimeFacade as _;

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let runtime = crate::DesktopRuntime::start(crate::DesktopRuntimeConfig::isolated_test(
            temp_dir.path(),
        ))
        .await
        .expect("start desktop runtime");
        let monitor = runtime.agent_updates();

        let _ = std::thread::spawn({
            let monitor = Arc::clone(&monitor);
            move || {
                let mut guard = monitor.inner.lock().unwrap();
                guard.notice_seq = 7;
                panic!("intentional agent_update inner poison");
            }
        })
        .join();
        assert!(monitor.inner.is_poisoned());

        let mut next_settings = monitor.settings();
        next_settings.auto_check_enabled = false;
        monitor.set_settings(next_settings.clone());
        assert!(!monitor.settings().auto_check_enabled);

        let codex = AgentId::parse("codex").unwrap();
        monitor.skip_version(&codex, "9.9.9".to_string());
        assert!(monitor.settings().is_version_ignored("codex", "9.9.9"));

        let notice = monitor.next_notice(true, Vec::new(), Vec::new(), Vec::new());
        assert_eq!(notice.notice_seq, 8);
        assert!(monitor.should_run_scheduled_check(true, 1_000).is_none());
        assert_eq!(
            monitor.compute_next_wakeup_duration(1_000),
            Duration::from_secs(24 * 60 * 60)
        );

        runtime.shutdown().await.expect("shutdown desktop runtime");
    }
}
