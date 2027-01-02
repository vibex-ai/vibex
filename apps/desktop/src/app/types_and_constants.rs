use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum RuntimeStatus {
    Starting,
    Ready,
    Failed {
        code: String,
        message: String,
    },
    HomeLocked {
        code: String,
        message: String,
        owner: LocalHomeLockOwner,
        action_pending: bool,
        action_error: Option<String>,
    },
    Yielded {
        requester: String,
        awaiting_successor: bool,
        detail: String,
        error: Option<String>,
    },
}

pub(in crate::app) type DesktopHomeYieldMessage = (String, std::sync::mpsc::SyncSender<()>);

pub(in crate::app) struct DesktopHomeControlHooks {
    pub(in crate::app) runtime: Arc<DesktopRuntime>,
    pub(in crate::app) application_id: String,
    pub(in crate::app) tokio_handle: tokio::runtime::Handle,
    pub(in crate::app) parked: Arc<std::sync::atomic::AtomicBool>,
    pub(in crate::app) yield_tx: std::sync::mpsc::Sender<DesktopHomeYieldMessage>,
}

impl HomeOwnerControlHooks for DesktopHomeControlHooks {
    fn inspect(&self) -> HomeOwnerInspection {
        let activity = self.tokio_handle.block_on(self.runtime.activity_summary());
        let local_gateway = self.runtime.local_gateway_record();
        HomeOwnerInspection {
            owner_kind: HomeOwnerKind::Desktop,
            instance_id: String::new(),
            application_id: self.application_id.clone(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            process_id: std::process::id(),
            active_agent_turns: activity.active_agent_turns,
            active_terminals: activity.active_terminals,
            connected_clients: activity.connected_clients,
            is_parked: self.parked.load(std::sync::atomic::Ordering::Acquire),
            can_attach: true,
            can_yield: true,
            local_gateway,
            supervisor: None,
        }
    }

    fn request_yield(&self, force: bool, requester: String) -> HomeYieldOutcome {
        let inspection = self.inspect();
        if !force
            && !inspection.is_parked
            && (inspection.active_agent_turns > 0 || inspection.connected_clients > 0)
        {
            return HomeYieldOutcome::Busy { inspection };
        }
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if self.yield_tx.send((requester, ack_tx)).is_err() {
            return HomeYieldOutcome::Rejected {
                reason: "desktop workbench is shutting down".to_string(),
            };
        }
        match ack_rx.recv_timeout(Duration::from_secs(12)) {
            Ok(()) => HomeYieldOutcome::Yielded,
            Err(_) => HomeYieldOutcome::Rejected {
                reason: "desktop workbench did not finish releasing the home lock in time"
                    .to_string(),
            },
        }
    }

    fn ensure_local_gateway(&self) -> Result<HomeLocalGatewayRecord, String> {
        self.tokio_handle
            .block_on(self.runtime.ensure_local_client_gateway())
            .map_err(|error| format!("{}: {}", error.code, error.message))
    }
}

#[derive(Clone)]
pub(in crate::app) enum SshHomeConflictTarget {
    Provisioning {
        profile_id: String,
    },
    Restore {
        runtime: Box<RegisteredRuntime>,
        profile: Box<SshConnectionProfile>,
        origin: RuntimeConnectOrigin,
    },
}

pub(in crate::app) fn home_owner_kind_display_label(kind: Option<&str>) -> &'static str {
    match kind {
        Some("desktop") => locale::text("Vibex Desktop", "Vibex 桌面端", "Vibex 桌面端"),
        Some("server") => locale::text(
            "Vibex Background Server",
            "Vibex 后台服务",
            "Vibex 背景服務",
        ),
        Some("tui") => locale::text("Vibex TUI", "Vibex 终端 (TUI)", "Vibex 終端 (TUI)"),
        _ => locale::text(
            "Another Vibex instance",
            "另一个 Vibex 实例",
            "另一個 Vibex 實例",
        ),
    }
}

pub(in crate::app) use crate::config_scope::{
    ConfigScopeState, ConfigScopeTier, UsageRuntimeFilter, matches_global_search_host_filter,
    parse_global_search_host_filter,
};
pub(in crate::app) use crate::runtime_pool::{
    DesktopRemoteClient, MAX_AUTO_CONNECT_REMOTES, RemoteRuntimeKind, RuntimeAttentionReason,
    RuntimeConnectionPool, RuntimeConnectionState, RuntimeRouteBadge, credential_with_local_port,
    select_auto_connect_candidates,
};
pub(in crate::app) use crate::sidebar_aggregate::{
    AggregatedSidebarModel, CrossInstanceAttentionItem, FocalSidebarSummary, RuntimeDescriptor,
    RuntimeShortcutAction, ScopedId, build_aggregated_sidebar_summary_model,
    format_offline_relative_age, resolve_runtime_shortcut, scoped_element_id,
};
pub(in crate::app) use crate::sidebar_mirror::{
    BotRuntimeMirror, CACHE_FLUSH_DEBOUNCE, RuntimeSidebarMirror, SidebarMirrorRegistry,
    SidebarProjectMirror, SidebarSessionMirror, SidebarWorkspaceMirror,
    collect_bot_created_session_ids, collect_bot_managed_session_mirrors, fetch_runtime_bot_mirror,
    fetch_runtime_sidebar_mirror, parse_mirrored_session_state, write_cache_atomic,
};
pub(in crate::app) use crate::sidebar_store::{
    PendingRemoteSidebarMutation, RuntimeSidebarStore, SidebarRuntimeRenderContext,
};

/// Which stage of the runtime manager panel is showing. The panel keeps one
/// floating surface and swaps its body, so management never stacks overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum RuntimeManagerStage {
    List,
    Detail,
}

pub(in crate::app) const SSH_PROFILE_RUNTIME_ID_PREFIX: &str = "ssh-profile:";

pub(in crate::app) fn pending_ssh_runtime_id(profile_id: &str) -> String {
    format!("{SSH_PROFILE_RUNTIME_ID_PREFIX}{profile_id}")
}

pub(in crate::app) fn parse_pending_ssh_runtime_id(id: &str) -> Option<&str> {
    id.strip_prefix(SSH_PROFILE_RUNTIME_ID_PREFIX)
}

/// Tracks an SSH profile temporarily unbound from its previous `runtime_id`
/// while automatically reconnecting to a newly chosen runtime data directory.
#[derive(Debug, Clone)]
pub(in crate::app) struct SshDataDirReconnectState {
    pub(in crate::app) previous_runtime_id: Option<String>,
    pub(in crate::app) previous_auto_connect: Option<bool>,
    pub(in crate::app) restore_single_scope: bool,
    pub(in crate::app) restore_selected_tab: bool,
    pub(in crate::app) last_error: Option<String>,
    pub(in crate::app) pending_home_conflict: Option<(Option<RemoteHomeInspection>, bool)>,
}

/// Why a remote runtime is being connected: the first frame of a session, or
/// an operator switching authorities. Only the boot case may fall back to the
/// embedded runtime, because only the boot case has nothing installed yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum RuntimeConnectOrigin {
    Boot,
    Switch,
}

/// Sidebar authority key for a paired server, derived from the credential so
/// the arrangement survives reconnects to the same runtime.
pub(in crate::app) fn remote_authority_key(credential: &DesktopRemoteCredential) -> String {
    format!("server:{}", credential.expected_server_id)
}

/// What a provisioning start task is doing before its service exists.
///
/// `resolve_ssh_profile_provisioning` runs three slow things — the SSH
/// environment probe, the signed-manifest fetch, and a ~38 MB artifact
/// download — before `ProvisioningService::start`. That window used to show
/// nothing at all: the progress dialog only ever rendered a coordinator
/// snapshot, and the coordinator is created after all of it. On a slow link
/// the reader clicked Connect and watched an unchanged row for minutes.
///
/// The task runs on Tokio and has no `AsyncApp`, so it publishes here and a
/// foreground poller turns the latest stage into the dialog's snapshot.
#[derive(Debug, Clone)]
pub(in crate::app) struct PreparingStage {
    pub(in crate::app) step: ProvisioningStep,
    pub(in crate::app) detail: String,
}

impl Default for PreparingStage {
    fn default() -> Self {
        Self {
            step: ProvisioningStep::ResolvingHost,
            detail: locale::text(
                "Resolving the host and reading its SSH configuration…",
                "正在解析主机并读取 SSH 配置…",
                "正在解析主機並讀取 SSH 設定…",
            )
            .to_string(),
        }
    }
}

impl PreparingStage {
    pub(in crate::app) fn new(step: ProvisioningStep, detail: impl Into<String>) -> Self {
        Self {
            step,
            detail: detail.into(),
        }
    }
}

/// Attempt id used by the preparing placeholder.
///
/// The coordinator hands out its own ids starting at 1, so this can never
/// collide with a real attempt: when the service starts, its first snapshot
/// replaces the placeholder instead of being mistaken for a second attempt.
pub(in crate::app) const PREPARING_ATTEMPT_ID: u64 = 0;

/// Publishes a start task's stage for the dialog to pick up.
///
/// Best-effort by design: a poisoned lock means the workbench dropped the
/// handle mid-run, and losing a detail line must never fail the deployment.
pub(in crate::app) fn publish_preparing_stage(
    stage: &std::sync::Mutex<PreparingStage>,
    next: PreparingStage,
) {
    if let Ok(mut stage) = stage.lock() {
        *stage = next;
    }
}

/// The steps a WSL runtime deployment reports.
///
/// WSL has no SSH hop and no tunnel, so its sequence is its own rather than the
/// nine SSH provisioning steps. It starts before the provisioner exists — the
/// distro HOME read, the manifest, and the artifact download — which is exactly
/// the window in which the click used to look inert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum WslProvisioningStep {
    PreparingDistro,
    CheckingEnvironment,
    FetchingManifest,
    DownloadingRuntime,
    InstallingRuntime,
    StartingRuntime,
    WaitingForForwarding,
    Pairing,
    Connecting,
    Ready,
}

impl WslProvisioningStep {
    pub(in crate::app) const ALL: [Self; 10] = [
        Self::PreparingDistro,
        Self::CheckingEnvironment,
        Self::FetchingManifest,
        Self::DownloadingRuntime,
        Self::InstallingRuntime,
        Self::StartingRuntime,
        Self::WaitingForForwarding,
        Self::Pairing,
        Self::Connecting,
        Self::Ready,
    ];

    pub(in crate::app) fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .unwrap_or(0)
    }

    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::PreparingDistro => locale::text("Prepare distro", "准备发行版", "準備發行版"),
            Self::CheckingEnvironment => locale::text("Check environment", "检查环境", "檢查環境"),
            Self::FetchingManifest => {
                locale::text("Fetch manifest", "获取发布清单", "取得發行清單")
            }
            Self::DownloadingRuntime => {
                locale::text("Download runtime", "下载运行时", "下載執行階段")
            }
            Self::InstallingRuntime => {
                locale::text("Install runtime", "安装运行时", "安裝執行階段")
            }
            Self::StartingRuntime => locale::text("Start runtime", "启动运行时", "啟動執行階段"),
            Self::WaitingForForwarding => {
                locale::text("Wait for forwarding", "等待端口转发", "等待連接埠轉送")
            }
            Self::Pairing => locale::text("Pair", "配对", "配對"),
            Self::Connecting => locale::text("Connect", "连接", "連線"),
            Self::Ready => locale::text("Ready", "就绪", "就緒"),
        }
    }

    pub(in crate::app) fn from_stage(stage: WslProvisionStage) -> Self {
        match stage {
            WslProvisionStage::ProbingEnvironment => Self::CheckingEnvironment,
            WslProvisionStage::InstallingRuntime => Self::InstallingRuntime,
            WslProvisionStage::StartingRuntime => Self::StartingRuntime,
            WslProvisionStage::WaitingForForwarding => Self::WaitingForForwarding,
            WslProvisionStage::Pairing => Self::Pairing,
            WslProvisionStage::Connecting => Self::Connecting,
            WslProvisionStage::Ready => Self::Ready,
        }
    }
}

/// The latest stage a WSL deployment task reached.
///
/// The task runs on Tokio and has no `AsyncApp`; it publishes here and the
/// workbench's foreground poller turns the latest value into the progress
/// dialog's snapshot.
#[derive(Debug, Clone)]
pub(in crate::app) struct WslProvisioningStage {
    pub(in crate::app) step: WslProvisioningStep,
    pub(in crate::app) detail: String,
}

impl Default for WslProvisioningStage {
    fn default() -> Self {
        Self {
            step: WslProvisioningStep::PreparingDistro,
            detail: locale::text(
                "Reading the distro's HOME…",
                "正在读取发行版的 HOME…",
                "正在讀取發行版的 HOME…",
            )
            .to_string(),
        }
    }
}

impl WslProvisioningStage {
    pub(in crate::app) fn new(step: WslProvisioningStep, detail: impl Into<String>) -> Self {
        Self {
            step,
            detail: detail.into(),
        }
    }
}

/// Publishes a WSL deployment task's stage for the progress dialog.
///
/// Best-effort for the same reason as [`publish_preparing_stage`]: a poisoned
/// lock means the workbench dropped the handle, and a missing detail line must
/// never fail the deployment.
pub(in crate::app) fn publish_wsl_provisioning_stage(
    stage: &std::sync::Mutex<WslProvisioningStage>,
    next: WslProvisioningStage,
) {
    if let Ok(mut stage) = stage.lock() {
        *stage = next;
    }
}

/// One WSL deployment attempt, as the Connections page renders it.
#[derive(Debug, Clone)]
pub(in crate::app) struct WslProvisioningSnapshot {
    pub(in crate::app) attempt_id: u64,
    pub(in crate::app) distro: String,
    /// The port this attempt installs and starts on. Retrying from the
    /// progress dialog must keep it; picking a new one belongs to the add
    /// dialog, where the reader can see the port they chose.
    pub(in crate::app) port: u16,
    pub(in crate::app) step: WslProvisioningStep,
    pub(in crate::app) status: ProvisioningStatus,
    pub(in crate::app) detail: Option<String>,
    pub(in crate::app) error: Option<String>,
}

impl WslProvisioningSnapshot {
    pub(in crate::app) fn running(attempt_id: u64, distro: String, port: u16) -> Self {
        Self {
            attempt_id,
            distro,
            port,
            step: WslProvisioningStep::PreparingDistro,
            status: ProvisioningStatus::Running,
            detail: Some(WslProvisioningStage::default().detail),
            error: None,
        }
    }
}

/// The detail line a WSL provisioner stage publishes.
pub(in crate::app) fn wsl_provision_stage_detail(stage: WslProvisionStage) -> &'static str {
    match stage {
        WslProvisionStage::ProbingEnvironment => locale::text(
            "Checking the WSL environment…",
            "正在检查 WSL 环境…",
            "正在檢查 WSL 環境…",
        ),
        WslProvisionStage::InstallingRuntime => locale::text(
            "Installing the runtime in the distro…",
            "正在发行版中安装运行时…",
            "正在發行版中安裝執行階段…",
        ),
        WslProvisionStage::StartingRuntime => locale::text(
            "Starting the runtime in the distro…",
            "正在发行版中启动运行时…",
            "正在發行版中啟動執行階段…",
        ),
        WslProvisionStage::WaitingForForwarding => locale::text(
            "Waiting for WSL2 localhost forwarding…",
            "正在等待 WSL2 本地端口转发…",
            "正在等待 WSL2 本機連接埠轉送…",
        ),
        WslProvisionStage::Pairing => locale::text(
            "Pairing this desktop with the runtime…",
            "正在将此桌面端与运行时配对…",
            "正在將此桌面端與執行階段配對…",
        ),
        WslProvisionStage::Connecting => locale::text(
            "Connecting to the runtime…",
            "正在连接运行时…",
            "正在連線執行階段…",
        ),
        WslProvisionStage::Ready => locale::text("Runtime ready", "运行时已就绪", "執行階段已就緒"),
    }
}

pub(in crate::app) struct ForkSessionNotification;

pub(in crate::app) struct AdHocSplitPaneLimitNotification;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum SidebarPaneDropOutcome {
    Applied,
    PaneLimitReached,
    Ignored,
}

/// Why an Alt-click left the reader on a split that is already full.
pub(in crate::app) fn ad_hoc_split_pane_limit_notice() -> String {
    let limit = vibex_desktop_model::SESSION_GROUP_PANE_LIMIT;
    locale::text(
        "This split already has the most panes it can hold ({limit}).",
        "此分屏的面板数已达上限（{limit}）。",
        "此分割的面板數已達上限（{limit}）。",
    )
    .replace("{limit}", &limit.to_string())
}

pub(in crate::app) struct AmbiguousMessageSubmissionNotification;

pub(in crate::app) struct PersistenceNotification;

pub(in crate::app) struct SettingsOperationNotification;

pub(in crate::app) struct ArchiveUndoNotification;

#[derive(Clone, Debug)]
pub(in crate::app) enum ArchiveUndoTarget {
    Folder {
        folder_id: String,
        name: String,
        session_count: usize,
    },
    Group {
        group_id: String,
        name: String,
        session_count: usize,
    },
    Sessions {
        session_ids: Vec<VibexSessionId>,
    },
}

#[derive(Clone, Debug)]
pub(in crate::app) struct ArchiveUndoNotice {
    pub(in crate::app) target: ArchiveUndoTarget,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(in crate::app) enum ArchivedSortOrder {
    #[default]
    Archived,
    Active,
    Created,
}

pub(in crate::app) struct ArchivedSessionPreviewState {
    pub(in crate::app) session: AgentSession,
    pub(in crate::app) loading: bool,
    pub(in crate::app) loading_older: bool,
    pub(in crate::app) has_older: bool,
    pub(in crate::app) oldest_sequence: Option<i64>,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) items: Vec<TimelineItem>,
    pub(in crate::app) generation: u64,
    pub(in crate::app) task: Option<Task<()>>,
}

/// Replace-by-id marker for the runtime manager's failure hint.
///
/// One id for every failure the registry reports keeps the newest reason on
/// screen instead of stacking a queue of them.
pub(in crate::app) struct RuntimeRegistryNotification;

/// Replace-by-id marker for a failed runtime action's hint.
///
/// One id for every failure reported by the runtime manager keeps the newest
/// reason on screen instead of stacking a queue of them.
pub(in crate::app) struct RuntimeNoteErrorNotification;

/// Replace-by-id marker for the hint that reports a live-event gap.
///
/// A gap is a one-off account of a stream that fell behind and has already been
/// re-read, so it is announced the moment it is repaired and never waits in the
/// manager's note line. One id keeps a second gap from stacking a second card.
pub(in crate::app) struct LiveStreamLaggedNotification;

/// Replace-by-id marker for the hint that reports a normalized conversation
/// mode.
///
/// The authority replaces a mode the Agent's resolved model cannot run before
/// it persists the selection, so the picker briefly showed a value the binding
/// never received. One id keeps a reader who reselects the same mode from
/// stacking copies of the explanation.
pub(in crate::app) struct RuntimeModeNormalizedNotification;

/// Replace-by-id marker for the new-session dialog's failure hint.
///
/// One id for every reason the dialog reports keeps the newest one on screen
/// instead of stacking a queue of them.
pub(in crate::app) struct NewSessionErrorNotification;

/// Replace-by-id marker for the hint that stops a session being created on an
/// Agent that is still downloading.
///
/// The card is a refusal, not a result: it names the Agent, says where the
/// download can be watched, and leaves the draft where it was. One id keeps a
/// reader pressing Enter on the same chip from stacking copies of it.
pub(in crate::app) struct NewSessionAgentDownloadingNotification;

/// Replace-by-id marker for one session's Agent failure hint.
///
/// One failed turn reaches the workbench more than once: as the error item on
/// its timeline and as the send that was waiting on it. Keying every report to
/// the session makes them one card, while a failure in another session keeps a
/// card of its own.
pub(in crate::app) struct AgentFailureNotification;

/// The tone a settings operation result is announced with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SettingsOperationTone {
    Success,
    Error,
    /// A tip rather than a result: the answer to a control that refused to act,
    /// saying which action would let it act.
    Info,
}

/// One settings operation result, announced as a light hint on the notification
/// layer.
///
/// The result answers something the user just asked for — an update check that
/// stopped, a proxy that was rejected, storage that was cleared — so it belongs
/// on the notification layer rather than in a page banner that the next
/// operation would have to remember to clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SettingsOperationNotice {
    pub(in crate::app) tone: SettingsOperationTone,
    pub(in crate::app) message: String,
}

impl SettingsOperationNotice {
    pub(in crate::app) fn success(message: impl Into<String>) -> Self {
        Self {
            tone: SettingsOperationTone::Success,
            message: message.into(),
        }
    }

    pub(in crate::app) fn error(message: impl Into<String>) -> Self {
        Self {
            tone: SettingsOperationTone::Error,
            message: message.into(),
        }
    }

    /// A tip shown in answer to a control that is not available yet.
    pub(in crate::app) fn info(message: impl Into<String>) -> Self {
        Self {
            tone: SettingsOperationTone::Info,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ReleaseChannel {
    Preview,
    ReleaseCandidate,
    Stable,
}

pub(in crate::app) const WORKBENCH_NAVIGATION_LIMIT: usize = 60;
/// Upper bound on waiting for a retired local runtime to release its home lock
/// before the embedded runtime is booted again.
pub(in crate::app) const RUNTIME_RETIRE_WAIT: Duration = Duration::from_secs(5);
/// Height of the window chrome strip. The bar floats above the shell, so any
/// column that must not underlap it reserves this much room at its top.
pub(crate) const TITLE_BAR_HEIGHT: f32 = 38.0;
/// Chrome control metrics: square controls, a tight gap inside a group, a wider
/// gap between groups, and the cluster's inset from the window edge.
pub(in crate::app) const TITLE_BAR_CONTROL_SIZE: f32 = 24.0;
pub(in crate::app) const TITLE_BAR_CONTROL_ICON_SIZE: f32 = 16.0;
pub(in crate::app) const TITLE_BAR_CONTROL_GAP: f32 = 2.0;
pub(in crate::app) const TITLE_BAR_GROUP_GAP: f32 = 8.0;
pub(in crate::app) const TITLE_BAR_CLUSTER_PAD: f32 = 10.0;
pub(in crate::app) const TITLE_BAR_COLLAPSED_SIDEBAR_WIDTH: f32 = 112.0;
pub(in crate::app) const SIDEBAR_PROJECT_LOGO_DIRECTORY: &str = "project-icons";
pub(in crate::app) const SIDEBAR_LOGO_DISPLAY_SIZE: f32 = 14.0;
pub(in crate::app) const SIDEBAR_PROJECT_LOGO_DISPLAY_SIZE: f32 = 16.0;
pub(in crate::app) const SIDEBAR_WORKSPACE_STATUS_TOP_OFFSET: f32 = 4.0;
pub(in crate::app) const SIDEBAR_ICON_TITLE_GAP: f32 = 4.0;
pub(in crate::app) const SIDEBAR_PROJECT_ICON_SLOT_SIZE: f32 = 30.0;
pub(in crate::app) const SIDEBAR_WORKSPACE_SESSION_INDENT: f32 = 28.0;
pub(in crate::app) const SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG: f32 = 8.0;
pub(in crate::app) const SIDEBAR_ROW_ICON_SLOT_OVERHANG: f32 = -8.0;
pub(in crate::app) const SIDEBAR_PROJECT_LOGO_IMAGE_SIZE: u32 = 256;
pub(in crate::app) const SIDEBAR_PROJECT_LOGO_MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
pub(in crate::app) const SIDEBAR_PROJECT_LOGO_MAX_SOURCE_PIXELS: u64 = 40_000_000;
pub(in crate::app) const TITLE_BAR_NARROW_WINDOW_CONTROL_WIDTH: f32 = 36.0;
pub(in crate::app) const TITLE_BAR_WIDE_WINDOW_CONTROL_WIDTH: f32 = 44.0;
pub(in crate::app) const TITLE_BAR_SESSION_TITLE_MAX_WIDTH: f32 = 320.0;
/// The capability pill and the actions button sit beside the title inside the
/// heading's budget, so the heading allows for both rather than letting the
/// pill squeeze a long title to nothing.
pub(in crate::app) const TITLE_BAR_SESSION_HEADING_EXTRA_WIDTH: f32 = 32.0 + 62.0 + 24.0;
pub(in crate::app) const TITLE_BAR_SESSION_MENU_WIDTH: f32 = 220.0;
/// Deferred paint priority for the title-bar update panel.
///
/// The panel hangs below the strip, which hides its horizontal overflow, so it
/// has to be deferred to escape that content mask. It is chrome, not a
/// decision layer: it belongs below every dialog (`10 + layer`, and a
/// stackable one climbs from there), so an update that lands while Settings is
/// open never covers the modal. Below the dialogs and above nothing else, the
/// first free slot is the one the git-history event relay already takes.
pub(in crate::app) const UPDATE_PANEL_PRIORITY: usize = 3;
// A dialog bands from `10 + layer`, so the panel's slot has to stay under it.
const _: () = assert!(UPDATE_PANEL_PRIORITY < 10);
/// The runtime manager rides one floating panel whose list stage follows the
/// sidebar instance switcher trigger box width (with a safe minimum floor) and
/// expands to at least `400px` for the detail stage, so management never stacks
/// overlays.
pub(in crate::app) const RUNTIME_MANAGER_SWITCHER_MIN_WIDTH: f32 = 220.0;
pub(in crate::app) const RUNTIME_MANAGER_PANEL_WIDTH: f32 = 400.0;
pub(in crate::app) const RUNTIME_MANAGER_PANEL_MAX_HEIGHT: f32 = 520.0;

pub(in crate::app) fn runtime_manager_list_panel_width(
    measured_trigger_width: Option<f32>,
    sidebar_width: f32,
    single_host: bool,
) -> f32 {
    if let Some(width) = measured_trigger_width.filter(|w| *w > 1.0) {
        return width.max(RUNTIME_MANAGER_SWITCHER_MIN_WIDTH);
    }
    // Fallback before the first prepaint: subtract the 1px right border and
    // `top_nav`'s horizontal padding (`px_4` = 16px per side), plus the 36px
    // `+` button and 6px gap when only the local host is configured.
    let inner = sidebar_width - 1.0 - 32.0 - if single_host { 42.0 } else { 0.0 };
    inner.max(RUNTIME_MANAGER_SWITCHER_MIN_WIDTH)
}

#[cfg(test)]
pub(in crate::app) fn runtime_shortcut_target_id_for_ids<'a>(
    digit: usize,
    remote_ids: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    match digit {
        1 => Some(LOCAL_RUNTIME_ID.to_string()),
        2..=9 => remote_ids.into_iter().nth(digit - 2).map(str::to_string),
        _ => None,
    }
}
/// Resolves the bundled SVG icon path for an instance, matching the OS/host
/// mapping used by `vibex_topbar_ui::runtime_manager::runtime_icon_src`.
pub(in crate::app) fn runtime_os_icon_path(
    os_kind: vibex_topbar_ui::RuntimeOsKind,
    is_local: bool,
) -> &'static str {
    match os_kind {
        vibex_topbar_ui::RuntimeOsKind::Wsl => "icons/vibex/terminal.svg",
        vibex_topbar_ui::RuntimeOsKind::Windows => "icons/vibex/os-windows.svg",
        vibex_topbar_ui::RuntimeOsKind::MacOs => "icons/vibex/laptop.svg",
        vibex_topbar_ui::RuntimeOsKind::Linux | vibex_topbar_ui::RuntimeOsKind::Unknown => {
            if is_local {
                "icons/vibex/monitor.svg"
            } else {
                "icons/vibex/server.svg"
            }
        }
    }
}
pub(in crate::app) const TITLE_BAR_SESSION_MENU_TITLE_MAX_CHARS: usize = 16;
pub(in crate::app) const SIDEBAR_FLOATING_MAX_WIDTH: f32 = 320.0;
pub(in crate::app) const SIDEBAR_FLOATING_VIEWPORT_RATIO: f32 = 0.88;
pub(in crate::app) const WORKBENCH_MIN_CENTER_WIDTH: f32 = 320.0;
pub(in crate::app) const WORKBENCH_PREVIEW_MIN_CENTER_WIDTH: f32 = 240.0;
/// Remaining session column width at which dragging the editor's left seam
/// further left snaps into editor full screen.
pub(in crate::app) const PREVIEW_DRAG_FULLSCREEN_EDGE_THRESHOLD: f32 = 32.0;
pub(in crate::app) const SIDEBAR_PANEL_MIN_WIDTH: f32 = 256.0;
pub(in crate::app) const PREVIEW_TERMINAL_TITLE: &str = "Vibex Shell";
pub(in crate::app) const SIDEBAR_PANEL_MAX_WIDTH: f32 = 480.0;
pub(in crate::app) const SIDEBAR_PANEL_VIEWPORT_RATIO: f32 = 0.45;
pub(in crate::app) const SIDEBAR_RESIZE_HANDLE_WIDTH: f32 = 12.0;
pub(in crate::app) const SIDEBAR_RESIZE_KEYBOARD_STEP: f32 = 16.0;
pub(in crate::app) const PREVIEW_PANEL_MIN_WIDTH: f32 = 360.0;
/// The detached preview window opens wide enough for the tab strip and the
/// side-by-side split the panel already supports.
pub(in crate::app) const PREVIEW_WINDOW_WIDTH: f32 = 1080.0;
pub(in crate::app) const PREVIEW_WINDOW_HEIGHT: f32 = 760.0;
pub(in crate::app) const PREVIEW_WINDOW_MIN_WIDTH: f32 = 360.0;
pub(in crate::app) const PREVIEW_WINDOW_MIN_HEIGHT: f32 = 320.0;
pub(in crate::app) const RIGHT_RAIL_PANEL_MIN_WIDTH: f32 = 224.0;
pub(in crate::app) const RIGHT_RAIL_PANEL_MAX_WIDTH: f32 = 720.0;
pub(in crate::app) const RIGHT_RAIL_PANEL_VIEWPORT_RATIO: f32 = 0.57;
pub(in crate::app) const RIGHT_PANEL_RESIZE_HANDLE_WIDTH: f32 = 12.0;
pub(in crate::app) const RIGHT_PANEL_RESIZE_KEYBOARD_STEP: f32 = 16.0;
/// Corner radius for the inset right-side editor and integrated panel cards.
pub(in crate::app) const RIGHT_PANEL_INSET_RADIUS: f32 = 10.0;
/// Horizontal breathing gap separating each inset right panel from its neighbor.
pub(in crate::app) const RIGHT_PANEL_INSET_GAP: f32 = 8.0;
/// Top inset below the floating title bar chrome for the right panel cards.
pub(in crate::app) const RIGHT_PANEL_INSET_TOP: f32 = 4.0;
/// Bottom inset above the window edge for the right panel cards.
pub(in crate::app) const RIGHT_PANEL_INSET_BOTTOM: f32 = 8.0;
/// Gap between an inset right panel and the right activity bar frame; paired
/// with the bar's 4px side padding around 32px buttons, this yields an 8px
/// visual separation matching `RIGHT_PANEL_INSET_GAP`.
pub(in crate::app) const RIGHT_PANEL_ACTIVITY_BAR_GAP: f32 = 4.0;
pub(in crate::app) const COMPOSER_TERMINAL_DEFAULT_HEIGHT_PX: f32 = 288.0;
pub(in crate::app) const COMPOSER_TERMINAL_MIN_HEIGHT_PX: f32 = 160.0;
pub(in crate::app) const COMPOSER_TERMINAL_MAX_HEIGHT_INSET_PX: f32 = 224.0;
pub(in crate::app) const COMPOSER_TERMINAL_RESIZE_HANDLE_HEIGHT_PX: f32 = 10.0;
/// The Composer's bottom terminal panel slides the input up by this long.
pub(in crate::app) const COMPOSER_TERMINAL_PANEL_TRANSITION_DURATION: Duration =
    Duration::from_millis(200);
pub(in crate::app) const RIGHT_ACTIVITY_BAR_WIDTH: f32 = 40.0;
pub(in crate::app) const RIGHT_ACTIVITY_BUTTON_SIZE: f32 = 32.0;
pub(in crate::app) const RIGHT_ACTIVITY_ITEM_GAP: f32 = 4.0;
pub(in crate::app) const RIGHT_ACTIVITY_BAR_VERTICAL_PADDING: f32 = 8.0;
/// How much of the session page's own tone is left around the embedded terminal
/// window, so the window reads as inset rather than filling the column.
pub(in crate::app) const SESSION_TERMINAL_FRAME_INSET: f32 = 8.0;
/// The embedded terminal window's corner radius.
pub(in crate::app) const SESSION_TERMINAL_WINDOW_RADIUS: f32 = 10.0;
pub(in crate::app) const SIDEBAR_INLINE_TRANSITION_DURATION: Duration = Duration::from_millis(200);
pub(in crate::app) const SIDEBAR_FLOATING_TRANSITION_DURATION: Duration =
    Duration::from_millis(200);
pub(in crate::app) const SIDEBAR_REORDER_TRANSITION_DURATION: Duration = Duration::from_millis(160);
pub(in crate::app) const SIDEBAR_REORDER_ROW_HEIGHT: f32 = 32.0;
/// How many stacked Agent avatars a session group row shows before the `+N`
/// ellipsis chip. Matches the product limit for the group row.
pub(in crate::app) const SESSION_GROUP_AVATAR_LIMIT: usize = 5;
/// Display size of a monochrome Agent mark inside a group avatar.
pub(in crate::app) const SESSION_GROUP_AVATAR_LOGO_SIZE: f32 = 14.5;
/// Edge length of one group avatar, matching the kit's `xsmall` size.
pub(in crate::app) const SESSION_GROUP_AVATAR_SIZE: f32 = 18.0;
/// How far consecutive avatars overlap.
pub(in crate::app) const SESSION_GROUP_AVATAR_OVERLAP: f32 = 7.0;
/// Width of the guard band over a group split's divider, and how far it starts
/// before the seam.
///
/// Both mirror the divider's own grab band as base lays it out: a one-pixel
/// line plus four pixels of padding on each side, positioned four pixels before
/// the seam. The guard therefore covers exactly the band that starts a resize,
/// so a press can never cover one and not the other.
pub(in crate::app) const SESSION_GROUP_SPLIT_GUARD_WIDTH: f32 = 9.0;
pub(in crate::app) const SESSION_GROUP_SPLIT_GUARD_INSET: f32 = 4.0;
/// How a group pane's frame is weighted in each state.
///
/// A split stacks hairlines on one seam — every pane's own frame plus the
/// resize handle's line between them — so the authored `border` weight reads
/// as a hard divider rather than a card edge. The resting frame therefore
/// paints a third of it and the seam lands near a single hairline. Hover
/// answers "which pane would take a click" while the pointer travels, and it
/// brightens that same line. The selected pane is deliberately not marked
/// here: it says so inside its own content, where the keyboard actually goes.
pub(in crate::app) const SESSION_GROUP_PANE_FRAME_REST_WEIGHT: f32 = 0.35;
pub(in crate::app) const SESSION_GROUP_PANE_FRAME_HOVER_WEIGHT: f32 = 2.2;
pub(in crate::app) const SIDEBAR_PROJECT_GROUP_GAP: f32 = 12.0;
pub(in crate::app) const SIDEBAR_TOP_NAV_HOVER_TRACK: &str = "sidebar-top-nav";
pub(in crate::app) const SIDEBAR_SESSION_LIST_HOVER_TRACK: &str = "sidebar-session-list";

/// Ghost-style button variant with a transparent hover surface so a shared
/// sliding hover highlight behind the navigation list acts as the sole hover
/// fill while preserving the selected/active fill and foreground tokens.
pub(in crate::app) fn sidebar_nav_ghost_variant(
    cx: &App,
) -> gpui_component::button::ButtonCustomVariant {
    let is_dark = cx.theme().is_dark();
    let active_bg = if theme::sidebar_frosted_glass_enabled() {
        theme::sidebar_frosted_control_surface(is_dark)
    } else {
        cx.theme().secondary_active
    };
    gpui_component::button::ButtonCustomVariant::new(cx)
        .color(cx.theme().transparent)
        .foreground(cx.theme().secondary_foreground)
        .hover_foreground(cx.theme().accent_foreground)
        .hover(cx.theme().transparent)
        .active(active_bg)
}

/// Ghost button variant for controls sitting on the left sidebar surface.
///
/// Uses translucent frosted-glass hover and active/selected washes when sidebar
/// frosted glass is active, and falls back to the kit's standard `Ghost`
/// variant otherwise.
pub(in crate::app) fn sidebar_ghost_variant(cx: &App) -> gpui_component::button::ButtonVariant {
    if theme::sidebar_frosted_glass_enabled() {
        let is_dark = cx.theme().is_dark();
        gpui_component::button::ButtonVariant::Custom(
            gpui_component::button::ButtonCustomVariant::new(cx)
                .color(cx.theme().transparent)
                .foreground(cx.theme().foreground)
                .hover_foreground(cx.theme().accent_foreground)
                .hover(theme::sidebar_frosted_control_hover(is_dark))
                .active(theme::sidebar_frosted_control_surface(is_dark)),
        )
    } else {
        gpui_component::button::ButtonVariant::Ghost
    }
}
pub(in crate::app) const SIDEBAR_PROJECT_REORDER_GAP: f32 = 12.0;
pub(in crate::app) const SIDEBAR_PROJECT_CONTENT_GAP: f32 = 4.0;
pub(in crate::app) const SIDEBAR_SESSION_CONTENT_GAP: f32 = 2.0;
pub(in crate::app) const SIDEBAR_SESSION_VIEW_INDENT: f32 = 12.0;
pub(in crate::app) const SIDEBAR_SESSION_REORDER_GAP: f32 = 2.0;
pub(in crate::app) const SIDEBAR_WORKSPACE_REORDER_GAP: f32 = 5.0;
pub(in crate::app) const SIDEBAR_WORKSPACE_ROW_HEIGHT: f32 = 44.0;
pub(in crate::app) const SIDEBAR_SESSION_ROW_HEIGHT: f32 = 40.0;
/// Width of the trailing column a sidebar row keeps for its status.
///
/// Session rows, workspace rows and group rows all reserve the same column, so
/// a count, a spinner and a status dot land on one vertical line.
pub(in crate::app) const SIDEBAR_STATUS_COLUMN_WIDTH: f32 = 76.0;
/// The square a session row keeps for its branch toggle.
///
/// The toggle holds its slot whether or not the pointer is on the row, so
/// revealing it never reflows the title beside it.
pub(in crate::app) const SIDEBAR_BRANCH_TOGGLE_SIZE: f32 = 24.0;
/// Gap between the children of one delegated session row.
///
/// It is the session row's own `gap_2`, and the tree guide measures itself
/// against it: the elbow crosses the column plus this gap to reach the child's
/// Agent logo.
pub(in crate::app) const SIDEBAR_DELEGATED_ROW_GAP: f32 = 8.0;
/// Width of one level of the ownership tree's guide columns.
pub(in crate::app) const SIDEBAR_DELEGATED_GUIDE_WIDTH: f32 = 16.0;
/// Where the trunk runs inside its guide column.
///
/// A guide column starts exactly where the parent row's Agent logo starts, so
/// the trunk's own edge lands on that logo's center: the branch reads as leaving
/// the logo above it, and the one-pixel line stays on a pixel boundary instead
/// of blurring across a half pixel.
pub(in crate::app) const SIDEBAR_DELEGATED_GUIDE_TRUNK_OFFSET: f32 =
    SIDEBAR_LOGO_DISPLAY_SIZE / 2.0;
/// How far the elbow reaches past the trunk.
///
/// The trunk has to cross the rest of its own column and the row's gap, which
/// ends the elbow exactly where the child's Agent logo begins.
pub(in crate::app) const SIDEBAR_DELEGATED_GUIDE_ELBOW_WIDTH: f32 = SIDEBAR_DELEGATED_GUIDE_WIDTH
    + SIDEBAR_DELEGATED_ROW_GAP
    - SIDEBAR_DELEGATED_GUIDE_TRUNK_OFFSET;
pub(in crate::app) const SIDEBAR_DRAG_PREVIEW_WIDTH: f32 = 280.0;
pub(in crate::app) const SIDEBAR_DRAG_HORIZONTAL_SLOP: f32 = 16.0;
pub(in crate::app) const SIDEBAR_FOLDER_CHILD_INDENT: f32 = 18.0;
/// Offset from the children container's left edge where the vertical
/// tree guide line is drawn, aligning with the parent folder icon center.
pub(in crate::app) const SIDEBAR_FOLDER_TREE_GUIDE_OFFSET: f32 = 7.0;
/// Edge length of the disclosure chevron a group row leads with.
///
/// The group's tree connector runs down that chevron's center, so the two read
/// as one column: the chevron opens the branch and the trunk carries it down.
pub(in crate::app) const SIDEBAR_GROUP_CHEVRON_SIZE: f32 = 12.0;
/// Where a group's connector runs relative to a member row's leading edge.
///
/// The group row starts its content one overhang in and puts its disclosure
/// chevron first, so the chevron's center sits half its width past that. A
/// member row is indented by [`SIDEBAR_FOLDER_CHILD_INDENT`], which makes the
/// trunk's column negative relative to the row: the connector lives in the
/// gutter the group already reserves, and the elbow then crosses the row's own
/// leading padding to end on the member's Agent logo. Nothing is laid out beside
/// the row, so its geometry matches every other session row.
pub(in crate::app) const SIDEBAR_GROUP_GUIDE_TRUNK_OFFSET: f32 =
    SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG + SIDEBAR_GROUP_CHEVRON_SIZE / 2.0
        - SIDEBAR_FOLDER_CHILD_INDENT;
pub(in crate::app) const SIDEBAR_FOLDER_DROP_EDGE_HEIGHT: f32 = 8.0;
/// Delay before animating the startup wordmark shimmer: keeps fast boots calm
/// while giving clear liveness feedback when startup takes more than a beat.
pub(in crate::app) const STARTUP_LOADING_INDICATOR_DELAY: Duration = Duration::from_millis(600);
pub(in crate::app) const STARTUP_LOADING_MIN_DURATION: Duration = Duration::from_secs(1);
// Tauri parity: submission locators poll `agent_get_message_submission` every 500ms.
pub(in crate::app) const SUBMISSION_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Remote event pumps retry a failed subscription on this cadence; the
/// transport itself also reconnects underneath, so this is a slow backstop.
pub(in crate::app) const REMOTE_EVENT_RETRY_DELAY: Duration = Duration::from_secs(2);
pub(in crate::app) const RUNTIME_UI_SIGNAL_BATCH_LIMIT: usize = 256;
pub(in crate::app) const RUNTIME_UI_SIGNAL_QUEUE_CAPACITY: usize = RUNTIME_UI_SIGNAL_BATCH_LIMIT;
/// How long the runtime event pump coalesces ordinary UI signals.
pub(in crate::app) const RUNTIME_UI_SIGNAL_COALESCE_DELAY: Duration = Duration::from_millis(16);
/// How long a streaming-only timeline batch waits before it is applied.
///
/// The Markdown source those events feed advances at most once every
/// [`TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL`], so painting at the display
/// refresh would draw the same body two or three times for every visible
/// update. One 30fps tick matches the app's repeating-animation budget and
/// leaves the stream's own arrival rate, not the display, as the floor.
pub(in crate::app) const RUNTIME_UI_STREAMING_COALESCE_DELAY: Duration = Duration::from_millis(33);
/// How long a passive ownership pass waits before it walks the pages again.
/// A stale root page wakes the pass instead of waiting this out.
pub(in crate::app) const DELEGATED_REFRESH_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub(in crate::app) struct ComposerSubmissionLocator {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) message_idempotency_key: String,
}
pub(in crate::app) const SIDEBAR_HOVER_PREVIEW_CLOSE_DELAY: Duration = Duration::from_millis(120);
pub(in crate::app) const SIDEBAR_HOVER_PREVIEW_SUPPRESS_DELAY: Duration =
    Duration::from_millis(450);

/// Distinct hover zones that keep the collapsed sidebar's floating hover
/// preview open while the pointer rests in any of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::app) enum SidebarHoverSource {
    TitleToggle = 1 << 0,
    RailProjects = 1 << 1,
    RailBots = 1 << 2,
    FloatingPanel = 1 << 3,
}
pub(in crate::app) const NEW_SESSION_PROJECT_MENU_TRANSITION_DURATION: Duration =
    Duration::from_millis(75);
pub(in crate::app) const NEW_SESSION_PROJECT_MENU_MAX_HEIGHT: f32 = 360.0;
/// Everything in the project menu that is not a project row: padding, the
/// section label, the search field, the divider, and the two fixed rows under
/// the list — the temporary session and the directory picker.
pub(in crate::app) const NEW_SESSION_PROJECT_MENU_CHROME_HEIGHT: f32 = 144.0;
pub(in crate::app) const NEW_SESSION_PROJECT_MENU_ROW_HEIGHT: f32 = 28.0;
pub(in crate::app) const NEW_SESSION_AGENT_DRAG_HORIZONTAL_SLOP: f32 = 2.0;
pub(in crate::app) const NEW_SESSION_AGENT_DRAG_VERTICAL_SLOP: f32 = 8.0;
/// The cross-cut the new-session sentence's Agent mark wears on a switch.
///
/// The outgoing mark and the incoming one are one gesture rather than a page
/// reload: `EASE_OUT_EXPO` gets the old face away quickly and lets the new one
/// settle without overshoot, and 220 ms is the shortest span in which both are
/// legible as separate pictures.
pub(in crate::app) const NEW_SESSION_LOGO_SWAP: motion::MotionSpec =
    motion::MotionSpec::new(260, motion::EASE_OUT_EXPO);
/// The size of the new-session sentence, and of the Agent mark standing in it.
///
/// One number for both, because the mark is part of the sentence rather than a
/// picture beside it. It is also deliberately larger than the type: a square
/// brand mark has a smaller optical mass than the words around it, so a mark set
/// at the same pixel size as the letters reads as a badge dropped between them
/// rather than as the line's subject.
pub(in crate::app) const NEW_SESSION_SLOGAN_SIZE: f32 = 24.0;
/// The edge of the Agent mark's square, in pixels.
///
/// A step rather than a jump: the mark reads as part of the sentence when it
/// clears the cap height by a little, and as a badge hung beside it when it
/// clears it by half again. Set from the sentence's own size rather than a
/// second magic number, so the two stay in step if the sentence is re-set.
pub(in crate::app) const NEW_SESSION_AGENT_MARK_SIZE: f32 = NEW_SESSION_SLOGAN_SIZE * 1.3;
/// How far one mark travels while it crosses the line, in pixels.
///
/// The distance the outgoing mark falls has to take it *clear* of the box before
/// the reader can see it leave, and the incoming one has to start equally far
/// above: one mark's height is the shortest fall that does not leave the old
/// face half-visible in the corner while the new one lands on top of it.
pub(in crate::app) const NEW_SESSION_LOGO_SWAP_TRAVEL: f32 = NEW_SESSION_AGENT_MARK_SIZE;
/// The square an Agent chip's leading mark occupies, in pixels.
///
/// The same 16 px [`runtime_agent_icon`] paints every Agent logo at, so the
/// mark a downloading Agent shows in its place — the session row's working
/// pulse — lands in the logo's footprint rather than beside it.
pub(in crate::app) const NEW_SESSION_AGENT_CHIP_MARK_SIZE: f32 = 16.0;
pub(in crate::app) const NEW_SESSION_COMPACT_SELECTOR_MAX_WIDTH: u32 = 860;
/// Width of the read-only panel behind a session's capability pill.
pub(in crate::app) const SESSION_CAPABILITIES_PANEL_WIDTH: f32 = 352.0;
pub(in crate::app) const AGENT_TIMELINE_FETCH_PAGE_LIMIT: u32 = 500;
pub(in crate::app) const CHILD_AGENT_TIMELINE_PREVIEW_ROW_LIMIT: usize = 6;
pub(in crate::app) const CHILD_AGENT_TIMELINE_MAX_NESTING: u8 = 3;
pub(in crate::app) const AGENT_CONTENT_NARROW_MAX_WIDTH: f32 = 768.0;
pub(in crate::app) const AGENT_CONTENT_STANDARD_MAX_WIDTH: f32 = 820.0;
/// How many session views stay resident after the user switches away.
///
/// A view carries the timeline plus the per-view projections (markdown
/// sources, tool calls, diffs, file changes) the renderer derives from it, and
/// those are not part of the resident estimate. A dozen views let a long
/// browsing session hold several hundred megabytes; six still covers the
/// working set of switching back and forth between two conversations.
pub(in crate::app) const AGENT_SESSION_VIEW_CACHE_LIMIT: usize = 20;
/// The fewest views that survive eviction whatever the byte budget says.
///
/// Alternating between a handful of conversations is the common case, and a
/// byte budget alone would evict all of them to keep one very long session.
pub(in crate::app) const AGENT_SESSION_VIEW_CACHE_MIN_VIEWS: usize = 3;
pub(in crate::app) const AGENT_SESSION_VIEW_CACHE_BYTES: usize = 128 * 1024 * 1024;
/// Multiplier applied to a view's estimated bytes to cover what the estimate
/// cannot see: allocator overhead per allocation and the derived caches.
pub(in crate::app) const AGENT_SESSION_VIEW_ALLOCATION_OVERHEAD: usize = 3;
/// How many conversational turns the newest window covers.
pub(in crate::app) const AGENT_TIMELINE_TURN_WINDOW: u32 = 8;
/// Upper bound on the payload cost of one window or history page.
pub(in crate::app) const AGENT_TIMELINE_WINDOW_BYTES: u32 = 1_048_576;
/// How many pages a window may read to cover two turns.
///
/// A page is capped by item count *and* by bytes, and one running turn can
/// exceed both on its own — a run with hundreds of tool calls is thousands of
/// items, and its tool output makes the byte cap bite long before the item cap.
/// A window taken from the top then opens in the *middle* of the live turn, or
/// on its own start, which is one turn of a long conversation either way. The
/// budget is what keeps that walk from turning into "read the session".
pub(in crate::app) const AGENT_TIMELINE_WINDOW_TURN_ALIGN_PAGES: usize = 64;
/// How many items the two-turn walk may gather before it settles for what it has.
pub(in crate::app) const AGENT_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS: usize = 20_000;
/// How much a resumed load may pull before re-opening beats patching.
///
/// Matches the turn-alignment walk budget: a long running turn streams
/// thousands of uncompacted delta rows while parked, and falling back to a
/// cold window costs just as much while dropping already-loaded history.
pub(in crate::app) const AGENT_TIMELINE_RESUME_MAX_ITEMS: usize =
    AGENT_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS;
/// How far a replaced window may reach back to keep a reader's place.
///
/// A reader who scrolled up holds rows below the newest window, and a
/// replacement that drops the turn they are reading cannot restore their
/// position: the anchor would resolve to a row the new window does not have.
/// The read walks back down the history instead, and this is where it stops —
/// past this much of what the reader already had, re-reading the page costs
/// more than the jump it prevents, so the view lands on the oldest row it does
/// hold rather than on the newest one.
///
/// Deliberately not [`AGENT_TIMELINE_RESUME_MAX_ITEMS`]: that cap bounds what
/// patching a tail is worth on a routine refresh, while this one bounds how
/// far a one-off recovery may reach before it gives up on the turn the reader
/// was reading. Long sessions ran past 2,000 items and lost their place anyway,
/// so the recovery cap stands on its own with headroom of its own.
pub(in crate::app) const AGENT_TIMELINE_ANCHOR_RECOVERY_MAX_ITEMS: usize = 8_000;
/// How many older pages may be outstanding at once.
///
/// Prefetch keeps the next page on the way while the reader is still moving
/// through the one that just arrived, so reaching the top is not a wait.
pub(in crate::app) const AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT: usize = 2;
/// How many tool-detail reads may be outstanding at once.
pub(in crate::app) const AGENT_TIMELINE_DETAIL_MAX_IN_FLIGHT: usize = 2;
/// Start fetching older history once the reader is this close to the top.
///
/// Measured in viewport heights: a page takes long enough to arrive that
/// waiting for the literal top would show the reader an empty band.
pub(in crate::app) const AGENT_TIMELINE_OLDER_PREFETCH_SCREENS: f32 = 1.5;
/// Snapshotted Markdown sources kept for the rows of one expanded turn.
///
/// A turn that ran for hours holds hundreds of rows, and an expanded turn
/// renders all of them per frame. A table smaller than that window misses on
/// almost every row every frame, so each miss re-copies the row body into a
/// fresh `Arc<str>` and each hit still pays a full-body comparison. The limit
/// is therefore sized to hold one long turn rather than one screen.
pub(in crate::app) const TIMELINE_MARKDOWN_SOURCE_CACHE_LIMIT: usize = 512;
pub(in crate::app) const TIMELINE_MARKDOWN_SOURCE_CACHE_BYTES: usize = 16 * 1024 * 1024;
/// How many folded-body cuts a view remembers, and the bytes they may hold.
///
/// A cut is two integers keyed by row id, so the entry count is what bounds
/// it: one per row the reader has looked at, not one per frame.
pub(in crate::app) const TIMELINE_BODY_FOLD_CACHE_LIMIT: usize = 512;
pub(in crate::app) const TIMELINE_BODY_FOLD_CACHE_BYTES: usize = 64 * 1024;
/// How many windowed bodies a view remembers, and the bytes their chunk
/// tables may hold: a range and a height per chunk, so a megabyte of prose
/// costs a few kilobytes here.
pub(in crate::app) const TIMELINE_BODY_WINDOW_CACHE_LIMIT: usize = 64;
pub(in crate::app) const TIMELINE_BODY_WINDOW_CACHE_BYTES: usize = 2 * 1024 * 1024;
/// The gap between a folded or windowed body and the control that opens it.
pub(in crate::app) const TIMELINE_BODY_REVEAL_CONTROL_GAP: f32 = 8.0;
/// The height the reveal control adds to a row, gap included.
pub(in crate::app) const TIMELINE_BODY_REVEAL_CONTROL_HEIGHT: f32 = 32.0;
pub(in crate::app) const TIMELINE_REASONING_SUMMARY_CACHE_LIMIT: usize = 256;
pub(in crate::app) const TIMELINE_REASONING_SUMMARY_CACHE_BYTES: usize = 8 * 1024 * 1024;
pub(in crate::app) const TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL: Duration =
    Duration::from_millis(50);
pub(in crate::app) const TIMELINE_STREAMING_MARKDOWN_REFRESH_BYTES: usize = 8 * 1024;
pub(in crate::app) const STARTUP_WORDMARK_SHIMMER_DURATION: Duration = Duration::from_secs(16);
pub(in crate::app) const SHIMMER_SCAN_PASSES: f32 = 10.0;
/// Frame rate cap for the app's own repeating animations.
///
/// A repeating `with_animation` otherwise asks for a frame on every display
/// refresh for as long as it is mounted, and the workbench repaints as a whole.
/// These sweeps are slow enough that sampling them 30 times a second is
/// visually identical while cutting the repaints by more than half on a 75Hz
/// panel.
pub(in crate::app) const REPEATING_ANIMATION_MAX_FPS: f32 = 30.0;
/// One complete sweep of a live timeline label, shared by thought and tool rows.
pub(in crate::app) const TIMELINE_SHIMMER_SWEEP: Duration = Duration::from_millis(1_600);
/// Highlight half-width as a fraction of the label width.
pub(in crate::app) const TIMELINE_SHIMMER_SPREAD: f32 = 0.42;
pub(in crate::app) const AGENT_THINKING_LABEL_MAX_CHARS: usize = 48;
/// Projection caches below are sized per expanded turn, not per screen: an
/// expanded turn renders every one of its rows on every frame, so a table that
/// only covers a viewport misses on nearly every row and rebuilds the
/// projection it was meant to memoize.
pub(in crate::app) const TIMELINE_TOOL_PROJECTION_CACHE_LIMIT: usize = 512;
pub(in crate::app) const TIMELINE_TOOL_PROJECTION_CACHE_BYTES: usize = 8 * 1024 * 1024;
/// A group summary projects every member row before it paints its one header
/// line, so this table is sized like the tool-card table beside it.
pub(in crate::app) const TIMELINE_ACTIVITY_PROJECTION_CACHE_LIMIT: usize = 512;
pub(in crate::app) const TIMELINE_ACTIVITY_PROJECTION_CACHE_BYTES: usize = 4 * 1024 * 1024;
pub(in crate::app) const TIMELINE_FILE_DIFF_PREVIEW_CACHE_LIMIT: usize = 256;
pub(in crate::app) const TIMELINE_FILE_DIFF_PREVIEW_CACHE_BYTES: usize = 8 * 1024 * 1024;
pub(in crate::app) const TIMELINE_FILE_DIFF_SCROLL_CACHE_LIMIT: usize = 512;
/// Vertical slack kept above and below the timeline viewport when a turn
/// windows its process rows.
pub(in crate::app) const TIMELINE_PROCESS_RUN_OVERSCAN_PX: f32 = 640.0;
/// Units a turn lays out in flow rather than windowing. Below this the run
/// costs less to build outright than to place unit by unit.
pub(in crate::app) const TIMELINE_PROCESS_RUN_FLOW_LIMIT: usize = 16;
/// Maximum combined height before a multi-unit process run or expanded activity
/// group switches from inline flow to viewport windowing, even when its unit or
/// row count sits below the count threshold (for example, several expanded diff
/// cards or reasoning blocks in one turn).
pub(in crate::app) const TIMELINE_PROCESS_RUN_FLOW_MAX_HEIGHT_PX: f32 = 720.0;
/// Rows an expanded process group must hold before its body windows them.
///
/// A short group costs less to build outright than to place row by row, the
/// same trade [`TIMELINE_PROCESS_RUN_FLOW_LIMIT`] makes one level up.
pub(in crate::app) const TIMELINE_GROUP_ROW_WINDOW_MIN_ROWS: usize = 24;
/// Slack the row window keeps above and below the viewport.
///
/// [`TIMELINE_PROCESS_RUN_OVERSCAN_PX`] is sized for units whose heights differ
/// by hundreds of pixels, where a fixed slack still cannot promise a full
/// screen of work. A group's rows are uniform and short, so the same 640px buys
/// about eighteen rows of work on either side — enough that a seventy-row group
/// fits inside the window whole, and the window then saves nothing. This is the
/// same budget measured in rows instead: four or five of them.
pub(in crate::app) const TIMELINE_GROUP_ROW_OVERSCAN_PX: f32 = 160.0;
/// The gap the response column puts between two process units.
pub(in crate::app) const TIMELINE_PROCESS_UNIT_GAP: f32 = 12.0;
pub(in crate::app) const TIMELINE_TURN_FILE_CHANGES_CACHE_LIMIT: usize = 256;
pub(in crate::app) const TIMELINE_TURN_FILE_CHANGES_CACHE_BYTES: usize = 2 * 1024 * 1024;
pub(in crate::app) const TURN_FILE_CHANGES_VISIBLE_COUNT: usize = 3;
pub(in crate::app) const AGENT_TIMELINE_IDLE_POLL_THRESHOLD: u16 = 4;
pub(in crate::app) const AGENT_TIMELINE_IDLE_POLL_MAX_MS: u64 = 2_000;
pub(in crate::app) const AGENT_TURN_PREVIEW_EDGE_TRIGGER_WIDTH: f32 = 18.0;
pub(in crate::app) const AGENT_TURN_PREVIEW_RAIL_WIDTH: f32 = 35.2;
/// Gap the pinned rail leaves between its lines and the content column that
/// follows them.
pub(in crate::app) const AGENT_TURN_PREVIEW_RAIL_CONTENT_GAP_PX: f32 = 8.0;
pub(in crate::app) const AGENT_TURN_PREVIEW_ITEM_MAX_HEIGHT: f32 = 12.0;
pub(in crate::app) const AGENT_TURN_PREVIEW_MESSAGE_MAX_CHARS: usize = 180;
pub(in crate::app) const AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES: usize = 8 * 1024;
pub(in crate::app) const AGENT_TURN_PREVIEW_MARKDOWN_MAX_RESOURCES: usize = 32;
pub(in crate::app) const AGENT_TURN_PREVIEW_CARD_MAX_WIDTH: f32 = 320.0;
pub(in crate::app) const AGENT_TURN_PREVIEW_CARD_MIN_WIDTH: f32 = 248.0;
pub(in crate::app) const AGENT_TURN_PREVIEW_CARD_VIEWPORT_INSET: f32 = 80.0;
pub(in crate::app) const AGENT_TURN_PREVIEW_VISIBLE_FILE_COUNT: usize = 2;
pub(in crate::app) const AGENT_TURN_PREVIEW_RAIL_TRANSITION_DURATION: Duration =
    Duration::from_millis(160);
/// The thinnest a rail slot may get before the lane stops compressing and
/// scrolls instead. Below this a tick is not aimable, and a history strip the
/// pointer cannot address is not a navigation aid.
pub(in crate::app) const AGENT_TURN_PREVIEW_MIN_SLOT_PITCH: f32 = 3.0;
/// The most slots the rail draws.
///
/// A conversation longer than this is sampled rather than truncated: each tick
/// keeps its real turn and number, so the strip still covers the whole history
/// while its frame cost stops growing with the conversation.
pub(in crate::app) const AGENT_TURN_PREVIEW_MAX_SLOTS: usize = 600;
/// How many turns one page of the session's turn index carries.
///
/// The index is a label and an identity per turn, so a page is cheap; five
/// hundred turns open a conversation's whole reach in a handful of reads while
/// keeping one answer small enough for a paired client.
pub(in crate::app) const AGENT_TURN_INDEX_PAGE_TURNS: u32 = 500;
/// How many pages a cold index read walks before it settles for what it has.
///
/// Eight pages put four thousand turns on the strip, far past what a reader
/// navigates by hand. A longer conversation keeps exact numbering through
/// `total_turns`; only turns below the budget go without a slot.
pub(in crate::app) const AGENT_TURN_INDEX_MAX_PAGES: usize = 8;
/// How many turns one page of a rail jump may reach back over.
///
/// A jump is a gesture, not a background prefetch: the reader is waiting for
/// the turn they clicked, so a page reaches as far as the store can serve
/// contiguously instead of a screenful.
pub(in crate::app) const AGENT_RAIL_TURN_JUMP_TURNS: u32 = 200;
/// How many pages a jump may read before it stops chasing the turn.
pub(in crate::app) const AGENT_RAIL_TURN_JUMP_MAX_STEPS: usize = 32;
/// How many rail cards' prompt texts are kept for turns the window lacks.
pub(in crate::app) const AGENT_RAIL_PREVIEW_TEXT_CACHE: usize = 64;
pub(in crate::app) const AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX: f32 = 96.0;
pub(in crate::app) const AGENT_TIMELINE_BOTTOM_CONTROL_REVEAL_THRESHOLD_PX: f32 = 240.0;
pub(in crate::app) const AGENT_TIMELINE_BOTTOM_CONTROL_HEIGHT_PX: f32 = 32.0;
pub(in crate::app) const AGENT_TIMELINE_BOTTOM_CONTROL_TRANSITION_DURATION: Duration =
    Duration::from_millis(140);
pub(in crate::app) const AGENT_TIMELINE_SCROLL_IDLE_DELAY: Duration = Duration::from_millis(160);
/// How many rows a window may have and still be measured in one pass.
///
/// Below this the whole window is laid out once, so every row's height is exact
/// before the reader scrolls into it; above it the list keeps measuring only what
/// it paints, because laying out a long transcript at once is the cost a virtual
/// list exists to avoid.
pub(in crate::app) const TIMELINE_MEASURE_ALL_MAX_ROWS: usize = 128;
/// How far short of the bottom a closing disclosure may land and still hand the
/// live edge back. A spring stops inside its tolerance, and measured heights
/// are rounded up, so the last frame can sit a pixel or two off.
pub(in crate::app) const AGENT_TIMELINE_DISCLOSURE_LANDING_SLACK_PX: f32 = 2.0;
/// Frames a disclosure keeps its rows hung after it stops moving. A height
/// reaches the row table through a windowed group's reservation, the process
/// run's and the turn's own measurement, one frame each.
pub(in crate::app) const AGENT_TIMELINE_DISCLOSURE_SETTLE_FRAMES: u8 = 3;
/// Where the permission alert aims the card it points at. The alert names a
/// card rather than a keyword inside one, so a card taller than the viewport
/// opens on its header instead of on an arbitrary line.
pub(in crate::app) const AGENT_PERMISSION_REVEAL_AIM: f32 = 0.0;
/// Top padding of the virtual timeline list before the first render reports the
/// window's rem size. The list's `py_4` resolves to one rem.
pub(in crate::app) const AGENT_TIMELINE_LIST_PADDING_TOP_PX: f32 = 16.0;
/// Piecewise ease-out bands (`(height_px, start_alpha, end_alpha)`) for the
/// top fade veil above the project session timeline.
///
/// Mirrors the Bot chat top fade veil: scrolled messages dissolve smoothly
/// from transparent at the bottom of the veil to the opaque page background
/// at `y = 0`, matching the borderless chrome above it without a hard clip
/// edge. Each band height is a multiple of 4px so adjacent segments align on
/// integer physical pixels across standard DPI scales (100%–200%), and the
/// steepest attenuation stays within the list's top padding so the first turn
/// remains crisp when scrolled to the top.
pub(in crate::app) const AGENT_TIMELINE_TOP_FADE_BANDS: [(f32, f32, f32); 4] = [
    (8.0, 1.00, 0.54),
    (8.0, 0.54, 0.22),
    (12.0, 0.22, 0.06),
    (20.0, 0.06, 0.00),
];
/// Horizontal padding of the virtual timeline list (`px_4`), on each side.
/// Every session content column keeps it, whatever cap the session sets, so a
/// full-width session is inset too rather than painted edge to edge.
pub(in crate::app) const AGENT_TIMELINE_LIST_PADDING_X_PX: f32 = 16.0;
/// The narrowest content column that still keeps the session gutters. A pane
/// under this hands the inset back to the content, and a rail-enabled session
/// reveals its rail on hover instead of pinning it.
pub(in crate::app) const AGENT_SESSION_CONTENT_MIN_WIDTH_PX: f32 = 360.0;
/// Share of a timeline row a user message column occupies.
pub(in crate::app) const USER_MESSAGE_COLUMN_WIDTH_RATIO: f32 = 0.78;
/// The pill's horizontal padding (`px(14)`) plus its 1px library border.
pub(in crate::app) const USER_MESSAGE_PILL_HORIZONTAL_INSET_PX: f32 = 30.0;
/// Bot-delegated bubbles add `pl(10)` + `pr(14)` + 1px border on each side +
/// a `2.5px` left accent bar + `10px` flex gap (`38.5px` total), rounded up so
/// the body cap never exceeds the delegated bubble's content box.
pub(in crate::app) const BOT_DELEGATED_USER_MESSAGE_PILL_HORIZONTAL_INSET_PX: f32 = 40.0;
/// Long user messages past these thresholds fold to a compact preview with an
/// explicit expand/collapse control inside the bubble.
pub(in crate::app) const USER_MESSAGE_FOLD_TRIGGER_LINES: usize = 12;
pub(in crate::app) const USER_MESSAGE_FOLD_PREVIEW_LINES: usize = 8;
pub(in crate::app) const USER_MESSAGE_FOLD_TRIGGER_CHARS: usize = 700;
pub(in crate::app) const USER_MESSAGE_FOLD_PREVIEW_CHARS: usize = 460;
pub(in crate::app) const USER_MESSAGE_FOLD_MIN_HIDDEN_LINES: usize = 3;
pub(in crate::app) const USER_MESSAGE_FOLD_MIN_HIDDEN_CHARS: usize = 120;
pub(in crate::app) const USER_MESSAGE_FOLD_TOGGLE_HEIGHT_PX: f32 = 34.0;
pub(in crate::app) const BOT_DELEGATED_EYEBROW_HEIGHT_PX: f32 = 24.0;
/// Narrower timelines than this stay uncapped: the pill is unusable there
/// anyway, and a cap would only wrap its text one character per line.
pub(in crate::app) const USER_MESSAGE_BODY_MIN_MAX_WIDTH_PX: f32 = 80.0;
/// The square a message's picture occupies in the strip above its bubble.
///
/// A thumbnail is a raster boundary, so it stays a physical size while the
/// text around it follows the interface zoom.
pub(in crate::app) const USER_MESSAGE_ATTACHMENT_TILE_PX: f32 = 64.0;
/// The file card keeps the library's medium `Attachment` chip height.
pub(in crate::app) const USER_MESSAGE_ATTACHMENT_FILE_HEIGHT_PX: f32 = 56.0;
/// The library's medium `Attachment` chip width (`14.5rem` at the default base).
pub(in crate::app) const USER_MESSAGE_ATTACHMENT_FILE_WIDTH_PX: f32 = 232.0;
/// Gap inside an attachment row, between its rows, and before the bubble.
pub(in crate::app) const USER_MESSAGE_ATTACHMENT_GAP_PX: f32 = 8.0;
/// The bubble column already contributes its own gap; this tops it up to the
/// full attachment gap so the strip does not sit tighter than its own rows.
pub(in crate::app) const USER_MESSAGE_ATTACHMENT_BUBBLE_GAP_PX: f32 =
    USER_MESSAGE_ATTACHMENT_GAP_PX / 2.0;
/// How many decoded `data:` pictures a message strip keeps on hand.
pub(in crate::app) const USER_MESSAGE_THUMBNAIL_CACHE_LIMIT: usize = 32;
pub(in crate::app) const AGENT_TURN_DURATION_TICK_INTERVAL: Duration = Duration::from_secs(1);
/// How long a live turn may produce nothing at all before the composer asks
/// the reader what to do.
///
/// Vibex does not end a turn for taking a long time: a long model call, build
/// or tool run is ordinary work, and a turn has no deadline of its own (see
/// `RequestWait::UntilStopped` in the ACP runtime). Silence is the only thing
/// worth reporting, and ten minutes is long past what a healthy model or tool
/// stays quiet for — while still short enough that a reader watching a dead
/// turn does not sit in front of it for an hour.
pub(in crate::app) const AGENT_TURN_STALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub(in crate::app) const AGENT_TIMELINE_LAYOUT_WIDTH_EPSILON_PX: f32 = 1.0;
/// Advance width the timeline's body text averages. The first-layout estimator
/// counts characters instead of shaping the paragraph, so this is the ratio
/// `vibex-markdown` already turns a content box into a wrapped line count with.
pub(in crate::app) const TIMELINE_ESTIMATED_CHAR_WIDTH_PX: f32 = 7.0;
/// Wrapped-column bounds for that estimator: a floor that keeps a degenerate
/// pane from estimating one character per line, and a ceiling above the widest
/// content box the timeline ever paints into.
pub(in crate::app) const TIMELINE_ESTIMATED_CHARS_PER_LINE_MIN: usize = 24;
pub(in crate::app) const TIMELINE_ESTIMATED_CHARS_PER_LINE_MAX: usize = 200;
/// Settle window before a repeatable smaller intrinsic measurement may replace
/// a streaming turn's held extent. Incomplete Markdown reparses shorter for far
/// less than this window, while a real content reduction stays put.
pub(in crate::app) const AGENT_TIMELINE_STREAMING_SHRINK_SETTLE: Duration =
    Duration::from_millis(250);
/// Confirming paints required before a settled shrink is accepted.
pub(in crate::app) const AGENT_TIMELINE_STREAMING_SHRINK_CONFIRMATIONS: u8 = 2;
pub(in crate::app) const AGENT_TIMELINE_STREAMING_SHRINK_EPSILON_PX: f32 = 1.0;
/// How long a completion probe that already ran for a revision is left alone
/// before the same revision may be probed again.
pub(in crate::app) const AUTO_CONTINUE_PROBE_RETRY_BACKOFF: Duration = Duration::from_secs(1);
/// How long a failed runtime catalogue read waits before its one retry.
///
/// Startup writes discovery rows and runs option probes beside the first
/// catalogue read. A short delay lets those settle instead of racing the same
/// transient failure twice in the same frame.
pub(in crate::app) const AGENT_CATALOG_RETRY_BACKOFF: Duration = Duration::from_millis(400);
/// How often the new-session page asks whether a downloading Agent has landed.
///
/// The bootstrap publishes a provider change after each Agent it prepares, and
/// the page reloads its catalogue on that event, so this is a backstop rather
/// than the normal path: an install that finishes while that event is lost —
/// or while this client is reconnecting to a remote runtime — would otherwise
/// leave the chip pulsing forever. It is deliberately slower than the Config
/// Center's 500 ms install poll because it is not what the page watches; the
/// provider event is.
pub(in crate::app) const NEW_SESSION_AGENT_DOWNLOAD_POLL: Duration = Duration::from_secs(2);
/// Attempts one revision's completion probe gets before an answer that could
/// not judge it is accepted as the verdict.
///
/// A background session has no reader but this probe, so an attempt that raced
/// the turn's own write — or that failed outright — would otherwise leave the
/// session unjudged for as long as it stayed idle: nothing else re-reads its
/// timeline, and the countdown only appeared once the reader selected the
/// session and its load reconciled the status. The budget keeps that recovery
/// bounded instead of polling a session that genuinely has no verdict.
pub(in crate::app) const AUTO_CONTINUE_PROBE_MAX_ATTEMPTS: u8 = 3;
/// Cascade projections the composer memo keeps: one per distinct runtime
/// selection a session-group split can show at once, with room to spare.
pub(in crate::app) const RUNTIME_CASCADE_PROJECTION_MEMO_LIMIT: usize = 8;
pub(in crate::app) const AUTO_CONTINUE_COUNTDOWN_SECONDS: u8 = 5;
pub(in crate::app) const AUTO_CONTINUE_TICK_INTERVAL: Duration = Duration::from_secs(1);
/// Maximum consecutive failed auto-continue attempts with the same error code
/// before the circuit breaker stops retrying automatically.
pub(in crate::app) const AUTO_CONTINUE_MAX_CONSECUTIVE_IDENTICAL_FAILURES: u8 = 3;
/// Maximum total consecutive failed auto-continue attempts across alternating
/// error codes before the circuit breaker stops retrying automatically.
pub(in crate::app) const AUTO_CONTINUE_MAX_TOTAL_CONSECUTIVE_FAILURES: u8 = 6;
/// Backoff countdown durations (seconds) indexed by consecutive failed
/// auto-continue attempts.
pub(in crate::app) const AUTO_CONTINUE_FAILURE_BACKOFF_SECONDS: &[u8] =
    &[AUTO_CONTINUE_COUNTDOWN_SECONDS, 15, 45];
pub(in crate::app) const SIDEBAR_AUTO_ARCHIVE_CHECK_INTERVAL: Duration =
    Duration::from_secs(60 * 60);
/// Archived sessions one page of the archived-sessions page holds.
///
/// The archived list only grows, so the page is bounded rather than loading
/// every row the database has ever retired.
pub(in crate::app) const ARCHIVED_SESSION_PAGE_LIMIT: usize = 200;
/// One day in milliseconds, for the auto-archive inactivity window.
pub(in crate::app) const AUTO_ARCHIVE_MILLIS_PER_DAY: i64 = 24 * 60 * 60 * 1_000;
pub(in crate::app) const AGENT_TIMELINE_SCROLLBAR_HIT_WIDTH_PX: f32 = 16.0;
pub(in crate::app) const SESSION_SEARCH_RESULT_LIMIT: usize = 200;
/// Session rows the palette shows for a query. The scan itself keeps matching
/// past this; the palette stops listing so one broad query cannot bury the
/// settings and action groups under a hundred sessions.
pub(in crate::app) const COMMAND_PALETTE_SESSION_LIMIT: usize = 50;
/// Session rows the palette shows before anything has been typed. An empty
/// query is "where was I", not "list everything".
pub(in crate::app) const COMMAND_PALETTE_RECENT_SESSION_LIMIT: usize = 8;
/// Agent rows the palette offers for a query. The supported catalog is small
/// enough to list whole, so this only guards against a future catalog pushing
/// the other groups out of the dialog.
pub(in crate::app) const COMMAND_PALETTE_AGENT_LIMIT: usize = 6;
pub(in crate::app) const COMMAND_PALETTE_DIALOG_MAX_WIDTH: f32 = 720.0;
pub(in crate::app) const COMMAND_PALETTE_DIALOG_MAX_HEIGHT: f32 = 620.0;
pub(in crate::app) const COMMAND_PALETTE_DIALOG_VIEWPORT_WIDTH_RATIO: f32 = 0.88;
pub(in crate::app) const COMMAND_PALETTE_DIALOG_VIEWPORT_HEIGHT_RATIO: f32 = 0.74;
pub(in crate::app) const COMMAND_PALETTE_DIALOG_RADIUS: f32 = 14.0;
#[cfg(test)]
pub(in crate::app) use vibex_desktop_model::SESSION_SEARCH_EXCERPT_MAX_CHARS;
/// A keystroke waits this long before the result scan starts, so typing a word
/// schedules one scan instead of one per character.
pub(in crate::app) const SESSION_SEARCH_DEBOUNCE: Duration = Duration::from_millis(120);
/// Indexing lands one session at a time; a longer delay coalesces the rescans
/// of an open dialog into the growth of the index rather than its every step.
pub(in crate::app) const SESSION_SEARCH_INDEX_SCAN_DEBOUNCE: Duration = Duration::from_millis(250);
pub(in crate::app) const COMPOSER_INLINE_ATTACHMENT_PREFIX: &str = "attachment_";
pub(in crate::app) const COMPOSER_INLINE_ATTACHMENT_MARKER_RESERVE: &str = "..........";
pub(in crate::app) const COMPOSER_INLINE_ATTACHMENT_SUFFIX: &str = "_vbx";
pub(in crate::app) const VIBEX_MESSAGE_CLIPBOARD_FORMAT: &str = "vibex-message";
pub(in crate::app) const VIBEX_MESSAGE_CLIPBOARD_VERSION: u8 = 1;
pub(in crate::app) const VIBEX_MESSAGE_CLIPBOARD_MAX_ATTACHMENTS: usize = 32;
pub(in crate::app) const COMPOSER_IMAGE_HOVER_PREVIEW_MAX_WIDTH: f32 = 384.0;
pub(in crate::app) const COMPOSER_IMAGE_HOVER_PREVIEW_MAX_HEIGHT: f32 = 288.0;
pub(in crate::app) const COMPOSER_IMAGE_HOVER_PREVIEW_MARGIN: f32 = 12.0;
pub(in crate::app) const COMPOSER_IMAGE_HOVER_PREVIEW_PADDING: f32 = 6.0;
pub(in crate::app) const COMPOSER_QUEUE_HORIZONTAL_INSET: f32 = 20.0;
pub(in crate::app) const COMPOSER_QUEUE_EDIT_ROW_HEIGHT: f32 = 38.0;
pub(in crate::app) const COMPOSER_QUEUE_HEADER_HEIGHT: f32 = 36.0;
pub(in crate::app) const COMPOSER_QUEUE_ROW_HEIGHT: f32 = 28.0;
/// Height of the goal row that rides the composer extension surface.
pub(in crate::app) const COMPOSER_GOAL_BAR_HEIGHT: f32 = 40.0;
/// Queued messages show at most this many lines outside of edit mode so a long
/// message cannot push the queue over the rest of the interface.
pub(in crate::app) const COMPOSER_QUEUE_PREVIEW_MAX_LINES: usize = 3;
/// text_sm (14px) at a 1.5x line height.
pub(in crate::app) const COMPOSER_QUEUE_PREVIEW_LINE_HEIGHT: f32 = 21.0;
pub(in crate::app) const COMPOSER_QUEUE_PREVIEW_MAX_HEIGHT: f32 =
    COMPOSER_QUEUE_PREVIEW_LINE_HEIGHT * COMPOSER_QUEUE_PREVIEW_MAX_LINES as f32;
pub(in crate::app) const COMPOSER_EXTENSION_SURFACE_OPACITY: f32 = 0.90;
pub(in crate::app) const COMPOSER_PLAN_TOOLTIP_WIDTH: f32 = 360.0;
pub(in crate::app) const COMPOSER_PLAN_TOOLTIP_MAX_HEIGHT: f32 = 420.0;
pub(in crate::app) const COMPOSER_PLAN_EXPANDED_MAX_HEIGHT: f32 = 320.0;
pub(in crate::app) const COMPOSER_PLAN_TOOLTIP_DELAY: Duration = Duration::from_secs(2);
/// The surface heights the layout probes use as a stand-in for an active
/// Composer. The live surface derives its own height from the draft (see
/// [`composer_surface_height`]), so these are not consulted at runtime.
#[cfg(test)]
pub(in crate::app) const COMPOSER_SURFACE_MIN_HEIGHT: f32 = 112.0;
#[cfg(test)]
pub(in crate::app) const ACTIVE_COMPOSER_SURFACE_MIN_HEIGHT: f32 =
    COMPOSER_SURFACE_MIN_HEIGHT + 24.0;
pub(in crate::app) const ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT: f32 = 80.0;
/// The full box seats one surface control — the expand toggle — in the
/// trailing corner instead of laying it along the row, so the input keeps the
/// width the row used to give it. The clock and the terminal moved to the line
/// under the surface, so the corner owns a single button.
pub(in crate::app) const COMPOSER_TRAILING_CONTROL_SIZE: f32 = 30.0;
/// The mark the Composer's own controls draw inside their seat.
///
/// The utility buttons are 30px and their marks 15: at a full-size mark a quiet
/// control read as a third action competing with the send disc. The trailing
/// corner seats the same 30px button as the slim row does, so it draws the same
/// mark — the kit's `.icon(...)` had sized it at three quarters of the seat,
/// which is what made the one full-box control read larger than its slim twin.
pub(in crate::app) const COMPOSER_SURFACE_GLYPH_SIZE: f32 = 15.0;
/// The height the trailing corner asks the input row to reserve: one button.
pub(in crate::app) const COMPOSER_TRAILING_STACK_HEIGHT: f32 = COMPOSER_TRAILING_CONTROL_SIZE;
/// The surface's own border, top and bottom. A surface height is a border-box
/// figure, so this much of it never reaches the rows inside.
pub(in crate::app) const COMPOSER_SURFACE_HAIRLINE: f32 = 2.0;
/// The full box's vertical chrome around the input: the input row's `pt_3` /
/// `pb_1` insets and the control row's 32px action plus its `pb_3`.
pub(in crate::app) const COMPOSER_FULL_INPUT_ROW_VERTICAL_PADDING: f32 = 16.0;
pub(in crate::app) const COMPOSER_FULL_CONTROL_ROW_HEIGHT: f32 = 44.0;
/// The input row of the full box: the editor's own minimum band plus the row's
/// insets. The textarea stretches to the same figure, so the band under a short
/// draft is input rather than padding.
pub(in crate::app) const COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT: f32 =
    ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT + COMPOSER_FULL_INPUT_ROW_VERTICAL_PADDING;
/// The shortest the full box can be: the input's minimum band plus that chrome.
/// The corner's single button is shorter than the band now, so the editor — not
/// the control column — sets the floor.
pub(in crate::app) const COMPOSER_FULL_SURFACE_MIN_HEIGHT: f32 = COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT
    + COMPOSER_FULL_CONTROL_ROW_HEIGHT
    + COMPOSER_SURFACE_HAIRLINE;
/// The line under the Composer's surface: the session on the left, the
/// surface's instruments on the right. Their controls are smaller than the
/// bar's so the line reads as a caption rather than a second toolbar.
pub(in crate::app) const COMPOSER_FOOTER_CONTROL_SIZE: f32 = 22.0;
pub(in crate::app) const COMPOSER_FOOTER_GAP: f32 = 6.0;
pub(in crate::app) const COMPOSER_FOOTER_TOP_PADDING: f32 = 8.0;
/// The Agent mark on the footer.
///
/// A caption's mark: a point under the instruments' own glyphs, so the line
/// reads as one annotation rather than a toolbar of its own.
pub(in crate::app) const COMPOSER_FOOTER_MARK_SIZE: f32 = 13.0;
/// The glyph each footer instrument draws.
///
/// The kit sizes an icon at three quarters of its button, which at 22px lands
/// an 16px mark — half the bar's own. These draw a point under that instead, so
/// the row stays a caption and the surface above keeps the heavier marks.
pub(in crate::app) const COMPOSER_FOOTER_GLYPH_SIZE: f32 = 14.0;
/// The diameter the footer's usage ring paints at.
///
/// The ring is the third instrument on the same baseline, and it used to be the
/// largest mark on it: the kit's circle was handed the control's own square and
/// painted at three quarters of it, a 16.5px disc beside two 14px glyphs. A
/// stroke reads heavier than a solid mark of the same width, so the ring keeps a
/// point under the glyphs rather than level with them.
pub(in crate::app) const COMPOSER_FOOTER_RING_SIZE: f32 = 13.0;
/// The ink every Composer instrument rests at, and the ink it rises to under
/// the pointer.
///
/// The footer's pair and the surface's own controls are all quiet marks: at full
/// muted ink they held the eye on controls a step below the box. They rest under
/// that ink and come up to the foreground's own near-white under the pointer, so
/// the pair answers the pointer without ever pulling focus when nobody is on it.
/// The footer's pair rests darker than the surface's — they are rare actions a
/// step below the box, and the surface owns the frequent ones.
pub(in crate::app) const COMPOSER_FOOTER_INSTRUMENT_REST_INK: f32 = 0.70;
pub(in crate::app) const COMPOSER_ROW_INSTRUMENT_REST_INK: f32 = 0.78;
pub(in crate::app) const COMPOSER_INSTRUMENT_HOVER_INK: f32 = 0.92;
/// The hover-fade keys the Composer's own controls answer to.
///
/// Every one of these buttons carries a tooltip, and the kit's tooltip already
/// owns that button's one `on_hover` — a second one panics at paint. So the fade
/// lives on a wrapper div around the button, which is a plain element with no
/// tooltip of its own. The keys are literals because both densities of one
/// control must share a key: a draft that flips density rebuilds the button
/// under the pointer, and a renamed key would drop the highlight at the moment
/// the reader is watching the row.
pub(in crate::app) const COMPOSER_ATTACH_HOVER_KEY: &str = "composer:attach";
pub(in crate::app) const COMPOSER_EXPAND_HOVER_KEY: &str = "composer:expand";
pub(in crate::app) const COMPOSER_TERMINAL_HOVER_KEY: &str = "composer:terminal";
pub(in crate::app) const COMPOSER_REPHRASE_HOVER_KEY: &str = "composer:rephrase";
/// The prompt rephraser's mark: Lucide's `wand-sparkles` (ISC).
pub(in crate::app) const COMPOSER_REPHRASE_ICON: &str = "icons/vibex/wand-sparkles.svg";
/// How much of the square it is given `ProgressCircle` actually paints.
///
/// The kit draws its ring at three quarters of the size it is handed, so a
/// caller that thinks in diameters has to ask for the square that produces the
/// one it wants. Naming the ratio keeps that division in one place instead of
/// spelling `0.75` at the call site.
pub(in crate::app) const PROGRESS_CIRCLE_DRAWN_SCALE: f32 = 0.75;
pub(in crate::app) const COMPOSER_SURFACE_RADIUS: f32 = 20.0;
/// How far the surface's resting edge moves toward the ring while the input
/// holds the caret.
///
/// Past the halfway mark the edge stops reading as a hairline and the box
/// starts reading as a second focus ring; under it the highlight is only
/// visible to a reader who is already looking. This is the point where the
/// change is unmistakable beside the resting box and still quieter than the
/// ring a focused pane draws.
pub(in crate::app) const COMPOSER_FOCUSED_INPUT_RING_MIX: f32 = 0.6;
/// The one-line composer is a single row: the input line and its controls
/// share it, so the surface is the row's tallest control plus the row's inset
/// above and below it and the surface's hairline. The multi-row box keeps the
/// taller chrome it always had; the difference between the two is what the
/// height morph glides across.
pub(in crate::app) const COMPOSER_SLIM_SURFACE_HEIGHT: f32 = 48.0;
/// One text line plus the row's own breathing room.
pub(in crate::app) const COMPOSER_SLIM_TEXT_AREA_MIN_HEIGHT: f32 = 26.0;
/// The one-line row's vertical inset.
///
/// The bar is a pill, so its height is the row's tallest control plus this
/// inset above and below it and the surface's hairline: 7 + 32 + 7 + 2.
/// The inset is deliberately looser than the box's own, because a single row
/// of text with a full-height control beside it needs the extra air to stop
/// reading as a cropped box.
pub(in crate::app) const COMPOSER_SLIM_ROW_VERTICAL_PADDING: f32 = 7.0;
/// The square the slim row seats its two utility controls in.
///
/// Attach and expand share one seat, so their centres land on one line and
/// their glyphs draw at the same optical size. A couple of points under the
/// send disc: they are the row's quiet marks, and the disc is the one control
/// that closes it.
pub(in crate::app) const COMPOSER_SLIM_ROW_CONTROL_SIZE: f32 = 30.0;
/// The filled disc that sends from the slim bar.
///
/// The row's tallest control, and the only saturated mark on the surface, so
/// it is the figure the bar's height is built around.
pub(in crate::app) const COMPOSER_SLIM_PRIMARY_ACTION_SIZE: f32 = 32.0;
/// The one-line bar's corner radius.
///
/// Half the bar's height, so both ends close into full semicircles and the
/// bar reads as a pill rather than a rounded rectangle. The radius morphs from
/// [`COMPOSER_SURFACE_RADIUS`] as the bar settles into its one-line shape, so
/// the corners round off as the box becomes the bar.
pub(in crate::app) const COMPOSER_SLIM_SURFACE_RADIUS: f32 = COMPOSER_SLIM_SURFACE_HEIGHT / 2.0;
/// The insets a slim bar keeps from its own edges. The full box pads by `px_3`;
/// a one-line bar reads as a pill, so its padding is tighter.
pub(in crate::app) const COMPOSER_SLIM_HORIZONTAL_PADDING: f32 = 10.0;
/// The textarea's own editor paddings (`Size::Medium`: 10px each side) plus
/// its 10px right margin — what the element's prepaint subtracts from its
/// bounds before it wraps. The density probe wraps at the same figure so its
/// row count agrees with what the input will actually draw.
pub(in crate::app) const COMPOSER_INPUT_TEXT_INSET: f32 = 30.0;
/// The widest the run-configuration chip may draw, its own padding included.
///
/// The chip names `provider/model` beside the thinking depth. It used to stop
/// at 240px, which cut most long provider/model pairs to an ellipsis even on a
/// wide pane; 360px shows the whole pair in the common case and still leaves
/// the input the larger share of the bar.
pub(in crate::app) const COMPOSER_RUNTIME_CHIP_MAX_WIDTH: f32 = 360.0;
/// The chip's content box: the chip less the ghost button's `px_2` padding.
pub(in crate::app) const COMPOSER_RUNTIME_CHIP_CONTENT_MAX_WIDTH: f32 =
    COMPOSER_RUNTIME_CHIP_MAX_WIDTH - 2.0 * 8.0;
/// The widest the run-configuration chip can draw on the one-line bar.
///
/// The density estimate has to credit the chip with every pixel it can take:
/// an estimate that under-counts it credits the bar's input with width the real
/// input does not have, which is how a draft at the wrap boundary ended up
/// wrapped inside the one-line bar.
pub(in crate::app) const COMPOSER_SLIM_RUNTIME_TRIGGER_MAX_WIDTH: f32 =
    COMPOSER_RUNTIME_CHIP_MAX_WIDTH;
/// The widest the "enable this Agent" control can draw on a slim bar.
///
/// An imported session with no runtime selection yet seats a sentence, not a
/// truncating chip, so the estimate gives it a generous bound instead of the
/// zero width a missing trigger would suggest.
pub(in crate::app) const COMPOSER_SLIM_RUNTIME_ENABLE_WIDTH: f32 = 280.0;
/// One line advance in the composer's input.
///
/// The textarea's frame sets `line-height: 1.25rem` (20px at the root size),
/// and the text itself draws at 0.875rem inside it, so the advance is the
/// frame's rem figure rather than a multiple of the text size. The surface
/// height is derived from this figure, so it has to be the figure the input
/// actually draws at.
pub(in crate::app) const COMPOSER_INPUT_LINE_HEIGHT: f32 = 20.0;
/// The textarea's own vertical padding at the component's Medium size (8px
/// above and below). The editor element sits inside it, so a row of text is
/// one advance plus this.
pub(in crate::app) const COMPOSER_INPUT_VERTICAL_PADDING: f32 = 16.0;
pub(in crate::app) const COMPOSER_INPUT_MAX_ROWS: usize = 8;
pub(in crate::app) const COMPOSER_RUNTIME_MENU_WIDTH: f32 = 320.0;
pub(in crate::app) const COMPOSER_RUNTIME_MENU_MAX_HEIGHT: f32 = 448.0;
/// The run-options column docked beside the model list: reasoning levels,
/// conversation modes and feature toggles live here instead of as separate
/// chips on the composer, so one panel owns the whole run configuration.
pub(in crate::app) const COMPOSER_RUNTIME_OPTIONS_COLUMN_WIDTH: f32 = 200.0;
/// One sign-in method row in the runtime authentication submenu. The loading
/// placeholder reads the same figure, so the list does not resize under it.
pub(in crate::app) const RUNTIME_AUTH_METHOD_ROW_HEIGHT: f32 = 48.0;
/// Method rows the loading placeholder stands in for. The reported count is
/// only known once both ACP calls return, so the placeholder fills the panel
/// rather than guessing it.
pub(in crate::app) const RUNTIME_AUTH_METHOD_LOADING_ROWS: usize = 3;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_MAX_HEIGHT: f32 = 360.0;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_EMPTY_HEIGHT: f32 = 72.0;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT: f32 = 32.0;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_ROW_HEIGHT: f32 = 40.0;
/// A quick phrase spends a second line on the text it would insert, because
/// that text — not the Prompt's name — is what the user is choosing between.
/// The first line still carries the name and the source badge.
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_PHRASE_ROW_HEIGHT: f32 = 52.0;
/// Share of a row's text column a name may claim before it truncates. A name is
/// free text, so without a cap a long one takes the whole row: the preview
/// collapses to nothing and the source badge is pushed out of the row.
pub(in crate::app) const COMPOSER_SUGGESTION_NAME_WIDTH_FRACTION: f32 = 0.45;
/// Room a delegation row gives the provider/model copy on its right edge.
/// The copy is the useful half of a collaborator row, so it is allowed more
/// width than a source badge and truncates instead of pushing the name out.
pub(in crate::app) const COMPOSER_SUGGESTION_PROVIDER_WIDTH: f32 = 220.0;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING: f32 = 8.0;
/// Height of the quick-phrase footer that owns the manage action. The list
/// gives up this much of the menu so the footer never squeezes the rows.
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_FOOTER_HEIGHT: f32 = 30.0;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_HORIZONTAL_MARGIN: f32 = 12.0;
pub(in crate::app) const COMPOSER_SUGGESTION_MENU_TRIGGER_GAP: f32 = 6.0;
/// Rows one discovery answer may offer. The menu draws a ten-row window and
/// scrolls the rest, so a long collaborator catalogue stays reachable.
pub(in crate::app) const COMPOSER_SUGGESTION_MAX_ROWS: usize = 50;
/// Metadata on a client-built row that chooses one Agent's delegation
/// configuration.
///
/// These rows never travel to the authority: they are the second layer of the
/// `@` popup, built from the catalogue this client already holds.
pub(in crate::app) const NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT: f32 = 360.0;
pub(in crate::app) const NEW_SESSION_RUNTIME_MENU_MIN_HEIGHT: f32 = 104.0;
pub(in crate::app) const RUNTIME_MENU_VIEWPORT_MARGIN: f32 = 12.0;
pub(in crate::app) const RUNTIME_MENU_TRIGGER_GAP: f32 = 4.0;
pub(in crate::app) const COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT: f32 = 30.0;
/// One model row in the provider/model list.
pub(in crate::app) const COMPOSER_RUNTIME_AGENT_PROFILE_ROW_HEIGHT: f32 = 30.0;
pub(in crate::app) const COMPOSER_RUNTIME_AGENT_ROW_HEIGHT: f32 = 40.0;
pub(in crate::app) const COMPOSER_RUNTIME_SEARCH_ROW_HEIGHT: f32 = 40.0;
pub(in crate::app) const COMPOSER_RUNTIME_GROUP_HEADING_HEIGHT: f32 = 32.0;
/// Square Agent logo chip in the provider/model Agent row.
pub(in crate::app) const COMPOSER_RUNTIME_AGENT_CHIP_SIZE: f32 = 32.0;
/// Floating-card rounding for the provider/model popovers.
pub(in crate::app) const COMPOSER_RUNTIME_CARD_RADIUS: f32 = 12.0;
pub(in crate::app) const IMAGE_PREVIEW_MIN_ZOOM: f32 = 0.25;
pub(in crate::app) const IMAGE_PREVIEW_MAX_ZOOM: f32 = 4.0;
pub(in crate::app) const IMAGE_PREVIEW_HORIZONTAL_PADDING: f32 = 24.0;
pub(in crate::app) const IMAGE_PREVIEW_VERTICAL_PADDING: f32 = 64.0;
pub(in crate::app) const SETTINGS_DIALOG_MAX_WIDTH: f32 = 1200.0;
pub(in crate::app) const SETTINGS_DIALOG_MAX_HEIGHT: f32 = 900.0;
pub(in crate::app) const SETTINGS_DIALOG_RADIUS: f32 = 14.0;

/// A route's failover prompt, with the seconds it has left.
///
/// The countdown is local: the gateway publishes an absolute deadline, and each
/// tick recomputes the remainder against the wall clock. Counting down from a
/// number the gateway sent once would drift, and the request it is holding is
/// released by the gateway's own timer regardless of what this shows.
/// A switch that already happened, shown for a moment in the conversation.
///
/// The gateway reports an automatic switch after the fact — there is nothing to
/// answer — so this is an announcement, not a prompt. It expires on its own
/// because a switch that has already been paid for does not need to stay on
/// screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct FailoverNotice {
    pub(in crate::app) message: String,
    pub(in crate::app) expires_at_ms: i64,
}

/// One repaired gap in a live event stream, as the reader is told about it.
///
/// The count is what the broadcast receiver skipped, so the sentence can say
/// how much the stream fell behind. The stream itself is deliberately absent:
/// which bridge lagged — the transcript, the session list, the runtime status —
/// is a detail of how the workbench is wired, and the reader's question on
/// seeing this is only whether the conversation they are looking at is whole.
/// The card says it was reloaded, which is what the workbench did about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct LiveStreamLagged {
    pub(in crate::app) skipped: u64,
}

/// The sentence that reports one repaired gap, in the reader's language.
///
/// Written out per locale rather than through a format string because the
/// count sits in the middle of the sentence and the ten shipped languages put
/// it in different places; the seven added languages carry their own row keyed
/// by the English source, with `{skipped}` filled in.
pub(in crate::app) fn live_stream_lagged_message(
    locale: locale::ResolvedLocale,
    skipped: u64,
) -> String {
    match locale {
        locale::ResolvedLocale::ZhCn => {
            format!("实时更新落后了 {skipped} 条事件，已重新读取最新状态")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("即時更新落後了 {skipped} 個事件，已重新讀取最新狀態")
        }
        locale::ResolvedLocale::En => {
            format!("Live updates fell behind by {skipped} events; the latest state was reloaded")
        }
        other => vibex_ui::locale_copy::fill(
            other.shared(),
            "Live updates fell behind by {skipped} events; the latest state was reloaded",
            &[("skipped", skipped.to_string())],
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct FailoverCountdown {
    pub(in crate::app) prompt: vibex_core::GatewayFailoverPrompt,
    pub(in crate::app) remaining_seconds: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct AutoContinueCountdown {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) session_updated_at_ms: i64,
    pub(in crate::app) remaining_seconds: u8,
}

/// How long one session's live turn has been silent.
///
/// See [`App::turn_stall_watches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct TurnStallWatch {
    /// When the turn last produced anything, in epoch milliseconds.
    pub(in crate::app) last_activity_ms: i64,
    /// Whether the reader closed the notice for the current silence.
    ///
    /// Activity clears it: a dismissal speaks about one silent stretch, not
    /// about the session, so the next stretch still asks.
    pub(in crate::app) dismissed: bool,
}

/// Authoritative revision snapshot captured when a local turn dispatch arms
/// `pending_agent_turn_session_ids`.
///
/// Runtime preparation (for example materializing a cloned session's first
/// runtime or committing a model switch before prompt dispatch) advances
/// `updated_at_ms` while the session still reads `Idle` and before any new
/// timeline entry has been written. Tracking `last_message_at_ms` alongside
/// `updated_at_ms` distinguishes those pre-dispatch metadata updates from an
/// actual settled turn while still letting fast turns and overview-only
/// settles clear without waiting to observe `Running`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct PendingAgentTurnRevision {
    pub(in crate::app) updated_at_ms: i64,
    pub(in crate::app) last_message_at_ms: i64,
    /// Whether the dispatch armed from a non-active state (`Idle`,
    /// `Initializing`, `Error`, ...). Native steers and `NeedsInput` resumes
    /// arm from an active turn that may be interrupted without writing another
    /// timeline timestamp.
    pub(in crate::app) started_from_settled: bool,
    /// Whether this dispatch replaced an interrupted turn whose backend unwind
    /// may still emit a trailing `Idle`/`Error` snapshot before the new turn
    /// is admitted as `Running`.
    pub(in crate::app) awaits_running_admission: bool,
}

impl PendingAgentTurnRevision {
    pub(in crate::app) fn from_session(session: &AgentSession) -> Self {
        Self {
            updated_at_ms: session.updated_at_ms,
            last_message_at_ms: session.last_message_at_ms,
            started_from_settled: !matches!(
                session.state,
                AgentSessionState::Running | AgentSessionState::NeedsInput
            ),
            awaits_running_admission: false,
        }
    }

    pub(in crate::app) fn awaiting_running_admission(mut self) -> Self {
        self.awaits_running_admission = true;
        self
    }

    /// Advances the pending revision once the authority admits the dispatched
    /// turn as `Running`/`NeedsInput`, clearing the post-interrupt admission
    /// fence so that turn's own settle can release the pending flag.
    pub(in crate::app) fn observe_snapshot(&mut self, session: &AgentSession) {
        if self.awaits_running_admission
            && matches!(
                session.state,
                AgentSessionState::Running | AgentSessionState::NeedsInput
            )
            && session.updated_at_ms >= self.updated_at_ms
        {
            self.awaits_running_admission = false;
            self.started_from_settled = false;
            self.updated_at_ms = session.updated_at_ms;
            self.last_message_at_ms = self.last_message_at_ms.max(session.last_message_at_ms);
        }
    }
}

pub(in crate::app) fn pending_agent_turn_settled_by_snapshot(
    armed: Option<PendingAgentTurnRevision>,
    session: &AgentSession,
) -> bool {
    match session.state {
        // A turn the authority is running has not settled, so the flag stays;
        // the revision records the dispatch it has to move past.
        AgentSessionState::Running | AgentSessionState::NeedsInput => false,
        // `Initializing` is the runtime being prepared, not a turn the
        // authority admitted: the dispatch it was armed for is still ahead.
        AgentSessionState::Initializing => false,
        AgentSessionState::Idle => armed.is_none_or(|anchor| {
            if anchor.awaits_running_admission || session.updated_at_ms <= anchor.updated_at_ms {
                return false;
            }
            if anchor.started_from_settled
                && anchor.last_message_at_ms > 0
                && session.last_message_at_ms > 0
            {
                session.last_message_at_ms > anchor.last_message_at_ms
            } else {
                true
            }
        }),
        AgentSessionState::Error => armed.is_none_or(|anchor| {
            !anchor.awaits_running_admission && session.updated_at_ms > anchor.updated_at_ms
        }),
        AgentSessionState::Closed | AgentSessionState::Archived => {
            armed.is_none_or(|anchor| session.updated_at_ms > anchor.updated_at_ms)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct AutoContinueTurnStatus {
    pub(in crate::app) session_updated_at_ms: i64,
    pub(in crate::app) ended_normally: Option<bool>,
    /// Whether an authoritative timeline read confirmed that the session has no
    /// conversational turn at all (for example, a brand-new empty session).
    ///
    /// A partial timeline load (`authoritative_loaded_turn_status -> None`) or
    /// a failed probe leaves this `false` so the pre-send queue continues to
    /// treat the revision as unjudged rather than auto-dispatching.
    pub(in crate::app) confirmed_no_turn: bool,
    pub(in crate::app) explicitly_cancelled: bool,
    /// Whether the latest unfinished turn ended in a non-recoverable or
    /// turn-fence error that automatic continuation must not retry.
    pub(in crate::app) blocked_by_terminal_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) struct AutoContinueFailureState {
    pub(in crate::app) last_error_code: Option<String>,
    pub(in crate::app) consecutive_same_error: u8,
    pub(in crate::app) total_consecutive_failures: u8,
    pub(in crate::app) circuit_broken: bool,
}

impl AutoContinueFailureState {
    pub(in crate::app) fn record_failure(&mut self, error_code: Option<&str>) {
        let normalized = error_code
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(str::to_ascii_lowercase);
        self.total_consecutive_failures = self.total_consecutive_failures.saturating_add(1);
        if normalized.is_some() && self.last_error_code == normalized {
            self.consecutive_same_error = self.consecutive_same_error.saturating_add(1);
        } else {
            self.last_error_code = normalized;
            self.consecutive_same_error = 1;
        }
        let terminal = self
            .last_error_code
            .as_deref()
            .is_some_and(is_auto_continue_terminal_error_code);
        if terminal
            || self.consecutive_same_error >= AUTO_CONTINUE_MAX_CONSECUTIVE_IDENTICAL_FAILURES
            || self.total_consecutive_failures >= AUTO_CONTINUE_MAX_TOTAL_CONSECUTIVE_FAILURES
        {
            self.circuit_broken = true;
        }
    }

    pub(in crate::app) fn next_countdown_seconds(&self) -> u8 {
        let index = usize::from(self.total_consecutive_failures).min(
            AUTO_CONTINUE_FAILURE_BACKOFF_SECONDS
                .len()
                .saturating_sub(1),
        );
        AUTO_CONTINUE_FAILURE_BACKOFF_SECONDS
            .get(index)
            .copied()
            .unwrap_or(AUTO_CONTINUE_COUNTDOWN_SECONDS)
    }
}

impl AutoContinueTurnStatus {
    /// Turn-boundary verdict that the pre-send queue may act on.
    ///
    /// - `Some(Some(true))`: latest turn completed normally.
    /// - `Some(Some(false))`: latest turn stopped abnormally or is incomplete.
    /// - `Some(None)`: authoritative read confirmed no conversational turn exists.
    /// - `None`: revision is still unjudged (partial load or failed probe).
    pub(in crate::app) fn composer_queue_verdict(self) -> Option<Option<bool>> {
        match self.ended_normally {
            Some(ended_normally) => Some(Some(ended_normally)),
            None if self.confirmed_no_turn => Some(None),
            None => None,
        }
    }
}

pub(in crate::app) struct AutoContinueProbeTask {
    pub(in crate::app) session_updated_at_ms: i64,
    pub(in crate::app) _task: Task<()>,
}

/// One session's completion-probe budget for the revision it is judging.
///
/// The attempt count is what bounds the retry of an answer that could not
/// settle the revision; the timestamp is what spaces those attempts.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct AutoContinueProbeAttempt {
    pub(in crate::app) session_updated_at_ms: i64,
    pub(in crate::app) attempted_at: Instant,
    pub(in crate::app) attempts: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct InlineComposerAttachment {
    pub(in crate::app) attachment: ComposerAttachment,
    pub(in crate::app) marker: String,
}

impl InlineComposerAttachment {
    pub(in crate::app) fn range_in(&self, text: &str) -> Option<Range<usize>> {
        text.find(&self.marker)
            .map(|start| start..start + self.marker.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum InlineAttachmentEdit {
    Backspace,
    Delete,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum InlineAttachmentKeyAction {
    None,
    Handled,
    Remove(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerSuggestionAction {
    Previous,
    Next,
    Apply,
    Dismiss,
}

/// Which half of a delegation row owns the next Enter.
///
/// A collaborator row offers both a reference and a direct delegation. The
/// safe action is the default; the reader moves to the other one with the
/// arrow keys or by clicking its segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum ComposerDelegationAction {
    #[default]
    Reference,
    Delegate,
}

impl ComposerDelegationAction {
    /// The action one Left/Right press moves to, if this row owns the key.
    ///
    /// At the left edge (`Reference`) a Left press is not consumed, so the
    /// caller can fall through to the tab strip; at the right edge (`Delegate`)
    /// a Right press is not consumed either.
    pub(in crate::app) fn moved(self, forward: bool) -> Option<Self> {
        match (forward, self) {
            (true, Self::Reference) => Some(Self::Delegate),
            (false, Self::Delegate) => Some(Self::Reference),
            _ => None,
        }
    }

    pub(in crate::app) fn is_delegate(self) -> bool {
        self == Self::Delegate
    }
}

/// Which list of the composer popup is showing.
///
/// A `/` popup carries the Agent's commands and the reusable Prompts; an `@`
/// popup carries the workspace files, the collaborators a reader may hand work
/// to, and the conversations a task may point at. `$` keeps its single Skills
/// panel, which is [`Self::Commands`]' list, so a trigger without tabs still has
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum ComposerSuggestionTab {
    #[default]
    Commands,
    Phrases,
    Files,
    Delegation,
    Sessions,
}

impl ComposerSuggestionTab {
    /// The tabs a trigger opens, in header order.
    pub(in crate::app) fn tabs(trigger: Option<AgentCommandTrigger>) -> &'static [Self] {
        match trigger {
            Some(AgentCommandTrigger::Slash) => &[Self::Commands, Self::Phrases],
            Some(AgentCommandTrigger::Mention) => &[Self::Files, Self::Delegation, Self::Sessions],
            _ => &[Self::Commands],
        }
    }

    /// Stable element-id fragment for this tab's header button.
    pub(in crate::app) fn id(self) -> &'static str {
        match self {
            Self::Commands => "commands",
            Self::Phrases => "phrases",
            Self::Files => "files",
            Self::Delegation => "delegation",
            Self::Sessions => "sessions",
        }
    }

    /// The rows this tab shows, given every list from one discovery result.
    ///
    /// `commands` is the discovery's primary list, which is what a `$` skills
    /// popup and an `@` file popup both show on their first tab.
    pub(in crate::app) fn rows<'a>(
        self,
        commands: &'a [AgentCommandEntry],
        phrases: &'a [AgentCommandEntry],
        files: &'a [AgentCommandEntry],
        delegation: &'a [AgentCommandEntry],
        sessions: &'a [AgentCommandEntry],
    ) -> &'a [AgentCommandEntry] {
        match self {
            Self::Commands => commands,
            Self::Phrases => phrases,
            Self::Files => files,
            Self::Delegation => delegation,
            Self::Sessions => sessions,
        }
    }

    /// The tab one `Left` (`forward == false`) or `Right` press moves to.
    ///
    /// A trigger's tabs clamp instead of wrapping, so a press that cannot
    /// change the tab falls through to the caret's usual movement.
    pub(in crate::app) fn moved(self, tabs: &[Self], forward: bool) -> Self {
        let Some(index) = tabs.iter().position(|tab| *tab == self) else {
            return tabs.first().copied().unwrap_or(self);
        };
        let next = if forward {
            tabs.get(index + 1)
        } else {
            index.checked_sub(1).and_then(|index| tabs.get(index))
        };
        next.copied().unwrap_or(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerTarget {
    Session,
    NewSession,
}

impl ComposerTarget {
    pub(in crate::app) fn id(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::NewSession => "new-session",
        }
    }
}

/// Where one composer discovery runs, and how its outcome is read back.
///
/// `@` resolves the workspace file tree, the collaborator catalogue and the
/// conversations — file and database work that never asks a provider — so it
/// runs on the background executor: the async runtime carries the Agents' own
/// I/O and timeline work, and a popup must not queue its rows behind that. `/`
/// and `$` do ask the Agent, which needs the runtime.
pub(in crate::app) enum ComposerDiscovery {
    Background(Task<vibex_core::VibexResult<vibex_core::AgentCommandDiscovery>>),
    Async(
        Task<
            Result<
                vibex_core::VibexResult<vibex_core::AgentCommandDiscovery>,
                gpui_tokio::JoinError,
            >,
        >,
    ),
}

impl ComposerDiscovery {
    pub(in crate::app) async fn outcome(
        self,
    ) -> vibex_core::VibexResult<vibex_core::AgentCommandDiscovery> {
        match self {
            Self::Background(task) => task.await,
            Self::Async(task) => task.await.unwrap_or_else(|error| {
                Err(vibex_core::VibexError::process(
                    "composer_discovery_task_failed",
                    error.to_string(),
                ))
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerSuggestionContext {
    pub(in crate::app) target: ComposerTarget,
    pub(in crate::app) request: AgentCommandDiscoverRequest,
    pub(in crate::app) character_range: Range<usize>,
}

/// A composer trigger the reader explicitly closed with Escape.
///
/// Moving the caret through text that already contains `/`, `@` or `$` must not
/// reopen the popup, and neither may the keystroke that follows: while the same
/// token stays under the caret the menu stays closed. Leaving the token, or a
/// trigger at a different offset, clears this so the next one opens normally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct ComposerSuggestionDismissal {
    pub(in crate::app) target: ComposerTarget,
    pub(in crate::app) start: usize,
}

/// What a refresh of the composer's suggestions should do.
///
/// The decision is a plain function so the "typing opens, moving the caret does
/// not" rule can be tested without a window: [`Self::Open`] when the token is
/// new, [`Self::Suppressed`] while it is the one Escape just closed, and
/// [`Self::Clear`] when the caret is no longer in a trigger at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerSuggestionRefresh {
    Open,
    Suppressed,
    Clear,
}

impl ComposerSuggestionRefresh {
    pub(in crate::app) fn decide(
        dismissed: Option<ComposerSuggestionDismissal>,
        target: ComposerTarget,
        trigger_start: Option<usize>,
    ) -> Self {
        match trigger_start {
            None => Self::Clear,
            Some(start) => {
                let dismissed_here =
                    dismissed == Some(ComposerSuggestionDismissal { target, start });
                if dismissed_here {
                    Self::Suppressed
                } else {
                    Self::Open
                }
            }
        }
    }
}

/// `Up`/`Down` recall of the selected session's earlier user messages.
///
/// `index` walks that session's user messages from newest (`len - 1`) to oldest
/// (`0`); `None` means the composer holds live text rather than a recalled
/// message. `draft` keeps whatever the composer held when the walk started, so
/// stepping past the newest message — or pressing Escape — restores it instead
/// of leaving a recalled message behind. `session_id` pins the walk to one
/// session, so switching sessions cannot resume a stale cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::app) struct ComposerHistoryState {
    pub(in crate::app) draft: Option<InputContent>,
    pub(in crate::app) index: Option<usize>,
    pub(in crate::app) session_id: Option<VibexSessionId>,
}

/// Older entry for `Up`: entering the walk lands on the newest message, and the
/// oldest message is sticky rather than wrapping around to the newest.
pub(in crate::app) fn composer_history_previous(index: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match index {
        None => Some(len - 1),
        Some(0) => Some(0),
        Some(index) => Some(index - 1),
    }
}

/// Newer entry for `Down`; `None` means the walk ran past the newest message
/// and the composer returns to its draft. `Down` never starts a walk on its
/// own, so an empty composer cannot scroll forward into history.
pub(in crate::app) fn composer_history_next(index: Option<usize>, len: usize) -> Option<usize> {
    match index {
        Some(index) if index + 1 < len => Some(index + 1),
        _ => None,
    }
}

/// One session's unsent Composer content, saved outside that session's view.
///
/// The textarea is the live editor, but it belongs to a view the bounded view
/// cache may evict — or release when the session leaves a group — so the draft
/// is also kept here, keyed by session. Text, atomic reference tokens, inline
/// attachments, the command entry the popup resolved and the marker serial stay
/// together: restoring the text without the rest would turn an attachment back
/// into raw marker text and drop the command the draft had selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerDraft {
    pub(in crate::app) content: InputContent,
    pub(in crate::app) attachments: Vec<InlineComposerAttachment>,
    pub(in crate::app) command_entry: Option<AgentCommandEntry>,
    pub(in crate::app) attachment_serial: u64,
    pub(in crate::app) schedule: Option<MessageSchedule>,
}

impl ComposerDraft {
    /// Whether the draft has nothing left to send.
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.content.text().trim().is_empty()
            && self.attachments.is_empty()
            && self.schedule.is_none()
    }

    /// Drops attachments whose marker the reader deleted from the text.
    ///
    /// The marker is what positions an attachment in the document; one whose
    /// marker is gone is no longer part of the draft, and restoring it would
    /// resurrect a file the reader removed.
    pub(in crate::app) fn normalize(&mut self) {
        let text = self.content.text().clone();
        self.attachments
            .retain(|attachment| attachment.range_in(&text).is_some());
    }
}

/// The unsent Composer drafts of the workbench, one per session.
///
/// Deliberately outside [`SessionView`]: a stored view is evicted under memory
/// pressure and its textarea goes with it, while a draft the reader has typed
/// but not sent has to survive the switch — and a later visit has to bring it
/// back.
/// Marks the queued message currently being edited inside the Composer input.
///
/// The message stays in `composer_queue` at its original position while the
/// reader rewrites it, so the dispatcher must hold its slot back. On send the
/// message is updated in place by id, which keeps its queue position for free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct ComposerQueueEditInComposer {
    pub(in crate::app) message_id: u64,
}

#[derive(Debug, Default)]
pub(in crate::app) struct ComposerDraftStore {
    pub(in crate::app) drafts: BTreeMap<String, ComposerDraft>,
}

impl ComposerDraftStore {
    /// Saves one session's draft, or removes it when nothing is left.
    pub(in crate::app) fn save(&mut self, session_id: &str, mut draft: ComposerDraft) {
        draft.normalize();
        if draft.is_empty() {
            self.drafts.remove(session_id);
        } else {
            self.drafts.insert(session_id.to_string(), draft);
        }
    }

    pub(in crate::app) fn get(&self, session_id: &str) -> Option<&ComposerDraft> {
        self.drafts.get(session_id)
    }

    /// Takes the draft a send consumed, so it cannot come back.
    pub(in crate::app) fn consume(&mut self, session_id: &str) -> Option<ComposerDraft> {
        self.drafts.remove(session_id)
    }

    pub(in crate::app) fn forget(&mut self, session_id: &str) {
        self.drafts.remove(session_id);
    }

    /// Drops the drafts of sessions that no longer exist.
    pub(in crate::app) fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.drafts.retain(|session_id, _| keep(session_id));
    }
}

pub(in crate::app) fn composer_suggestion_collection_matches(
    current: &ComposerSuggestionContext,
    next: &ComposerSuggestionContext,
) -> bool {
    current.target == next.target
        && current.request.agent_id == next.request.agent_id
        && current.request.provider_profile_id == next.request.provider_profile_id
        && current.request.session_id == next.request.session_id
        && current.request.workspace_id == next.request.workspace_id
        && current.request.trigger == next.request.trigger
}

/// The second half of a suggestion row: what the entry points at.
///
/// A file reference shows the path behind its name. Every other reference shows
/// the description the authority wrote for it — a collaborator's account and
/// model, a session's Agent — because those entries have no path, and the
/// configurations of one Agent are otherwise a column of identical rows.
pub(in crate::app) fn composer_suggestion_description(entry: &AgentCommandEntry) -> Option<String> {
    if entry.source_kind == AgentCommandSourceKind::Reference
        && let Some(path) = entry.reference_path.as_deref()
    {
        return Some(path.to_string());
    }
    entry
        .description
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        // A collaborator is described by the account it runs as and the model
        // it runs — both written by the runtime — and the account is the one
        // name this client has a word of its own for.
        .map(runtime_attribution_line)
}

/// The icon a suggestion row draws beside its name.
///
/// References share one source kind but not one nature: a workspace file, a
/// collaborator and a conversation all arrive as `Reference`, and the list is
/// easier to read when each is drawn as what it is. The component icon set has
/// no conversation glyph, so a referenced conversation borrows the tray that
/// receives one.
pub(in crate::app) fn composer_suggestion_icon(entry: &AgentCommandEntry) -> IconName {
    if entry.source_kind == AgentCommandSourceKind::Reference {
        let carries = |key: &str| entry.metadata.iter().any(|metadata| metadata.key == key);
        if carries(vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY) {
            return IconName::Bot;
        }
        if carries(vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY) {
            return IconName::Inbox;
        }
    }
    command_source_icon(entry.source_kind)
}

/// Whether one suggestion row is an Agent reference or the direct delegation
/// action beside it.
///
/// The metadata key is the current witness, but an older authority may only
/// send the stable id shape, so both are read. A workspace file shares the
/// `Reference` source kind and must not borrow the Agent treatment.
pub(in crate::app) fn composer_suggestion_is_agent(entry: &AgentCommandEntry) -> bool {
    entry.source_kind == AgentCommandSourceKind::Reference
        && (entry
            .metadata
            .iter()
            .any(|metadata| metadata.key == vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY)
            || entry.id.starts_with("reference:agent:")
            || entry.id.starts_with("delegate-now:"))
}

/// Whether one suggestion row is the direct "delegate now" action.
pub(in crate::app) fn composer_suggestion_is_delegate_now(entry: &AgentCommandEntry) -> bool {
    entry
        .metadata
        .iter()
        .any(|metadata| metadata.key == vibex_desktop_runtime::COMPOSER_DELEGATE_NOW_KEY)
        || entry.id.starts_with("delegate-now:")
}

/// The delegation rows the desktop offers.
///
/// A direct-action entry is the old wire shape from an authority that still
/// sends one per collaborator. The row it belongs to now carries both actions,
/// so the extra entry is dropped instead of drawn twice. Keeping the filter
/// here also lets an older paired runtime work with the new row.
pub(in crate::app) fn delegation_suggestions(
    entries: Vec<AgentCommandEntry>,
) -> Vec<AgentCommandEntry> {
    entries
        .into_iter()
        .filter(|entry| !composer_suggestion_is_delegate_now(entry))
        .collect()
}

/// Whether one suggestion row points at a conversation.
pub(in crate::app) fn composer_suggestion_is_session(entry: &AgentCommandEntry) -> bool {
    entry.id.starts_with("reference:session:")
        || entry
            .metadata
            .iter()
            .any(|metadata| metadata.key == vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY)
}

/// Extracts the referenced session id from a composer conversation suggestion row.
pub(in crate::app) fn composer_suggestion_session_id(
    entry: &AgentCommandEntry,
) -> Option<VibexSessionId> {
    if let Some(value) = entry
        .metadata
        .iter()
        .find(|metadata| metadata.key == vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY)
        .map(|metadata| metadata.value.as_str())
        && let Some(session_id) =
            vibex_core::VibexUseRef::parse(value).and_then(|reference| reference.session_id())
    {
        return Some(session_id);
    }
    entry
        .id
        .strip_prefix("reference:session:")
        .and_then(|id| VibexSessionId::parse(id.trim()).ok())
}

/// Splits one discovery's `@` rows into the delegation tab's and the
/// conversation tab's.
///
/// A current authority sends the two lists apart, so this mostly just applies
/// the delegation filters. An older paired authority still folds the
/// conversations into `delegation_entries`: those rows are moved rather than
/// drawn under Agent delegation, where the popup would offer a hand-off
/// control that cannot carry a conversation. Duplicate ids collapse so a
/// mixed answer cannot draw a row twice.
pub(in crate::app) fn split_mention_suggestions(
    delegation_entries: Vec<AgentCommandEntry>,
    session_entries: Vec<AgentCommandEntry>,
) -> (Vec<AgentCommandEntry>, Vec<AgentCommandEntry>) {
    let mut collaborators = Vec::new();
    let mut conversations = Vec::new();
    for entry in delegation_entries {
        if composer_suggestion_is_session(&entry) && !composer_suggestion_is_agent(&entry) {
            conversations.push(entry);
        } else {
            collaborators.push(entry);
        }
    }
    conversations.extend(session_entries);
    let mut seen = std::collections::HashSet::new();
    conversations.retain(|entry| seen.insert(entry.id.clone()));
    (delegation_suggestions(collaborators), conversations)
}

/// One row of the composer's `/` popup, without the app-specific handlers the
/// caller attaches.
///
/// A command row stays one line: the name and its provider-written description.
/// A quick phrase row previews the text the phrase inserts — the thing the user
/// is actually choosing between — on a wrapped second line, so a phrase that is
/// a whole instruction is readable in a narrow window instead of ending in an
/// ellipsis halfway through.
///
/// Both layouts keep the row's promise that nothing runs off its right edge:
/// the name is capped at [`COMPOSER_SUGGESTION_NAME_WIDTH_FRACTION`] and
/// truncates, the preview takes the rest and truncates when even the wrapped
/// lines are not enough, and the source badge keeps its own width. The
/// Config Center holds the unabridged text.
/// Extracts `(side_chat_tag, optional_parent_title)` when a composer `@`
/// session suggestion entry represents a side chat.
pub(in crate::app) fn composer_suggestion_side_chat_display(
    entry: &AgentCommandEntry,
) -> Option<(String, Option<String>)> {
    if !composer_suggestion_is_session(entry) || composer_suggestion_is_agent(entry) {
        return None;
    }
    let display_label = entry.label.trim_start_matches(['/', '$', '@']).trim();
    let has_parent_meta = entry
        .metadata
        .iter()
        .any(|m| m.key == vibex_desktop_runtime::COMPOSER_SESSION_SIDE_CHAT_PARENT_ID_KEY);
    let parsed_label = vibex_ui::inline_token::split_side_chat_mention_label(display_label);
    if !has_parent_meta && parsed_label.is_none() {
        return None;
    }
    let meta_parent_title = entry
        .metadata
        .iter()
        .find(|m| m.key == vibex_desktop_runtime::COMPOSER_SESSION_SIDE_CHAT_PARENT_TITLE_KEY)
        .map(|m| m.value.trim().to_string())
        .filter(|value| !value.is_empty());
    let (side_tag, label_parent) = match parsed_label {
        Some((tag, parent)) => (tag.to_string(), parent.map(str::to_string)),
        None => (
            if display_label.is_empty() {
                "Side Chat".to_string()
            } else {
                display_label.to_string()
            },
            None,
        ),
    };
    Some((side_tag, meta_parent_title.or(label_parent)))
}

pub(in crate::app) fn composer_suggestion_side_chat_accent(theme: &Theme) -> Hsla {
    let syntax = &theme.highlight_theme.style.syntax;
    syntax
        .type_
        .and_then(|entry| gpui::HighlightStyle::from(entry).color)
        .or_else(|| {
            syntax
                .constructor
                .and_then(|entry| gpui::HighlightStyle::from(entry).color)
        })
        .unwrap_or(theme.magenta)
}

pub(in crate::app) fn composer_suggestion_row(
    target: ComposerTarget,
    entry: &AgentCommandEntry,
    selected: bool,
    phrase_layout: bool,
    agent_identity: Option<&str>,
    trailing: Option<AnyElement>,
    theme: &Theme,
) -> Stateful<Div> {
    let agent_row = agent_identity.is_some();
    let side_chat_display = (!agent_row)
        .then(|| composer_suggestion_side_chat_display(entry))
        .flatten();
    let display_label = entry.label.trim_start_matches(['/', '$', '@']).to_string();
    let description = if agent_row {
        None
    } else {
        composer_suggestion_description(entry)
    };
    // A collaborator row is the choice of *who*, not *what they will run on*.
    // The configuration belongs to the chip the row inserts: picking the row
    // puts the caret on that chip, and the composer's own controls then show —
    // and change — the provider, model, depth and mode. Printing a provider and
    // model here would describe a configuration the reader has not chosen yet,
    // and would go stale the moment they tune the chip.
    let source_label = if agent_row {
        "Agent".to_string()
    } else if side_chat_display.is_some() {
        description
            .clone()
            .unwrap_or_else(|| "Side Chat".to_string())
    } else {
        command_source_label(entry.source_kind).to_string()
    };
    let aria_label = if let Some((ref side_tag, ref parent_title)) = side_chat_display {
        match (parent_title, description.as_ref()) {
            (Some(parent), Some(desc)) => format!("{side_tag} · {parent}, {desc}"),
            (Some(parent), None) => format!("{side_tag} · {parent}"),
            (None, Some(desc)) => format!("{side_tag}, {desc}"),
            (None, None) => side_tag.clone(),
        }
    } else {
        description
            .as_ref()
            .map(|description| format!("{display_label}, {description}"))
            .unwrap_or_else(|| display_label.clone())
    };
    let side_chat_accent = composer_suggestion_side_chat_accent(theme);
    let is_side_chat_row = side_chat_display.is_some();

    let name = if let Some((side_tag, parent_title)) = side_chat_display {
        let badge_bg = if selected {
            theme.accent_foreground.opacity(0.18)
        } else {
            side_chat_accent.opacity(0.15)
        };
        let badge_fg = if selected {
            theme.accent_foreground
        } else {
            side_chat_accent
        };
        let parent_fg = if selected {
            theme.accent_foreground.opacity(0.92)
        } else {
            theme.popover_foreground.opacity(0.88)
        };
        h_flex()
            .debug_selector(|| "composer-suggestion-name".to_string())
            .min_w_0()
            .flex_1()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .debug_selector(|| "composer-suggestion-side-chat-badge".to_string())
                    .flex_none()
                    .px(px(5.5))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(badge_bg)
                    .text_xs()
                    .font_medium()
                    .text_color(badge_fg)
                    .child(side_tag),
            )
            .when_some(parent_title, |this, parent| {
                this.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_sm()
                        .text_color(parent_fg)
                        .child(parent),
                )
            })
            .into_any_element()
    } else {
        div()
            // The debug selector is a flat key because `debug_bounds` takes a
            // `&'static str`; the tests that read it render a single row.
            .debug_selector(|| "composer-suggestion-name".to_string())
            .min_w_0()
            .max_w(relative(COMPOSER_SUGGESTION_NAME_WIDTH_FRACTION))
            .truncate()
            .text_sm()
            .font_medium()
            .child(display_label)
            .into_any_element()
    };

    let description = (!is_side_chat_row)
        .then_some(description)
        .flatten()
        .map(|description| {
            div()
                .debug_selector(|| "composer-suggestion-description".to_string())
                .min_w_0()
                .flex_1()
                .pl_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .when(phrase_layout, |this| {
                    // Wrapping is what buys the room: two short lines hold more of
                    // the phrase than one long line that has to truncate.
                    this.whitespace_normal().line_clamp(2)
                })
                .when(!phrase_layout, |this| this.truncate())
                .child(description)
        });

    h_flex()
        .id(format!("composer-suggestion:{}:{}", target.id(), entry.id))
        .debug_selector(|| "composer-suggestion-row".to_string())
        .role(Role::ListBoxOption)
        .aria_selected(selected)
        .aria_label(aria_label)
        .w_full()
        .h(px(composer_suggestion_row_height(phrase_layout)))
        .min_w_0()
        .items_center()
        .gap_2()
        .rounded(px(7.0))
        .px(px(9.0))
        .cursor_pointer()
        .text_color(theme.popover_foreground)
        .when(selected, |this| {
            this.bg(theme.accent).text_color(theme.accent_foreground)
        })
        .hover(|this| this.bg(theme.accent).text_color(theme.accent_foreground))
        .child(match agent_identity {
            Some(identity) => div()
                .debug_selector(|| "composer-suggestion-agent-logo".to_string())
                .size(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(runtime_agent_icon_sized(identity, px(18.0))),
            None if is_side_chat_row => div()
                .size(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .bg(if selected {
                    theme.accent_foreground.opacity(0.16)
                } else {
                    side_chat_accent.opacity(0.14)
                })
                .child(
                    Icon::default()
                        .path("icons/vibex/message-square.svg")
                        .size(px(13.5))
                        .text_color(if selected {
                            theme.accent_foreground
                        } else {
                            side_chat_accent
                        }),
                ),
            None => div()
                .size(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(composer_suggestion_icon(entry))
                        .small()
                        .text_color(theme.muted_foreground),
                ),
        })
        .child(
            h_flex()
                .min_w_0()
                .flex_1()
                .child(name)
                .when_some(description, |this, description| this.child(description)),
        )
        .child(
            h_flex()
                .min_w_0()
                .flex_none()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| "composer-suggestion-source".to_string())
                        .min_w_0()
                        .max_w(px(COMPOSER_SUGGESTION_PROVIDER_WIDTH))
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(source_label),
                )
                .when_some(trailing, |this, trailing| this.child(trailing)),
        )
}

/// The `/` popup's scrollable row list.
///
/// The list owns a definite height rather than a maximum: the popup shell is
/// content-sized, so a scroll area under it grows to its rows and the shell
/// merely clips them. Plain `overflow_y_scroll` keeps `handle` as the real
/// scroll driver — `overflow_y_scrollbar()` wraps the element in a second,
/// keyed scroller, leaving `handle` tracking a region nothing moves — and the
/// pinned bar stays put while the rows travel under it.
pub(in crate::app) fn composer_suggestion_scroll(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    list_height: f32,
    rows: Vec<AnyElement>,
    empty_state: Option<AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .track_scroll(handle)
        .w_full()
        .h(px(list_height))
        .p(px(4.0))
        .children(rows)
        .when_some(empty_state, |this, empty_state| this.child(empty_state))
        .overflow_y_scroll()
        .pinned_scrollbar(handle, ScrollbarAxis::Vertical)
        .scroll_gutter()
        .into_any_element()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerCommandInvocation {
    pub(in crate::app) command_id: Option<String>,
    pub(in crate::app) trigger: AgentCommandTrigger,
    pub(in crate::app) source_kind: AgentCommandSourceKind,
    pub(in crate::app) command_text: String,
    pub(in crate::app) command_name: Option<String>,
    pub(in crate::app) arguments: Option<String>,
    pub(in crate::app) prompt_id: Option<PromptId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerQueueMessage {
    pub(in crate::app) id: u64,
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) desired_runtime: SessionRuntimeSelection,
    pub(in crate::app) text: String,
    pub(in crate::app) attachments: Vec<MessageAttachment>,
    pub(in crate::app) command_invocation: Option<ComposerCommandInvocation>,
    pub(in crate::app) scheduled_at_ms: Option<i64>,
    /// The `@` references the message was written with, resolved into the
    /// provider-only route note when it is finally sent.
    ///
    /// It travels with the message instead of being recomputed from the
    /// textarea, because a queued message is sent long after the reader moved
    /// on — and the reference identity has to survive that wait.
    pub(in crate::app) mentions: Vec<vibex_core::VibexUseMention>,
    /// The idempotency key this message will submit with.
    ///
    /// It is minted when the message becomes queued rather than at the send
    /// boundary, so the key a restored entry replays with is the key its
    /// original send used. That is what turns a replay after an abrupt restart
    /// into the same durable submission instead of a second turn. See
    /// [`ComposerQueueEntry::dispatch_key`].
    pub(in crate::app) dispatch_key: String,
}

impl ComposerQueueMessage {
    /// What the queued message reads as on one line, pictures included.
    ///
    /// The shared projection is what a session title and the drag chip both
    /// read, so a message of nothing but a screenshot reads as its label rather
    /// than as a count that says nothing about which picture it was.
    pub(in crate::app) fn display_text(&self) -> String {
        vibex_core::user_message_display_text(&self.text, &self.attachments)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The idempotency key one queued message submits with.
///
/// The key names the message, not the moment it was sent: a queued entry keeps
/// the key it was minted with, so a queue restored after a restart replays the
/// submission its original send already made instead of minting a new one. A
/// clock in the key defeats exactly the case this has to survive — the same
/// entry handed over twice.
///
/// It is minted from a fresh request id rather than from the queue serial
/// because a serial is only a local element id: the queue renumbers it when a
/// file carries duplicates, and it restarts from the highest id whenever the
/// persisted queue empties. A reused serial would make two different messages
/// share one key, and the second would be swallowed as a replay of the first.
pub(in crate::app) fn mint_composer_queue_dispatch_key() -> String {
    format!("gpui:queued:{}", RequestId::new().as_str())
}

#[derive(Default)]
pub(in crate::app) struct ParkedComposerQueueState {
    pub(in crate::app) queue: Vec<ComposerQueueMessage>,
    pub(in crate::app) serial: u64,
    pub(in crate::app) restore_pending: bool,
    pub(in crate::app) synced_remote_message_ids: BTreeSet<u64>,
    pub(in crate::app) manual_session_ids: BTreeSet<String>,
    pub(in crate::app) paused_session_ids: BTreeSet<String>,
    pub(in crate::app) ready_after_continuation_session_ids: BTreeSet<String>,
    pub(in crate::app) interrupted_session_ids: BTreeSet<String>,
    pub(in crate::app) steering_dispatches: BTreeMap<String, u64>,
    pub(in crate::app) dispatch_fences: BTreeMap<String, ComposerQueueDispatchFence>,
}

/// Authority-scoped optimistic user messages and pending-turn bookkeeping
/// parked while another authority is displayed.
///
/// Switching away from a remote authority clears the active timeline views and
/// in-memory caches via [`VibexWorkbench::reset_authority_state`]. Unlike the
/// local embedded runtime, a remote authority does not rehydrate in-flight
/// optimistic rows from a local submission table on overview load, so without
/// parking them per authority an optimistic user message would vanish until the
/// authoritative `UserMessage` item arrives from the remote host.
#[derive(Default)]
pub(in crate::app) struct ParkedOptimisticSubmissionState {
    pub(in crate::app) optimistic_user_messages: BTreeMap<String, Vec<OptimisticUserMessage>>,
    pub(in crate::app) remote_pending_submission_keys: BTreeMap<String, VibexSessionId>,
    pub(in crate::app) pending_agent_turn_session_ids: BTreeSet<String>,
    pub(in crate::app) pending_agent_turn_revisions: BTreeMap<String, PendingAgentTurnRevision>,
    pub(in crate::app) pending_new_session_titles: HashMap<String, String>,
}

impl ParkedOptimisticSubmissionState {
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.optimistic_user_messages.is_empty()
            && self.remote_pending_submission_keys.is_empty()
            && self.pending_agent_turn_session_ids.is_empty()
            && self.pending_agent_turn_revisions.is_empty()
            && self.pending_new_session_titles.is_empty()
    }
}

/// Authority-scoped project unread completion marks and watermarks parked
/// while another runtime holds the focal workbench canvas.
///
/// Without per-authority parking, switching from local to a remote instance
/// wipes local unread state (or leaks focal remote unread marks into parked
/// local snapshots served over the embedded bridge).
#[derive(Default)]
pub(in crate::app) struct ParkedUnreadState {
    pub(in crate::app) session_ids: BTreeSet<String>,
    pub(in crate::app) message_counts: BTreeMap<String, usize>,
    pub(in crate::app) completion_watermarks: BTreeMap<String, i64>,
}

impl ParkedUnreadState {
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.session_ids.is_empty()
            && self.message_counts.is_empty()
            && self.completion_watermarks.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerQueueInterruptBehavior {
    Pause,
    Steer,
}

/// What a queue mutation from a client needs a window for.
///
/// A bridge request arrives inside an update of this entity, so it cannot open
/// the window that owns the queue and re-enter itself. The mutation lands in
/// the state immediately — that is what the response reports — and these run
/// afterwards, in one deferred pass.
#[derive(Debug, Clone)]
pub(in crate::app) enum QueueWorkDeferred {
    /// Arm the clock that releases scheduled messages.
    ArmClock,
    /// Re-evaluate one session's head, because the reader lifted its hold.
    ReleaseHead {
        session_id: VibexSessionId,
        behavior: ComposerQueueDispatchBehavior,
    },
    /// Promote one message and send it now, stopping the turn holding it back.
    ///
    /// The message names its own session, so only the id travels.
    SendNow { message_id: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerQueueDispatchBehavior {
    Automatic,
    Scheduled,
    ForceNext,
    AfterInterrupt,
    AfterCompletion,
    /// The user sent from the composer while the session was idle. The queue
    /// advances even when the latest turn stopped abnormally, because the user's
    /// own send is the instruction to continue; Auto/Manual send mode still
    /// applies.
    ExplicitSend,
}

/// The queued message the rest of the pre-send queue is waiting on.
///
/// The queue advances one message at a time: after an entry leaves it, the
/// entries behind it wait while that message's turn still occupies its session,
/// and only then may the next entry leave.
#[derive(Debug, Clone)]
pub(in crate::app) struct ComposerQueueDispatchFence {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) message_id: u64,
    /// A command runs no conversational turn of its own, so its submission is
    /// the boundary that releases the queue.
    pub(in crate::app) awaits_turn: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerRuntimeMenuView {
    AuthSource,
    Authentication,
    Model,
}

/// Keyboard navigation intent for the provider/model list, translated from the
/// search input's own actions so the bindings owned by `Input` never win first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum RuntimeProviderNav {
    Previous,
    Next,
    Apply,
    Dismiss,
}

/// Everything the provider/model keyboard handler needs to resolve the visible
/// choice list; cloned once per action listener instead of five separate captures.
#[derive(Clone)]
pub(in crate::app) struct RuntimeProviderNavContext {
    pub(in crate::app) agent_id: AgentId,
    pub(in crate::app) catalog: SessionRuntimeOptionCatalog,
    pub(in crate::app) selected: Option<SessionRuntimeSelection>,
    pub(in crate::app) preferred: Option<SessionRuntimeSelection>,
    pub(in crate::app) search: Entity<InputState>,
    pub(in crate::app) new_session: bool,
}

#[derive(Clone)]
pub(in crate::app) struct RuntimeAuthenticationMenuState {
    pub(in crate::app) agent_id: AgentId,
    pub(in crate::app) auth_source: RuntimeAuthSource,
    pub(in crate::app) context: Option<AgentAuthContext>,
    pub(in crate::app) catalog: Option<AgentAuthCatalog>,
    pub(in crate::app) loading: bool,
    pub(in crate::app) pending: bool,
    pub(in crate::app) error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum RuntimeFeatureTarget {
    NewSession,
    ActiveSession,
}

/// Whether the new-session page can offer one built-in panel for the Agent in
/// the draft, and the sentence to show when it cannot.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) enum SessionToolAvailability {
    Available,
    Unavailable(&'static str),
}

/// One panel's answer for one session, as every surface draws it.
///
/// `enabled` is what the session runs with; `availability` says whether the
/// Agent could have offered the panel at all. They are separate because "off
/// because the reader turned it off" and "off because this Agent can never
/// have it" must not look the same.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct SessionToolState {
    pub(in crate::app) tool: AgentBuiltinTool,
    pub(in crate::app) enabled: bool,
    pub(in crate::app) availability: SessionToolAvailability,
}

impl SessionToolState {
    /// Whether this panel is actually active for the session: enabled and
    /// deliverable to the Agent on its transport.
    pub(in crate::app) fn is_active(&self) -> bool {
        self.enabled && matches!(self.availability, SessionToolAvailability::Available)
    }
}

/// Which built-in device/desktop controllers an Agent session is currently driving.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) struct SessionActiveControls {
    pub(in crate::app) browser: bool,
    pub(in crate::app) computer: bool,
    pub(in crate::app) phone: bool,
}

impl SessionActiveControls {
    pub(in crate::app) fn is_empty(self) -> bool {
        !self.browser && !self.computer && !self.phone
    }

    pub(in crate::app) fn active_tools(self) -> Vec<AgentBuiltinTool> {
        let mut tools = Vec::with_capacity(3);
        if self.browser {
            tools.push(AgentBuiltinTool::Browser);
        }
        if self.computer {
            tools.push(AgentBuiltinTool::Computer);
        }
        if self.phone {
            tools.push(AgentBuiltinTool::Phone);
        }
        tools
    }

    pub(in crate::app) fn set(&mut self, tool: AgentBuiltinTool, active: bool) -> bool {
        let slot = match tool {
            AgentBuiltinTool::Browser => &mut self.browser,
            AgentBuiltinTool::Computer => &mut self.computer,
            AgentBuiltinTool::Phone => &mut self.phone,
        };
        if *slot == active {
            return false;
        }
        *slot = active;
        true
    }

    /// Clears turn-scoped controllers (browser and computer) once a turn settles
    /// or is interrupted. Phone control holds an exclusive virtual-screen lease
    /// across idle turns until released explicitly.
    pub(in crate::app) fn clear_turn_scoped(&mut self) -> bool {
        let changed = self.browser || self.computer;
        self.browser = false;
        self.computer = false;
        changed
    }
}

pub(in crate::app) fn session_can_hold_turn_scoped_control(
    session: &AgentSession,
    row_state: AgentSessionState,
) -> bool {
    if !session_belongs_on_sidebar(session) {
        return false;
    }
    if session.is_terminal() {
        return session.state != AgentSessionState::Closed
            && !matches!(
                session.terminal_activity(),
                Some(vibex_core::TerminalActivity::Idle | vibex_core::TerminalActivity::Failed)
            );
    }
    matches!(
        row_state,
        AgentSessionState::Running | AgentSessionState::NeedsInput
    )
}

pub(in crate::app) fn sidebar_active_control_icon_path(tool: AgentBuiltinTool) -> &'static str {
    match tool {
        AgentBuiltinTool::Browser => "icons/vibex/globe.svg",
        AgentBuiltinTool::Computer => "icons/vibex/monitor.svg",
        AgentBuiltinTool::Phone => "icons/vibex/smartphone.svg",
    }
}

pub(in crate::app) fn sidebar_active_control_tooltip(tool: AgentBuiltinTool) -> &'static str {
    match tool {
        AgentBuiltinTool::Browser => {
            locale::text("Controlling browser", "正在控制浏览器", "正在控制瀏覽器")
        }
        AgentBuiltinTool::Computer => {
            locale::text("Controlling computer", "正在控制电脑", "正在控制電腦")
        }
        AgentBuiltinTool::Phone => {
            locale::text("Controlling phone", "正在控制手机", "正在控制手機")
        }
    }
}

pub(in crate::app) fn sidebar_active_control_slug(tool: AgentBuiltinTool) -> &'static str {
    match tool {
        AgentBuiltinTool::Browser => "browser",
        AgentBuiltinTool::Computer => "computer",
        AgentBuiltinTool::Phone => "phone",
    }
}

#[derive(Debug, Clone)]
pub(in crate::app) enum RuntimeChoiceMenuAction {
    NewSession(SessionRuntimeSelection),
    Feature {
        target: RuntimeFeatureTarget,
        feature_id: String,
        value: String,
    },
}

#[derive(Debug, Clone)]
pub(in crate::app) struct RuntimeChoiceMenuItem {
    pub(in crate::app) id: String,
    pub(in crate::app) label: String,
    pub(in crate::app) selected: bool,
    pub(in crate::app) action: RuntimeChoiceMenuAction,
}

/// One selectable base branch for the new-session worktree form.
///
/// The gpui-kit `Select` owns the menu, the search field, and the keyboard
/// navigation here, so this type only has to describe a branch.
#[derive(Clone)]
pub(in crate::app) struct NewSessionBaseRefChoice {
    pub(in crate::app) name: String,
}

impl SearchableListItem for NewSessionBaseRefChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.name.clone().into()
    }

    fn value(&self) -> &Self::Value {
        &self.name
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .min_w_0()
            .gap_2()
            .child(
                sidebar_icon("icons/vibex/git-branch.svg")
                    .size(px(14.0))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div().min_w_0().truncate().child(self.name.clone()))
    }
}

/// One filing destination the new-session page can put its draft under.
///
/// The choice carries the label the menu draws and the id the placement tree
/// files by, so the control never has to look a destination up again by name.
/// The depth indents a nested folder under its parent, which is what makes the
/// menu read as the tree the sidebar draws. A session group is a destination
/// like a folder, with its own glyph so the two never read as one kind.
#[derive(Clone)]
pub(in crate::app) struct NewSessionFolderChoice {
    pub(in crate::app) target: NewSessionFilingTarget,
    pub(in crate::app) label: String,
    pub(in crate::app) depth: usize,
}

/// Where the new-session page files the session it creates: under a sidebar
/// folder, or inside a session group. A draft answers one or the other, never
/// both.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::app) enum NewSessionFilingTarget {
    Folder(String),
    Group(String),
}

impl NewSessionFilingTarget {
    pub(in crate::app) fn id(&self) -> &str {
        match self {
            Self::Folder(id) | Self::Group(id) => id,
        }
    }

    pub(in crate::app) fn is_group(&self) -> bool {
        matches!(self, Self::Group(_))
    }
}

#[derive(Debug, Default)]
pub(in crate::app) struct RuntimePreferenceWriteFence {
    pub(in crate::app) epochs: BTreeMap<AgentId, u64>,
}

impl RuntimePreferenceWriteFence {
    pub(in crate::app) fn begin(&mut self, agent_id: &AgentId) -> u64 {
        let epoch = self.epochs.entry(agent_id.clone()).or_default();
        *epoch = epoch.saturating_add(1);
        *epoch
    }

    pub(in crate::app) fn is_current(&self, agent_id: &AgentId, epoch: u64) -> bool {
        self.epochs.get(agent_id).copied().unwrap_or_default() == epoch
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct RuntimeMenuPlacement {
    pub(in crate::app) anchor: Anchor,
    pub(in crate::app) height: f32,
    pub(in crate::app) trigger_offset: f32,
}

/// Where the `/` popup hangs from the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) enum ComposerSuggestionMenuAnchor {
    /// Above the composer surface, measured from the window's bottom.
    AboveSurface { bottom_offset: f32 },
    /// Above the caret line, measured from the window's bottom.
    AboveCaret { bottom_offset: f32 },
    /// Below the caret line, or below the surface's top when no caret has been
    /// measured yet, measured from the window's top.
    BelowAnchor { top_offset: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct ComposerSuggestionMenuPlacement {
    pub(in crate::app) max_height: f32,
    pub(in crate::app) anchor: ComposerSuggestionMenuAnchor,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(in crate::app) struct ComposerGeometry {
    pub(in crate::app) input_bounds: Option<Bounds<Pixels>>,
    pub(in crate::app) surface_bounds: Option<Bounds<Pixels>>,
    pub(in crate::app) runtime_trigger_bounds: Option<Bounds<Pixels>>,
    /// The input slot's width, measured while the surface was the one-line bar,
    /// paired with the surface width that frame painted.
    ///
    /// The density probe has to know how wide the bar's input will be before it
    /// commits this frame's layout. The bar's run-configuration chip is the one
    /// control whose width is not a constant, and estimating it left a few
    /// pixels of slack: a draft at the wrap boundary was called one line by the
    /// probe while the real input wrapped it. The bar measures its own input
    /// slot instead, so the next frame's probe wraps at exactly the width the
    /// input draws. A full box never overwrites the figure — its input is wider
    /// and reading that would flip the density back to the bar.
    pub(in crate::app) slim_input_width: Option<(f32, f32)>,
    /// Measured input width while the composer is in full mode, paired with
    /// the surface width that frame painted, so wrapped placeholder lines fit
    /// the full box cleanly without stale slim-bar measurements.
    pub(in crate::app) full_input_width: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub(in crate::app) struct AttachmentImagePreviewState {
    pub(in crate::app) attachment: ComposerAttachment,
    pub(in crate::app) image_source: Arc<std::path::Path>,
    pub(in crate::app) edit_buffer: Option<Arc<image::RgbaImage>>,
    pub(in crate::app) edit_session: Option<Arc<ImageEditSession>>,
    pub(in crate::app) intrinsic_size: Option<(u32, u32)>,
    pub(in crate::app) zoom: f32,
    pub(in crate::app) pan_x: f32,
    pub(in crate::app) pan_y: f32,
    pub(in crate::app) drag: Option<AttachmentImagePreviewDragState>,
    pub(in crate::app) editable: bool,
    pub(in crate::app) editing: bool,
    pub(in crate::app) tool: ImageEditTool,
    pub(in crate::app) edit_drag: Option<AttachmentImageEditDragState>,
    pub(in crate::app) edit_drag_base: Option<Arc<image::RgbaImage>>,
    /// The working image as the GPU can draw it, rebuilt at most once per
    /// frame.
    ///
    /// A gesture used to re-encode the whole picture as a PNG and let the
    /// `img()` element decode it again — per pointer sample, on the UI thread.
    /// That is both the freeze on a large screenshot and the reason the picture
    /// vanished while drawing: every sample introduced a *new* image id whose
    /// pixels were decoded asynchronously, so the element had nothing to paint
    /// in between. The pixels are now uploaded directly, and only when the
    /// frame being drawn actually differs from the last one.
    pub(in crate::app) rendered: Option<PreviewRenderedImage>,
    /// Textures that may be released on the next paint. A [`RenderImage`] mints
    /// a new sprite-atlas id, and nothing else evicts the old one, so the
    /// editor would otherwise grow the atlas by one full picture per frame.
    /// They are released at the *start* of the next frame, once the frame that
    /// drew them has been presented.
    pub(in crate::app) pending_texture_drop: Vec<Arc<RenderImage>>,
}

/// The working image, ready for `img()`.
#[derive(Clone, Debug)]
pub(in crate::app) struct PreviewRenderedImage {
    pub(in crate::app) render: Arc<RenderImage>,
    /// The session revision the pixels were copied from, so a frame that did
    /// not change the picture does not rebuild or re-upload it.
    pub(in crate::app) revision: u64,
}

impl AttachmentImagePreviewState {
    /// Replace the uploaded image, retiring the previous texture.
    pub(in crate::app) fn replace_rendered(&mut self, render: Arc<RenderImage>, revision: u64) {
        if let Some(previous) = self
            .rendered
            .replace(PreviewRenderedImage { render, revision })
        {
            self.pending_texture_drop.push(previous.render);
        }
    }

    /// Forget the uploaded image, keeping the pixels it came from. The next
    /// paint falls back to the file on disk.
    pub(in crate::app) fn clear_rendered(&mut self) {
        if let Some(rendered) = self.rendered.take() {
            self.pending_texture_drop.push(rendered.render);
        }
    }

    /// Hand the textures the editor is done with to the workbench, which owns
    /// the `Window` needed to release them.
    pub(in crate::app) fn take_pending_textures(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_texture_drop)
    }
}

/// Copy an RGBA working image into the BGRA layout GPUI uploads.
///
/// `RenderImage` is BGRA while the `image` crate produces RGBA, so the red and
/// blue channels swap on the way in. This replaces the PNG encode/decode pair
/// that used to sit on the pointer-move path.
pub(in crate::app) fn preview_render_image(image: &image::RgbaImage) -> Arc<RenderImage> {
    let (width, height) = image.dimensions();
    let mut bgra = image.as_raw().clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = image::Frame::new(
        image::RgbaImage::from_raw(width, height, bgra)
            .unwrap_or_else(|| image::RgbaImage::new(width, height)),
    );
    Arc::new(RenderImage::new(vec![frame]))
}

#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct AttachmentImagePreviewDragState {
    pub(in crate::app) start_pointer_x: f32,
    pub(in crate::app) start_pointer_y: f32,
    pub(in crate::app) start_pan_x: f32,
    pub(in crate::app) start_pan_y: f32,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct AttachmentImageEditDragState {
    pub(in crate::app) start_x: u32,
    pub(in crate::app) start_y: u32,
    pub(in crate::app) current_x: u32,
    pub(in crate::app) current_y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct AttachmentImagePreviewLayout {
    pub(in crate::app) viewport_width: f32,
    pub(in crate::app) viewport_height: f32,
    pub(in crate::app) image_width: f32,
    pub(in crate::app) image_height: f32,
}

impl AttachmentImagePreviewLayout {
    pub(in crate::app) fn can_pan(self) -> bool {
        self.image_width > self.viewport_width + 0.5
            || self.image_height > self.viewport_height + 0.5
    }

    pub(in crate::app) fn clamp_pan(self, pan_x: f32, pan_y: f32) -> (f32, f32) {
        clamp_attachment_preview_pan(
            pan_x,
            pan_y,
            self.image_width,
            self.image_height,
            self.viewport_width,
            self.viewport_height,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum UserMessageInlineSegment {
    Text(String),
    Attachment(MessageAttachment),
}

pub(in crate::app) enum UserMessageInlineSegmentRef<'t, 'a> {
    Text(&'t str),
    Attachment {
        index: usize,
        attachment: &'a MessageAttachment,
    },
}

/// Identifies a user message attachment without cloning potentially multi-MB
/// inline `data:` URIs while building display elements during `List::prepaint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum UserMessageImagePreviewTarget {
    /// Index into the owning user message's `attachments` vector, resolved on
    /// click from the timeline or optimistic queue.
    AttachmentIndex(usize),
    /// Standalone attachment for non-indexed callers and unit tests.
    Owned(MessageAttachment),
}

/// Lightweight pointer back to a rendered user message row so click handlers
/// (preview, copy, edit, context menu) resolve attachments on demand instead of
/// cloning raw `MessageAttachment` URIs on every frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct UserMessageRowAttachmentLocator {
    pub(in crate::app) row_id: String,
    pub(in crate::app) item_ids: Vec<String>,
    pub(in crate::app) first_sequence: i64,
    pub(in crate::app) last_sequence: i64,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) child_session: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum UserMessageAttachmentAction {
    /// A picture a message carries, opened in the image preview.
    ///
    /// Indexed timeline rows carry only the attachment slot index so rendering
    /// avoids cloning multi-megabyte `data:` URIs; standalone callers keep an
    /// owned attachment directly.
    PreviewImage(UserMessageImagePreviewTarget),
    /// A collapsed pasted-text block a message carries, opened in the full
    /// pasted-text viewer modal.
    PreviewPastedText(UserMessageImagePreviewTarget),
    OpenFile(String),
    RevealUiSurface(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct VibexMessageClipboard {
    pub(in crate::app) format: String,
    pub(in crate::app) version: u8,
    pub(in crate::app) text: String,
    pub(in crate::app) attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub(in crate::app) mentions: Vec<VibexUseMention>,
}

impl VibexMessageClipboard {
    pub(in crate::app) fn new(text: String, attachments: Vec<MessageAttachment>) -> Self {
        Self {
            format: VIBEX_MESSAGE_CLIPBOARD_FORMAT.to_string(),
            version: VIBEX_MESSAGE_CLIPBOARD_VERSION,
            text,
            attachments,
            mentions: Vec::new(),
        }
    }

    pub(in crate::app) fn with_mentions(mut self, mentions: &[VibexUseMention]) -> Self {
        self.mentions = mentions
            .iter()
            .take(VIBEX_USE_MAX_MENTIONS)
            .cloned()
            .collect();
        self
    }

    pub(in crate::app) fn is_supported(&self) -> bool {
        self.format == VIBEX_MESSAGE_CLIPBOARD_FORMAT
            && self.version == VIBEX_MESSAGE_CLIPBOARD_VERSION
            && (!self.attachments.is_empty() || !self.mentions.is_empty())
            && self.attachments.len() <= VIBEX_MESSAGE_CLIPBOARD_MAX_ATTACHMENTS
            && self.mentions.len() <= VIBEX_USE_MAX_MENTIONS
    }
}

pub(in crate::app) fn reveal_composer_cursor_after_layout(
    input: Entity<TextareaState>,
    window: &mut Window,
) {
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |_, cx| {
            input.update(cx, |input, cx| {
                let selection = input.selected_range();
                input.set_selected_range(selection, cx);
            });
        });
    });
}

pub(in crate::app) fn composer_runtime_controls_are_compact(width: f32) -> bool {
    width <= NEW_SESSION_COMPACT_SELECTOR_MAX_WIDTH as f32
}

pub(in crate::app) fn composer_runtime_menu_placement(
    trigger_bounds: Option<Bounds<Pixels>>,
    viewport_height: f32,
    desired_height: f32,
    max_height: f32,
) -> RuntimeMenuPlacement {
    let desired_height = desired_height.min(max_height);
    let fallback_height = (viewport_height - RUNTIME_MENU_VIEWPORT_MARGIN * 2.0)
        .clamp(NEW_SESSION_RUNTIME_MENU_MIN_HEIGHT, max_height);
    let Some(trigger_bounds) = trigger_bounds else {
        return RuntimeMenuPlacement {
            anchor: Anchor::TopRight,
            height: desired_height.min(fallback_height),
            trigger_offset: RUNTIME_MENU_TRIGGER_GAP,
        };
    };

    let trigger_top = f32::from(trigger_bounds.origin.y);
    let trigger_height = f32::from(trigger_bounds.size.height);
    let trigger_bottom = trigger_top + trigger_height;
    let available_above = (trigger_top - RUNTIME_MENU_VIEWPORT_MARGIN).max(0.0);
    let available_below =
        (viewport_height - trigger_bottom - RUNTIME_MENU_VIEWPORT_MARGIN).max(0.0);
    let opens_below = desired_height <= available_below
        || (desired_height > available_above && available_below >= available_above);
    let available = if opens_below {
        available_below
    } else {
        available_above
    };
    RuntimeMenuPlacement {
        anchor: if opens_below {
            Anchor::TopRight
        } else {
            Anchor::BottomRight
        },
        height: desired_height.min(available.max(1.0)),
        trigger_offset: RUNTIME_MENU_TRIGGER_GAP,
    }
}

pub(in crate::app) fn composer_runtime_choice_menu_height(
    row_count: usize,
    max_height: f32,
) -> f32 {
    (12.0 + COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT * row_count.max(1) as f32).min(max_height)
}

pub(in crate::app) fn new_session_project_menu_height(row_count: usize) -> f32 {
    (NEW_SESSION_PROJECT_MENU_CHROME_HEIGHT
        + NEW_SESSION_PROJECT_MENU_ROW_HEIGHT * row_count.max(1) as f32)
        .min(NEW_SESSION_PROJECT_MENU_MAX_HEIGHT)
}

/// Height of one `/` popup row for the tab that is showing.
///
/// The tab owns the row height because a quick phrase previews the text it
/// inserts on a second line, while a command keeps its name and description on
/// one. The menu's own height is estimated from the same figure, so a phrase
/// list is never measured as if its rows were one line tall.
pub(in crate::app) fn composer_suggestion_row_height(phrase_layout: bool) -> f32 {
    if phrase_layout {
        COMPOSER_SUGGESTION_MENU_PHRASE_ROW_HEIGHT
    } else {
        COMPOSER_SUGGESTION_MENU_ROW_HEIGHT
    }
}

/// Height the `/` popup wants for `row_count` rows.
///
/// The quick-phrase footer is part of the popup, so it is part of this figure:
/// leaving it out capped the popup 30px below its own content, which clamped
/// the list to a sliver and cut the phrase rows it was meant to show.
pub(in crate::app) fn composer_suggestion_menu_height(
    row_count: usize,
    row_height: f32,
    footer_height: f32,
) -> f32 {
    let content_height = if row_count == 0 {
        COMPOSER_SUGGESTION_MENU_EMPTY_HEIGHT
    } else {
        COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
            + COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING
            + row_height * row_count as f32
    };
    (content_height + footer_height).min(COMPOSER_SUGGESTION_MENU_MAX_HEIGHT)
}

/// Places the `/` popup above the composer, or inside it when the composer
/// fills the page.
///
/// The popup normally hangs above the surface, where it covers the queue and
/// plan extensions instead of the draft. A fullscreen composer starts at the
/// window's top, leaving less room above it than the popup's own header, so
/// that anchor clamped the popup to a sliver. When the surface cannot hold the
/// popup above it, the popup opens from the caret line instead: the text being
/// typed to filter the list stays visible, and the list expands over the empty
/// part of the draft. A caret near the window's bottom flips the popup back
/// above itself, so the current line is never covered.
pub(in crate::app) fn composer_suggestion_menu_placement(
    surface_bounds: Bounds<Pixels>,
    caret_line: Option<(f32, f32)>,
    viewport_height: f32,
    row_count: usize,
    row_height: f32,
    footer_height: f32,
) -> ComposerSuggestionMenuPlacement {
    let surface_top = f32::from(surface_bounds.origin.y);
    let desired_height = composer_suggestion_menu_height(row_count, row_height, footer_height);
    // One row (or the empty-state sentence when there are no rows) plus the
    // popup's own chrome is the least that reads as an expanded list.
    let minimum_height = if row_count == 0 {
        COMPOSER_SUGGESTION_MENU_EMPTY_HEIGHT + footer_height
    } else {
        COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
            + COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING
            + row_height
            + footer_height
    };
    let available_above =
        (surface_top - RUNTIME_MENU_VIEWPORT_MARGIN - COMPOSER_SUGGESTION_MENU_TRIGGER_GAP)
            .max(1.0);
    let available_below_surface = (viewport_height
        - surface_top
        - RUNTIME_MENU_VIEWPORT_MARGIN
        - COMPOSER_SUGGESTION_MENU_TRIGGER_GAP)
        .max(1.0);
    if available_above >= minimum_height || available_below_surface <= available_above {
        return ComposerSuggestionMenuPlacement {
            max_height: desired_height.min(available_above),
            anchor: ComposerSuggestionMenuAnchor::AboveSurface {
                bottom_offset: viewport_height - surface_top + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP,
            },
        };
    }

    let Some((caret_top, line_height)) = caret_line else {
        return ComposerSuggestionMenuPlacement {
            max_height: desired_height.min(available_below_surface),
            anchor: ComposerSuggestionMenuAnchor::BelowAnchor {
                top_offset: surface_top + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP,
            },
        };
    };

    let caret_bottom = caret_top + line_height;
    let available_below_caret = (viewport_height
        - caret_bottom
        - RUNTIME_MENU_VIEWPORT_MARGIN
        - COMPOSER_SUGGESTION_MENU_TRIGGER_GAP)
        .max(1.0);
    let available_above_caret =
        (caret_top - RUNTIME_MENU_VIEWPORT_MARGIN - COMPOSER_SUGGESTION_MENU_TRIGGER_GAP).max(1.0);
    // Prefer the space below the caret so the line being typed stays above the
    // popup; use the space above it when the caret is near the window's bottom.
    if available_below_caret >= minimum_height || available_below_caret >= available_above_caret {
        ComposerSuggestionMenuPlacement {
            max_height: desired_height.min(available_below_caret),
            anchor: ComposerSuggestionMenuAnchor::BelowAnchor {
                top_offset: caret_bottom + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP,
            },
        }
    } else {
        ComposerSuggestionMenuPlacement {
            max_height: desired_height.min(available_above_caret),
            anchor: ComposerSuggestionMenuAnchor::AboveCaret {
                bottom_offset: viewport_height - caret_top + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP,
            },
        }
    }
}

/// The caret's current line as `(top, line height)` in window coordinates.
///
/// The last prepaint's caret geometry is unscrolled, so its scroll offset has
/// to be added before comparing it with the popup's window-space anchor.
pub(in crate::app) fn composer_caret_line(
    input: &Entity<TextareaState>,
    cx: &App,
) -> Option<(f32, f32)> {
    let geometry = input.read(cx).prepaint_caret_geometry()?;
    let caret = geometry.cursor_bounds();
    Some((
        f32::from(caret.origin.y) + f32::from(geometry.scroll_offset().y),
        f32::from(geometry.line_height()),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct SidebarDisplayState {
    pub(in crate::app) requested_open: bool,
    pub(in crate::app) drawer_open: bool,
}

pub(in crate::app) fn runtime_attachment_warning<T>(
    outcome: vibex_core::VibexResult<T>,
) -> Option<String> {
    outcome
        .err()
        .map(|error| format!("{}: {}", error.code, error.message))
}

pub(in crate::app) fn initial_message_failure_note(
    error: &vibex_core::VibexError,
) -> Option<String> {
    if error.code == "message_submission_interrupted_before_dispatch" {
        return None;
    }
    Some(format!(
        "Session created; initial message failed: {}: {}",
        error.code, error.message
    ))
}

/// Whether a send that came back with an error ended a turn.
///
/// The runtime records a failed turn in one step, before the send returns: the
/// error item on the timeline and the session's move to `Error`. A send refused
/// before it became a turn writes neither. The session can still read `Error`
/// from an earlier turn, which its unchanged `updated_at_ms` gives away, so the
/// snapshot alone cannot answer this. With no snapshot nothing says the failure
/// was recorded, so the answer is no and the failure keeps a report of its own.
pub(in crate::app) fn send_failure_ended_a_turn(
    updated_at_ms_before_send: Option<i64>,
    session_after_send: Option<&AgentSession>,
) -> bool {
    session_after_send.is_some_and(|session| {
        session.state == AgentSessionState::Error
            && updated_at_ms_before_send != Some(session.updated_at_ms)
    })
}

pub(in crate::app) const REMOTE_RPC_TIMEOUT_ERROR_CODE: &str = "remote_rpc_timeout";

pub(in crate::app) fn is_remote_rpc_timeout_code(code: &str) -> bool {
    code == REMOTE_RPC_TIMEOUT_ERROR_CODE
}

pub(in crate::app) fn session_is_active_after_send(session: Option<&AgentSession>) -> bool {
    session.is_some_and(|session| {
        matches!(
            session.state,
            AgentSessionState::Initializing
                | AgentSessionState::Running
                | AgentSessionState::NeedsInput
        )
    })
}

pub(in crate::app) fn submission_confirmed_after_timeout(
    submission: Option<&MessageSubmissionState>,
) -> bool {
    submission.is_some_and(|state| {
        matches!(
            state.status,
            MessageSubmissionStatus::AwaitingRuntime
                | MessageSubmissionStatus::ReadyToDispatch
                | MessageSubmissionStatus::AboutToPrompt
                | MessageSubmissionStatus::Dispatched
                | MessageSubmissionStatus::Completed
        )
    })
}

/// Whether a `remote_rpc_timeout` returned by a turn-running RPC (`send_message`,
/// `continue_turn`, `replace_user_message`) only reflects the Remote v2 RPC
/// deadline (120s) expiring while the remote authority kept running or finished
/// the turn normally.
pub(in crate::app) fn remote_turn_timeout_is_harmless(
    error_code: &str,
    session_after_send: Option<&AgentSession>,
    submission_after_send: Option<&MessageSubmissionState>,
) -> bool {
    is_remote_rpc_timeout_code(error_code)
        && (session_is_active_after_send(session_after_send)
            || submission_confirmed_after_timeout(submission_after_send))
}

pub(in crate::app) fn remote_turn_timeout_is_harmless_for_continue(
    error_code: &str,
    updated_at_ms_before_send: Option<i64>,
    session_after_send: Option<&AgentSession>,
) -> bool {
    if remote_turn_timeout_is_harmless(error_code, session_after_send, None) {
        return true;
    }
    is_remote_rpc_timeout_code(error_code)
        && updated_at_ms_before_send.is_some_and(|before| {
            session_after_send.is_some_and(|session| {
                session.state == AgentSessionState::Idle && session.updated_at_ms != before
            })
        })
}

pub(crate) fn clear_stale_remote_timeout_agent_error(agent_error: &mut Option<String>) {
    if agent_error
        .as_deref()
        .is_some_and(|message| message.starts_with(REMOTE_RPC_TIMEOUT_ERROR_CODE))
    {
        *agent_error = None;
    }
}

pub(in crate::app) fn initial_message_interrupted_error() -> vibex_core::VibexError {
    vibex_core::VibexError::conflict(
        "message_submission_interrupted_before_dispatch",
        "message submission was cancelled before dispatch",
    )
}

/// Lifts a facade error into the shell error type used by the new-session
/// pipeline, which predates the backend facade.
pub(in crate::app) fn backend_error_to_vibex(
    error: vibex_backend::BackendError,
) -> vibex_core::VibexError {
    let category = match error.kind {
        vibex_backend::BackendErrorKind::Loading => vibex_core::ErrorCategory::Process,
        vibex_backend::BackendErrorKind::Offline => vibex_core::ErrorCategory::Remote,
        vibex_backend::BackendErrorKind::Conflict => vibex_core::ErrorCategory::Conflict,
        vibex_backend::BackendErrorKind::Permission => vibex_core::ErrorCategory::Permission,
        vibex_backend::BackendErrorKind::Unsupported => vibex_core::ErrorCategory::Capability,
        vibex_backend::BackendErrorKind::Failed => vibex_core::ErrorCategory::Process,
    };
    vibex_core::VibexError::new(category, error.code, error.message)
}

pub(in crate::app) fn runtime_token_usage_snapshot(
    runtime: &DesktopRuntime,
    session_id: &VibexSessionId,
) -> vibex_core::VibexResult<Option<AgentTokenUsage>> {
    runtime.agent_token_usage_snapshot(session_id)
}

pub(in crate::app) fn runtime_session_turn_token_usage(
    runtime: &DesktopRuntime,
    session_id: &VibexSessionId,
) -> vibex_core::VibexResult<Vec<vibex_core::AgentSessionTurnTokenUsage>> {
    runtime.agent_session_turn_token_usage(session_id)
}

pub(in crate::app) async fn announce_created_session_before_initial_message<C, F, T>(
    created_tx: mpsc::UnboundedSender<C>,
    created: C,
    initial_message: Option<F>,
) -> Option<vibex_core::VibexError>
where
    F: Future<Output = vibex_core::VibexResult<T>>,
{
    let _ = created_tx.send(created);
    match initial_message {
        Some(submission) => submission.await.err(),
        None => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum TimelineRestoreError {
    PageSessionMismatch,
    PrefixIncomplete,
    PaginationStalled,
}

impl TimelineRestoreError {
    pub(in crate::app) fn into_vibex_error(self) -> vibex_core::VibexError {
        let (code, message) = match self {
            Self::PageSessionMismatch => (
                "timeline_page_session_mismatch",
                "timeline page belongs to another session",
            ),
            Self::PrefixIncomplete => (
                "timeline_prefix_incomplete",
                "timeline restore did not start from the authoritative prefix",
            ),
            Self::PaginationStalled => (
                "timeline_pagination_stalled",
                "timeline pagination did not advance its authoritative cursor",
            ),
        };
        vibex_core::VibexError::storage(code, message)
    }
}

pub(in crate::app) fn next_authoritative_timeline_cursor(
    expected_session_id: &VibexSessionId,
    after_sequence: i64,
    page: &TimelinePage,
) -> Result<Option<i64>, TimelineRestoreError> {
    if &page.session_id != expected_session_id {
        return Err(TimelineRestoreError::PageSessionMismatch);
    }
    if after_sequence == 0
        && (page.has_older || page.start_sequence.is_some_and(|sequence| sequence > 1))
    {
        return Err(TimelineRestoreError::PrefixIncomplete);
    }
    if !page.has_newer {
        return Ok(None);
    }
    page.end_sequence
        .filter(|end_sequence| *end_sequence > after_sequence)
        .map(Some)
        .ok_or(TimelineRestoreError::PaginationStalled)
}

/// Reads a child Agent's whole timeline through the backend facade.
///
/// Child-Agent timelines are read by the parent session view, which must work
/// the same way whether the workbench owns the runtime or is paired with a
/// remote one.
pub(in crate::app) async fn fetch_authoritative_timeline_via_backend(
    backend: BackendFacade,
    session_id: VibexSessionId,
) -> vibex_core::VibexResult<Vec<vibex_core::TimelineItem>> {
    let mut items = Vec::new();
    let mut after_sequence = 0_i64;
    loop {
        let page = backend
            .agent()
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: Some(after_sequence),
                before_sequence: None,
                limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .map_err(remote_error_into_vibex)?;
        let next_cursor = next_authoritative_timeline_cursor(&session_id, after_sequence, &page)
            .map_err(TimelineRestoreError::into_vibex_error)?;
        items.extend(page.items);
        let Some(next_cursor) = next_cursor else {
            return Ok(items);
        };
        after_sequence = next_cursor;
    }
}

/// Reads one session's history from `after_sequence` onward for the search
/// index, one byte-bounded page at a time.
///
/// The index is the only reader that wants whole histories, so its pages
/// carry a byte budget: a session full of file snapshots moves in bounded
/// steps instead of 500-item pages of unknown size.
pub(in crate::app) async fn fetch_session_search_timeline(
    backend: BackendFacade,
    session_id: VibexSessionId,
    mut after_sequence: i64,
) -> vibex_core::VibexResult<Vec<vibex_core::TimelineItem>> {
    let mut items = Vec::new();
    loop {
        let page = backend
            .agent()
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: Some(after_sequence),
                before_sequence: None,
                limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
                max_turns: None,
                max_bytes: Some(SESSION_SEARCH_INDEX_PAGE_MAX_BYTES),
            })
            .await
            .map_err(remote_error_into_vibex)?;
        let next_cursor = next_authoritative_timeline_cursor(&session_id, after_sequence, &page)
            .map_err(TimelineRestoreError::into_vibex_error)?;
        items.extend(page.items);
        let Some(next_cursor) = next_cursor else {
            return Ok(items);
        };
        after_sequence = next_cursor;
    }
}

/// Indexes one session: from where its last index left off when that is
/// still a turn boundary, from its first item otherwise.
pub(in crate::app) async fn index_session_search_documents(
    backend: BackendFacade,
    session_id: VibexSessionId,
    previous: Option<(Arc<Vec<SessionSearchDocument>>, i64)>,
) -> Option<(Vec<SessionSearchDocument>, Option<i64>)> {
    if let Some((documents, resume_from)) = previous
        && let Ok(items) = fetch_session_search_timeline(
            backend.clone(),
            session_id.clone(),
            resume_from.saturating_sub(1).max(0),
        )
        .await
        && remote_read_pacing::session_search_delta_is_contiguous(&items, resume_from)
    {
        // Projecting documents is pure CPU over what was read; it runs on the
        // blocking pool so it does not hold a shared Tokio worker.
        return tokio::task::spawn_blocking(move || {
            let resume = remote_read_pacing::session_search_resume_sequence(&items);
            let mut merged = documents
                .iter()
                .filter(|document| document.first_sequence < resume_from)
                .cloned()
                .collect::<Vec<_>>();
            merged.extend(session_search_documents(&items));
            (merged, resume)
        })
        .await
        .ok();
    }
    let items = fetch_session_search_timeline(backend, session_id, 0)
        .await
        .ok()?;
    tokio::task::spawn_blocking(move || {
        let resume = remote_read_pacing::session_search_resume_sequence(&items);
        (session_search_documents(&items), resume)
    })
    .await
    .ok()
}

/// The newest window of one session, banded or contiguous.
///
/// The banded window is what makes a running session open onto its history
/// instead of onto a slice of its live turn, but it can skip the live turn's
/// middle and says so through `omitted`. A client that refused such a page asks
/// for this with `contiguous`, which takes the ordinary turn window: it pages
/// the live turn row by row instead of handing it over in two bands, so it
/// cannot leave a hole.
///
/// `cover_sequence` asks the read to hold on to a reader's place. A replacement
/// that installs only the newest window drops the rows a scrolled-up reader is
/// reading, and the preserved anchor then names a turn the new row table does
/// not have — which is how a replacement used to end up clamped to the newest
/// row. The window therefore reaches back down to that sequence through
/// [`extend_timeline_window_back_to`], and `None` reads the newest page alone.
pub(in crate::app) async fn fetch_timeline_window_or_contiguous(
    runtime: Arc<DesktopRuntime>,
    session_id: VibexSessionId,
    contiguous: bool,
    cover_sequence: Option<i64>,
) -> vibex_core::VibexResult<vibex_core::TimelinePage> {
    let page = runtime
        .agent()
        .fetch_timeline(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
            max_turns: (!contiguous).then_some(AGENT_TIMELINE_TURN_WINDOW),
            max_bytes: Some(AGENT_TIMELINE_WINDOW_BYTES),
        })
        .await?;
    if page.omitted.as_ref().is_some_and(|gap| !gap.is_empty()) {
        // The caller refuses a page with an omitted middle and immediately
        // retries contiguously; walking backward here would spend reads on a
        // window that will be discarded.
        return Ok(page);
    }
    let page = align_timeline_window_to_turn_start(page, |before_sequence| {
        fetch_timeline_page_before(runtime.clone(), session_id.clone(), before_sequence, false)
    })
    .await;
    Ok(
        extend_timeline_window_back_to(page, cover_sequence, |before_sequence| {
            fetch_timeline_page_before(runtime.clone(), session_id.clone(), before_sequence, false)
        })
        .await,
    )
}

/// Authority-agnostic twin of [`fetch_timeline_window_or_contiguous`].
pub(in crate::app) async fn fetch_timeline_window_or_contiguous_via_backend(
    backend: BackendFacade,
    session_id: VibexSessionId,
    contiguous: bool,
    cover_sequence: Option<i64>,
) -> vibex_core::VibexResult<vibex_core::TimelinePage> {
    let page = backend
        .agent()
        .fetch_timeline(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
            max_turns: (!contiguous).then_some(AGENT_TIMELINE_TURN_WINDOW),
            max_bytes: Some(AGENT_TIMELINE_WINDOW_BYTES),
        })
        .await
        .map_err(remote_error_into_vibex)?;
    if page.omitted.as_ref().is_some_and(|gap| !gap.is_empty()) {
        return Ok(page);
    }
    let page = align_timeline_window_to_turn_start(page, |before_sequence| {
        fetch_timeline_page_before_via_backend(
            backend.clone(),
            session_id.clone(),
            before_sequence,
            false,
        )
    })
    .await;
    Ok(
        extend_timeline_window_back_to(page, cover_sequence, |before_sequence| {
            fetch_timeline_page_before_via_backend(
                backend.clone(),
                session_id.clone(),
                before_sequence,
                false,
            )
        })
        .await,
    )
}

/// Reaches a window back until it starts on a turn boundary.
///
/// The newest page is capped by item count, and one running turn can be larger
/// than that cap by itself. Such a page begins inside the live turn, so the view
/// it installs holds one partial turn of a long conversation: the whole history
/// is missing until pages load under it. Walking back to the boundary makes the
/// window a whole number of turns, which is what the row table and the anchor
/// both assume. Best effort and bounded: a failed page, a window that already
/// starts at a boundary, or the page budget ends the walk with whatever the
/// window holds.
pub(in crate::app) async fn align_timeline_window_to_turn_start<F, Fut>(
    mut page: vibex_core::TimelinePage,
    mut fetch_before: F,
) -> vibex_core::TimelinePage
where
    F: FnMut(i64) -> Fut,
    Fut: std::future::Future<Output = vibex_core::VibexResult<vibex_core::TimelinePage>>,
{
    // One boundary is not enough. A window that opens on the live turn's own
    // start holds exactly one turn, and a session with a long run behind it then
    // opens as that one turn until history loads under it — the same collapse as
    // a window that opens inside the turn, which is why this walk asks for two
    // boundaries: the live turn and the turn before it.
    let mut boundaries = timeline_page_turn_boundaries(&page);
    let mut pages = 0;
    while boundaries < 2
        && page.has_older
        && pages < AGENT_TIMELINE_WINDOW_TURN_ALIGN_PAGES
        && page.items.len() < AGENT_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS
    {
        let Some(start_sequence) = page.start_sequence else {
            break;
        };
        let older = match fetch_before(start_sequence).await {
            Ok(older) => older,
            // One retry, for the same reason the anchor walk takes one: a
            // transient read must not leave the view on a partial turn.
            Err(_) => match fetch_before(start_sequence).await {
                Ok(older) => older,
                Err(_) => break,
            },
        };
        let older_starts_at_turn_start = older.starts_at_turn_start;
        if !prepend_older_timeline_page(&mut page, older) {
            break;
        }
        if older_starts_at_turn_start {
            boundaries = (boundaries + 1).max(timeline_page_turn_boundaries(&page));
        }
        pages += 1;
    }
    page
}
