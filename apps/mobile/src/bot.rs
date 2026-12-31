//! Mobile Vibex Bot controller bridging `BotBackend` (over `WebRemoteBackend`)
//! to the native mobile UI surfaces: sidebar `Bots` section, active Bot chat
//! banner, `Bot activity` bottom sheet, and global `Needs you` inbox sheet.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashSet},
    rc::Rc,
    sync::Arc,
};

use chrono::{
    DateTime, Datelike as _, Duration, FixedOffset, Local, NaiveTime, TimeZone as _, Timelike as _,
    Utc, Weekday,
};
use futures_util::{StreamExt as _, future::join_all};
use nsh_core::{prelude::*, storage::Storage};
use vibex_backend::{
    AgentBackend, BackendError, BackendErrorKind, BotBackend, MutationRequest, WorkspaceSummary,
};
use vibex_core::{
    AgentSession, AgentSessionState, ApprovalResponder, BotAutonomyPreset, BotAvatar,
    BotAvatarColor, BotAvatarKind, BotEvent, BotExecutionPolicy, BotExpressionState,
    BotHomeSessionSummary, BotId, BotInboxMarkState, BotItemId, BotItemStatus,
    BotManagedSessionState, BotManagedSessionSummary, BotMemoryScope, BotMemorySnapshot,
    BotNeedsYouEntry, BotRecord, BotReplyStyle, BotRoomMessage, BotRoomRecord, BotRoomReplyMode,
    BotRoomSenderKind, BotStatusSnapshot, BotSuggestionStatus, BotTodayDigest, BotUpNextSuggestion,
    BotWait, BotWaitId, BotWorkerSummary, CreateBotRequest, CreateBotRoomRequest,
    DiscoverablePeerBotSummary, FirstLookStepStatus, ForgetBotMemoryRequest,
    PeerCollaborationPhase, PeerDirectChatMessage, PeerInstanceSummary, PeerTrustTier,
    PermissionResolution, PermissionResponseKind, ProjectId, QualifiedBotRef,
    RemoteBotSidebarGroup, RemoteSidebarOrganizationMutation, RequestId, ResolvePermissionRequest,
    ScheduledTask, ScheduledTaskSchedule, ScheduledTaskStatus, SendBotMessageRequest,
    SendPeerDirectChatRequest, SessionRuntimeSelection, TimelineItem, TimelinePayload,
    UpdateBotRequest, UpdateBotRoomRequest, VibexSessionId,
};

use crate::{bot_avatar::MobileAvatarClock, session::detach};
use vibex_mobile_ui::{
    copy,
    screens::{
        bot_activity::{
            BotActivityHost, BotAuthorizedProjectRowView, BotDreamSummaryView, BotItemRowView,
            BotManagedSessionRowView, BotMemoryJournalRowView, BotMemorySummaryView,
            BotMemoryTopicRowView, BotRoomRowView, BotRoutineRowView, BotTodaySummaryView,
            BotUpNextRowView, BotWaitRowView, BotWorkerRowView,
        },
        bot_chat::{
            BotAvatarRenderer, BotChatBannerHost, BotChatBannerView, BotCustomGroupView,
            BotDirectTopicView, BotSecondLineTone, BotSidebarBotKind, BotSidebarRowView,
            BotTurnActivityView, PeerDirectChatActiveView, PeerDirectChatHost,
            PeerDirectChatTurnView,
        },
        bot_room::{
            BotRoomActiveView, BotRoomHost, BotRoomMemberView, BotRoomMessageView,
            BotRoomReplyModeView, BotRoomSenderKindView, BotRoomSidebarRowView,
            BotRoomStreamingReplyView,
        },
        needs_you_inbox::{
            NeedsYouCardView, NeedsYouInboxHost, PeerNeedsYouCardKind, PeerNeedsYouResolution,
            SnoozePresetView,
        },
        new_session::{
            NewBotAutonomy, NewBotColorChoice, NewBotHost, NewBotPresetView, NewBotReplyStyle,
            NewBotRoomHost,
        },
        session::{BotSessionHost, SidebarBotBadge},
    },
};
use vibex_ui::{
    bot::collect_bot_turn_tool_activities, bot_expression_label_for_locale,
    bot_item_status_label_for_locale, bot_snooze_preset_label_for_locale,
};

/// Default snooze window (1 hour) when a user taps the generic `Snooze` button.
const DEFAULT_SNOOZE_MS: i64 = 60 * 60 * 1000;
/// Per-host storage prefix for user-defined horizontal ordering in the mobile Bots strip.
const BOT_ORDER_PREFIX: &str = "vibex.mobile.bot_order.v2:";
/// Per-host storage prefix for whether the mobile sidebar Bots strip is collapsed.
const BOT_SIDEBAR_COLLAPSED_PREFIX: &str = "vibex.mobile.bot_sidebar_collapsed.v2:";
/// Per-host storage prefix for whether the mobile sidebar Projects section is
/// collapsed to the bottom dock so Bots expand to full height.
const PROJECTS_SIDEBAR_COLLAPSED_PREFIX: &str = "vibex.mobile.projects_sidebar_collapsed.v2:";
/// Per-host storage prefix for Bot IDs whose topic sub-trees are expanded in
/// Full Bot Mode (defaults to empty so every Bot starts collapsed).
const BOT_SIDEBAR_EXPANDED_BOTS_PREFIX: &str = "vibex.mobile.bot_sidebar_expanded_bots.v2:";
/// Per-host storage prefix for pinned Bot & Group Room favorites (`"bot:{id}"` / `"room:{id}"`).
const BOT_PINNED_KEYS_PREFIX: &str = "vibex.mobile.bot_pinned_keys.v2:";
/// Per-host storage prefix for user-defined collapsible Bot sidebar groups.
const BOT_CUSTOM_GROUPS_PREFIX: &str = "vibex.mobile.bot_custom_groups.v2:";
/// Per-host storage prefix for per-Bot custom group assignments.
const BOT_GROUP_ASSIGNMENTS_PREFIX: &str = "vibex.mobile.bot_group_assignments.v2:";
/// Per-host storage prefix for per-Bot short display tags.
const BOT_TAGS_PREFIX: &str = "vibex.mobile.bot_tags.v2:";
/// Per-host storage prefix remembering whether Vibex Bot was enabled on last run.
const BOT_FEATURE_ENABLED_PREFIX: &str = "vibex.mobile.bot_feature_enabled.v1:";

/// Set of Bot-owned workspace and session ids excluded from the regular
/// Projects/Sessions sidebar tree so Bot internals never leak into Projects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BotExcludedIds {
    pub workspace_ids: HashSet<String>,
    pub session_ids: HashSet<String>,
}

impl BotExcludedIds {
    pub(crate) fn is_bot_workspace(&self, space: &WorkspaceSummary) -> bool {
        self.workspace_ids.contains(space.workspace.id.as_str())
            || vibex_core::is_bot_home_root_path(&space.workspace.root_path, None)
    }

    pub(crate) fn is_bot_home_workspace_session(&self, session: &AgentSession) -> bool {
        self.workspace_ids.contains(session.workspace_id.as_str())
            || vibex_core::is_bot_home_root_path(&session.workspace_root, None)
    }

    pub(crate) fn is_bot_session(&self, session: &AgentSession) -> bool {
        self.session_ids.contains(session.id.as_str())
            || self.is_bot_home_workspace_session(session)
    }
}

/// Callbacks supplied by [`crate::session::SessionService`] so Bot actions can
/// navigate sessions, reload session listings, and open the Git diff surface.
#[derive(Clone)]
pub(crate) struct BotNavigationCallbacks {
    /// Opens an existing session by id.
    pub on_open_session: Rc<dyn Fn(&str)>,
    /// Opens an existing session and switches straight to its Git changes tab.
    pub on_open_session_diff: Rc<dyn Fn(&str)>,
    /// Reloads the session list from the host without changing the active session.
    pub on_reload_sessions: Rc<dyn Fn()>,
    /// Reloads the session list from the host and then opens `session_id`.
    pub on_reload_and_open_session: Rc<dyn Fn(String)>,
    /// Syncs a Bot/Room favorite pin toggle (`"bot:{id}"` or `"room:{id}"`) to the host.
    pub on_set_bot_pinned: Rc<dyn Fn(String, bool)>,
    /// Syncs a custom Bot sidebar group mutation to the host.
    pub on_submit_bot_group_mutation: Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    /// Syncs a Bot short-tag mutation (`SetBotTag`) to the host.
    pub on_submit_bot_tag_mutation: Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    /// Remembers a newly opened Bot group room for cold-start session restoration.
    pub on_remember_room: Rc<dyn Fn(&str)>,
}

/// Compact metadata describing the Bot owning a live or notifying session.
#[derive(Clone, Debug)]
pub(crate) struct BotLiveMetadata {
    pub bot_id: String,
    pub bot_name: String,
    pub avatar: BotAvatar,
    pub expression: BotExpressionState,
    pub is_home: bool,
    pub topic_title: Option<String>,
    pub topic_preview: Option<String>,
}

struct BotCache {
    statuses: Vec<BotStatusSnapshot>,
    needs_you: Vec<BotNeedsYouEntry>,
    rooms: Vec<BotRoomRecord>,
    /// Currently opened Bot group room id (None when viewing a direct Bot or Project session).
    active_room_id: Option<String>,
    /// Cached persisted room messages per room id for zero-flash room switches.
    room_messages_cache: BTreeMap<String, Vec<BotRoomMessage>>,
    /// Optimistic in-flight user messages per room id (shown immediately on send).
    room_optimistic_messages: BTreeMap<String, Vec<BotRoomMessageView>>,
    /// Live streaming replies keyed by `(room_id, bot_id) -> (sender_label, text)`.
    room_streaming: BTreeMap<(String, BotId), (String, String)>,
    /// Finished streaming replies kept visible while viewing a room until the
    /// authoritative `list_bot_room_messages` refresh swaps in the persisted row.
    room_settling: BTreeSet<(String, BotId)>,
    /// Local unread reply counter per group room (cleared on opening that room).
    room_unread: BTreeMap<String, usize>,
    /// Latest message preview per room id for sidebar rows.
    room_previews: BTreeMap<String, String>,
    /// Unreachable remote members reported on the most recent send per room id.
    room_unreachable: BTreeMap<String, Vec<String>>,
    /// Rooms with an in-flight `route_bot_room_message` RPC.
    sending_room_ids: BTreeSet<String>,
    /// Direct conversation topics (main chat + side topics) per Bot from `list_home_sessions`.
    topics_by_bot: BTreeMap<BotId, Vec<BotHomeSessionSummary>>,
    /// Most recently selected direct topic `session_id` per Bot (falls back to `home_session_id`).
    selected_session_by_bot: BTreeMap<BotId, String>,
    /// `false` when the connected host does not support direct-topic RPCs (graceful downgrade).
    topics_supported: bool,
    /// Maps every known Bot session id (home + side topics + thread + routine runs) to its owning `BotId`.
    session_to_bot: BTreeMap<String, BotId>,
    /// Maps known Bot session ids to their authoritative [`vibex_core::BotSessionKind`]
    /// so internal/background runs (`RoutineRun`, `LookAroundRun`, `TidyUpRun`,
    /// `StandbyTopic`, `PeerConsult`) and backing threads (`Thread`, `ImThread`)
    /// stay excluded from notifications, Live Updates, and direct Bot unread badges.
    session_kinds: BTreeMap<String, vibex_core::BotSessionKind>,
    /// Maps `BotNeedsYouEntry.id` to the backing entry so approve/snooze/dismiss can dispatch RPCs.
    needs_you_by_id: BTreeMap<String, BotNeedsYouEntry>,
    /// Paired peer Vibex instances discovered from the host (`list_peer_instances`).
    peer_instances: Vec<PeerInstanceSummary>,
    /// Discoverable remote Bots per paired `RestrictedPeer` instance (`list_remote_discoverable_peer_bots`).
    remote_peer_bots: BTreeMap<String, Vec<DiscoverablePeerBotSummary>>,
    /// Currently opened Linked Bot direct chat `(instance_id, remote_bot_id)`.
    active_peer_direct: Option<(String, BotId)>,
    /// Cached persisted direct chat turns per linked remote Bot.
    peer_direct_messages_cache: BTreeMap<(String, BotId), Vec<PeerDirectChatMessage>>,
    /// Optimistic in-flight turns per linked remote Bot while `send_peer_direct_message` runs.
    peer_direct_optimistic_turns: BTreeMap<(String, BotId), Vec<PeerDirectChatTurnView>>,
    /// Linked remote Bot targets currently executing an in-flight `send_peer_direct_message` RPC.
    sending_peer_direct_keys: BTreeSet<(String, BotId)>,
}

impl Default for BotCache {
    fn default() -> Self {
        Self {
            statuses: Vec::new(),
            needs_you: Vec::new(),
            rooms: Vec::new(),
            active_room_id: None,
            room_messages_cache: BTreeMap::new(),
            room_optimistic_messages: BTreeMap::new(),
            room_streaming: BTreeMap::new(),
            room_settling: BTreeSet::new(),
            room_unread: BTreeMap::new(),
            room_previews: BTreeMap::new(),
            room_unreachable: BTreeMap::new(),
            sending_room_ids: BTreeSet::new(),
            topics_by_bot: BTreeMap::new(),
            selected_session_by_bot: BTreeMap::new(),
            topics_supported: true,
            session_to_bot: BTreeMap::new(),
            session_kinds: BTreeMap::new(),
            needs_you_by_id: BTreeMap::new(),
            peer_instances: Vec::new(),
            remote_peer_bots: BTreeMap::new(),
            active_peer_direct: None,
            peer_direct_messages_cache: BTreeMap::new(),
            peer_direct_optimistic_turns: BTreeMap::new(),
            sending_peer_direct_keys: BTreeSet::new(),
        }
    }
}

/// Cached active-turn timeline slice for projecting the mobile Bot header's
/// current-turn activity pill when either the timeline or Bot status updates.
struct ActiveTurnActivitySource {
    session_id: String,
    turn_items: Vec<TimelineItem>,
    is_working: bool,
    has_active_streaming: bool,
}

/// Reactive state + `BotBackend` RPC controller owned by `SessionService`.
#[derive(Clone)]
pub(crate) struct BotController {
    host_id: Rc<String>,
    remote_cache: Option<Arc<crate::remote_cache::RemoteCache>>,
    bot_backend: Arc<dyn BotBackend>,
    agent_backend: Arc<dyn AgentBackend>,
    alive: Rc<Cell<bool>>,
    generation: Rc<Cell<u64>>,
    event_sub_generation: Rc<Cell<u64>>,
    /// Single-flight overview fetch: whether one is running, whether another
    /// was asked for meanwhile, and how to cancel the running one.
    overview_in_flight: Rc<Cell<bool>>,
    overview_dirty: Rc<Cell<bool>>,
    overview_loading: Signal<bool>,
    overview_abort: Rc<RefCell<Option<tokio::task::AbortHandle>>>,
    event_refresh_abort: Rc<RefCell<Option<tokio::task::AbortHandle>>>,
    bot_events_abort: Rc<RefCell<Option<tokio::task::AbortHandle>>>,
    topics_refresh_seq: Rc<RefCell<BTreeMap<BotId, u64>>>,
    room_messages_seq: Rc<RefCell<BTreeMap<String, u64>>>,
    room_send_aborts: Rc<RefCell<BTreeMap<String, tokio::task::AbortHandle>>>,
    room_optimistic_seq: Rc<Cell<u64>>,
    peer_direct_messages_seq: Rc<RefCell<BTreeMap<(String, BotId), u64>>>,
    peer_direct_send_aborts: Rc<RefCell<BTreeMap<(String, BotId), tokio::task::AbortHandle>>>,
    peer_direct_optimistic_seq: Rc<Cell<u64>>,
    feature_enabled: Signal<bool>,
    excluded_ids: Signal<BotExcludedIds>,
    workspaces: Signal<Vec<WorkspaceSummary>>,
    session_records: Signal<Vec<AgentSession>>,
    unread_sessions: Signal<Vec<String>>,
    seen_bot_activity_ms: Rc<RefCell<BTreeMap<String, i64>>>,
    local_unread_bots: Rc<RefCell<BTreeMap<String, usize>>>,
    local_unread_sessions: Rc<RefCell<BTreeMap<String, usize>>>,
    active_session: Rc<RefCell<Option<String>>>,
    optimistic_running_session: Rc<RefCell<Option<String>>>,
    active_turn_activity_source: Rc<RefCell<Option<ActiveTurnActivitySource>>>,
    activity_bot_id: Rc<RefCell<Option<BotId>>>,
    bot_order: Rc<RefCell<Vec<String>>>,
    avatar_clock: MobileAvatarClock,
    cache: Rc<RefCell<BotCache>>,
    // Sidebar + header signals
    sidebar_bots: Signal<Vec<BotSidebarRowView>>,
    sidebar_rooms: Signal<Vec<BotRoomSidebarRowView>>,
    pinned_keys: Signal<Vec<String>>,
    pending_pin_overrides: Rc<RefCell<BTreeMap<String, bool>>>,
    host_bot_pins_unsupported: Rc<Cell<bool>>,
    custom_groups: Signal<Vec<BotCustomGroupView>>,
    bot_group_assignments: Signal<BTreeMap<String, String>>,
    pending_group_ops: Rc<Cell<u32>>,
    host_bot_groups_unsupported: Rc<Cell<bool>>,
    local_group_seq: Rc<Cell<u64>>,
    bot_tags: Signal<BTreeMap<String, String>>,
    pending_tag_ops: Rc<Cell<u32>>,
    host_bot_tags_unsupported: Rc<Cell<bool>>,
    sidebar_collapsed: Signal<bool>,
    projects_collapsed: Signal<bool>,
    expanded_bot_ids: Signal<BTreeSet<String>>,
    managed_session_badges: Signal<BTreeMap<String, SidebarBotBadge>>,
    needs_you_count: Signal<usize>,
    // Active Bot Group Room signals
    room_active: Signal<Option<BotRoomActiveView>>,
    room_messages: Signal<Vec<BotRoomMessageView>>,
    room_streaming: Signal<Vec<BotRoomStreamingReplyView>>,
    room_loading: Signal<bool>,
    room_sending: Signal<bool>,
    room_error: Signal<Option<SharedString>>,
    room_settings_open: Signal<bool>,
    // Active Linked Bot Direct Chat signals
    peer_direct_active: Signal<Option<PeerDirectChatActiveView>>,
    peer_direct_turns: Signal<Vec<PeerDirectChatTurnView>>,
    peer_direct_loading: Signal<bool>,
    peer_direct_sending: Signal<bool>,
    peer_direct_error: Signal<Option<SharedString>>,
    // Mobile New Bot creator signals
    create_preset_id: Signal<String>,
    create_color_id: Signal<String>,
    create_name: Signal<String>,
    create_description: Signal<String>,
    create_reply_style: Signal<NewBotReplyStyle>,
    create_autonomy: Signal<NewBotAutonomy>,
    create_allowed_project_ids: Signal<Vec<String>>,
    create_busy: Signal<bool>,
    create_error: Signal<Option<SharedString>>,
    // Mobile New Bot Room creator signals
    create_room_available_bots: Signal<Vec<BotRoomMemberView>>,
    create_room_title: Signal<String>,
    create_room_member_ids: Signal<Vec<String>>,
    create_room_lead_bot_id: Signal<Option<String>>,
    create_room_reply_mode: Signal<BotRoomReplyModeView>,
    create_room_busy: Signal<bool>,
    create_room_error: Signal<Option<SharedString>>,
    // Active Bot chat banner signals
    chat_banner: Signal<Option<BotChatBannerView>>,
    turn_activity: Signal<Option<BotTurnActivityView>>,
    chat_busy: Signal<bool>,
    topics_error: Signal<Option<SharedString>>,
    // Bot Detail page signals
    activity_open: Signal<bool>,
    activity_bot_id_sig: Signal<SharedString>,
    activity_bot_name: Signal<SharedString>,
    activity_avatar_svg: Signal<Option<String>>,
    activity_expression_label: Signal<SharedString>,
    activity_description: Signal<SharedString>,
    activity_is_paused: Signal<bool>,
    activity_authority_host_label: Signal<SharedString>,
    activity_is_headless_server: Signal<bool>,
    activity_runtime_summary: Signal<SharedString>,
    activity_autonomy_label: Signal<SharedString>,
    activity_reply_style_label: Signal<SharedString>,
    activity_execution_policy_label: Signal<SharedString>,
    activity_routines: Signal<Vec<BotRoutineRowView>>,
    activity_waits: Signal<Vec<BotWaitRowView>>,
    activity_authorized_projects: Signal<Vec<BotAuthorizedProjectRowView>>,
    activity_managed_sessions: Signal<Vec<BotManagedSessionRowView>>,
    activity_needs_you: Signal<Vec<NeedsYouCardView>>,
    activity_today: Signal<BotTodaySummaryView>,
    activity_today_collapsed: Signal<bool>,
    activity_workers: Signal<Vec<BotWorkerRowView>>,
    activity_items: Signal<Vec<BotItemRowView>>,
    activity_suggestions: Signal<Vec<BotUpNextRowView>>,
    activity_rooms: Signal<Vec<BotRoomRowView>>,
    activity_dream: Signal<BotDreamSummaryView>,
    activity_memory: Signal<BotMemorySummaryView>,
    activity_busy: Signal<bool>,
    activity_error: Signal<Option<SharedString>>,
    // Global Needs you inbox sheet signals
    inbox_open: Signal<bool>,
    inbox_items: Signal<Vec<NeedsYouCardView>>,
    inbox_busy: Signal<bool>,
    inbox_error: Signal<Option<SharedString>>,
}

impl BotController {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        host_id: String,
        remote_cache: Option<Arc<crate::remote_cache::RemoteCache>>,
        bot_backend: Arc<dyn BotBackend>,
        agent_backend: Arc<dyn AgentBackend>,
        alive: Rc<Cell<bool>>,
        workspaces: Signal<Vec<WorkspaceSummary>>,
        session_records: Signal<Vec<AgentSession>>,
        unread_sessions: Signal<Vec<String>>,
    ) -> Self {
        let avatar_clock = MobileAvatarClock::new(alive.clone());
        let initial_feature_enabled = load_bot_feature_enabled(&host_id);
        let initial_bot_order = load_bot_order(&host_id);
        let initial_pinned_keys = load_bot_pinned_keys(&host_id);
        let (initial_custom_groups, initial_group_assignments) = load_bot_custom_groups(&host_id);
        let initial_bot_tags = load_bot_tags(&host_id);
        let initial_sidebar_collapsed = load_bot_sidebar_collapsed(&host_id);
        let initial_projects_collapsed = load_projects_sidebar_collapsed(&host_id);
        let initial_expanded_bot_ids = load_expanded_bot_ids(&host_id);
        let presets = vibex_ui::bot_avatar::gallery_presets();
        let (default_preset_id, default_color_id) = presets
            .first()
            .map(|p| {
                (
                    p.spec.id.clone(),
                    bot_avatar_color_id(p.default_color).to_owned(),
                )
            })
            .unwrap_or_else(|| ("preset-orb".to_owned(), "coral".to_owned()));
        Self {
            host_id: Rc::new(host_id),
            remote_cache,
            bot_backend,
            agent_backend,
            alive,
            generation: Rc::new(Cell::new(0)),
            event_sub_generation: Rc::new(Cell::new(0)),
            overview_in_flight: Rc::new(Cell::new(false)),
            overview_dirty: Rc::new(Cell::new(false)),
            overview_loading: signal(false),
            overview_abort: Rc::new(RefCell::new(None)),
            event_refresh_abort: Rc::new(RefCell::new(None)),
            bot_events_abort: Rc::new(RefCell::new(None)),
            topics_refresh_seq: Rc::new(RefCell::new(BTreeMap::new())),
            room_messages_seq: Rc::new(RefCell::new(BTreeMap::new())),
            room_send_aborts: Rc::new(RefCell::new(BTreeMap::new())),
            room_optimistic_seq: Rc::new(Cell::new(0)),
            peer_direct_messages_seq: Rc::new(RefCell::new(BTreeMap::new())),
            peer_direct_send_aborts: Rc::new(RefCell::new(BTreeMap::new())),
            peer_direct_optimistic_seq: Rc::new(Cell::new(0)),
            feature_enabled: signal(initial_feature_enabled),
            excluded_ids: signal(BotExcludedIds::default()),
            workspaces,
            session_records,
            unread_sessions,
            seen_bot_activity_ms: Rc::new(RefCell::new(BTreeMap::new())),
            local_unread_bots: Rc::new(RefCell::new(BTreeMap::new())),
            local_unread_sessions: Rc::new(RefCell::new(BTreeMap::new())),
            active_session: Rc::new(RefCell::new(None)),
            optimistic_running_session: Rc::new(RefCell::new(None)),
            active_turn_activity_source: Rc::new(RefCell::new(None)),
            activity_bot_id: Rc::new(RefCell::new(None)),
            bot_order: Rc::new(RefCell::new(initial_bot_order)),
            avatar_clock,
            cache: Rc::new(RefCell::new(BotCache::default())),
            sidebar_bots: signal(Vec::new()),
            sidebar_rooms: signal(Vec::new()),
            pinned_keys: signal(initial_pinned_keys),
            pending_pin_overrides: Rc::new(RefCell::new(BTreeMap::new())),
            host_bot_pins_unsupported: Rc::new(Cell::new(false)),
            custom_groups: signal(initial_custom_groups),
            bot_group_assignments: signal(initial_group_assignments),
            pending_group_ops: Rc::new(Cell::new(0)),
            host_bot_groups_unsupported: Rc::new(Cell::new(false)),
            local_group_seq: Rc::new(Cell::new(1)),
            bot_tags: signal(initial_bot_tags),
            pending_tag_ops: Rc::new(Cell::new(0)),
            host_bot_tags_unsupported: Rc::new(Cell::new(false)),
            sidebar_collapsed: signal(initial_sidebar_collapsed),
            projects_collapsed: signal(initial_projects_collapsed),
            expanded_bot_ids: signal(initial_expanded_bot_ids),
            managed_session_badges: signal(BTreeMap::new()),
            needs_you_count: signal(0),
            room_active: signal(None),
            room_messages: signal(Vec::new()),
            room_streaming: signal(Vec::new()),
            room_loading: signal(false),
            room_sending: signal(false),
            room_error: signal(None),
            room_settings_open: signal(false),
            peer_direct_active: signal(None),
            peer_direct_turns: signal(Vec::new()),
            peer_direct_loading: signal(false),
            peer_direct_sending: signal(false),
            peer_direct_error: signal(None),
            create_preset_id: signal(default_preset_id),
            create_color_id: signal(default_color_id),
            create_name: signal(String::new()),
            create_description: signal(String::new()),
            create_reply_style: signal(NewBotReplyStyle::default()),
            create_autonomy: signal(NewBotAutonomy::default()),
            create_allowed_project_ids: signal(Vec::new()),
            create_busy: signal(false),
            create_error: signal(None),
            create_room_available_bots: signal(Vec::new()),
            create_room_title: signal(String::new()),
            create_room_member_ids: signal(Vec::new()),
            create_room_lead_bot_id: signal(None),
            create_room_reply_mode: signal(BotRoomReplyModeView::default()),
            create_room_busy: signal(false),
            create_room_error: signal(None),
            chat_banner: signal(None),
            turn_activity: signal(None),
            chat_busy: signal(false),
            topics_error: signal(None),
            activity_open: signal(false),
            activity_bot_id_sig: signal(SharedString::from("")),
            activity_bot_name: signal(SharedString::from("")),
            activity_avatar_svg: signal(None),
            activity_expression_label: signal(SharedString::from("")),
            activity_description: signal(SharedString::from("")),
            activity_is_paused: signal(false),
            activity_authority_host_label: signal(SharedString::from("")),
            activity_is_headless_server: signal(false),
            activity_runtime_summary: signal(SharedString::from("")),
            activity_autonomy_label: signal(SharedString::from("")),
            activity_reply_style_label: signal(SharedString::from("")),
            activity_execution_policy_label: signal(SharedString::from("")),
            activity_routines: signal(Vec::new()),
            activity_waits: signal(Vec::new()),
            activity_authorized_projects: signal(Vec::new()),
            activity_managed_sessions: signal(Vec::new()),
            activity_needs_you: signal(Vec::new()),
            activity_today: signal(BotTodaySummaryView::default()),
            activity_today_collapsed: signal(false),
            activity_workers: signal(Vec::new()),
            activity_items: signal(Vec::new()),
            activity_suggestions: signal(Vec::new()),
            activity_rooms: signal(Vec::new()),
            activity_dream: signal(BotDreamSummaryView::default()),
            activity_memory: signal(BotMemorySummaryView::default()),
            activity_busy: signal(false),
            activity_error: signal(None),
            inbox_open: signal(false),
            inbox_items: signal(Vec::new()),
            inbox_busy: signal(false),
            inbox_error: signal(None),
        }
    }

    pub(crate) fn bot_backend(&self) -> Arc<dyn BotBackend> {
        self.bot_backend.clone()
    }

    /// Reactive set of Bot-owned workspace and session ids excluded from the
    /// regular Projects/Sessions tree.
    pub(crate) fn excluded_ids(&self) -> Signal<BotExcludedIds> {
        self.excluded_ids
    }

    /// Reactive map from managed project session id -> owning Bot badge view,
    /// consumed by the Projects sidebar tree to mirror Desktop's Bot avatar pill.
    pub(crate) fn managed_session_badges(&self) -> Signal<BTreeMap<String, SidebarBotBadge>> {
        self.managed_session_badges
    }

    /// Resets transient input fields on the New Bot & New Group creation forms
    /// when opening the creation page fresh.
    pub(crate) fn reset_new_bot_form(&self) {
        self.create_name.set(String::new());
        self.create_description.set(String::new());
        self.create_allowed_project_ids.set(Vec::new());
        self.create_error.set(None);
        self.create_room_title.set(String::new());
        self.create_room_member_ids.set(Vec::new());
        self.create_room_lead_bot_id.set(None);
        self.create_room_reply_mode
            .set(BotRoomReplyModeView::DefaultBot);
        self.create_room_error.set(None);
    }

    /// Closes any active Bot Group Chat view (e.g. when switching to a Project
    /// session or direct Bot chat).
    pub(crate) fn close_active_room(&self) {
        let changed = {
            let mut cache = self.cache.borrow_mut();
            cache.active_room_id.take().is_some()
        };
        if changed || self.room_active.with_untracked(Option::is_some) {
            self.room_settings_open.set(false);
            self.room_error.set(None);
            self.room_active.set(None);
            self.room_messages.set(Vec::new());
            self.room_streaming.set(Vec::new());
            self.room_loading.set(false);
            self.room_sending.set(false);
            self.reproject_rooms();
        }
    }

    /// Reactive banner for the currently active Bot chat, if any.
    pub(crate) fn chat_banner(&self) -> Signal<Option<BotChatBannerView>> {
        self.chat_banner
    }

    /// Returns whether the host currently has Vibex Bot enabled.
    pub(crate) fn is_feature_enabled(&self) -> bool {
        self.feature_enabled.get_untracked()
    }

    /// Returns whether the user last left the sidebar in Full Bot Mode
    /// (Projects collapsed to the bottom dock).
    pub(crate) fn is_projects_collapsed(&self) -> bool {
        self.projects_collapsed.get_untracked()
    }

    /// Returns true while a multi-Bot group room is currently open on the center surface.
    pub(crate) fn has_active_room(&self) -> bool {
        self.room_active.with_untracked(Option::is_some)
    }

    /// Returns true while a Linked Bot direct chat is currently open on the center surface.
    pub(crate) fn has_active_peer_direct(&self) -> bool {
        self.peer_direct_active.with_untracked(Option::is_some)
    }

    /// Closes any currently open Linked Bot direct chat so a regular session or group room takes focus.
    pub(crate) fn close_active_peer_direct(&self) {
        let had = {
            let mut cache = self.cache.borrow_mut();
            cache.active_peer_direct.take().is_some()
        };
        if had || self.peer_direct_active.with_untracked(Option::is_some) {
            self.peer_direct_error.set(None);
            self.peer_direct_loading.set(false);
            self.peer_direct_sending.set(false);
            self.reproject_overview();
        }
    }

    /// Returns the preferred direct session id of the top-ordered cached Bot, if any.
    pub(crate) fn first_preferred_bot_session(&self) -> Option<String> {
        let order = self.bot_order.borrow().clone();
        let cache = self.cache.borrow();
        let ordered = apply_bot_order(&cache.statuses, &order);
        for status in ordered {
            let topics = cache
                .topics_by_bot
                .get(&status.bot.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let current = cache
                .selected_session_by_bot
                .get(&status.bot.id)
                .map(String::as_str);
            if let Some(sid) = resolve_preferred_session_for_bot(&status, topics, current) {
                return Some(sid);
            }
        }
        None
    }

    /// Hydrates the cached Bot sidebar overview (statuses, group rooms, direct
    /// topics, excluded ids) synchronously on cold start before Frame 0 renders.
    pub(crate) fn restore_persisted_overview(&self) -> bool {
        let Some(persisted) = self
            .remote_cache
            .as_ref()
            .and_then(|cache| cache.load_bot_overview())
        else {
            return false;
        };
        let has_entries = !persisted.statuses.is_empty()
            || !persisted.rooms.is_empty()
            || persisted
                .remote_peer_bots
                .values()
                .any(|bots| !bots.is_empty());
        if has_entries && !self.feature_enabled.get_untracked() {
            self.feature_enabled.set(true);
            save_bot_feature_enabled(self.host_id.as_str(), true);
        }
        let remote_peer_bots: BTreeMap<String, Option<Vec<DiscoverablePeerBotSummary>>> = persisted
            .remote_peer_bots
            .into_iter()
            .map(|(iid, bots)| (iid, Some(bots)))
            .collect();
        let excluded = {
            let mut cache = self.cache.borrow_mut();
            apply_overview_to_cache(
                &mut cache,
                persisted.statuses,
                Vec::new(),
                persisted.rooms,
                persisted.topics_by_bot,
                persisted.topics_supported,
                persisted.session_to_bot,
                persisted.session_kinds,
                persisted.peer_instances,
                remote_peer_bots,
            )
        };
        if self.excluded_ids.get_untracked() != excluded {
            self.excluded_ids.set(excluded);
        }
        self.reproject_overview();
        has_entries
    }

    fn persist_overview(&self) {
        let Some(remote_cache) = self.remote_cache.clone() else {
            return;
        };
        let overview = {
            let cache = self.cache.borrow();
            crate::remote_cache::PersistedBotOverview::new(
                cache.statuses.clone(),
                cache.rooms.clone(),
                cache.topics_by_bot.clone(),
                cache.topics_supported,
                cache.session_to_bot.clone(),
                cache.session_kinds.clone(),
                cache.peer_instances.clone(),
                cache.remote_peer_bots.clone(),
            )
        };
        drop(crate::runtime::handle().spawn_blocking(move || {
            if let Err(error) = remote_cache.save_bot_overview(&overview) {
                log::warn!("the Bot overview cache could not be kept: {error}");
            }
        }));
    }

    /// Reopens a cached Bot group room synchronously on cold start without
    /// firing a premature network RPC before transport connects.
    pub(crate) fn open_room_from_cache(&self, room_id: &str) -> bool {
        if !self.feature_enabled.get_untracked() {
            return false;
        }
        let exists = self
            .cache
            .borrow()
            .rooms
            .iter()
            .any(|room| room.id == room_id);
        if !exists {
            return false;
        }
        {
            let mut cache = self.cache.borrow_mut();
            cache.active_room_id = Some(room_id.to_owned());
        }
        self.room_error.set(None);
        self.room_loading.set(true);
        self.reproject_rooms();
        true
    }

    /// Reconciles Desktop's authoritative `bot_pinned_keys` from the latest
    /// sidebar organization snapshot while preserving any in-flight optimistic
    /// mobile pin toggles (or local pins if connected to an older host).
    pub(crate) fn sync_pinned_keys_from_host(&self, host_keys: &[String], host_synced: bool) {
        if host_synced {
            self.host_bot_pins_unsupported.set(false);
        } else if self.host_bot_pins_unsupported.get() || host_keys.is_empty() {
            return;
        }
        let pending = self.pending_pin_overrides.borrow().clone();
        let next = merge_host_and_pending_pinned_keys(host_keys, &pending);
        if self.pinned_keys.get_untracked() != next {
            save_bot_pinned_keys(self.host_id.as_str(), &next);
            self.pinned_keys.set(next);
        }
    }

    /// Optimistically toggles a pinned Bot (`"bot:{id}"`) or Room (`"room:{id}"`)
    /// favorite in mobile storage & UI, then forwards the change to the host.
    pub(crate) fn toggle_pin_key(&self, key: &str, on_sync: &Rc<dyn Fn(String, bool)>) {
        let Some(normalized) = normalize_bot_pinned_key(key) else {
            return;
        };
        let mut current = self.pinned_keys.get_untracked();
        let next_pinned = if let Some(pos) = current.iter().position(|k| k == &normalized) {
            current.remove(pos);
            false
        } else {
            current.push(normalized.clone());
            current = normalize_bot_pinned_keys(&current);
            true
        };
        save_bot_pinned_keys(self.host_id.as_str(), &current);
        self.pinned_keys.set(current);
        if !self.host_bot_pins_unsupported.get() {
            self.pending_pin_overrides
                .borrow_mut()
                .insert(normalized.clone(), next_pinned);
            on_sync(normalized, next_pinned);
        }
    }

    /// Settles an in-flight `SetBotPinned` host mutation. If the host is an
    /// older release that doesn't recognize `SetBotPinned`, mobile retains its
    /// local favorites instead of overwriting them on subsequent polls.
    pub(crate) fn finish_bot_pin_sync(&self, key: &str, supported: bool) {
        self.pending_pin_overrides.borrow_mut().remove(key);
        if !supported {
            self.host_bot_pins_unsupported.set(true);
        }
    }

    /// Reconciles Desktop's authoritative custom Bot sidebar groups and
    /// assignments while protecting in-flight optimistic edits or local-only
    /// state on older hosts.
    pub(crate) fn sync_custom_groups_from_host(
        &self,
        host_groups: &[RemoteBotSidebarGroup],
        host_assignments: &BTreeMap<String, String>,
        host_synced: bool,
    ) {
        if self.pending_group_ops.get() > 0 {
            return;
        }
        if host_synced {
            self.host_bot_groups_unsupported.set(false);
        } else if self.host_bot_groups_unsupported.get()
            || (host_groups.is_empty() && host_assignments.is_empty())
        {
            return;
        }
        let raw_groups: Vec<BotCustomGroupView> = host_groups
            .iter()
            .map(|g| BotCustomGroupView {
                id: g.id.clone(),
                name: g.name.clone(),
                collapsed: g.collapsed,
            })
            .collect();
        let (clean_groups, clean_assignments) =
            normalize_bot_custom_groups(&raw_groups, host_assignments);
        let groups_changed = self.custom_groups.get_untracked() != clean_groups;
        let assignments_changed = self.bot_group_assignments.get_untracked() != clean_assignments;
        if groups_changed || assignments_changed {
            save_bot_custom_groups(self.host_id.as_str(), &clean_groups, &clean_assignments);
            if groups_changed {
                self.custom_groups.set(clean_groups);
            }
            if assignments_changed {
                self.bot_group_assignments.set(clean_assignments);
            }
        }
    }

    /// Settles an in-flight custom Bot group mutation. If connected to an older
    /// host that doesn't know Bot group mutations, keeps mobile's local state.
    pub(crate) fn finish_bot_group_sync(&self, supported: bool) {
        self.pending_group_ops
            .set(self.pending_group_ops.get().saturating_sub(1));
        if !supported {
            self.host_bot_groups_unsupported.set(true);
        }
    }

    fn dispatch_group_mutation(
        &self,
        mutation: RemoteSidebarOrganizationMutation,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        if !self.host_bot_groups_unsupported.get() {
            self.pending_group_ops
                .set(self.pending_group_ops.get().saturating_add(1));
            on_sync(mutation);
        }
    }

    pub(crate) fn create_bot_group(
        &self,
        name: &str,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let trimmed: String = name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return;
        }
        let mut groups = self.custom_groups.get_untracked();
        if groups.len() >= 64 {
            return;
        }
        let seq = self.local_group_seq.get();
        self.local_group_seq.set(seq.wrapping_add(1));
        groups.push(BotCustomGroupView {
            id: format!("grp-mobile-{}-{seq}", now_utc_ms()),
            name: trimmed.clone(),
            collapsed: false,
        });
        let assignments = self.bot_group_assignments.get_untracked();
        let (clean_groups, clean_assignments) = normalize_bot_custom_groups(&groups, &assignments);
        save_bot_custom_groups(self.host_id.as_str(), &clean_groups, &clean_assignments);
        self.custom_groups.set(clean_groups);
        self.dispatch_group_mutation(
            RemoteSidebarOrganizationMutation::CreateBotGroup { name: trimmed },
            on_sync,
        );
    }

    pub(crate) fn rename_bot_group(
        &self,
        group_id: &str,
        name: &str,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let trimmed: String = name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return;
        }
        let mut groups = self.custom_groups.get_untracked();
        let Some(group) = groups.iter_mut().find(|g| g.id == group_id) else {
            return;
        };
        if group.name == trimmed {
            return;
        }
        group.name = trimmed.clone();
        let assignments = self.bot_group_assignments.get_untracked();
        save_bot_custom_groups(self.host_id.as_str(), &groups, &assignments);
        self.custom_groups.set(groups);
        self.dispatch_group_mutation(
            RemoteSidebarOrganizationMutation::RenameBotGroup {
                group_id: group_id.to_owned(),
                name: trimmed,
            },
            on_sync,
        );
    }

    pub(crate) fn delete_bot_group(
        &self,
        group_id: &str,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let mut groups = self.custom_groups.get_untracked();
        let before = groups.len();
        groups.retain(|g| g.id != group_id);
        if groups.len() == before {
            return;
        }
        let mut assignments = self.bot_group_assignments.get_untracked();
        assignments.retain(|_, assigned| assigned != group_id);
        save_bot_custom_groups(self.host_id.as_str(), &groups, &assignments);
        self.custom_groups.set(groups);
        self.bot_group_assignments.set(assignments);
        self.dispatch_group_mutation(
            RemoteSidebarOrganizationMutation::DeleteBotGroup {
                group_id: group_id.to_owned(),
            },
            on_sync,
        );
    }

    pub(crate) fn set_bot_group_collapsed(
        &self,
        group_id: &str,
        collapsed: bool,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let mut groups = self.custom_groups.get_untracked();
        let Some(group) = groups.iter_mut().find(|g| g.id == group_id) else {
            return;
        };
        if group.collapsed == collapsed {
            return;
        }
        group.collapsed = collapsed;
        let assignments = self.bot_group_assignments.get_untracked();
        save_bot_custom_groups(self.host_id.as_str(), &groups, &assignments);
        self.custom_groups.set(groups);
        self.dispatch_group_mutation(
            RemoteSidebarOrganizationMutation::SetBotGroupCollapsed {
                group_id: group_id.to_owned(),
                collapsed,
            },
            on_sync,
        );
    }

    pub(crate) fn move_bot_group(
        &self,
        group_id: &str,
        delta: i32,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let mut groups = self.custom_groups.get_untracked();
        let Some(idx) = groups.iter().position(|g| g.id == group_id) else {
            return;
        };
        let target = if delta < 0 {
            idx.checked_sub(1)
        } else if delta > 0 && idx + 1 < groups.len() {
            Some(idx + 1)
        } else {
            None
        };
        let Some(next_idx) = target else {
            return;
        };
        groups.swap(idx, next_idx);
        let assignments = self.bot_group_assignments.get_untracked();
        save_bot_custom_groups(self.host_id.as_str(), &groups, &assignments);
        self.custom_groups.set(groups);
        self.dispatch_group_mutation(
            RemoteSidebarOrganizationMutation::MoveBotGroup {
                group_id: group_id.to_owned(),
                delta,
            },
            on_sync,
        );
    }

    pub(crate) fn assign_bot_group(
        &self,
        bot_id: &str,
        group_id: Option<&str>,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let bid = bot_id.trim();
        if bid.is_empty() {
            return;
        }
        let groups = self.custom_groups.get_untracked();
        let mut assignments = self.bot_group_assignments.get_untracked();
        let next_gid = group_id
            .map(str::trim)
            .filter(|gid| !gid.is_empty() && groups.iter().any(|g| g.id == *gid));
        let changed = match next_gid {
            Some(gid) => {
                if assignments.get(bid).map(String::as_str) == Some(gid) {
                    false
                } else {
                    assignments.insert(bid.to_owned(), gid.to_owned());
                    true
                }
            }
            None => assignments.remove(bid).is_some(),
        };
        if !changed {
            return;
        }
        save_bot_custom_groups(self.host_id.as_str(), &groups, &assignments);
        self.bot_group_assignments.set(assignments);
        self.dispatch_group_mutation(
            RemoteSidebarOrganizationMutation::AssignBotGroup {
                bot_id: bid.to_owned(),
                group_id: next_gid.map(str::to_owned),
            },
            on_sync,
        );
    }

    /// Reconciles Desktop's authoritative per-Bot short display tags while
    /// preserving in-flight mobile edits or local-only tags on older hosts.
    pub(crate) fn sync_bot_tags_from_host(
        &self,
        host_tags: &BTreeMap<String, String>,
        host_synced: bool,
    ) {
        if self.pending_tag_ops.get() > 0 {
            return;
        }
        if host_synced {
            self.host_bot_tags_unsupported.set(false);
        } else if self.host_bot_tags_unsupported.get() || host_tags.is_empty() {
            return;
        }
        let clean = normalize_bot_tags(host_tags);
        if self.bot_tags.get_untracked() != clean {
            save_bot_tags(self.host_id.as_str(), &clean);
            self.bot_tags.set(clean);
            self.reproject_overview();
        }
    }

    pub(crate) fn set_bot_tag(
        &self,
        bot_id: &str,
        tag: Option<&str>,
        on_sync: &Rc<dyn Fn(RemoteSidebarOrganizationMutation)>,
    ) {
        let bid = bot_id.trim();
        if bid.is_empty() {
            return;
        }
        let clean: Option<String> = tag
            .map(|t| t.trim().chars().take(24).collect::<String>())
            .filter(|t| !t.is_empty());
        let mut tags = self.bot_tags.get_untracked();
        let changed = match &clean {
            Some(value) => {
                if tags.get(bid).map(String::as_str) == Some(value.as_str()) {
                    false
                } else {
                    tags.insert(bid.to_owned(), value.clone());
                    tags = normalize_bot_tags(&tags);
                    true
                }
            }
            None => tags.remove(bid).is_some(),
        };
        if !changed {
            return;
        }
        save_bot_tags(self.host_id.as_str(), &tags);
        self.bot_tags.set(tags);
        self.reproject_overview();
        if !self.host_bot_tags_unsupported.get() {
            self.pending_tag_ops
                .set(self.pending_tag_ops.get().saturating_add(1));
            on_sync(RemoteSidebarOrganizationMutation::SetBotTag {
                bot_id: bid.to_owned(),
                tag: clean,
            });
        }
    }

    pub(crate) fn finish_bot_tag_sync(&self, supported: bool) {
        self.pending_tag_ops
            .set(self.pending_tag_ops.get().saturating_sub(1));
        if !supported {
            self.host_bot_tags_unsupported.set(true);
        }
    }

    /// Mirrors the host's Vibex Bot availability (`bot_sidebar.enabled`)
    /// during cold-start cache restore without firing premature RPCs.
    pub(crate) fn set_feature_enabled_from_cache(&self, enabled: bool) {
        save_bot_feature_enabled(self.host_id.as_str(), enabled);
        if self.feature_enabled.get_untracked() != enabled {
            self.feature_enabled.set(enabled);
            if !enabled {
                self.reproject_overview();
            }
        }
    }

    /// Mirrors the host's Vibex Bot availability (`bot_sidebar.enabled`).
    /// When disabled, all mobile Bot surfaces and actions stay hidden/inactive.
    pub(crate) fn set_feature_enabled(&self, enabled: bool) {
        save_bot_feature_enabled(self.host_id.as_str(), enabled);
        let was_enabled = self.feature_enabled.get_untracked();
        if was_enabled == enabled {
            return;
        }
        self.feature_enabled.set(enabled);
        if !enabled {
            self.overview_loading.set(false);
            self.generation.set(self.generation.get().wrapping_add(1));
            self.cancel_overview();
            self.cancel_bot_event_subscription();
            self.topics_refresh_seq.borrow_mut().clear();
            self.room_messages_seq.borrow_mut().clear();
            for abort in std::mem::take(&mut *self.room_send_aborts.borrow_mut()).into_values() {
                abort.abort();
            }
            self.peer_direct_messages_seq.borrow_mut().clear();
            for abort in
                std::mem::take(&mut *self.peer_direct_send_aborts.borrow_mut()).into_values()
            {
                abort.abort();
            }
            self.avatar_clock.set_active(false);
            self.sidebar_bots.set(Vec::new());
            self.sidebar_rooms.set(Vec::new());
            self.managed_session_badges.set(BTreeMap::new());
            self.needs_you_count.set(0);
            self.room_active.set(None);
            self.room_messages.set(Vec::new());
            self.room_streaming.set(Vec::new());
            self.room_loading.set(false);
            self.room_sending.set(false);
            self.room_error.set(None);
            self.room_settings_open.set(false);
            self.peer_direct_active.set(None);
            self.peer_direct_turns.set(Vec::new());
            self.peer_direct_loading.set(false);
            self.peer_direct_sending.set(false);
            self.peer_direct_error.set(None);
            self.create_room_available_bots.set(Vec::new());
            self.chat_banner.set(None);
            *self.active_turn_activity_source.borrow_mut() = None;
            self.turn_activity.set(None);
            self.chat_busy.set(false);
            self.topics_error.set(None);
            self.activity_open.set(false);
            self.inbox_open.set(false);
        } else {
            self.refresh_overview(None);
        }
    }

    /// Returns whether `session_id` is a known Bot direct topic (main chat or
    /// side topic, including archived topics). Used by `SessionService` to avoid
    /// kicking users out of an archived direct topic during session list syncs.
    pub(crate) fn is_known_direct_topic(&self, session_id: &str) -> bool {
        if !self.feature_enabled.get_untracked() {
            return false;
        }
        let cache = self.cache.borrow();
        if cache.statuses.iter().any(|s| {
            s.bot
                .home_session_id
                .as_ref()
                .is_some_and(|id| id.as_str() == session_id)
        }) {
            return true;
        }
        cache.topics_by_bot.values().any(|topics| {
            topics
                .iter()
                .any(|topic| topic.session_id.as_str() == session_id)
        })
    }

    /// Returns whether `session_id` is a known archived Bot direct topic.
    pub(crate) fn is_archived_direct_topic(&self, session_id: &str) -> bool {
        if !self.feature_enabled.get_untracked() {
            return false;
        }
        let cache = self.cache.borrow();
        cache.topics_by_bot.values().any(|topics| {
            topics.iter().any(|topic| {
                topic.session_id.as_str() == session_id && topic.archived_at_ms.is_some()
            })
        })
    }

    /// Re-establishes live `BotEvent` streaming after a transport reconnect,
    /// even when the reconnect skips a full Bot overview reload.
    pub(crate) fn on_connected(&self) {
        if self.feature_enabled.get_untracked() && self.alive.get() {
            self.ensure_bot_event_subscription();
            if let Some(active_room_id) = self.cache.borrow().active_room_id.clone() {
                self.refresh_room_messages(active_room_id);
            }
        }
    }

    /// Returns the owning `BotId` when `session_id` belongs to a persistent Vibex Bot
    /// and the Vibex Bot feature is enabled on the connected host.
    pub(crate) fn bot_for_session(&self, session_id: &str) -> Option<BotId> {
        if !self.feature_enabled.get_untracked() {
            return None;
        }
        self.cache.borrow().session_to_bot.get(session_id).cloned()
    }

    /// Returns `true` when `session_id` belongs to a non-user-facing Bot
    /// background run (`RoutineRun`, `LookAroundRun`, `TidyUpRun`,
    /// `StandbyTopic`, `PeerConsult`) or a non-standalone backing thread
    /// (`Thread`, `ImThread`) that must never trigger standalone mobile
    /// notifications, Live Updates cards, or direct Bot unread badges.
    pub(crate) fn is_non_notification_bot_session(&self, session_id: &str) -> bool {
        if !self.feature_enabled.get_untracked() {
            return false;
        }
        let cache = self.cache.borrow();
        is_non_notification_bot_session(&cache, session_id)
    }

    /// Returns display name, 3D avatar, expression, and optional topic metadata
    /// for a session owned by a persistent Vibex Bot.
    pub(crate) fn live_metadata_for_session(&self, session_id: &str) -> Option<BotLiveMetadata> {
        if !self.feature_enabled.get_untracked() {
            return None;
        }
        let cache = self.cache.borrow();
        let bot_id = cache.session_to_bot.get(session_id)?;
        let status = cache.statuses.iter().find(|s| s.bot.id == *bot_id)?;
        let topic = cache
            .topics_by_bot
            .get(bot_id)
            .and_then(|topics| topics.iter().find(|t| t.session_id.as_str() == session_id));
        let is_home = status
            .bot
            .home_session_id
            .as_ref()
            .is_some_and(|home_id| home_id.as_str() == session_id)
            || topic.is_some_and(|t| t.is_home);
        let topic_title = if is_home {
            None
        } else {
            topic
                .map(|t| t.title.trim())
                .filter(|t| {
                    !t.is_empty()
                        && !is_default_bot_topic_title(t, &status.bot.name)
                        && !vibex_core::is_internal_provenance_envelope_text(t)
                })
                .map(str::to_owned)
        };
        let topic_preview = topic
            .and_then(|t| t.preview.as_deref())
            .and_then(vibex_core::sanitize_bot_preview_text);
        Some(BotLiveMetadata {
            bot_id: status.bot.id.as_str().to_owned(),
            bot_name: status.bot.name.clone(),
            avatar: status.bot.avatar.clone(),
            expression: status.expression,
            is_home,
            topic_title,
            topic_preview,
        })
    }

    /// Returns the preferred direct-topic session id for `bot_id`: the most
    /// recently selected topic when still known, falling back to `home_session_id`.
    pub(crate) fn preferred_session_for_bot(&self, bot_id: &str) -> Option<String> {
        let cache = self.cache.borrow();
        let status = cache
            .statuses
            .iter()
            .find(|status| status.bot.id.as_str() == bot_id)?;
        let selected = cache.selected_session_by_bot.get(&status.bot.id);
        let topics = cache
            .topics_by_bot
            .get(&status.bot.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        resolve_preferred_session_for_bot(status, topics, selected.map(String::as_str))
    }

    /// Resets all cached Bot projections and closes transient Bot sheets on disconnect/reset.
    pub(crate) fn reset(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.cancel_overview();
        self.cancel_bot_event_subscription();
        self.topics_refresh_seq.borrow_mut().clear();
        self.feature_enabled.set(false);
        self.excluded_ids.set(BotExcludedIds::default());
        self.seen_bot_activity_ms.borrow_mut().clear();
        self.local_unread_bots.borrow_mut().clear();
        self.local_unread_sessions.borrow_mut().clear();
        *self.active_session.borrow_mut() = None;
        *self.optimistic_running_session.borrow_mut() = None;
        *self.active_turn_activity_source.borrow_mut() = None;
        *self.activity_bot_id.borrow_mut() = None;
        self.room_messages_seq.borrow_mut().clear();
        for abort in std::mem::take(&mut *self.room_send_aborts.borrow_mut()).into_values() {
            abort.abort();
        }
        self.peer_direct_messages_seq.borrow_mut().clear();
        for abort in std::mem::take(&mut *self.peer_direct_send_aborts.borrow_mut()).into_values() {
            abort.abort();
        }
        *self.cache.borrow_mut() = BotCache::default();
        self.avatar_clock.set_active(false);
        self.sidebar_bots.set(Vec::new());
        self.sidebar_rooms.set(Vec::new());
        self.managed_session_badges.set(BTreeMap::new());
        self.needs_you_count.set(0);
        self.room_active.set(None);
        self.room_messages.set(Vec::new());
        self.room_streaming.set(Vec::new());
        self.room_loading.set(false);
        self.room_sending.set(false);
        self.room_error.set(None);
        self.room_settings_open.set(false);
        self.peer_direct_active.set(None);
        self.peer_direct_turns.set(Vec::new());
        self.peer_direct_loading.set(false);
        self.peer_direct_sending.set(false);
        self.peer_direct_error.set(None);
        self.create_busy.set(false);
        self.create_error.set(None);
        self.create_room_available_bots.set(Vec::new());
        self.create_room_busy.set(false);
        self.create_room_error.set(None);
        self.chat_banner.set(None);
        self.turn_activity.set(None);
        self.chat_busy.set(false);
        self.topics_error.set(None);
        self.activity_open.set(false);
        self.activity_bot_id_sig.set(SharedString::from(""));
        self.activity_bot_name.set(SharedString::from(""));
        self.activity_avatar_svg.set(None);
        self.activity_expression_label.set(SharedString::from(""));
        self.activity_description.set(SharedString::from(""));
        self.activity_is_paused.set(false);
        self.activity_authority_host_label
            .set(SharedString::from(""));
        self.activity_is_headless_server.set(false);
        self.activity_runtime_summary.set(SharedString::from(""));
        self.activity_autonomy_label.set(SharedString::from(""));
        self.activity_reply_style_label.set(SharedString::from(""));
        self.activity_execution_policy_label
            .set(SharedString::from(""));
        self.activity_routines.set(Vec::new());
        self.activity_waits.set(Vec::new());
        self.activity_authorized_projects.set(Vec::new());
        self.activity_managed_sessions.set(Vec::new());
        self.activity_needs_you.set(Vec::new());
        self.activity_today.set(BotTodaySummaryView::default());
        self.activity_workers.set(Vec::new());
        self.activity_items.set(Vec::new());
        self.activity_suggestions.set(Vec::new());
        self.activity_rooms.set(Vec::new());
        self.activity_dream.set(BotDreamSummaryView::default());
        self.activity_memory.set(BotMemorySummaryView::default());
        self.activity_busy.set(false);
        self.activity_error.set(None);
        self.inbox_open.set(false);
        self.inbox_items.set(Vec::new());
        self.inbox_busy.set(false);
        self.inbox_error.set(None);
    }

    /// Syncs the active Bot chat's current-turn timeline items so the top Bot
    /// header capsule can display the latest activity (and open full turn
    /// details on tap), restoring the Bot name when idle.
    pub(crate) fn sync_active_turn_activity(
        &self,
        session_id: &str,
        items: &[TimelineItem],
        is_working: bool,
        has_active_streaming: bool,
    ) {
        let slice_start = items
            .iter()
            .rposition(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
            .unwrap_or(0);
        *self.active_turn_activity_source.borrow_mut() = Some(ActiveTurnActivitySource {
            session_id: session_id.to_owned(),
            turn_items: items[slice_start..].to_vec(),
            is_working,
            has_active_streaming,
        });
        self.reproject_turn_activity();
    }

    /// Clears the active Bot header turn-activity pill (e.g. when viewing a
    /// standard non-Bot session).
    pub(crate) fn clear_turn_activity(&self) {
        *self.active_turn_activity_source.borrow_mut() = None;
        if self.turn_activity.with_untracked(Option::is_some) {
            self.turn_activity.set(None);
        }
    }

    fn reproject_turn_activity(&self) {
        if !self.feature_enabled.get_untracked() {
            if self.turn_activity.with_untracked(Option::is_some) {
                self.turn_activity.set(None);
            }
            return;
        }
        let active_session = self.active_session.borrow().clone();
        let source_guard = self.active_turn_activity_source.borrow();
        let target_session_id = match (active_session.as_deref(), source_guard.as_ref()) {
            (Some(active), _) => active.to_owned(),
            (None, Some(src)) => src.session_id.clone(),
            (None, None) => {
                drop(source_guard);
                if self.turn_activity.with_untracked(Option::is_some) {
                    self.turn_activity.set(None);
                }
                return;
            }
        };
        let matching_source = source_guard
            .as_ref()
            .filter(|src| src.session_id == target_session_id);
        let cache = self.cache.borrow();
        let Some(bot_id) = cache.session_to_bot.get(&target_session_id) else {
            drop(cache);
            drop(source_guard);
            if self.turn_activity.with_untracked(Option::is_some) {
                self.turn_activity.set(None);
            }
            return;
        };
        let Some(status) = cache.statuses.iter().find(|s| &s.bot.id == bot_id) else {
            drop(cache);
            drop(source_guard);
            if self.turn_activity.with_untracked(Option::is_some) {
                self.turn_activity.set(None);
            }
            return;
        };
        let topic_active_workers: Vec<BotWorkerSummary> = status
            .active_workers
            .iter()
            .filter(|worker| {
                worker
                    .parent_session_id
                    .as_ref()
                    .is_none_or(|pid| pid.as_str() == target_session_id)
            })
            .cloned()
            .collect();
        let has_pending_approval = status.needs_you.iter().any(|entry| {
            entry.approval_request_id.is_some() && entry.session_id.as_str() == target_session_id
        });
        drop(cache);

        let locale = copy::language().locale();
        let (turn_items, is_working, has_active_streaming) = match matching_source {
            Some(src) => (
                src.turn_items.as_slice(),
                src.is_working,
                src.has_active_streaming,
            ),
            None => (&[][..], false, false),
        };
        let summary = collect_bot_turn_tool_activities(turn_items, &topic_active_workers, locale);
        let show = !summary.items.is_empty()
            || summary.running_count > 0
            || (is_working && !has_active_streaming && !has_pending_approval);
        let next = if show {
            let is_working_indicator = is_working && !has_active_streaming;
            let is_turn_active = is_working || summary.running_count > 0 || has_pending_approval;
            let headline = summary.latest_headline(is_working_indicator, locale);
            Some(BotTurnActivityView {
                session_id: target_session_id,
                summary,
                is_working_indicator,
                is_turn_active,
                headline,
            })
        } else {
            None
        };
        drop(source_guard);

        if self.turn_activity.get_untracked() != next {
            self.turn_activity.set(next);
        }
    }

    /// Updates active-session highlights in the sidebar, clears local unread
    /// counters for the opened Bot/topic, remembers the selected direct topic,
    /// and refreshes the active Bot chat banner.
    pub(crate) fn sync_active_session(&self, active_session_id: Option<&str>) {
        let prev_active = self.active_session.borrow().clone();
        if prev_active.as_deref() != active_session_id {
            *self.active_turn_activity_source.borrow_mut() = None;
        }
        *self.active_session.borrow_mut() = active_session_id.map(str::to_owned);
        if let Some(sid) = active_session_id {
            self.local_unread_sessions.borrow_mut().remove(sid);
            let bot_id = {
                let mut cache = self.cache.borrow_mut();
                let owner = cache.session_to_bot.get(sid).cloned();
                if let Some(bot_id) = owner.as_ref()
                    && is_direct_topic_session(&cache, bot_id, sid)
                {
                    cache
                        .selected_session_by_bot
                        .insert(bot_id.clone(), sid.to_owned());
                }
                owner
            };
            if let Some(bot_id) = bot_id {
                // Only advance the seen watermark for the opened session so
                // opening one topic does not silence unread badges on sibling topics.
                let sessions = self.session_records.get_untracked();
                if let Some(opened) = sessions.iter().find(|s| s.id.as_str() == sid) {
                    let ts = opened.last_message_at_ms.max(opened.updated_at_ms);
                    self.seen_bot_activity_ms
                        .borrow_mut()
                        .insert(sid.to_owned(), ts);
                }
                let has_other_unread_topic = {
                    let cache = self.cache.borrow();
                    let local_sessions = self.local_unread_sessions.borrow();
                    local_sessions.iter().any(|(other_sid, count)| {
                        *count > 0
                            && other_sid != sid
                            && cache.session_to_bot.get(other_sid) == Some(&bot_id)
                    })
                };
                if !has_other_unread_topic {
                    self.local_unread_bots.borrow_mut().remove(bot_id.as_str());
                }
            }
        }
        self.reproject_overview();
    }

    /// Tracks a locally submitted turn so Bot sidebar rows and direct-topic rows
    /// immediately show their running state before `SessionUpdated(Running)` arrives.
    pub(crate) fn set_optimistic_running_session(&self, session_id: Option<String>) {
        let changed = {
            let mut slot = self.optimistic_running_session.borrow_mut();
            if *slot == session_id {
                false
            } else {
                *slot = session_id;
                true
            }
        };
        if changed && self.feature_enabled.get_untracked() {
            self.reproject_overview();
        }
    }

    /// Reconciles freshly loaded sessions and Desktop unread session ids against
    /// known Bot sessions so Bots and individual topics show unread badges.
    pub(crate) fn sync_sessions_and_unread(&self) {
        let sessions = self.session_records.get_untracked();
        let active_session = self.active_session.borrow().clone();
        let cache = self.cache.borrow();
        let mut seen = self.seen_bot_activity_ms.borrow_mut();
        let mut local_unread = self.local_unread_bots.borrow_mut();
        let mut local_unread_sessions = self.local_unread_sessions.borrow_mut();
        for session in &sessions {
            let Some(bot_id) = cache.session_to_bot.get(session.id.as_str()) else {
                continue;
            };
            if is_non_notification_bot_session(&cache, session.id.as_str()) {
                continue;
            }
            let ts = session.last_message_at_ms.max(session.updated_at_ms);
            let is_active = active_session.as_deref() == Some(session.id.as_str());
            match seen.get(session.id.as_str()).copied() {
                None => {
                    seen.insert(session.id.as_str().to_owned(), ts);
                }
                Some(prev) => {
                    if is_active {
                        if ts > prev {
                            seen.insert(session.id.as_str().to_owned(), ts);
                        }
                        local_unread.remove(bot_id.as_str());
                        local_unread_sessions.remove(session.id.as_str());
                    } else if session.last_message_at_ms > prev {
                        seen.insert(session.id.as_str().to_owned(), ts);
                        *local_unread.entry(bot_id.as_str().to_owned()).or_insert(0) += 1;
                        *local_unread_sessions
                            .entry(session.id.as_str().to_owned())
                            .or_insert(0) += 1;
                    }
                }
            }
        }
        drop(local_unread_sessions);
        drop(local_unread);
        drop(seen);
        drop(cache);
        self.reproject_overview();
    }

    /// Fetches all Bot statuses, global `Needs you` items, Bot rooms, Bot direct topics,
    /// and Bot session links from the paired host. Silently degrades when the host does
    /// not expose Bots or direct-topic RPCs.
    pub(crate) fn refresh_overview(&self, active_session_id: Option<String>) {
        if let Some(active) = active_session_id {
            *self.active_session.borrow_mut() = Some(active);
        }
        if !self.feature_enabled.get_untracked() {
            return;
        }
        // One overview fetch at a time; a request made while one runs is answered
        // by one trailing fetch.
        if self.overview_in_flight.get() {
            self.overview_dirty.set(true);
            return;
        }
        self.overview_in_flight.set(true);
        self.overview_dirty.set(false);
        if self.sidebar_bots.with_untracked(Vec::is_empty)
            && self.sidebar_rooms.with_untracked(Vec::is_empty)
        {
            self.overview_loading.set(true);
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let task = crate::runtime::handle()
            .spawn(async move { fetch_bot_overview(backend.as_ref()).await });
        *self.overview_abort.borrow_mut() = Some(task.abort_handle());
        detach(async move {
            let fetched = task.await;
            if controller.generation.get() != generation {
                // Cancelled by a reset; the reset already cleared the flags.
                return;
            }
            controller.overview_in_flight.set(false);
            controller.overview_loading.set(false);
            controller.overview_abort.borrow_mut().take();
            if !controller.alive.get() {
                return;
            }
            match fetched {
                Ok(Ok(OverviewFetch::Unsupported)) => {
                    *controller.cache.borrow_mut() = BotCache::default();
                    controller.excluded_ids.set(BotExcludedIds::default());
                    controller.reproject_overview();
                }
                Ok(Ok(OverviewFetch::Loaded {
                    statuses,
                    needs_you,
                    rooms,
                    topics_by_bot,
                    topics_supported,
                    session_to_bot,
                    session_kinds,
                    peer_instances,
                    remote_peer_bots,
                })) => {
                    let excluded = {
                        let mut cache = controller.cache.borrow_mut();
                        apply_overview_to_cache(
                            &mut cache,
                            statuses,
                            needs_you,
                            rooms,
                            topics_by_bot,
                            topics_supported,
                            session_to_bot,
                            session_kinds,
                            peer_instances,
                            remote_peer_bots,
                        )
                    };
                    if controller.excluded_ids.get_untracked() != excluded {
                        controller.excluded_ids.set(excluded);
                    }
                    controller.persist_overview();
                    controller.sync_sessions_and_unread();
                    if controller.inbox_open.get_untracked() {
                        controller.reproject_inbox();
                    }
                    controller.ensure_bot_event_subscription();
                }
                Ok(Err(_)) | Err(_) => {
                    // Keep last known good snapshot on transient network hiccups.
                }
            }
            if controller.overview_dirty.replace(false) {
                controller.refresh_overview(None);
            }
        });
    }

    /// Stops a running overview fetch and forgets any queued one.
    fn cancel_overview(&self) {
        if let Some(abort) = self.overview_abort.borrow_mut().take() {
            abort.abort();
        }
        if let Some(abort) = self.event_refresh_abort.borrow_mut().take() {
            abort.abort();
        }
        self.overview_in_flight.set(false);
        self.overview_dirty.set(false);
    }

    fn schedule_debounced_overview_refresh(&self) {
        if !self.feature_enabled.get_untracked() || !self.alive.get() {
            return;
        }
        if self.event_refresh_abort.borrow().is_some() {
            return;
        }
        let req_gen = self.generation.get();
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<()>();
        let timer = crate::runtime::handle().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let _ = tx.unbounded_send(());
        });
        *self.event_refresh_abort.borrow_mut() = Some(timer.abort_handle());
        let controller = self.clone();
        detach(async move {
            if rx.next().await.is_some() {
                controller.event_refresh_abort.borrow_mut().take();
                if controller.alive.get()
                    && controller.generation.get() == req_gen
                    && controller.feature_enabled.get_untracked()
                {
                    controller.refresh_overview(None);
                }
            }
        });
    }

    /// Whether a live `BotEvent` stream from the paired host is currently active.
    pub(crate) fn has_live_event_subscription(&self) -> bool {
        self.bot_events_abort.borrow().is_some()
    }

    /// Returns true when the freshly listed sessions include a Bot home
    /// workspace session that is not yet tracked in `excluded_ids`.
    pub(crate) fn has_unrecognized_bot_home_session(&self, sessions: &[AgentSession]) -> bool {
        let excluded = self.excluded_ids.get_untracked();
        sessions.iter().any(|session| {
            excluded.is_bot_home_workspace_session(session)
                && !excluded.session_ids.contains(session.id.as_str())
        })
    }

    /// Subscribes to live `BotEvent`s from the paired host so Bot metadata and
    /// direct-topic updates stay in sync without polling.
    fn ensure_bot_event_subscription(&self) {
        if !self.feature_enabled.get_untracked() || !self.alive.get() {
            return;
        }
        if self.bot_events_abort.borrow().is_some() {
            return;
        }
        let sub_gen = self.event_sub_generation.get();
        let backend = self.bot_backend.clone();
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<BotEvent>();
        let task = crate::runtime::handle().spawn(async move {
            let mut subscription = match backend.subscribe_bot_events() {
                Ok(sub) => sub,
                Err(_) => return,
            };
            while let Ok(Some(event)) = subscription.next().await {
                if tx.unbounded_send(event).is_err() {
                    break;
                }
            }
        });
        *self.bot_events_abort.borrow_mut() = Some(task.abort_handle());
        let controller = self.clone();
        detach(async move {
            while let Some(event) = rx.next().await {
                if !controller.alive.get()
                    || controller.event_sub_generation.get() != sub_gen
                    || !controller.feature_enabled.get_untracked()
                {
                    break;
                }
                controller.handle_bot_event(&event);
            }
            if controller.event_sub_generation.get() == sub_gen {
                controller.bot_events_abort.borrow_mut().take();
            }
        });
    }

    fn cancel_bot_event_subscription(&self) {
        self.event_sub_generation
            .set(self.event_sub_generation.get().wrapping_add(1));
        if let Some(abort) = self.bot_events_abort.borrow_mut().take() {
            abort.abort();
        }
    }

    fn handle_bot_event(&self, event: &BotEvent) {
        match event {
            BotEvent::BotExpressionChanged { bot_id, expression } => {
                // Apply expression transitions in-place to avoid firing a full
                // overview RPC burst on every turn state toggle.
                let patched = {
                    let mut cache = self.cache.borrow_mut();
                    if let Some(status) = cache.statuses.iter_mut().find(|s| &s.bot.id == bot_id) {
                        status.expression = *expression;
                        true
                    } else {
                        false
                    }
                };
                if patched {
                    self.reproject_overview();
                } else {
                    self.schedule_debounced_overview_refresh();
                }
            }
            BotEvent::BotUpdated { .. }
            | BotEvent::BotCreated { .. }
            | BotEvent::BotDeleted { .. }
            | BotEvent::ManagedSessionUpdated { .. }
            | BotEvent::NeedsYouUpdated { .. } => {
                self.schedule_debounced_overview_refresh();
            }
            BotEvent::PeerCollaborationUpdated { .. } => {
                self.schedule_debounced_overview_refresh();
                let active_peer = self.cache.borrow().active_peer_direct.clone();
                if let Some((iid, rbid)) = active_peer {
                    self.refresh_peer_direct_messages(iid, rbid);
                }
            }
            BotEvent::RoomReplyStreaming {
                room_id,
                bot_id,
                sender_label,
                text,
            } => {
                {
                    let mut cache = self.cache.borrow_mut();
                    let key = (room_id.clone(), bot_id.clone());
                    cache.room_settling.remove(&key);
                    cache
                        .room_streaming
                        .insert(key, (sender_label.clone(), text.clone()));
                    if !vibex_core::is_potential_bot_quiet_prefix(text)
                        && let Some(clean) = vibex_core::sanitize_bot_preview_text(text)
                    {
                        cache
                            .room_previews
                            .insert(room_id.clone(), format!("{sender_label}: {clean}"));
                    }
                }
                self.reproject_rooms();
            }
            BotEvent::RoomReplyCompleted { room_id, bot_id } => {
                let viewing = {
                    let mut cache = self.cache.borrow_mut();
                    let key = (room_id.clone(), bot_id.clone());
                    let viewing = cache.active_room_id.as_deref() == Some(room_id.as_str());
                    if viewing && cache.room_streaming.contains_key(&key) {
                        cache.room_settling.insert(key);
                    } else {
                        let had_visible_reply =
                            cache.room_streaming.remove(&key).is_none_or(|(_, text)| {
                                vibex_core::sanitize_bot_preview_text(&text).is_some()
                            });
                        cache.room_settling.remove(&key);
                        if !viewing && had_visible_reply {
                            *cache.room_unread.entry(room_id.clone()).or_insert(0) += 1;
                        }
                    }
                    viewing
                };
                self.reproject_rooms();
                self.refresh_room_messages(room_id.clone());
                if viewing {
                    self.schedule_debounced_overview_refresh();
                }
            }
            _ => {}
        }
    }

    /// Refreshes direct topics (`list_home_sessions`) for a single Bot without
    /// altering its currently selected topic session.
    pub(crate) fn refresh_topics_for_bot(&self, bot_id: BotId) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let req_gen = self.generation.get();
        let seq = {
            let mut map = self.topics_refresh_seq.borrow_mut();
            let entry = map.entry(bot_id.clone()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        };
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let req_bot_id = bot_id.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.list_home_sessions(req_bot_id).await })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
                || controller.topics_refresh_seq.borrow().get(&bot_id).copied() != Some(seq)
            {
                return;
            }
            match result {
                Ok(Ok(topics)) => {
                    let excluded = {
                        let mut cache = controller.cache.borrow_mut();
                        cache.topics_supported = true;
                        for topic in &topics {
                            cache
                                .session_to_bot
                                .insert(topic.session_id.as_str().to_owned(), bot_id.clone());
                            cache.session_kinds.insert(
                                topic.session_id.as_str().to_owned(),
                                vibex_core::BotSessionKind::Home,
                            );
                        }
                        cache.topics_by_bot.insert(bot_id.clone(), topics);
                        build_excluded_ids(&cache.statuses, &cache.session_to_bot)
                    };
                    if controller.excluded_ids.get_untracked() != excluded {
                        controller.excluded_ids.set(excluded);
                    }
                    controller.reproject_overview();
                }
                Ok(Err(err)) if is_direct_topics_unsupported(&err) => {
                    controller.cache.borrow_mut().topics_supported = false;
                    controller.reproject_overview();
                }
                Ok(Err(_)) | Err(_) => {
                    // Keep last known good topic list on transient errors.
                }
            }
        });
    }

    /// Switches directly to `session_id` belonging to `bot_id` and remembers it
    /// as that Bot's active direct topic.
    pub(crate) fn select_topic(
        &self,
        bot_id: &str,
        session_id: &str,
        nav: &BotNavigationCallbacks,
    ) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        self.topics_error.set(None);
        let mut cloud_open_req: Option<vibex_core::CloudAssistantOpenConversationRequest> = None;
        if let Ok(parsed_bot_id) = BotId::parse(bot_id) {
            let excluded = {
                let mut cache = self.cache.borrow_mut();
                if let Some(account_id) = cache
                    .statuses
                    .iter()
                    .find(|s| {
                        s.bot.id == parsed_bot_id
                            && s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant
                    })
                    .and_then(|s| s.bot.cloud_assistant_account_id.clone())
                    && let Ok(parsed_sid) = VibexSessionId::parse(session_id)
                {
                    cloud_open_req = Some(vibex_core::CloudAssistantOpenConversationRequest {
                        account_id,
                        remote_conversation_id: None,
                        session_id: Some(parsed_sid),
                        title: None,
                        preserve_archived: true,
                    });
                }
                cache
                    .selected_session_by_bot
                    .insert(parsed_bot_id.clone(), session_id.to_owned());
                cache
                    .session_to_bot
                    .insert(session_id.to_owned(), parsed_bot_id);
                cache
                    .session_kinds
                    .insert(session_id.to_owned(), vibex_core::BotSessionKind::Home);
                build_excluded_ids(&cache.statuses, &cache.session_to_bot)
            };
            if self.excluded_ids.get_untracked() != excluded {
                self.excluded_ids.set(excluded);
            }
        }
        self.local_unread_sessions.borrow_mut().remove(session_id);
        (nav.on_open_session)(session_id);
        if let Some(req) = cloud_open_req {
            let backend = self.bot_backend.clone();
            detach(async move {
                let _ = crate::runtime::handle()
                    .spawn(async move { backend.open_cloud_assistant_conversation(req).await })
                    .await;
            });
        }
    }

    /// Opens the target session for a `Needs you` card. When the target belongs
    /// to a Bot direct topic (main chat or side topic), selects that exact
    /// `session_id` rather than forcing `home_session_id`.
    pub(crate) fn open_needs_you_session(&self, session_id: &str, nav: &BotNavigationCallbacks) {
        let owner_bot = {
            let mut cache = self.cache.borrow_mut();
            resolve_needs_you_open(&mut cache, session_id)
        };
        if owner_bot.is_some() {
            self.local_unread_sessions.borrow_mut().remove(session_id);
        }
        (nav.on_open_session)(session_id);
    }

    /// Creates a new parallel side topic under `bot_id`, refreshes the topic
    /// list, and switches straight into the newly created topic.
    pub(crate) fn create_direct_topic(
        &self,
        bot_id: &str,
        title: Option<String>,
        nav: BotNavigationCallbacks,
    ) {
        if !self.feature_enabled.get_untracked() || self.chat_busy.get_untracked() {
            return;
        }
        let Ok(parsed) = BotId::parse(bot_id) else {
            return;
        };
        let req_gen = self.generation.get();
        self.chat_busy.set(true);
        self.topics_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let req_bot = parsed.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.create_direct_topic(req_bot, title).await })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
            {
                return;
            }
            controller.chat_busy.set(false);
            match result {
                Ok(Ok(session)) => {
                    let new_id = session.id.as_str().to_owned();
                    let excluded = {
                        let mut cache = controller.cache.borrow_mut();
                        cache.topics_supported = true;
                        cache.session_to_bot.insert(new_id.clone(), parsed.clone());
                        cache
                            .session_kinds
                            .insert(new_id.clone(), vibex_core::BotSessionKind::Home);
                        cache
                            .selected_session_by_bot
                            .insert(parsed.clone(), new_id.clone());
                        let entry = cache.topics_by_bot.entry(parsed.clone()).or_default();
                        if !entry.iter().any(|t| t.session_id == session.id) {
                            entry.push(BotHomeSessionSummary {
                                bot_id: parsed.clone(),
                                session_id: session.id.clone(),
                                is_home: false,
                                title: session.title.clone(),
                                state: session.display_state(),
                                unread_count: 0,
                                pending_attention_count: 0,
                                message_count: 0,
                                preview: None,
                                created_at_ms: session.created_at_ms,
                                updated_at_ms: session.updated_at_ms,
                                archived_at_ms: None,
                                pending_context_reset_at_ms: None,
                            });
                        }
                        build_excluded_ids(&cache.statuses, &cache.session_to_bot)
                    };
                    if controller.excluded_ids.get_untracked() != excluded {
                        controller.excluded_ids.set(excluded);
                    }
                    // Project sidebar immediately but defer `sync_active_session`
                    // until `on_reload_and_open_session` switches `SessionService.active`
                    // so the header never desyncs from the active message stream.
                    controller.reproject_overview();
                    (nav.on_reload_and_open_session)(new_id);
                }
                Ok(Err(err)) if is_direct_topics_unsupported(&err) => {
                    controller.cache.borrow_mut().topics_supported = false;
                    controller.reproject_overview();
                }
                Ok(Err(err)) => controller.topics_error.set(Some(err.message.into())),
                Err(err) => controller.topics_error.set(Some(err.to_string().into())),
            }
        });
    }

    /// Renames a Bot's parallel side topic.
    pub(crate) fn rename_direct_topic(&self, bot_id: &str, session_id: &str, new_title: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let trimmed = new_title.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let (Ok(parsed_bot), Ok(parsed_session)) =
            (BotId::parse(bot_id), VibexSessionId::parse(session_id))
        else {
            return;
        };
        let req_gen = self.generation.get();
        self.chat_busy.set(true);
        self.topics_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let req_bot = parsed_bot.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .rename_direct_topic(req_bot, parsed_session, trimmed)
                        .await
                })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
            {
                return;
            }
            controller.chat_busy.set(false);
            match result {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        if let Some(topics) = cache.topics_by_bot.get_mut(&parsed_bot)
                            && let Some(topic) =
                                topics.iter_mut().find(|t| t.session_id == updated.id)
                        {
                            topic.title = updated.title.clone();
                            topic.updated_at_ms = updated.updated_at_ms;
                        }
                    }
                    controller.reproject_overview();
                    controller.refresh_topics_for_bot(parsed_bot);
                }
                Ok(Err(err)) if is_direct_topics_unsupported(&err) => {
                    controller.cache.borrow_mut().topics_supported = false;
                    controller.reproject_overview();
                }
                Ok(Err(err)) => controller.topics_error.set(Some(err.message.into())),
                Err(err) => controller.topics_error.set(Some(err.to_string().into())),
            }
        });
    }

    /// Archives (`archived = true`) or restores (`archived = false`) a Bot's
    /// parallel side topic. When archiving the currently viewed side topic,
    /// navigates back to the Bot's main chat (`home_session_id`).
    pub(crate) fn archive_direct_topic(
        &self,
        bot_id: &str,
        session_id: &str,
        archived: bool,
        nav: BotNavigationCallbacks,
    ) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let (Ok(parsed_bot), Ok(parsed_session)) =
            (BotId::parse(bot_id), VibexSessionId::parse(session_id))
        else {
            return;
        };
        let req_gen = self.generation.get();
        let target_sid = session_id.to_owned();
        self.chat_busy.set(true);
        self.topics_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let req_bot = parsed_bot.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .archive_direct_topic(req_bot, parsed_session, archived)
                        .await
                })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
            {
                return;
            }
            controller.chat_busy.set(false);
            match result {
                Ok(Ok(updated)) => {
                    let fallback_home = {
                        let mut cache = controller.cache.borrow_mut();
                        apply_topic_archive_update(
                            &mut cache,
                            &parsed_bot,
                            &target_sid,
                            archived,
                            updated.archived_at_ms,
                            controller.active_session.borrow().as_deref(),
                        )
                    };
                    if let Some(home_id) = fallback_home {
                        (nav.on_open_session)(&home_id);
                    } else {
                        controller.reproject_overview();
                        if !archived {
                            // Unarchived topic becomes visible again in host session catalog.
                            (nav.on_reload_sessions)();
                        }
                    }
                    controller.refresh_topics_for_bot(parsed_bot);
                }
                Ok(Err(err)) if is_direct_topics_unsupported(&err) => {
                    controller.cache.borrow_mut().topics_supported = false;
                    controller.reproject_overview();
                }
                Ok(Err(err)) => controller.topics_error.set(Some(err.message.into())),
                Err(err) => controller.topics_error.set(Some(err.to_string().into())),
            }
        });
    }

    /// Permanently deletes an archived parallel side topic for a Bot. When the
    /// currently viewed side topic is deleted, navigates back to the Bot's main
    /// chat (`home_session_id`).
    pub(crate) fn delete_direct_topic(
        &self,
        bot_id: &str,
        session_id: &str,
        nav: BotNavigationCallbacks,
    ) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let (Ok(parsed_bot), Ok(parsed_session)) =
            (BotId::parse(bot_id), VibexSessionId::parse(session_id))
        else {
            return;
        };
        let req_gen = self.generation.get();
        let target_sid = session_id.to_owned();
        self.chat_busy.set(true);
        self.topics_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let req_bot = parsed_bot.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.delete_direct_topic(req_bot, parsed_session).await })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
            {
                return;
            }
            controller.chat_busy.set(false);
            match result {
                Ok(Ok(_)) => {
                    controller
                        .local_unread_sessions
                        .borrow_mut()
                        .remove(&target_sid);
                    let fallback_home = {
                        let mut cache = controller.cache.borrow_mut();
                        apply_topic_delete_update(
                            &mut cache,
                            &parsed_bot,
                            &target_sid,
                            controller.active_session.borrow().as_deref(),
                        )
                    };
                    if let Some(home_id) = fallback_home {
                        (nav.on_open_session)(&home_id);
                    } else {
                        controller.reproject_overview();
                    }
                    (nav.on_reload_sessions)();
                    controller.refresh_topics_for_bot(parsed_bot);
                }
                Ok(Err(err)) => controller.topics_error.set(Some(err.message.into())),
                Err(err) => controller.topics_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn reproject_overview(&self) {
        if !self.feature_enabled.get_untracked() {
            self.avatar_clock.set_active(false);
            self.sidebar_bots.set(Vec::new());
            self.sidebar_rooms.set(Vec::new());
            self.managed_session_badges.set(BTreeMap::new());
            self.needs_you_count.set(0);
            self.chat_banner.set(None);
            *self.active_turn_activity_source.borrow_mut() = None;
            self.turn_activity.set(None);
            self.room_active.set(None);
            self.room_messages.set(Vec::new());
            self.room_streaming.set(Vec::new());
            self.peer_direct_active.set(None);
            self.peer_direct_turns.set(Vec::new());
            self.create_room_available_bots.set(Vec::new());
            return;
        }
        let active_session = self.active_session.borrow().clone();
        let optimistic_running_session = self.optimistic_running_session.borrow().clone();
        let mut sessions = self.session_records.get_untracked();
        if let Some(pending_sid) = optimistic_running_session.as_deref()
            && let Some(session) = sessions
                .iter_mut()
                .find(|session| session.id.as_str() == pending_sid)
            && !matches!(
                session.state,
                AgentSessionState::Running | AgentSessionState::Initializing
            )
        {
            session.state = AgentSessionState::Running;
        }
        let unread_sessions = self.unread_sessions.get_untracked();
        let local_unread = self.local_unread_bots.borrow().clone();
        let local_unread_sessions = self.local_unread_sessions.borrow().clone();
        let order = self.bot_order.borrow().clone();
        let bot_tags = self.bot_tags.get_untracked();
        let cache = self.cache.borrow();
        let active_bot_id = active_session
            .as_deref()
            .and_then(|sid| cache.session_to_bot.get(sid))
            .cloned();
        let locale = copy::language().locale();
        let ordered_statuses = apply_bot_order(&cache.statuses, &order);
        let mut sidebar_rows = project_sidebar_rows(
            &ordered_statuses,
            active_bot_id.as_ref(),
            active_session.as_deref(),
            &cache.session_to_bot,
            &cache.session_kinds,
            &cache.topics_by_bot,
            cache.topics_supported,
            &sessions,
            &unread_sessions,
            &local_unread,
            &local_unread_sessions,
            &bot_tags,
            locale,
        );
        let linked_rows = project_linked_sidebar_rows(
            &cache.peer_instances,
            &cache.remote_peer_bots,
            cache.active_peer_direct.as_ref(),
            locale,
        );
        let has_linked_bots = !linked_rows.is_empty();
        sidebar_rows.extend(linked_rows);
        let mut banner = active_bot_id.as_ref().and_then(|bot_id| {
            cache
                .statuses
                .iter()
                .find(|status| &status.bot.id == bot_id)
                .map(|status| {
                    let topics = project_bot_direct_topics(
                        status,
                        cache
                            .topics_by_bot
                            .get(bot_id)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]),
                        active_session.as_deref(),
                        &sessions,
                        &unread_sessions,
                        &local_unread_sessions,
                        locale,
                    );
                    project_chat_banner(
                        status,
                        active_session.as_deref(),
                        topics,
                        cache.topics_supported,
                        locale,
                    )
                })
        });
        if let Some(pending_sid) = optimistic_running_session.as_deref() {
            let pending_bot_id = cache.session_to_bot.get(pending_sid).map(|id| id.as_str());
            for row in &mut sidebar_rows {
                if row.is_paused {
                    continue;
                }
                let mut matched = pending_bot_id == Some(row.bot_id.as_str());
                for topic in &mut row.topics {
                    if topic.session_id == pending_sid {
                        topic.is_running = true;
                        matched = true;
                    }
                }
                if matched {
                    row.is_running = true;
                    row.is_quota_limited = false;
                }
            }
            if let Some(banner) = banner.as_mut()
                && !banner.is_paused
            {
                for topic in &mut banner.topics {
                    if topic.session_id == pending_sid {
                        topic.is_running = true;
                    }
                }
            }
        }
        let managed_badges = project_managed_session_badges(&ordered_statuses);
        let total_needs_you = cache.needs_you.len();
        let has_bots = !cache.statuses.is_empty() || has_linked_bots;
        drop(cache);

        self.avatar_clock.set_active(has_bots);
        self.sidebar_bots.set(sidebar_rows);
        if self.managed_session_badges.get_untracked() != managed_badges {
            self.managed_session_badges.set(managed_badges);
        }
        self.needs_you_count.set(total_needs_you);
        self.chat_banner.set(banner);
        self.reproject_turn_activity();
        self.reproject_rooms();
        self.reproject_peer_direct();
        if self.activity_open.get_untracked() {
            self.reproject_activity_needs_you();
        }
    }

    fn reproject_peer_direct(&self) {
        if !self.feature_enabled.get_untracked() {
            self.peer_direct_active.set(None);
            self.peer_direct_turns.set(Vec::new());
            self.peer_direct_sending.set(false);
            return;
        }
        let locale = copy::language().locale();
        let cache = self.cache.borrow();
        let (active_view, turns_view, sending_now) =
            if let Some((ref iid, ref rbid)) = cache.active_peer_direct {
                let key = (iid.clone(), rbid.clone());
                let peer = cache.peer_instances.iter().find(|p| p.instance_id == *iid);
                let remote_bot = cache
                    .remote_peer_bots
                    .get(iid)
                    .and_then(|bots| bots.iter().find(|b| &b.bot_id == rbid));
                let row_bot_id = encode_linked_bot_row_id(iid, rbid);
                let online = peer.is_some_and(|p| p.online);
                let is_paused = remote_bot.is_some_and(|b| b.paused);
                let expression = if !online || is_paused {
                    BotExpressionState::Paused
                } else {
                    BotExpressionState::Idle
                };
                let avatar = resolve_linked_bot_avatar(&row_bot_id, remote_bot);
                let peer_name = peer
                    .map(|p| p.display_name.clone())
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| iid.clone());
                let remote_bot_name = remote_bot
                    .map(|b| b.name.clone())
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| rbid.as_str().to_owned());
                let description = remote_bot
                    .map(|b| b.description.trim().to_owned())
                    .unwrap_or_default();
                let active_view = PeerDirectChatActiveView {
                    row_bot_id,
                    instance_id: iid.clone(),
                    peer_name,
                    remote_bot_id: rbid.as_str().to_owned(),
                    remote_bot_name,
                    description,
                    avatar_svg: Some(bot_avatar_svg(&avatar, expression)),
                    online,
                    is_paused,
                };
                let mut turns = cache
                    .peer_direct_messages_cache
                    .get(&key)
                    .map(|msgs| project_peer_direct_turns(msgs, locale))
                    .unwrap_or_default();
                if let Some(optimistic) = cache.peer_direct_optimistic_turns.get(&key) {
                    turns.extend(optimistic.iter().cloned());
                }
                let sending_now = cache.sending_peer_direct_keys.contains(&key);
                (Some(active_view), turns, sending_now)
            } else {
                (None, Vec::new(), false)
            };
        drop(cache);

        self.peer_direct_active.set(active_view);
        self.peer_direct_turns.set(turns_view);
        self.peer_direct_sending.set(sending_now);
    }

    pub(crate) fn open_peer_direct_chat(&self, instance_id: &str, remote_bot_id: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Ok(parsed_bot) = BotId::parse(remote_bot_id) else {
            return;
        };
        let key = (instance_id.to_owned(), parsed_bot.clone());
        let has_cache = {
            let mut cache = self.cache.borrow_mut();
            cache.active_room_id = None;
            cache.active_peer_direct = Some(key.clone());
            cache.peer_direct_messages_cache.contains_key(&key)
        };
        self.peer_direct_error.set(None);
        self.peer_direct_loading.set(!has_cache);
        self.reproject_overview();
        self.refresh_peer_direct_messages(instance_id.to_owned(), parsed_bot);
    }

    pub(crate) fn refresh_peer_direct_messages(&self, instance_id: String, remote_bot_id: BotId) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let req_gen = self.generation.get();
        let key = (instance_id.clone(), remote_bot_id.clone());
        let seq = {
            let mut map = self.peer_direct_messages_seq.borrow_mut();
            let entry = map.entry(key.clone()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        };
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let fetch_iid = instance_id.clone();
        let fetch_rbid = remote_bot_id.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .list_peer_direct_messages(fetch_iid, fetch_rbid)
                        .await
                })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
                || controller
                    .peer_direct_messages_seq
                    .borrow()
                    .get(&key)
                    .copied()
                    != Some(seq)
            {
                return;
            }
            let is_active = controller.cache.borrow().active_peer_direct.as_ref() == Some(&key);
            if is_active {
                controller.peer_direct_loading.set(false);
            }
            match result {
                Ok(Ok(messages)) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        cache.peer_direct_messages_cache.insert(key, messages);
                    }
                    controller.reproject_peer_direct();
                }
                Ok(Err(err)) if is_active => {
                    controller.peer_direct_error.set(Some(err.message.into()));
                }
                Err(err) if is_active => {
                    controller
                        .peer_direct_error
                        .set(Some(err.to_string().into()));
                }
                _ => {}
            }
        });
    }

    pub(crate) fn send_peer_direct_message(
        &self,
        instance_id: &str,
        remote_bot_id: &str,
        text: &str,
    ) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(parsed_bot) = BotId::parse(remote_bot_id) else {
            return;
        };
        let key = (instance_id.to_owned(), parsed_bot.clone());
        let remote_bot_name = {
            let cache = self.cache.borrow();
            cache
                .remote_peer_bots
                .get(instance_id)
                .and_then(|bots| bots.iter().find(|b| b.bot_id == parsed_bot))
                .map(|b| b.name.clone())
                .unwrap_or_else(|| parsed_bot.as_str().to_owned())
        };
        let req_gen = self.generation.get();
        let opt_seq = self.peer_direct_optimistic_seq.get().wrapping_add(1);
        self.peer_direct_optimistic_seq.set(opt_seq);
        let opt_id = format!("opt-peer-{opt_seq}");
        let now_ms = now_utc_ms();
        {
            let mut cache = self.cache.borrow_mut();
            cache.sending_peer_direct_keys.insert(key.clone());
            cache
                .peer_direct_optimistic_turns
                .entry(key.clone())
                .or_default()
                .push(PeerDirectChatTurnView {
                    id: opt_id.clone(),
                    prompt_text: trimmed.to_owned(),
                    reply_text: None,
                    error_text: None,
                    status_label: None,
                    pending: true,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                });
        }
        self.peer_direct_error.set(None);
        self.reproject_peer_direct();

        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let request = SendPeerDirectChatRequest {
            instance_id: instance_id.to_owned(),
            remote_bot_id: parsed_bot.clone(),
            remote_bot_name,
            text: trimmed.to_owned(),
        };
        let task = crate::runtime::handle()
            .spawn(async move { backend.send_peer_direct_message(request).await });
        if let Some(prev) = self
            .peer_direct_send_aborts
            .borrow_mut()
            .insert(key.clone(), task.abort_handle())
        {
            prev.abort();
        }
        let iid_owned = instance_id.to_owned();
        detach(async move {
            let result = task.await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
            {
                return;
            }
            controller.peer_direct_send_aborts.borrow_mut().remove(&key);
            {
                let mut cache = controller.cache.borrow_mut();
                cache.sending_peer_direct_keys.remove(&key);
                if let Some(list) = cache.peer_direct_optimistic_turns.get_mut(&key) {
                    list.retain(|turn| turn.id != opt_id);
                    if list.is_empty() {
                        cache.peer_direct_optimistic_turns.remove(&key);
                    }
                }
                if let Ok(Ok(ref message)) = result {
                    let entries = cache
                        .peer_direct_messages_cache
                        .entry(key.clone())
                        .or_default();
                    if let Some(existing) = entries.iter_mut().find(|m| m.id == message.id) {
                        *existing = message.clone();
                    } else {
                        entries.push(message.clone());
                    }
                }
            }
            match result {
                Ok(Ok(_)) => {
                    controller.reproject_peer_direct();
                    controller.refresh_peer_direct_messages(iid_owned, parsed_bot);
                }
                Ok(Err(err)) => {
                    controller.peer_direct_error.set(Some(err.message.into()));
                    controller.reproject_peer_direct();
                }
                Err(err) => {
                    controller
                        .peer_direct_error
                        .set(Some(err.to_string().into()));
                    controller.reproject_peer_direct();
                }
            }
        });
    }

    pub(crate) fn clear_peer_direct_messages(&self, instance_id: &str, remote_bot_id: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Ok(parsed_bot) = BotId::parse(remote_bot_id) else {
            return;
        };
        let req_gen = self.generation.get();
        let key = (instance_id.to_owned(), parsed_bot.clone());
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let iid = instance_id.to_owned();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.clear_peer_direct_messages(iid, parsed_bot).await })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
            {
                return;
            }
            match result {
                Ok(Ok(_)) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        cache
                            .peer_direct_messages_cache
                            .insert(key.clone(), Vec::new());
                        cache.peer_direct_optimistic_turns.remove(&key);
                    }
                    controller.peer_direct_error.set(None);
                    controller.reproject_peer_direct();
                }
                Ok(Err(err)) => {
                    controller.peer_direct_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    controller
                        .peer_direct_error
                        .set(Some(err.to_string().into()));
                }
            }
        });
    }

    fn reproject_rooms(&self) {
        if !self.feature_enabled.get_untracked() {
            self.sidebar_rooms.set(Vec::new());
            self.room_active.set(None);
            self.room_messages.set(Vec::new());
            self.room_streaming.set(Vec::new());
            self.room_sending.set(false);
            self.create_room_available_bots.set(Vec::new());
            return;
        }
        let locale = copy::language().locale();
        let order = self.bot_order.borrow().clone();
        let cache = self.cache.borrow();
        let ordered_statuses = apply_bot_order(&cache.statuses, &order);
        let status_by_id: BTreeMap<&str, &BotStatusSnapshot> = ordered_statuses
            .iter()
            .map(|s| (s.bot.id.as_str(), s))
            .collect();

        let available_bots: Vec<BotRoomMemberView> = ordered_statuses
            .iter()
            .map(|status| member_view_from_status(status, false, locale))
            .collect();

        let active_room_id = cache.active_room_id.clone();
        let sidebar_rooms: Vec<BotRoomSidebarRowView> = cache
            .rooms
            .iter()
            .map(|room| {
                let members = project_room_members(room, &status_by_id, locale);
                let streaming_label = cache
                    .room_streaming
                    .iter()
                    .find(|((rid, _), _)| rid == &room.id)
                    .map(|(_, (label, _))| label.clone());
                let is_sending = cache.sending_room_ids.contains(&room.id);
                let is_running = streaming_label.is_some() || is_sending;
                let needs_you_count: usize = room
                    .member_bot_ids
                    .iter()
                    .filter_map(|id| status_by_id.get(id.as_str()))
                    .map(|s| s.needs_you.len())
                    .sum();
                let preview = cache
                    .room_previews
                    .get(&room.id)
                    .cloned()
                    .or_else(|| {
                        cache
                            .room_messages_cache
                            .get(&room.id)
                            .and_then(|msgs| msgs.last())
                            .map(format_room_preview)
                    })
                    .unwrap_or_default();
                let unread_count = if active_room_id.as_deref() == Some(room.id.as_str()) {
                    0
                } else {
                    cache.room_unread.get(&room.id).copied().unwrap_or(0)
                };
                BotRoomSidebarRowView {
                    room_id: room.id.clone(),
                    title: room.title.clone(),
                    members,
                    lead_bot_id: room.lead_bot_id.as_str().to_owned(),
                    reply_mode: room_reply_mode_to_view(room.reply_mode),
                    preview,
                    streaming_label,
                    updated_at_ms: room.updated_at_ms,
                    unread_count,
                    is_running,
                    needs_you_count,
                    active: active_room_id.as_deref() == Some(room.id.as_str()),
                }
            })
            .collect();

        let (active_view, messages_view, streaming_view, sending_now) = if let Some(ref rid) =
            active_room_id
            && let Some(room) = cache.rooms.iter().find(|r| &r.id == rid)
        {
            let members = project_room_members(room, &status_by_id, locale);
            let member_id_set: BTreeSet<&str> =
                room.member_bot_ids.iter().map(|id| id.as_str()).collect();
            let available_to_add: Vec<BotRoomMemberView> = ordered_statuses
                .iter()
                .filter(|s| !member_id_set.contains(s.bot.id.as_str()))
                .map(|s| member_view_from_status(s, false, locale))
                .collect();
            let unreachable_labels = cache.room_unreachable.get(rid).cloned().unwrap_or_default();
            let active_view = BotRoomActiveView {
                room_id: room.id.clone(),
                title: room.title.clone(),
                lead_bot_id: room.lead_bot_id.as_str().to_owned(),
                last_addressed_bot_id: room
                    .last_addressed_bot_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned()),
                reply_mode: room_reply_mode_to_view(room.reply_mode),
                members,
                available_to_add,
                unreachable_labels,
            };
            let mut messages_view: Vec<BotRoomMessageView> = cache
                .room_messages_cache
                .get(rid)
                .map(|msgs| {
                    msgs.iter()
                        .map(|msg| project_room_message(msg, &status_by_id))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(optimistic) = cache.room_optimistic_messages.get(rid) {
                messages_view.extend(optimistic.iter().cloned());
            }
            let streaming_view: Vec<BotRoomStreamingReplyView> = cache
                .room_streaming
                .iter()
                .filter(|((stream_rid, _), _)| stream_rid == rid)
                .map(|((_, bot_id), (sender_label, text))| {
                    let avatar_svg = status_by_id
                        .get(bot_id.as_str())
                        .map(|s| bot_avatar_svg(&s.bot.avatar, s.expression));
                    BotRoomStreamingReplyView {
                        room_id: rid.clone(),
                        bot_id: bot_id.as_str().to_owned(),
                        sender_label: sender_label.clone(),
                        avatar_svg,
                        text: text.clone(),
                    }
                })
                .collect();
            let sending_now = cache.sending_room_ids.contains(rid);
            (
                Some(active_view),
                messages_view,
                streaming_view,
                sending_now,
            )
        } else {
            (None, Vec::new(), Vec::new(), false)
        };
        drop(cache);

        self.create_room_available_bots.set(available_bots);
        self.sidebar_rooms.set(sidebar_rooms);
        self.room_active.set(active_view);
        self.room_messages.set(messages_view);
        self.room_streaming.set(streaming_view);
        self.room_sending.set(sending_now);
    }

    pub(crate) fn open_room(&self, room_id: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let has_cache = {
            let mut cache = self.cache.borrow_mut();
            cache.active_peer_direct = None;
            cache.active_room_id = Some(room_id.to_owned());
            cache.room_unread.remove(room_id);
            let stale: Vec<(String, BotId)> = cache
                .room_settling
                .iter()
                .filter(|(rid, _)| rid != room_id)
                .cloned()
                .collect();
            for key in stale {
                cache.room_settling.remove(&key);
                cache.room_streaming.remove(&key);
            }
            cache.room_messages_cache.contains_key(room_id)
        };
        self.room_error.set(None);
        self.room_loading.set(!has_cache);
        self.reproject_overview();
        self.refresh_room_messages(room_id.to_owned());
    }

    pub(crate) fn refresh_room_messages(&self, room_id: String) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let req_gen = self.generation.get();
        let seq = {
            let mut map = self.room_messages_seq.borrow_mut();
            let entry = map.entry(room_id.clone()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        };
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let fetch_rid = room_id.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.list_bot_room_messages(fetch_rid, Some(100)).await })
                .await;
            if !controller.alive.get()
                || controller.generation.get() != req_gen
                || !controller.feature_enabled.get_untracked()
                || controller.room_messages_seq.borrow().get(&room_id).copied() != Some(seq)
            {
                return;
            }
            let is_active =
                controller.cache.borrow().active_room_id.as_deref() == Some(room_id.as_str());
            if is_active {
                controller.room_loading.set(false);
            }
            if let Ok(Ok(messages)) = result {
                {
                    let mut cache = controller.cache.borrow_mut();
                    if let Some(last) = messages.last() {
                        cache
                            .room_previews
                            .insert(room_id.clone(), format_room_preview(last));
                    }
                    let settled: Vec<(String, BotId)> = cache
                        .room_settling
                        .iter()
                        .filter(|(rid, _)| rid == &room_id)
                        .cloned()
                        .collect();
                    for key in settled {
                        cache.room_settling.remove(&key);
                        cache.room_streaming.remove(&key);
                    }
                    let sending = cache.sending_room_ids.contains(&room_id);
                    if !sending {
                        cache.room_optimistic_messages.remove(&room_id);
                    } else if let Some(opt_list) = cache.room_optimistic_messages.get_mut(&room_id)
                    {
                        opt_list.retain(|opt| {
                            !messages.iter().any(|persisted| {
                                persisted.sender_kind == BotRoomSenderKind::User
                                    && persisted.text.trim() == opt.text.trim()
                            })
                        });
                    }
                    cache.room_messages_cache.insert(room_id.clone(), messages);
                }
                controller.reproject_rooms();
            }
        });
    }

    pub(crate) fn send_room_message(&self, room_id: &str, text: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let optimistic_seq = self.room_optimistic_seq.get().wrapping_add(1);
        self.room_optimistic_seq.set(optimistic_seq);
        let opt_id = format!("optimistic-room-{optimistic_seq}");
        let optimistic_msg = BotRoomMessageView {
            id: opt_id.clone(),
            sender_kind: BotRoomSenderKindView::User,
            sender_bot_id: None,
            sender_label: copy::text("You", "我", "我").to_owned(),
            sender_avatar_svg: None,
            text: trimmed.to_owned(),
            routed_bot_names: Vec::new(),
            created_at_ms: Utc::now().timestamp_millis(),
            pending: true,
        };
        {
            let mut cache = self.cache.borrow_mut();
            cache.sending_room_ids.insert(room_id.to_owned());
            cache.room_unreachable.remove(room_id);
            cache
                .room_previews
                .insert(room_id.to_owned(), trimmed.to_owned());
            cache
                .room_optimistic_messages
                .entry(room_id.to_owned())
                .or_default()
                .push(optimistic_msg);
        }
        self.room_error.set(None);
        self.reproject_rooms();

        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let rid = room_id.to_owned();
        let send_rid = rid.clone();
        let outgoing = trimmed.to_owned();
        let task = crate::runtime::handle().spawn(async move {
            backend
                .route_bot_room_message(send_rid, "Owner (Mobile)".to_owned(), outgoing, Vec::new())
                .await
        });
        let abort = task.abort_handle();
        if let Some(prev) = self
            .room_send_aborts
            .borrow_mut()
            .insert(rid.clone(), abort)
        {
            prev.abort();
        }
        detach(async move {
            let result = task.await;
            if !controller.alive.get() {
                return;
            }
            controller.room_send_aborts.borrow_mut().remove(&rid);
            {
                let mut cache = controller.cache.borrow_mut();
                cache.sending_room_ids.remove(&rid);
                if let Some(opt) = cache.room_optimistic_messages.get_mut(&rid) {
                    opt.retain(|m| m.id != opt_id);
                    if opt.is_empty() {
                        cache.room_optimistic_messages.remove(&rid);
                    }
                }
            }
            match result {
                Ok(Ok(outcome)) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        if outcome.unreachable_members.is_empty() {
                            cache.room_unreachable.remove(&rid);
                        } else {
                            let labels: Vec<String> = outcome
                                .unreachable_members
                                .iter()
                                .map(|m| {
                                    if let Some(inst) = &m.instance_id {
                                        format!("{}@{}", m.bot_id.as_str(), inst.as_str())
                                    } else {
                                        m.bot_id.as_str().to_owned()
                                    }
                                })
                                .collect();
                            cache.room_unreachable.insert(rid.clone(), labels);
                        }
                    }
                    controller.reproject_rooms();
                    controller.refresh_room_messages(rid);
                    controller.schedule_debounced_overview_refresh();
                }
                Ok(Err(err)) => {
                    controller.room_error.set(Some(err.message.into()));
                    controller.reproject_rooms();
                }
                Err(err) if err.is_cancelled() => {
                    controller.reproject_rooms();
                }
                Err(err) => {
                    controller.room_error.set(Some(err.to_string().into()));
                    controller.reproject_rooms();
                }
            }
        });
    }

    pub(crate) fn stop_room(&self, room_id: &str) {
        if let Some(abort) = self.room_send_aborts.borrow_mut().remove(room_id) {
            abort.abort();
        }
        let session_ids: Vec<VibexSessionId> = {
            let mut cache = self.cache.borrow_mut();
            cache.sending_room_ids.remove(room_id);
            cache.room_streaming.retain(|(rid, _), _| rid != room_id);
            cache.room_settling.retain(|(rid, _)| rid != room_id);
            cache.room_optimistic_messages.remove(room_id);
            cache
                .rooms
                .iter()
                .find(|r| r.id == room_id)
                .map(|room| {
                    room.member_bot_ids
                        .iter()
                        .filter_map(|bot_id| {
                            cache
                                .statuses
                                .iter()
                                .find(|s| &s.bot.id == bot_id)
                                .and_then(|s| s.bot.home_session_id.clone())
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        self.reproject_rooms();
        if !session_ids.is_empty() {
            let agent_backend = self.agent_backend.clone();
            detach(async move {
                let _ = crate::runtime::handle()
                    .spawn(async move {
                        for sid in session_ids {
                            let _ = agent_backend.interrupt(MutationRequest::new(sid)).await;
                        }
                    })
                    .await;
            });
        }
    }

    fn update_room(&self, request: UpdateBotRoomRequest) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        self.room_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.update_bot_room(request).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            match result {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        if let Some(existing) = cache.rooms.iter_mut().find(|r| r.id == updated.id)
                        {
                            *existing = updated;
                        } else {
                            cache.rooms.push(updated);
                        }
                    }
                    controller.reproject_rooms();
                    controller.schedule_debounced_overview_refresh();
                }
                Ok(Err(err)) => {
                    controller.room_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    controller.room_error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    pub(crate) fn rename_room(&self, room_id: &str, title: &str) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        self.update_room(UpdateBotRoomRequest {
            room_id: room_id.to_owned(),
            title: Some(trimmed.to_owned()),
            member_bot_ids: None,
            member_refs: None,
            lead_bot_id: None,
            reply_mode: None,
        });
    }

    pub(crate) fn set_room_reply_mode(&self, room_id: &str, mode: BotRoomReplyModeView) {
        self.update_room(UpdateBotRoomRequest {
            room_id: room_id.to_owned(),
            title: None,
            member_bot_ids: None,
            member_refs: None,
            lead_bot_id: None,
            reply_mode: Some(room_reply_mode_from_view(mode)),
        });
    }

    pub(crate) fn set_room_lead(&self, room_id: &str, bot_id: &str) {
        let Ok(parsed) = BotId::parse(bot_id) else {
            return;
        };
        let is_cloud = {
            let cache = self.cache.borrow();
            cache.statuses.iter().any(|s| {
                s.bot.id == parsed
                    && s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant
            })
        };
        if is_cloud {
            return;
        }
        self.update_room(UpdateBotRoomRequest {
            room_id: room_id.to_owned(),
            title: None,
            member_bot_ids: None,
            member_refs: None,
            lead_bot_id: Some(parsed),
            reply_mode: None,
        });
    }

    pub(crate) fn add_room_member(&self, room_id: &str, bot_id: &str) {
        let Ok(parsed) = BotId::parse(bot_id) else {
            return;
        };
        let Some((mut members, member_refs)) = ({
            let cache = self.cache.borrow();
            cache.rooms.iter().find(|r| r.id == room_id).map(|room| {
                let mut refs = if room.member_refs.is_empty() {
                    None
                } else {
                    Some(room.member_refs.clone())
                };
                if let Some(ref mut list) = refs
                    && !list.iter().any(|r| !r.is_remote() && r.bot_id == parsed)
                {
                    list.push(QualifiedBotRef::local(parsed.clone()));
                }
                (room.member_bot_ids.clone(), refs)
            })
        }) else {
            return;
        };
        if !members.contains(&parsed) {
            members.push(parsed);
        }
        self.update_room(UpdateBotRoomRequest {
            room_id: room_id.to_owned(),
            title: None,
            member_bot_ids: Some(members),
            member_refs,
            lead_bot_id: None,
            reply_mode: None,
        });
    }

    pub(crate) fn remove_room_member(&self, room_id: &str, bot_id: &str) {
        let Some((next_members, next_refs, next_lead)) = ({
            let cache = self.cache.borrow();
            cache
                .rooms
                .iter()
                .find(|r| r.id == room_id)
                .and_then(|room| {
                    let effective_len = room.effective_member_refs().len();
                    if effective_len <= 1 {
                        return None;
                    }
                    let next_members: Vec<BotId> = room
                        .member_bot_ids
                        .iter()
                        .filter(|id| id.as_str() != bot_id)
                        .cloned()
                        .collect();
                    let next_refs = if room.member_refs.is_empty() {
                        None
                    } else {
                        Some(
                            room.member_refs
                                .iter()
                                .filter(|r| r.bot_id.as_str() != bot_id)
                                .cloned()
                                .collect::<Vec<_>>(),
                        )
                    };
                    let next_lead = if room.lead_bot_id.as_str() == bot_id {
                        next_members.first().cloned()
                    } else {
                        None
                    };
                    Some((next_members, next_refs, next_lead))
                })
        }) else {
            return;
        };
        self.update_room(UpdateBotRoomRequest {
            room_id: room_id.to_owned(),
            title: None,
            member_bot_ids: Some(next_members),
            member_refs: next_refs,
            lead_bot_id: next_lead,
            reply_mode: None,
        });
    }

    pub(crate) fn delete_room(&self, room_id: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        if let Some(abort) = self.room_send_aborts.borrow_mut().remove(room_id) {
            abort.abort();
        }
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let rid = room_id.to_owned();
        let del_rid = rid.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.delete_bot_room(del_rid).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            match result {
                Ok(Ok(())) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        cache.rooms.retain(|r| r.id != rid);
                        cache.room_messages_cache.remove(&rid);
                        cache.room_optimistic_messages.remove(&rid);
                        cache.room_previews.remove(&rid);
                        cache.room_unread.remove(&rid);
                        cache.room_unreachable.remove(&rid);
                        cache.sending_room_ids.remove(&rid);
                        cache.room_streaming.retain(|(r, _), _| r != &rid);
                        cache.room_settling.retain(|(r, _)| r != &rid);
                        if cache.active_room_id.as_deref() == Some(rid.as_str()) {
                            cache.active_room_id = None;
                        }
                    }
                    controller.room_settings_open.set(false);
                    controller.reproject_rooms();
                    controller.schedule_debounced_overview_refresh();
                }
                Ok(Err(err)) => {
                    controller.room_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    controller.room_error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    /// Builds the mobile-native `NewBotRoomHost` wired into the unified creation page.
    pub(crate) fn new_bot_room_host(&self, on_created_room: Rc<dyn Fn(String)>) -> NewBotRoomHost {
        NewBotRoomHost {
            enabled: self.feature_enabled,
            available_bots: self.create_room_available_bots,
            title: self.create_room_title,
            selected_bot_ids: self.create_room_member_ids,
            lead_bot_id: self.create_room_lead_bot_id,
            reply_mode: self.create_room_reply_mode,
            busy: self.create_room_busy,
            error: self.create_room_error,
            render_avatar: Some(self.avatar_renderer()),
            on_create: {
                let controller = self.clone();
                Rc::new(move || controller.submit_create_room(on_created_room.clone()))
            },
        }
    }

    fn submit_create_room(&self, on_created_room: Rc<dyn Fn(String)>) {
        if !self.feature_enabled.get_untracked() || self.create_room_busy.get_untracked() {
            return;
        }
        let selected_raw = self.create_room_member_ids.get_untracked();
        let member_bot_ids: Vec<BotId> = selected_raw
            .iter()
            .filter_map(|raw| BotId::parse(raw.as_str()).ok())
            .collect();
        if member_bot_ids.is_empty() {
            self.create_room_error.set(Some(
                copy::text(
                    "Select at least one Bot",
                    "请至少选择一个 Bot",
                    "請至少選擇一個 Bot",
                )
                .into(),
            ));
            return;
        }
        let raw_title = self.create_room_title.get_untracked().trim().to_owned();
        let title = if !raw_title.is_empty() {
            raw_title
        } else {
            let names: Vec<String> = {
                let cache = self.cache.borrow();
                member_bot_ids
                    .iter()
                    .filter_map(|id| {
                        cache
                            .statuses
                            .iter()
                            .find(|s| &s.bot.id == id)
                            .map(|s| s.bot.name.clone())
                    })
                    .collect()
            };
            if names.is_empty() {
                copy::text("Bot Group", "Bot 群聊", "Bot 群聊").to_owned()
            } else {
                names.join("、")
            }
        };
        let is_non_cloud = |id: &BotId| -> bool {
            let cache = self.cache.borrow();
            cache
                .statuses
                .iter()
                .find(|s| &s.bot.id == id)
                .is_none_or(|s| s.bot.backing_kind != vibex_core::BotBackingKind::CloudAssistant)
        };
        let lead_bot_id = self
            .create_room_lead_bot_id
            .get_untracked()
            .and_then(|raw| BotId::parse(raw.as_str()).ok())
            .filter(|id| member_bot_ids.contains(id) && is_non_cloud(id))
            .or_else(|| member_bot_ids.iter().find(|id| is_non_cloud(id)).cloned())
            .or_else(|| member_bot_ids.first().cloned());
        let reply_mode = Some(room_reply_mode_from_view(
            self.create_room_reply_mode.get_untracked(),
        ));

        let request = CreateBotRoomRequest {
            title,
            member_bot_ids,
            member_refs: None,
            lead_bot_id,
            group_id: None,
            reply_mode,
        };
        self.create_room_busy.set(true);
        self.create_room_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.create_bot_room(request).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.create_room_busy.set(false);
            match result {
                Ok(Ok(room)) => {
                    let room_id = room.id.clone();
                    {
                        let mut cache = controller.cache.borrow_mut();
                        cache.rooms.retain(|r| r.id != room_id);
                        cache.rooms.insert(0, room);
                    }
                    controller.reset_new_bot_form();
                    controller.open_room(&room_id);
                    controller.schedule_debounced_overview_refresh();
                    on_created_room(room_id);
                }
                Ok(Err(err)) => {
                    controller.create_room_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    controller
                        .create_room_error
                        .set(Some(err.to_string().into()));
                }
            }
        });
    }

    /// Reorders `bot_id` horizontally by `delta` slots in the sidebar Bots strip
    /// and persists the updated order in local mobile storage.
    pub(crate) fn reorder_bot(&self, bot_id: &str, delta: isize) {
        if delta == 0 {
            return;
        }
        let current_ids: Vec<String> = {
            let order = self.bot_order.borrow().clone();
            let cache = self.cache.borrow();
            apply_bot_order(&cache.statuses, &order)
                .into_iter()
                .map(|status| status.bot.id.as_str().to_owned())
                .collect()
        };
        let Some(next_order) = move_bot_in_order(&current_ids, bot_id, delta) else {
            return;
        };
        *self.bot_order.borrow_mut() = next_order.clone();
        save_bot_order(self.host_id.as_str(), &next_order);
        self.reproject_overview();
    }

    fn avatar_renderer(&self) -> BotAvatarRenderer {
        let cache = self.cache.clone();
        let clock = self.avatar_clock.clone();
        Rc::new(move |bot_id: &str, size_px: f32, interactive: bool| {
            let lookup = {
                let guard = cache.borrow();
                guard
                    .statuses
                    .iter()
                    .find_map(|status| {
                        if status.bot.id.as_str() == bot_id {
                            Some((status.bot.avatar.clone(), status.expression))
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        let (iid, rbid) = decode_linked_bot_row_id(bot_id)?;
                        let peer = guard.peer_instances.iter().find(|p| p.instance_id == iid);
                        let summary = guard
                            .remote_peer_bots
                            .get(iid)
                            .and_then(|bots| bots.iter().find(|b| b.bot_id.as_str() == rbid));
                        let avatar = resolve_linked_bot_avatar(bot_id, summary);
                        let online = peer.is_some_and(|p| p.online);
                        let paused = summary.is_some_and(|b| b.paused);
                        let expression = if !online || paused {
                            BotExpressionState::Paused
                        } else {
                            BotExpressionState::Idle
                        };
                        Some((avatar, expression))
                    })
            };
            let (avatar, expression) =
                lookup.unwrap_or_else(|| (BotAvatar::default(), BotExpressionState::Idle));
            crate::bot_avatar::render_mobile_bot_avatar(
                bot_id,
                &avatar,
                expression,
                size_px,
                interactive,
                clock.clone(),
            )
        })
    }

    fn reproject_inbox(&self) {
        let cache = self.cache.borrow();
        let locale = copy::language().locale();
        let presets = current_local_snooze_presets(now_utc_ms(), locale);
        let cards = project_needs_you_cards(&cache.needs_you, &cache.statuses, &presets);
        drop(cache);
        self.inbox_items.set(cards);
        self.reproject_activity_needs_you();
    }

    fn reproject_activity_needs_you(&self) {
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        let cache = self.cache.borrow();
        let locale = copy::language().locale();
        let presets = current_local_snooze_presets(now_utc_ms(), locale);
        let filtered: Vec<BotNeedsYouEntry> = cache
            .needs_you
            .iter()
            .filter(|entry| entry.bot_id == bot_id)
            .cloned()
            .collect();
        let cards = project_needs_you_cards(&filtered, &cache.statuses, &presets);
        drop(cache);
        self.activity_needs_you.set(cards);
    }

    /// Opens the full-screen Bot Detail page for `bot_id` and refreshes live details.
    pub(crate) fn open_activity(&self, bot_id: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Ok(parsed) = BotId::parse(bot_id) else {
            return;
        };
        *self.activity_bot_id.borrow_mut() = Some(parsed.clone());
        // Seed immediately from cached status so the page opens with zero flash.
        if let Some(status) = self
            .cache
            .borrow()
            .statuses
            .iter()
            .find(|s| s.bot.id == parsed)
            .cloned()
        {
            let rooms = self.cache.borrow().rooms.clone();
            let all_statuses = self.cache.borrow().statuses.clone();
            self.apply_activity_status(&status, &rooms, &all_statuses);
        }
        self.reproject_activity_needs_you();
        self.activity_error.set(None);
        self.activity_open.set(true);
        self.refresh_activity();
    }

    /// Refreshes the currently open Bot Detail page from the paired host.
    pub(crate) fn refresh_activity(&self) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        self.activity_busy.set(true);
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    let status = backend.get_bot_status(bot_id.clone()).await?;
                    let today = backend
                        .get_today_digest(Some(bot_id.clone()), Some(24))
                        .await
                        .ok();
                    let suggestions = backend
                        .list_suggestions(bot_id.clone())
                        .await
                        .unwrap_or_default();
                    let memory = backend.memory_snapshot(bot_id.clone()).await.ok();
                    let rooms = backend.list_bot_rooms().await.unwrap_or_default();
                    let routines = backend
                        .list_bot_routines(bot_id.clone())
                        .await
                        .unwrap_or_default();
                    Ok::<ActivityFetch, BackendError>(ActivityFetch {
                        status,
                        today,
                        suggestions,
                        memory,
                        rooms,
                        routines,
                    })
                })
                .await;

            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(fetched)) => {
                    let all_statuses = {
                        let mut cache = controller.cache.borrow_mut();
                        if let Some(existing) = cache
                            .statuses
                            .iter_mut()
                            .find(|s| s.bot.id == fetched.status.bot.id)
                        {
                            *existing = fetched.status.clone();
                        } else {
                            cache.statuses.push(fetched.status.clone());
                        }
                        cache.rooms = fetched.rooms.clone();
                        cache.statuses.clone()
                    };
                    let locale = copy::language().locale();
                    controller.apply_activity_status(
                        &fetched.status,
                        &fetched.rooms,
                        &all_statuses,
                    );
                    controller
                        .activity_routines
                        .set(project_routines(&fetched.routines, locale));
                    if let Some(today) = fetched.today {
                        controller.activity_today.set(project_today_summary(&today));
                    }
                    controller
                        .activity_suggestions
                        .set(project_suggestions(&fetched.suggestions));
                    if let Some(memory) = fetched.memory {
                        controller
                            .activity_memory
                            .set(project_memory_summary(&memory, &fetched.status.bot));
                    }
                    controller.reproject_overview();
                }
                Ok(Err(err)) => {
                    controller.activity_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    controller.activity_error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    fn apply_activity_status(
        &self,
        status: &BotStatusSnapshot,
        rooms: &[BotRoomRecord],
        all_statuses: &[BotStatusSnapshot],
    ) {
        let locale = copy::language().locale();
        let spaces = self.workspaces.get_untracked();
        let excluded = self.excluded_ids.get_untracked();
        self.activity_bot_id_sig
            .set(SharedString::from(status.bot.id.as_str().to_owned()));
        self.activity_bot_name
            .set(SharedString::from(status.bot.name.clone()));
        self.activity_avatar_svg
            .set(Some(bot_avatar_svg(&status.bot.avatar, status.expression)));
        self.activity_expression_label.set(SharedString::from(
            bot_expression_label_for_locale(status.expression, locale).to_owned(),
        ));
        self.activity_description
            .set(SharedString::from(status.bot.description.clone()));
        self.activity_is_paused.set(status.bot.paused);
        self.activity_authority_host_label
            .set(SharedString::from(status.authority_host_label.clone()));
        self.activity_is_headless_server
            .set(status.is_headless_server);
        self.activity_runtime_summary
            .set(SharedString::from(format_runtime_summary(&status.bot)));
        self.activity_autonomy_label
            .set(SharedString::from(autonomy_label_for_locale(
                status.bot.autonomy_preset,
                locale,
            )));
        self.activity_reply_style_label
            .set(SharedString::from(reply_style_label_for_locale(
                status.bot.reply_style,
                locale,
            )));
        self.activity_execution_policy_label.set(SharedString::from(
            execution_policy_label_for_locale(&status.bot.execution_policy, &spaces, locale),
        ));
        self.activity_waits
            .set(project_waits(&status.pending_waits, locale));
        self.activity_authorized_projects
            .set(project_authorized_projects(&status.bot, &spaces, &excluded));
        self.activity_managed_sessions
            .set(project_managed_sessions(&status.managed_sessions, locale));
        self.activity_workers.set(
            status
                .active_workers
                .iter()
                .map(|worker| BotWorkerRowView {
                    delegation_id: worker.delegation_id.as_str().to_owned(),
                    title: worker.title.clone(),
                    status: worker.status.clone(),
                    child_session_id: worker
                        .child_session_id
                        .as_ref()
                        .map(|id| id.as_str().to_owned()),
                    human_controlled: worker.human_controlled,
                })
                .collect(),
        );
        self.activity_items.set(
            status
                .open_items
                .iter()
                .map(|item| BotItemRowView {
                    id: item.id.as_str().to_owned(),
                    number: item.number,
                    title: item.title.clone(),
                    status: bot_item_status_label_for_locale(item.status, locale).to_owned(),
                })
                .collect(),
        );
        self.activity_rooms
            .set(project_rooms_for_bot(&status.bot.id, rooms, all_statuses));
        self.activity_memory.update(|mem| {
            mem.look_around_enabled = status.bot.look_around.enabled;
            mem.look_around_interval_minutes = status.bot.look_around.interval_minutes;
        });
    }

    /// Opens the global `Needs you` inbox sheet and refreshes pending items.
    pub(crate) fn open_inbox(&self) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        self.inbox_error.set(None);
        self.reproject_inbox();
        self.inbox_open.set(true);
        self.refresh_inbox();
    }

    pub(crate) fn refresh_inbox(&self) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        self.inbox_busy.set(true);
        self.inbox_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.list_needs_you(None).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.inbox_busy.set(false);
            match result {
                Ok(Ok(entries)) => {
                    {
                        let mut cache = controller.cache.borrow_mut();
                        cache.needs_you_by_id = entries
                            .iter()
                            .map(|entry| (entry.id.clone(), entry.clone()))
                            .collect();
                        cache.needs_you = entries;
                    }
                    controller.reproject_inbox();
                    controller.reproject_overview();
                }
                Ok(Err(err)) => {
                    controller.inbox_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    controller.inbox_error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    /// Starts a fresh home chat for `bot_id` (while retaining its long-term memory)
    /// and navigates to the newly created session.
    pub(crate) fn start_fresh(&self, bot_id: &str, nav: BotNavigationCallbacks) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Ok(parsed) = BotId::parse(bot_id) else {
            return;
        };
        self.chat_busy.set(true);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        let req_bot = parsed.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.start_fresh_home_chat(req_bot).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.chat_busy.set(false);
            if let Ok(Ok(session)) = result {
                let new_id = session.id.as_str().to_owned();
                let excluded = {
                    let mut cache = controller.cache.borrow_mut();
                    cache.session_to_bot.insert(new_id.clone(), parsed.clone());
                    cache
                        .session_kinds
                        .insert(new_id.clone(), vibex_core::BotSessionKind::Home);
                    cache.selected_session_by_bot.insert(parsed, new_id.clone());
                    build_excluded_ids(&cache.statuses, &cache.session_to_bot)
                };
                if controller.excluded_ids.get_untracked() != excluded {
                    controller.excluded_ids.set(excluded);
                }
                (nav.on_reload_and_open_session)(new_id.clone());
                controller.refresh_overview(Some(new_id));
            }
        });
    }

    /// Pauses (`pause = true`) or resumes (`pause = false`) `bot_id`.
    pub(crate) fn set_paused(&self, bot_id: &str, pause: bool) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Ok(parsed) = BotId::parse(bot_id) else {
            return;
        };
        self.chat_busy.set(true);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    if pause {
                        backend.pause_bot(parsed).await
                    } else {
                        backend.resume_bot(parsed).await
                    }
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.chat_busy.set(false);
            if let Ok(Ok(_)) = result {
                controller.refresh_overview(None);
                if controller.activity_open.get_untracked() {
                    controller.refresh_activity();
                }
            }
        });
    }

    /// Accepts an idempotent inline offer card (`authorize_project:<project_id>`, etc.).
    pub(crate) fn accept_offer(&self, bot_id: &str, offer_id: &str) {
        if !self.feature_enabled.get_untracked() {
            return;
        }
        let Ok(parsed_bot) = BotId::parse(bot_id) else {
            return;
        };
        let grant_project = parse_offer_grant_project_id(offer_id);
        let offer_key = offer_id.to_owned();
        self.chat_busy.set(true);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .accept_offer(parsed_bot, offer_key, grant_project)
                        .await
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.chat_busy.set(false);
            if let Ok(Ok(_)) = result {
                controller.refresh_overview(None);
            }
        });
    }

    fn dismiss_activity_item(&self, item_id: &str) {
        let Ok(parsed) = BotItemId::parse(item_id) else {
            return;
        };
        crate::settings::haptic(nsh_core::Haptic::Selection);
        let removed_id = item_id.to_owned();
        self.activity_items
            .update(|items| items.retain(|item| item.id != removed_id));
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.dismiss_item(parsed).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            match result {
                Ok(Ok(_)) => {
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => {
                    controller.activity_error.set(Some(err.message.into()));
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Err(err) => {
                    controller.activity_error.set(Some(err.to_string().into()));
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
            }
        });
    }

    fn cancel_wait(&self, wait_id: &str) {
        let Ok(parsed) = BotWaitId::parse(wait_id) else {
            return;
        };
        self.activity_busy.set(true);
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.cancel_wait(parsed).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => {
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn forget_memory(&self, keyword: &str) {
        let target = keyword.trim().to_owned();
        if target.is_empty() {
            return;
        }
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        self.activity_busy.set(true);
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let request = ForgetBotMemoryRequest {
                bot_id,
                scope: BotMemoryScope::Global,
                topic: None,
                target,
            };
            let result = crate::runtime::handle()
                .spawn(async move { backend.forget_memory(request).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => controller.refresh_activity(),
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn toggle_project_auth(&self, project_id: &str, allow: bool) {
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        let Ok(parsed_project) = ProjectId::parse(project_id) else {
            return;
        };
        let mut allowed: Vec<ProjectId> = self
            .cache
            .borrow()
            .statuses
            .iter()
            .find(|s| s.bot.id == bot_id)
            .map(|s| s.bot.allowed_project_ids.clone())
            .unwrap_or_default();
        if allow {
            if !allowed.iter().any(|id| id == &parsed_project) {
                allowed.push(parsed_project);
            }
        } else {
            allowed.retain(|id| id != &parsed_project);
        }
        self.activity_busy.set(true);
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let request = UpdateBotRequest {
                bot_id: bot_id.clone(),
                name: None,
                description: None,
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Some(allowed),
                skill_project_ids: None,
                memory_config: None,
                look_around: None,
            };
            let result = crate::runtime::handle()
                .spawn(async move { backend.update_bot(bot_id, request).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => {
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn resume_managed_session(&self, session_id: &str) {
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        let Ok(parsed_session) = VibexSessionId::parse(session_id) else {
            return;
        };
        self.activity_busy.set(true);
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.resume_managed_session(bot_id, parsed_session).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => {
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn release_managed_session(&self, session_id: &str) {
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        let Ok(parsed_session) = VibexSessionId::parse(session_id) else {
            return;
        };
        self.activity_busy.set(true);
        self.activity_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .release_managed_session(bot_id, parsed_session)
                        .await
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => {
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn update_suggestion(&self, suggestion_id: &str, status: BotSuggestionStatus) {
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        let suggestion_id = suggestion_id.to_owned();
        self.activity_busy.set(true);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .update_suggestion(bot_id, suggestion_id, status)
                        .await
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => controller.refresh_activity(),
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn toggle_look_around(&self, enabled: bool) {
        let Some(bot_id) = self.activity_bot_id.borrow().clone() else {
            return;
        };
        let mut look_around = self
            .cache
            .borrow()
            .statuses
            .iter()
            .find(|s| s.bot.id == bot_id)
            .map(|s| s.bot.look_around.clone())
            .unwrap_or_default();
        look_around.enabled = enabled;
        self.activity_busy.set(true);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let request = UpdateBotRequest {
                bot_id: bot_id.clone(),
                name: None,
                description: None,
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: None,
                skill_project_ids: None,
                memory_config: None,
                look_around: Some(look_around),
            };
            let result = crate::runtime::handle()
                .spawn(async move { backend.update_bot(bot_id, request).await })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.activity_busy.set(false);
            match result {
                Ok(Ok(_)) => {
                    controller.refresh_activity();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.activity_error.set(Some(err.message.into())),
                Err(err) => controller.activity_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn approve_needs_you(&self, entry_id: &str) {
        let Some(entry) = self.cache.borrow().needs_you_by_id.get(entry_id).cloned() else {
            return;
        };
        self.inbox_busy.set(true);
        self.inbox_error.set(None);
        let controller = self.clone();
        let bot_backend = self.bot_backend.clone();
        let agent_backend = self.agent_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    if let Some(cloud) = entry.cloud_action.clone() {
                        match cloud.kind {
                            vibex_core::CloudAssistantNeedsYouKind::ApproveHandoffSend => {
                                if let Some(handoff_id) = cloud.handoff_id {
                                    bot_backend
                                        .resolve_cloud_assistant_handoff_consent(
                                            vibex_core::CloudAssistantResolveHandoffConsentRequest {
                                                handoff_id,
                                                decision: vibex_core::CloudAssistantHandoffConsentDecision::SendOnce,
                                                edited_prompt: None,
                                            },
                                        )
                                        .await?;
                                }
                            }
                            vibex_core::CloudAssistantNeedsYouKind::ApproveCloudAction => {
                                if let Some(ticket_id) = cloud.ticket_id
                                    && let Some(opt) = cloud
                                        .approval_options
                                        .iter()
                                        .find(|o| {
                                            o.kind
                                                == vibex_core::CloudAssistantApprovalOptionKind::AllowOnce
                                        })
                                        .or_else(|| {
                                            (!cloud.once_only)
                                                .then(|| {
                                                    cloud
                                                        .approval_options
                                                        .iter()
                                                        .find(|o| o.kind.is_allow())
                                                })
                                                .flatten()
                                        })
                                {
                                    bot_backend
                                        .resolve_cloud_assistant_approval(
                                            vibex_core::CloudAssistantResolveApprovalRequest {
                                                ticket_id,
                                                option_id: opt.id.clone(),
                                            },
                                        )
                                        .await?;
                                }
                            }
                            vibex_core::CloudAssistantNeedsYouKind::ExternalAppRequired => {
                                bot_backend
                                    .mark_inbox_state(
                                        entry.bot_id.clone(),
                                        entry.id.clone(),
                                        BotInboxMarkState::Cleared,
                                    )
                                    .await?;
                            }
                        }
                    } else if entry.source_instance_id.is_some()
                        && let Some(local_approval_id) = entry.approval_request_id.clone()
                    {
                        bot_backend
                            .resolve_remote_approval(
                                local_approval_id,
                                PermissionResponseKind::Approve,
                                None,
                            )
                            .await?;
                    } else if let Some(request_id) = entry
                        .approval_request_id
                        .as_deref()
                        .and_then(|raw| RequestId::parse(raw).ok())
                    {
                        let target_session = entry
                            .worker_session_id
                            .clone()
                            .unwrap_or_else(|| entry.session_id.clone());
                        agent_backend
                            .resolve_permission(MutationRequest::new(ResolvePermissionRequest {
                                session_id: target_session.clone(),
                                request_id: request_id.clone(),
                                resolution: PermissionResolution {
                                    request_id,
                                    session_id: target_session,
                                    response: PermissionResponseKind::Approve,
                                    responder_device_id: None,
                                    provider_resolution_id: None,
                                    note: None,
                                    resolved_at_ms: now_utc_ms(),
                                    responder: Some(ApprovalResponder::Human),
                                },
                            }))
                            .await?;
                    } else {
                        bot_backend
                            .mark_inbox_state(
                                entry.bot_id.clone(),
                                entry.id.clone(),
                                BotInboxMarkState::Cleared,
                            )
                            .await?;
                    }
                    Ok::<(), BackendError>(())
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.inbox_busy.set(false);
            match result {
                Ok(Ok(())) => {
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.inbox_error.set(Some(err.message.into())),
                Err(err) => controller.inbox_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn reply_needs_you_option(&self, entry_id: &str, option: &str) {
        let Some(entry) = self.cache.borrow().needs_you_by_id.get(entry_id).cloned() else {
            return;
        };
        let reply_text = option.trim().to_owned();
        if reply_text.is_empty() {
            return;
        }
        self.inbox_busy.set(true);
        self.inbox_error.set(None);
        let controller = self.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    if let Some(item_id) = entry.item_id.clone() {
                        bot_backend
                            .update_item_status(item_id, BotItemStatus::Working, None)
                            .await?;
                    }
                    bot_backend
                        .send_bot_message(SendBotMessageRequest {
                            bot_id: entry.bot_id.clone(),
                            session_id: Some(entry.session_id.clone()),
                            text: format!("> {}\n{reply_text}", entry.title),
                            attachments: Vec::new(),
                            desired_runtime: None,
                            sender_label: None,
                        })
                        .await?;
                    Ok::<(), BackendError>(())
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.inbox_busy.set(false);
            match result {
                Ok(Ok(())) => {
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.inbox_error.set(Some(err.message.into())),
                Err(err) => controller.inbox_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn optimistically_hide_needs_you(&self, entry_id: &str) {
        self.inbox_items
            .update(|items| items.retain(|item| item.id != entry_id));
        self.activity_needs_you
            .update(|items| items.retain(|item| item.id != entry_id));
        let remaining_count = {
            let mut cache = self.cache.borrow_mut();
            cache.needs_you.retain(|entry| entry.id != entry_id);
            cache.needs_you_by_id.remove(entry_id);
            cache.needs_you.len()
        };
        self.needs_you_count.set(remaining_count);
    }

    fn snooze_needs_you(&self, entry_id: &str, until_ms: Option<i64>) {
        let Some(entry) = self.cache.borrow().needs_you_by_id.get(entry_id).cloned() else {
            return;
        };
        let target_ms = until_ms.unwrap_or_else(|| now_utc_ms() + DEFAULT_SNOOZE_MS);
        crate::settings::haptic(nsh_core::Haptic::Selection);
        self.optimistically_hide_needs_you(entry_id);
        self.inbox_error.set(None);
        let controller = self.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    if let Some(item_id) = entry.item_id.clone() {
                        bot_backend.snooze_item(item_id, target_ms).await?;
                    } else {
                        bot_backend
                            .mark_inbox_state(
                                entry.bot_id.clone(),
                                entry.id.clone(),
                                BotInboxMarkState::Read,
                            )
                            .await?;
                    }
                    Ok::<(), BackendError>(())
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            match result {
                Ok(Ok(())) => {
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => {
                    controller.inbox_error.set(Some(err.message.into()));
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Err(err) => {
                    controller.inbox_error.set(Some(err.to_string().into()));
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
            }
        });
    }

    fn resolve_peer_needs_you(&self, collaboration_id: &str, resolution: PeerNeedsYouResolution) {
        let collab_id = collaboration_id.to_owned();
        let action = match resolution {
            PeerNeedsYouResolution::SendReply(text) => {
                vibex_core::ResolvePeerInboundAction::SendReply { text }
            }
            PeerNeedsYouResolution::KeepInternalOnly(note) => {
                vibex_core::ResolvePeerInboundAction::KeepInternalOnly { note }
            }
            PeerNeedsYouResolution::ApproveConsensus => {
                vibex_core::ResolvePeerInboundAction::ApproveConsensus
            }
            PeerNeedsYouResolution::ClaimHandoff { run_immediately } => {
                vibex_core::ResolvePeerInboundAction::ClaimHandoff {
                    run_immediately,
                    target_project_id: None,
                }
            }
            PeerNeedsYouResolution::Decline => {
                vibex_core::ResolvePeerInboundAction::Decline { polite_note: None }
            }
        };
        crate::settings::haptic(nsh_core::Haptic::Selection);
        self.inbox_busy.set(true);
        self.inbox_error.set(None);
        let controller = self.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    bot_backend
                        .resolve_peer_inbound_collaboration(collab_id, action)
                        .await
                        .map(|_| ())
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.inbox_busy.set(false);
            match result {
                Ok(Ok(())) => {
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => controller.inbox_error.set(Some(err.message.into())),
                Err(err) => controller.inbox_error.set(Some(err.to_string().into())),
            }
        });
    }

    fn dismiss_needs_you(&self, entry_id: &str) {
        let Some(entry) = self.cache.borrow().needs_you_by_id.get(entry_id).cloned() else {
            return;
        };
        crate::settings::haptic(nsh_core::Haptic::Selection);
        self.optimistically_hide_needs_you(entry_id);
        self.inbox_error.set(None);
        let controller = self.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    if let Some(cloud) = entry.cloud_action.clone() {
                        match cloud.kind {
                            vibex_core::CloudAssistantNeedsYouKind::ApproveHandoffSend => {
                                if let Some(handoff_id) = cloud.handoff_id {
                                    bot_backend
                                        .resolve_cloud_assistant_handoff_consent(
                                            vibex_core::CloudAssistantResolveHandoffConsentRequest {
                                                handoff_id,
                                                decision: vibex_core::CloudAssistantHandoffConsentDecision::Decline,
                                                edited_prompt: None,
                                            },
                                        )
                                        .await?;
                                }
                            }
                            vibex_core::CloudAssistantNeedsYouKind::ApproveCloudAction => {
                                if let Some(ticket_id) = cloud.ticket_id
                                    && let Some(opt) = cloud
                                        .approval_options
                                        .iter()
                                        .find(|o| {
                                            o.kind
                                                == vibex_core::CloudAssistantApprovalOptionKind::RejectOnce
                                        })
                                        .or_else(|| {
                                            cloud
                                                .approval_options
                                                .iter()
                                                .find(|o| !o.kind.is_allow())
                                        })
                                {
                                    bot_backend
                                        .resolve_cloud_assistant_approval(
                                            vibex_core::CloudAssistantResolveApprovalRequest {
                                                ticket_id,
                                                option_id: opt.id.clone(),
                                            },
                                        )
                                        .await?;
                                }
                            }
                            vibex_core::CloudAssistantNeedsYouKind::ExternalAppRequired => {
                                bot_backend
                                    .mark_inbox_state(
                                        entry.bot_id.clone(),
                                        entry.id.clone(),
                                        BotInboxMarkState::Cleared,
                                    )
                                    .await?;
                            }
                        }
                    } else if entry.source_instance_id.is_some()
                        && let Some(local_approval_id) = entry.approval_request_id.clone()
                    {
                        bot_backend
                            .resolve_remote_approval(
                                local_approval_id,
                                PermissionResponseKind::Deny,
                                None,
                            )
                            .await?;
                    } else if let Some(item_id) = entry.item_id.clone() {
                        bot_backend.dismiss_item(item_id).await?;
                    } else {
                        bot_backend
                            .mark_inbox_state(
                                entry.bot_id.clone(),
                                entry.id.clone(),
                                BotInboxMarkState::Cleared,
                            )
                            .await?;
                    }
                    Ok::<(), BackendError>(())
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            match result {
                Ok(Ok(())) => {
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Ok(Err(err)) => {
                    controller.inbox_error.set(Some(err.message.into()));
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
                Err(err) => {
                    controller.inbox_error.set(Some(err.to_string().into()));
                    controller.refresh_inbox();
                    controller.refresh_overview(None);
                }
            }
        });
    }

    /// Builds the mobile-native `NewBotHost` wired into the unified creation page.
    pub(crate) fn new_bot_host(
        &self,
        get_runtime: Rc<dyn Fn() -> Option<SessionRuntimeSelection>>,
        on_created_open_session: Rc<dyn Fn(Option<String>)>,
    ) -> NewBotHost {
        let locale = copy::language().locale();
        let presets: Vec<NewBotPresetView> = vibex_ui::bot_avatar::gallery_presets()
            .into_iter()
            .map(|preset| {
                let color_id = bot_avatar_color_id(preset.default_color).to_owned();
                let avatar = BotAvatar {
                    kind: BotAvatarKind::Silhouette {
                        spec: preset.spec.clone(),
                    },
                    tile_color: preset.default_color,
                    ..BotAvatar::default()
                };
                let preview_svg = bot_avatar_svg(&avatar, BotExpressionState::Idle);
                let name = locale
                    .text(preset.label_en, preset.label_zh_cn, preset.label_zh_tw)
                    .to_owned();
                let traits = locale
                    .text(preset.trait_en, preset.trait_zh_cn, preset.trait_zh_tw)
                    .to_owned();
                NewBotPresetView {
                    id: preset.spec.id,
                    name,
                    traits,
                    default_color_id: color_id,
                    preview_svg,
                }
            })
            .collect();
        let colors: Vec<NewBotColorChoice> = BotAvatarColor::ALL
            .iter()
            .copied()
            .map(|color| {
                let (r, g, b) = color.rgb();
                NewBotColorChoice {
                    id: bot_avatar_color_id(color).to_owned(),
                    label: bot_avatar_color_label(color, locale).to_owned(),
                    hex: (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
                }
            })
            .collect();
        NewBotHost {
            enabled: self.feature_enabled,
            presets,
            colors,
            selected_preset_id: self.create_preset_id,
            selected_color_id: self.create_color_id,
            render_preview_svg: Rc::new(|preset_id: &str, color_id: &str| {
                let avatar = resolve_bot_avatar(preset_id, color_id);
                bot_avatar_svg(&avatar, BotExpressionState::Idle)
            }),
            name: self.create_name,
            description: self.create_description,
            reply_style: self.create_reply_style,
            autonomy: self.create_autonomy,
            allowed_project_ids: self.create_allowed_project_ids,
            busy: self.create_busy,
            error: self.create_error,
            on_create: {
                let controller = self.clone();
                Rc::new(move || {
                    controller.submit_create_bot(get_runtime(), on_created_open_session.clone());
                })
            },
        }
    }

    fn submit_create_bot(
        &self,
        default_runtime: Option<SessionRuntimeSelection>,
        on_created_open_session: Rc<dyn Fn(Option<String>)>,
    ) {
        if !self.feature_enabled.get_untracked() || self.create_busy.get_untracked() {
            return;
        }
        let name = self.create_name.get_untracked().trim().to_owned();
        if name.is_empty() {
            self.create_error.set(Some(
                copy::text(
                    "Please enter a Bot name",
                    "请输入 Bot 名称",
                    "請輸入 Bot 名稱",
                )
                .into(),
            ));
            return;
        }
        let description = {
            let trimmed = self.create_description.get_untracked().trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        let avatar = resolve_bot_avatar(
            &self.create_preset_id.get_untracked(),
            &self.create_color_id.get_untracked(),
        );
        let reply_style = match self.create_reply_style.get_untracked() {
            NewBotReplyStyle::Concise => BotReplyStyle::Concise,
            NewBotReplyStyle::WarmDetailed => BotReplyStyle::WarmDetailed,
            NewBotReplyStyle::BulletPoints => BotReplyStyle::BulletPoints,
            NewBotReplyStyle::ChattyBurst => BotReplyStyle::ChattyBurst,
        };
        let autonomy_preset = match self.create_autonomy.get_untracked() {
            NewBotAutonomy::Cautious => BotAutonomyPreset::Cautious,
            NewBotAutonomy::StandardEngineering => BotAutonomyPreset::StandardEngineering,
            NewBotAutonomy::HighAutonomy => BotAutonomyPreset::HighAutonomy,
        };
        let allowed_project_ids: Vec<ProjectId> = self
            .create_allowed_project_ids
            .get_untracked()
            .into_iter()
            .filter_map(|raw| ProjectId::parse(raw).ok())
            .collect();
        let request = CreateBotRequest {
            name,
            description,
            template_id: None,
            avatar: Some(avatar),
            reply_style: Some(reply_style),
            soul: None,
            default_runtime,
            autonomy_preset: Some(autonomy_preset),
            execution_policy: None,
            allowed_project_ids,
            skill_project_ids: Vec::new(),
            memory_config: None,
            look_around: None,
        };

        self.create_busy.set(true);
        self.create_error.set(None);
        let controller = self.clone();
        let backend = self.bot_backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    let bot = backend.create_bot(request).await?;
                    let home_id = if let Some(sid) = bot.home_session_id.clone() {
                        Some(sid.as_str().to_owned())
                    } else {
                        backend
                            .start_fresh_home_chat(bot.id.clone())
                            .await
                            .ok()
                            .map(|session| session.id.as_str().to_owned())
                    };
                    Ok::<(BotRecord, Option<String>), BackendError>((bot, home_id))
                })
                .await;
            if !controller.alive.get() {
                return;
            }
            controller.create_busy.set(false);
            match result {
                Ok(Ok((bot, home_id))) => {
                    controller.reset_new_bot_form();
                    if let Some(ref sid) = home_id {
                        let excluded = {
                            let mut cache = controller.cache.borrow_mut();
                            cache.session_to_bot.insert(sid.clone(), bot.id.clone());
                            cache
                                .session_kinds
                                .insert(sid.clone(), vibex_core::BotSessionKind::Home);
                            cache
                                .selected_session_by_bot
                                .insert(bot.id.clone(), sid.clone());
                            build_excluded_ids(&cache.statuses, &cache.session_to_bot)
                        };
                        if controller.excluded_ids.get_untracked() != excluded {
                            controller.excluded_ids.set(excluded);
                        }
                    }
                    controller.refresh_overview(home_id.clone());
                    on_created_open_session(home_id);
                }
                Ok(Err(err)) => {
                    controller.create_error.set(Some(err.to_string().into()));
                }
                Err(err) => {
                    controller.create_error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    /// Builds the `BotSessionHost` consumed by `vibex_mobile_ui::screens::session`.
    pub(crate) fn host(&self, nav: BotNavigationCallbacks) -> BotSessionHost {
        let avatar_renderer = self.avatar_renderer();
        BotSessionHost {
            feature_enabled: self.feature_enabled,
            overview_loading: self.overview_loading,
            sidebar_bots: self.sidebar_bots,
            sidebar_rooms: self.sidebar_rooms,
            pinned_keys: self.pinned_keys,
            on_toggle_pin: {
                let controller = self.clone();
                let on_sync = nav.on_set_bot_pinned.clone();
                Rc::new(move |key: &str| controller.toggle_pin_key(key, &on_sync))
            },
            on_set_bot_tag: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_tag_mutation.clone();
                Rc::new(move |bot_id: &str, tag: Option<&str>| {
                    controller.set_bot_tag(bot_id, tag, &on_sync)
                })
            },
            custom_groups: self.custom_groups,
            bot_group_assignments: self.bot_group_assignments,
            on_create_bot_group: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_group_mutation.clone();
                Rc::new(move |name: &str| controller.create_bot_group(name, &on_sync))
            },
            on_rename_bot_group: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_group_mutation.clone();
                Rc::new(move |gid: &str, name: &str| {
                    controller.rename_bot_group(gid, name, &on_sync)
                })
            },
            on_delete_bot_group: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_group_mutation.clone();
                Rc::new(move |gid: &str| controller.delete_bot_group(gid, &on_sync))
            },
            on_set_bot_group_collapsed: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_group_mutation.clone();
                Rc::new(move |gid: &str, collapsed: bool| {
                    controller.set_bot_group_collapsed(gid, collapsed, &on_sync)
                })
            },
            on_move_bot_group: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_group_mutation.clone();
                Rc::new(move |gid: &str, delta: i32| {
                    controller.move_bot_group(gid, delta, &on_sync)
                })
            },
            on_assign_bot_group: {
                let controller = self.clone();
                let on_sync = nav.on_submit_bot_group_mutation.clone();
                Rc::new(move |bid: &str, gid: Option<&str>| {
                    controller.assign_bot_group(bid, gid, &on_sync)
                })
            },
            needs_you_count: self.needs_you_count,
            sidebar_collapsed: self.sidebar_collapsed,
            on_toggle_sidebar_collapsed: {
                let collapsed = self.sidebar_collapsed;
                let host_id = self.host_id.clone();
                Rc::new(move || {
                    let next = !collapsed.get_untracked();
                    collapsed.set(next);
                    save_bot_sidebar_collapsed(host_id.as_str(), next);
                })
            },
            projects_collapsed: self.projects_collapsed,
            on_toggle_projects_collapsed: {
                let projects_collapsed = self.projects_collapsed;
                let bot_collapsed = self.sidebar_collapsed;
                let host_id = self.host_id.clone();
                Rc::new(move || {
                    let next = !projects_collapsed.get_untracked();
                    projects_collapsed.set(next);
                    save_projects_sidebar_collapsed(host_id.as_str(), next);
                    if next && bot_collapsed.get_untracked() {
                        bot_collapsed.set(false);
                        save_bot_sidebar_collapsed(host_id.as_str(), false);
                    }
                })
            },
            expanded_bot_ids: self.expanded_bot_ids,
            on_set_bot_topics_expanded: {
                let expanded_bot_ids = self.expanded_bot_ids;
                let host_id = self.host_id.clone();
                Rc::new(move |bot_id: &str, expanded: bool| {
                    let mut updated = expanded_bot_ids.get_untracked();
                    let changed = if expanded {
                        updated.insert(bot_id.to_owned())
                    } else {
                        updated.remove(bot_id)
                    };
                    if changed {
                        save_expanded_bot_ids(host_id.as_str(), &updated);
                        expanded_bot_ids.set(updated);
                    }
                })
            },
            render_avatar: Some(avatar_renderer.clone()),
            on_select_bot: {
                let controller = self.clone();
                let nav = nav.clone();
                Rc::new(move |bot_id: &str| {
                    controller.close_active_room();
                    if let Some((instance_id, remote_bot_id)) = decode_linked_bot_row_id(bot_id) {
                        controller.open_peer_direct_chat(instance_id, remote_bot_id);
                        return;
                    }
                    controller.close_active_peer_direct();
                    if let Some(session_id) = controller.preferred_session_for_bot(bot_id) {
                        controller.select_topic(bot_id, &session_id, &nav);
                    } else {
                        controller.start_fresh(bot_id, nav.clone());
                    }
                })
            },
            on_select_room: {
                let controller = self.clone();
                let on_remember_room = nav.on_remember_room.clone();
                Rc::new(move |room_id: &str| {
                    on_remember_room(room_id);
                    controller.open_room(room_id);
                })
            },
            on_reorder_bot: {
                let controller = self.clone();
                Rc::new(move |bot_id: &str, delta: isize| controller.reorder_bot(bot_id, delta))
            },
            on_open_needs_you: {
                let controller = self.clone();
                Rc::new(move || controller.open_inbox())
            },
            chat: BotChatBannerHost {
                banner: self.chat_banner,
                turn_activity: self.turn_activity,
                busy: self.chat_busy,
                topics_error: self.topics_error,
                render_avatar: Some(avatar_renderer.clone()),
                on_start_fresh: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str| controller.start_fresh(bot_id, nav.clone()))
                },
                on_toggle_pause: {
                    let controller = self.clone();
                    Rc::new(move |bot_id: &str, pause: bool| controller.set_paused(bot_id, pause))
                },
                on_open_activity: {
                    let controller = self.clone();
                    Rc::new(move |bot_id: &str| controller.open_activity(bot_id))
                },
                on_open_needs_you: {
                    let controller = self.clone();
                    Rc::new(move || controller.open_inbox())
                },
                on_accept_offer: {
                    let controller = self.clone();
                    Rc::new(move |bot_id: &str, offer_id: &str| {
                        controller.accept_offer(bot_id, offer_id)
                    })
                },
                on_select_topic: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str, session_id: &str| {
                        controller.close_active_room();
                        controller.close_active_peer_direct();
                        controller.select_topic(bot_id, session_id, &nav);
                    })
                },
                on_create_topic: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str, title: Option<String>| {
                        controller.close_active_room();
                        controller.close_active_peer_direct();
                        controller.create_direct_topic(bot_id, title, nav.clone());
                    })
                },
                on_rename_topic: {
                    let controller = self.clone();
                    Rc::new(move |bot_id: &str, session_id: &str, new_title: &str| {
                        controller.rename_direct_topic(bot_id, session_id, new_title);
                    })
                },
                on_archive_topic: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str, session_id: &str, archived: bool| {
                        controller.archive_direct_topic(bot_id, session_id, archived, nav.clone());
                    })
                },
                on_delete_topic: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str, session_id: &str| {
                        controller.delete_direct_topic(bot_id, session_id, nav.clone());
                    })
                },
            },
            room: BotRoomHost {
                active_room: self.room_active,
                messages: self.room_messages,
                streaming: self.room_streaming,
                loading: self.room_loading,
                sending: self.room_sending,
                error: self.room_error,
                settings_open: self.room_settings_open,
                render_avatar: Some(avatar_renderer.clone()),
                on_send: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str, text: &str| {
                        controller.send_room_message(room_id, text);
                    })
                },
                on_stop: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str| controller.stop_room(room_id))
                },
                on_refresh: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str| {
                        controller.refresh_room_messages(room_id.to_owned());
                    })
                },
                on_rename: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str, title: &str| {
                        controller.rename_room(room_id, title);
                    })
                },
                on_set_reply_mode: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str, mode: BotRoomReplyModeView| {
                        controller.set_room_reply_mode(room_id, mode);
                    })
                },
                on_set_lead: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str, bot_id: &str| {
                        controller.set_room_lead(room_id, bot_id);
                    })
                },
                on_add_member: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str, bot_id: &str| {
                        controller.add_room_member(room_id, bot_id);
                    })
                },
                on_remove_member: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str, bot_id: &str| {
                        controller.remove_room_member(room_id, bot_id);
                    })
                },
                on_delete: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str| controller.delete_room(room_id))
                },
                on_open_member_bot: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str| {
                        controller.close_active_room();
                        controller.close_active_peer_direct();
                        if let Some(session_id) = controller.preferred_session_for_bot(bot_id) {
                            controller.select_topic(bot_id, &session_id, &nav);
                        } else {
                            controller.start_fresh(bot_id, nav.clone());
                        }
                    })
                },
                on_close: {
                    let controller = self.clone();
                    Rc::new(move || controller.close_active_room())
                },
            },
            peer_direct: PeerDirectChatHost {
                active_peer: self.peer_direct_active,
                turns: self.peer_direct_turns,
                loading: self.peer_direct_loading,
                sending: self.peer_direct_sending,
                error: self.peer_direct_error,
                render_avatar: Some(avatar_renderer.clone()),
                on_send: {
                    let controller = self.clone();
                    Rc::new(move |instance_id: &str, remote_bot_id: &str, text: &str| {
                        controller.send_peer_direct_message(instance_id, remote_bot_id, text);
                    })
                },
                on_refresh: {
                    let controller = self.clone();
                    Rc::new(move |instance_id: &str, remote_bot_id: &str| {
                        if let Ok(parsed) = BotId::parse(remote_bot_id) {
                            controller.refresh_peer_direct_messages(instance_id.to_owned(), parsed);
                        }
                    })
                },
                on_clear: {
                    let controller = self.clone();
                    Rc::new(move |instance_id: &str, remote_bot_id: &str| {
                        controller.clear_peer_direct_messages(instance_id, remote_bot_id);
                    })
                },
                on_close: {
                    let controller = self.clone();
                    Rc::new(move || controller.close_active_peer_direct())
                },
            },
            activity: BotActivityHost {
                open: self.activity_open,
                bot_id: self.activity_bot_id_sig,
                bot_name: self.activity_bot_name,
                avatar_svg: self.activity_avatar_svg,
                expression_label: self.activity_expression_label,
                description: self.activity_description,
                is_paused: self.activity_is_paused,
                authority_host_label: self.activity_authority_host_label,
                is_headless_server: self.activity_is_headless_server,
                runtime_summary: self.activity_runtime_summary,
                autonomy_label: self.activity_autonomy_label,
                reply_style_label: self.activity_reply_style_label,
                execution_policy_label: self.activity_execution_policy_label,
                routines: self.activity_routines,
                waits: self.activity_waits,
                authorized_projects: self.activity_authorized_projects,
                managed_sessions: self.activity_managed_sessions,
                needs_you: self.activity_needs_you,
                today: self.activity_today,
                today_collapsed: self.activity_today_collapsed,
                workers: self.activity_workers,
                items: self.activity_items,
                suggestions: self.activity_suggestions,
                rooms: self.activity_rooms,
                dream: self.activity_dream,
                memory: self.activity_memory,
                busy: self.activity_busy,
                error: self.activity_error,
                render_avatar: Some(avatar_renderer),
                on_refresh: {
                    let controller = self.clone();
                    Rc::new(move || controller.refresh_activity())
                },
                on_toggle_pause: {
                    let controller = self.clone();
                    Rc::new(move |bot_id: &str, pause: bool| controller.set_paused(bot_id, pause))
                },
                on_start_fresh: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |bot_id: &str| {
                        controller.activity_open.set(false);
                        controller.start_fresh(bot_id, nav.clone());
                    })
                },
                on_open_worker_session: {
                    let controller = self.clone();
                    let on_open = nav.on_open_session.clone();
                    Rc::new(move |session_id: &str| {
                        controller.activity_open.set(false);
                        on_open(session_id);
                    })
                },
                on_open_worker_diff: {
                    let controller = self.clone();
                    let on_open_diff = nav.on_open_session_diff.clone();
                    Rc::new(move |session_id: &str| {
                        controller.activity_open.set(false);
                        on_open_diff(session_id);
                    })
                },
                on_open_room: {
                    let controller = self.clone();
                    Rc::new(move |room_id: &str| {
                        controller.activity_open.set(false);
                        controller.open_room(room_id);
                    })
                },
                on_dismiss_item: {
                    let controller = self.clone();
                    Rc::new(move |item_id: &str| controller.dismiss_activity_item(item_id))
                },
                on_cancel_wait: {
                    let controller = self.clone();
                    Rc::new(move |wait_id: &str| controller.cancel_wait(wait_id))
                },
                on_start_suggestion: {
                    let controller = self.clone();
                    Rc::new(move |suggestion_id: &str| {
                        controller.update_suggestion(suggestion_id, BotSuggestionStatus::Started)
                    })
                },
                on_dismiss_suggestion: {
                    let controller = self.clone();
                    Rc::new(move |suggestion_id: &str| {
                        controller.update_suggestion(suggestion_id, BotSuggestionStatus::Dismissed)
                    })
                },
                on_toggle_look_around: {
                    let controller = self.clone();
                    Rc::new(move |enabled: bool| controller.toggle_look_around(enabled))
                },
                on_forget_memory: {
                    let controller = self.clone();
                    Rc::new(move |keyword: &str| controller.forget_memory(keyword))
                },
                on_toggle_project_auth: {
                    let controller = self.clone();
                    Rc::new(move |project_id: &str, allow: bool| {
                        controller.toggle_project_auth(project_id, allow)
                    })
                },
                on_resume_managed_session: {
                    let controller = self.clone();
                    Rc::new(move |session_id: &str| controller.resume_managed_session(session_id))
                },
                on_release_managed_session: {
                    let controller = self.clone();
                    Rc::new(move |session_id: &str| controller.release_managed_session(session_id))
                },
                on_open_needs_you_session: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |session_id: &str| {
                        controller.activity_open.set(false);
                        controller.open_needs_you_session(session_id, &nav);
                    })
                },
                on_approve_needs_you: {
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str| controller.approve_needs_you(entry_id))
                },
                on_snooze_needs_you: {
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str| controller.snooze_needs_you(entry_id, None))
                },
                on_snooze_needs_you_until: Some({
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str, until_ms: i64| {
                        controller.snooze_needs_you(entry_id, Some(until_ms))
                    })
                }),
                on_dismiss_needs_you: {
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str| controller.dismiss_needs_you(entry_id))
                },
                on_close: {
                    let controller = self.clone();
                    Rc::new(move || controller.activity_open.set(false))
                },
            },
            needs_you_inbox: NeedsYouInboxHost {
                open: self.inbox_open,
                items: self.inbox_items,
                busy: self.inbox_busy,
                error: self.inbox_error,
                on_refresh: {
                    let controller = self.clone();
                    Rc::new(move || controller.refresh_inbox())
                },
                on_open: {
                    let controller = self.clone();
                    let nav = nav.clone();
                    Rc::new(move |session_id: &str| {
                        controller.inbox_open.set(false);
                        controller.open_needs_you_session(session_id, &nav);
                    })
                },
                on_approve: {
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str| controller.approve_needs_you(entry_id))
                },
                on_reply_option: Some({
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str, option: &str| {
                        controller.reply_needs_you_option(entry_id, option)
                    })
                }),
                on_resolve_peer: Some({
                    let controller = self.clone();
                    Rc::new(
                        move |collaboration_id: &str, resolution: PeerNeedsYouResolution| {
                            controller.resolve_peer_needs_you(collaboration_id, resolution)
                        },
                    )
                }),
                on_snooze: {
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str| controller.snooze_needs_you(entry_id, None))
                },
                on_snooze_until: Some({
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str, until_ms: i64| {
                        controller.snooze_needs_you(entry_id, Some(until_ms))
                    })
                }),
                on_dismiss: {
                    let controller = self.clone();
                    Rc::new(move |entry_id: &str| controller.dismiss_needs_you(entry_id))
                },
                on_close: {
                    let controller = self.clone();
                    Rc::new(move || controller.inbox_open.set(false))
                },
            },
        }
    }
}

enum OverviewFetch {
    Unsupported,
    Loaded {
        statuses: Vec<BotStatusSnapshot>,
        needs_you: Vec<BotNeedsYouEntry>,
        rooms: Vec<BotRoomRecord>,
        topics_by_bot: BTreeMap<BotId, Vec<BotHomeSessionSummary>>,
        topics_supported: bool,
        session_to_bot: BTreeMap<String, BotId>,
        session_kinds: BTreeMap<String, vibex_core::BotSessionKind>,
        peer_instances: Vec<PeerInstanceSummary>,
        /// Per-instance fetch outcome for paired `RestrictedPeer` instances:
        /// `Some(bots)` replaces cached bots; `None` (offline / transient error) preserves cache.
        remote_peer_bots: BTreeMap<String, Option<Vec<DiscoverablePeerBotSummary>>>,
    },
}

enum TopicsFetchResult {
    Loaded(Vec<BotHomeSessionSummary>),
    Unsupported,
    Error,
}

trait OverviewDataSource {
    fn list_bot_statuses(&self) -> vibex_backend::BackendFuture<'_, Vec<BotStatusSnapshot>>;
    fn list_needs_you(
        &self,
        bot_id: Option<BotId>,
    ) -> vibex_backend::BackendFuture<'_, Vec<BotNeedsYouEntry>>;
    fn list_bot_rooms(&self) -> vibex_backend::BackendFuture<'_, Vec<BotRoomRecord>>;
    fn list_home_sessions(
        &self,
        bot_id: BotId,
    ) -> vibex_backend::BackendFuture<'_, Vec<BotHomeSessionSummary>>;
    fn list_bot_sessions(
        &self,
        bot_id: BotId,
    ) -> vibex_backend::BackendFuture<'_, Vec<vibex_core::BotSessionLink>>;
    fn list_peer_instances(&self) -> vibex_backend::BackendFuture<'_, Vec<PeerInstanceSummary>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn list_remote_discoverable_peer_bots(
        &self,
        _instance_id: String,
    ) -> vibex_backend::BackendFuture<'_, Vec<DiscoverablePeerBotSummary>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

impl OverviewDataSource for dyn BotBackend + '_ {
    fn list_bot_statuses(&self) -> vibex_backend::BackendFuture<'_, Vec<BotStatusSnapshot>> {
        BotBackend::list_bot_statuses(self)
    }

    fn list_needs_you(
        &self,
        bot_id: Option<BotId>,
    ) -> vibex_backend::BackendFuture<'_, Vec<BotNeedsYouEntry>> {
        BotBackend::list_needs_you(self, bot_id)
    }

    fn list_bot_rooms(&self) -> vibex_backend::BackendFuture<'_, Vec<BotRoomRecord>> {
        BotBackend::list_bot_rooms(self)
    }

    fn list_home_sessions(
        &self,
        bot_id: BotId,
    ) -> vibex_backend::BackendFuture<'_, Vec<BotHomeSessionSummary>> {
        BotBackend::list_home_sessions(self, bot_id)
    }

    fn list_bot_sessions(
        &self,
        bot_id: BotId,
    ) -> vibex_backend::BackendFuture<'_, Vec<vibex_core::BotSessionLink>> {
        BotBackend::list_bot_sessions(self, bot_id)
    }

    fn list_peer_instances(&self) -> vibex_backend::BackendFuture<'_, Vec<PeerInstanceSummary>> {
        BotBackend::list_peer_instances(self)
    }

    fn list_remote_discoverable_peer_bots(
        &self,
        instance_id: String,
    ) -> vibex_backend::BackendFuture<'_, Vec<DiscoverablePeerBotSummary>> {
        BotBackend::list_remote_discoverable_peer_bots(self, instance_id)
    }
}

async fn fetch_bot_overview(
    backend: &dyn BotBackend,
) -> vibex_backend::BackendResult<OverviewFetch> {
    fetch_bot_overview_with(backend).await
}

async fn fetch_bot_overview_with<B: OverviewDataSource + ?Sized>(
    backend: &B,
) -> vibex_backend::BackendResult<OverviewFetch> {
    let statuses = match backend.list_bot_statuses().await {
        Ok(list) => list,
        Err(err) if is_bot_unsupported(&err) => return Ok(OverviewFetch::Unsupported),
        Err(err) => return Err(err),
    };
    let (needs_you_res, rooms_res, peers_res) = tokio::join!(
        backend.list_needs_you(None),
        backend.list_bot_rooms(),
        backend.list_peer_instances(),
    );
    let needs_you = needs_you_res.unwrap_or_default();
    let rooms = rooms_res.unwrap_or_default();
    let peer_instances: Vec<PeerInstanceSummary> = peers_res
        .unwrap_or_default()
        .into_iter()
        .filter(|peer| peer.trust_tier == PeerTrustTier::RestrictedPeer)
        .collect();

    let mut session_to_bot = BTreeMap::new();
    let mut session_kinds = BTreeMap::new();
    for status in &statuses {
        if let Some(home_id) = &status.bot.home_session_id {
            session_to_bot.insert(home_id.as_str().to_owned(), status.bot.id.clone());
            session_kinds.insert(
                home_id.as_str().to_owned(),
                vibex_core::BotSessionKind::Home,
            );
        }
    }
    for entry in &needs_you {
        session_to_bot
            .entry(entry.session_id.as_str().to_owned())
            .or_insert_with(|| entry.bot_id.clone());
    }

    let unarchived_ids: Vec<BotId> = statuses
        .iter()
        .filter(|status| status.bot.archived_at_ms.is_none())
        .map(|status| status.bot.id.clone())
        .collect();

    let online_peer_ids: Vec<String> = peer_instances
        .iter()
        .filter(|peer| peer.online)
        .map(|peer| peer.instance_id.clone())
        .collect();

    let (per_bot_fetches, per_peer_fetches) = tokio::join!(
        join_all(unarchived_ids.into_iter().map(|bot_id| async move {
            let (topics_res, links_res) = tokio::join!(
                backend.list_home_sessions(bot_id.clone()),
                backend.list_bot_sessions(bot_id.clone()),
            );
            let topics = match topics_res {
                Ok(list) => TopicsFetchResult::Loaded(list),
                Err(err) if is_direct_topics_unsupported(&err) => TopicsFetchResult::Unsupported,
                Err(_) => TopicsFetchResult::Error,
            };
            let links = links_res.unwrap_or_default();
            (bot_id, topics, links)
        })),
        join_all(online_peer_ids.into_iter().map(|instance_id| async move {
            let bots = backend
                .list_remote_discoverable_peer_bots(instance_id.clone())
                .await
                .ok();
            (instance_id, bots)
        })),
    );

    let mut topics_by_bot = BTreeMap::new();
    let mut any_topics_loaded = false;
    let mut any_topics_unsupported = false;
    for (bot_id, topics_res, links) in per_bot_fetches {
        for link in links {
            session_to_bot.insert(link.session_id.as_str().to_owned(), bot_id.clone());
            session_kinds.insert(link.session_id.as_str().to_owned(), link.kind);
        }
        match topics_res {
            TopicsFetchResult::Loaded(topics) => {
                any_topics_loaded = true;
                for topic in &topics {
                    session_to_bot.insert(topic.session_id.as_str().to_owned(), bot_id.clone());
                    session_kinds.insert(
                        topic.session_id.as_str().to_owned(),
                        vibex_core::BotSessionKind::Home,
                    );
                }
                topics_by_bot.insert(bot_id, topics);
            }
            TopicsFetchResult::Unsupported => {
                any_topics_unsupported = true;
            }
            TopicsFetchResult::Error => {}
        }
    }
    let topics_supported = any_topics_loaded || !any_topics_unsupported;
    let mut remote_peer_bots: BTreeMap<String, Option<Vec<DiscoverablePeerBotSummary>>> =
        BTreeMap::new();
    for peer in &peer_instances {
        remote_peer_bots.insert(peer.instance_id.clone(), None);
    }
    for (instance_id, bots) in per_peer_fetches {
        remote_peer_bots.insert(instance_id, bots);
    }

    Ok(OverviewFetch::Loaded {
        statuses,
        needs_you,
        rooms,
        topics_by_bot,
        topics_supported,
        session_to_bot,
        session_kinds,
        peer_instances,
        remote_peer_bots,
    })
}

fn build_excluded_ids(
    statuses: &[BotStatusSnapshot],
    session_to_bot: &BTreeMap<String, BotId>,
) -> BotExcludedIds {
    let mut excluded = BotExcludedIds::default();
    for status in statuses {
        excluded
            .workspace_ids
            .insert(status.bot.home_workspace_id.as_str().to_owned());
        if let Some(home_id) = &status.bot.home_session_id {
            excluded.session_ids.insert(home_id.as_str().to_owned());
        }
    }
    for session_id in session_to_bot.keys() {
        excluded.session_ids.insert(session_id.clone());
    }
    excluded
}

fn is_non_notification_bot_session(cache: &BotCache, session_id: &str) -> bool {
    if let Some(kind) = cache.session_kinds.get(session_id) {
        return kind.suppresses_terminal_notifications();
    }
    let Some(bot_id) = cache.session_to_bot.get(session_id) else {
        return false;
    };
    if cache.topics_supported && cache.topics_by_bot.contains_key(bot_id) {
        return !is_direct_topic_session(cache, bot_id, session_id);
    }
    false
}

fn is_direct_topic_session(cache: &BotCache, bot_id: &BotId, session_id: &str) -> bool {
    if cache
        .statuses
        .iter()
        .find(|status| &status.bot.id == bot_id)
        .and_then(|status| status.bot.home_session_id.as_ref())
        .is_some_and(|home| home.as_str() == session_id)
    {
        return true;
    }
    cache.topics_by_bot.get(bot_id).is_some_and(|topics| {
        topics
            .iter()
            .any(|topic| topic.session_id.as_str() == session_id)
    })
}

fn resolve_preferred_session_for_bot(
    status: &BotStatusSnapshot,
    topics: &[BotHomeSessionSummary],
    selected_session_id: Option<&str>,
) -> Option<String> {
    if let Some(selected) = selected_session_id {
        let is_home = status
            .bot
            .home_session_id
            .as_ref()
            .is_some_and(|home| home.as_str() == selected);
        if is_home {
            return Some(selected.to_owned());
        }
        if topics
            .iter()
            .any(|topic| topic.session_id.as_str() == selected && topic.archived_at_ms.is_none())
        {
            return Some(selected.to_owned());
        }
        // When `topics` is empty (legacy host or first fetch failed), prefer an
        // updated `home_session_id` over a stale selection so `start_fresh` on
        // desktop never strands mobile on the superseded session.
        if topics.is_empty() && status.bot.home_session_id.is_none() {
            return Some(selected.to_owned());
        }
    }
    if let Some(home) = status.bot.home_session_id.as_ref() {
        return Some(home.as_str().to_owned());
    }
    topics
        .iter()
        .find(|topic| topic.is_home)
        .or_else(|| topics.iter().find(|topic| topic.archived_at_ms.is_none()))
        .map(|topic| topic.session_id.as_str().to_owned())
}

#[allow(clippy::too_many_arguments)]
fn apply_overview_to_cache(
    cache: &mut BotCache,
    statuses: Vec<BotStatusSnapshot>,
    needs_you: Vec<BotNeedsYouEntry>,
    rooms: Vec<BotRoomRecord>,
    mut topics_by_bot: BTreeMap<BotId, Vec<BotHomeSessionSummary>>,
    topics_supported: bool,
    mut session_to_bot: BTreeMap<String, BotId>,
    mut session_kinds: BTreeMap<String, vibex_core::BotSessionKind>,
    peer_instances: Vec<PeerInstanceSummary>,
    remote_peer_bots: BTreeMap<String, Option<Vec<DiscoverablePeerBotSummary>>>,
) -> BotExcludedIds {
    let surviving_ids: HashSet<BotId> = statuses.iter().map(|s| s.bot.id.clone()).collect();
    if topics_supported {
        // Preserve previously loaded topic lists for surviving unarchived bots
        // whose individual `list_home_sessions` call hit a transient error.
        for status in &statuses {
            if status.bot.archived_at_ms.is_none()
                && !topics_by_bot.contains_key(&status.bot.id)
                && let Some(prev) = cache.topics_by_bot.get(&status.bot.id)
            {
                for topic in prev {
                    session_to_bot
                        .insert(topic.session_id.as_str().to_owned(), status.bot.id.clone());
                    session_kinds.insert(
                        topic.session_id.as_str().to_owned(),
                        vibex_core::BotSessionKind::Home,
                    );
                }
                topics_by_bot.insert(status.bot.id.clone(), prev.clone());
            }
        }
    } else {
        topics_by_bot.clear();
    }

    cache.needs_you_by_id = needs_you
        .iter()
        .map(|entry| (entry.id.clone(), entry.clone()))
        .collect();
    cache.statuses = statuses;
    cache.needs_you = needs_you;
    cache.rooms = rooms;
    cache.topics_by_bot = topics_by_bot;
    cache.topics_supported = topics_supported;
    cache.session_to_bot = session_to_bot;
    cache.session_kinds = session_kinds;

    let surviving_peer_ids: HashSet<String> = peer_instances
        .iter()
        .filter(|peer| peer.trust_tier == PeerTrustTier::RestrictedPeer)
        .map(|peer| peer.instance_id.clone())
        .collect();
    let mut merged_peer_bots = BTreeMap::new();
    for (instance_id, fetched) in remote_peer_bots {
        if !surviving_peer_ids.contains(&instance_id) {
            continue;
        }
        match fetched {
            Some(bots) => {
                merged_peer_bots.insert(instance_id, bots);
            }
            None => {
                if let Some(prev) = cache.remote_peer_bots.get(&instance_id) {
                    merged_peer_bots.insert(instance_id, prev.clone());
                }
            }
        }
    }
    cache.peer_instances = peer_instances
        .into_iter()
        .filter(|peer| peer.trust_tier == PeerTrustTier::RestrictedPeer)
        .collect();
    cache.remote_peer_bots = merged_peer_bots;
    if let Some((ref active_iid, _)) = cache.active_peer_direct
        && !surviving_peer_ids.contains(active_iid)
    {
        cache.active_peer_direct = None;
    }

    cache
        .selected_session_by_bot
        .retain(|bot_id, _| surviving_ids.contains(bot_id));
    for status in &cache.statuses {
        let topics = cache
            .topics_by_bot
            .get(&status.bot.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let current = cache
            .selected_session_by_bot
            .get(&status.bot.id)
            .map(String::as_str);
        if let Some(resolved) = resolve_preferred_session_for_bot(status, topics, current) {
            cache
                .selected_session_by_bot
                .insert(status.bot.id.clone(), resolved);
        } else {
            cache.selected_session_by_bot.remove(&status.bot.id);
        }
    }

    build_excluded_ids(&cache.statuses, &cache.session_to_bot)
}

fn apply_topic_archive_update(
    cache: &mut BotCache,
    bot_id: &BotId,
    target_session_id: &str,
    archived: bool,
    archived_at_ms: Option<i64>,
    active_session_id: Option<&str>,
) -> Option<String> {
    let next_archived_at = if archived {
        archived_at_ms.or_else(|| Some(now_utc_ms()))
    } else {
        None
    };
    if let Some(topics) = cache.topics_by_bot.get_mut(bot_id)
        && let Some(topic) = topics
            .iter_mut()
            .find(|t| t.session_id.as_str() == target_session_id)
    {
        topic.archived_at_ms = next_archived_at;
    }

    if !archived {
        return None;
    }

    let home_session_id = cache
        .statuses
        .iter()
        .find(|status| &status.bot.id == bot_id)
        .and_then(|status| {
            status
                .bot
                .home_session_id
                .as_ref()
                .map(|id| id.as_str().to_owned())
        })
        .or_else(|| {
            cache.topics_by_bot.get(bot_id).and_then(|topics| {
                topics
                    .iter()
                    .find(|topic| topic.is_home)
                    .map(|topic| topic.session_id.as_str().to_owned())
            })
        });

    let was_selected = cache
        .selected_session_by_bot
        .get(bot_id)
        .is_some_and(|sid| sid == target_session_id);
    if was_selected {
        if let Some(home) = home_session_id.clone() {
            cache.selected_session_by_bot.insert(bot_id.clone(), home);
        } else {
            cache.selected_session_by_bot.remove(bot_id);
        }
    }

    if active_session_id == Some(target_session_id) {
        home_session_id
    } else {
        None
    }
}

fn apply_topic_delete_update(
    cache: &mut BotCache,
    bot_id: &BotId,
    target_session_id: &str,
    active_session_id: Option<&str>,
) -> Option<String> {
    if let Some(topics) = cache.topics_by_bot.get_mut(bot_id) {
        topics.retain(|t| t.session_id.as_str() != target_session_id);
    }
    cache.session_to_bot.remove(target_session_id);
    cache.session_kinds.remove(target_session_id);

    let home_session_id = cache
        .statuses
        .iter()
        .find(|status| &status.bot.id == bot_id)
        .and_then(|status| {
            status
                .bot
                .home_session_id
                .as_ref()
                .map(|id| id.as_str().to_owned())
        })
        .or_else(|| {
            cache.topics_by_bot.get(bot_id).and_then(|topics| {
                topics
                    .iter()
                    .find(|topic| topic.is_home)
                    .map(|topic| topic.session_id.as_str().to_owned())
            })
        });

    let was_selected = cache
        .selected_session_by_bot
        .get(bot_id)
        .is_some_and(|sid| sid == target_session_id);
    if was_selected {
        if let Some(home) = home_session_id.clone() {
            cache.selected_session_by_bot.insert(bot_id.clone(), home);
        } else {
            cache.selected_session_by_bot.remove(bot_id);
        }
    }

    if active_session_id == Some(target_session_id) {
        home_session_id
    } else {
        None
    }
}

fn resolve_needs_you_open(cache: &mut BotCache, session_id: &str) -> Option<BotId> {
    let direct_owner = cache.session_to_bot.get(session_id).cloned().or_else(|| {
        cache
            .needs_you
            .iter()
            .find(|entry| entry.session_id.as_str() == session_id)
            .map(|entry| entry.bot_id.clone())
    });
    if let Some(bot_id) = direct_owner.as_ref() {
        let is_worker_session = cache.needs_you.iter().any(|entry| {
            entry
                .worker_session_id
                .as_ref()
                .is_some_and(|worker_id| worker_id.as_str() == session_id)
        });
        let direct_topic_target = is_direct_topic_session(cache, bot_id, session_id)
            || !cache.topics_by_bot.contains_key(bot_id);
        if !is_worker_session && direct_topic_target {
            cache
                .session_to_bot
                .insert(session_id.to_owned(), bot_id.clone());
            cache
                .selected_session_by_bot
                .insert(bot_id.clone(), session_id.to_owned());
        }
    }
    direct_owner
}

struct ActivityFetch {
    status: BotStatusSnapshot,
    today: Option<BotTodayDigest>,
    suggestions: Vec<BotUpNextSuggestion>,
    memory: Option<BotMemorySnapshot>,
    rooms: Vec<BotRoomRecord>,
    routines: Vec<ScheduledTask>,
}

fn is_bot_unsupported(err: &BackendError) -> bool {
    err.kind == BackendErrorKind::Unsupported || err.code == "bot_service_unavailable"
}

/// Older hosts that support Bots (`list_bot_statuses`) but do not yet recognize
/// newer `RemoteBotAction` variants reject the enum deserialization with
/// `BackendErrorKind::Failed` + `remote_agent_payload_invalid`.
fn is_direct_topics_unsupported(err: &BackendError) -> bool {
    is_bot_unsupported(err) || err.code == "remote_agent_payload_invalid"
}

fn now_utc_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn bot_order_key(host_id: &str) -> String {
    format!("{BOT_ORDER_PREFIX}{host_id}")
}

fn load_bot_order(host_id: &str) -> Vec<String> {
    Storage::get_item(&bot_order_key(host_id))
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
}

fn save_bot_order(host_id: &str, order: &[String]) {
    if let Ok(serialized) = serde_json::to_string(order) {
        let _ = Storage::set_item(bot_order_key(host_id), serialized);
    }
}

fn bot_sidebar_collapsed_key(host_id: &str) -> String {
    format!("{BOT_SIDEBAR_COLLAPSED_PREFIX}{host_id}")
}

fn load_bot_sidebar_collapsed(host_id: &str) -> bool {
    Storage::get_item(&bot_sidebar_collapsed_key(host_id))
        .map(|raw| raw.trim() == "1" || raw.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn save_bot_sidebar_collapsed(host_id: &str, collapsed: bool) {
    let _ = Storage::set_item(
        bot_sidebar_collapsed_key(host_id),
        if collapsed { "1" } else { "0" },
    );
}

fn projects_sidebar_collapsed_key(host_id: &str) -> String {
    format!("{PROJECTS_SIDEBAR_COLLAPSED_PREFIX}{host_id}")
}

fn load_projects_sidebar_collapsed(host_id: &str) -> bool {
    Storage::get_item(&projects_sidebar_collapsed_key(host_id))
        .map(|raw| raw.trim() == "1" || raw.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn save_projects_sidebar_collapsed(host_id: &str, collapsed: bool) {
    let _ = Storage::set_item(
        projects_sidebar_collapsed_key(host_id),
        if collapsed { "1" } else { "0" },
    );
}

fn expanded_bot_ids_key(host_id: &str) -> String {
    format!("{BOT_SIDEBAR_EXPANDED_BOTS_PREFIX}{host_id}")
}

fn load_expanded_bot_ids(host_id: &str) -> BTreeSet<String> {
    Storage::get_item(&expanded_bot_ids_key(host_id))
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(|ids| ids.into_iter().collect())
        .unwrap_or_default()
}

fn save_expanded_bot_ids(host_id: &str, ids: &BTreeSet<String>) {
    let vec: Vec<&String> = ids.iter().collect();
    if let Ok(serialized) = serde_json::to_string(&vec) {
        let _ = Storage::set_item(expanded_bot_ids_key(host_id), serialized);
    }
}

fn normalize_bot_pinned_key(raw: &str) -> Option<String> {
    let trimmed: String = raw.trim().chars().take(128).collect();
    let valid = trimmed
        .strip_prefix("bot:")
        .or_else(|| trimmed.strip_prefix("room:"))
        .is_some_and(|id| !id.trim().is_empty());
    valid.then_some(trimmed)
}

fn normalize_bot_pinned_keys(keys: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(keys.len().min(64));
    for raw in keys {
        let Some(key) = normalize_bot_pinned_key(raw) else {
            continue;
        };
        if seen.insert(key.clone()) {
            out.push(key);
            if out.len() >= 64 {
                break;
            }
        }
    }
    out
}

fn merge_host_and_pending_pinned_keys(
    host_keys: &[String],
    pending: &BTreeMap<String, bool>,
) -> Vec<String> {
    let mut merged = normalize_bot_pinned_keys(host_keys);
    for (key, pinned) in pending {
        if *pinned {
            if !merged.iter().any(|existing| existing == key) {
                merged.push(key.clone());
            }
        } else {
            merged.retain(|existing| existing != key);
        }
    }
    normalize_bot_pinned_keys(&merged)
}

fn bot_pinned_keys_key(host_id: &str) -> String {
    format!("{BOT_PINNED_KEYS_PREFIX}{host_id}")
}

fn load_bot_pinned_keys(host_id: &str) -> Vec<String> {
    Storage::get_item(&bot_pinned_keys_key(host_id))
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(|keys| normalize_bot_pinned_keys(&keys))
        .unwrap_or_default()
}

fn save_bot_pinned_keys(host_id: &str, keys: &[String]) {
    if let Ok(serialized) = serde_json::to_string(keys) {
        let _ = Storage::set_item(bot_pinned_keys_key(host_id), serialized);
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedBotCustomGroup {
    id: String,
    name: String,
    #[serde(default)]
    collapsed: bool,
}

fn normalize_bot_custom_groups(
    groups: &[BotCustomGroupView],
    assignments: &BTreeMap<String, String>,
) -> (Vec<BotCustomGroupView>, BTreeMap<String, String>) {
    let mut seen_ids = BTreeSet::new();
    let mut clean_groups = Vec::with_capacity(groups.len().min(64));
    for group in groups {
        let id: String = group.id.trim().chars().take(64).collect();
        let name: String = group.name.trim().chars().take(48).collect();
        if id.is_empty() || name.is_empty() || !seen_ids.insert(id.clone()) {
            continue;
        }
        clean_groups.push(BotCustomGroupView {
            id,
            name,
            collapsed: group.collapsed,
        });
        if clean_groups.len() >= 64 {
            break;
        }
    }
    let valid_ids: BTreeSet<&str> = clean_groups.iter().map(|g| g.id.as_str()).collect();
    let clean_assignments = assignments
        .iter()
        .filter_map(|(bot_id, group_id)| {
            let bid = bot_id.trim();
            let gid = group_id.trim();
            if bid.is_empty() || !valid_ids.contains(gid) {
                None
            } else {
                Some((bid.to_owned(), gid.to_owned()))
            }
        })
        .collect();
    (clean_groups, clean_assignments)
}

fn bot_custom_groups_key(host_id: &str) -> String {
    format!("{BOT_CUSTOM_GROUPS_PREFIX}{host_id}")
}

fn bot_group_assignments_key(host_id: &str) -> String {
    format!("{BOT_GROUP_ASSIGNMENTS_PREFIX}{host_id}")
}

fn load_bot_custom_groups(host_id: &str) -> (Vec<BotCustomGroupView>, BTreeMap<String, String>) {
    let groups = Storage::get_item(&bot_custom_groups_key(host_id))
        .and_then(|raw| serde_json::from_str::<Vec<PersistedBotCustomGroup>>(&raw).ok())
        .map(|items| {
            items
                .into_iter()
                .map(|g| BotCustomGroupView {
                    id: g.id,
                    name: g.name,
                    collapsed: g.collapsed,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let assignments = Storage::get_item(&bot_group_assignments_key(host_id))
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
        .unwrap_or_default();
    normalize_bot_custom_groups(&groups, &assignments)
}

fn save_bot_custom_groups(
    host_id: &str,
    groups: &[BotCustomGroupView],
    assignments: &BTreeMap<String, String>,
) {
    let payload: Vec<PersistedBotCustomGroup> = groups
        .iter()
        .map(|g| PersistedBotCustomGroup {
            id: g.id.clone(),
            name: g.name.clone(),
            collapsed: g.collapsed,
        })
        .collect();
    if let Ok(serialized) = serde_json::to_string(&payload) {
        let _ = Storage::set_item(bot_custom_groups_key(host_id), serialized);
    }
    if let Ok(serialized) = serde_json::to_string(assignments) {
        let _ = Storage::set_item(bot_group_assignments_key(host_id), serialized);
    }
}

fn normalize_bot_tags(tags: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    tags.iter()
        .filter_map(|(bot_id, tag)| {
            let bid = bot_id.trim();
            let clean: String = tag.trim().chars().take(24).collect();
            if bid.is_empty() || clean.is_empty() {
                None
            } else {
                Some((bid.to_owned(), clean))
            }
        })
        .take(512)
        .collect()
}

fn bot_tags_key(host_id: &str) -> String {
    format!("{BOT_TAGS_PREFIX}{host_id}")
}

fn load_bot_tags(host_id: &str) -> BTreeMap<String, String> {
    Storage::get_item(&bot_tags_key(host_id))
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
        .map(|tags| normalize_bot_tags(&tags))
        .unwrap_or_default()
}

fn save_bot_tags(host_id: &str, tags: &BTreeMap<String, String>) {
    if let Ok(serialized) = serde_json::to_string(tags) {
        let _ = Storage::set_item(bot_tags_key(host_id), serialized);
    }
}

fn bot_feature_enabled_key(host_id: &str) -> String {
    format!("{BOT_FEATURE_ENABLED_PREFIX}{host_id}")
}

fn load_bot_feature_enabled(host_id: &str) -> bool {
    Storage::get_item(&bot_feature_enabled_key(host_id))
        .map(|raw| raw.trim() == "1" || raw.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn save_bot_feature_enabled(host_id: &str, enabled: bool) {
    let _ = Storage::set_item(
        bot_feature_enabled_key(host_id),
        if enabled { "1" } else { "0" },
    );
}

/// Removes every per-host Bot sidebar preference stored for `host_id` when a
/// paired runtime is forgotten so deleted-host state never lingers.
pub(crate) fn clear_host_storage(host_id: &str) {
    for key in [
        bot_order_key(host_id),
        bot_sidebar_collapsed_key(host_id),
        projects_sidebar_collapsed_key(host_id),
        expanded_bot_ids_key(host_id),
        bot_pinned_keys_key(host_id),
        bot_custom_groups_key(host_id),
        bot_group_assignments_key(host_id),
        bot_tags_key(host_id),
        bot_feature_enabled_key(host_id),
    ] {
        Storage::remove_item(&key);
    }
}

fn bot_avatar_accent_hex(color: BotAvatarColor) -> Option<u32> {
    match color {
        BotAvatarColor::Sky => Some(0x0EA5E9),
        BotAvatarColor::Indigo => Some(0x6366F1),
        BotAvatarColor::Teal => Some(0x14B8A6),
        BotAvatarColor::Emerald => Some(0x10B981),
        BotAvatarColor::Amber => Some(0xF59E0B),
        BotAvatarColor::Coral => Some(0xF97316),
        BotAvatarColor::Rose => Some(0xF43F5E),
        BotAvatarColor::Plum => Some(0xA855F7),
        BotAvatarColor::Slate => Some(0x64748B),
        BotAvatarColor::Obsidian | BotAvatarColor::Monochrome => None,
        BotAvatarColor::Custom { r, g, b } => {
            Some(((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
        }
    }
}

fn project_managed_session_badges(
    statuses: &[BotStatusSnapshot],
) -> BTreeMap<String, SidebarBotBadge> {
    let mut badges = BTreeMap::new();
    for status in statuses {
        let avatar_svg = Some(bot_avatar_svg(&status.bot.avatar, status.expression));
        for managed in &status.managed_sessions {
            if !managed.custody_state.is_active() {
                continue;
            }
            badges
                .entry(managed.session_id.as_str().to_owned())
                .or_insert_with(|| SidebarBotBadge {
                    bot_id: status.bot.id.as_str().to_owned(),
                    bot_name: status.bot.name.clone(),
                    avatar_svg: avatar_svg.clone(),
                    paused_by_human: managed.custody_state == BotManagedSessionState::PausedByHuman,
                });
        }
    }
    badges
}

fn bot_avatar_color_id(color: BotAvatarColor) -> &'static str {
    match color {
        BotAvatarColor::Slate => "slate",
        BotAvatarColor::Indigo => "indigo",
        BotAvatarColor::Sky => "sky",
        BotAvatarColor::Teal => "teal",
        BotAvatarColor::Emerald => "emerald",
        BotAvatarColor::Amber => "amber",
        BotAvatarColor::Coral => "coral",
        BotAvatarColor::Rose => "rose",
        BotAvatarColor::Plum => "plum",
        BotAvatarColor::Obsidian => "obsidian",
        BotAvatarColor::Monochrome => "monochrome",
        BotAvatarColor::Custom { .. } => "indigo",
    }
}

fn bot_avatar_color_from_id(id: &str) -> BotAvatarColor {
    match id {
        "slate" => BotAvatarColor::Slate,
        "indigo" => BotAvatarColor::Indigo,
        "sky" => BotAvatarColor::Sky,
        "teal" => BotAvatarColor::Teal,
        "emerald" => BotAvatarColor::Emerald,
        "amber" => BotAvatarColor::Amber,
        "coral" => BotAvatarColor::Coral,
        "rose" => BotAvatarColor::Rose,
        "plum" => BotAvatarColor::Plum,
        "obsidian" => BotAvatarColor::Obsidian,
        "monochrome" => BotAvatarColor::Monochrome,
        _ => BotAvatarColor::Coral,
    }
}

fn bot_avatar_color_label(color: BotAvatarColor, locale: vibex_ui::locale::Locale) -> &'static str {
    match color {
        BotAvatarColor::Slate => locale.text("Slate", "石板灰", "石板灰"),
        BotAvatarColor::Indigo => locale.text("Indigo", "靛蓝", "靛藍"),
        BotAvatarColor::Sky => locale.text("Sky", "天蓝", "天藍"),
        BotAvatarColor::Teal => locale.text("Teal", "青碧", "青碧"),
        BotAvatarColor::Emerald => locale.text("Emerald", "翠绿", "翠綠"),
        BotAvatarColor::Amber => locale.text("Amber", "琥珀", "琥珀"),
        BotAvatarColor::Coral => locale.text("Coral", "珊瑚橙", "珊瑚橘"),
        BotAvatarColor::Rose => locale.text("Rose", "玫瑰红", "玫瑰紅"),
        BotAvatarColor::Plum => locale.text("Plum", "暮紫", "暮紫"),
        BotAvatarColor::Obsidian => locale.text("Obsidian", "曜石黑", "曜石黑"),
        BotAvatarColor::Monochrome => locale.text("Mono", "极简黑白", "極簡黑白"),
        BotAvatarColor::Custom { .. } => locale.text("Custom", "自定义", "自訂"),
    }
}

fn resolve_bot_avatar(preset_id: &str, color_id: &str) -> BotAvatar {
    let presets = vibex_ui::bot_avatar::gallery_presets();
    let spec = presets
        .iter()
        .find(|p| p.spec.id == preset_id)
        .or_else(|| presets.first())
        .map(|p| p.spec.clone())
        .unwrap_or_default();
    BotAvatar {
        kind: BotAvatarKind::Silhouette { spec },
        tile_color: bot_avatar_color_from_id(color_id),
        ..BotAvatar::default()
    }
}

fn room_reply_mode_to_view(mode: BotRoomReplyMode) -> BotRoomReplyModeView {
    match mode {
        BotRoomReplyMode::DefaultBot => BotRoomReplyModeView::DefaultBot,
        BotRoomReplyMode::All => BotRoomReplyModeView::All,
        BotRoomReplyMode::MentionsOnly => BotRoomReplyModeView::MentionsOnly,
    }
}

fn room_reply_mode_from_view(mode: BotRoomReplyModeView) -> BotRoomReplyMode {
    match mode {
        BotRoomReplyModeView::DefaultBot => BotRoomReplyMode::DefaultBot,
        BotRoomReplyModeView::All => BotRoomReplyMode::All,
        BotRoomReplyModeView::MentionsOnly => BotRoomReplyMode::MentionsOnly,
    }
}

fn member_view_from_status(
    status: &BotStatusSnapshot,
    is_lead: bool,
    locale: vibex_ui::locale::Locale,
) -> BotRoomMemberView {
    BotRoomMemberView {
        bot_id: status.bot.id.as_str().to_owned(),
        name: status.bot.name.clone(),
        avatar_svg: Some(bot_avatar_svg(&status.bot.avatar, status.expression)),
        expression_label: bot_expression_label_for_locale(status.expression, locale).to_owned(),
        is_lead,
        is_running: matches!(status.expression, BotExpressionState::Working)
            || !status.active_workers.is_empty(),
        is_paused: status.bot.paused,
        is_remote: false,
        instance_label: None,
    }
}

fn project_room_members(
    room: &BotRoomRecord,
    status_by_id: &BTreeMap<&str, &BotStatusSnapshot>,
    locale: vibex_ui::locale::Locale,
) -> Vec<BotRoomMemberView> {
    let mut members = Vec::new();
    for mref in room.effective_member_refs() {
        let is_lead = !mref.is_remote() && mref.bot_id == room.lead_bot_id;
        if let Some(status) = (!mref.is_remote())
            .then(|| status_by_id.get(mref.bot_id.as_str()).copied())
            .flatten()
        {
            members.push(member_view_from_status(status, is_lead, locale));
        } else {
            members.push(BotRoomMemberView {
                bot_id: mref.bot_id.as_str().to_owned(),
                name: mref.bot_id.as_str().to_owned(),
                avatar_svg: None,
                expression_label: if mref.is_remote() {
                    locale.text("Remote", "远端", "遠端").to_owned()
                } else {
                    locale.text("Offline", "离线", "離線").to_owned()
                },
                is_lead,
                is_running: false,
                is_paused: false,
                is_remote: mref.is_remote(),
                instance_label: mref.instance_id.as_ref().map(|i| i.as_str().to_owned()),
            });
        }
    }
    members
}

fn project_room_message(
    msg: &BotRoomMessage,
    status_by_id: &BTreeMap<&str, &BotStatusSnapshot>,
) -> BotRoomMessageView {
    let sender_kind = match msg.sender_kind {
        BotRoomSenderKind::User => BotRoomSenderKindView::User,
        BotRoomSenderKind::Bot => BotRoomSenderKindView::Bot,
        BotRoomSenderKind::System => BotRoomSenderKindView::System,
    };
    let sender_avatar_svg = msg
        .sender_bot_id
        .as_ref()
        .and_then(|id| status_by_id.get(id.as_str()))
        .map(|s| bot_avatar_svg(&s.bot.avatar, s.expression));
    let routed_bot_names = msg
        .routed_bot_ids
        .iter()
        .map(|id| {
            status_by_id
                .get(id.as_str())
                .map(|s| s.bot.name.clone())
                .unwrap_or_else(|| id.as_str().to_owned())
        })
        .collect();
    BotRoomMessageView {
        id: msg.id.clone(),
        sender_kind,
        sender_bot_id: msg.sender_bot_id.as_ref().map(|id| id.as_str().to_owned()),
        sender_label: msg.sender_label.clone(),
        sender_avatar_svg,
        text: msg.text.clone(),
        routed_bot_names,
        created_at_ms: msg.created_at_ms,
        pending: false,
    }
}

fn format_room_preview(msg: &BotRoomMessage) -> String {
    let trimmed = msg.text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match msg.sender_kind {
        BotRoomSenderKind::Bot if !msg.sender_label.trim().is_empty() => {
            format!("{}: {}", msg.sender_label.trim(), trimmed)
        }
        _ => trimmed.to_owned(),
    }
}

/// Applies the user's locally persisted horizontal ordering to `statuses`,
/// appending any newly added Bots in their server order.
pub(crate) fn apply_bot_order(
    statuses: &[BotStatusSnapshot],
    saved_order: &[String],
) -> Vec<BotStatusSnapshot> {
    if saved_order.is_empty() || statuses.len() <= 1 {
        return statuses.to_vec();
    }
    let mut ordered = Vec::with_capacity(statuses.len());
    let mut placed = HashSet::with_capacity(statuses.len());
    for bot_id in saved_order {
        if let Some(status) = statuses
            .iter()
            .find(|status| status.bot.id.as_str() == bot_id.as_str())
            && placed.insert(status.bot.id.as_str().to_owned())
        {
            ordered.push(status.clone());
        }
    }
    for status in statuses {
        if placed.insert(status.bot.id.as_str().to_owned()) {
            ordered.push(status.clone());
        }
    }
    ordered
}

/// Shifts `bot_id` by `delta` slots within `current_ids`, clamping to valid
/// bounds. Returns `None` when `bot_id` is not present or its index is unchanged.
pub(crate) fn move_bot_in_order(
    current_ids: &[String],
    bot_id: &str,
    delta: isize,
) -> Option<Vec<String>> {
    if current_ids.len() <= 1 || delta == 0 {
        return None;
    }
    let from = current_ids.iter().position(|id| id == bot_id)?;
    let max_idx = current_ids.len().saturating_sub(1) as isize;
    let to = (from as isize + delta).clamp(0, max_idx) as usize;
    if to == from {
        return None;
    }
    let mut next = current_ids.to_vec();
    let moved = next.remove(from);
    next.insert(to, moved);
    Some(next)
}

fn autonomy_label_for_locale(
    preset: BotAutonomyPreset,
    locale: vibex_ui::locale::Locale,
) -> String {
    match preset {
        BotAutonomyPreset::Cautious => locale.text("Cautious", "谨慎", "謹慎"),
        BotAutonomyPreset::StandardEngineering => {
            locale.text("Standard engineering", "标准工程", "標準工程")
        }
        BotAutonomyPreset::HighAutonomy => locale.text("High autonomy", "高自主", "高自主"),
    }
    .to_owned()
}

fn reply_style_label_for_locale(style: BotReplyStyle, locale: vibex_ui::locale::Locale) -> String {
    match style {
        BotReplyStyle::Concise => locale.text("Concise", "简洁", "簡潔"),
        BotReplyStyle::WarmDetailed => locale.text("Warm & detailed", "细致温和", "細緻溫和"),
        BotReplyStyle::BulletPoints => locale.text("Bullet points", "要点列表", "要點列表"),
        BotReplyStyle::ChattyBurst => locale.text("Chatty bursts", "分段快聊", "分段快聊"),
    }
    .to_owned()
}

fn execution_policy_label_for_locale(
    policy: &BotExecutionPolicy,
    workspaces: &[WorkspaceSummary],
    locale: vibex_ui::locale::Locale,
) -> String {
    match policy {
        BotExecutionPolicy::DelegateCodeWork => locale
            .text(
                "Delegate code work to workers",
                "将代码任务委派给工作代理",
                "將程式碼任務委派給工作代理",
            )
            .to_owned(),
        BotExecutionPolicy::DirectInWorkspace { project_id } => {
            let project_name = workspaces
                .iter()
                .find(|space| &space.project.id == project_id)
                .map(|space| space.project.name.clone())
                .unwrap_or_else(|| project_id.as_str().to_owned());
            locale.text_filled(
                "Direct in workspace · {project}",
                "直接在工作区执行 · {project}",
                "直接在工作區執行 · {project}",
                &[("project", project_name)],
            )
        }
    }
}

/// Renders the Bot's volumetric SVG markup for native mobile image rendering.
pub(crate) fn bot_avatar_svg(avatar: &BotAvatar, expression: BotExpressionState) -> String {
    vibex_ui::bot_avatar::render_bot_avatar_svg(avatar, expression, false, 96)
}

/// Extracts the `ProjectId` from an `authorize_project:<project_id>` offer key.
pub(crate) fn parse_offer_grant_project_id(offer_id: &str) -> Option<ProjectId> {
    let raw = offer_id.strip_prefix("authorize_project:")?;
    ProjectId::parse(raw).ok()
}

fn format_quota_resume_caption(resume_at_ms: i64, locale: vibex_ui::locale::Locale) -> String {
    if let Some(utc) = DateTime::from_timestamp_millis(resume_at_ms) {
        let local = utc.with_timezone(&Local);
        return locale.text_filled(
            "Quota paused · Resumes at {time}",
            "配额已暂停 · {time} 恢复",
            "配額已暫停 · {time} 恢復",
            &[("time", local.format("%H:%M").to_string())],
        );
    }
    locale
        .text(
            "Quota paused · Auto-resume scheduled",
            "配额已暂停 · 已安排自动恢复",
            "配額已暫停 · 已排程自動恢復",
        )
        .to_owned()
}

/// Computes the 3 smart local-timezone Snooze presets for mobile (`Today 18:00` or
/// `In 3 hours`, `Tomorrow 09:00`, `Next Monday 09:00`) localized to `locale`.
pub(crate) fn build_local_snooze_presets(
    now_utc_ms: i64,
    tz_offset_minutes: i32,
    locale: vibex_ui::locale::Locale,
) -> Vec<SnoozePresetView> {
    let clamped_offset_secs = tz_offset_minutes.clamp(-14 * 60, 14 * 60) * 60;
    let offset = FixedOffset::east_opt(clamped_offset_secs)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset valid"));
    let now_utc = Utc
        .timestamp_millis_opt(now_utc_ms)
        .single()
        .unwrap_or_else(Utc::now);
    let local_now = now_utc.with_timezone(&offset);

    let mut presets = Vec::with_capacity(3);
    if local_now.hour() < 17 {
        let target_naive = local_now
            .date_naive()
            .and_time(NaiveTime::from_hms_opt(18, 0, 0).expect("18:00 valid"));
        if let Some(local_target) = offset.from_local_datetime(&target_naive).single() {
            presets.push(SnoozePresetView {
                key: "today_18".to_owned(),
                label: bot_snooze_preset_label_for_locale("today_18", "Today 18:00", locale),
                until_ms: local_target.with_timezone(&Utc).timestamp_millis(),
            });
        }
    } else {
        let three_hours_later = now_utc + Duration::hours(3);
        presets.push(SnoozePresetView {
            key: "in_3h".to_owned(),
            label: bot_snooze_preset_label_for_locale("in_3h", "In 3 hours", locale),
            until_ms: three_hours_later.timestamp_millis(),
        });
    }

    let tomorrow_date = local_now.date_naive() + Duration::days(1);
    let tomorrow_naive =
        tomorrow_date.and_time(NaiveTime::from_hms_opt(9, 0, 0).expect("09:00 valid"));
    if let Some(tomorrow_local) = offset.from_local_datetime(&tomorrow_naive).single() {
        presets.push(SnoozePresetView {
            key: "tomorrow_9".to_owned(),
            label: bot_snooze_preset_label_for_locale("tomorrow_9", "Tomorrow 09:00", locale),
            until_ms: tomorrow_local.with_timezone(&Utc).timestamp_millis(),
        });
    }

    let days_until_monday = match local_now.weekday() {
        Weekday::Mon => 7,
        Weekday::Tue => 6,
        Weekday::Wed => 5,
        Weekday::Thu => 4,
        Weekday::Fri => 3,
        Weekday::Sat => 2,
        Weekday::Sun => 1,
    };
    let next_monday_date = local_now.date_naive() + Duration::days(days_until_monday);
    let next_monday_naive =
        next_monday_date.and_time(NaiveTime::from_hms_opt(9, 0, 0).expect("09:00 valid"));
    if let Some(monday_local) = offset.from_local_datetime(&next_monday_naive).single() {
        presets.push(SnoozePresetView {
            key: "next_monday_9".to_owned(),
            label: bot_snooze_preset_label_for_locale("next_monday_9", "Next Monday 09:00", locale),
            until_ms: monday_local.with_timezone(&Utc).timestamp_millis(),
        });
    }

    presets
}

fn current_local_snooze_presets(
    now_utc_ms: i64,
    locale: vibex_ui::locale::Locale,
) -> Vec<SnoozePresetView> {
    let offset_minutes = Local::now().offset().local_minus_utc() / 60;
    build_local_snooze_presets(now_utc_ms, offset_minutes, locale)
}

pub(crate) fn is_default_bot_topic_title(title: &str, bot_name: &str) -> bool {
    if vibex_core::is_default_bot_home_title(title, bot_name) {
        return true;
    }
    let trimmed = title.trim();
    trimmed.eq_ignore_ascii_case("main")
        || trimmed.eq_ignore_ascii_case("main chat")
        || trimmed.eq_ignore_ascii_case("new session")
        || trimmed == "新会话"
        || trimmed == "新工作階段"
        || trimmed == "主会话"
        || trimmed == "主工作階段"
        || trimmed == "主对话"
        || trimmed == "主對話"
        || trimmed == "主话题"
        || trimmed == "主話題"
}

#[allow(clippy::too_many_arguments)]
fn project_bot_direct_topics(
    status: &BotStatusSnapshot,
    topics: &[BotHomeSessionSummary],
    active_session_id: Option<&str>,
    sessions: &[AgentSession],
    unread_sessions: &[String],
    local_unread_sessions: &BTreeMap<String, usize>,
    locale: vibex_ui::locale::Locale,
) -> Vec<BotDirectTopicView> {
    let unread_set: HashSet<&str> = unread_sessions.iter().map(String::as_str).collect();
    let sessions_by_id: BTreeMap<&str, &AgentSession> = sessions
        .iter()
        .map(|session| (session.id.as_str(), session))
        .collect();
    let home_session_id = status.bot.home_session_id.as_ref().map(|id| id.as_str());
    let main_chat_label = locale.text("Main chat", "主对话", "主對話");
    let untitled_topic_label = locale.text("New session", "新会话", "新會話");

    if topics.is_empty() {
        let Some(home_sid) = home_session_id else {
            return Vec::new();
        };
        let is_active = active_session_id == Some(home_sid);
        let session = sessions_by_id.get(home_sid).copied();
        let is_running = !status.bot.paused
            && session.is_some_and(|s| {
                matches!(
                    s.display_state(),
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
            });
        let desktop_unread = usize::from(!is_active && unread_set.contains(home_sid));
        let local_unread = if is_active {
            0
        } else {
            local_unread_sessions.get(home_sid).copied().unwrap_or(0)
        };
        return vec![BotDirectTopicView {
            bot_id: status.bot.id.as_str().to_owned(),
            session_id: home_sid.to_owned(),
            title: main_chat_label.to_owned(),
            is_home: true,
            is_archived: false,
            is_active,
            is_running,
            unread_count: if is_active {
                0
            } else {
                status.unread_count.max(desktop_unread).max(local_unread)
            },
            pending_attention_count: status.needs_you.len(),
            preview: None,
            updated_at_ms: status.bot.updated_at_ms,
        }];
    }

    let mut ordered: Vec<&BotHomeSessionSummary> = topics.iter().collect();
    ordered.sort_by(|a, b| {
        let a_home = a.is_home || home_session_id == Some(a.session_id.as_str());
        let b_home = b.is_home || home_session_id == Some(b.session_id.as_str());
        b_home
            .cmp(&a_home)
            .then_with(|| a.archived_at_ms.is_some().cmp(&b.archived_at_ms.is_some()))
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str()))
    });

    ordered
        .into_iter()
        .map(|topic| {
            let sid = topic.session_id.as_str();
            let is_home = topic.is_home || home_session_id == Some(sid);
            let is_archived = !is_home && topic.archived_at_ms.is_some();
            let is_active = active_session_id == Some(sid);
            let session = sessions_by_id.get(sid).copied();
            let state = session
                .map(AgentSession::display_state)
                .unwrap_or(topic.state);
            let is_running = !status.bot.paused
                && matches!(
                    state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
            let desktop_unread = usize::from(!is_active && unread_set.contains(sid));
            let local_unread = if is_active {
                0
            } else {
                local_unread_sessions.get(sid).copied().unwrap_or(0)
            };
            let unread_count = if is_active {
                0
            } else {
                (topic.unread_count as usize)
                    .max(desktop_unread)
                    .max(local_unread)
            };
            let trimmed = topic.title.trim();
            let title = if is_home {
                main_chat_label.to_owned()
            } else if !is_default_bot_topic_title(trimmed, &status.bot.name)
                && !vibex_core::is_internal_provenance_envelope_text(trimmed)
            {
                trimmed.to_owned()
            } else if let Some(preview) = topic
                .preview
                .as_deref()
                .and_then(vibex_core::sanitize_bot_preview_text)
            {
                preview
            } else {
                untitled_topic_label.to_owned()
            };
            BotDirectTopicView {
                bot_id: status.bot.id.as_str().to_owned(),
                session_id: sid.to_owned(),
                title,
                is_home,
                is_archived,
                is_active,
                is_running,
                unread_count,
                pending_attention_count: topic.pending_attention_count as usize,
                preview: topic.preview.clone(),
                updated_at_ms: session
                    .map(|s| s.updated_at_ms)
                    .unwrap_or(topic.updated_at_ms)
                    .max(topic.updated_at_ms),
            }
        })
        .collect()
}

/// Resolves Desktop `vibex-bot-ui`'s exact 5-tier second-line priority summary
/// for a Bot row:
/// 1. `Needs you · {title}` (Warning)
/// 2. Running background workers or active managed project sessions (Accent)
/// 3. Soonest pending watch (`Waiting · {title}`) (Muted)
/// 4. Latest sanitized direct-topic preview (Muted)
/// 5. Bot description or fallback `"Ready to chat"` (Muted)
fn resolve_bot_second_line_summary(
    status: &BotStatusSnapshot,
    topics: &[BotDirectTopicView],
    locale: vibex_ui::locale::Locale,
) -> (String, BotSecondLineTone) {
    if let Some(entry) = status.needs_you.first() {
        let label = locale.text_filled(
            "Needs you · {title}",
            "待确认 · {title}",
            "待確認 · {title}",
            &[("title", entry.title.clone())],
        );
        return (label, BotSecondLineTone::Warning);
    }

    let worker_count = status.active_workers.len();
    if worker_count > 0 {
        let label = if worker_count == 1 {
            locale
                .text(
                    "Running 1 background task",
                    "正在运行 1 个后台任务",
                    "正在執行 1 個背景任務",
                )
                .to_owned()
        } else {
            locale.text_filled(
                "Running {count} background tasks",
                "正在运行 {count} 个后台任务",
                "正在執行 {count} 個背景任務",
                &[("count", worker_count.to_string())],
            )
        };
        return (label, BotSecondLineTone::Accent);
    }

    let active_managed = status
        .managed_sessions
        .iter()
        .filter(|s| {
            s.custody_state == BotManagedSessionState::Controlled
                || matches!(
                    s.session_state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
        })
        .count();
    if active_managed > 0 {
        let label = if active_managed == 1 {
            locale
                .text(
                    "1 managed session active",
                    "1 个托管会话进行中",
                    "1 個託管會話進行中",
                )
                .to_owned()
        } else {
            locale.text_filled(
                "{count} managed sessions active",
                "{count} 个托管会话进行中",
                "{count} 個託管會話進行中",
                &[("count", active_managed.to_string())],
            )
        };
        return (label, BotSecondLineTone::Accent);
    }

    if let Some(wait) = status.pending_waits.iter().min_by_key(|w| w.due_at_ms) {
        let wait_text = vibex_core::sanitize_bot_preview_text(&wait.prompt).unwrap_or_else(|| {
            match wait.kind {
                vibex_core::BotWaitKind::WatchPr => locale.text("PR watch", "PR 监听", "PR 監聽"),
                vibex_core::BotWaitKind::CheckBack => {
                    locale.text("Check back", "定时回查", "定時回查")
                }
                vibex_core::BotWaitKind::QuotaResume => {
                    locale.text("Quota resume", "额度恢复", "額度恢復")
                }
                vibex_core::BotWaitKind::CloudAssistantHandoff => {
                    locale.text("Cloud handoff", "云端委派", "雲端委派")
                }
            }
            .to_owned()
        });
        let label = locale.text_filled(
            "Waiting · {title}",
            "等待中 · {title}",
            "等待中 · {title}",
            &[("title", wait_text)],
        );
        return (label, BotSecondLineTone::Muted);
    }

    let latest_preview = topics
        .iter()
        .filter(|t| !t.is_archived)
        .max_by_key(|t| t.updated_at_ms)
        .and_then(|t| t.preview.as_deref())
        .and_then(vibex_core::sanitize_bot_preview_text);
    let text = latest_preview
        .or_else(|| {
            let trimmed = status.bot.description.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
        .unwrap_or_else(|| {
            locale
                .text("Ready to chat", "随时可以对话", "隨時可以對話")
                .to_owned()
        });
    (text, BotSecondLineTone::Muted)
}

fn bot_activity_timestamp_ms(
    status: &BotStatusSnapshot,
    topics: &[BotDirectTopicView],
    session_to_bot: &BTreeMap<String, BotId>,
    sessions: &[AgentSession],
) -> i64 {
    let mut latest = status.bot.updated_at_ms;
    for topic in topics {
        if !topic.is_archived {
            latest = latest.max(topic.updated_at_ms);
        }
    }
    for session in sessions {
        if session_to_bot.get(session.id.as_str()) == Some(&status.bot.id)
            || session.workspace_id == status.bot.home_workspace_id
        {
            latest = latest.max(session.updated_at_ms);
        }
    }
    latest
}

#[allow(clippy::too_many_arguments)]
fn project_sidebar_rows(
    statuses: &[BotStatusSnapshot],
    active_bot_id: Option<&BotId>,
    active_session_id: Option<&str>,
    session_to_bot: &BTreeMap<String, BotId>,
    session_kinds: &BTreeMap<String, vibex_core::BotSessionKind>,
    topics_by_bot: &BTreeMap<BotId, Vec<BotHomeSessionSummary>>,
    topics_supported: bool,
    sessions: &[AgentSession],
    unread_sessions: &[String],
    local_unread: &BTreeMap<String, usize>,
    local_unread_sessions: &BTreeMap<String, usize>,
    bot_tags: &BTreeMap<String, String>,
    locale: vibex_ui::locale::Locale,
) -> Vec<BotSidebarRowView> {
    let unread_set: HashSet<&str> = unread_sessions.iter().map(String::as_str).collect();
    let active_state_session_ids: HashSet<&str> = sessions
        .iter()
        .filter(|session| {
            matches!(
                session.display_state(),
                AgentSessionState::Running
                    | AgentSessionState::Initializing
                    | AgentSessionState::NeedsInput
                    | AgentSessionState::Error
            )
        })
        .map(|session| session.id.as_str())
        .collect();
    statuses
        .iter()
        .map(|status| {
            let bot_id_str = status.bot.id.as_str();
            let active = active_bot_id.is_some_and(|id| id == &status.bot.id);
            let topics = project_bot_direct_topics(
                status,
                topics_by_bot
                    .get(&status.bot.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
                active_session_id,
                sessions,
                unread_sessions,
                local_unread_sessions,
                locale,
            );
            let mut desktop_unread_count = 0usize;
            for (sid, owner) in session_to_bot {
                if owner == &status.bot.id
                    && !session_kinds
                        .get(sid.as_str())
                        .is_some_and(|kind| kind.suppresses_terminal_notifications())
                    && active_session_id != Some(sid.as_str())
                    && !active_state_session_ids.contains(sid.as_str())
                    && unread_set.contains(sid.as_str())
                {
                    desktop_unread_count += 1;
                }
            }
            let topics_unread_count: usize = topics
                .iter()
                .filter(|topic| !topic.is_archived && !topic.is_active)
                .map(|topic| topic.unread_count)
                .sum();
            let local_unread_count = local_unread.get(bot_id_str).copied().unwrap_or(0);
            let unread_count = if active {
                0
            } else {
                status
                    .unread_count
                    .max(desktop_unread_count)
                    .max(local_unread_count)
                    .max(topics_unread_count)
            };
            let any_session_running = sessions.iter().any(|session| {
                matches!(
                    session.display_state(),
                    AgentSessionState::Running | AgentSessionState::Initializing
                ) && (session_to_bot.get(session.id.as_str()) == Some(&status.bot.id)
                    || session.workspace_id == status.bot.home_workspace_id)
            }) || topics.iter().any(|topic| topic.is_running);
            let is_running = !status.bot.paused
                && (status.expression == BotExpressionState::Working
                    || !status.active_workers.is_empty()
                    || any_session_running);

            let (second_line, second_line_tone) =
                resolve_bot_second_line_summary(status, &topics, locale);
            let activity_ts_ms =
                bot_activity_timestamp_ms(status, &topics, session_to_bot, sessions);
            let managed_session_count = status
                .managed_sessions
                .iter()
                .filter(|item| item.custody_state.is_active())
                .count();
            let is_quota_limited = status.quota_resume_at_ms.is_some() && !is_running;

            BotSidebarRowView {
                bot_id: bot_id_str.to_owned(),
                name: status.bot.name.clone(),
                avatar_svg: Some(bot_avatar_svg(&status.bot.avatar, status.expression)),
                accent_hex: bot_avatar_accent_hex(status.bot.avatar.tile_color),
                tag: bot_tags.get(bot_id_str).cloned(),
                expression_label: bot_expression_label_for_locale(status.expression, locale)
                    .to_owned(),
                second_line,
                second_line_tone,
                activity_ts_ms,
                active_workers: status.active_workers.len(),
                managed_session_count,
                needs_you_count: status.needs_you.len(),
                unread_count,
                is_running,
                is_paused: status.bot.paused,
                is_quota_limited,
                active,
                bot_kind: if status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
                    BotSidebarBotKind::CloudAssistant
                } else {
                    BotSidebarBotKind::Local
                },
                topics_supported,
                topics,
            }
        })
        .collect()
}

const LINKED_BOT_ROW_PREFIX: &str = "peer:";

pub(crate) fn encode_linked_bot_row_id(instance_id: &str, remote_bot_id: &BotId) -> String {
    format!(
        "{LINKED_BOT_ROW_PREFIX}{instance_id}:{}",
        remote_bot_id.as_str()
    )
}

pub(crate) fn decode_linked_bot_row_id(row_id: &str) -> Option<(&str, &str)> {
    let rest = row_id.strip_prefix(LINKED_BOT_ROW_PREFIX)?;
    let (instance_id, remote_bot_id) = rest.rsplit_once(':')?;
    if instance_id.trim().is_empty() || remote_bot_id.trim().is_empty() {
        return None;
    }
    Some((instance_id, remote_bot_id))
}

fn parse_linked_avatar_color(raw: &str) -> Option<BotAvatarColor> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && hex.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        )
    {
        return Some(BotAvatarColor::Custom { r, g, b });
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "slate" => Some(BotAvatarColor::Slate),
        "indigo" => Some(BotAvatarColor::Indigo),
        "sky" => Some(BotAvatarColor::Sky),
        "teal" => Some(BotAvatarColor::Teal),
        "emerald" => Some(BotAvatarColor::Emerald),
        "amber" => Some(BotAvatarColor::Amber),
        "coral" => Some(BotAvatarColor::Coral),
        "rose" => Some(BotAvatarColor::Rose),
        "plum" => Some(BotAvatarColor::Plum),
        "obsidian" => Some(BotAvatarColor::Obsidian),
        "monochrome" => Some(BotAvatarColor::Monochrome),
        _ => None,
    }
}

fn resolve_linked_bot_avatar(
    seed_key: &str,
    summary: Option<&DiscoverablePeerBotSummary>,
) -> BotAvatar {
    if let Some(avatar) = summary.and_then(|s| s.avatar.clone()) {
        return avatar;
    }
    let presets = vibex_ui::bot_avatar::gallery_presets();
    let seed = vibex_ui::bot_avatar::hash_seed(seed_key);
    let preset = summary
        .and_then(|s| s.avatar_id.as_deref())
        .and_then(|id| presets.iter().find(|p| p.spec.id == id))
        .or_else(|| presets.get((seed as usize) % presets.len().max(1)));
    let (spec, default_color) = match preset {
        Some(p) => (p.spec.clone(), p.default_color),
        None => (
            vibex_ui::bot_avatar::resolve_bot_silhouette(&BotAvatar::default()),
            BotAvatarColor::Indigo,
        ),
    };
    let tile_color = summary
        .and_then(|s| s.avatar_color.as_deref())
        .and_then(parse_linked_avatar_color)
        .unwrap_or(default_color);
    BotAvatar {
        kind: BotAvatarKind::Silhouette { spec },
        tile_color,
        outfit: None,
        revision: 1,
    }
}

fn project_linked_sidebar_rows(
    peer_instances: &[PeerInstanceSummary],
    remote_peer_bots: &BTreeMap<String, Vec<DiscoverablePeerBotSummary>>,
    active_peer_direct: Option<&(String, BotId)>,
    locale: vibex_ui::locale::Locale,
) -> Vec<BotSidebarRowView> {
    let mut colleagues: Vec<&PeerInstanceSummary> = peer_instances
        .iter()
        .filter(|peer| peer.trust_tier == PeerTrustTier::RestrictedPeer)
        .collect();
    colleagues.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
            .then_with(|| a.instance_id.cmp(&b.instance_id))
    });

    let mut rows = Vec::new();
    for peer in colleagues {
        let Some(bots) = remote_peer_bots.get(&peer.instance_id) else {
            continue;
        };
        let mut sorted_bots: Vec<&DiscoverablePeerBotSummary> = bots.iter().collect();
        sorted_bots.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.bot_id.as_str().cmp(b.bot_id.as_str()))
        });
        let peer_label = if peer.display_name.trim().is_empty() {
            peer.instance_id.as_str()
        } else {
            peer.display_name.trim()
        };
        for remote_bot in sorted_bots {
            let row_bot_id = encode_linked_bot_row_id(&peer.instance_id, &remote_bot.bot_id);
            let expression = if !peer.online || remote_bot.paused {
                BotExpressionState::Paused
            } else {
                BotExpressionState::Idle
            };
            let avatar = resolve_linked_bot_avatar(&row_bot_id, Some(remote_bot));
            let expression_label = if !peer.online {
                locale.text("Offline", "离线", "離線").to_owned()
            } else if remote_bot.paused {
                locale.text("Paused", "已暂停", "已暫停").to_owned()
            } else {
                locale.text("Online", "在线", "在線").to_owned()
            };
            let second_line =
                if peer.online && !remote_bot.paused && !remote_bot.description.trim().is_empty() {
                    remote_bot.description.trim().to_owned()
                } else {
                    format!("{expression_label} · {peer_label}")
                };
            let active = active_peer_direct
                .is_some_and(|(iid, rbid)| iid == &peer.instance_id && rbid == &remote_bot.bot_id);
            rows.push(BotSidebarRowView {
                bot_id: row_bot_id,
                name: remote_bot.name.clone(),
                avatar_svg: Some(bot_avatar_svg(&avatar, expression)),
                accent_hex: bot_avatar_accent_hex(avatar.tile_color),
                tag: Some(peer_label.to_owned()),
                expression_label,
                second_line,
                second_line_tone: BotSecondLineTone::Muted,
                activity_ts_ms: peer.last_seen_at_ms.unwrap_or(0),
                active_workers: 0,
                managed_session_count: 0,
                needs_you_count: 0,
                unread_count: 0,
                is_running: false,
                is_paused: remote_bot.paused,
                is_quota_limited: false,
                active,
                bot_kind: BotSidebarBotKind::Linked,
                topics_supported: false,
                topics: Vec::new(),
            });
        }
    }
    rows
}

fn project_peer_direct_turns(
    messages: &[PeerDirectChatMessage],
    locale: vibex_ui::locale::Locale,
) -> Vec<PeerDirectChatTurnView> {
    messages
        .iter()
        .map(|msg| {
            let pending = matches!(
                msg.phase,
                PeerCollaborationPhase::Dispatching
                    | PeerCollaborationPhase::Running
                    | PeerCollaborationPhase::Negotiating
                    | PeerCollaborationPhase::ClaimedQueued
                    | PeerCollaborationPhase::ClaimedWorking
            );
            let status_label = match msg.phase {
                PeerCollaborationPhase::Dispatching | PeerCollaborationPhase::ClaimedQueued => {
                    Some(
                        locale
                            .text(
                                "Sending to linked Bot…",
                                "正在发送给互联 Bot…",
                                "正在傳送給互聯 Bot…",
                            )
                            .to_owned(),
                    )
                }
                PeerCollaborationPhase::Running
                | PeerCollaborationPhase::Negotiating
                | PeerCollaborationPhase::ClaimedWorking => Some(
                    locale
                        .text("Thinking…", "正在回复…", "正在回覆…")
                        .to_owned(),
                ),
                PeerCollaborationPhase::AwaitingOwnerReply
                | PeerCollaborationPhase::AwaitingConsensusApproval
                | PeerCollaborationPhase::DraftReady => Some(
                    locale
                        .text(
                            "Awaiting review on peer",
                            "等待对方审核确认",
                            "等待對方審核確認",
                        )
                        .to_owned(),
                ),
                PeerCollaborationPhase::Declined => {
                    Some(locale.text("Declined", "已被拒绝", "已被拒絕").to_owned())
                }
                PeerCollaborationPhase::Canceled => {
                    Some(locale.text("Canceled", "已取消", "已取消").to_owned())
                }
                PeerCollaborationPhase::Expired => {
                    Some(locale.text("Timed out", "已超时", "已逾時").to_owned())
                }
                PeerCollaborationPhase::Failed => {
                    Some(locale.text("Failed", "发送失败", "傳送失敗").to_owned())
                }
                PeerCollaborationPhase::Completed => None,
            };
            let reply_text = msg
                .reply_text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            let error_text = msg
                .error_text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            PeerDirectChatTurnView {
                id: msg.id.clone(),
                prompt_text: msg.prompt_text.clone(),
                reply_text,
                error_text,
                status_label,
                pending,
                created_at_ms: msg.created_at_ms,
                updated_at_ms: msg.updated_at_ms,
            }
        })
        .collect()
}

fn format_runtime_summary(bot: &BotRecord) -> String {
    let Some(runtime) = bot.default_runtime.as_ref() else {
        return String::new();
    };
    let agent = runtime.agent_id.as_str();
    match runtime.model.model_id() {
        Some(model) if !model.trim().is_empty() => format!("{agent} · {model}"),
        _ => agent.to_owned(),
    }
}

fn project_routines(
    routines: &[ScheduledTask],
    locale: vibex_ui::locale::Locale,
) -> Vec<BotRoutineRowView> {
    routines
        .iter()
        .filter(|task| task.status != ScheduledTaskStatus::Deleted)
        .map(|task| {
            let schedule = match &task.schedule {
                ScheduledTaskSchedule::OneShot(one) => {
                    DateTime::from_timestamp_millis(one.run_at_ms)
                        .map(|utc| utc.with_timezone(&Local).format("%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| locale.text("One-shot", "单次", "單次").to_owned())
                }
                ScheduledTaskSchedule::Interval(interval) => {
                    let mins = (interval.every_seconds / 60).max(1);
                    if mins >= 60 && mins.is_multiple_of(60) {
                        locale.text_filled(
                            "Every {n}h",
                            "每 {n} 小时",
                            "每 {n} 小時",
                            &[("n", (mins / 60).to_string())],
                        )
                    } else {
                        locale.text_filled(
                            "Every {n}m",
                            "每 {n} 分钟",
                            "每 {n} 分鐘",
                            &[("n", mins.to_string())],
                        )
                    }
                }
                ScheduledTaskSchedule::Daily(daily) => {
                    let h = daily.local_time_minutes / 60;
                    let m = daily.local_time_minutes % 60;
                    locale.text_filled(
                        "Daily {time}",
                        "每天 {time}",
                        "每天 {time}",
                        &[("time", format!("{h:02}:{m:02}"))],
                    )
                }
            };
            BotRoutineRowView {
                id: task.id.as_str().to_owned(),
                title: task.title.clone(),
                schedule,
                enabled: task.status == ScheduledTaskStatus::Active,
            }
        })
        .collect()
}

fn project_waits(waits: &[BotWait], locale: vibex_ui::locale::Locale) -> Vec<BotWaitRowView> {
    waits
        .iter()
        .map(|wait| {
            let due_label = DateTime::from_timestamp_millis(wait.due_at_ms)
                .map(|utc| utc.with_timezone(&Local).format("%m-%d %H:%M").to_string())
                .unwrap_or_else(|| locale.text("Scheduled", "已排程", "已排程").to_owned());
            BotWaitRowView {
                id: wait.id.as_str().to_owned(),
                prompt: wait.prompt.clone(),
                due_label,
            }
        })
        .collect()
}

fn project_authorized_projects(
    bot: &BotRecord,
    workspaces: &[WorkspaceSummary],
    excluded: &BotExcludedIds,
) -> Vec<BotAuthorizedProjectRowView> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for space in workspaces {
        if excluded.is_bot_workspace(space) || space.workspace.id == bot.home_workspace_id {
            continue;
        }
        let pid = space.project.id.as_str().to_owned();
        if !seen.insert(pid.clone()) {
            continue;
        }
        let authorized = bot
            .allowed_project_ids
            .iter()
            .any(|id| id == &space.project.id);
        rows.push(BotAuthorizedProjectRowView {
            project_id: pid,
            name: space.project.name.clone(),
            root_path: space.project.root_path.clone(),
            authorized,
        });
    }
    rows.sort_by(|a, b| {
        b.authorized
            .cmp(&a.authorized)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    rows
}

fn project_managed_sessions(
    sessions: &[BotManagedSessionSummary],
    locale: vibex_ui::locale::Locale,
) -> Vec<BotManagedSessionRowView> {
    sessions
        .iter()
        .filter(|item| item.custody_state.is_active())
        .map(|item| {
            let is_paused_by_human = item.custody_state == BotManagedSessionState::PausedByHuman;
            let custody_label = if is_paused_by_human {
                locale
                    .text("Paused by you", "由你接管中", "由你接管中")
                    .to_owned()
            } else {
                locale
                    .text("Bot controlled", "Bot 托管中", "Bot 託管中")
                    .to_owned()
            };
            BotManagedSessionRowView {
                session_id: item.session_id.as_str().to_owned(),
                title: item.title.clone(),
                project_name: item.project_name.clone(),
                custody_label,
                is_paused_by_human,
            }
        })
        .collect()
}

fn project_chat_banner(
    status: &BotStatusSnapshot,
    active_session_id: Option<&str>,
    topics: Vec<BotDirectTopicView>,
    topics_supported: bool,
    locale: vibex_ui::locale::Locale,
) -> BotChatBannerView {
    let first_look_summary = status
        .first_look
        .as_ref()
        .filter(|fl| !fl.completed && !fl.steps.is_empty())
        .map(|fl| {
            let done = fl
                .steps
                .iter()
                .filter(|step| step.status == FirstLookStepStatus::Done)
                .count();
            format!(
                "{} · {}/{}",
                locale.text("First Look checklist", "首次巡检清单", "首次巡檢清單"),
                done,
                fl.steps.len()
            )
        });
    let quota_resume_caption = status
        .quota_resume_at_ms
        .map(|ts| format_quota_resume_caption(ts, locale));
    let active_topic = active_session_id
        .and_then(|sid| topics.iter().find(|topic| topic.session_id == sid))
        .or_else(|| topics.iter().find(|topic| topic.is_active))
        .or_else(|| topics.iter().find(|topic| topic.is_home));
    let main_chat_label = locale.text("Main chat", "主对话", "主對話");
    let (resolved_session_id, active_topic_title, active_topic_is_home, active_topic_is_archived) =
        match active_topic {
            Some(topic) => (
                Some(topic.session_id.clone()),
                topic.title.clone(),
                topic.is_home,
                topic.is_archived,
            ),
            None => (
                active_session_id.map(str::to_owned).or_else(|| {
                    status
                        .bot
                        .home_session_id
                        .as_ref()
                        .map(|id| id.as_str().to_owned())
                }),
                main_chat_label.to_owned(),
                true,
                false,
            ),
        };
    let unarchived_topic_count = topics.iter().filter(|topic| !topic.is_archived).count();
    let topic_count = if topics.is_empty() {
        usize::from(resolved_session_id.is_some())
    } else {
        unarchived_topic_count.max(1)
    };
    let managed_session_count = status
        .managed_sessions
        .iter()
        .filter(|item| item.custody_state.is_active())
        .count();
    let managed_controlled_count = status
        .managed_sessions
        .iter()
        .filter(|item| item.custody_state == BotManagedSessionState::Controlled)
        .count();
    let needs_you_preview_title = status
        .needs_you
        .first()
        .map(|entry| entry.title.trim().to_owned())
        .filter(|title| !title.is_empty());

    BotChatBannerView {
        bot_id: status.bot.id.as_str().to_owned(),
        bot_name: status.bot.name.clone(),
        bot_description: status.bot.description.clone(),
        is_cloud_assistant: status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant,
        expression_label: bot_expression_label_for_locale(status.expression, locale).to_owned(),
        is_paused: status.bot.paused,
        authority_host_label: status.authority_host_label.clone(),
        is_headless_server: status.is_headless_server,
        avatar_svg: Some(bot_avatar_svg(&status.bot.avatar, status.expression)),
        active_worker_count: status.active_workers.len(),
        managed_session_count,
        managed_controlled_count,
        needs_you_count: status.needs_you.len(),
        needs_you_preview_title,
        first_look_summary,
        quota_resume_caption,
        // Project authorization lives exclusively in Bot Detail -> Computer, never
        // as an inline offer banner inside direct Bot chat (matches Desktop).
        offers: Vec::new(),
        active_session_id: resolved_session_id,
        active_topic_title,
        active_topic_is_home,
        active_topic_is_archived,
        topic_count,
        topics_supported,
        topics,
    }
}

fn project_today_summary(digest: &BotTodayDigest) -> BotTodaySummaryView {
    BotTodaySummaryView {
        delivered: digest
            .delivered
            .iter()
            .take(6)
            .map(|entry| entry.title.clone())
            .collect(),
        blockers: digest
            .blockers
            .iter()
            .take(6)
            .map(|entry| entry.title.clone())
            .collect(),
    }
}

fn project_suggestions(suggestions: &[BotUpNextSuggestion]) -> Vec<BotUpNextRowView> {
    suggestions
        .iter()
        .filter(|suggestion| suggestion.status == BotSuggestionStatus::Listed)
        .map(|suggestion| BotUpNextRowView {
            id: suggestion.id.clone(),
            title: suggestion.title.clone(),
            detail: suggestion.detail.clone(),
        })
        .collect()
}

fn project_memory_summary(memory: &BotMemorySnapshot, bot: &BotRecord) -> BotMemorySummaryView {
    // Preserve full Markdown structure (headings, blank lines, lists, code fences)
    // so mobile Bot Detail renders real Markdown and handles expand/collapse locally.
    let excerpt = memory.global_markdown.trim().to_owned();
    let soul_excerpt = memory.soul.trim().to_owned();
    let topics = memory
        .topic_files
        .iter()
        .map(|topic| BotMemoryTopicRowView {
            slug: topic.slug.clone(),
            title: topic.title.clone(),
            lines: topic.lines,
            kib: topic.bytes / 1024,
        })
        .collect();
    let recent_journal = memory
        .recent_journal
        .iter()
        .take(6)
        .map(|entry| BotMemoryJournalRowView {
            id: entry.id.clone(),
            action: entry.action.clone(),
            summary: entry.summary.clone(),
        })
        .collect();
    BotMemorySummaryView {
        home_dir: memory.home_dir.clone(),
        global_lines: memory.global_lines,
        global_max_lines: memory.global_max_lines,
        global_kib: memory.global_bytes / 1024,
        global_max_kib: memory.global_max_bytes / 1024,
        has_soul_drift: memory.soul_drift.is_some(),
        excerpt,
        soul_excerpt,
        topics,
        recent_journal,
        look_around_enabled: bot.look_around.enabled,
        look_around_interval_minutes: bot.look_around.interval_minutes,
    }
}

fn project_rooms_for_bot(
    bot_id: &BotId,
    rooms: &[BotRoomRecord],
    statuses: &[BotStatusSnapshot],
) -> Vec<BotRoomRowView> {
    let name_for = |id: &BotId| -> String {
        statuses
            .iter()
            .find(|status| &status.bot.id == id)
            .map(|status| status.bot.name.clone())
            .unwrap_or_else(|| id.as_str().to_owned())
    };
    rooms
        .iter()
        .filter(|room| {
            room.effective_member_refs()
                .iter()
                .any(|member| member.is_local() && &member.bot_id == bot_id)
        })
        .map(|room| BotRoomRowView {
            id: room.id.clone(),
            title: room.title.clone(),
            member_count: room.effective_member_refs().len(),
            lead_name: name_for(&room.lead_bot_id),
            last_addressed_name: room.last_addressed_bot_id.as_ref().map(name_for),
        })
        .collect()
}

fn project_needs_you_cards(
    entries: &[BotNeedsYouEntry],
    statuses: &[BotStatusSnapshot],
    presets: &[SnoozePresetView],
) -> Vec<NeedsYouCardView> {
    entries
        .iter()
        .map(|entry| {
            let avatar_svg = statuses
                .iter()
                .find(|status| status.bot.id == entry.bot_id)
                .map(|status| bot_avatar_svg(&status.bot.avatar, status.expression));
            let target_session_id = entry
                .worker_session_id
                .as_ref()
                .unwrap_or(&entry.session_id)
                .as_str()
                .to_owned();
            let (title, detail, cloud_can_approve, is_cloud_card) =
                if let Some(ref cloud) = entry.cloud_action {
                    let prefix = match cloud.kind {
                        vibex_core::CloudAssistantNeedsYouKind::ApproveHandoffSend => {
                            format!("→ {} · {}", cloud.cloud_bot_name, entry.title)
                        }
                        vibex_core::CloudAssistantNeedsYouKind::ApproveCloudAction => {
                            format!("{} · {}", cloud.cloud_bot_name, entry.title)
                        }
                        vibex_core::CloudAssistantNeedsYouKind::ExternalAppRequired => {
                            format!("{} · {}", cloud.connector_display_name, entry.title)
                        }
                    };
                    let mut parts = Vec::new();
                    match cloud.kind {
                        vibex_core::CloudAssistantNeedsYouKind::ApproveHandoffSend => {
                            parts.push(format!(
                                "Will send to {} (external cloud service)",
                                cloud.cloud_bot_name
                            ));
                            if cloud.redaction_warning {
                                parts.push(
                                    "Potential secret detected and masked. Review before sending."
                                        .to_string(),
                                );
                            }
                            if let Some(draft) = cloud
                                .outbound_draft
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                            {
                                parts.push(draft.trim().to_string());
                            }
                        }
                        vibex_core::CloudAssistantNeedsYouKind::ApproveCloudAction => {
                            if cloud.once_only {
                                parts.push(format!(
                                    "From {} · Acts on external account · Single-use only",
                                    cloud.cloud_bot_name
                                ));
                            } else {
                                parts.push(format!(
                                    "From {} · Acts on external account",
                                    cloud.cloud_bot_name
                                ));
                            }
                            if !entry.detail.trim().is_empty() {
                                parts.push(entry.detail.trim().to_string());
                            }
                        }
                        vibex_core::CloudAssistantNeedsYouKind::ExternalAppRequired => {
                            parts.push(format!(
                                "Open {} to complete this confirmation.",
                                cloud.connector_display_name
                            ));
                            if let Some(url) = cloud.external_url.as_deref() {
                                parts.push(url.to_string());
                            }
                        }
                    }
                    let can_app = match cloud.kind {
                        vibex_core::CloudAssistantNeedsYouKind::ApproveHandoffSend => true,
                        vibex_core::CloudAssistantNeedsYouKind::ApproveCloudAction => {
                            cloud.approval_options.iter().any(|o| {
                                o.kind == vibex_core::CloudAssistantApprovalOptionKind::AllowOnce
                                    || (!cloud.once_only && o.kind.is_allow())
                            })
                        }
                        vibex_core::CloudAssistantNeedsYouKind::ExternalAppRequired => false,
                    };
                    (prefix, parts.join("\n"), can_app, true)
                } else {
                    let t = match entry
                        .source_instance_label
                        .as_deref()
                        .or(entry.source_instance_id.as_deref())
                    {
                        Some(label) => format!("@{label} · {}", entry.title),
                        None => entry.title.clone(),
                    };
                    (t, entry.detail.clone(), false, false)
                };
            let peer_action_kind = entry.peer_action_kind.map(|k| match k {
                vibex_core::PeerNeedsYouActionKind::ReviewOutboundDraft => {
                    PeerNeedsYouCardKind::ReviewOutboundDraft
                }
                vibex_core::PeerNeedsYouActionKind::AnswerColleagueQuestion => {
                    PeerNeedsYouCardKind::AnswerColleagueQuestion
                }
                vibex_core::PeerNeedsYouActionKind::ApproveConsensus => {
                    PeerNeedsYouCardKind::ApproveConsensus
                }
                vibex_core::PeerNeedsYouActionKind::ClaimHandoffTask => {
                    PeerNeedsYouCardKind::ClaimHandoffTask
                }
            });
            NeedsYouCardView {
                id: entry.id.clone(),
                bot_id: entry.bot_id.as_str().to_owned(),
                bot_name: entry.bot_name.clone(),
                avatar_svg,
                title,
                detail,
                options: entry.options.clone(),
                target_session_id,
                can_approve: entry.approval_request_id.is_some() || cloud_can_approve,
                can_snooze: entry.item_id.is_some()
                    && entry.peer_collaboration_id.is_none()
                    && !is_cloud_card,
                can_dismiss: entry.peer_collaboration_id.is_none() || is_cloud_card,
                snooze_presets: if entry.item_id.is_some()
                    && entry.peer_collaboration_id.is_none()
                    && !is_cloud_card
                {
                    presets.to_vec()
                } else {
                    Vec::new()
                },
                peer_collaboration_id: entry.peer_collaboration_id.clone(),
                peer_action_kind,
                peer_recipient_label: entry.peer_recipient_label.clone(),
                peer_reply_draft: entry.peer_reply_draft.clone(),
                peer_redaction_warning: entry.peer_redaction_warning.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotAvatarColor, BotExecutionPolicy,
        BotLookAroundConfig, BotMemoryConfig, BotOutfitId, BotReplyStyle, ProjectRecord,
        SessionToolSettings, VibexSessionId, WorkspaceId, WorkspaceMode, WorkspaceRecord,
    };

    fn sample_bot_record(
        id: &str,
        home_ws: &WorkspaceId,
        home_session: &VibexSessionId,
    ) -> BotRecord {
        BotRecord {
            id: BotId::parse(id).expect("valid bot id"),
            slug: "nova".to_owned(),
            name: "Nova".to_owned(),
            description: "Release coordinator".to_owned(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: BotAvatar {
                kind: vibex_core::BotAvatarKind::default(),
                tile_color: BotAvatarColor::Indigo,
                outfit: Some(BotOutfitId::Release),
                revision: 1,
            },
            reply_style: BotReplyStyle::default(),
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: home_ws.clone(),
            home_session_id: Some(home_session.clone()),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 0,
            updated_at_ms: 0,
            archived_at_ms: None,
        }
    }

    #[test]
    fn bot_avatar_svg_renders_volumetric_silhouette() {
        let avatar = BotAvatar {
            kind: vibex_core::BotAvatarKind::default(),
            tile_color: BotAvatarColor::Teal,
            outfit: Some(BotOutfitId::Reviewer),
            revision: 1,
        };
        let svg = bot_avatar_svg(&avatar, BotExpressionState::Working);
        assert!(svg.starts_with("<svg "));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn local_snooze_presets_switch_between_today_18_and_in_3h() {
        // 10:00 UTC + 08:00 = 18:00 local -> >= 17:00 => "in_3h"
        let evening = Utc.with_ymd_and_hms(2026, 5, 11, 10, 0, 0).unwrap();
        let evening_presets = build_local_snooze_presets(
            evening.timestamp_millis(),
            8 * 60,
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(evening_presets.len(), 3);
        assert_eq!(evening_presets[0].key, "in_3h");
        assert_eq!(evening_presets[1].key, "tomorrow_9");
        assert_eq!(evening_presets[2].key, "next_monday_9");

        // 06:00 UTC + 08:00 = 14:00 local -> < 17:00 => "today_18"
        let afternoon = Utc.with_ymd_and_hms(2026, 5, 11, 6, 0, 0).unwrap();
        let afternoon_presets = build_local_snooze_presets(
            afternoon.timestamp_millis(),
            8 * 60,
            vibex_ui::locale::Locale::ZhCn,
        );
        assert_eq!(afternoon_presets[0].key, "today_18");
        assert_ne!(afternoon_presets[0].label, "Today 18:00");
    }

    #[test]
    fn parse_offer_grant_project_id_extracts_valid_project_id() {
        let pid = ProjectId::new();
        let key = format!("authorize_project:{}", pid.as_str());
        assert_eq!(parse_offer_grant_project_id(&key), Some(pid));
        assert_eq!(
            parse_offer_grant_project_id("bind_im_channel:telegram"),
            None
        );
    }

    #[test]
    fn project_chat_banner_hides_authorize_project_offer_in_direct_chat() {
        let home_ws = WorkspaceId::new();
        let home_session = VibexSessionId::new();
        let bot = sample_bot_record("bot_01J0000000000000000000001", &home_ws, &home_session);
        let status = BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Working,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "mac-mini".to_owned(),
            is_headless_server: true,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };
        let topics = project_bot_direct_topics(
            &status,
            &[],
            Some(home_session.as_str()),
            &[],
            &[],
            &BTreeMap::new(),
            vibex_ui::locale::Locale::En,
        );
        let banner = project_chat_banner(
            &status,
            Some(home_session.as_str()),
            topics,
            true,
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(banner.bot_name, "Nova");
        assert!(banner.is_headless_server);
        assert!(banner.offers.is_empty());
        assert!(banner.active_topic_is_home);
        assert_eq!(banner.active_topic_title, "Main chat");
        assert_eq!(banner.topic_count, 1);
    }

    fn sample_status(id: &str, name: &str) -> BotStatusSnapshot {
        let home_ws = WorkspaceId::new();
        let home_session = VibexSessionId::new();
        let mut bot = sample_bot_record(id, &home_ws, &home_session);
        bot.name = name.to_owned();
        BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "dev".to_owned(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        }
    }

    fn sample_topic_summary(
        bot_id: &BotId,
        session_id: &VibexSessionId,
        is_home: bool,
        title: &str,
        updated_at_ms: i64,
        archived_at_ms: Option<i64>,
    ) -> BotHomeSessionSummary {
        BotHomeSessionSummary {
            bot_id: bot_id.clone(),
            session_id: session_id.clone(),
            is_home,
            title: title.to_owned(),
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 1,
            preview: None,
            created_at_ms: updated_at_ms,
            updated_at_ms,
            archived_at_ms,
            pending_context_reset_at_ms: None,
        }
    }

    struct FakeOverviewBackend {
        statuses: Vec<BotStatusSnapshot>,
        needs_you: Vec<BotNeedsYouEntry>,
        topics_results: BTreeMap<BotId, Result<Vec<BotHomeSessionSummary>, BackendError>>,
        requested_topic_bots: std::sync::Mutex<Vec<BotId>>,
        peer_instances: Result<Vec<PeerInstanceSummary>, BackendError>,
        remote_peer_bots: BTreeMap<String, Result<Vec<DiscoverablePeerBotSummary>, BackendError>>,
        requested_peer_instances: std::sync::Mutex<Vec<String>>,
    }

    impl FakeOverviewBackend {
        fn new(
            statuses: Vec<BotStatusSnapshot>,
            needs_you: Vec<BotNeedsYouEntry>,
            topics_results: BTreeMap<BotId, Result<Vec<BotHomeSessionSummary>, BackendError>>,
        ) -> Self {
            Self {
                statuses,
                needs_you,
                topics_results,
                requested_topic_bots: std::sync::Mutex::new(Vec::new()),
                peer_instances: Ok(Vec::new()),
                remote_peer_bots: BTreeMap::new(),
                requested_peer_instances: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl OverviewDataSource for FakeOverviewBackend {
        fn list_bot_statuses(&self) -> vibex_backend::BackendFuture<'_, Vec<BotStatusSnapshot>> {
            let statuses = self.statuses.clone();
            Box::pin(async move { Ok(statuses) })
        }

        fn list_needs_you(
            &self,
            _bot_id: Option<BotId>,
        ) -> vibex_backend::BackendFuture<'_, Vec<BotNeedsYouEntry>> {
            let needs_you = self.needs_you.clone();
            Box::pin(async move { Ok(needs_you) })
        }

        fn list_bot_rooms(&self) -> vibex_backend::BackendFuture<'_, Vec<BotRoomRecord>> {
            Box::pin(async move { Ok(Vec::new()) })
        }

        fn list_home_sessions(
            &self,
            bot_id: BotId,
        ) -> vibex_backend::BackendFuture<'_, Vec<BotHomeSessionSummary>> {
            self.requested_topic_bots
                .lock()
                .expect("lock")
                .push(bot_id.clone());
            let res = self
                .topics_results
                .get(&bot_id)
                .cloned()
                .unwrap_or_else(|| Ok(Vec::new()));
            Box::pin(async move { res })
        }

        fn list_bot_sessions(
            &self,
            _bot_id: BotId,
        ) -> vibex_backend::BackendFuture<'_, Vec<vibex_core::BotSessionLink>> {
            Box::pin(async move { Ok(Vec::new()) })
        }

        fn list_peer_instances(
            &self,
        ) -> vibex_backend::BackendFuture<'_, Vec<PeerInstanceSummary>> {
            let res = self.peer_instances.clone();
            Box::pin(async move { res })
        }

        fn list_remote_discoverable_peer_bots(
            &self,
            instance_id: String,
        ) -> vibex_backend::BackendFuture<'_, Vec<DiscoverablePeerBotSummary>> {
            self.requested_peer_instances
                .lock()
                .expect("lock")
                .push(instance_id.clone());
            let res = self
                .remote_peer_bots
                .get(&instance_id)
                .cloned()
                .unwrap_or_else(|| Ok(Vec::new()));
            Box::pin(async move { res })
        }
    }

    #[test]
    fn apply_bot_order_prioritizes_saved_ids_and_appends_new_bots() {
        let a = "bot_01J000000000000000000000A";
        let b = "bot_01J000000000000000000000B";
        let c = "bot_01J000000000000000000000C";
        let statuses = vec![
            sample_status(a, "Alpha"),
            sample_status(b, "Beta"),
            sample_status(c, "Gamma"),
        ];
        let saved = vec![
            c.to_owned(),
            "bot_01J000000000000000000000Z".to_owned(),
            a.to_owned(),
            c.to_owned(),
        ];
        let ordered = apply_bot_order(&statuses, &saved);
        let ids: Vec<&str> = ordered.iter().map(|s| s.bot.id.as_str()).collect();
        assert_eq!(ids, vec![c, a, b]);
    }

    #[test]
    fn move_bot_in_order_shifts_clamps_and_rejects_noops() {
        let ids = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(move_bot_in_order(&ids, "a", -1), None);
        assert_eq!(move_bot_in_order(&ids, "c", 1), None);
        assert_eq!(move_bot_in_order(&ids, "b", 0), None);
        assert_eq!(move_bot_in_order(&ids, "missing", 1), None);
        assert_eq!(
            move_bot_in_order(&ids, "a", 1),
            Some(vec!["b".to_owned(), "a".to_owned(), "c".to_owned()])
        );
        assert_eq!(
            move_bot_in_order(&ids, "a", 5),
            Some(vec!["b".to_owned(), "c".to_owned(), "a".to_owned()])
        );
        assert_eq!(
            move_bot_in_order(&ids, "c", -2),
            Some(vec!["c".to_owned(), "a".to_owned(), "b".to_owned()])
        );
    }

    #[test]
    fn bot_excluded_ids_matches_bot_home_path_and_known_ids() {
        let ws_id = WorkspaceId::new();
        let proj_id = ProjectId::new();
        let bot_space = WorkspaceSummary {
            project: ProjectRecord {
                id: proj_id.clone(),
                name: "Nova".to_owned(),
                root_path: "/home/user/.vibex/bots/nova/home".to_owned(),
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            workspace: WorkspaceRecord {
                id: ws_id.clone(),
                project_id: proj_id,
                root_path: "/home/user/.vibex/bots/nova/home".to_owned(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            git_branch: None,
        };
        let excluded = BotExcludedIds::default();
        assert!(excluded.is_bot_workspace(&bot_space));
    }

    #[test]
    fn project_sidebar_rows_aggregates_unread_and_suppresses_active_bot() {
        let mut status = sample_status("bot_01J000000000000000000000A", "Alpha");
        status.unread_count = 1;
        status.expression = BotExpressionState::Working;
        let home_sid = status
            .bot
            .home_session_id
            .as_ref()
            .expect("home session")
            .as_str()
            .to_owned();
        let mut session_to_bot = BTreeMap::new();
        session_to_bot.insert(home_sid.clone(), status.bot.id.clone());
        let mut local_unread = BTreeMap::new();
        local_unread.insert(status.bot.id.as_str().to_owned(), 2);
        let topics_by_bot = BTreeMap::new();
        let local_unread_sessions = BTreeMap::new();
        let mut bot_tags = BTreeMap::new();
        bot_tags.insert(status.bot.id.as_str().to_owned(), "Core".to_owned());

        let session_kinds = BTreeMap::new();
        let inactive_rows = project_sidebar_rows(
            std::slice::from_ref(&status),
            None,
            None,
            &session_to_bot,
            &session_kinds,
            &topics_by_bot,
            true,
            &[],
            std::slice::from_ref(&home_sid),
            &local_unread,
            &local_unread_sessions,
            &bot_tags,
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(inactive_rows.len(), 1);
        assert_eq!(inactive_rows[0].unread_count, 2);
        assert_eq!(inactive_rows[0].tag.as_deref(), Some("Core"));
        assert!(inactive_rows[0].is_running);
        assert!(inactive_rows[0].topics_supported);
        assert_eq!(inactive_rows[0].topics.len(), 1);

        let active_rows = project_sidebar_rows(
            std::slice::from_ref(&status),
            Some(&status.bot.id),
            Some(&home_sid),
            &session_to_bot,
            &session_kinds,
            &topics_by_bot,
            true,
            &[],
            std::slice::from_ref(&home_sid),
            &local_unread,
            &local_unread_sessions,
            &bot_tags,
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(active_rows[0].unread_count, 0);
        assert!(active_rows[0].active);
        assert!(active_rows[0].topics[0].is_active);
    }

    #[test]
    fn non_notification_bot_session_kinds_suppress_alerts_and_unread() {
        let status = sample_status("bot_01J000000000000000000000A", "Steward");
        let home_sid = status
            .bot
            .home_session_id
            .as_ref()
            .expect("home session")
            .as_str()
            .to_owned();
        let routine_sid = VibexSessionId::new().as_str().to_owned();
        let look_around_sid = VibexSessionId::new().as_str().to_owned();
        let room_thread_sid = VibexSessionId::new().as_str().to_owned();
        let peer_consult_sid = VibexSessionId::new().as_str().to_owned();

        let mut cache = BotCache::default();
        let mut session_to_bot = BTreeMap::new();
        let mut session_kinds = BTreeMap::new();
        for (sid, kind) in [
            (&home_sid, vibex_core::BotSessionKind::Home),
            (&routine_sid, vibex_core::BotSessionKind::RoutineRun),
            (&look_around_sid, vibex_core::BotSessionKind::LookAroundRun),
            (&room_thread_sid, vibex_core::BotSessionKind::Thread),
            (&peer_consult_sid, vibex_core::BotSessionKind::PeerConsult),
        ] {
            session_to_bot.insert(sid.clone(), status.bot.id.clone());
            session_kinds.insert(sid.clone(), kind);
        }

        apply_overview_to_cache(
            &mut cache,
            vec![status.clone()],
            Vec::new(),
            Vec::new(),
            BTreeMap::new(),
            true,
            session_to_bot,
            session_kinds,
            Vec::new(),
            BTreeMap::new(),
        );

        assert!(!is_non_notification_bot_session(&cache, &home_sid));
        assert!(is_non_notification_bot_session(&cache, &routine_sid));
        assert!(is_non_notification_bot_session(&cache, &look_around_sid));
        assert!(is_non_notification_bot_session(&cache, &room_thread_sid));
        assert!(is_non_notification_bot_session(&cache, &peer_consult_sid));

        // Unread markers on internal/background Bot sessions must not inflate sidebar unread counts.
        let rows = project_sidebar_rows(
            std::slice::from_ref(&status),
            None,
            None,
            &cache.session_to_bot,
            &cache.session_kinds,
            &cache.topics_by_bot,
            true,
            &[],
            &[
                routine_sid,
                look_around_sid,
                room_thread_sid,
                peer_consult_sid,
            ],
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(rows[0].unread_count, 0);
    }

    #[tokio::test]
    async fn fetch_bot_overview_loads_direct_topics_for_unarchived_bots_only() {
        let active_status = sample_status("bot_01J000000000000000000000A", "Alpha");
        let mut archived_status = sample_status("bot_01J000000000000000000000B", "Archived");
        archived_status.bot.archived_at_ms = Some(1_700_000_000_000);

        let home_sid = active_status.bot.home_session_id.clone().expect("home sid");
        let side_sid = VibexSessionId::new();
        let mut topics_results = BTreeMap::new();
        topics_results.insert(
            active_status.bot.id.clone(),
            Ok(vec![
                sample_topic_summary(&active_status.bot.id, &home_sid, true, "", 100, None),
                sample_topic_summary(
                    &active_status.bot.id,
                    &side_sid,
                    false,
                    "Release triage",
                    200,
                    None,
                ),
            ]),
        );

        let backend = FakeOverviewBackend::new(
            vec![active_status.clone(), archived_status.clone()],
            Vec::new(),
            topics_results,
        );

        let fetched = fetch_bot_overview_with(&backend)
            .await
            .expect("overview ok");
        let requested = backend.requested_topic_bots.lock().expect("lock").clone();
        assert_eq!(requested, vec![active_status.bot.id.clone()]);

        match fetched {
            OverviewFetch::Loaded {
                topics_by_bot,
                topics_supported,
                session_to_bot,
                ..
            } => {
                assert!(topics_supported);
                assert_eq!(
                    topics_by_bot.get(&active_status.bot.id).map(Vec::len),
                    Some(2)
                );
                assert_eq!(
                    session_to_bot.get(side_sid.as_str()),
                    Some(&active_status.bot.id)
                );
                assert_eq!(
                    session_to_bot.get(home_sid.as_str()),
                    Some(&active_status.bot.id)
                );
            }
            OverviewFetch::Unsupported => panic!("expected loaded overview"),
        }
    }

    #[tokio::test]
    async fn fetch_bot_overview_degrades_gracefully_when_topics_rpc_unsupported() {
        let status = sample_status("bot_01J000000000000000000000A", "Alpha");
        let mut topics_results = BTreeMap::new();
        topics_results.insert(
            status.bot.id.clone(),
            Err(BackendError::unsupported(
                "unsupported_method",
                "bot.listHomeSessions is not supported by this host",
            )),
        );
        let backend = FakeOverviewBackend::new(vec![status.clone()], Vec::new(), topics_results);

        let fetched = fetch_bot_overview_with(&backend)
            .await
            .expect("overview ok");
        match fetched {
            OverviewFetch::Loaded {
                statuses,
                topics_by_bot,
                topics_supported,
                session_to_bot,
                ..
            } => {
                assert_eq!(statuses.len(), 1);
                assert!(!topics_supported);
                assert!(topics_by_bot.is_empty());
                let home_sid = status.bot.home_session_id.as_ref().expect("home");
                assert_eq!(session_to_bot.get(home_sid.as_str()), Some(&status.bot.id));

                let fallback_topics = project_bot_direct_topics(
                    &status,
                    &[],
                    Some(home_sid.as_str()),
                    &[],
                    &[],
                    &BTreeMap::new(),
                    vibex_ui::locale::Locale::En,
                );
                assert_eq!(fallback_topics.len(), 1);
                assert!(fallback_topics[0].is_home);
                assert_eq!(fallback_topics[0].session_id, home_sid.as_str());
            }
            OverviewFetch::Unsupported => panic!("expected degraded loaded overview"),
        }
    }

    #[test]
    fn project_topics_and_banner_order_main_then_active_then_archived() {
        let status = sample_status("bot_01J000000000000000000000A", "Nova");
        let home_sid = status.bot.home_session_id.clone().expect("home");
        let older_side = VibexSessionId::new();
        let newer_side = VibexSessionId::new();
        let archived_side = VibexSessionId::new();

        let mut newer_summary = sample_topic_summary(
            &status.bot.id,
            &newer_side,
            false,
            "Deploy checklist",
            300,
            None,
        );
        newer_summary.state = AgentSessionState::Running;
        newer_summary.unread_count = 2;

        let raw_topics = vec![
            sample_topic_summary(
                &status.bot.id,
                &archived_side,
                false,
                "Old incident",
                500,
                Some(550),
            ),
            sample_topic_summary(&status.bot.id, &older_side, false, "CI logs", 200, None),
            newer_summary,
            sample_topic_summary(&status.bot.id, &home_sid, true, "ignored", 100, None),
        ];

        let projected = project_bot_direct_topics(
            &status,
            &raw_topics,
            Some(newer_side.as_str()),
            &[],
            &[],
            &BTreeMap::new(),
            vibex_ui::locale::Locale::En,
        );
        let ids: Vec<&str> = projected.iter().map(|t| t.session_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                home_sid.as_str(),
                newer_side.as_str(),
                older_side.as_str(),
                archived_side.as_str(),
            ]
        );
        assert!(projected[0].is_home);
        assert_eq!(projected[0].title, "Main chat");
        assert!(projected[1].is_active);
        assert!(projected[1].is_running);
        assert_eq!(projected[1].unread_count, 0);
        assert!(projected[3].is_archived);

        let banner = project_chat_banner(
            &status,
            Some(newer_side.as_str()),
            projected,
            true,
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(
            banner.active_session_id.as_deref(),
            Some(newer_side.as_str())
        );
        assert_eq!(banner.active_topic_title, "Deploy checklist");
        assert!(!banner.active_topic_is_home);
        assert!(!banner.active_topic_is_archived);
        assert_eq!(banner.topic_count, 3);

        // Backend default "{bot_name} Topic" placeholder displays as localized "New session" / "新会话".
        let fresh_side = VibexSessionId::new();
        let fresh_topics = vec![
            sample_topic_summary(&status.bot.id, &home_sid, true, "Nova Home", 100, None),
            sample_topic_summary(&status.bot.id, &fresh_side, false, "Nova Topic", 500, None),
        ];
        let fresh_en = project_bot_direct_topics(
            &status,
            &fresh_topics,
            Some(fresh_side.as_str()),
            &[],
            &[],
            &BTreeMap::new(),
            vibex_ui::locale::Locale::En,
        );
        assert_eq!(fresh_en[1].title, "New session");
        let fresh_zh = project_bot_direct_topics(
            &status,
            &fresh_topics,
            Some(fresh_side.as_str()),
            &[],
            &[],
            &BTreeMap::new(),
            vibex_ui::locale::Locale::ZhCn,
        );
        assert_eq!(fresh_zh[1].title, "新会话");
    }

    #[test]
    fn apply_overview_preserves_selected_side_topic_and_falls_back_on_archive() {
        let status = sample_status("bot_01J000000000000000000000A", "Nova");
        let home_sid = status.bot.home_session_id.clone().expect("home");
        let side_sid = VibexSessionId::new();

        let mut cache = BotCache::default();
        cache
            .selected_session_by_bot
            .insert(status.bot.id.clone(), side_sid.as_str().to_owned());

        let mut topics_by_bot = BTreeMap::new();
        topics_by_bot.insert(
            status.bot.id.clone(),
            vec![
                sample_topic_summary(&status.bot.id, &home_sid, true, "", 100, None),
                sample_topic_summary(&status.bot.id, &side_sid, false, "Side topic", 200, None),
            ],
        );
        let mut session_to_bot = BTreeMap::new();
        session_to_bot.insert(home_sid.as_str().to_owned(), status.bot.id.clone());
        session_to_bot.insert(side_sid.as_str().to_owned(), status.bot.id.clone());

        let excluded = apply_overview_to_cache(
            &mut cache,
            vec![status.clone()],
            Vec::new(),
            Vec::new(),
            topics_by_bot,
            true,
            session_to_bot,
            BTreeMap::new(),
            Vec::new(),
            BTreeMap::new(),
        );
        assert!(excluded.session_ids.contains(side_sid.as_str()));
        assert_eq!(
            cache
                .selected_session_by_bot
                .get(&status.bot.id)
                .map(String::as_str),
            Some(side_sid.as_str())
        );

        // Archiving the active side topic falls back to home_session_id.
        let fallback = apply_topic_archive_update(
            &mut cache,
            &status.bot.id,
            side_sid.as_str(),
            true,
            Some(999),
            Some(side_sid.as_str()),
        );
        assert_eq!(fallback.as_deref(), Some(home_sid.as_str()));
        assert_eq!(
            cache
                .selected_session_by_bot
                .get(&status.bot.id)
                .map(String::as_str),
            Some(home_sid.as_str())
        );

        // Unarchiving clears archived_at_ms without triggering navigation fallback.
        let restore = apply_topic_archive_update(
            &mut cache,
            &status.bot.id,
            side_sid.as_str(),
            false,
            None,
            Some(home_sid.as_str()),
        );
        assert_eq!(restore, None);
        assert!(
            cache.topics_by_bot[&status.bot.id]
                .iter()
                .find(|t| t.session_id == side_sid)
                .is_some_and(|t| t.archived_at_ms.is_none())
        );

        // Deleting an active archived topic removes it from cache and falls back to home_session_id.
        cache
            .selected_session_by_bot
            .insert(status.bot.id.clone(), side_sid.as_str().to_owned());
        let delete_fallback = apply_topic_delete_update(
            &mut cache,
            &status.bot.id,
            side_sid.as_str(),
            Some(side_sid.as_str()),
        );
        assert_eq!(delete_fallback.as_deref(), Some(home_sid.as_str()));
        assert!(
            cache.topics_by_bot[&status.bot.id]
                .iter()
                .all(|t| t.session_id != side_sid)
        );
        assert!(!cache.session_to_bot.contains_key(side_sid.as_str()));
        assert_eq!(
            cache
                .selected_session_by_bot
                .get(&status.bot.id)
                .map(String::as_str),
            Some(home_sid.as_str())
        );
    }

    #[test]
    fn needs_you_side_topic_navigates_to_exact_topic_session_id() {
        let status = sample_status("bot_01J000000000000000000000A", "Nova");
        let home_sid = status.bot.home_session_id.clone().expect("home");
        let side_sid = VibexSessionId::new();
        let worker_sid = VibexSessionId::new();

        let topic_entry = BotNeedsYouEntry {
            id: "ny-topic".to_owned(),
            bot_id: status.bot.id.clone(),
            bot_name: "Nova".to_owned(),
            item_id: None,
            item_number: None,
            session_id: side_sid.clone(),
            worker_session_id: None,
            title: "Approve deploy".to_owned(),
            detail: "Needs confirmation in side topic".to_owned(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 100,
        };
        let worker_entry = BotNeedsYouEntry {
            id: "ny-worker".to_owned(),
            bot_id: status.bot.id.clone(),
            bot_name: "Nova".to_owned(),
            item_id: None,
            item_number: None,
            session_id: home_sid.clone(),
            worker_session_id: Some(worker_sid.clone()),
            title: "Worker approval".to_owned(),
            detail: "Needs confirmation in worker".to_owned(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 200,
        };

        let cards = project_needs_you_cards(
            &[topic_entry.clone(), worker_entry.clone()],
            std::slice::from_ref(&status),
            &[],
        );
        assert_eq!(cards[0].target_session_id, side_sid.as_str());
        assert_eq!(cards[1].target_session_id, worker_sid.as_str());

        let mut cache = BotCache {
            statuses: vec![status.clone()],
            needs_you: vec![topic_entry, worker_entry],
            ..BotCache::default()
        };
        cache
            .selected_session_by_bot
            .insert(status.bot.id.clone(), home_sid.as_str().to_owned());

        // Opening the side-topic Needs-you card selects that exact side topic.
        let owner = resolve_needs_you_open(&mut cache, side_sid.as_str());
        assert_eq!(owner, Some(status.bot.id.clone()));
        assert_eq!(
            cache
                .selected_session_by_bot
                .get(&status.bot.id)
                .map(String::as_str),
            Some(side_sid.as_str())
        );
        assert_eq!(
            cache.session_to_bot.get(side_sid.as_str()),
            Some(&status.bot.id)
        );

        // Opening a delegated worker session does not clobber selected direct topic.
        let worker_owner = resolve_needs_you_open(&mut cache, worker_sid.as_str());
        assert_eq!(worker_owner, None);
        assert_eq!(
            cache
                .selected_session_by_bot
                .get(&status.bot.id)
                .map(String::as_str),
            Some(side_sid.as_str())
        );
    }

    #[test]
    fn direct_topics_legacy_remote_payload_invalid_triggers_graceful_degrade() {
        let err = BackendError::new(
            BackendErrorKind::Failed,
            "remote_agent_payload_invalid",
            "remote Agent operation payload is invalid",
        );
        assert!(is_direct_topics_unsupported(&err));

        let status = sample_status("bot_01J000000000000000000000A", "Nova");
        let new_home = status.bot.home_session_id.as_ref().expect("home").as_str();
        let stale_home = VibexSessionId::new();
        assert_eq!(
            resolve_preferred_session_for_bot(&status, &[], Some(stale_home.as_str())).as_deref(),
            Some(new_home),
            "empty topics list must fall back to updated home_session_id rather than stale selection"
        );
    }

    #[test]
    fn project_memory_summary_preserves_full_markdown_structure() {
        let status = sample_status("bot_01J000000000000000000000A", "Nova");
        let long_memory = "\n# Working Memory\n\n- Line 1 with `clippy`\n- Line 2\n- Line 3\n- Line 4\n- Line 5\n- Line 6\n- Line 7\n- Line 8\n\n```rust\nfn keep_me() {}\n```\n";
        let soul =
            "# Soul\n\n- Stay **concise** and verify tests.\n\n## Tone\n\nDirect and calm.\n";
        let snapshot = BotMemorySnapshot {
            bot_id: status.bot.id.clone(),
            home_dir: "/home/dev/.vibex/bots/nova/home".to_owned(),
            soul: soul.to_owned(),
            soul_drift: None,
            global_markdown: long_memory.to_owned(),
            global_lines: 14,
            global_bytes: long_memory.len(),
            global_max_lines: 200,
            global_max_bytes: 64 * 1024,
            thread_session_id: None,
            thread_markdown: None,
            thread_lines: 0,
            thread_bytes: 0,
            topic_files: Vec::new(),
            recent_journal: Vec::new(),
        };

        let projected = project_memory_summary(&snapshot, &status.bot);
        assert_eq!(projected.excerpt, long_memory.trim());
        assert_eq!(projected.soul_excerpt, soul.trim());
        assert!(projected.excerpt.contains("\n\n"));
        assert!(projected.excerpt.contains("fn keep_me() {}"));
    }

    #[component]
    fn BotHostStorageIsolationProbe() -> impl IntoElement {
        let host_a = "test-bot-isolation-host-a";
        let host_b = "test-bot-isolation-host-b";
        clear_host_storage(host_a);
        clear_host_storage(host_b);

        save_bot_order(host_a, &["bot-a1".to_owned(), "bot-a2".to_owned()]);
        save_bot_sidebar_collapsed(host_a, true);
        save_projects_sidebar_collapsed(host_a, true);
        save_expanded_bot_ids(host_a, &BTreeSet::from(["bot-a1".to_owned()]));
        save_bot_pinned_keys(host_a, &["bot:bot-a1".to_owned()]);
        save_bot_custom_groups(
            host_a,
            &[BotCustomGroupView {
                id: "grp-a".to_owned(),
                name: "Host A Group".to_owned(),
                collapsed: false,
            }],
            &BTreeMap::from([("bot-a1".to_owned(), "grp-a".to_owned())]),
        );
        save_bot_tags(
            host_a,
            &BTreeMap::from([("bot-a1".to_owned(), "Ops".to_owned())]),
        );
        save_bot_feature_enabled(host_a, true);

        // Host B starts completely clean — nothing from Host A bleeds over.
        assert!(load_bot_order(host_b).is_empty());
        assert!(!load_bot_sidebar_collapsed(host_b));
        assert!(!load_projects_sidebar_collapsed(host_b));
        assert!(load_expanded_bot_ids(host_b).is_empty());
        assert!(load_bot_pinned_keys(host_b).is_empty());
        assert_eq!(
            load_bot_custom_groups(host_b),
            (Vec::new(), BTreeMap::new())
        );
        assert!(load_bot_tags(host_b).is_empty());
        assert!(!load_bot_feature_enabled(host_b));

        // Mutating Host B leaves Host A completely intact.
        save_bot_custom_groups(
            host_b,
            &[BotCustomGroupView {
                id: "grp-b".to_owned(),
                name: "Host B Group".to_owned(),
                collapsed: true,
            }],
            &BTreeMap::from([("bot-b1".to_owned(), "grp-b".to_owned())]),
        );
        save_bot_pinned_keys(host_b, &["bot:bot-b1".to_owned()]);
        save_bot_tags(
            host_b,
            &BTreeMap::from([("bot-b1".to_owned(), "QA".to_owned())]),
        );

        let (groups_a, assign_a) = load_bot_custom_groups(host_a);
        assert_eq!(groups_a.len(), 1);
        assert_eq!(groups_a[0].id, "grp-a");
        assert_eq!(assign_a.get("bot-a1").map(String::as_str), Some("grp-a"));
        assert_eq!(load_bot_pinned_keys(host_a), vec!["bot:bot-a1".to_owned()]);
        assert_eq!(
            load_bot_tags(host_a).get("bot-a1").map(String::as_str),
            Some("Ops")
        );

        // Deleting/unpairing Host A clears only Host A and keeps Host B intact.
        clear_host_storage(host_a);
        assert!(load_bot_order(host_a).is_empty());
        assert!(!load_projects_sidebar_collapsed(host_a));
        assert_eq!(
            load_bot_custom_groups(host_a),
            (Vec::new(), BTreeMap::new())
        );
        assert!(load_bot_tags(host_a).is_empty());

        let (groups_b, assign_b) = load_bot_custom_groups(host_b);
        assert_eq!(groups_b.len(), 1);
        assert_eq!(groups_b[0].id, "grp-b");
        assert_eq!(assign_b.get("bot-b1").map(String::as_str), Some("grp-b"));
        assert_eq!(load_bot_pinned_keys(host_b), vec!["bot:bot-b1".to_owned()]);
        assert_eq!(
            load_bot_tags(host_b).get("bot-b1").map(String::as_str),
            Some("QA")
        );

        clear_host_storage(host_b);
        text("bot-host-storage-isolation-ok")
    }

    #[test]
    fn bot_host_storage_isolation_keeps_instances_independent_and_clears_only_target() {
        let config =
            nsh_engine::EngineConfig::new(nsh_engine::Root::of::<BotHostStorageIsolationProbe>());
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("bot-host-storage-isolation-ok").unwrap();
    }

    fn sample_peer_instance(
        instance_id: &str,
        display_name: &str,
        trust_tier: PeerTrustTier,
        online: bool,
        last_seen_at_ms: Option<i64>,
    ) -> PeerInstanceSummary {
        PeerInstanceSummary {
            instance_id: instance_id.to_owned(),
            server_id: format!("srv_{instance_id}"),
            display_name: display_name.to_owned(),
            transport_kind: vibex_core::PeerTransportKind::Relay,
            trust_tier,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            confirm_before_autonomous_ask: true,
            online,
            capabilities: Vec::new(),
            last_seen_at_ms,
        }
    }

    fn sample_remote_peer_bot(
        bot_id: &str,
        name: &str,
        description: &str,
        paused: bool,
    ) -> DiscoverablePeerBotSummary {
        DiscoverablePeerBotSummary {
            bot_id: BotId::parse(bot_id).expect("valid bot id"),
            slug: name.to_ascii_lowercase().replace(' ', "-"),
            name: name.to_owned(),
            description: description.to_owned(),
            avatar: None,
            avatar_id: Some("clover".to_owned()),
            avatar_color: Some("emerald".to_owned()),
            paused,
            autonomy_preset: BotAutonomyPreset::default(),
            execution_policy: BotExecutionPolicy::default(),
        }
    }

    #[test]
    fn linked_bot_row_id_round_trips_including_colons_in_instance_id() {
        let bot_id = BotId::parse("bot_01J000000000000000000000R").unwrap();
        let encoded = encode_linked_bot_row_id("peer:lan:192.168.1.9", &bot_id);
        assert_eq!(
            encoded,
            "peer:peer:lan:192.168.1.9:bot_01J000000000000000000000R"
        );
        assert_eq!(
            decode_linked_bot_row_id(&encoded),
            Some(("peer:lan:192.168.1.9", "bot_01J000000000000000000000R"))
        );
        assert_eq!(
            decode_linked_bot_row_id("bot_01J000000000000000000000R"),
            None
        );
        assert_eq!(decode_linked_bot_row_id("peer::bot_1"), None);
    }

    #[tokio::test]
    async fn fetch_bot_overview_loads_online_restricted_peer_bots_and_preserves_offline_cache() {
        let local_status = sample_status("bot_01J000000000000000000000A", "Local Bot");
        let online_peer = sample_peer_instance(
            "peer_colleague_a",
            "Alice Mac",
            PeerTrustTier::RestrictedPeer,
            true,
            Some(2_000),
        );
        let offline_peer = sample_peer_instance(
            "peer_colleague_b",
            "Bob Linux",
            PeerTrustTier::RestrictedPeer,
            false,
            Some(1_000),
        );
        let self_peer = sample_peer_instance(
            "peer_own_box",
            "My Server",
            PeerTrustTier::SameOwner,
            true,
            Some(3_000),
        );
        let alice_bot = sample_remote_peer_bot(
            "bot_01J000000000000000000001A",
            "Backend Arch",
            "Owns API design",
            false,
        );
        let bob_cached_bot = sample_remote_peer_bot(
            "bot_01J000000000000000000001B",
            "Infra Guard",
            "Watches deploys",
            false,
        );

        let mut backend =
            FakeOverviewBackend::new(vec![local_status.clone()], Vec::new(), BTreeMap::new());
        backend.peer_instances = Ok(vec![
            online_peer.clone(),
            offline_peer.clone(),
            self_peer.clone(),
        ]);
        backend
            .remote_peer_bots
            .insert(online_peer.instance_id.clone(), Ok(vec![alice_bot.clone()]));

        let fetched = fetch_bot_overview_with(&backend)
            .await
            .expect("overview succeeds");
        let requested_peers = backend
            .requested_peer_instances
            .lock()
            .expect("lock")
            .clone();
        // Only online RestrictedPeer instances are queried (SameOwner & offline skipped).
        assert_eq!(requested_peers, vec![online_peer.instance_id.clone()]);

        let OverviewFetch::Loaded {
            statuses,
            needs_you,
            rooms,
            topics_by_bot,
            topics_supported,
            session_to_bot,
            session_kinds,
            peer_instances,
            remote_peer_bots,
        } = fetched
        else {
            panic!("expected loaded overview");
        };
        assert_eq!(peer_instances.len(), 2);
        assert!(
            peer_instances
                .iter()
                .all(|peer| peer.trust_tier == PeerTrustTier::RestrictedPeer)
        );

        // Pre-seed cache with a previously discovered bot on the now-offline peer + a stale removed peer.
        let mut cache = BotCache::default();
        cache.remote_peer_bots.insert(
            offline_peer.instance_id.clone(),
            vec![bob_cached_bot.clone()],
        );
        cache.remote_peer_bots.insert(
            "peer_removed".to_owned(),
            vec![sample_remote_peer_bot(
                "bot_01J000000000000000000001Z",
                "Old",
                "",
                false,
            )],
        );

        apply_overview_to_cache(
            &mut cache,
            statuses,
            needs_you,
            rooms,
            topics_by_bot,
            topics_supported,
            session_to_bot,
            session_kinds,
            peer_instances,
            remote_peer_bots,
        );

        assert_eq!(
            cache.remote_peer_bots.get(&online_peer.instance_id),
            Some(&vec![alice_bot])
        );
        assert_eq!(
            cache.remote_peer_bots.get(&offline_peer.instance_id),
            Some(&vec![bob_cached_bot])
        );
        assert!(!cache.remote_peer_bots.contains_key("peer_removed"));
    }

    #[test]
    fn project_linked_sidebar_rows_sorts_deterministically_and_maps_status_and_active_state() {
        let offline_peer = sample_peer_instance(
            "peer_b",
            "Bob Mac",
            PeerTrustTier::RestrictedPeer,
            false,
            Some(1_000),
        );
        let online_peer = sample_peer_instance(
            "peer_a",
            "Alice Mac",
            PeerTrustTier::RestrictedPeer,
            true,
            Some(5_000),
        );
        let zeta_bot = sample_remote_peer_bot("bot_01J000000000000000000002Z", "Zeta", "", true);
        let alpha_bot = sample_remote_peer_bot(
            "bot_01J000000000000000000002A",
            "Alpha",
            "Architecture reviews",
            false,
        );
        let bob_bot = sample_remote_peer_bot(
            "bot_01J000000000000000000002B",
            "Deploy Bot",
            "CI assistant",
            false,
        );

        let remote_peer_bots = BTreeMap::from([
            (
                online_peer.instance_id.clone(),
                vec![zeta_bot.clone(), alpha_bot.clone()],
            ),
            (offline_peer.instance_id.clone(), vec![bob_bot.clone()]),
        ]);
        let active_target = (online_peer.instance_id.clone(), alpha_bot.bot_id.clone());

        let rows = project_linked_sidebar_rows(
            &[offline_peer, online_peer],
            &remote_peer_bots,
            Some(&active_target),
            vibex_ui::locale::Locale::ZhCn,
        );

        assert_eq!(rows.len(), 3);
        // Online peer comes first, with bots sorted alphabetically (Alpha before Zeta).
        assert_eq!(rows[0].name, "Alpha");
        assert_eq!(rows[0].bot_kind, BotSidebarBotKind::Linked);
        assert_eq!(rows[0].tag.as_deref(), Some("Alice Mac"));
        assert_eq!(rows[0].expression_label, "在线");
        assert_eq!(rows[0].second_line, "Architecture reviews");
        assert!(rows[0].active);
        assert!(!rows[0].is_paused);
        assert!(!rows[0].topics_supported);
        assert!(rows[0].avatar_svg.is_some());

        assert_eq!(rows[1].name, "Zeta");
        assert_eq!(rows[1].expression_label, "已暂停");
        assert_eq!(rows[1].second_line, "已暂停 · Alice Mac");
        assert!(rows[1].is_paused);
        assert!(!rows[1].active);

        assert_eq!(rows[2].name, "Deploy Bot");
        assert_eq!(rows[2].tag.as_deref(), Some("Bob Mac"));
        assert_eq!(rows[2].expression_label, "离线");
        assert_eq!(rows[2].second_line, "离线 · Bob Mac");
        assert!(!rows[2].is_paused);
    }

    #[test]
    fn project_peer_direct_turns_maps_phases_replies_and_errors() {
        let remote_bot_id = BotId::parse("bot_01J000000000000000000003A").unwrap();
        let messages = vec![
            PeerDirectChatMessage {
                id: "m1".to_owned(),
                instance_id: "peer_a".to_owned(),
                remote_bot_id: remote_bot_id.clone(),
                remote_bot_name: "Alpha".to_owned(),
                trace_id: "t1".to_owned(),
                idempotency_key: "k1".to_owned(),
                prompt_text: "Check API schema".to_owned(),
                phase: PeerCollaborationPhase::Completed,
                reply_text: Some("Schema looks consistent.".to_owned()),
                error_text: None,
                created_at_ms: 100,
                updated_at_ms: 200,
            },
            PeerDirectChatMessage {
                id: "m2".to_owned(),
                instance_id: "peer_a".to_owned(),
                remote_bot_id: remote_bot_id.clone(),
                remote_bot_name: "Alpha".to_owned(),
                trace_id: "t2".to_owned(),
                idempotency_key: "k2".to_owned(),
                prompt_text: "Run bench".to_owned(),
                phase: PeerCollaborationPhase::Running,
                reply_text: None,
                error_text: None,
                created_at_ms: 300,
                updated_at_ms: 310,
            },
            PeerDirectChatMessage {
                id: "m3".to_owned(),
                instance_id: "peer_a".to_owned(),
                remote_bot_id,
                remote_bot_name: "Alpha".to_owned(),
                trace_id: "t3".to_owned(),
                idempotency_key: "k3".to_owned(),
                prompt_text: "Push tag".to_owned(),
                phase: PeerCollaborationPhase::Failed,
                reply_text: None,
                error_text: Some("Peer unreachable".to_owned()),
                created_at_ms: 400,
                updated_at_ms: 410,
            },
        ];

        let turns = project_peer_direct_turns(&messages, vibex_ui::locale::Locale::ZhCn);
        assert_eq!(turns.len(), 3);
        assert_eq!(
            turns[0].reply_text.as_deref(),
            Some("Schema looks consistent.")
        );
        assert!(!turns[0].pending);
        assert!(turns[0].status_label.is_none());

        assert!(turns[1].pending);
        assert_eq!(turns[1].status_label.as_deref(), Some("正在回复…"));

        assert!(!turns[2].pending);
        assert_eq!(turns[2].error_text.as_deref(), Some("Peer unreachable"));
        assert_eq!(turns[2].status_label.as_deref(), Some("发送失败"));
    }
}
