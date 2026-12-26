//! Settings host for the Compute workers page (issue #45).
//!
//! Reads paired compute workers and the runtime's compute jobs from the local
//! `DesktopRuntime`, turns them into the NSH page's snapshot, and carries out
//! the page's commands: enabling a worker for agents, cancelling a job, and
//! minting a worker pairing code. While a job is still open the page refreshes
//! itself every two seconds. A desktop attached to a remote runtime shows the
//! page as unavailable: compute workers belong to the runtime they paired
//! with.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Task};
use vibex_backend::{
    BackendFacade, BackendOperation, ComputeJobCancelRequest, ComputeWorkerEnabledRequest,
    MutationRequest,
};
use vibex_core::{
    ComputeJobSummary, ComputeWorkerSummary, RemotePairingCodeLink, unix_timestamp_ms,
};
use vibex_settings_ui::bridge::{
    ComputeJobRow, ComputeReceiptRow, ComputeWorkerPairingRow, ComputeWorkerRow,
    ComputeWorkersSnapshot, ComputeWorkersStatus, SettingsSection,
};

use super::FoundationSettings;
use crate::locale;

const COMPUTE_JOBS_SHOWN: usize = 30;
const COMPUTE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const COMPUTE_PAIRING_TTL_MS: u32 = 10 * 60 * 1000;
const PAIRING_BUSY_ID: &str = "pairing";
/// Job changes the runtime announces are folded into one read per interval.
const COMPUTE_WATCH_DEBOUNCE: Duration = Duration::from_millis(750);

/// What the page knows, and the work it has in flight.
///
/// Each kind of action has its own task slot, keyed by what it acts on, so
/// toggling a worker or minting a code never drops an in-flight cancel.
#[derive(Default)]
pub(super) struct ComputeWorkersHost {
    /// `None` until the first read finishes; `Some(false)` without a local
    /// runtime.
    available: Option<bool>,
    workers: Vec<ComputeWorkerSummary>,
    jobs: Vec<ComputeJobSummary>,
    error: Option<String>,
    pairing: Option<ComputeWorkerPairingRow>,
    /// When the shown pairing code stops being claimable.
    pairing_expires_at_ms: Option<i64>,
    read_task: Option<Task<()>>,
    jobs_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,
    /// In-flight enable/disable, per worker id.
    toggle_tasks: HashMap<String, Task<()>>,
    /// In-flight cancels, per job id.
    cancel_tasks: HashMap<String, Task<()>>,
    pairing_task: Option<Task<()>>,
    pairing_expiry_task: Option<Task<()>>,
    /// Forwards the runtime's job-change notices while the page is open.
    watching: bool,
    watch_task: Option<Task<()>>,
}

impl ComputeWorkersHost {
    pub(super) fn snapshot(&self) -> ComputeWorkersSnapshot {
        let now = unix_timestamp_ms();
        ComputeWorkersSnapshot {
            status: match self.available {
                None => ComputeWorkersStatus::Loading,
                Some(true) => ComputeWorkersStatus::Ready,
                Some(false) => ComputeWorkersStatus::Unavailable,
            },
            workers: self.workers.iter().map(worker_row).collect(),
            jobs: self.jobs.iter().map(|job| job_row(job, now)).collect(),
            busy_ids: self
                .toggle_tasks
                .keys()
                .chain(self.cancel_tasks.keys())
                .cloned()
                .chain(
                    self.pairing_task
                        .is_some()
                        .then(|| PAIRING_BUSY_ID.to_string()),
                )
                .collect(),
            error: self.error.clone(),
            // A code past its lifetime cannot be claimed; it is not shown.
            pairing: self
                .pairing
                .clone()
                .filter(|_| self.pairing_expires_at_ms.is_none_or(|at| now < at)),
        }
    }

    fn has_open_jobs(&self) -> bool {
        self.jobs.iter().any(|job| !job.is_terminal())
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

pub(super) fn worker_row(worker: &ComputeWorkerSummary) -> ComputeWorkerRow {
    let status = worker.status.as_ref();
    ComputeWorkerRow {
        device_id: worker.device_id.clone(),
        name: worker.display_name.clone(),
        active: worker.active,
        connected: worker.connected,
        runs_jobs: worker.runs_jobs,
        enabled: worker.enabled,
        platform: status.map(|status| format!("{}/{}", status.os, status.arch)),
        version: status.map(|status| status.worker_version.clone()),
        accepting_jobs: status.is_some_and(|status| status.capacity.accepting_jobs),
        unavailable_reason: status.and_then(|status| status.jobs_unavailable_reason.clone()),
        running: status.map_or(0, |status| status.queue.running),
        queued: status.map_or(0, |status| status.queue.queued),
    }
}

pub(super) fn job_row(job: &ComputeJobSummary, now_ms: i64) -> ComputeJobRow {
    let finished = job.is_terminal();
    ComputeJobRow {
        job_id: job.job_id.clone(),
        device_id: job.device_id.clone(),
        worker_name: job.worker_name.clone(),
        command: job.command.clone(),
        state: job.state.clone(),
        exit_code: job.exit_code,
        error_code: job.error_code.clone(),
        duration_ms: Some(job.finished_at_ms.unwrap_or(now_ms) - job.created_at_ms),
        output_bytes: job.output_bytes,
        finished,
        disconnected: job.disconnected,
        receipt: job.receipt.as_ref().map(|receipt| ComputeReceiptRow {
            reason: format!("{:?}", receipt.reason),
            files: receipt.removed_files,
            dirs: receipt.removed_dirs,
            links: receipt.removed_symlinks,
            bytes: receipt.removed_bytes,
            verified: receipt.verified_absent,
            manifest_sha256: receipt.manifest_sha256.clone(),
        }),
    }
}

/// The `vibex-server worker pair` command for this runtime, when it is
/// reachable over a route with publicly trusted TLS (Tailscale or Direct).
pub(super) fn worker_pair_command(origin: Option<&str>, code: &str) -> Option<String> {
    let link = RemotePairingCodeLink::new(origin?, code, None).ok()?;
    let encoded = link.encode().ok()?;
    Some(format!("vibex-server worker pair --link '{encoded}'"))
}

impl FoundationSettings {
    /// Active backend facade (local or remote) when it supports compute-worker
    /// management, or `None` after marking the page unavailable.
    fn compute_backend(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(
        BackendFacade,
        Option<Arc<vibex_desktop_runtime::DesktopRuntime>>,
    )> {
        let state = self
            .workbench
            .read_with(cx, |workbench, _| {
                let backend = workbench.backend_facade();
                let local_runtime = workbench.local_authority();
                (backend, local_runtime)
            })
            .ok();
        let Some((Some(backend), local_runtime)) = state else {
            self.compute_workers.available = Some(false);
            self.compute_workers.toggle_tasks.clear();
            self.compute_workers.cancel_tasks.clear();
            self.compute_workers.pairing_task = None;
            cx.notify();
            return None;
        };
        if !backend
            .capabilities()
            .management
            .supports(BackendOperation::ManagementComputeWorkers)
        {
            self.compute_workers.available = Some(false);
            self.compute_workers.toggle_tasks.clear();
            self.compute_workers.cancel_tasks.clear();
            self.compute_workers.pairing_task = None;
            cx.notify();
            return None;
        }
        Some((backend, local_runtime))
    }

    /// Reads workers (asking each connected one for its status) and jobs.
    pub(super) fn refresh_compute_workers(&mut self, cx: &mut Context<Self>) {
        if self.compute_workers.read_task.is_some() {
            return;
        }
        let Some((backend, local_runtime)) = self.compute_backend(cx) else {
            return;
        };
        if let Some(runtime) = local_runtime {
            let compute = runtime.compute();
            self.watch_compute_jobs(&compute, cx);
        }
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let management = backend.management();
            let workers = management.list_compute_workers(true).await;
            let jobs = management.list_compute_jobs(COMPUTE_JOBS_SHOWN).await;
            (workers, jobs)
        });
        self.compute_workers.read_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let host = &mut this.compute_workers;
                host.read_task = None;
                match outcome {
                    Ok((Ok(workers), Ok(jobs))) => {
                        host.available = Some(true);
                        host.workers = workers;
                        host.jobs = jobs;
                        host.error = None;
                    }
                    Ok((Err(err), _)) | Ok((_, Err(err)))
                        if err.kind == vibex_backend::BackendErrorKind::Unsupported =>
                    {
                        host.available = Some(false);
                        host.error = None;
                    }
                    _ => {
                        host.available = Some(true);
                        host.error = Some(
                            locale::text(
                                "Compute workers could not be read.",
                                "无法读取计算节点。",
                                "無法讀取運算節點。",
                            )
                            .to_string(),
                        );
                    }
                }
                this.schedule_compute_poll(cx);
                cx.notify();
            });
        }));
    }

    /// Re-reads the job list only (no worker status round trips); used when
    /// the runtime announces a job change.
    fn refresh_compute_jobs(&mut self, cx: &mut Context<Self>) {
        if self.compute_workers.jobs_task.is_some() || self.compute_workers.read_task.is_some() {
            return;
        }
        let Some((backend, _)) = self.compute_backend(cx) else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .list_compute_jobs(COMPUTE_JOBS_SHOWN)
                .await
        });
        self.compute_workers.jobs_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.compute_workers.jobs_task = None;
                if let Ok(Ok(jobs)) = outcome {
                    this.compute_workers.jobs = jobs;
                }
                this.schedule_compute_poll(cx);
                cx.notify();
            });
        }));
    }

    /// While the page is open, a job an agent starts (or any job change)
    /// shows up without waiting for a manual refresh. The watch ends once
    /// the page is left.
    fn watch_compute_jobs(
        &mut self,
        compute: &Arc<vibex_desktop_runtime::ComputeRuntime>,
        cx: &mut Context<Self>,
    ) {
        if self.compute_workers.watching || self.active_section != SettingsSection::ComputeWorkers {
            return;
        }
        self.compute_workers.watching = true;
        let mut changes = compute.subscribe();
        let (notices, mut received) = futures_channel::mpsc::unbounded::<()>();
        let _forward = gpui_tokio::Tokio::spawn(cx, async move {
            while changes.changed().await.is_ok() {
                if notices.unbounded_send(()).is_err() {
                    break;
                }
            }
        });
        let debounce = cx.background_executor().clone();
        self.compute_workers.watch_task = Some(cx.spawn(async move |entity, cx| {
            use futures_util::StreamExt as _;
            while received.next().await.is_some() {
                debounce.timer(COMPUTE_WATCH_DEBOUNCE).await;
                while received.try_recv().is_ok() {}
                let keep = entity
                    .update(cx, |this, cx| {
                        if this.active_section != SettingsSection::ComputeWorkers {
                            this.compute_workers.watching = false;
                            return false;
                        }
                        this.refresh_compute_jobs(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }

    /// Keeps an open job's state, duration and output size current while
    /// the page is showing.
    fn schedule_compute_poll(&mut self, cx: &mut Context<Self>) {
        if !self.compute_workers.has_open_jobs()
            || self.active_section != SettingsSection::ComputeWorkers
            || self.compute_workers.poll_task.is_some()
        {
            return;
        }
        let timer = cx.background_executor().timer(COMPUTE_POLL_INTERVAL);
        self.compute_workers.poll_task = Some(cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                this.compute_workers.poll_task = None;
                if this.active_section == SettingsSection::ComputeWorkers {
                    this.refresh_compute_workers(cx);
                }
            });
        }));
    }

    pub(super) fn set_compute_worker_enabled(
        &mut self,
        device_id: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((backend, _)) = self.compute_backend(cx) else {
            return;
        };
        if self.compute_workers.toggle_tasks.contains_key(&device_id) {
            return;
        }
        self.compute_workers.error = None;
        let key = device_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .set_compute_worker_enabled(MutationRequest::new(ComputeWorkerEnabledRequest {
                    device_id,
                    enabled,
                }))
                .await
        });
        let task = cx.spawn({
            let key = key.clone();
            async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.compute_workers.toggle_tasks.remove(&key);
                    if !matches!(outcome, Ok(Ok(()))) {
                        this.compute_workers.error = Some(
                            locale::text(
                                "The compute worker could not be updated.",
                                "无法更新计算节点。",
                                "無法更新運算節點。",
                            )
                            .to_string(),
                        );
                    }
                    this.refresh_compute_workers(cx);
                    cx.notify();
                });
            }
        });
        self.compute_workers.toggle_tasks.insert(key, task);
        cx.notify();
    }

    pub(super) fn cancel_compute_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        let Some((backend, _)) = self.compute_backend(cx) else {
            return;
        };
        if self.compute_workers.cancel_tasks.contains_key(&job_id) {
            return;
        }
        self.compute_workers.error = None;
        let key = job_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .cancel_compute_job(MutationRequest::new(ComputeJobCancelRequest {
                    job_id,
                    reason: "cancelled from the desktop".to_string(),
                }))
                .await
        });
        let task = cx.spawn({
            let key = key.clone();
            async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.compute_workers.cancel_tasks.remove(&key);
                    if !matches!(outcome, Ok(Ok(_))) {
                        this.compute_workers.error = Some(
                            locale::text(
                                "The job could not be cancelled.",
                                "无法取消该任务。",
                                "無法取消該任務。",
                            )
                            .to_string(),
                        );
                    }
                    this.refresh_compute_workers(cx);
                    cx.notify();
                });
            }
        });
        self.compute_workers.cancel_tasks.insert(key, task);
        cx.notify();
    }

    /// Forgets the shown code once it can no longer be claimed.
    fn clear_compute_pairing_at(&mut self, expires_at_ms: i64, cx: &mut Context<Self>) {
        let wait = Duration::from_millis(
            u64::try_from(expires_at_ms.saturating_sub(unix_timestamp_ms())).unwrap_or(0),
        );
        let timer = cx.background_executor().timer(wait);
        self.compute_workers.pairing_expiry_task = Some(cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                if this.compute_workers.pairing_expires_at_ms == Some(expires_at_ms) {
                    this.compute_workers.pairing = None;
                    this.compute_workers.pairing_expires_at_ms = None;
                    cx.notify();
                }
            });
        }));
    }

    /// Mints a compute-worker pairing code (the Phase 1 dedicated action) and
    /// the command to run on the worker.
    pub(super) fn create_compute_worker_pairing(&mut self, cx: &mut Context<Self>) {
        let Some((backend, _)) = self.compute_backend(cx) else {
            return;
        };
        if self.compute_workers.pairing_task.is_some() {
            return;
        }
        self.compute_workers.error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let minted = backend
                .management()
                .create_compute_worker_pairing_code(MutationRequest::new(Some(
                    COMPUTE_PAIRING_TTL_MS,
                )))
                .await?;
            let expires_at_ms = minted.pairing.pairing.expires_at_ms;
            let code = minted.pairing.pairing_code;
            let command = worker_pair_command(minted.pair_command_origin.as_deref(), &code);
            Ok::<_, vibex_backend::BackendError>((
                ComputeWorkerPairingRow { code, command },
                expires_at_ms,
            ))
        });
        self.compute_workers.pairing_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.compute_workers.pairing_task = None;
                match outcome {
                    Ok(Ok((pairing, expires_at_ms))) => {
                        this.compute_workers.pairing = Some(pairing);
                        this.compute_workers.pairing_expires_at_ms = Some(expires_at_ms);
                        this.clear_compute_pairing_at(expires_at_ms, cx);
                    }
                    _ => {
                        this.compute_workers.error = Some(
                            locale::text(
                                "The pairing code could not be created.",
                                "无法创建配对码。",
                                "無法建立配對碼。",
                            )
                            .to_string(),
                        );
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;
    use vibex_core::{
        ComputeExecStatusResponse, ComputeWipeReason, ComputeWipeReceipt, ComputeWorkerCapacity,
        ComputeWorkerQueue,
    };
    use vibex_settings_ui::bridge::SettingsCommand;

    use super::*;

    fn worker(enabled: bool) -> ComputeWorkerSummary {
        ComputeWorkerSummary {
            device_id: "device-1".to_string(),
            display_name: "build-box".to_string(),
            active: true,
            connected: true,
            runs_jobs: true,
            enabled,
            status: Some(ComputeExecStatusResponse {
                worker_version: "0.1.16".to_string(),
                protocol: "compute_exec.v1".to_string(),
                os: "linux".to_string(),
                arch: "x86_64".to_string(),
                shells: vec!["sh".to_string()],
                capacity: ComputeWorkerCapacity {
                    cpus: Some(16),
                    max_concurrent_jobs: 2,
                    accepting_jobs: true,
                },
                queue: ComputeWorkerQueue {
                    running: 1,
                    queued: 2,
                    mine: 1,
                },
                jobs_unavailable_reason: None,
                limits: None,
                env_allowlist: Vec::new(),
            }),
        }
    }

    fn job(state: &str, finished_at_ms: Option<i64>) -> ComputeJobSummary {
        ComputeJobSummary {
            job_id: format!("job-{state}"),
            session_id: "session".to_string(),
            device_id: "device-1".to_string(),
            worker_name: "build-box".to_string(),
            command: "cargo test".to_string(),
            state: state.to_string(),
            exit_code: finished_at_ms.map(|_| 0),
            error_code: None,
            created_at_ms: 1_000,
            finished_at_ms,
            output_bytes: 2048,
            receipt: finished_at_ms.map(|at| ComputeWipeReceipt {
                job_id: format!("job-{state}"),
                reason: ComputeWipeReason::Completed,
                removed_files: 3,
                removed_dirs: 2,
                removed_symlinks: 1,
                removed_bytes: 4096,
                manifest_sha256: Some("ab".repeat(32)),
                received_bytes: 100,
                verified_absent: true,
                wiped_at_ms: at,
                error_code: None,
            }),
            disconnected: false,
        }
    }

    #[test]
    fn rows_carry_health_platform_duration_and_receipt() {
        let row = worker_row(&worker(true));
        assert_eq!(row.platform.as_deref(), Some("linux/x86_64"));
        assert_eq!(row.version.as_deref(), Some("0.1.16"));
        assert!(row.accepting_jobs && row.enabled && row.runs_jobs);
        assert_eq!((row.running, row.queued), (1, 2));

        let running = job_row(&job("running", None), 6_000);
        assert!(!running.finished && running.receipt.is_none());
        assert_eq!(running.duration_ms, Some(5_000));
        let done = job_row(&job("succeeded", Some(31_000)), 99_000);
        assert!(done.finished);
        assert_eq!(done.duration_ms, Some(30_000));
        let receipt = done.receipt.unwrap();
        assert_eq!(
            (receipt.files, receipt.dirs, receipt.links, receipt.bytes),
            (3, 2, 1, 4096)
        );
        assert!(receipt.verified);
    }

    #[test]
    fn the_snapshot_reports_loading_until_read_and_unavailable_without_a_local_runtime() {
        let mut host = ComputeWorkersHost::default();
        assert_eq!(host.snapshot().status, ComputeWorkersStatus::Loading);
        host.available = Some(false);
        assert_eq!(host.snapshot().status, ComputeWorkersStatus::Unavailable);
        host.available = Some(true);
        host.workers = vec![worker(false)];
        host.jobs = vec![job("running", None), job("failed", Some(2_000))];
        let snapshot = host.snapshot();
        assert_eq!(snapshot.status, ComputeWorkersStatus::Ready);
        assert_eq!(snapshot.workers.len(), 1);
        assert_eq!(snapshot.jobs.len(), 2);
        assert!(host.has_open_jobs());
    }

    #[test]
    fn an_expired_pairing_code_is_not_shown() {
        let mut host = ComputeWorkersHost {
            available: Some(true),
            pairing: Some(ComputeWorkerPairingRow {
                code: "123-456-789".to_string(),
                command: None,
            }),
            pairing_expires_at_ms: Some(unix_timestamp_ms() + 60_000),
            ..ComputeWorkersHost::default()
        };
        assert!(host.snapshot().pairing.is_some());
        host.pairing_expires_at_ms = Some(unix_timestamp_ms() - 1);
        assert!(host.snapshot().pairing.is_none());
    }

    #[test]
    fn the_pair_command_needs_a_trusted_origin() {
        assert_eq!(worker_pair_command(None, "123-456-789"), None);
        let command = worker_pair_command(Some("https://runtime.example.com"), "123-456-789")
            .expect("a public origin yields a command");
        assert!(command.starts_with("vibex-server worker pair --link 'vibex://pair"));
    }

    /// Mounts the real settings host (NSH page included) with no local
    /// runtime, so the page's own commands are observable on the host.
    struct ComputeSettingsProbe {
        _workbench: gpui::Entity<super::super::VibexWorkbench>,
        settings: gpui::Entity<FoundationSettings>,
    }

    impl gpui::Render for ComputeSettingsProbe {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            gpui_component::v_flex()
                .w(gpui::px(1100.0))
                .h(gpui::px(760.0))
                .overflow_hidden()
                .child(self.settings.clone())
        }
    }

    fn mount(
        cx: &mut gpui::TestAppContext,
    ) -> (
        gpui::Entity<ComputeSettingsProbe>,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(crate::hint_layer::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.executor().allow_parking();
        let mut probe_handle = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let mut ui_state = vibex_desktop_model::DesktopUiStateV1::default();
            ui_state.appearance.locale = vibex_desktop_model::LocaleMode::En;
            let workbench = cx.new(|cx| {
                super::super::VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
            });
            let settings = workbench.read(cx).settings_view.clone();
            let probe = cx.new(|_| ComputeSettingsProbe {
                _workbench: workbench,
                settings,
            });
            probe_handle = Some(probe.clone());
            gpui_component::Root::new(probe, window, cx)
        });
        (probe_handle.expect("probe"), cx)
    }

    fn pushed(
        probe: &gpui::Entity<ComputeSettingsProbe>,
        cx: &mut gpui::VisualTestContext,
    ) -> ComputeWorkersSnapshot {
        probe.read_with(cx, |probe, cx| {
            let host = probe
                .settings
                .read(cx)
                .nsh_host
                .as_ref()
                .expect("NSH Settings host should be mounted");
            (*host.bridge.latest_snapshot().compute_workers).clone()
        })
    }

    fn stop(probe: &gpui::Entity<ComputeSettingsProbe>, cx: &mut gpui::VisualTestContext) {
        probe.read_with(cx, |probe, cx| {
            if let Some(host) = probe.settings.read(cx).nsh_host.as_ref() {
                host.nsh_view.read(cx).stop();
            }
        });
        cx.run_until_parked();
    }

    /// The page renders workers, the enable switch, jobs and receipts from the
    /// host's state, and pushes them to the NSH snapshot.
    #[gpui::test]
    fn the_compute_page_renders_workers_jobs_and_receipts(cx: &mut gpui::TestAppContext) {
        let (probe, cx) = mount(cx);
        cx.run_until_parked();
        probe.update_in(cx, |probe, _, cx| {
            probe.settings.update(cx, |settings, cx| {
                settings.activate_settings_section(SettingsSection::ComputeWorkers, cx);
            });
        });
        cx.run_until_parked();
        // Without a local runtime the page says so instead of guessing.
        assert_eq!(
            probe.read_with(cx, |probe, cx| probe
                .settings
                .read(cx)
                .compute_workers
                .snapshot()
                .status),
            ComputeWorkersStatus::Unavailable
        );

        probe.update_in(cx, |probe, _, cx| {
            probe.settings.update(cx, |settings, cx| {
                let host = &mut settings.compute_workers;
                host.available = Some(true);
                host.workers = vec![worker(true)];
                host.jobs = vec![job("running", None), job("succeeded", Some(31_000))];
                host.pairing = Some(ComputeWorkerPairingRow {
                    code: "123-456-789".to_string(),
                    command: None,
                });
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let snapshot = pushed(&probe, cx);
        assert_eq!(snapshot.status, ComputeWorkersStatus::Ready);
        assert_eq!(snapshot.workers.len(), 1);
        assert!(snapshot.workers[0].enabled);
        assert_eq!(snapshot.jobs.len(), 2);
        assert!(!snapshot.jobs[0].finished);
        assert!(
            snapshot.jobs[1]
                .receipt
                .as_ref()
                .is_some_and(|receipt| receipt.verified)
        );
        assert_eq!(snapshot.pairing.unwrap().code, "123-456-789");
        stop(&probe, cx);
    }

    /// The enable switch, Cancel and Add reach the host; with no local
    /// runtime to act on they leave the page unavailable instead of busy.
    #[gpui::test]
    fn compute_page_commands_reach_the_host(cx: &mut gpui::TestAppContext) {
        let (probe, cx) = mount(cx);
        cx.run_until_parked();
        for command in [
            SettingsCommand::SetComputeWorkerEnabled {
                device_id: "device-1".to_string(),
                enabled: true,
            },
            SettingsCommand::CancelComputeJob {
                job_id: "job-running".to_string(),
            },
            SettingsCommand::CreateComputeWorkerPairing,
            SettingsCommand::RefreshComputeWorkers,
        ] {
            probe.update_in(cx, |probe, _, cx| {
                probe.settings.update(cx, |settings, _cx| {
                    settings.compute_workers.available = Some(true);
                });
            });
            probe.update_in(cx, |probe, window, cx| {
                probe.settings.update(cx, |settings, cx| {
                    settings.handle_nsh_command(command.clone(), window, cx);
                });
            });
            cx.run_until_parked();
            probe.read_with(cx, |probe, cx| {
                let host = &probe.settings.read(cx).compute_workers;
                assert_eq!(host.available, Some(false), "{command:?}");
                assert!(host.toggle_tasks.is_empty(), "{command:?}");
                assert!(host.cancel_tasks.is_empty(), "{command:?}");
                assert!(host.pairing_task.is_none(), "{command:?}");
            });
        }
        stop(&probe, cx);
    }
}
