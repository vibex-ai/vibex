//! Typed bidirectional bridge between the GPUI desktop host and the embedded
//! Native Shell (`nsh`) Bot Space root component.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use vibex_core::{
    AgentId, AgentSessionRuntimeSelectionState, AgentSessionState, BotAutonomyPreset, BotAvatar,
    BotAvatarColor, BotBtwResponse, BotDreamReport, BotExpressionState, BotHomeSessionSummary,
    BotId, BotInboxMarkState, BotItemId, BotItemStatus, BotMemoryScope, BotMemorySnapshot,
    BotOfferCard, BotPeerInboundCollaborationRecord, BotPeerLinkOverride, BotPeerLinkPreset,
    BotPeerMessageKind, BotRemoteDelegationRecord, BotRemoteGrant, BotRemoteGrantKind,
    BotReplyStyle, BotRoomMessage, BotRoomRecord, BotRoomReplyMode, BotRoomSharedItemRecord,
    BotSilhouetteSpec, BotSoulDriftResolution, BotStatusSnapshot, BotSuggestionStatus,
    BotTodayDigest, BotUpNextSuggestion, BotWaitId, DeviceId, DiscoverablePeerBotSummary,
    DismissUiSurfaceRequest, InboundPeerLinkSummary, MessageAttachment, PeerDirectChatMessage,
    PeerInstanceSummary, PeerWorkspaceSummary, PermissionResponseKind, ProjectId, QualifiedBotRef,
    ResolveElicitationRequest, ResolvePeerInboundAction, RuntimeAuthSource, ScheduledTask,
    ScheduledTaskDailySchedule, ScheduledTaskId, ScheduledTaskIntervalSchedule,
    ScheduledTaskOneShotSchedule, ScheduledTaskSchedule, SessionRuntimeOptionCatalog,
    SessionRuntimeSelection, SubmitUiSurfaceRequest, TimelineItem, UiSurfacePayload,
    UpsertBotRoomSharedItemRequest, VibexSessionId, WorkspaceId,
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
    PeerBot {
        instance_id: String,
        bot_id: BotId,
    },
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
    pub file_path: Option<String>,
    pub max_lines: usize,
    pub max_bytes: usize,
    pub saving: bool,
    pub error: Option<String>,
}

/// Non-Bot project session surfaced in the Bot composer `@` mention picker
/// and inline reference token resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotMentionSessionChoice {
    pub id: VibexSessionId,
    pub title: String,
    pub project_name: String,
    pub state: AgentSessionState,
    pub updated_at_ms: i64,
}

/// Predicted next user message emitted by `vibex_predict_input` for the active Bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotPredictedInput {
    pub item_id: String,
    pub text: String,
}

/// Pre-send queued message waiting for the active Bot or Room turn to finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotComposerQueueItem {
    pub id: u64,
    pub text: String,
    pub attachments: Vec<MessageAttachment>,
    pub created_at_ms: i64,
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
    pub info: ThemeRgba,
    pub inline_code_fg: ThemeRgba,
    pub inline_code_bg: ThemeRgba,
    pub chart_1: ThemeRgba,
    pub chart_2: ThemeRgba,
    pub chart_3: ThemeRgba,
    pub chart_4: ThemeRgba,
    pub chart_5: ThemeRgba,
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

/// Multi-instance sidebar presentation mirrored from the desktop workbench's
/// unified sidebar scope & layout toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSidebarMultiInstanceMode {
    #[default]
    Single,
    Tabs,
    Grouped,
}

/// Health status tone of a runtime instance header in the multi-instance Bot
/// sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotRuntimeHealthTone {
    #[default]
    Ready,
    Warning,
    Danger,
    Muted,
}

/// Sort mode for the Bot & Group Room lists in the left sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSidebarSort {
    /// Ascending by creation time so earlier-created items stay anchored at the top.
    #[default]
    Created,
    /// User-defined drag-and-drop manual order (Rooms fall back to creation time).
    Manual,
    /// Case-insensitive alphabetical order by display name / room title.
    Name,
    /// Descending by latest activity / update timestamp.
    Updated,
}

/// Independent sort mode for a Bot's direct topics (sessions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotTopicSort {
    /// Newest opened topic first (`created_at_ms DESC`), immune to background replies.
    #[default]
    Created,
    /// Most recently active topic first (`updated_at_ms DESC`).
    Updated,
    /// Case-insensitive alphabetical order by resolved display title.
    Name,
}

/// Per-instance Bot & Group Room slice projected into the Bot left sidebar
/// when multi-instance `Tabs` or `Grouped` layout is active.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BotRuntimeSectionSnapshot {
    pub runtime_id: String,
    pub display_name: String,
    pub is_local: bool,
    pub is_focal: bool,
    pub is_online: bool,
    pub is_connecting: bool,
    pub needs_attention_home_conflict: bool,
    pub health_tone: BotRuntimeHealthTone,
    pub route_label: String,
    pub offline_relative_label: Option<String>,
    pub collapsed: bool,
    pub statuses: Vec<BotStatusSnapshot>,
    pub rooms: Vec<BotRoomRecord>,
    pub bot_topics: HashMap<BotId, Vec<BotHomeSessionSummary>>,
    pub bot_previews: HashMap<BotId, String>,
    pub bot_last_activity_ms: HashMap<BotId, i64>,
    pub room_previews: HashMap<String, String>,
    pub room_unread_counts: HashMap<String, usize>,
    pub selected_session_by_bot: HashMap<BotId, VibexSessionId>,
    pub pinned_keys: Vec<String>,
    pub custom_groups: Vec<BotSidebarGroup>,
    pub bot_group_assignments: HashMap<BotId, String>,
    pub bot_tags: HashMap<BotId, String>,
    pub bot_order: Vec<BotId>,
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

/// Registered NSH native component name hosting a live interactive GPUI
/// `BrowserSurface` directly inside a Bot chat card.
pub const BOT_HTML_CANVAS_COMPONENT: &str = "vibex.bot_html_canvas";

/// Host-side PNG snapshot thumbnail state for a Tier-2 HTML / MCP App
/// `UiSurface` card rendered inside Bot direct chats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotUiSurfaceSnapshotState {
    Loading,
    Ready {
        path: String,
        width: Option<u32>,
        height: Option<u32>,
    },
    Failed,
}

/// Host-side live inline canvas state for a Tier-2 HTML / MCP App `UiSurface`
/// embedded directly inside Bot direct chats via [`BOT_HTML_CANVAS_COMPONENT`].
#[derive(Debug, Clone, PartialEq)]
pub enum BotUiSurfaceInlineState {
    Loading { height_px: f32 },
    Live { height_px: f32 },
    Failed { message: String },
}

/// Active Bot creation progress snapshot shown while the backend initializes
/// a newly adopted Bot's workspace and home session.
#[derive(Debug, Clone, PartialEq)]
pub struct BotCreatingSnapshot {
    pub name: String,
    pub avatar: BotAvatar,
}

/// User appearance, typography, layout, and interaction preferences mirrored
/// from Vibex Desktop settings into the embedded NSH Bot Space views.
#[derive(Debug, Clone, PartialEq)]
pub struct BotSpaceAppearance {
    /// Interface font family (`None` uses the platform system UI font).
    pub interface_font_family: Option<String>,
    /// Base interface font size in px before window scaling (Vibex default: 14).
    pub interface_font_size_px: u16,
    /// Base interface font weight (`100..=900`, Vibex default: `400`).
    pub interface_font_weight: u16,
    /// Code/monospace font family (`None` uses the platform default monospace font).
    pub code_font_family: Option<String>,
    /// Base code font size in px before window scaling (Vibex default: 13).
    pub code_font_size_px: u16,
    /// Code font weight (`100..=900`, Vibex default: `400`).
    pub code_font_weight: u16,
    /// Global UI zoom percentage (`50..=200`, Vibex default: `100`).
    pub window_scale_percent: u16,
    /// Whether reduced motion is enabled in Vibex Appearance settings.
    pub reduced_motion: bool,
    /// Whether high contrast theme mode is enabled.
    pub high_contrast: bool,
    /// Maximum chat stream/composer width in px (`None` means Full width).
    pub content_max_width_px: Option<f32>,
    /// Whether `Cmd/Ctrl+Enter` sends messages (`Enter` inserts a newline).
    pub command_enter_to_send: bool,
    /// Whether Bot message reaction badges are displayed.
    pub message_reactions_enabled: bool,
    /// Intelligent UI rendering mode mirrored from Session settings.
    pub intelligent_ui_mode: vibex_core::IntelligentUiMode,
    /// Whether inline Markdown code spans render with theme-adaptive tinting.
    pub inline_code_highlight_enabled: bool,
}

impl Default for BotSpaceAppearance {
    fn default() -> Self {
        Self {
            interface_font_family: None,
            interface_font_size_px: 14,
            interface_font_weight: 400,
            code_font_family: None,
            code_font_size_px: 13,
            code_font_weight: 400,
            window_scale_percent: 100,
            reduced_motion: false,
            high_contrast: false,
            content_max_width_px: Some(760.0),
            command_enter_to_send: false,
            message_reactions_enabled: true,
            intelligent_ui_mode: vibex_core::IntelligentUiMode::Full,
            inline_code_highlight_enabled: true,
        }
    }
}

impl BotSpaceAppearance {
    /// Combined NSH scale multiplier matching Vibex Desktop's scaled
    /// interface font size (`interface_font_size_px / 14.0 * window_scale`).
    pub fn ui_font_scale(&self) -> f32 {
        (self.font_scale() * self.ui_scale()).clamp(0.5, 3.0)
    }

    /// Proportional interface zoom factor for `nsh_platform_gpui::AppView::set_ui_scale`.
    pub fn ui_scale(&self) -> f32 {
        f32::from(self.window_scale_percent.clamp(50, 200)) / 100.0
    }

    /// Relative typography scale for `nsh_platform_gpui::AppView::set_font_scale`
    /// when paired with [`Self::ui_scale`].
    pub fn font_scale(&self) -> f32 {
        (f32::from(self.interface_font_size_px.clamp(8, 32)) / 14.0).clamp(0.5, 3.0)
    }

    /// Unscaled NSH point size for code surfaces (fenced code blocks, Markdown
    /// doc editor, workspace file preview) so that once NSH multiplies by
    /// `ui_scale * font_scale` ([`Self::ui_font_scale`]), the final rendered
    /// size equals `code_font_size_px * window_scale_percent / 100.0`.
    pub fn code_font_base_px(&self) -> f32 {
        let target_px = f32::from(self.code_font_size_px.clamp(8, 32)) * self.ui_scale();
        (target_px / self.ui_font_scale()).clamp(6.0, 48.0)
    }

    /// Unscaled NSH point size for inline Markdown `code` spans.
    pub fn markdown_inline_code_px(&self) -> f32 {
        (self.code_font_base_px() * 0.94).clamp(6.0, 46.0)
    }

    /// Resolved monospace font family name, falling back to `"monospace"`.
    pub fn code_font_family_or_default(&self) -> &str {
        self.code_font_family
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("monospace")
    }

    /// Clamped interface font weight (`100..=900`).
    pub fn clamped_interface_font_weight(&self) -> u16 {
        self.interface_font_weight.clamp(100, 900)
    }

    /// Clamped code font weight (`100..=900`).
    pub fn clamped_code_font_weight(&self) -> u16 {
        self.code_font_weight.clamp(100, 900)
    }

    /// Resolved maximum chat stream / composer width (`None` = Full width).
    pub fn resolved_content_max_width(&self) -> Option<f32> {
        self.content_max_width_px.map(|w| w.max(360.0))
    }

    /// Resolved maximum Bot reply bubble width in px (`None` = Full width).
    pub fn bot_bubble_max_width(&self) -> Option<f32> {
        self.resolved_content_max_width()
            .map(|w| (w - 140.0).max(280.0))
    }

    /// Resolved maximum User message bubble width in px (`None` = Full width).
    pub fn user_bubble_max_width(&self) -> Option<f32> {
        self.resolved_content_max_width()
            .map(|w| (w - 230.0).max(240.0))
    }
}

/// Default width (in logical pixels) of the right Bot / Room Inspector drawer.
pub const DEFAULT_BOT_INSPECTOR_WIDTH: f32 = 328.0;
/// Minimum resizable width of the right Bot / Room Inspector drawer.
pub const MIN_BOT_INSPECTOR_WIDTH: f32 = 280.0;
/// Maximum resizable width of the right Bot / Room Inspector drawer.
pub const MAX_BOT_INSPECTOR_WIDTH: f32 = 560.0;
/// Minimum horizontal space preserved for the chat pane beside an open Inspector.
pub const MIN_BOT_CHAT_PANE_WIDTH: f32 = 360.0;

/// Clamps a requested Inspector drawer width into `[MIN_BOT_INSPECTOR_WIDTH, MAX_BOT_INSPECTOR_WIDTH]`
/// while ensuring the adjacent chat pane retains at least [`MIN_BOT_CHAT_PANE_WIDTH`]
/// whenever `stage_width` is known.
pub fn clamp_bot_inspector_width(desired: f32, stage_width: f32) -> f32 {
    let base = if desired.is_finite() {
        desired
    } else {
        DEFAULT_BOT_INSPECTOR_WIDTH
    };
    let max_for_stage = if stage_width.is_finite() && stage_width > 0.0 {
        (stage_width - MIN_BOT_CHAT_PANE_WIDTH).max(MIN_BOT_INSPECTOR_WIDTH)
    } else {
        MAX_BOT_INSPECTOR_WIDTH
    };
    base.clamp(
        MIN_BOT_INSPECTOR_WIDTH,
        MAX_BOT_INSPECTOR_WIDTH.min(max_for_stage),
    )
}

/// Modality hosted inside the desktop `Bot Live Stage` right companion pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotStageModality {
    Canvas,
    Browser,
    Computer,
    Phone,
    /// Generalized document & rich file stage (Office, PDF, Data Table, Archive,
    /// Media, Hex Binary, Large Log Stream).
    Document,
}

/// Urgency/attention level for an active Bot device control session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotDeviceAttentionState {
    /// Bot is driving the device normally in the background.
    Active,
    /// Paused by the user or awaiting manual resume.
    Paused,
    /// Requires immediate human intervention (browser help, dialog, file chooser,
    /// blocked download, phone handoff, or high-risk computer approval).
    NeedsHuman,
}

/// Compact summary of one active device control session owned by the currently
/// viewed Bot, projected into the in-chat Live Control Bar and stage switcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLiveDeviceControl {
    pub modality: BotStageModality,
    /// Stable target identifier (`tab_id`, `computer_session_id`, `device_id`,
    /// or `surface_id`).
    pub target_id: String,
    /// Short user-facing title (e.g. `"github.com"`, `"Figma"`, `"Pixel 8 Pro"`).
    pub title: String,
    /// Optional concise explanation when `attention == NeedsHuman`.
    pub attention_reason: Option<String>,
    pub attention: BotDeviceAttentionState,
    /// True when the user can hand control back to the Bot directly.
    pub can_hand_back: bool,
    /// True when this modality is currently visible in `Bot Live Stage`.
    pub stage_open: bool,
}

/// Host readiness summary for proactively launching device stages from Bot Space
/// (`+` quick menu and Inspector -> `This computer` tab).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotDeviceStageCapabilities {
    pub browser_available: bool,
    pub computer_available: bool,
    /// Connected paired phone devices `(device_id, display_name)`.
    pub connected_phones: Vec<(String, String)>,
    /// Whether `Bot Live Stage` auto-opens when a Bot starts driving a device.
    pub auto_open_stage_on_control: bool,
}

/// `Arc`-backed immutable-by-default vector with copy-on-write mutation helpers
/// and an explicit `Arc::ptr_eq` fast path in `PartialEq` (even when `T` only
/// implements `PartialEq` and not `Eq`).
#[derive(Debug)]
pub struct SharedVec<T>(Arc<Vec<T>>);

impl<T> SharedVec<T> {
    pub fn new() -> Self {
        Self(Arc::new(Vec::new()))
    }

    pub fn from_vec(vec: Vec<T>) -> Self {
        Self(Arc::new(vec))
    }

    pub fn from_arc(arc: Arc<Vec<T>>) -> Self {
        Self(arc)
    }

    pub fn as_slice(&self) -> &[T] {
        self.0.as_slice()
    }

    pub fn as_arc(&self) -> &Arc<Vec<T>> {
        &self.0
    }

    pub fn into_arc(self) -> Arc<Vec<T>> {
        self.0
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn make_mut(&mut self) -> &mut Vec<T>
    where
        T: Clone,
    {
        Arc::make_mut(&mut self.0)
    }

    pub fn push(&mut self, value: T)
    where
        T: Clone,
    {
        self.make_mut().push(value);
    }

    pub fn pop(&mut self) -> Option<T>
    where
        T: Clone,
    {
        self.make_mut().pop()
    }

    pub fn clear(&mut self)
    where
        T: Clone,
    {
        if !self.0.is_empty() {
            self.make_mut().clear();
        }
    }

    pub fn swap(&mut self, a: usize, b: usize)
    where
        T: Clone,
    {
        self.make_mut().swap(a, b);
    }

    pub fn remove(&mut self, index: usize) -> T
    where
        T: Clone,
    {
        self.make_mut().remove(index)
    }

    pub fn insert(&mut self, index: usize, value: T)
    where
        T: Clone,
    {
        self.make_mut().insert(index, value);
    }

    pub fn truncate(&mut self, len: usize)
    where
        T: Clone,
    {
        if self.0.len() > len {
            self.make_mut().truncate(len);
        }
    }

    pub fn retain<F>(&mut self, f: F)
    where
        T: Clone,
        F: FnMut(&T) -> bool,
    {
        self.make_mut().retain(f);
    }

    pub fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I)
    where
        T: Clone,
    {
        self.make_mut().extend(iter);
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T>
    where
        T: Clone,
    {
        self.make_mut().iter_mut()
    }
}

impl<T> Default for SharedVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Clone for SharedVec<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> std::ops::Deref for SharedVec<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}

impl<T> AsRef<[T]> for SharedVec<T> {
    fn as_ref(&self) -> &[T] {
        self.0.as_slice()
    }
}

impl<T, I: std::slice::SliceIndex<[T]>> std::ops::Index<I> for SharedVec<T> {
    type Output = I::Output;

    fn index(&self, index: I) -> &Self::Output {
        &self.0.as_slice()[index]
    }
}

impl<T: Clone, I: std::slice::SliceIndex<[T]>> std::ops::IndexMut<I> for SharedVec<T> {
    fn index_mut(&mut self, index: I) -> &mut Self::Output {
        &mut self.make_mut().as_mut_slice()[index]
    }
}

impl<'a, T> IntoIterator for &'a SharedVec<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<T> From<Vec<T>> for SharedVec<T> {
    fn from(vec: Vec<T>) -> Self {
        Self::from_vec(vec)
    }
}

impl<T> From<Arc<Vec<T>>> for SharedVec<T> {
    fn from(arc: Arc<Vec<T>>) -> Self {
        Self::from_arc(arc)
    }
}

impl<T> FromIterator<T> for SharedVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::from_vec(iter.into_iter().collect())
    }
}

impl<T: PartialEq> PartialEq for SharedVec<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.as_slice() == other.0.as_slice()
    }
}

impl<T: Eq> Eq for SharedVec<T> {}

impl<T: PartialEq> PartialEq<[T]> for SharedVec<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.0.as_slice() == other
    }
}

impl<T: PartialEq> PartialEq<&[T]> for SharedVec<T> {
    fn eq(&self, other: &&[T]) -> bool {
        self.0.as_slice() == *other
    }
}

impl<T: PartialEq> PartialEq<Vec<T>> for SharedVec<T> {
    fn eq(&self, other: &Vec<T>) -> bool {
        self.0.as_slice() == other.as_slice()
    }
}

/// `Arc`-backed immutable-by-default hash map with copy-on-write mutation
/// helpers and an explicit `Arc::ptr_eq` fast path in `PartialEq` (even when
/// `V` only implements `PartialEq` and not `Eq`).
#[derive(Debug)]
pub struct SharedMap<K, V>(Arc<HashMap<K, V>>);

impl<K, V> SharedMap<K, V> {
    pub fn new() -> Self {
        Self(Arc::new(HashMap::new()))
    }

    pub fn from_map(map: HashMap<K, V>) -> Self {
        Self(Arc::new(map))
    }

    pub fn from_arc(arc: Arc<HashMap<K, V>>) -> Self {
        Self(arc)
    }

    pub fn as_arc(&self) -> &Arc<HashMap<K, V>> {
        &self.0
    }

    pub fn into_arc(self) -> Arc<HashMap<K, V>> {
        self.0
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn make_mut(&mut self) -> &mut HashMap<K, V>
    where
        K: Clone,
        V: Clone,
    {
        Arc::make_mut(&mut self.0)
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V>
    where
        K: Eq + std::hash::Hash + Clone,
        V: Clone,
    {
        self.make_mut().insert(key, value)
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q> + Eq + std::hash::Hash + Clone,
        Q: std::hash::Hash + Eq + ?Sized,
        V: Clone,
    {
        self.make_mut().remove(key)
    }

    pub fn clear(&mut self)
    where
        K: Clone,
        V: Clone,
    {
        if !self.0.is_empty() {
            self.make_mut().clear();
        }
    }
}

impl<K, V> Default for SharedMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> Clone for SharedMap<K, V> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<K, V> std::ops::Deref for SharedMap<K, V> {
    type Target = HashMap<K, V>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<K, V> AsRef<HashMap<K, V>> for SharedMap<K, V> {
    fn as_ref(&self) -> &HashMap<K, V> {
        &self.0
    }
}

impl<'a, K, V> IntoIterator for &'a SharedMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = std::collections::hash_map::Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<K, V> From<HashMap<K, V>> for SharedMap<K, V> {
    fn from(map: HashMap<K, V>) -> Self {
        Self::from_map(map)
    }
}

impl<K, V> From<Arc<HashMap<K, V>>> for SharedMap<K, V> {
    fn from(arc: Arc<HashMap<K, V>>) -> Self {
        Self::from_arc(arc)
    }
}

impl<K: Eq + std::hash::Hash, V> FromIterator<(K, V)> for SharedMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self::from_map(iter.into_iter().collect())
    }
}

impl<K: Eq + std::hash::Hash, V: PartialEq> PartialEq for SharedMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<K: Eq + std::hash::Hash, V: Eq> Eq for SharedMap<K, V> {}

#[inline]
fn option_arc_eq<T: PartialEq>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || **a == **b,
        (None, None) => true,
        _ => false,
    }
}

/// Immutable state snapshot pushed from GPUI (`VibexWorkbench`) to NSH Bot roots.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BotSpaceSnapshot {
    pub revision: u64,
    pub locale: BotSpaceLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<BotSpaceThemePalette>,
    pub appearance: BotSpaceAppearance,
    /// Whether the desktop left sidebar is currently visible and docked inline
    /// beside the Bot center stage. When `false` (manually collapsed or
    /// auto-collapsed in a narrow viewport), direct chat shows the top-right
    /// Topics dropdown switcher.
    pub left_sidebar_visible: bool,
    pub inspector_width: Option<f32>,
    pub host_label: String,
    pub host_offline: bool,
    pub all_paused: bool,
    pub is_sending: bool,
    pub sending_bot_ids: Vec<BotId>,
    pub sending_session_ids: Vec<VibexSessionId>,
    pub sending_room_ids: Vec<String>,
    pub direct_session_running: Option<bool>,
    pub creating_bot: Option<BotCreatingSnapshot>,
    pub action_error: Option<String>,
    /// Monotonic counter incremented each time the host records a new
    /// `action_error`, so consecutive failures with identical error messages
    /// are still distinguished from the baseline error visible before send.
    pub action_error_revision: u64,
    pub copy_notice: Option<String>,
    pub export_notice: Option<String>,

    pub statuses: Vec<BotStatusSnapshot>,
    pub rooms: Vec<BotRoomRecord>,
    pub sort_mode: BotSidebarSort,
    pub topic_sort_mode: BotTopicSort,
    pub bot_order: Vec<BotId>,
    pub pinned_keys: Vec<String>,
    pub custom_groups: Vec<BotSidebarGroup>,
    pub bot_group_assignments: HashMap<BotId, String>,
    pub bot_tags: HashMap<BotId, String>,
    pub bot_previews: HashMap<BotId, String>,
    pub bot_last_activity_ms: HashMap<BotId, i64>,
    pub selected_session_by_bot: HashMap<BotId, VibexSessionId>,
    pub bot_topics: HashMap<BotId, Vec<BotHomeSessionSummary>>,
    pub room_previews: HashMap<String, String>,
    pub room_unread_counts: HashMap<String, usize>,

    pub target: BotSpaceViewTarget,

    pub direct_timeline: SharedVec<TimelineItem>,
    /// True while switching to an uncached Direct Bot session whose initial
    /// timeline history is still loading so the empty hero does not flash.
    pub direct_timeline_loading: bool,
    /// True when the active Direct Bot session has older persisted timeline
    /// history before `direct_timeline.first()` that can be loaded on scroll-up.
    pub direct_timeline_has_older: bool,
    /// True while an older-history page fetch is currently in flight for the
    /// active Direct Bot session.
    pub direct_timeline_loading_older: bool,
    pub direct_home_sessions: Vec<BotHomeSessionSummary>,
    pub direct_undo_previous_home_session_id: Option<VibexSessionId>,
    pub direct_offers: Vec<BotOfferCard>,
    pub direct_memory: Option<BotMemorySnapshot>,
    pub direct_routines: Vec<ScheduledTask>,
    pub direct_routine_runs: HashMap<ScheduledTaskId, vibex_core::ScheduledTaskRun>,
    pub direct_dream_report: Option<BotDreamReport>,
    pub direct_suggestions: Vec<BotUpNextSuggestion>,
    pub direct_today_digest: Option<BotTodayDigest>,
    pub direct_closed_items: Vec<vibex_core::BotItem>,
    pub direct_closed_items_loaded: bool,
    pub direct_btw: Option<BotBtwResponse>,

    pub workspace_dir: String,
    pub workspace_files: Vec<BotWorkspaceFileItem>,
    pub file_preview: Option<BotFilePreviewSnapshot>,

    pub room_messages: Vec<BotRoomMessage>,
    /// Room ID whose initial (uncached) message history is currently loading.
    pub room_messages_loading_id: Option<String>,
    /// True when the active Group Room may have older messages beyond the
    /// currently loaded `room_messages` window.
    pub room_messages_has_older: bool,
    /// Room ID whose older-history expansion fetch is currently in flight.
    pub room_messages_loading_older_id: Option<String>,
    pub room_streaming_replies: Vec<BotRoomStreamingReply>,

    pub projects: SharedVec<BotProjectChoice>,
    pub workspaces: SharedVec<BotWorkspaceChoice>,
    pub idle_bots: Vec<BotIdleCandidate>,
    pub idle_review_open: bool,
    pub doc_editor: Option<BotDocEditorSnapshot>,

    pub runtime_catalog: Option<Arc<SessionRuntimeOptionCatalog>>,
    pub saved_runtime_selections_by_agent: BTreeMap<AgentId, SessionRuntimeSelection>,
    pub default_new_bot_runtime: Option<SessionRuntimeSelection>,
    pub active_bot_runtime: Option<SessionRuntimeSelection>,
    pub active_bot_runtime_state: Option<AgentSessionRuntimeSelectionState>,
    pub runtime_agent_icons: SharedMap<AgentId, BotBrandIcon>,
    pub runtime_model_icons: SharedMap<String, BotBrandIcon>,
    pub runtime_source_icons: SharedMap<String, BotBrandIcon>,
    pub favorite_runtime_models: Vec<BotFavoriteRuntimeModel>,
    /// Shared per-triple usage counts (`agent\x1fsource\x1fmodel` -> count)
    /// from desktop `ComposerUiState` so frequently used providers, routes,
    /// and models rise to the top identically to Project sessions.
    pub runtime_selection_usage: BTreeMap<String, u64>,
    /// Shared Agent display order matching the Project session runtime picker's
    /// frequency / user-drag order (`runtime_agent_choices()`).
    pub runtime_agent_order: Vec<AgentId>,
    /// Shared ModelRoute drag order (`"{agent_id}:{model_route_id}"` -> rank)
    /// from desktop `ComposerUiState`.
    pub runtime_route_group_order: BTreeMap<String, i64>,

    /// Project sessions (excluding Bot home/thread sessions) available for `@`
    /// mentions and inline token resolution.
    pub mention_sessions: SharedVec<BotMentionSessionChoice>,
    /// Predicted next user input for the active Direct Bot when idle.
    pub direct_predicted_input: Option<BotPredictedInput>,
    /// Staged composer attachments keyed by scope (`"bot:{id}:session:{sid}"` / `"bot:{id}"` / `"room:{id}"`).
    pub composer_attachments: HashMap<String, Vec<MessageAttachment>>,
    /// Per-scope composer text drafts keyed by scope (`"bot:{id}:session:{sid}"` / `"bot:{id}"` / `"room:{id}"`).
    pub composer_drafts: HashMap<String, String>,
    /// Pre-send queued messages keyed by scope (`"bot:{id}:session:{sid}"` / `"bot:{id}"` / `"room:{id}"`).
    pub composer_queue: HashMap<String, Vec<BotComposerQueueItem>>,
    /// Scope keys whose pre-send queue auto-drain is currently paused (after Stop).
    pub composer_queue_paused: Vec<String>,
    /// Scope keys with an in-flight queue send-now / steer / interrupt transition,
    /// mapped to the target `queue_id`.
    pub composer_queue_steering: HashMap<String, u64>,
    /// Permission request IDs optimistically resolved in the desktop shell while
    /// awaiting the backend timeline resolution item so the chat avatar leaves
    /// `Blocked` immediately on click.
    pub suppressed_permission_request_ids: Vec<String>,
    /// Peer Vibex instances visible for cross-instance worker orchestration.
    pub peer_instances: Vec<PeerInstanceSummary>,
    /// Explicit cross-instance grants configured for the active Bot.
    pub remote_grants: Vec<BotRemoteGrant>,
    /// Active cross-instance remote worker delegations for the active Bot.
    pub remote_delegations: Vec<BotRemoteDelegationRecord>,
    /// Discoverable peer Bots keyed by remote `instance_id`.
    pub remote_peer_bots: HashMap<String, Vec<DiscoverablePeerBotSummary>>,
    /// Remote peer workspaces/projects keyed by remote `instance_id`.
    pub remote_peer_workspaces: HashMap<String, Vec<PeerWorkspaceSummary>>,
    /// Remote federated room members that were unreachable on the latest send,
    /// keyed by `room_id`.
    pub room_unreachable_members: HashMap<String, Vec<QualifiedBotRef>>,
    /// Inbound peer collaborations (active + recent visits) for the active Bot,
    /// backing the isolated `来访记录` drawer and rich `Needs you` decision cards.
    pub peer_inbound_collaborations: Vec<BotPeerInboundCollaborationRecord>,
    /// Per-colleague peer link preset/project overrides for the active Bot.
    pub bot_peer_link_overrides: Vec<BotPeerLinkOverride>,
    /// Host-anchored shared checklist items for the currently open Room.
    pub room_shared_items: Vec<BotRoomSharedItemRecord>,
    /// Compact 1-step `Bot 互联` (`Bot Link`) dialog state hosted inside
    /// `BotMainRoot` and driven by the desktop runtime.
    pub colleague_link_dialog: BotColleagueLinkDialogState,
    /// Available third-party Cloud Assistant connectors (e.g. `builtin:manus`).
    pub cloud_assistant_connectors: Vec<vibex_core::CloudAssistantConnectorSummary>,
    /// Connected Cloud Assistant accounts synced from the authoritative runtime.
    pub cloud_assistant_accounts: Vec<vibex_core::CloudAssistantAccountView>,
    /// Cached remote conversations keyed by `CloudAssistantAccountId`.
    pub cloud_assistant_conversations: HashMap<
        vibex_core::CloudAssistantAccountId,
        Vec<vibex_core::CloudAssistantConversationView>,
    >,
    /// Active & recent cross-Bot Cloud Assistant handoff tickets.
    pub cloud_assistant_handoffs: Vec<vibex_core::CloudAssistantHandoffRecord>,
    /// Per-(local_bot, cloud_account) outbound delegation consent grants.
    pub cloud_assistant_grants: Vec<vibex_core::CloudAssistantHandoffGrant>,
    /// 1-step Connect / Reconnect Cloud Assistant dialog state.
    pub cloud_assistant_dialog: BotCloudAssistantDialogState,
    /// Direct human-to-peer-Bot chat turns for the currently open
    /// `BotSpaceViewTarget::PeerBot` session.
    pub peer_direct_messages: Vec<PeerDirectChatMessage>,
    /// Whether a direct human-to-peer-Bot send is currently in flight.
    pub peer_direct_sending: bool,
    /// Active inbound `PeerBotOnly` devices connected to this runtime
    /// (passive fallback visibility when reciprocal outbound linking was
    /// unavailable).
    pub inbound_peer_links: Vec<InboundPeerLinkSummary>,
    /// Currently active host-wide Bot Live Co-Pilot session snapshot (if any).
    pub active_live_copilot: Option<vibex_core::BotLiveCoPilotSnapshot>,
    /// Bot whose SayGo Companion Pill is still waiting for its first configured
    /// takeoff frame (keeps the chat avatar visible until the Pill lifts off so
    /// there is zero blank flash between click and takeoff).
    pub takeoff_pending_live_bot_id: Option<BotId>,
    /// Bot whose top-center chat avatar stays hidden while its SayGo Companion
    /// Pill is flying back into the Bot chat header (prevents duplicate avatars
    /// mid-flight).
    pub returning_live_bot_id: Option<BotId>,
    /// Monotonic one-shot landing signal `(seq, bot_id)` emitted when a SayGo
    /// Companion Pill completes its return flight to the Bot chat header.
    pub live_avatar_landed: Option<(u64, BotId)>,
    /// Persisted per-Bot Live Co-Pilot preferences keyed by `BotId`.
    pub bot_live_configs: HashMap<BotId, vibex_core::BotLiveCoPilotConfig>,
    /// Latest conservative host capability probe for Live Co-Pilot readiness.
    pub live_platform_capabilities: Option<vibex_core::BotLivePlatformCapabilities>,
    /// Saved Provider Profiles `(profile_id, display_name)` selectable for Live Co-Pilot.
    pub live_provider_profiles: Vec<(String, String)>,
    /// Effective global Speech / STT setting inherited by Bot Default Live Co-Pilot.
    pub global_speech_stt: vibex_core::BotLiveSttConfig,
    /// Scope key currently recording composer dictation inside Bot Space (if any).
    pub speech_dictation_scope: Option<String>,
    /// True while an active Bot composer dictation clip is being transcribed.
    pub speech_dictation_transcribing: bool,
    /// Elapsed recording duration in milliseconds for the active Bot dictation.
    pub speech_dictation_elapsed_ms: u64,
    /// Percentage (`0..=100`) while an offline speech model is downloading.
    pub speech_download_percent: Option<u8>,
    /// Monotonic dictation completion payload `(seq, scope_key, text, auto_send)`
    /// consumed once by the active Bot composer to append/send transcribed text.
    pub speech_dictation_insert: Option<(u64, String, String, bool)>,
    /// Cached PNG snapshot preview state for Tier-2 HTML / MCP App `UiSurface`
    /// cards in the active direct Bot timeline, keyed by `"{surface_id}:{revision}"`.
    pub ui_surface_snapshots: BTreeMap<String, BotUiSurfaceSnapshotState>,
    /// Live inline interactive canvas state for Tier-2 HTML / MCP App `UiSurface`
    /// cards in the active direct Bot timeline, keyed by `surface_id`.
    pub ui_surface_inline_states: BTreeMap<String, BotUiSurfaceInlineState>,
    /// True when the desktop host can render live interactive HTML canvases
    /// directly inside Bot chat cards via [`BOT_HTML_CANVAS_COMPONENT`].
    pub inline_canvas_capable: bool,
    /// Surface ID currently open in the dedicated Bot Canvas Side Panel
    /// (if any), used to reflect active side-panel state on the chat card.
    pub active_canvas_surface_id: Option<String>,
    /// Active Embedded Browser, Computer Use, and Phone Control sessions owned
    /// by the currently viewed Bot, projected into the in-chat Live Control Bar.
    pub active_device_controls: Vec<BotLiveDeviceControl>,
    /// Modality currently visible inside the desktop `Bot Live Stage` pane.
    pub active_stage_modality: Option<BotStageModality>,
    /// Host availability & preference summary for proactive Bot Live Stage launch.
    pub device_stage_capabilities: BotDeviceStageCapabilities,
    /// Monotonic one-shot quote payload `(seq, scope_key, sender_title, excerpt)`
    /// pushed when the user clicks Quote inside the desktop Preview Panel while
    /// in Bot mode.
    pub pending_reply_quote: Option<(u64, String, String, String)>,
    /// Unified desktop sidebar multi-instance layout mode (`Single`, `Tabs`, or `Grouped`).
    pub multi_instance_mode: BotSidebarMultiInstanceMode,
    /// Selected instance tab ID when `multi_instance_mode == BotSidebarMultiInstanceMode::Tabs`.
    pub selected_runtime_id: Option<String>,
    /// Ordered runtime sections when `multi_instance_mode != BotSidebarMultiInstanceMode::Single`.
    pub runtime_sections: Vec<BotRuntimeSectionSnapshot>,
    /// True when rendered inside a standalone popped-out session window (hides
    /// the hover pop-out button and keeps chrome tailored to a mini window).
    pub popout_mode: bool,
}

/// One nearby peer discovered on the local network via mDNS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLanNearbyColleague {
    pub advertisement_id: String,
    pub display_name: String,
    pub server_id: Option<String>,
    pub server_identity_public_key: Option<String>,
    pub direct_origin: Option<String>,
    pub port: u16,
    pub zero_config: bool,
}

/// One incoming LAN Bot Link request waiting for local owner approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotIncomingLanLinkRequest {
    pub request_id: String,
    pub display_name: String,
    pub verification_code: String,
    pub expires_at_ms: i64,
}

/// Remote transport method selectable when creating a Bot Link invite.
///
/// Mirrors the 5 connection entries in Remote Access settings (`官方中继服务`,
/// `局域网配对`, `Tailscale Serve`, `自管 Direct HTTPS`, `自建 Relay`) and
/// inherits their configured runtime status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BotLinkRemoteMethod {
    #[default]
    OfficialRelay,
    LocalNetwork,
    TailscaleServe,
    DirectHttps,
    SelfHostedRelay,
}

impl BotLinkRemoteMethod {
    pub const ALL: [Self; 5] = [
        Self::OfficialRelay,
        Self::LocalNetwork,
        Self::TailscaleServe,
        Self::DirectHttps,
        Self::SelfHostedRelay,
    ];

    /// Transport path segment used inside `vibex://open/<segment>#<fragment>`.
    /// Returns `None` for `LocalNetwork`, which uses on-demand LAN discovery.
    pub const fn invite_transport_segment(self) -> Option<&'static str> {
        match self {
            Self::OfficialRelay | Self::SelfHostedRelay => Some("self_hosted_relay"),
            Self::TailscaleServe => Some("tailnet"),
            Self::DirectHttps => Some("direct"),
            Self::LocalNetwork => None,
        }
    }
}

/// Inherited runtime availability status for one [`BotLinkRemoteMethod`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotLinkMethodStatus {
    /// Route is online and ready to generate pairing links.
    Online,
    /// Local-network pairing is available on demand via mDNS discovery.
    OnDemand,
    /// Route is currently starting, checking, or degraded.
    Connecting,
    /// Route is configured but currently in error/conflict/repair state.
    Error,
    /// Route has not been enabled in Remote Access settings.
    #[default]
    Disabled,
}

/// One selectable remote method row in the Bot Link invite tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLinkRemoteMethodOption {
    pub method: BotLinkRemoteMethod,
    pub status: BotLinkMethodStatus,
    pub origin: Option<String>,
}

/// Snapshot for the compact 1-step `Bot 互联` (`Link Bot`) dialog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotColleagueLinkDialogState {
    pub open: bool,
    pub invite_code: Option<String>,
    pub invite_launch_fragment: Option<String>,
    pub invite_offer_methods: Vec<BotLinkRemoteMethod>,
    pub invite_expires_at_ms: Option<i64>,
    pub invite_busy: bool,
    pub invite_error: Option<String>,
    pub remote_methods: Vec<BotLinkRemoteMethodOption>,
    pub selected_invite_method: BotLinkRemoteMethod,
    pub lan_window_active: bool,
    pub connect_busy: bool,
    pub connect_error: Option<String>,
    pub active_lan_peer_name: Option<String>,
    pub active_lan_verification_code: Option<String>,
    pub lan_scanning: bool,
    pub lan_colleagues: Vec<BotLanNearbyColleague>,
    pub incoming_lan_requests: Vec<BotIncomingLanLinkRequest>,
}

/// 1-step Connect / Reconnect Cloud Assistant dialog state hosted inside
/// `BotMainRoot` and driven by the desktop runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotCloudAssistantDialogState {
    pub open: bool,
    /// When `Some`, the dialog refreshes credentials for this existing account
    /// instead of creating a new Cloud Assistant Bot.
    pub reconnect_account_id: Option<vibex_core::CloudAssistantAccountId>,
    /// Currently selected connector in the multi-connector picker (`None`
    /// defaults to built-in Manus or the first registered connector).
    pub selected_connector_id: Option<vibex_core::CloudAssistantConnectorId>,
    pub busy: bool,
    pub error: Option<String>,
}

/// Remote instance grant drafted during Bot creation before a `BotId` exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotCreateRemoteGrantDraft {
    pub instance_id: String,
    pub grant_kind: BotRemoteGrantKind,
    pub target_id: Option<String>,
    pub allow_code_mutation: bool,
}

impl BotSpaceSnapshot {
    /// Compares every field of two snapshots while ignoring [`Self::revision`],
    /// checking pointer identity, cheap scalar fields, and `Arc::ptr_eq`-backed
    /// heavy fields before deeper comparisons. Exhaustive destructuring ensures
    /// any newly added field is automatically included at compile time.
    pub fn content_eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        let Self {
            revision: _,
            locale,
            dark_mode,
            theme_palette,
            appearance,
            left_sidebar_visible,
            inspector_width,
            host_label,
            host_offline,
            all_paused,
            is_sending,
            sending_bot_ids,
            sending_session_ids,
            sending_room_ids,
            direct_session_running,
            creating_bot,
            action_error,
            action_error_revision,
            copy_notice,
            export_notice,
            statuses,
            rooms,
            sort_mode,
            topic_sort_mode,
            bot_order,
            pinned_keys,
            custom_groups,
            bot_group_assignments,
            bot_tags,
            bot_previews,
            bot_last_activity_ms,
            selected_session_by_bot,
            bot_topics,
            room_previews,
            room_unread_counts,
            target,
            direct_timeline,
            direct_timeline_loading,
            direct_timeline_has_older,
            direct_timeline_loading_older,
            direct_home_sessions,
            direct_undo_previous_home_session_id,
            direct_offers,
            direct_memory,
            direct_routines,
            direct_routine_runs,
            direct_dream_report,
            direct_suggestions,
            direct_today_digest,
            direct_closed_items,
            direct_closed_items_loaded,
            direct_btw,
            workspace_dir,
            workspace_files,
            file_preview,
            room_messages,
            room_messages_loading_id,
            room_messages_has_older,
            room_messages_loading_older_id,
            room_streaming_replies,
            projects,
            workspaces,
            idle_bots,
            idle_review_open,
            doc_editor,
            runtime_catalog,
            saved_runtime_selections_by_agent,
            default_new_bot_runtime,
            active_bot_runtime,
            active_bot_runtime_state,
            runtime_agent_icons,
            runtime_model_icons,
            runtime_source_icons,
            favorite_runtime_models,
            runtime_selection_usage,
            runtime_agent_order,
            runtime_route_group_order,
            mention_sessions,
            direct_predicted_input,
            composer_attachments,
            composer_drafts,
            composer_queue,
            composer_queue_paused,
            composer_queue_steering,
            suppressed_permission_request_ids,
            peer_instances,
            remote_grants,
            remote_delegations,
            remote_peer_bots,
            remote_peer_workspaces,
            room_unreachable_members,
            peer_inbound_collaborations,
            bot_peer_link_overrides,
            room_shared_items,
            colleague_link_dialog,
            cloud_assistant_connectors,
            cloud_assistant_accounts,
            cloud_assistant_conversations,
            cloud_assistant_handoffs,
            cloud_assistant_grants,
            cloud_assistant_dialog,
            peer_direct_messages,
            peer_direct_sending,
            inbound_peer_links,
            active_live_copilot,
            takeoff_pending_live_bot_id,
            returning_live_bot_id,
            live_avatar_landed,
            bot_live_configs,
            live_platform_capabilities,
            live_provider_profiles,
            global_speech_stt,
            speech_dictation_scope,
            speech_dictation_transcribing,
            speech_dictation_elapsed_ms,
            speech_download_percent,
            speech_dictation_insert,
            ui_surface_snapshots,
            ui_surface_inline_states,
            inline_canvas_capable,
            active_canvas_surface_id,
            active_device_controls,
            active_stage_modality,
            device_stage_capabilities,
            pending_reply_quote,
            multi_instance_mode,
            selected_runtime_id,
            runtime_sections,
            popout_mode,
        } = self;

        locale == &other.locale
            && dark_mode == &other.dark_mode
            && left_sidebar_visible == &other.left_sidebar_visible
            && popout_mode == &other.popout_mode
            && inspector_width == &other.inspector_width
            && host_offline == &other.host_offline
            && all_paused == &other.all_paused
            && is_sending == &other.is_sending
            && direct_session_running == &other.direct_session_running
            && action_error_revision == &other.action_error_revision
            && sort_mode == &other.sort_mode
            && topic_sort_mode == &other.topic_sort_mode
            && direct_timeline_loading == &other.direct_timeline_loading
            && direct_timeline_has_older == &other.direct_timeline_has_older
            && direct_timeline_loading_older == &other.direct_timeline_loading_older
            && direct_closed_items_loaded == &other.direct_closed_items_loaded
            && room_messages_has_older == &other.room_messages_has_older
            && idle_review_open == &other.idle_review_open
            && peer_direct_sending == &other.peer_direct_sending
            && speech_dictation_transcribing == &other.speech_dictation_transcribing
            && speech_dictation_elapsed_ms == &other.speech_dictation_elapsed_ms
            && speech_download_percent == &other.speech_download_percent
            && inline_canvas_capable == &other.inline_canvas_capable
            && active_stage_modality == &other.active_stage_modality
            && multi_instance_mode == &other.multi_instance_mode
            && target == &other.target
            && theme_palette == &other.theme_palette
            && appearance == &other.appearance
            && host_label == &other.host_label
            && sending_bot_ids == &other.sending_bot_ids
            && sending_session_ids == &other.sending_session_ids
            && sending_room_ids == &other.sending_room_ids
            && creating_bot == &other.creating_bot
            && action_error == &other.action_error
            && copy_notice == &other.copy_notice
            && export_notice == &other.export_notice
            && direct_timeline == &other.direct_timeline
            && option_arc_eq(runtime_catalog, &other.runtime_catalog)
            && runtime_agent_icons == &other.runtime_agent_icons
            && runtime_model_icons == &other.runtime_model_icons
            && runtime_source_icons == &other.runtime_source_icons
            && mention_sessions == &other.mention_sessions
            && projects == &other.projects
            && workspaces == &other.workspaces
            && statuses == &other.statuses
            && rooms == &other.rooms
            && bot_order == &other.bot_order
            && pinned_keys == &other.pinned_keys
            && custom_groups == &other.custom_groups
            && bot_group_assignments == &other.bot_group_assignments
            && bot_tags == &other.bot_tags
            && bot_previews == &other.bot_previews
            && bot_last_activity_ms == &other.bot_last_activity_ms
            && selected_session_by_bot == &other.selected_session_by_bot
            && bot_topics == &other.bot_topics
            && room_previews == &other.room_previews
            && room_unread_counts == &other.room_unread_counts
            && direct_home_sessions == &other.direct_home_sessions
            && direct_undo_previous_home_session_id == &other.direct_undo_previous_home_session_id
            && direct_offers == &other.direct_offers
            && direct_memory == &other.direct_memory
            && direct_routines == &other.direct_routines
            && direct_routine_runs == &other.direct_routine_runs
            && direct_dream_report == &other.direct_dream_report
            && direct_suggestions == &other.direct_suggestions
            && direct_today_digest == &other.direct_today_digest
            && direct_closed_items == &other.direct_closed_items
            && direct_btw == &other.direct_btw
            && workspace_dir == &other.workspace_dir
            && workspace_files == &other.workspace_files
            && file_preview == &other.file_preview
            && room_messages == &other.room_messages
            && room_messages_loading_id == &other.room_messages_loading_id
            && room_messages_loading_older_id == &other.room_messages_loading_older_id
            && room_streaming_replies == &other.room_streaming_replies
            && idle_bots == &other.idle_bots
            && doc_editor == &other.doc_editor
            && saved_runtime_selections_by_agent == &other.saved_runtime_selections_by_agent
            && default_new_bot_runtime == &other.default_new_bot_runtime
            && active_bot_runtime == &other.active_bot_runtime
            && active_bot_runtime_state == &other.active_bot_runtime_state
            && favorite_runtime_models == &other.favorite_runtime_models
            && runtime_selection_usage == &other.runtime_selection_usage
            && runtime_agent_order == &other.runtime_agent_order
            && runtime_route_group_order == &other.runtime_route_group_order
            && direct_predicted_input == &other.direct_predicted_input
            && composer_attachments == &other.composer_attachments
            && composer_drafts == &other.composer_drafts
            && composer_queue == &other.composer_queue
            && composer_queue_paused == &other.composer_queue_paused
            && composer_queue_steering == &other.composer_queue_steering
            && suppressed_permission_request_ids == &other.suppressed_permission_request_ids
            && peer_instances == &other.peer_instances
            && remote_grants == &other.remote_grants
            && remote_delegations == &other.remote_delegations
            && remote_peer_bots == &other.remote_peer_bots
            && remote_peer_workspaces == &other.remote_peer_workspaces
            && room_unreachable_members == &other.room_unreachable_members
            && peer_inbound_collaborations == &other.peer_inbound_collaborations
            && bot_peer_link_overrides == &other.bot_peer_link_overrides
            && room_shared_items == &other.room_shared_items
            && colleague_link_dialog == &other.colleague_link_dialog
            && cloud_assistant_connectors == &other.cloud_assistant_connectors
            && cloud_assistant_accounts == &other.cloud_assistant_accounts
            && cloud_assistant_conversations == &other.cloud_assistant_conversations
            && cloud_assistant_handoffs == &other.cloud_assistant_handoffs
            && cloud_assistant_grants == &other.cloud_assistant_grants
            && cloud_assistant_dialog == &other.cloud_assistant_dialog
            && peer_direct_messages == &other.peer_direct_messages
            && inbound_peer_links == &other.inbound_peer_links
            && active_live_copilot == &other.active_live_copilot
            && takeoff_pending_live_bot_id == &other.takeoff_pending_live_bot_id
            && returning_live_bot_id == &other.returning_live_bot_id
            && live_avatar_landed == &other.live_avatar_landed
            && bot_live_configs == &other.bot_live_configs
            && live_platform_capabilities == &other.live_platform_capabilities
            && live_provider_profiles == &other.live_provider_profiles
            && global_speech_stt == &other.global_speech_stt
            && speech_dictation_scope == &other.speech_dictation_scope
            && speech_dictation_insert == &other.speech_dictation_insert
            && ui_surface_snapshots == &other.ui_surface_snapshots
            && ui_surface_inline_states == &other.ui_surface_inline_states
            && active_canvas_surface_id == &other.active_canvas_surface_id
            && active_device_controls == &other.active_device_controls
            && device_stage_capabilities == &other.device_stage_capabilities
            && pending_reply_quote == &other.pending_reply_quote
            && selected_runtime_id == &other.selected_runtime_id
            && runtime_sections == &other.runtime_sections
    }

    pub fn bot_scope_key(bot_id: &BotId) -> String {
        format!("bot:{}", bot_id.as_str())
    }

    pub fn bot_session_scope_key(bot_id: &BotId, session_id: &VibexSessionId) -> String {
        format!("bot:{}:session:{}", bot_id.as_str(), session_id.as_str())
    }

    pub fn parse_bot_scope_key(scope_key: &str) -> Option<(BotId, Option<VibexSessionId>)> {
        let rest = scope_key.strip_prefix("bot:")?;
        if let Some((bot_raw, session_raw)) = rest.split_once(":session:") {
            let bot_id = BotId::parse(bot_raw).ok()?;
            let session_id = VibexSessionId::parse(session_raw).ok()?;
            Some((bot_id, Some(session_id)))
        } else {
            let bot_id = BotId::parse(rest).ok()?;
            Some((bot_id, None))
        }
    }

    pub fn room_scope_key(room_id: &str) -> String {
        format!("room:{room_id}")
    }

    /// Returns the currently selected instance section in `Tabs` mode, falling
    /// back to the focal runtime or the first available section.
    pub fn selected_runtime_section(&self) -> Option<&BotRuntimeSectionSnapshot> {
        if self.runtime_sections.is_empty() {
            return None;
        }
        self.selected_runtime_id
            .as_deref()
            .and_then(|id| self.runtime_sections.iter().find(|s| s.runtime_id == id))
            .or_else(|| self.runtime_sections.iter().find(|s| s.is_focal))
            .or_else(|| self.runtime_sections.first())
    }

    /// Returns the currently selected direct topic session for `bot_id`,
    /// falling back to the Bot's fixed default `home_session_id`.
    pub fn active_session_id_for(&self, bot_id: &BotId) -> Option<VibexSessionId> {
        self.selected_session_by_bot
            .get(bot_id)
            .cloned()
            .or_else(|| {
                self.statuses
                    .iter()
                    .find(|s| &s.bot.id == bot_id)
                    .and_then(|s| s.bot.home_session_id.clone())
            })
    }

    /// Returns the composer scope key for `bot_id`'s currently selected topic
    /// (`"bot:{bot_id}:session:{session_id}"`, or `"bot:{bot_id}"` if no session
    /// exists yet).
    pub fn direct_scope_key_for(&self, bot_id: &BotId) -> String {
        match self.active_session_id_for(bot_id) {
            Some(sid) => Self::bot_session_scope_key(bot_id, &sid),
            None => Self::bot_scope_key(bot_id),
        }
    }

    /// Returns all known direct topics for `bot_id` (pinned main topic first,
    /// followed by active sub-topics and archived sub-topics).
    pub fn topics_for_bot(&self, bot_id: &BotId) -> &[BotHomeSessionSummary] {
        if let Some(topics) = self.bot_topics.get(bot_id)
            && !topics.is_empty()
        {
            return topics.as_slice();
        }
        if matches!(&self.target, BotSpaceViewTarget::Bot(active) if active == bot_id) {
            return self.direct_home_sessions.as_slice();
        }
        &[]
    }

    /// Returns all known direct topics for `bot_id` sorted according to
    /// [`Self::topic_sort_mode`], keeping the main home topic pinned first and
    /// archived subtopics grouped at the bottom.
    pub fn sorted_topics_for_bot(
        &self,
        bot_id: &BotId,
        bot_name: &str,
    ) -> Vec<BotHomeSessionSummary> {
        let mut topics = self.topics_for_bot(bot_id).to_vec();
        crate::sidebar::sort_bot_topics(&mut topics, bot_name, self.locale, self.topic_sort_mode);
        topics
    }

    /// Returns true if an outbound direct send is currently in flight for `bot_id`.
    pub fn is_sending_bot(&self, bot_id: &BotId) -> bool {
        self.sending_bot_ids.iter().any(|id| id == bot_id)
    }

    /// Returns true if an outbound direct send is currently in flight for `session_id`.
    pub fn is_sending_session(&self, session_id: &VibexSessionId) -> bool {
        self.sending_session_ids.iter().any(|id| id == session_id)
    }

    /// Returns true if an outbound room send is currently in flight for `room_id`.
    pub fn is_sending_room(&self, room_id: &str) -> bool {
        self.sending_room_ids.iter().any(|id| id == room_id)
    }

    /// Returns true when a multi-Bot group room has an active send or live
    /// streaming reply in progress.
    pub fn is_room_generating(&self, room_id: &str) -> bool {
        self.is_sending_room(room_id)
            || self
                .room_streaming_replies
                .iter()
                .any(|reply| reply.room_id == room_id)
    }

    /// Returns true when the specific direct topic `session_id` of `bot_id` is
    /// actively generating a reply, completely isolated from sibling topics.
    pub fn is_direct_session_generating(
        &self,
        bot_id: &BotId,
        session_id: Option<&VibexSessionId>,
        status: &BotStatusSnapshot,
    ) -> bool {
        if let Some(sid) = session_id {
            if self.is_sending_session(sid) {
                return true;
            }
            if matches!(&self.target, BotSpaceViewTarget::Bot(active) if active == bot_id)
                && self.active_session_id_for(bot_id).as_ref() == Some(sid)
                && let Some(running) = self.direct_session_running
            {
                return running;
            }
            if let Some(topic) = self
                .topics_for_bot(bot_id)
                .iter()
                .find(|topic| &topic.session_id == sid)
            {
                return matches!(
                    topic.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
            }
            return false;
        }
        self.is_direct_bot_generating(bot_id, status)
    }

    /// Returns true when the active direct topic of `bot_id` is actively
    /// generating a reply.
    pub fn is_direct_bot_generating(&self, bot_id: &BotId, status: &BotStatusSnapshot) -> bool {
        if let Some(active_sid) = self.active_session_id_for(bot_id) {
            return self.is_direct_session_generating(bot_id, Some(&active_sid), status);
        }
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

    /// Returns the persisted pending lazy context-reset timestamp (if any) for
    /// the given direct topic session (or the active direct topic for `bot_id`).
    pub fn pending_context_reset_at_ms_for(
        &self,
        bot_id: &BotId,
        session_id: Option<&VibexSessionId>,
    ) -> Option<i64> {
        let target_sid = session_id
            .cloned()
            .or_else(|| self.active_session_id_for(bot_id))?;
        self.topics_for_bot(bot_id)
            .iter()
            .find(|topic| topic.session_id == target_sid)
            .and_then(|topic| topic.pending_context_reset_at_ms)
    }

    /// Returns true when the direct topic session has an active turn
    /// (`Initializing`, `Running`, `NeedsInput`, or in-flight send) and must be
    /// stopped before `/reset` can be requested.
    pub fn is_direct_session_busy_for_reset(
        &self,
        bot_id: &BotId,
        session_id: Option<&VibexSessionId>,
        status: &BotStatusSnapshot,
    ) -> bool {
        if self.is_direct_session_generating(bot_id, session_id, status) {
            return true;
        }
        let target_sid = session_id
            .cloned()
            .or_else(|| self.active_session_id_for(bot_id));
        if let Some(sid) = target_sid
            && let Some(topic) = self
                .topics_for_bot(bot_id)
                .iter()
                .find(|topic| topic.session_id == sid)
        {
            return matches!(
                topic.state,
                AgentSessionState::Initializing
                    | AgentSessionState::Running
                    | AgentSessionState::NeedsInput
            );
        }
        false
    }

    pub fn staged_attachments_for(&self, scope_key: &str) -> &[MessageAttachment] {
        self.composer_attachments
            .get(scope_key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn composer_draft_for(&self, scope_key: &str) -> &str {
        self.composer_drafts
            .get(scope_key)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn queued_messages_for(&self, scope_key: &str) -> &[BotComposerQueueItem] {
        self.composer_queue
            .get(scope_key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn is_queue_paused(&self, scope_key: &str) -> bool {
        self.composer_queue_paused.iter().any(|k| k == scope_key)
    }

    pub fn steering_queue_item_id(&self, scope_key: &str) -> Option<u64> {
        self.composer_queue_steering.get(scope_key).copied()
    }

    /// Projects only the fields rendered inside the right inspector drawer
    /// (overview, memory, computer, doc editor, file preview, room members),
    /// stripping streaming-volatile chat fields so token deltas do not tear
    /// down and recreate inspector controls mid-click.
    pub fn inspector_projection(&self) -> Self {
        Self {
            locale: self.locale,
            dark_mode: self.dark_mode,
            theme_palette: self.theme_palette,
            appearance: self.appearance.clone(),
            statuses: self.statuses.clone(),
            rooms: self.rooms.clone(),
            topic_sort_mode: self.topic_sort_mode,
            pinned_keys: self.pinned_keys.clone(),
            custom_groups: self.custom_groups.clone(),
            bot_group_assignments: self.bot_group_assignments.clone(),
            bot_tags: self.bot_tags.clone(),
            selected_session_by_bot: self.selected_session_by_bot.clone(),
            bot_topics: self.bot_topics.clone(),
            target: self.target.clone(),
            direct_home_sessions: self.direct_home_sessions.clone(),
            direct_memory: self.direct_memory.clone(),
            direct_routines: self.direct_routines.clone(),
            direct_routine_runs: self.direct_routine_runs.clone(),
            direct_dream_report: self.direct_dream_report.clone(),
            direct_suggestions: self.direct_suggestions.clone(),
            direct_today_digest: self.direct_today_digest.clone(),
            direct_closed_items: self.direct_closed_items.clone(),
            direct_closed_items_loaded: self.direct_closed_items_loaded,
            workspace_dir: self.workspace_dir.clone(),
            workspace_files: self.workspace_files.clone(),
            file_preview: self.file_preview.clone(),
            projects: self.projects.clone(),
            workspaces: self.workspaces.clone(),
            doc_editor: self.doc_editor.clone(),
            runtime_catalog: self.runtime_catalog.clone(),
            saved_runtime_selections_by_agent: self.saved_runtime_selections_by_agent.clone(),
            active_bot_runtime: self.active_bot_runtime.clone(),
            active_bot_runtime_state: self.active_bot_runtime_state.clone(),
            runtime_agent_icons: self.runtime_agent_icons.clone(),
            runtime_model_icons: self.runtime_model_icons.clone(),
            runtime_source_icons: self.runtime_source_icons.clone(),
            favorite_runtime_models: self.favorite_runtime_models.clone(),
            runtime_selection_usage: self.runtime_selection_usage.clone(),
            runtime_agent_order: self.runtime_agent_order.clone(),
            runtime_route_group_order: self.runtime_route_group_order.clone(),
            peer_instances: self.peer_instances.clone(),
            remote_grants: self.remote_grants.clone(),
            remote_delegations: self.remote_delegations.clone(),
            remote_peer_bots: self.remote_peer_bots.clone(),
            remote_peer_workspaces: self.remote_peer_workspaces.clone(),
            room_unreachable_members: self.room_unreachable_members.clone(),
            peer_inbound_collaborations: self.peer_inbound_collaborations.clone(),
            bot_peer_link_overrides: self.bot_peer_link_overrides.clone(),
            room_shared_items: self.room_shared_items.clone(),
            colleague_link_dialog: self.colleague_link_dialog.clone(),
            cloud_assistant_connectors: self.cloud_assistant_connectors.clone(),
            cloud_assistant_accounts: self.cloud_assistant_accounts.clone(),
            cloud_assistant_conversations: self.cloud_assistant_conversations.clone(),
            cloud_assistant_handoffs: self.cloud_assistant_handoffs.clone(),
            cloud_assistant_grants: self.cloud_assistant_grants.clone(),
            cloud_assistant_dialog: self.cloud_assistant_dialog.clone(),
            peer_direct_messages: self.peer_direct_messages.clone(),
            peer_direct_sending: self.peer_direct_sending,
            inbound_peer_links: self.inbound_peer_links.clone(),
            active_live_copilot: self.active_live_copilot.clone(),
            takeoff_pending_live_bot_id: self.takeoff_pending_live_bot_id.clone(),
            returning_live_bot_id: self.returning_live_bot_id.clone(),
            live_avatar_landed: self.live_avatar_landed.clone(),
            active_device_controls: self.active_device_controls.clone(),
            active_stage_modality: self.active_stage_modality,
            device_stage_capabilities: self.device_stage_capabilities.clone(),
            bot_live_configs: self.bot_live_configs.clone(),
            live_platform_capabilities: self.live_platform_capabilities.clone(),
            live_provider_profiles: self.live_provider_profiles.clone(),
            global_speech_stt: self.global_speech_stt.clone(),
            ..Self::default()
        }
    }

    /// Projects only the fields rendered inside the left sidebar body
    /// (favorites, custom groups, Bot/topic rows, room rows, linked colleagues,
    /// and multi-instance runtime sections), stripping high-frequency chat
    /// stream, composer, and inspector fields so token deltas and draft edits
    /// never tear down and recreate sidebar rows mid-click.
    pub fn sidebar_body_projection(&self) -> Self {
        Self {
            locale: self.locale,
            dark_mode: self.dark_mode,
            theme_palette: self.theme_palette,
            appearance: self.appearance.clone(),
            sending_session_ids: self.sending_session_ids.clone(),
            statuses: self.statuses.clone(),
            rooms: self.rooms.clone(),
            sort_mode: self.sort_mode,
            topic_sort_mode: self.topic_sort_mode,
            bot_order: self.bot_order.clone(),
            pinned_keys: self.pinned_keys.clone(),
            custom_groups: self.custom_groups.clone(),
            bot_group_assignments: self.bot_group_assignments.clone(),
            bot_tags: self.bot_tags.clone(),
            bot_previews: self.bot_previews.clone(),
            bot_last_activity_ms: self.bot_last_activity_ms.clone(),
            selected_session_by_bot: self.selected_session_by_bot.clone(),
            bot_topics: self.bot_topics.clone(),
            direct_home_sessions: self.direct_home_sessions.clone(),
            room_previews: self.room_previews.clone(),
            room_unread_counts: self.room_unread_counts.clone(),
            target: self.target.clone(),
            peer_instances: self.peer_instances.clone(),
            remote_peer_bots: self.remote_peer_bots.clone(),
            cloud_assistant_accounts: self.cloud_assistant_accounts.clone(),
            multi_instance_mode: self.multi_instance_mode,
            selected_runtime_id: self.selected_runtime_id.clone(),
            runtime_sections: self.runtime_sections.clone(),
            ..Self::default()
        }
    }
}

/// Commands emitted from NSH Bot roots to the GPUI host (`VibexWorkbench`).
#[derive(Debug, Clone)]
pub enum BotSpaceCommand {
    SelectBot(BotId),
    SelectBotTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    SelectScopedBot {
        runtime_id: String,
        bot_id: BotId,
    },
    SelectScopedBotTopic {
        runtime_id: String,
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    SelectScopedRoom {
        runtime_id: String,
        room_id: String,
    },
    OpenCreateBotForRuntime {
        runtime_id: String,
    },
    OpenNewGroupForRuntime {
        runtime_id: String,
    },
    ToggleRuntimeSectionCollapsed {
        runtime_id: String,
    },
    ConnectRuntime {
        runtime_id: String,
    },
    /// Switches the sidebar to single-instance scope focused on `runtime_id`.
    FocusRuntime {
        runtime_id: String,
    },
    /// Opens the desktop Runtime Manager detail sheet for `runtime_id`.
    OpenRuntimeDetails {
        runtime_id: String,
    },
    /// Reconnects an offline or conflicted pooled remote runtime.
    ReconnectRuntime {
        runtime_id: String,
    },
    /// Disconnects a pooled remote runtime.
    DisconnectRuntime {
        runtime_id: String,
    },
    /// Moves `runtime_id` to the first slot in the shared sidebar instance order.
    MoveRuntimeSectionToTop {
        runtime_id: String,
    },
    /// Reorders `runtime_id` before or after `target_runtime_id` in the shared
    /// sidebar instance order.
    ReorderRuntimeSection {
        runtime_id: String,
        target_runtime_id: String,
        after: bool,
    },
    CreateDirectTopic {
        bot_id: BotId,
        title: Option<String>,
    },
    RenameDirectTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
        title: String,
    },
    ArchiveDirectTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
        archived: bool,
    },
    DeleteDirectTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ForkBtwToTopic {
        bot_id: BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
    },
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
    MoveBotGroup {
        group_id: String,
        delta: i32,
    },
    ToggleBotGroupCollapsed {
        group_id: String,
    },
    AssignBotGroup {
        bot_id: BotId,
        group_id: Option<String>,
    },
    SetBotSidebarSort(BotSidebarSort),
    SetBotTopicSort(BotTopicSort),
    /// Persists a manual drag-and-drop Bot order, switches the sidebar list
    /// sort mode to [`BotSidebarSort::Manual`], and optionally updates the
    /// dragged Bots' custom group assignment in the same drop action.
    ReorderBots {
        bot_order: Vec<BotId>,
        moved_bot_ids: Vec<BotId>,
        target_group_id: Option<Option<String>>,
    },
    SetBotTag {
        bot_id: BotId,
        tag: Option<String>,
    },
    SetInspectorWidth(f32),
    OpenWorkerSession(VibexSessionId),
    ReleaseManagedSession {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ResumeManagedSession {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    RefreshRuntimeCatalog,
    ToggleRuntimeModelFavorite {
        agent_id: AgentId,
        auth_source: RuntimeAuthSource,
        model_key: String,
    },
    OpenAgentAuthManagement(AgentId),

    SendDirectMessage {
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
        text: String,
        attachments: Vec<MessageAttachment>,
        desired_runtime: Option<SessionRuntimeSelection>,
    },
    StopDirectBot {
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
    },
    RequestDirectContextReset {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    CancelDirectContextReset {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ShowActionError {
        message: String,
    },
    StartFreshChat(BotId),
    SwitchHomeSession {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    RefreshHomeSessions(BotId),
    DismissFreshChatUndo(BotId),
    /// Loads the previous persisted timeline page for the active Direct Bot
    /// session when scrolling near the top or filling an unscrollable viewport.
    LoadOlderDirectTimeline {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    SendRoomMessage {
        room_id: String,
        text: String,
        attachments: Vec<MessageAttachment>,
    },
    StopRoom(String),
    /// Expands the loaded message window for a Multi-Bot Group Room so earlier
    /// persisted messages can be scrolled into view.
    LoadOlderRoomMessages {
        room_id: String,
    },

    PickComposerAttachments {
        scope_key: String,
    },
    RemoveComposerAttachment {
        scope_key: String,
        index: usize,
    },
    PreviewComposerAttachment {
        scope_key: String,
        index: usize,
    },
    PreviewAttachment(MessageAttachment),
    RestoreComposerAttachments {
        scope_key: String,
        attachments: Vec<MessageAttachment>,
    },
    SetComposerDraft {
        scope_key: String,
        text: String,
    },
    EnqueueComposerMessage {
        scope_key: String,
        text: String,
        attachments: Vec<MessageAttachment>,
    },
    SendQueuedMessageNow {
        scope_key: String,
        queue_id: u64,
    },
    RemoveQueuedMessage {
        scope_key: String,
        queue_id: u64,
    },
    DismissPredictedInput(String),
    ActivateInlineToken {
        kind: String,
        target: String,
        raw: String,
    },
    OpenExternalUrl(String),
    OpenPathExternal(String),

    /// Opens or focuses the Floating Bot Companion Pill for `bot_id` (starting
    /// a session or offering handover if another Bot holds the desktop lease).
    OpenLiveCoPilot {
        bot_id: BotId,
    },
    /// Starts a Live Co-Pilot session for `bot_id`, optionally forcing atomic
    /// handover from another active Bot.
    StartLiveCoPilot {
        bot_id: BotId,
        force_handover: bool,
    },
    /// Cleanly ends the active Live Co-Pilot session and archives its summary.
    StopLiveCoPilot,
    /// Persists updated per-Bot Live Co-Pilot configuration in desktop UI state.
    UpdateBotLiveConfig {
        bot_id: BotId,
        config: vibex_core::BotLiveCoPilotConfig,
    },
    /// Triggers a fresh host readiness & capability probe for Live Co-Pilot.
    RefreshBotLiveCapabilities,
    /// Opens the desktop Computer panel / action audit ledger window.
    OpenComputerPanel,
    /// Opens or focuses a modality inside the desktop `Bot Live Stage` pane.
    OpenBotStage {
        bot_id: BotId,
        modality: BotStageModality,
        target_id: Option<String>,
    },
    /// Collapses the desktop `Bot Live Stage` pane without stopping active device
    /// control sessions.
    CloseBotStage {
        bot_id: BotId,
    },
    /// Hands human-taken-over Browser or Phone control back to the Bot.
    HandBackBotDeviceControl {
        bot_id: BotId,
        modality: BotStageModality,
        target_id: String,
    },
    /// Pauses or resumes the active Bot Computer Use session.
    PauseBotComputer {
        bot_id: BotId,
        paused: bool,
    },
    /// Immediately triggers Computer Use emergency stop for the active Bot.
    EmergencyStopBotComputer {
        bot_id: BotId,
    },
    /// Releases the active Phone virtual-screen lease for `device_id`.
    ReleaseBotPhone {
        bot_id: BotId,
        device_id: String,
    },
    /// Closes one Embedded Browser tab inside the Bot Live Stage.
    CloseBotBrowserTab {
        bot_id: BotId,
        tab_id: String,
    },
    /// Toggles whether `Bot Live Stage` automatically opens on device control.
    SetBotAutoOpenLiveStage(bool),
    /// Opens the desktop Settings dialog directly to the Speech input page.
    OpenSpeechSettings,
    /// Starts or stops composer voice dictation for the given Bot/Room scope key.
    ToggleBotDictation {
        scope_key: String,
    },
    /// Finishes active Bot composer voice dictation, optionally auto-sending once transcribed.
    StopBotDictation {
        auto_send: bool,
    },
    /// Cancels active Bot composer voice dictation without transcribing.
    CancelBotDictation,
    /// Pre-warms the installed offline speech worker on mic hover.
    PrepareSpeechModel,

    CreateBot {
        name: String,
        description: String,
        custom_silhouette: Option<BotSilhouetteSpec>,
        tile_color: BotAvatarColor,
        reply_style: BotReplyStyle,
        autonomy_preset: BotAutonomyPreset,
        delegate_code_work: bool,
        allowed_project_ids: Vec<ProjectId>,
        remote_grants: Vec<BotCreateRemoteGrantDraft>,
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
    DismissOffer {
        bot_id: BotId,
        offer_id: String,
    },
    DismissNeedsYou {
        bot_id: BotId,
        item_id: BotItemId,
    },
    ReplyNeedsYouItem {
        bot_id: BotId,
        item_id: BotItemId,
        session_id: VibexSessionId,
        item_title: String,
        reply_text: String,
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
    LoadClosedItems(BotId),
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
        session_id: Option<VibexSessionId>,
        question: String,
    },
    ClearBtw {
        bot_id: Option<BotId>,
        session_id: Option<VibexSessionId>,
    },
    CollaborateWithBot {
        from_bot_id: BotId,
        to_bot_id: BotId,
        kind: BotPeerMessageKind,
        message: String,
    },
    ResolveElicitation {
        bot_id: BotId,
        request: ResolveElicitationRequest,
    },
    SubmitUiSurface {
        bot_id: BotId,
        request: SubmitUiSurfaceRequest,
    },
    DismissUiSurface {
        bot_id: BotId,
        request: DismissUiSurfaceRequest,
    },
    ActivateInlineUiSurface {
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
    },
    OpenUiSurfaceCanvas {
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
    },
    CloseUiSurfaceCanvas,
    CopyUiSurfaceHtml {
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
    },
    ExportUiSurfacePng {
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
    },
    OpenUiSurfaceExternal {
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
    },
    ToggleUiSurfacePin {
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
        pinned: bool,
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
    RunRoutineNow {
        bot_id: BotId,
        task_id: ScheduledTaskId,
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
    ToggleRemoteInstanceGrant {
        bot_id: BotId,
        instance_id: String,
        grant_kind: BotRemoteGrantKind,
        target_id: Option<String>,
        grant_id: Option<String>,
        allow_code_mutation: bool,
        grant: bool,
    },
    OpenRemoteDelegation {
        instance_id: String,
        remote_session_id: VibexSessionId,
    },
    ResolveRemoteApproval {
        bot_id: BotId,
        local_approval_id: String,
        response: PermissionResponseKind,
    },
    /// Opens the compact 1-step `Bot 互联` (`Bot Link`) pairing dialog.
    OpenColleagueLinkDialog,
    /// Closes the `Bot 互联` pairing dialog.
    CloseColleagueLinkDialog,
    /// Scans the office LAN via mDNS for colleagues advertising pairing.
    RefreshLanNearbyColleagues,
    /// Generates a fresh 10-minute `PeerBotOnly` colleague pairing link.
    GenerateColleagueInvite,
    /// Selects which configured remote method to use for the Bot Link invite.
    SelectColleagueInviteMethod {
        method: BotLinkRemoteMethod,
    },
    /// Pairs with a peer using their pairing code/link and assigns the
    /// selected default `BotPeerLinkPreset`.
    ConnectColleagueByCode {
        code: String,
        default_preset: BotPeerLinkPreset,
    },
    /// Initiates a one-click LAN Bot Link handshake directly with a discovered
    /// peer on the local network (displaying a 6-digit verification code until
    /// the peer owner approves).
    ConnectLanPeer {
        display_name: String,
        direct_origin: String,
        zero_config: bool,
        server_id: Option<String>,
        server_identity_public_key: Option<String>,
        default_preset: BotPeerLinkPreset,
    },
    /// Approves or rejects an incoming LAN Bot Link request waiting on the
    /// local `PeerBotOnly` pairing window.
    DecideIncomingLanLink {
        request_id: String,
        approve: bool,
    },
    /// Disconnects and revokes a linked colleague instance.
    DisconnectColleague {
        instance_id: String,
    },
    /// Opens a dedicated human-to-peer-Bot direct chat session.
    OpenPeerBotChat {
        instance_id: String,
        bot_id: BotId,
    },
    /// Sends a direct human question to a linked remote Bot.
    SendPeerDirectMessage {
        instance_id: String,
        bot_id: BotId,
        remote_bot_name: String,
        text: String,
    },
    /// Clears local direct human-to-peer-Bot chat history for one remote Bot.
    ClearPeerDirectChat {
        instance_id: String,
        bot_id: BotId,
    },
    /// Revokes an inbound one-way `PeerBotOnly` device grant.
    RevokeInboundPeerLink {
        device_id: DeviceId,
    },
    /// Updates one Bot's default 4-tier colleague link preset.
    SetBotPeerLinkPreset {
        bot_id: BotId,
        preset: BotPeerLinkPreset,
    },
    /// Upserts a per-colleague preset or readable-project override for a Bot.
    SetBotPeerLinkOverride {
        bot_id: BotId,
        instance_id: String,
        preset: BotPeerLinkPreset,
        allowed_project_ids: Option<Vec<ProjectId>>,
    },
    /// Removes a per-colleague override so the Bot falls back to its default preset.
    RemoveBotPeerLinkOverride {
        bot_id: BotId,
        instance_id: String,
    },
    /// Resolves a colleague `Needs you` decision card (send reply, keep internal,
    /// approve consensus, claim handoff, or decline).
    ResolvePeerInboundCollaboration {
        bot_id: BotId,
        collaboration_id: String,
        action: ResolvePeerInboundAction,
    },
    /// Approves or rejects a converged consensus proposal on the initiator side.
    ApproveOutboundPeerConsensus {
        bot_id: BotId,
        delegation_id: String,
        approved: bool,
    },
    /// Cancels an active or offline-queued outbound colleague collaboration.
    CancelPeerCollaboration {
        bot_id: BotId,
        delegation_id: String,
    },
    /// Promotes a 1:1 colleague collaboration into a Host-anchored `BotRoom`.
    PromotePeerCollaborationToRoom {
        bot_id: BotId,
        delegation_id: String,
        title: Option<String>,
    },
    /// Creates or updates a Host-anchored shared checklist item inside a Room.
    UpsertBotRoomSharedItem {
        room_id: String,
        request: UpsertBotRoomSharedItemRequest,
    },
    /// Deletes a shared checklist item inside a Room.
    DeleteBotRoomSharedItem {
        room_id: String,
        item_id: String,
    },
    /// Opens the 1-step Connect (or Reconnect) Cloud Assistant dialog.
    OpenCloudAssistantDialog {
        reconnect_account_id: Option<vibex_core::CloudAssistantAccountId>,
        connector_id: Option<vibex_core::CloudAssistantConnectorId>,
    },
    /// Switches the active connector inside the open Connect dialog.
    SelectCloudAssistantConnector(vibex_core::CloudAssistantConnectorId),
    /// Jumps from Bot Space to Config Center → Plugins (either Connector
    /// Marketplace discovery or a specific installed connector plugin detail).
    OpenPluginsConnectors {
        plugin_id: Option<String>,
    },
    /// Launches host-managed OAuth sign-in for a plugin-contributed Cloud
    /// Assistant connector directly from the Connect dialog.
    StartPluginOAuthForConnector {
        plugin_id: String,
    },
    /// Closes the Connect / Reconnect Cloud Assistant dialog.
    CloseCloudAssistantDialog,
    /// Connects a third-party Cloud Assistant account (e.g. Manus API key).
    ConnectCloudAssistant(vibex_core::CloudAssistantConnectRequest),
    /// Refreshes credentials for an existing Cloud Assistant account.
    ReconnectCloudAssistant(vibex_core::CloudAssistantReconnectRequest),
    /// Disconnects a Cloud Assistant locally without deleting remote history.
    DisconnectCloudAssistant {
        account_id: vibex_core::CloudAssistantAccountId,
    },
    /// Updates display name, accent color, proactive alerts, or pause state.
    UpdateCloudAssistantAccount(vibex_core::CloudAssistantAccountUpdateRequest),
    /// Refreshes the remote conversation list for a Cloud Assistant account.
    RefreshCloudAssistantConversations {
        account_id: vibex_core::CloudAssistantAccountId,
    },
    /// Opens a remote conversation as a local `CloudMirror` session.
    OpenCloudAssistantConversation(vibex_core::CloudAssistantOpenConversationRequest),
    /// Resets sync backoff and immediately syncs a Cloud Assistant account.
    RetryCloudAssistantSync {
        account_id: vibex_core::CloudAssistantAccountId,
    },
    /// Requests cancellation of the active remote turn when supported.
    CancelCloudAssistantTurn {
        account_id: vibex_core::CloudAssistantAccountId,
        session_id: Option<VibexSessionId>,
    },
    /// Resolves a pending Cloud Assistant approval ticket in `Needs you`.
    ResolveCloudAssistantApproval(vibex_core::CloudAssistantResolveApprovalRequest),
    /// Confirms, edits-and-sends, or declines an outbound handoff in `Needs you`.
    ResolveCloudAssistantHandoffConsent(vibex_core::CloudAssistantResolveHandoffConsentRequest),
    /// Cancels an active local-Bot -> Cloud Assistant handoff.
    CancelCloudAssistantHandoff {
        handoff_id: String,
    },
    /// Updates or revokes a per-(local_bot, cloud_account) delegation grant.
    UpdateCloudAssistantHandoffGrant(vibex_core::CloudAssistantHandoffGrantRequest),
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
        member_refs: Option<Vec<QualifiedBotRef>>,
        lead_bot_id: Option<BotId>,
        reply_mode: Option<BotRoomReplyMode>,
    },
    UpdateRoom {
        room_id: String,
        title: Option<String>,
        lead_bot_id: Option<BotId>,
        sticky_bot_id: Option<Option<BotId>>,
        member_bot_ids: Option<Vec<BotId>>,
        member_refs: Option<Vec<QualifiedBotRef>>,
        reply_mode: Option<BotRoomReplyMode>,
    },
    DeleteRoom(String),

    OpenIdleReview,
    CloseIdleReview,
    ArchiveIdleBots(Vec<BotId>),
    CopyText(String),
    ClearNotice,
    /// Pops a Direct Bot conversation out into a standalone floating window.
    PopOutBotDirect {
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
    },
    /// Pops a Multi-Bot Group Room out into a standalone floating window.
    PopOutBotRoom {
        room_id: String,
    },
    /// Pops a Peer-linked external Bot chat out into a standalone floating window.
    PopOutPeerBot {
        instance_id: String,
        bot_id: BotId,
    },
}

/// Identifies which embedded Bot Space root should dismiss transient overlays
/// (such as floating context menus or filter popovers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayDismissScope {
    Sidebar,
    Main,
    All,
}

/// Target item displayed inside the cross-root Sidebar Hover Summary Card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarHoverTarget {
    Bot(BotId),
    Room(String),
}

/// Hover preview payload emitted from `BotSidebarRoot` and rendered unclipped
/// along the left edge of `BotMainRoot`.
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarHoverPreview {
    pub target: SidebarHoverTarget,
    pub anchor_y_px: f32,
}

/// Destination inside the Direct Bot Right Inspector requested via cross-panel
/// deep links (e.g. clicking "View" on a Needs-you item in the Hover Summary Card
/// or in the Group Room collaboration activity board).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevealInspectorTarget {
    Activity,
    Item(BotItemId),
    SettingsRoot,
    Settings(crate::inspector::BotSettingsPage),
}

/// Cross-root request instructing `BotMainRoot` to open the Right Inspector
/// and focus a specific section/item once `bot_id` is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevealInspectorRequest {
    pub bot_id: BotId,
    pub target: RevealInspectorTarget,
}

/// Request instructing `BotMainRoot` to prefill (and focus) the Direct Chat
/// composer with a starter prompt (e.g. "Schedule in chat").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefillComposerRequest {
    pub bot_id: BotId,
    pub draft: String,
}

/// Shared handle placed into `nsh_engine::EngineContext` so [`crate::BotSidebarRoot`]
/// and [`crate::BotMainRoot`] can both stream live snapshots from the GPUI host
/// and dispatch typed commands back.
pub struct BotSpaceBridge {
    latest: Mutex<Arc<BotSpaceSnapshot>>,
    snapshot_subs: Mutex<Vec<UnboundedSender<Arc<BotSpaceSnapshot>>>>,
    dismiss_subs: Mutex<Vec<UnboundedSender<OverlayDismissScope>>>,
    sidebar_hover_subs: Mutex<Vec<UnboundedSender<Option<SidebarHoverPreview>>>>,
    reveal_inspector_subs: Mutex<Vec<UnboundedSender<RevealInspectorRequest>>>,
    prefill_composer_subs: Mutex<Vec<UnboundedSender<PrefillComposerRequest>>>,
    animation_pause_subs: Mutex<Vec<UnboundedSender<bool>>>,
    active_bubble_selection: Mutex<Option<(String, String)>>,
    command_tx: UnboundedSender<BotSpaceCommand>,
    animations_paused: AtomicBool,
    reduced_motion: AtomicBool,
    sidebar_origin_y_bits: AtomicU32,
    main_origin_y_bits: AtomicU32,
}

impl BotSpaceBridge {
    /// Creates a new bridge and returns `(bridge_for_nsh, command_rx_for_gpui)`.
    pub fn new(
        initial: impl Into<Arc<BotSpaceSnapshot>>,
    ) -> (Arc<Self>, UnboundedReceiver<BotSpaceCommand>) {
        let initial = initial.into();
        let initial_reduced_motion = initial.appearance.reduced_motion;
        let (command_tx, command_rx) = mpsc::unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            snapshot_subs: Mutex::new(Vec::new()),
            dismiss_subs: Mutex::new(Vec::new()),
            sidebar_hover_subs: Mutex::new(Vec::new()),
            reveal_inspector_subs: Mutex::new(Vec::new()),
            prefill_composer_subs: Mutex::new(Vec::new()),
            animation_pause_subs: Mutex::new(Vec::new()),
            active_bubble_selection: Mutex::new(None),
            command_tx,
            animations_paused: AtomicBool::new(false),
            reduced_motion: AtomicBool::new(initial_reduced_motion),
            sidebar_origin_y_bits: AtomicU32::new(0.0_f32.to_bits()),
            main_origin_y_bits: AtomicU32::new(0.0_f32.to_bits()),
        });
        (bridge, command_rx)
    }

    fn notify_animation_pause_subs(&self) {
        let paused = self.animations_paused() || self.reduced_motion();
        self.animation_pause_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(paused).is_ok());
    }

    /// Signals whether NSH avatar animation timers should pause (e.g. when the
    /// host window is inactive or Bot mode is hidden).
    pub fn set_animations_paused(&self, paused: bool) {
        if self.animations_paused.swap(paused, Ordering::Relaxed) != paused {
            self.notify_animation_pause_subs();
        }
    }

    /// Returns whether NSH avatar animation timers are currently paused.
    pub fn animations_paused(&self) -> bool {
        self.animations_paused.load(Ordering::Relaxed)
    }

    /// Signals whether the user enabled Reduced Motion in Vibex Appearance settings.
    pub fn set_reduced_motion(&self, reduced: bool) {
        if self.reduced_motion.swap(reduced, Ordering::Relaxed) != reduced {
            self.notify_animation_pause_subs();
        }
    }

    /// Returns whether Vibex Reduced Motion is currently enabled.
    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion.load(Ordering::Relaxed)
    }

    /// Subscribes an NSH animation ticker to pause/resume transitions so paused
    /// Bot views can sleep with zero polling timers until resumed.
    pub fn subscribe_animation_pause(&self) -> UnboundedReceiver<bool> {
        let (tx, rx) = mpsc::unbounded();
        self.animation_pause_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    /// Called by the GPUI host whenever Bot Space state changes.
    pub fn push_snapshot(&self, snapshot: impl Into<Arc<BotSpaceSnapshot>>) {
        let snapshot = snapshot.into();
        self.set_reduced_motion(snapshot.appearance.reduced_motion);
        *self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::clone(&snapshot);
        self.snapshot_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(Arc::clone(&snapshot)).is_ok());
    }

    /// Updates a per-scope composer draft in the latest cached snapshot without
    /// broadcasting a full snapshot push to NSH subscribers (avoiding input
    /// re-renders and cursor jumps while typing).
    pub fn update_latest_composer_draft(&self, scope_key: &str, text: &str) {
        let mut guard = self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let unchanged = if text.is_empty() {
            !guard.composer_drafts.contains_key(scope_key)
        } else {
            guard.composer_drafts.get(scope_key).map(String::as_str) == Some(text)
        };
        if unchanged {
            return;
        }
        let snap = Arc::make_mut(&mut *guard);
        if text.is_empty() {
            snap.composer_drafts.remove(scope_key);
        } else {
            snap.composer_drafts
                .insert(scope_key.to_string(), text.to_string());
        }
    }

    /// Records or clears the active text selection inside a chat bubble.
    /// Clearing only removes the stored selection when `bubble_key` matches the
    /// currently recorded bubble so clearing another bubble does not erase a
    /// live selection elsewhere.
    pub fn set_active_bubble_selection(&self, bubble_key: &str, text: &str) {
        let mut guard = self
            .active_bubble_selection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if text.is_empty() {
            if guard
                .as_ref()
                .is_some_and(|(active_key, _)| active_key == bubble_key)
            {
                *guard = None;
            }
        } else {
            *guard = Some((bubble_key.to_string(), text.to_string()));
        }
    }

    /// Returns the currently selected non-empty text inside a chat bubble, if any.
    pub fn active_bubble_selection(&self) -> Option<String> {
        self.active_bubble_selection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|(_, text)| text.clone())
            .filter(|text| !text.is_empty())
    }

    /// Clears any recorded chat bubble selection (e.g. on stage switch).
    pub fn clear_active_bubble_selection(&self) {
        *self
            .active_bubble_selection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// Returns the most recent snapshot for immediate first-frame mount.
    pub fn latest_snapshot(&self) -> Arc<BotSpaceSnapshot> {
        Arc::clone(
            &self
                .latest
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// Subscribes an NSH root view to subsequent snapshot updates.
    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<Arc<BotSpaceSnapshot>> {
        let (tx, rx) = mpsc::unbounded();
        self.snapshot_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    /// Notifies sibling NSH root views to close open context menus or popovers.
    pub fn dismiss_overlays(&self, scope: OverlayDismissScope) {
        self.dismiss_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(scope).is_ok());
    }

    /// Subscribes an NSH root view to cross-root overlay dismissal notifications.
    pub fn subscribe_dismiss_overlays(&self) -> UnboundedReceiver<OverlayDismissScope> {
        let (tx, rx) = mpsc::unbounded();
        self.dismiss_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    /// Records the desktop window-space top Y coordinate of `BotSidebarRoot` so
    /// cross-root overlays in `BotMainRoot` align vertically with sidebar rows.
    pub fn set_sidebar_origin_y_px(&self, y_px: f32) {
        if y_px.is_finite() {
            self.sidebar_origin_y_bits
                .store(y_px.to_bits(), Ordering::Relaxed);
        }
    }

    /// Records the desktop window-space top Y coordinate of `BotMainRoot`.
    pub fn set_main_origin_y_px(&self, y_px: f32) {
        if y_px.is_finite() {
            self.main_origin_y_bits
                .store(y_px.to_bits(), Ordering::Relaxed);
        }
    }

    /// Returns `sidebar_top_y - main_top_y` in logical pixels so a Y coordinate
    /// inside `BotSidebarRoot` translates directly into `BotMainRoot`'s frame.
    pub fn sidebar_to_main_y_offset_px(&self) -> f32 {
        let sidebar_y = f32::from_bits(self.sidebar_origin_y_bits.load(Ordering::Relaxed));
        let main_y = f32::from_bits(self.main_origin_y_bits.load(Ordering::Relaxed));
        sidebar_y - main_y
    }

    /// Publishes or clears the active Sidebar Hover Summary Card preview across
    /// NSH roots (`BotSidebarRoot` -> `BotMainRoot`) without full snapshot churn.
    pub fn set_sidebar_hover_preview(&self, preview: Option<SidebarHoverPreview>) {
        self.sidebar_hover_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(preview.clone()).is_ok());
    }

    /// Subscribes `BotMainRoot` to lightweight Sidebar Hover Summary Card updates.
    pub fn subscribe_sidebar_hover_preview(
        &self,
    ) -> UnboundedReceiver<Option<SidebarHoverPreview>> {
        let (tx, rx) = mpsc::unbounded();
        self.sidebar_hover_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    /// Requests `BotMainRoot` to open the Right Inspector and reveal a target
    /// section/item once `req.bot_id` is selected.
    pub fn reveal_inspector(&self, req: RevealInspectorRequest) {
        self.reveal_inspector_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(req.clone()).is_ok());
    }

    /// Subscribes `BotMainRoot` to cross-panel inspector reveal requests.
    pub fn subscribe_reveal_inspector(&self) -> UnboundedReceiver<RevealInspectorRequest> {
        let (tx, rx) = mpsc::unbounded();
        self.reveal_inspector_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    /// Requests `BotMainRoot` to prefill the active Direct Chat composer draft.
    pub fn prefill_composer(&self, req: PrefillComposerRequest) {
        self.prefill_composer_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(req.clone()).is_ok());
    }

    /// Subscribes `BotMainRoot` to composer draft prefill requests.
    pub fn subscribe_prefill_composer(&self) -> UnboundedReceiver<PrefillComposerRequest> {
        let (tx, rx) = mpsc::unbounded();
        self.prefill_composer_subs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    /// Called by NSH components to send a command back to the GPUI host.
    pub fn send(&self, cmd: BotSpaceCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_scales_interface_and_code_fonts_without_double_scaling() {
        let def = BotSpaceAppearance::default();
        assert!((def.ui_scale() - 1.0).abs() < 1e-4);
        assert!((def.font_scale() - 1.0).abs() < 1e-4);
        assert!((def.ui_font_scale() - 1.0).abs() < 1e-4);
        assert!((def.code_font_base_px() - 13.0).abs() < 1e-4);
        assert!((def.code_font_base_px() * def.ui_scale() * def.font_scale() - 13.0).abs() < 1e-4);

        // Changing interface font size scales UI text without altering rendered code font size.
        let bigger_ui = BotSpaceAppearance {
            interface_font_size_px: 18,
            code_font_size_px: 13,
            window_scale_percent: 100,
            ..Default::default()
        };
        assert!((bigger_ui.ui_scale() - 1.0).abs() < 1e-4);
        assert!((bigger_ui.font_scale() - (18.0 / 14.0)).abs() < 1e-4);
        assert!((bigger_ui.ui_font_scale() - (18.0 / 14.0)).abs() < 1e-4);
        assert!(
            (bigger_ui.code_font_base_px() * bigger_ui.ui_scale() * bigger_ui.font_scale() - 13.0)
                .abs()
                < 1e-3
        );

        // Window zoom scales both interface and code font sizes linearly via `ui_scale`.
        let zoomed = BotSpaceAppearance {
            interface_font_size_px: 16,
            code_font_size_px: 15,
            window_scale_percent: 125,
            ..Default::default()
        };
        assert!((zoomed.ui_scale() - 1.25).abs() < 1e-4);
        assert!((zoomed.font_scale() - (16.0 / 14.0)).abs() < 1e-4);
        assert!((zoomed.ui_font_scale() - ((16.0 / 14.0) * 1.25)).abs() < 1e-4);
        assert!(
            (zoomed.code_font_base_px() * zoomed.ui_scale() * zoomed.font_scale() - (15.0 * 1.25))
                .abs()
                < 1e-3
        );
    }

    #[test]
    fn appearance_content_and_bubble_widths_adapt_to_width_mode() {
        let def = BotSpaceAppearance::default();
        assert_eq!(def.resolved_content_max_width(), Some(760.0));
        assert_eq!(def.bot_bubble_max_width(), Some(620.0));
        assert_eq!(def.user_bubble_max_width(), Some(530.0));

        let standard = BotSpaceAppearance {
            content_max_width_px: Some(1024.0),
            ..Default::default()
        };
        assert_eq!(standard.resolved_content_max_width(), Some(1024.0));
        assert_eq!(standard.bot_bubble_max_width(), Some(884.0));
        assert_eq!(standard.user_bubble_max_width(), Some(794.0));

        let full = BotSpaceAppearance {
            content_max_width_px: None,
            ..Default::default()
        };
        assert_eq!(full.resolved_content_max_width(), None);
        assert_eq!(full.bot_bubble_max_width(), None);
        assert_eq!(full.user_bubble_max_width(), None);
    }

    #[test]
    fn bridge_syncs_reduced_motion_from_snapshot_and_setter() {
        let mut initial = BotSpaceSnapshot::default();
        initial.appearance.reduced_motion = true;
        let (bridge, _rx) = BotSpaceBridge::new(initial);
        assert!(bridge.reduced_motion());

        let mut next = BotSpaceSnapshot::default();
        next.appearance.reduced_motion = false;
        bridge.push_snapshot(next);
        assert!(!bridge.reduced_motion());

        bridge.set_reduced_motion(true);
        assert!(bridge.reduced_motion());
    }

    #[test]
    fn bridge_tracks_active_bubble_selection_and_per_scope_drafts() {
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        assert_eq!(bridge.active_bubble_selection(), None);

        bridge.set_active_bubble_selection("bubble-1", "hello world");
        assert_eq!(
            bridge.active_bubble_selection().as_deref(),
            Some("hello world")
        );
        // Clearing an unrelated bubble does not erase the active bubble's selection.
        bridge.set_active_bubble_selection("bubble-2", "");
        assert_eq!(
            bridge.active_bubble_selection().as_deref(),
            Some("hello world")
        );
        // Clearing the active bubble clears it.
        bridge.set_active_bubble_selection("bubble-1", "");
        assert_eq!(bridge.active_bubble_selection(), None);

        bridge.set_active_bubble_selection("bubble-3", "room text");
        bridge.clear_active_bubble_selection();
        assert_eq!(bridge.active_bubble_selection(), None);

        bridge.update_latest_composer_draft("bot:a", "draft for a");
        bridge.update_latest_composer_draft("room:r1", "draft for room");
        let snap = bridge.latest_snapshot();
        assert_eq!(snap.composer_draft_for("bot:a"), "draft for a");
        assert_eq!(snap.composer_draft_for("room:r1"), "draft for room");
        assert_eq!(snap.composer_draft_for("bot:b"), "");

        bridge.update_latest_composer_draft("bot:a", "");
        assert_eq!(bridge.latest_snapshot().composer_draft_for("bot:a"), "");
    }

    #[test]
    fn clamp_bot_inspector_width_respects_bounds_and_chat_pane_minimum() {
        assert_eq!(
            clamp_bot_inspector_width(200.0, 1200.0),
            MIN_BOT_INSPECTOR_WIDTH
        );
        assert_eq!(
            clamp_bot_inspector_width(800.0, 1200.0),
            MAX_BOT_INSPECTOR_WIDTH
        );
        assert_eq!(clamp_bot_inspector_width(420.0, 1200.0), 420.0);
        // Narrow stage (760px) preserves at least 360px for the chat pane -> max 400px inspector.
        assert_eq!(clamp_bot_inspector_width(500.0, 760.0), 400.0);
        // Very narrow stage falls back to minimum inspector width rather than panicking.
        assert_eq!(
            clamp_bot_inspector_width(500.0, 500.0),
            MIN_BOT_INSPECTOR_WIDTH
        );
        // Non-finite desired width falls back to default.
        assert_eq!(
            clamp_bot_inspector_width(f32::NAN, 1200.0),
            DEFAULT_BOT_INSPECTOR_WIDTH
        );
    }

    #[test]
    fn bot_session_scope_keys_and_topic_generating_state_are_isolated() {
        let bot_id = BotId::parse("bot_alpha").unwrap();
        let main_sid = VibexSessionId::parse("session_main").unwrap();
        let topic_sid = VibexSessionId::parse("session_topic").unwrap();

        let scoped = BotSpaceSnapshot::bot_session_scope_key(&bot_id, &topic_sid);
        assert_eq!(scoped, "bot:bot_alpha:session:session_topic");
        assert_eq!(
            BotSpaceSnapshot::parse_bot_scope_key(&scoped),
            Some((bot_id.clone(), Some(topic_sid.clone())))
        );
        assert_eq!(
            BotSpaceSnapshot::parse_bot_scope_key(&BotSpaceSnapshot::bot_scope_key(&bot_id)),
            Some((bot_id.clone(), None))
        );
        assert_eq!(BotSpaceSnapshot::parse_bot_scope_key("room:r1"), None);

        let mut snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Bot(bot_id.clone()),
            ..Default::default()
        };
        snap.selected_session_by_bot
            .insert(bot_id.clone(), topic_sid.clone());
        snap.sending_session_ids.push(main_sid.clone());
        snap.bot_topics.insert(
            bot_id.clone(),
            vec![
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: main_sid.clone(),
                    title: "Main".to_string(),
                    is_home: true,
                    message_count: 2,
                    preview: None,
                    updated_at_ms: 200,
                    created_at_ms: 100,
                    state: AgentSessionState::Running,
                    unread_count: 1,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: topic_sid.clone(),
                    title: "PR Review".to_string(),
                    is_home: false,
                    message_count: 1,
                    preview: None,
                    updated_at_ms: 300,
                    created_at_ms: 150,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: Some(9_999),
                },
            ],
        );

        assert_eq!(snap.active_session_id_for(&bot_id), Some(topic_sid.clone()));
        assert_eq!(snap.direct_scope_key_for(&bot_id), scoped);
        assert_eq!(
            snap.pending_context_reset_at_ms_for(&bot_id, Some(&topic_sid)),
            Some(9_999)
        );
        assert_eq!(
            snap.pending_context_reset_at_ms_for(&bot_id, Some(&main_sid)),
            None
        );

        let dummy_status = BotStatusSnapshot {
            bot: vibex_core::BotRecord {
                id: bot_id.clone(),
                slug: "alpha".to_string(),
                name: "Alpha".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
                template_id: None,
                avatar: BotAvatar::default(),
                reply_style: BotReplyStyle::default(),
                soul: String::new(),
                soul_sha256: String::new(),
                paused: false,
                first_look_completed: true,
                default_runtime: None,
                autonomy_preset: BotAutonomyPreset::default(),
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: vibex_core::SessionToolSettings::default(),
                execution_policy: vibex_core::BotExecutionPolicy::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: WorkspaceId::new(),
                home_session_id: Some(main_sid.clone()),
                accepted_offers: Vec::new(),
                memory_config: vibex_core::BotMemoryConfig::default(),
                look_around: vibex_core::BotLookAroundConfig::default(),
                peer_link_preset: Default::default(),
                created_at_ms: 100,
                updated_at_ms: 200,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Working,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
        };

        assert!(snap.is_direct_session_generating(&bot_id, Some(&main_sid), &dummy_status));
        assert!(snap.is_direct_session_busy_for_reset(&bot_id, Some(&main_sid), &dummy_status));
        assert!(!snap.is_direct_session_generating(&bot_id, Some(&topic_sid), &dummy_status));
        assert!(!snap.is_direct_session_busy_for_reset(&bot_id, Some(&topic_sid), &dummy_status));
        assert!(!snap.is_direct_bot_generating(&bot_id, &dummy_status));

        // NeedsInput must also block /reset even when not actively streaming.
        snap.bot_topics.get_mut(&bot_id).unwrap()[1].state = AgentSessionState::NeedsInput;
        assert!(snap.is_direct_session_busy_for_reset(&bot_id, Some(&topic_sid), &dummy_status));
    }

    #[test]
    fn animation_pause_subscription_notifies_on_state_changes() {
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mut pause_rx = bridge.subscribe_animation_pause();

        bridge.set_animations_paused(false);
        assert!(pause_rx.try_recv().is_err());

        bridge.set_animations_paused(true);
        assert_eq!(pause_rx.try_recv().ok(), Some(true));

        bridge.set_animations_paused(true);
        assert!(pause_rx.try_recv().is_err());

        bridge.set_reduced_motion(true);
        assert_eq!(pause_rx.try_recv().ok(), Some(true));

        bridge.set_animations_paused(false);
        assert_eq!(pause_rx.try_recv().ok(), Some(true));

        bridge.set_reduced_motion(false);
        assert_eq!(pause_rx.try_recv().ok(), Some(false));
    }

    #[test]
    fn inspector_projection_ignores_streaming_deltas() {
        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let mut snap = BotSpaceSnapshot {
            revision: 1,
            ..Default::default()
        };

        let base_proj = snap.inspector_projection();

        // Simulate streaming deltas, revision bumps, typing activity, and inline offers.
        snap.revision = 99;
        snap.direct_session_running = Some(true);
        snap.bot_previews
            .insert(bot_id.clone(), "streaming chunk...".to_string());
        snap.bot_last_activity_ms.insert(bot_id.clone(), 123_456);
        snap.direct_timeline.push(vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: sid.clone(),
            sequence: 1,
            timestamp_ms: 1000,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::AgentMessageDelta,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Summary,
            payload: vibex_core::TimelinePayload::AgentMessageDelta(
                vibex_core::AgentMessageDeltaPayload {
                    text_delta: "hello world".to_string(),
                    chunk_index: 0,
                    phase: Some(vibex_core::AgentMessagePhase::FinalAnswer),
                },
            ),
        });
        snap.direct_offers.push(BotOfferCard {
            offer_id: "offer-1".to_string(),
            kind: "forge_default_branch_ci_fix".to_string(),
            title: "Investigate CI".to_string(),
            description: "Run #42 failed".to_string(),
            action_label: "Investigate".to_string(),
            payload: serde_json::json!({}),
            accepted: false,
            dismissed: false,
            created_at_ms: 1000,
            session_id: Some(sid),
        });

        assert_eq!(
            snap.inspector_projection(),
            base_proj,
            "streaming-volatile fields must not dirty the inspector projection"
        );

        // Inspector-relevant changes (e.g. opening a file preview) must still update the projection.
        snap.file_preview = Some(BotFilePreviewSnapshot {
            name: "README.md".to_string(),
            path: "README.md".to_string(),
            content: "# Hello".to_string(),
            truncated: false,
        });
        assert_ne!(snap.inspector_projection(), base_proj);
    }

    #[test]
    fn bridge_recovers_snapshots_and_subscriptions_after_mutex_poisoning() {
        fn poison<T>(mutex: &Mutex<T>) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _guard = mutex.lock().unwrap();
                panic!("poison bridge mutex");
            }));
            assert!(mutex.is_poisoned());
        }

        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        poison(&bridge.latest);
        poison(&bridge.snapshot_subs);
        poison(&bridge.dismiss_subs);
        poison(&bridge.sidebar_hover_subs);
        poison(&bridge.reveal_inspector_subs);
        poison(&bridge.prefill_composer_subs);
        poison(&bridge.animation_pause_subs);
        poison(&bridge.active_bubble_selection);

        let mut snap_rx = bridge.subscribe_snapshots();
        let mut dismiss_rx = bridge.subscribe_dismiss_overlays();
        let mut hover_rx = bridge.subscribe_sidebar_hover_preview();
        let mut reveal_rx = bridge.subscribe_reveal_inspector();
        let mut prefill_rx = bridge.subscribe_prefill_composer();
        let mut pause_rx = bridge.subscribe_animation_pause();

        let next = BotSpaceSnapshot {
            revision: 42,
            ..Default::default()
        };
        bridge.push_snapshot(next.clone());
        assert_eq!(bridge.latest_snapshot().revision, 42);
        assert_eq!(snap_rx.try_recv().ok().map(|s| s.revision), Some(42));

        bridge.update_latest_composer_draft("bot:a", "draft");
        assert_eq!(
            bridge.latest_snapshot().composer_draft_for("bot:a"),
            "draft"
        );

        bridge.set_active_bubble_selection("b1", "selected");
        assert_eq!(
            bridge.active_bubble_selection().as_deref(),
            Some("selected")
        );
        bridge.clear_active_bubble_selection();
        assert_eq!(bridge.active_bubble_selection(), None);

        bridge.dismiss_overlays(OverlayDismissScope::All);
        assert_eq!(dismiss_rx.try_recv().ok(), Some(OverlayDismissScope::All));

        let bot_id = BotId::parse("bot_poison").unwrap();
        let hover = Some(SidebarHoverPreview {
            target: SidebarHoverTarget::Bot(bot_id.clone()),
            anchor_y_px: 12.0,
        });
        bridge.set_sidebar_hover_preview(hover.clone());
        assert_eq!(hover_rx.try_recv().ok(), Some(hover));

        let reveal = RevealInspectorRequest {
            bot_id: bot_id.clone(),
            target: RevealInspectorTarget::Activity,
        };
        bridge.reveal_inspector(reveal.clone());
        assert_eq!(reveal_rx.try_recv().ok(), Some(reveal));

        let prefill = PrefillComposerRequest {
            bot_id,
            draft: "hello".to_string(),
        };
        bridge.prefill_composer(prefill.clone());
        assert_eq!(prefill_rx.try_recv().ok(), Some(prefill));

        bridge.set_animations_paused(true);
        assert_eq!(pause_rx.try_recv().ok(), Some(true));
    }

    #[test]
    fn sidebar_body_projection_ignores_chat_stream_and_composer_churn() {
        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let mut snap = BotSpaceSnapshot {
            revision: 1,
            ..Default::default()
        };

        let base_proj = snap.sidebar_body_projection();

        // High-frequency chat stream, composer, and inspector updates must NOT dirty the sidebar body projection.
        snap.revision = 100;
        snap.direct_session_running = Some(true);
        snap.direct_timeline.push(vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: sid.clone(),
            sequence: 1,
            timestamp_ms: 1_000,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::AgentMessageDelta,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Summary,
            payload: vibex_core::TimelinePayload::AgentMessageDelta(
                vibex_core::AgentMessageDeltaPayload {
                    text_delta: "streaming chunk".to_string(),
                    chunk_index: 0,
                    phase: Some(vibex_core::AgentMessagePhase::FinalAnswer),
                },
            ),
        });
        snap.composer_drafts
            .insert(format!("bot:{}", bot_id.as_str()), "typing...".to_string());
        snap.room_streaming_replies.push(BotRoomStreamingReply {
            room_id: "room-1".to_string(),
            bot_id: bot_id.clone(),
            sender_label: "Alpha".to_string(),
            text: "reply chunk".to_string(),
        });
        snap.direct_offers.push(BotOfferCard {
            offer_id: "offer-sb".to_string(),
            kind: "forge_default_branch_ci_fix".to_string(),
            title: "Fix CI".to_string(),
            description: "Run failed".to_string(),
            action_label: "Fix".to_string(),
            payload: serde_json::json!({}),
            accepted: false,
            dismissed: false,
            created_at_ms: 1_000,
            session_id: Some(sid.clone()),
        });
        snap.file_preview = Some(BotFilePreviewSnapshot {
            name: "README.md".to_string(),
            path: "README.md".to_string(),
            content: "# hi".to_string(),
            truncated: false,
        });

        assert_eq!(
            snap.sidebar_body_projection(),
            base_proj,
            "chat timeline deltas, composer drafts, room streaming chunks, and inspector updates must not invalidate sidebar_body_projection"
        );

        // Sidebar-visible updates (e.g. preview text, pinned keys, or target switch) MUST dirty the projection.
        snap.bot_previews
            .insert(bot_id.clone(), "Finished check".to_string());
        let after_preview = snap.sidebar_body_projection();
        assert_ne!(after_preview, base_proj);

        snap.pinned_keys.push(format!("bot:{}", bot_id.as_str()));
        let after_pin = snap.sidebar_body_projection();
        assert_ne!(after_pin, after_preview);

        snap.sending_session_ids.push(sid);
        assert_ne!(snap.sidebar_body_projection(), after_pin);
    }

    #[test]
    fn bridge_shares_arc_snapshot_across_latest_and_subscribers_with_cow_drafts() {
        let mut initial = BotSpaceSnapshot {
            revision: 1,
            runtime_catalog: Some(Arc::new(SessionRuntimeOptionCatalog {
                revision: 7,
                agents: Vec::new(),
                auth_sources: Vec::new(),
                options: Vec::new(),
            })),
            ..Default::default()
        };
        initial.projects.push(BotProjectChoice {
            id: ProjectId::new(),
            name: "vibex".into(),
            root_path: "/tmp/vibex".into(),
        });
        initial.runtime_agent_icons.insert(
            AgentId::parse("claude").unwrap(),
            BotBrandIcon {
                svg_markup: Arc::from("<svg/>"),
                uses_current_color: true,
            },
        );
        let initial = Arc::new(initial);
        let (bridge, _rx) = BotSpaceBridge::new(Arc::clone(&initial));
        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &initial));

        let mut sub_sidebar = bridge.subscribe_snapshots();
        let mut sub_main = bridge.subscribe_snapshots();

        let mut next = (*initial).clone();
        next.revision = 2;
        let next = Arc::new(next);
        bridge.push_snapshot(Arc::clone(&next));

        let latest = bridge.latest_snapshot();
        let recv_sidebar = sub_sidebar.try_recv().expect("sidebar snapshot");
        let recv_main = sub_main.try_recv().expect("main snapshot");
        assert!(Arc::ptr_eq(&latest, &next));
        assert!(Arc::ptr_eq(&recv_sidebar, &next));
        assert!(Arc::ptr_eq(&recv_main, &next));

        // No-op draft removal keeps the exact shared Arc without CoW cloning.
        bridge.update_latest_composer_draft("bot:missing", "");
        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &next));

        // Updating a draft forks `latest` via Arc::make_mut while leaving
        // previously delivered subscriber snapshots untouched and keeping
        // Arc-backed heavy fields shared by pointer identity.
        bridge.update_latest_composer_draft("bot:alpha", "hello draft");
        let updated = bridge.latest_snapshot();
        assert!(!Arc::ptr_eq(&updated, &next));
        assert_eq!(updated.composer_draft_for("bot:alpha"), "hello draft");
        assert_eq!(next.composer_draft_for("bot:alpha"), "");
        assert_eq!(recv_main.composer_draft_for("bot:alpha"), "");
        assert!(updated.projects.ptr_eq(&next.projects));
        assert!(updated.direct_timeline.ptr_eq(&next.direct_timeline));
        assert!(
            updated
                .runtime_agent_icons
                .ptr_eq(&next.runtime_agent_icons)
        );
        assert!(Arc::ptr_eq(
            updated.runtime_catalog.as_ref().unwrap(),
            next.runtime_catalog.as_ref().unwrap()
        ));

        // Re-applying the identical draft is a no-op and preserves Arc identity.
        bridge.update_latest_composer_draft("bot:alpha", "hello draft");
        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &updated));
    }

    #[test]
    fn shared_vec_and_shared_map_ptr_eq_fast_path_and_cow_mutation_safety() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Intentionally implements PartialEq without Eq (due to f32) to prove
        // SharedVec and SharedMap short-circuit via Arc::ptr_eq even where std
        // Arc<T>::eq cannot specialize on T: Eq.
        #[derive(Debug, Clone)]
        struct NonEqCounter {
            value: f32,
            eq_calls: Arc<AtomicUsize>,
        }

        impl PartialEq for NonEqCounter {
            fn eq(&self, other: &Self) -> bool {
                self.eq_calls.fetch_add(1, Ordering::SeqCst);
                self.value == other.value
            }
        }

        let vec_calls = Arc::new(AtomicUsize::new(0));
        let v1 = SharedVec::from_vec(vec![
            NonEqCounter {
                value: 1.5,
                eq_calls: Arc::clone(&vec_calls),
            },
            NonEqCounter {
                value: 2.5,
                eq_calls: Arc::clone(&vec_calls),
            },
        ]);
        let mut v2 = v1.clone();
        assert!(v1.ptr_eq(&v2));
        assert_eq!(v1, v2);
        assert_eq!(
            vec_calls.load(Ordering::SeqCst),
            0,
            "SharedVec::eq must short-circuit via Arc::ptr_eq without touching elements"
        );

        // Copy-on-write mutation isolates v2 from v1 and falls back to element equality.
        v2[0].value = 9.0;
        v2.push(NonEqCounter {
            value: 3.5,
            eq_calls: Arc::clone(&vec_calls),
        });
        assert!(!v1.ptr_eq(&v2));
        assert_eq!(v1.len(), 2);
        assert_eq!(v1[0].value, 1.5);
        assert_eq!(v2.len(), 3);
        assert_eq!(v2[0].value, 9.0);
        assert_ne!(v1, v2);

        // Distinct SharedVec allocations with equal elements still compare equal.
        let v3 = SharedVec::from_vec(v1.to_vec());
        assert!(!v1.ptr_eq(&v3));
        assert_eq!(v1, v3);
        assert!(vec_calls.load(Ordering::SeqCst) >= 2);

        let map_calls = Arc::new(AtomicUsize::new(0));
        let mut raw = HashMap::new();
        raw.insert(
            "k1".to_string(),
            NonEqCounter {
                value: 4.25,
                eq_calls: Arc::clone(&map_calls),
            },
        );
        let m1 = SharedMap::from_map(raw);
        let mut m2 = m1.clone();
        assert!(m1.ptr_eq(&m2));
        assert_eq!(m1, m2);
        assert_eq!(
            map_calls.load(Ordering::SeqCst),
            0,
            "SharedMap::eq must short-circuit via Arc::ptr_eq without touching values"
        );

        m2.insert(
            "k2".to_string(),
            NonEqCounter {
                value: 7.5,
                eq_calls: Arc::clone(&map_calls),
            },
        );
        assert!(!m1.ptr_eq(&m2));
        assert_eq!(m1.len(), 1);
        assert_eq!(m2.len(), 2);
        assert_ne!(m1, m2);
    }

    #[test]
    fn snapshot_content_eq_ignores_revision_and_detects_field_changes() {
        let mut a = BotSpaceSnapshot {
            revision: 1,
            left_sidebar_visible: true,
            ..Default::default()
        };
        let mut b = a.clone();
        b.revision = 42;

        assert_ne!(a, b, "PartialEq still distinguishes revision");
        assert!(a.content_eq(&b), "content_eq must ignore revision");

        b.left_sidebar_visible = false;
        assert!(!a.content_eq(&b));

        b.left_sidebar_visible = true;
        assert!(a.content_eq(&b));

        b.projects.push(BotProjectChoice {
            id: ProjectId::new(),
            name: "added".into(),
            root_path: "/tmp/added".into(),
        });
        assert!(!a.content_eq(&b));

        a.projects = b.projects.clone();
        assert!(a.content_eq(&b));
    }
}
