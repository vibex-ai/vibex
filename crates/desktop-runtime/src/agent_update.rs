//! Desktop-only managed Agent update monitor, Active-Session Guard, and
//! notification deduplication state.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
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
        let persisted = read_persisted_state(&state_path).unwrap_or_default();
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
            agent,
            inner: Mutex::new(MonitorRuntimeState {
                settings: AgentUpdateSettings::default(),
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
            .map(|guard| guard.settings.clone())
            .unwrap_or_default()
    }

    pub fn set_settings(&self, settings: AgentUpdateSettings) {
        let mut current = self.snapshot();
        let mut pruned_items = false;
        if let Ok(mut guard) = self.inner.lock() {
            guard.settings = settings.clone();
            // Drop any pending idle entries for agents that were pinned,
            // ignored at their target version, or switched back to Off.
            guard.pending_idle.retain(|agent_id, pending| {
                !settings.is_pinned(agent_id.as_str())
                    && !settings.is_version_ignored(agent_id.as_str(), &pending.target_version)
            });
        }
        let before = current.items.len();
        current.items.retain(|item| {
            !settings.is_pinned(item.agent_id.as_str())
                && !settings.is_version_ignored(item.agent_id.as_str(), &item.available_version)
        });
        if current.items.len() != before {
            pruned_items = true;
        }
        if pruned_items {
            self.publish_snapshot(current);
        }
        self.wakeup.notify_one();
    }

    /// Starts the desktop-only background check & idle-drain loop.
    ///
    /// Calling this more than once is a no-op. Headless server, mobile, and
    /// TUI never start this loop.
    pub fn start_background_loop(self: &Arc<Self>) -> Option<JoinHandle<()>> {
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
        Some(tokio::spawn(async move {
            monitor.run_background_loop().await;
        }))
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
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
                    self.record_pending_idle(&agent_id, target, target_version.clone(), false);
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

        let persisted_to_write = if let Ok(mut guard) = self.inner.lock() {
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
            Some(guard.persisted.clone())
        } else {
            None
        };
        if let Some(persisted) = persisted_to_write {
            self.write_persisted_state_best_effort(&persisted);
        }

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
        if let Ok(mut guard) = self.inner.lock() {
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
        let pending_entries: Vec<(AgentId, PendingIdleUpdate)> = self
            .inner
            .lock()
            .map(|guard| {
                guard
                    .pending_idle
                    .iter()
                    .map(|(id, entry)| (id.clone(), entry.clone()))
                    .collect()
            })
            .unwrap_or_default();

        for (agent_id, entry) in pending_entries {
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            let active_sessions = self.active_sessions_for_agent(&agent_id).await;
            if active_sessions > 0 {
                self.record_pending_idle(&agent_id, entry.target, entry.target_version, false);
                self.set_item_lifecycle(
                    &agent_id,
                    AgentUpdateItemLifecycle::PendingIdle { active_sessions },
                );
                continue;
            }

            match entry.idle_since {
                None => {
                    self.record_pending_idle(&agent_id, entry.target, entry.target_version, true);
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
                        .execute_single_install(agent_id, entry.target, true)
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
        let guard = self.inner.lock().ok()?;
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
        let Ok(guard) = self.inner.lock() else {
            return Duration::from_secs(60 * 60);
        };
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
        if self.stopped.load(Ordering::Acquire) {
            return true;
        }
        tokio::select! {
            _ = tokio::time::sleep(duration) => {},
            _ = self.wakeup.notified() => {},
        }
        self.stopped.load(Ordering::Acquire)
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
    ) {
        if let Ok(mut guard) = self.inner.lock() {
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
                },
            );
        }
    }

    fn remove_pending_idle(&self, agent_id: &AgentId) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.pending_idle.remove(agent_id);
        }
    }

    fn snapshot_notified_versions(&self) -> BTreeMap<String, String> {
        self.inner
            .lock()
            .map(|guard| guard.persisted.last_notified_versions.clone())
            .unwrap_or_default()
    }

    fn record_notified_version(&self, agent_id: &str, version: String) {
        let persisted = if let Ok(mut guard) = self.inner.lock() {
            guard
                .persisted
                .last_notified_versions
                .insert(agent_id.to_string(), version);
            Some(guard.persisted.clone())
        } else {
            None
        };
        if let Some(persisted) = persisted {
            self.write_persisted_state_best_effort(&persisted);
        }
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
        let persisted = if let Ok(mut guard) = self.inner.lock() {
            guard.pending_idle.clear();
            guard.persisted.last_checked_at_ms = Some(now_ms);
            guard.persisted.last_notified_versions.clear();
            guard.consecutive_failures = 0;
            guard.next_retry_after_ms = None;
            Some(guard.persisted.clone())
        } else {
            None
        };
        if let Some(persisted) = persisted {
            self.write_persisted_state_best_effort(&persisted);
        }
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
        let notice_seq = self
            .inner
            .lock()
            .map(|mut guard| {
                guard.notice_seq = guard.notice_seq.saturating_add(1);
                guard.notice_seq
            })
            .unwrap_or(1);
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

fn read_persisted_state(path: &Path) -> Option<PersistedAgentUpdateState> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_persisted_state(path: &Path, state: &PersistedAgentUpdateState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(state)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, payload)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp_path, path)?;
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
}
