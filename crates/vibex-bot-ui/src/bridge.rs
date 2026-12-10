//! Typed bidirectional bridge between the GPUI desktop host and the embedded
//! Native Shell (`nsh`) Bot Space root component.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use vibex_core::{
    AgentId, AgentSessionRuntimeSelectionState, BotAutonomyPreset, BotAvatar, BotAvatarColor,
    BotBtwResponse, BotDreamReport, BotExpressionState, BotId, BotInboxMarkState, BotItemId,
    BotItemStatus, BotMascotSpecies, BotMemoryScope, BotMemorySnapshot, BotOfferCard,
    BotPeerMessageKind, BotReplyStyle, BotRoomMessage, BotRoomRecord, BotSilhouetteSpec,
    BotSoulDriftResolution, BotStatusSnapshot, BotSuggestionStatus, BotTodayDigest,
    BotUpNextSuggestion, BotWaitId, PermissionResponseKind, ProjectId, RuntimeAuthSource,
    ScheduledTask, ScheduledTaskDailySchedule, ScheduledTaskId, ScheduledTaskIntervalSchedule,
    ScheduledTaskOneShotSchedule, ScheduledTaskSchedule, SessionRuntimeOptionCatalog,
    SessionRuntimeSelection, TimelineItem, VibexSessionId, WorkspaceId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSpaceLocale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl BotSpaceLocale {
    pub const ALL: [Self; 10] = [
        Self::En,
        Self::ZhCn,
        Self::ZhTw,
        Self::Ja,
        Self::Ko,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::PtBr,
        Self::Ru,
    ];

    pub const fn from_shared(locale: vibex_ui::locale::Locale) -> Self {
        match locale {
            vibex_ui::locale::Locale::En => Self::En,
            vibex_ui::locale::Locale::ZhCn => Self::ZhCn,
            vibex_ui::locale::Locale::ZhTw => Self::ZhTw,
            vibex_ui::locale::Locale::Ja => Self::Ja,
            vibex_ui::locale::Locale::Ko => Self::Ko,
            vibex_ui::locale::Locale::De => Self::De,
            vibex_ui::locale::Locale::Fr => Self::Fr,
            vibex_ui::locale::Locale::Es => Self::Es,
            vibex_ui::locale::Locale::PtBr => Self::PtBr,
            vibex_ui::locale::Locale::Ru => Self::Ru,
        }
    }

    pub const fn shared(self) -> vibex_ui::locale::Locale {
        match self {
            Self::En => vibex_ui::locale::Locale::En,
            Self::ZhCn => vibex_ui::locale::Locale::ZhCn,
            Self::ZhTw => vibex_ui::locale::Locale::ZhTw,
            Self::Ja => vibex_ui::locale::Locale::Ja,
            Self::Ko => vibex_ui::locale::Locale::Ko,
            Self::De => vibex_ui::locale::Locale::De,
            Self::Fr => vibex_ui::locale::Locale::Fr,
            Self::Es => vibex_ui::locale::Locale::Es,
            Self::PtBr => vibex_ui::locale::Locale::PtBr,
            Self::Ru => vibex_ui::locale::Locale::Ru,
        }
    }

    pub fn tr(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            other => crate::i18n::lookup(other, en).unwrap_or_else(|| {
                let shared = vibex_ui::locale_copy::localized(other.shared(), en);
                if shared.is_empty() { en } else { shared }
            }),
        }
    }

    pub fn tr_fmt(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut out = self.tr(en, zh_cn, zh_tw).to_string();
        for (name, val) in args {
            out = out.replace(&format!("{{{name}}}"), val);
        }
        out
    }
}

/// Active view target in the Bot Space center stage.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BotSpaceViewTarget {
    #[default]
    None,
    Bot(BotId),
    Room(String),
    NewGroup,
    CreateBot,
    MemoryDoc,
}

/// Preset schedules for quick Routine creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotRoutinePreset {
    EveryHour,
    Every6Hours,
    #[default]
    DailyMorning,
    DailyEvening,
    OnceInOneHour,
}

impl BotRoutinePreset {
    pub const ALL: [Self; 5] = [
        Self::EveryHour,
        Self::Every6Hours,
        Self::DailyMorning,
        Self::DailyEvening,
        Self::OnceInOneHour,
    ];

    pub fn label(self, locale: BotSpaceLocale) -> &'static str {
        match self {
            Self::EveryHour => locale.tr("Hourly", "每小时", "每小時"),
            Self::Every6Hours => locale.tr("Every 6h", "每 6 小时", "每 6 小時"),
            Self::DailyMorning => locale.tr("Daily 09:00", "每天 09:00", "每天 09:00"),
            Self::DailyEvening => locale.tr("Daily 18:00", "每天 18:00", "每天 18:00"),
            Self::OnceInOneHour => locale.tr("In 1 hour", "1 小时后", "1 小時後"),
        }
    }

    pub fn to_schedule(self, now_ms: i64) -> ScheduledTaskSchedule {
        match self {
            Self::EveryHour => ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                every_seconds: 3600,
                start_at_ms: now_ms,
                end_at_ms: None,
            }),
            Self::Every6Hours => ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                every_seconds: 6 * 3600,
                start_at_ms: now_ms,
                end_at_ms: None,
            }),
            Self::DailyMorning => ScheduledTaskSchedule::Daily(ScheduledTaskDailySchedule {
                local_time_minutes: 9 * 60,
                timezone: "UTC".to_string(),
                start_at_ms: now_ms,
                end_at_ms: None,
            }),
            Self::DailyEvening => ScheduledTaskSchedule::Daily(ScheduledTaskDailySchedule {
                local_time_minutes: 18 * 60,
                timezone: "UTC".to_string(),
                start_at_ms: now_ms,
                end_at_ms: None,
            }),
            Self::OnceInOneHour => ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule {
                run_at_ms: now_ms + 3_600_000,
            }),
        }
    }
}

/// Which Bot document is open in the full-canvas NSH editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotDocTarget {
    GlobalMemory,
    Soul,
    Topic { slug: String },
    NewTopic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotDocEditorSnapshot {
    pub bot_id: BotId,
    pub bot_name: String,
    pub target: BotDocTarget,
    pub title: String,
    pub content: String,
    pub max_lines: usize,
    pub max_bytes: usize,
    pub saving: bool,
    pub error: Option<String>,
}

/// Real user project (excluding internal Bot home workspaces).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotProjectChoice {
    pub id: ProjectId,
    pub name: String,
    pub root_path: String,
}

/// Real user workspace/worktree eligible for `Hand to bot` workspace transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotWorkspaceChoice {
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub project_name: String,
    pub label: String,
    pub root_path: String,
}

/// One entry in the Bot's Computer workspace file browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotWorkspaceFileItem {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// Inline file preview snapshot in the Bot's Computer tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotFilePreviewSnapshot {
    pub name: String,
    pub path: String,
    pub content: String,
    pub truncated: bool,
}

/// Idle Bot candidate for cleanup review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotIdleCandidate {
    pub bot_id: BotId,
    pub name: String,
    pub idle_days: u64,
}

/// Packed 32-bit `0xRRGGBBAA` sRGB color token passed from the GPUI host's
/// active Vibex theme to the embedded NSH Bot Space views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeRgba(pub u32);

/// Full semantic palette resolved from the user's currently selected Vibex
/// theme so the embedded NSH Bot UI blends seamlessly with the desktop shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotSpaceThemePalette {
    pub dark: bool,
    pub sidebar_bg: ThemeRgba,
    pub canvas_bg: ThemeRgba,
    pub inspector_bg: ThemeRgba,
    pub glass_header_bg: ThemeRgba,
    pub surface_card: ThemeRgba,
    pub surface_elevated: ThemeRgba,
    pub surface_subtle: ThemeRgba,
    pub surface_hover: ThemeRgba,
    pub surface_active: ThemeRgba,
    pub pill_track: ThemeRgba,
    pub input_bg: ThemeRgba,
    pub composer_border: ThemeRgba,
    pub composer_focus_border: ThemeRgba,
    pub border: ThemeRgba,
    pub border_subtle: ThemeRgba,
    pub border_strong: ThemeRgba,
    pub fg: ThemeRgba,
    pub fg_secondary: ThemeRgba,
    pub fg_muted: ThemeRgba,
    pub primary: ThemeRgba,
    pub primary_hover: ThemeRgba,
    pub primary_fg: ThemeRgba,
    pub success: ThemeRgba,
    pub warning: ThemeRgba,
    pub danger: ThemeRgba,
    pub danger_fg: ThemeRgba,
    pub bot_bubble_bg: ThemeRgba,
    pub bot_bubble_border: ThemeRgba,
    pub user_bubble_bg: ThemeRgba,
    pub user_bubble_fg: ThemeRgba,
    pub scrim: ThemeRgba,
}

/// Live streaming reply from a Bot inside a multi-Bot group room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRoomStreamingReply {
    pub room_id: String,
    pub bot_id: BotId,
    pub sender_label: String,
    pub text: String,
}

/// User-defined collapsible group in the Bot left sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSidebarGroup {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
}

/// Embedded brand SVG logo supplied by the desktop host for an Agent, Provider, or Model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotBrandIcon {
    pub svg_markup: Arc<str>,
    pub uses_current_color: bool,
}

/// Starred runtime model triple synced with the desktop workbench composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotFavoriteRuntimeModel {
    pub agent_id: AgentId,
    pub auth_source: RuntimeAuthSource,
    pub model_key: String,
}

/// Active Bot creation progress snapshot shown while the backend initializes
/// a newly adopted Bot's workspace and home session.
#[derive(Debug, Clone, PartialEq)]
pub struct BotCreatingSnapshot {
    pub name: String,
    pub avatar: BotAvatar,
}

/// Immutable state snapshot pushed from GPUI (`VibexWorkbench`) to NSH Bot roots.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BotSpaceSnapshot {
    pub revision: u64,
    pub locale: BotSpaceLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<BotSpaceThemePalette>,
    pub host_label: String,
    pub host_offline: bool,
    pub all_paused: bool,
    pub is_sending: bool,
    pub sending_bot_ids: Vec<BotId>,
    pub sending_room_ids: Vec<String>,
    pub direct_session_running: Option<bool>,
    pub creating_bot: Option<BotCreatingSnapshot>,
    pub action_error: Option<String>,
    pub copy_notice: Option<String>,
    pub export_notice: Option<String>,

    pub statuses: Vec<BotStatusSnapshot>,
    pub rooms: Vec<BotRoomRecord>,
    pub pinned_keys: Vec<String>,
    pub custom_groups: Vec<BotSidebarGroup>,
    pub bot_group_assignments: HashMap<BotId, String>,
    pub bot_tags: HashMap<BotId, String>,
    pub bot_previews: HashMap<BotId, String>,
    pub bot_last_activity_ms: HashMap<BotId, i64>,
    pub room_previews: HashMap<String, String>,
    pub room_unread_counts: HashMap<String, usize>,

    pub target: BotSpaceViewTarget,

    pub direct_timeline: Vec<TimelineItem>,
    pub direct_offers: Vec<BotOfferCard>,
    pub direct_memory: Option<BotMemorySnapshot>,
    pub direct_routines: Vec<ScheduledTask>,
    pub direct_dream_report: Option<BotDreamReport>,
    pub direct_suggestions: Vec<BotUpNextSuggestion>,
    pub direct_today_digest: Option<BotTodayDigest>,
    pub direct_btw: Option<BotBtwResponse>,

    pub workspace_dir: String,
    pub workspace_files: Vec<BotWorkspaceFileItem>,
    pub file_preview: Option<BotFilePreviewSnapshot>,

    pub room_messages: Vec<BotRoomMessage>,
    pub room_streaming_replies: Vec<BotRoomStreamingReply>,

    pub projects: Vec<BotProjectChoice>,
    pub workspaces: Vec<BotWorkspaceChoice>,
    pub idle_bots: Vec<BotIdleCandidate>,
    pub idle_review_open: bool,
    pub doc_editor: Option<BotDocEditorSnapshot>,

    pub runtime_catalog: Option<SessionRuntimeOptionCatalog>,
    pub default_new_bot_runtime: Option<SessionRuntimeSelection>,
    pub active_bot_runtime: Option<SessionRuntimeSelection>,
    pub active_bot_runtime_state: Option<AgentSessionRuntimeSelectionState>,
    pub runtime_agent_icons: HashMap<AgentId, BotBrandIcon>,
    pub runtime_model_icons: HashMap<String, BotBrandIcon>,
    pub runtime_source_icons: HashMap<String, BotBrandIcon>,
    pub favorite_runtime_models: Vec<BotFavoriteRuntimeModel>,
}

impl BotSpaceSnapshot {
    /// Returns true if an outbound direct send is currently in flight for `bot_id`.
    pub fn is_sending_bot(&self, bot_id: &BotId) -> bool {
        self.sending_bot_ids.iter().any(|id| id == bot_id)
    }

    /// Returns true if an outbound room send is currently in flight for `room_id`.
    pub fn is_sending_room(&self, room_id: &str) -> bool {
        self.sending_room_ids.iter().any(|id| id == room_id)
    }

    /// Returns true when the 1:1 direct chat with `bot_id` is actively generating
    /// a reply. Deliberately ignores in-flight sends to other Bots/Rooms and
    /// room-thread or background-worker activity when the host reports the home
    /// direct session state (`direct_session_running`).
    pub fn is_direct_bot_generating(&self, bot_id: &BotId, status: &BotStatusSnapshot) -> bool {
        if self.is_sending_bot(bot_id) {
            return true;
        }
        if matches!(&self.target, BotSpaceViewTarget::Bot(active) if active == bot_id)
            && let Some(running) = self.direct_session_running
        {
            return running;
        }
        matches!(status.expression, BotExpressionState::Working) && status.active_workers.is_empty()
    }
}

/// Commands emitted from NSH Bot roots to the GPUI host (`VibexWorkbench`).
#[derive(Debug, Clone)]
pub enum BotSpaceCommand {
    SelectBot(BotId),
    SelectRoom(String),
    OpenNewGroup,
    OpenCreateBot,
    CloseSubView,
    TogglePin(String),
    CreateBotGroup {
        name: String,
    },
    RenameBotGroup {
        group_id: String,
        name: String,
    },
    DeleteBotGroup {
        group_id: String,
    },
    ToggleBotGroupCollapsed {
        group_id: String,
    },
    AssignBotGroup {
        bot_id: BotId,
        group_id: Option<String>,
    },
    SetBotTag {
        bot_id: BotId,
        tag: Option<String>,
    },
    OpenWorkerSession(VibexSessionId),
    RefreshRuntimeCatalog,
    ToggleRuntimeModelFavorite {
        agent_id: AgentId,
        auth_source: RuntimeAuthSource,
        model_key: String,
    },
    OpenAgentAuthManagement(AgentId),

    SendDirectMessage {
        bot_id: BotId,
        text: String,
        desired_runtime: Option<SessionRuntimeSelection>,
    },
    StartFreshChat(BotId),
    CreateBotThread {
        bot_id: BotId,
        title: Option<String>,
    },
    SendRoomMessage {
        room_id: String,
        text: String,
    },

    CreateBot {
        name: String,
        description: String,
        species: BotMascotSpecies,
        custom_silhouette: Option<BotSilhouetteSpec>,
        tile_color: BotAvatarColor,
        reply_style: BotReplyStyle,
        autonomy_preset: BotAutonomyPreset,
        delegate_code_work: bool,
        allowed_project_ids: Vec<ProjectId>,
        default_runtime: Option<SessionRuntimeSelection>,
    },
    SetBotRuntime {
        bot_id: BotId,
        selection: SessionRuntimeSelection,
    },
    UpdateBotProfile {
        bot_id: BotId,
        name: String,
        description: String,
        species: BotMascotSpecies,
        custom_silhouette: Option<BotSilhouetteSpec>,
        tile_color: BotAvatarColor,
        reply_style: BotReplyStyle,
        autonomy_preset: BotAutonomyPreset,
        delegate_code_work: bool,
    },
    SetBotPaused {
        bot_id: BotId,
        paused: bool,
    },
    TogglePauseAll,
    DeleteBot(BotId),
    ExportBundle(BotId),
    ImportBundleFromDisk,
    ResolveSoulDrift {
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
    },
    AcceptOffer {
        bot_id: BotId,
        offer_id: String,
        grant_project_id: Option<ProjectId>,
    },
    DismissNeedsYou {
        bot_id: BotId,
        item_id: BotItemId,
    },
    ResolvePermission {
        bot_id: BotId,
        session_id: VibexSessionId,
        request_id: String,
        response: PermissionResponseKind,
    },
    MarkInboxState {
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
    },
    UpdateItemStatus {
        bot_id: BotId,
        item_id: BotItemId,
        status: BotItemStatus,
    },
    SnoozeItem {
        bot_id: BotId,
        item_id: BotItemId,
        until_ms: i64,
    },
    CancelWait {
        bot_id: BotId,
        wait_id: BotWaitId,
    },
    UpdateSuggestion {
        bot_id: BotId,
        suggestion_id: String,
        status: BotSuggestionStatus,
    },
    RefreshTodayDigest(BotId),
    AskBtw {
        bot_id: BotId,
        question: String,
    },
    ForkBtwToThread {
        bot_id: BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
    },
    ClearBtw,
    CollaborateWithBot {
        from_bot_id: BotId,
        to_bot_id: BotId,
        kind: BotPeerMessageKind,
        message: String,
    },

    CreateRoutine {
        bot_id: BotId,
        title: String,
        prompt: String,
        preset: BotRoutinePreset,
    },
    SetRoutinePaused {
        bot_id: BotId,
        task_id: ScheduledTaskId,
        paused: bool,
    },
    DeleteRoutine {
        bot_id: BotId,
        task_id: ScheduledTaskId,
    },
    SetLookAround {
        bot_id: BotId,
        enabled: bool,
    },

    OpenGlobalMemory(BotId),
    OpenSoulDoc(BotId),
    OpenTopicMemory {
        bot_id: BotId,
        slug: String,
        title: String,
    },
    NewTopicNote(BotId),
    SaveDocEditor {
        bot_id: BotId,
        target: BotDocTarget,
        title: String,
        content: String,
    },
    CloseDocEditor,
    UndoMemory {
        bot_id: BotId,
        journal_id: String,
    },
    ForgetMemory {
        bot_id: BotId,
        scope: BotMemoryScope,
        topic: Option<String>,
        query: String,
    },
    RunTidyUp(BotId),
    RunDream {
        bot_id: BotId,
        dry_run: bool,
    },

    ToggleProjectAccess {
        bot_id: BotId,
        project_id: ProjectId,
        grant: bool,
    },
    HandOverWorkspace {
        bot_id: BotId,
        workspace_id: WorkspaceId,
        goal: Option<String>,
    },
    BrowseWorkspaceDir {
        bot_id: BotId,
        path: String,
    },
    PreviewWorkspaceFile {
        bot_id: BotId,
        path: String,
    },
    CloseFilePreview,

    CreateRoom {
        title: String,
        member_bot_ids: Vec<BotId>,
        lead_bot_id: Option<BotId>,
    },
    UpdateRoom {
        room_id: String,
        title: Option<String>,
        lead_bot_id: Option<BotId>,
        sticky_bot_id: Option<Option<BotId>>,
        member_bot_ids: Option<Vec<BotId>>,
    },
    DeleteRoom(String),

    OpenIdleReview,
    CloseIdleReview,
    ArchiveIdleBots(Vec<BotId>),
    CopyText(String),
    ClearNotice,
}

/// Shared handle placed into `nsh_engine::EngineContext` so [`crate::BotSidebarRoot`]
/// and [`crate::BotMainRoot`] can both stream live snapshots from the GPUI host
/// and dispatch typed commands back.
pub struct BotSpaceBridge {
    latest: Mutex<BotSpaceSnapshot>,
    snapshot_subs: Mutex<Vec<UnboundedSender<BotSpaceSnapshot>>>,
    command_tx: UnboundedSender<BotSpaceCommand>,
    animations_paused: AtomicBool,
}

impl BotSpaceBridge {
    /// Creates a new bridge and returns `(bridge_for_nsh, command_rx_for_gpui)`.
    pub fn new(initial: BotSpaceSnapshot) -> (Arc<Self>, UnboundedReceiver<BotSpaceCommand>) {
        let (command_tx, command_rx) = mpsc::unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            snapshot_subs: Mutex::new(Vec::new()),
            command_tx,
            animations_paused: AtomicBool::new(false),
        });
        (bridge, command_rx)
    }

    /// Signals whether NSH avatar animation timers should pause (e.g. when the
    /// host window is inactive or Bot mode is torn down).
    pub fn set_animations_paused(&self, paused: bool) {
        self.animations_paused.store(paused, Ordering::Relaxed);
    }

    /// Returns whether NSH avatar animation timers are currently paused.
    pub fn animations_paused(&self) -> bool {
        self.animations_paused.load(Ordering::Relaxed)
    }

    /// Called by the GPUI host whenever Bot Space state changes.
    pub fn push_snapshot(&self, snapshot: BotSpaceSnapshot) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = snapshot.clone();
        }
        if let Ok(mut subs) = self.snapshot_subs.lock() {
            subs.retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
        }
    }

    /// Returns the most recent snapshot for immediate first-frame mount.
    pub fn latest_snapshot(&self) -> BotSpaceSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// Subscribes an NSH root view to subsequent snapshot updates.
    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<BotSpaceSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        if let Ok(mut subs) = self.snapshot_subs.lock() {
            subs.push(tx);
        }
        rx
    }

    /// Called by NSH components to send a command back to the GPUI host.
    pub fn send(&self, cmd: BotSpaceCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }
}
