use std::{
    collections::BTreeMap,
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{Context, IntoElement, Render, Task, WeakEntity, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use serde::Serialize;
use tokio::sync::mpsc;
use vibex_agent::{
    AgentManager, AgentProvider, ProviderCreateRequest, ProviderEvent, ProviderRuntimeResources,
    ProviderSessionHandle, ProviderTurnRequest, RuntimeLifecycleBackend,
};
use vibex_agent_acp::{
    AcpAgentProvider, AcpRuntimeClient, AcpRuntimeLifecycleBackend, AcpRuntimeSwitchBridge,
    sanitize_inherited_appimage_environment,
};
use vibex_config_switch::ProviderConfigService;
use vibex_core::{
    AcpProcessStrategy, AcpProviderConfig, AcpProviderProfileCreateRequest, AgentId,
    AgentSessionSafety, TimelineItemKind, TimelinePayload, VibexError, VibexResult, VibexSessionId,
    unix_timestamp_ms,
};

const PROMPT: &str = "Reply with exactly: vibex-acp-ok. Do not run tools or edit files.";
const DEFAULT_HOLD_MS: u64 = 1_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLifecycleReport {
    pub schema_version: &'static str,
    pub status: &'static str,
    pub provider: ProviderObservation,
    pub gpui: GpuiObservation,
    pub session: SessionObservation,
    pub error_surface: ErrorObservation,
    pub shutdown: ShutdownObservation,
    pub failure: Option<FailureObservation>,
    pub limitations: Vec<&'static str>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderObservation {
    pub id: String,
    pub version: String,
    pub real_process: bool,
    pub adapter_boundary: bool,
    pub transport: &'static str,
    pub raw_output_stored: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuiObservation {
    pub tokio_task_owned: bool,
    pub foreground_entity_updates: u64,
    pub response_text_stored: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionObservation {
    pub created: bool,
    pub native_id_present: bool,
    pub completed: bool,
    pub streamed_event_count: u64,
    pub streamed_text_bytes: u64,
    pub event_counts: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorObservation {
    pub exercised: bool,
    pub structured_error_code: Option<String>,
    pub raw_provider_error_stored: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShutdownObservation {
    pub session_closed: bool,
    pub sweep_completed: bool,
    pub processes_removed: u32,
    pub elapsed_ms: u64,
    pub bounded: bool,
    pub temporary_root_removed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureObservation {
    pub code: String,
    pub category: String,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
enum Progress {
    Phase(&'static str),
    StreamEvent { kind: &'static str },
    Finished(AcpLifecycleReport),
}

pub struct AcpLifecycleView {
    phase: &'static str,
    stream_events: u64,
    foreground_updates: u64,
    report: Option<AcpLifecycleReport>,
    _task: Task<()>,
}

impl AcpLifecycleView {
    pub fn new(output: PathBuf, cx: &mut Context<Self>) -> Self {
        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let report = run_lifecycle(progress_tx.clone()).await;
            let _ = progress_tx.send(Progress::Finished(report));
        });
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(progress) = progress_rx.recv().await {
                    let finished = matches!(progress, Progress::Finished(_));
                    let output = output.clone();
                    let _ = entity.update(cx, move |this, cx| {
                        this.foreground_updates = this.foreground_updates.saturating_add(1);
                        match progress {
                            Progress::Phase(phase) => this.phase = phase,
                            Progress::StreamEvent { kind } => {
                                this.phase = kind;
                                this.stream_events = this.stream_events.saturating_add(1);
                            }
                            Progress::Finished(mut report) => {
                                report.gpui.foreground_entity_updates = this.foreground_updates;
                                finalize_report(&mut report);
                                if let Err(error) = write_report(&output, &report) {
                                    report.status = "failed";
                                    report.failure = Some(failure_observation(&error));
                                }
                                this.phase = report.status;
                                this.report = Some(report);
                            }
                        }
                        cx.notify();
                    });
                    if finished {
                        cx.background_executor()
                            .timer(Duration::from_millis(hold_ms()))
                            .await;
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
                let _ = runner.await;
            },
        );
        Self {
            phase: "starting",
            stream_events: 0,
            foreground_updates: 0,
            report: None,
            _task: task,
        }
    }
}

impl Render for AcpLifecycleView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.report.as_ref();
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .p_8()
            .gap_5()
            .child(
                div()
                    .text_2xl()
                    .font_semibold()
                    .child("GPUI / ACP lifecycle"),
            )
            .child(status_row("Phase", self.phase, cx))
            .child(status_row(
                "Foreground updates",
                &self.foreground_updates.to_string(),
                cx,
            ))
            .child(status_row(
                "Stream events",
                &self.stream_events.to_string(),
                cx,
            ))
            .child(status_row(
                "Real turn",
                if report.is_some_and(|report| report.session.completed) {
                    "completed"
                } else {
                    "pending"
                },
                cx,
            ))
            .child(status_row(
                "Bounded shutdown",
                if report.is_some_and(|report| report.shutdown.bounded) {
                    "verified"
                } else {
                    "pending"
                },
                cx,
            ))
            .child(
                div()
                    .mt_4()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Provider response text is intentionally not retained."),
            )
    }
}

fn status_row(
    label: &'static str,
    value: &str,
    cx: &mut Context<AcpLifecycleView>,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .max_w(px(640.0))
        .justify_between()
        .border_b_1()
        .border_color(cx.theme().border)
        .py_3()
        .child(div().text_color(cx.theme().muted_foreground).child(label))
        .child(div().font_semibold().child(value.to_string()))
}

fn non_empty_absolute_env_path(raw: std::ffi::OsString) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    if raw.to_str().is_some_and(|text| text.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

fn acp_lifecycle_temp_base_dir_from(
    tmpdir_env: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    if let Some(tmpdir) = tmpdir_env.and_then(non_empty_absolute_env_path) {
        return tmpdir;
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_env_path) {
        let home_tmp = home.join("tmp");
        if home_tmp.is_dir() {
            return home_tmp;
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        if builder.create(&home_tmp).is_ok() && home_tmp.is_dir() {
            return home_tmp;
        }
    }
    fallback_temp
}

fn acp_lifecycle_temp_base_dir() -> PathBuf {
    #[cfg(windows)]
    let home_env = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));

    acp_lifecycle_temp_base_dir_from(std::env::var_os("TMPDIR"), home_env, std::env::temp_dir())
}

struct AcpLifecycleTempRoot {
    path: PathBuf,
    removed: bool,
}

impl AcpLifecycleTempRoot {
    fn create() -> std::io::Result<Self> {
        Self::create_in(&acp_lifecycle_temp_base_dir())
    }

    fn create_in(base_dir: &Path) -> std::io::Result<Self> {
        let path = base_dir.join(format!(
            "vibex-acp-lifecycle-{}",
            vibex_core::RequestId::new().as_str()
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o700)) {
                let _ = fs::remove_dir_all(&path);
                return Err(error);
            }
        }
        Ok(Self {
            path,
            removed: false,
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn remove_now(&mut self) {
        if !self.removed {
            let _ = fs::remove_dir_all(&self.path);
            self.removed = !self.path.exists();
        }
    }
}

impl Drop for AcpLifecycleTempRoot {
    fn drop(&mut self) {
        self.remove_now();
    }
}

async fn run_lifecycle(progress: mpsc::UnboundedSender<Progress>) -> AcpLifecycleReport {
    let started = Instant::now();
    let mut report = empty_report();
    let mut temp_root = match AcpLifecycleTempRoot::create() {
        Ok(temp_root) => temp_root,
        Err(error) => {
            report.shutdown.elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            report.shutdown.bounded = report.shutdown.elapsed_ms < 120_000;
            report.failure = Some(failure_observation(
                &VibexError::storage(
                    "acp_workspace_create_failed",
                    "GPUI ACP temporary root could not be created",
                )
                .with_diagnostic("error", error.kind().to_string()),
            ));
            return report;
        }
    };
    let root = temp_root.path().to_path_buf();
    let workspace = root.join("workspace");
    let db_path = root.join("vibex.db");
    let outcome = run_lifecycle_inner(&root, &workspace, &db_path, &progress, &mut report).await;
    report.shutdown.elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    report.shutdown.bounded = report.shutdown.elapsed_ms < 120_000;
    temp_root.remove_now();
    report.shutdown.temporary_root_removed = !root.exists();
    if let Err(error) = outcome {
        report.failure = Some(failure_observation(&error));
    }
    report
}

async fn run_lifecycle_inner(
    root: &Path,
    workspace: &Path,
    db_path: &Path,
    progress: &mpsc::UnboundedSender<Progress>,
    report: &mut AcpLifecycleReport,
) -> VibexResult<()> {
    fs::create_dir_all(workspace).map_err(|error| {
        VibexError::storage(
            "acp_workspace_create_failed",
            "GPUI ACP workspace could not be created",
        )
        .with_diagnostic("error", error.kind().to_string())
    })?;
    let binary = find_binary("opencode")?;
    report.provider.id = "opencode".to_string();
    report.provider.version = command_version(&binary)?;
    report.provider.real_process = true;
    let _ = progress.send(Progress::Phase("configuring"));

    let service = ProviderConfigService::new(db_path);
    let profile = service.create_acp_profile(AcpProviderProfileCreateRequest {
        agent_id: Some(AgentId::parse("opencode")?),
        display_name: "GPUI ACP lifecycle".to_string(),
        account_alias: None,
        preset_id: None,
        config: Some(opencode_config(binary.to_string_lossy().into_owned())),
    })?;
    let client = Arc::new(AcpRuntimeClient::new(ProviderConfigService::new(db_path)));
    let provider =
        AcpAgentProvider::with_config_service(client.clone(), ProviderConfigService::new(db_path));
    let manager = Arc::new(AgentManager::new(db_path)?);
    let bridge = Arc::new(AcpRuntimeSwitchBridge::new(
        db_path,
        client.clone(),
        manager,
    )?);
    let backend = AcpRuntimeLifecycleBackend::new(bridge).with_limits(
        Duration::from_millis(1),
        1,
        Duration::from_millis(1),
        1,
    )?;

    let _ = progress.send(Progress::Phase("creating_session"));
    let session_id = VibexSessionId::new();
    let handle = provider
        .create_session(ProviderCreateRequest {
            session_id: session_id.clone(),
            provider_profile_id: profile.id.clone(),
            model: None,
            workspace_root: workspace.display().to_string(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            runtime_resources: ProviderRuntimeResources::default(),
        })
        .await?;
    report.session.created = true;
    report.session.native_id_present = handle.binding.native.native_session_id.is_some();
    report.provider.adapter_boundary = true;
    let binding = handle.binding.clone();

    let exercise = run_session_exercise(
        root, workspace, &service, &provider, handle, progress, report,
    )
    .await;

    let _ = progress.send(Progress::Phase("shutting_down"));
    let close = provider.close_session(binding).await;
    if close.is_ok() {
        report.shutdown.session_closed = true;
    }
    let sweep = backend
        .sweep(unix_timestamp_ms().saturating_add(10_000), &[])
        .await;
    if let Ok(sweep) = &sweep {
        report.shutdown.sweep_completed = true;
        report.shutdown.processes_removed = sweep.processes_removed.min(u32::MAX as usize) as u32;
    }

    exercise?;
    close?;
    sweep?;
    Ok(())
}

async fn run_session_exercise(
    root: &Path,
    workspace: &Path,
    service: &ProviderConfigService,
    provider: &AcpAgentProvider,
    handle: ProviderSessionHandle,
    progress: &mpsc::UnboundedSender<Progress>,
    report: &mut AcpLifecycleReport,
) -> VibexResult<()> {
    let session_id = handle.binding.session_id.clone();
    let binding = handle.binding.clone();
    let _ = progress.send(Progress::Phase("streaming_turn"));
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let progress_for_events = progress.clone();
    let event_task = tokio::spawn(async move {
        let mut counts = BTreeMap::new();
        let mut text_bytes = 0_u64;
        while let Some(event) = event_rx.recv().await {
            let kind = event_kind(&event);
            *counts.entry(kind.to_string()).or_insert(0_u64) += 1;
            text_bytes = text_bytes.saturating_add(event_text_bytes(&event));
            let _ = progress_for_events.send(Progress::StreamEvent { kind });
        }
        (counts, text_bytes)
    });
    let mut request = ProviderTurnRequest {
        session_id: session_id.clone(),
        message_submission_id: None,
        required_runtime: None,
        text: PROMPT.to_string(),
        attachments: Vec::new(),
        workspace_root: workspace.display().to_string(),
        binding,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        runtime_resources: ProviderRuntimeResources::default(),
        execution_identity: None,
        event_sender: Some(event_tx),
        binding_update_sender: None,
        usage_execution_context: None,
        usage_counter_origin: vibex_core::AgentUsageCounterOrigin::Unknown,
        usage_event_sender: None,
    };
    request.execution_identity = provider.prepare_turn_execution(&handle, &request).await?;
    let turn = tokio::time::timeout(Duration::from_secs(90), provider.send_turn(handle, request))
        .await
        .map_err(|_| {
            VibexError::process(
                "acp_turn_timeout",
                "GPUI ACP turn exceeded the bounded timeout",
            )
        })??;
    let (event_counts, text_bytes) = tokio::time::timeout(Duration::from_secs(2), event_task)
        .await
        .map_err(|_| {
            VibexError::process(
                "acp_event_join_timeout",
                "GPUI ACP event collector did not stop",
            )
        })?
        .map_err(|_| {
            VibexError::process(
                "acp_event_join_failed",
                "GPUI ACP event collector stopped unexpectedly",
            )
        })?;
    report.session.completed = turn.completed;
    report.session.streamed_event_count = event_counts.values().copied().sum();
    report.session.streamed_text_bytes = text_bytes;
    report.session.event_counts = event_counts;

    let _ = progress.send(Progress::Phase("structured_error"));
    let invalid_profile = service.create_acp_profile(AcpProviderProfileCreateRequest {
        agent_id: Some(AgentId::parse("opencode")?),
        display_name: "GPUI ACP missing executable".to_string(),
        account_alias: None,
        preset_id: None,
        config: Some(opencode_config(
            root.join("missing-opencode").display().to_string(),
        )),
    })?;
    let invalid_result = provider
        .create_session(ProviderCreateRequest {
            session_id: VibexSessionId::new(),
            provider_profile_id: invalid_profile.id,
            model: None,
            workspace_root: workspace.display().to_string(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            runtime_resources: ProviderRuntimeResources::default(),
        })
        .await;
    let error = invalid_result.err().ok_or_else(|| {
        VibexError::validation(
            "acp_error_surface_missing",
            "Invalid ACP executable unexpectedly created a session",
        )
    })?;
    report.error_surface.exercised = true;
    report.error_surface.structured_error_code = Some(error.code.clone());
    Ok(())
}

fn empty_report() -> AcpLifecycleReport {
    AcpLifecycleReport {
        schema_version: "acp-lifecycle-run.v1",
        status: "running",
        provider: ProviderObservation {
            transport: "acp",
            raw_output_stored: false,
            ..ProviderObservation::default()
        },
        gpui: GpuiObservation {
            tokio_task_owned: true,
            response_text_stored: false,
            ..GpuiObservation::default()
        },
        session: SessionObservation::default(),
        error_surface: ErrorObservation {
            raw_provider_error_stored: false,
            ..ErrorObservation::default()
        },
        shutdown: ShutdownObservation::default(),
        failure: None,
        limitations: vec![
            "This Linux spike proves one real OpenCode ACP turn, not every Agent or provider.",
            "Response text is counted and discarded; semantic answer quality is outside this gate.",
        ],
    }
}

fn report_is_complete(report: &AcpLifecycleReport) -> bool {
    report.provider.real_process
        && report.provider.adapter_boundary
        && report.provider.transport == "acp"
        && !report.provider.raw_output_stored
        && report.gpui.tokio_task_owned
        && report.gpui.foreground_entity_updates > 0
        && !report.gpui.response_text_stored
        && report.session.created
        && report.session.native_id_present
        && report.session.completed
        && report.session.streamed_event_count > 0
        && report.session.streamed_text_bytes > 0
        && report.error_surface.exercised
        && report.error_surface.structured_error_code.is_some()
        && !report.error_surface.raw_provider_error_stored
        && report.shutdown.session_closed
        && report.shutdown.sweep_completed
        && report.shutdown.bounded
        && report.shutdown.temporary_root_removed
}

fn finalize_report(report: &mut AcpLifecycleReport) {
    if report.failure.is_some() {
        report.status = "failed";
    } else if report_is_complete(report) {
        report.status = "passed";
    } else {
        report.status = "failed";
        report.failure = Some(FailureObservation {
            code: "acp_evidence_incomplete".to_string(),
            category: "validation".to_string(),
        });
    }
}

fn opencode_config(command: String) -> AcpProviderConfig {
    AcpProviderConfig {
        command,
        args: vec!["acp".to_string()],
        env: Vec::new(),
        cwd_template: Some("{workspaceRoot}".to_string()),
        process_strategy: AcpProcessStrategy::default(),
        terminal_tools: false,
        terminal_auth: false,
        models: Vec::new(),
        modes: Vec::new(),
        features: vec![
            "streaming".to_string(),
            "tool_calls".to_string(),
            "permission_requests".to_string(),
            "reasoning".to_string(),
            "interrupt".to_string(),
        ],
        disabled_tools: Vec::new(),
    }
}

fn event_kind(event: &ProviderEvent) -> &'static str {
    match event.payload.kind() {
        TimelineItemKind::UserMessage => "user_message",
        TimelineItemKind::AgentMessageDelta => "agent_message_delta",
        TimelineItemKind::AgentMessage => "agent_message",
        TimelineItemKind::Reasoning => "reasoning",
        TimelineItemKind::Plan => "plan",
        TimelineItemKind::Goal => "goal",
        TimelineItemKind::ToolCall => "tool_call",
        TimelineItemKind::Command => "command",
        TimelineItemKind::FileOperation => "file_operation",
        TimelineItemKind::WebSearch => "web_search",
        TimelineItemKind::TodoUpdate => "todo_update",
        TimelineItemKind::Collaboration => "collaboration",
        TimelineItemKind::ImageGeneration => "image_generation",
        TimelineItemKind::GitNotice => "git_notice",
        TimelineItemKind::SystemNotice => "system_notice",
        TimelineItemKind::PermissionRequest => "permission_request",
        TimelineItemKind::PermissionResolution => "permission_resolution",
        TimelineItemKind::ElicitationRequest => "elicitation_request",
        TimelineItemKind::ElicitationResolution => "elicitation_resolution",
        TimelineItemKind::UiSurface => "ui_surface",
        TimelineItemKind::UiSurfaceAction => "ui_surface_action",
        TimelineItemKind::Retry => "retry",
        TimelineItemKind::Error => "error",
    }
}

fn event_text_bytes(event: &ProviderEvent) -> u64 {
    match &event.payload {
        TimelinePayload::AgentMessageDelta(payload) => payload.text_delta.len() as u64,
        _ => 0,
    }
}

fn find_binary(name: &str) -> VibexResult<PathBuf> {
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|directory| directory.join(name))
                .find(|candidate| candidate.is_file())
        })
        .ok_or_else(|| {
            VibexError::process(
                "acp_binary_missing",
                "Required ACP executable was not found",
            )
            .with_diagnostic("binary", name)
        })
}

const ACP_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ACP_VERSION_STDOUT_BYTES: usize = 64 * 1024;
const ACP_VERSION_PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);

fn command_version(binary: &Path) -> VibexResult<String> {
    command_version_within(binary, ACP_VERSION_PROBE_TIMEOUT)
}

fn command_version_within(binary: &Path, timeout: Duration) -> VibexResult<String> {
    let mut command = Command::new(binary);
    sanitize_inherited_appimage_environment(&mut command);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    vibex_core::process_environment::apply_windows_no_window(&mut command);

    let mut child =
        vibex_core::process_environment::spawn_std_command_with_parent_death_signal(command)
            .map_err(|error| {
                VibexError::process(
                    "acp_version_probe_failed",
                    "ACP executable version probe failed",
                )
                .with_diagnostic("error", error.kind().to_string())
            })?;

    let stdout_reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut captured = Vec::new();
            let _ = (&mut stdout)
                .take(MAX_ACP_VERSION_STDOUT_BYTES as u64)
                .read_to_end(&mut captured);
            // Drain any remaining bytes so unexpected verbose output never
            // deadlocks the probe child on a full pipe before exiting.
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
            captured
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(reader) = stdout_reader {
                        let _ = reader.join();
                    }
                    return Err(VibexError::process(
                        "acp_version_probe_failed",
                        "ACP executable version probe timed out",
                    ));
                }
                let remaining = deadline.saturating_duration_since(now);
                std::thread::sleep(remaining.min(ACP_VERSION_PROBE_POLL_INTERVAL));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(reader) = stdout_reader {
                    let _ = reader.join();
                }
                return Err(VibexError::process(
                    "acp_version_probe_failed",
                    "ACP executable version probe failed while waiting for process",
                )
                .with_diagnostic("error", error.kind().to_string()));
            }
        }
    };

    let stdout = stdout_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return Err(VibexError::process(
            "acp_version_probe_failed",
            "ACP executable version probe returned a failure status",
        ));
    }
    let version = String::from_utf8_lossy(&stdout)
        .lines()
        .next()
        .unwrap_or("unknown")
        .trim()
        .chars()
        .take(64)
        .collect::<String>();
    Ok(version)
}

static ACP_REPORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_ACP_REPORT_TEMP_ATTEMPTS: usize = 64;

fn create_unique_private_report_temp(
    path: &Path,
    file_name: &str,
) -> std::io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    for _ in 0..MAX_ACP_REPORT_TEMP_ATTEMPTS {
        let seq = ACP_REPORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = fs::OpenOptions::new();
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
        format!(
            "failed to allocate unique temporary ACP report file for {}",
            path.display()
        ),
    ))
}

fn rename_report_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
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

fn write_report_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "ACP report path must include a file name",
            )
        })?;
    let (tmp_path, mut file) = create_unique_private_report_temp(path, &file_name)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_report_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

fn write_report(path: &Path, report: &AcpLifecycleReport) -> VibexResult<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            VibexError::storage(
                "acp_report_directory_failed",
                "GPUI ACP report directory could not be created",
            )
            .with_diagnostic("error", error.kind().to_string())
        })?;
    }
    let bytes = serde_json::to_vec_pretty(report).map_err(|_| {
        VibexError::validation(
            "acp_report_encode_failed",
            "GPUI ACP report could not be encoded",
        )
    })?;
    write_report_bytes_atomic(path, &bytes).map_err(|error| {
        VibexError::storage(
            "acp_report_write_failed",
            "GPUI ACP report could not be written",
        )
        .with_diagnostic("error", error.kind().to_string())
    })
}

fn failure_observation(error: &VibexError) -> FailureObservation {
    FailureObservation {
        code: error.code.clone(),
        category: format!("{:?}", error.category).to_ascii_lowercase(),
    }
}

fn hold_ms() -> u64 {
    std::env::var("VIBEX_SPIKE_HOLD_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value <= 10_000)
        .unwrap_or(DEFAULT_HOLD_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_requires_real_stream_error_and_shutdown_evidence() {
        let mut report = empty_report();
        assert!(!report_is_complete(&report));
        report.provider.real_process = true;
        report.provider.adapter_boundary = true;
        report.gpui.foreground_entity_updates = 1;
        report.session.created = true;
        report.session.native_id_present = true;
        report.session.completed = true;
        report.session.streamed_event_count = 1;
        report.session.streamed_text_bytes = 1;
        report.error_surface.exercised = true;
        report.error_surface.structured_error_code = Some("structured_error".to_string());
        report.shutdown.session_closed = true;
        report.shutdown.sweep_completed = true;
        report.shutdown.bounded = true;
        report.shutdown.temporary_root_removed = true;
        assert!(report_is_complete(&report));
    }

    #[test]
    fn report_serialization_retains_no_prompt_or_response_text_field() {
        let serialized = serde_json::to_string(&empty_report()).unwrap();
        let value = serde_json::from_str::<serde_json::Value>(&serialized).unwrap();
        assert!(!serialized.contains(PROMPT));
        assert!(!serialized.contains("workspaceRoot"));
        assert!(!serialized.contains("nativeSessionId"));
        assert!(value.get("responseText").is_none());
        assert_eq!(value["gpui"]["responseTextStored"], false);
    }

    fn report_tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn write_report_atomic_enforces_0600_overwrites_and_cleans_up_on_rename_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("nested").join("acp-report.json");

        let mut initial = empty_report();
        initial.status = "running";
        write_report(&target, &initial).expect("initial report write");

        let parsed: serde_json::Value =
            serde_json::from_slice(&fs::read(&target).expect("read initial report"))
                .expect("valid initial json");
        assert_eq!(parsed["status"], "running");
        assert!(report_tmp_entries(target.parent().unwrap()).is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let mut updated = empty_report();
        updated.status = "passed";
        write_report(&target, &updated).expect("atomic overwrite");
        let parsed_updated: serde_json::Value =
            serde_json::from_slice(&fs::read(&target).expect("read updated report"))
                .expect("valid updated json");
        assert_eq!(parsed_updated["status"], "passed");
        assert!(report_tmp_entries(target.parent().unwrap()).is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let blocking_dir = dir.path().join("blocked-report.json");
        fs::create_dir(&blocking_dir).expect("create blocking dir");
        let err = write_report(&blocking_dir, &updated)
            .expect_err("rename over existing directory must fail");
        assert_eq!(err.code, "acp_report_write_failed");
        assert!(
            report_tmp_entries(dir.path()).is_empty(),
            "failed write_report must remove sibling .tmp. files"
        );

        let invalid = write_report(Path::new(""), &updated)
            .expect_err("empty report path must fail with acp_report_write_failed");
        assert_eq!(invalid.code, "acp_report_write_failed");

        let file_as_parent = dir.path().join("file-parent");
        fs::write(&file_as_parent, b"blocker").expect("create blocking parent file");
        let dir_err = write_report(&file_as_parent.join("report.json"), &updated)
            .expect_err("non-directory parent must fail with acp_report_directory_failed");
        assert_eq!(dir_err.code, "acp_report_directory_failed");
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by acp_lifecycle tests"]
    fn write_report_bare_relative_helper() {
        if std::env::var_os("VIBEX_ACP_REPORT_BARE_RELATIVE").is_none() {
            return;
        }
        let path = Path::new("report.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        let mut report = empty_report();
        report.status = "passed";
        write_report(path, &report).expect("bare relative write_report must succeed");
    }

    #[test]
    fn write_report_supports_bare_relative_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "acp_lifecycle::tests::write_report_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_ACP_REPORT_BARE_RELATIVE", "1")
            .output()
            .expect("run acp report bare relative helper");
        assert!(
            output.status.success(),
            "acp report bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let written = dir.path().join("report.json");
        let parsed: serde_json::Value =
            serde_json::from_slice(&fs::read(&written).expect("read bare relative report"))
                .expect("valid json");
        assert_eq!(parsed["status"], "passed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&written).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(report_tmp_entries(dir.path()).is_empty());
    }

    #[cfg(unix)]
    fn write_test_executable(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let path = dir.join(name);
        fs::write(&path, body).expect("write test executable");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
            .expect("chmod test executable");
        path
    }

    #[cfg(unix)]
    #[test]
    fn command_version_returns_first_trimmed_line_and_propagates_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ok_bin = write_test_executable(
            dir.path(),
            "ok-version.sh",
            "#!/bin/sh\nprintf '  opencode 1.2.3  \\nignored second line\\n'\n",
        );
        assert_eq!(command_version(&ok_bin).expect("version"), "opencode 1.2.3");

        let failing_bin =
            write_test_executable(dir.path(), "fail-version.sh", "#!/bin/sh\nexit 2\n");
        let err = command_version(&failing_bin).expect_err("non-zero exit must fail");
        assert_eq!(err.code, "acp_version_probe_failed");

        let missing_err = command_version(&dir.path().join("does-not-exist"))
            .expect_err("missing binary must fail");
        assert_eq!(missing_err.code, "acp_version_probe_failed");
    }

    #[cfg(unix)]
    #[test]
    fn command_version_drains_over_128_kib_verbose_output_without_deadlock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let noisy_bin = write_test_executable(
            dir.path(),
            "noisy-version.sh",
            "\
#!/bin/sh
printf 'opencode 9.9.9\\n'
chunk='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'
chunk=\"$chunk$chunk$chunk$chunk\"
i=0
while [ \"$i\" -lt 768 ]; do
    printf '%s' \"$chunk\"
    i=$((i + 1))
done
",
        );
        let version = command_version_within(&noisy_bin, Duration::from_secs(5))
            .expect("verbose version output must not pipe-deadlock");
        assert_eq!(version, "opencode 9.9.9");
    }

    #[cfg(unix)]
    #[test]
    fn command_version_within_times_out_hanging_binary_with_probe_failed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let hanging_bin =
            write_test_executable(dir.path(), "hang-version.sh", "#!/bin/sh\nexec sleep 30\n");
        let started = Instant::now();
        let err = command_version_within(&hanging_bin, Duration::from_millis(150))
            .expect_err("hanging binary must time out");
        assert_eq!(err.code, "acp_version_probe_failed");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "hanging version probe was not killed and reaped promptly"
        );
    }

    #[test]
    fn command_version_configures_null_stdin_no_window_pdeathsig_and_bounded_drain() {
        let source = include_str!("acp_lifecycle.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("acp_lifecycle.rs test boundary");
        assert!(production.contains("stdin(Stdio::null())"));
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("sanitize_inherited_appimage_environment"));
        assert!(production.contains("spawn_std_command_with_parent_death_signal"));
        assert!(!production.contains("command.output()"));
    }

    #[test]
    fn acp_lifecycle_temp_root_resolves_tmpdir_home_tmp_enforces_0700_and_cleans_up_on_drop() {
        use std::ffi::OsString;

        let dir = tempfile::tempdir().expect("tempdir");
        let fake_home = dir.path().join("home");
        fs::create_dir_all(&fake_home).unwrap();
        let fallback = dir.path().join("fallback");
        let explicit_tmpdir = dir.path().join("custom-tmpdir");

        assert_eq!(
            acp_lifecycle_temp_base_dir_from(
                Some(explicit_tmpdir.as_os_str().to_os_string()),
                Some(fake_home.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            explicit_tmpdir
        );
        let home_tmp = acp_lifecycle_temp_base_dir_from(
            Some(OsString::from("")),
            Some(fake_home.as_os_str().to_os_string()),
            fallback.clone(),
        );
        assert_eq!(home_tmp, fake_home.join("tmp"));
        assert!(home_tmp.is_dir());
        assert_eq!(
            acp_lifecycle_temp_base_dir_from(None, None, fallback.clone()),
            fallback
        );

        // Explicit remove_now removes the directory before drop.
        let mut explicit = AcpLifecycleTempRoot::create_in(&home_tmp).expect("create temp root");
        let explicit_path = explicit.path().to_path_buf();
        assert!(explicit_path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&explicit_path).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        fs::write(explicit_path.join("marker.txt"), b"ok").unwrap();
        explicit.remove_now();
        assert!(!explicit_path.exists());
        drop(explicit);

        // Dropping without remove_now cleans up automatically (RAII fallback).
        let dropped = AcpLifecycleTempRoot::create_in(&home_tmp).expect("create drop temp root");
        let dropped_path = dropped.path().to_path_buf();
        fs::write(dropped_path.join("marker.txt"), b"ok").unwrap();
        assert!(dropped_path.exists());
        drop(dropped);
        assert!(!dropped_path.exists());
    }
}
