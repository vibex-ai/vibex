//! Desktop shell state and controller wiring for Vibex Bots.
//!
//! Included as a private submodule of `crate::app` so `VibexWorkbench` owns
//! Bot lifecycle, live backend sync, workspace worktree filtering, the sidebar
//! `Projects | Bots` mode switch, and actions dispatched from the embedded
//! Native Shell (`nsh`) Bot host (`bot_nsh_host.rs`).

#[path = "bot_stage.rs"]
pub(super) mod bot_stage;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use base64::Engine as _;
use gpui::{
    AnyElement, App, BoxShadow, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, WeakEntity, Window, div, hsla, prelude::FluentBuilder as _, px, relative,
    rems,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    bubble::{Bubble, BubbleContent, BubbleReactions},
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{PopupMenu, PopupMenuItem},
    message::MessageAlignment,
    tab::{Tab, TabBar},
    tooltip::Tooltip,
    v_flex,
};
use vibex_backend::MutationRequest;
use vibex_bot_ui::BotSpaceLocale;
use vibex_core::{
    AgentId, AgentSession, AgentSessionRuntimeSelectionState, AgentSessionState,
    BOT_MEMORY_MAX_BYTES, BOT_NOOP_CORRELATION_PREFIX, BotAvatar, BotBtwRequest, BotBtwResponse,
    BotDreamReport, BotEvent, BotExpressionState, BotHomeSessionSummary, BotId, BotInboxMarkState,
    BotItem, BotItemId, BotItemStatus, BotManagedSessionOrigin, BotManagedSessionRecord,
    BotManagedSessionState, BotManagedSessionSummary, BotMemoryScope, BotMemorySnapshot,
    BotNeedsYouEntry, BotOfferCard, BotPeerCollaborationRequest, BotPeerMessageKind, BotRecord,
    BotRoomMessage, BotRoomRecord, BotRoomSenderKind, BotSessionLink, BotSoulDriftResolution,
    BotStatusSnapshot, BotSuggestionStatus, BotTidyUpProposal, BotTodayDigest, BotUpNextSuggestion,
    BotWaitId, BotWaitKind, ForgetBotMemoryRequest, HandOverSessionRequest, HandOverTarget,
    HandOverWorkspaceRequest, MessageAttachment, ProjectId, ProjectRecord,
    RuntimeSelectionInteraction, ScheduledTask, ScheduledTaskId, SendBotMessageRequest,
    SessionRuntimeOptionCatalog, SessionRuntimeSelection, SetDesiredAgentSessionRuntimeRequest,
    TimelineLiveEvent, TimelinePayload, UpdateBotRequest, VibexSessionId, WorkspaceId,
    WorkspaceMode, WorkspaceRecord,
};
use vibex_desktop_model::{SidebarModeTabOrder, should_hide_bot_worktree};
use vibex_remote_client::RemoteConnectionState;

use crate::locale::text;

use super::{
    COMPOSER_GOAL_BAR_HEIGHT, COMPOSER_SURFACE_RADIUS, SidebarSessionControlKind, TimelineModel,
    USER_MESSAGE_EDGE_REACTION_HANG, VibexWorkbench, composer_queue_surface_background,
    inline_tokens, sidebar_icon, timeline_live_event_is_well_formed,
};

const MAX_BOT_BUNDLE_IMPORT_BYTES: usize = 64 * 1024 * 1024;

/// Opens a user-selected Bot bundle file once (allowing symlinks to regular
/// files, while avoiding blocking on FIFOs via `O_NONBLOCK`), verifies it is a
/// regular file, and caps reads at [`MAX_BOT_BUNDLE_IMPORT_BYTES`] (64 MiB).
fn read_bot_bundle_import_file(path: &Path) -> Result<Vec<u8>, String> {
    read_bot_bundle_import_file_with_limit(path, MAX_BOT_BUNDLE_IMPORT_BYTES)
}

fn read_bot_bundle_import_file_with_limit(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    use std::io::Read as _;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0004);
    }

    let file = options.open(path).map_err(|err| err.to_string())?;
    let meta = file.metadata().map_err(|err| err.to_string())?;
    if !meta.is_file() {
        return Err("Bot bundle must be a regular file.".to_string());
    }
    if meta.len() > max_bytes as u64 {
        return Err(format!(
            "Bot bundle exceeds the maximum allowed size ({max_bytes} bytes)."
        ));
    }

    let initial_cap = (meta.len() as usize).min(max_bytes).min(256 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "Bot bundle exceeds the maximum allowed size ({max_bytes} bytes)."
        ));
    }
    Ok(bytes)
}

fn bot_locale() -> BotSpaceLocale {
    BotSpaceLocale::from_shared(crate::locale::shared_locale())
}

fn bot_text(en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
    bot_locale().tr(en, zh_cn, zh_tw)
}

fn bot_text_filled(
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
    args: &[(&str, String)],
) -> String {
    bot_locale().tr_fmt(en, zh_cn, zh_tw, args)
}

type FrostedModeTabSelectHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Frosted-glass variant of the sidebar's two-way `Projects | Bots` segmented
/// switcher. Keeps the same `2rem` segmented geometry and spring-sliding thumb
/// as `gpui-component`'s `TabBar::segmented`, using translucent glass fills so
/// the sidebar's OS vibrancy or blurred wallpaper shines through both the track
/// and the active pill.
#[derive(IntoElement)]
struct FrostedSidebarModeTabs {
    selected_index: usize,
    hover_owner: gpui::EntityId,
    first_selector: &'static str,
    second_selector: &'static str,
    first_hover_key: &'static str,
    second_hover_key: &'static str,
    first_label: &'static str,
    second_label: &'static str,
    first_content: AnyElement,
    second_content: AnyElement,
    on_select: FrostedModeTabSelectHandler,
}

impl RenderOnce for FrostedSidebarModeTabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_dark = cx.theme().is_dark();
        let track_bg = crate::theme::sidebar_frosted_track_surface(is_dark);
        let thumb_bg = crate::theme::sidebar_frosted_control_surface(is_dark);
        let active_fg = cx.theme().tab_active_foreground;
        let inactive_fg = cx.theme().tab_foreground;
        // Match `gpui-component`'s `TabVariant::Segmented` geometry (Medium):
        // borderless `radius_lg` trough, concentric `radius_lg - 2px` raised
        // pill with `raised_shadow()`, `2rem` track / `1.5rem` pill height.
        let outer_radius = cx.theme().radius_lg;
        let inner_radius = (outer_radius - px(2.0)).max(px(0.0));
        let shadow_ink = hsla(0.0, 0.0, 0.0, 0.1);
        let thumb_shadow = vec![
            BoxShadow::new(px(0.0), px(1.0), shadow_ink).blur_radius(px(1.5)),
            BoxShadow::new(px(0.0), px(1.0), shadow_ink)
                .blur_radius(px(1.0))
                .spread_radius(px(-1.0)),
        ];

        let selected_target = if self.selected_index == 0 {
            0.0_f32
        } else {
            1.0_f32
        };
        // `spring_move` defaults to pixel tolerance (`0.1px`); scale tolerance
        // down to normalized `[0.0, 1.0]` travel so the full 280ms 0.85-damped
        // glide plays smoothly without clipping the settle tail.
        let indicator_pos = gpui_base::spring(
            SharedString::from("sidebar-mode-tabs-frosted-indicator"),
            selected_target,
            cx.theme().motion_tokens().spring_move.with_epsilon(0.001),
            window,
            cx,
        );

        let on_select_first = self.on_select.clone();
        let on_select_second = self.on_select;
        let first_selected = self.selected_index == 0;
        let second_selected = self.selected_index == 1;
        let first_selector = self.first_selector;
        let second_selector = self.second_selector;

        div()
            .id("sidebar-mode-tabs")
            .relative()
            .w_full()
            .h(rems(2.0))
            .flex()
            .items_center()
            .px(rems(0.25))
            .gap(rems(0.125))
            .rounded(outer_radius)
            .bg(track_bg)
            .text_color(inactive_fg)
            .role(Role::TabList)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(rems(0.25))
                    .right(rems(0.25))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(indicator_pos * 0.5))
                            .w(relative(0.5))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .w_full()
                                    .h(rems(1.5))
                                    .rounded(inner_radius)
                                    .bg(thumb_bg)
                                    .shadow(thumb_shadow),
                            ),
                    ),
            )
            .child(
                div()
                    .id(first_selector)
                    .relative()
                    .flex_1()
                    .h(rems(2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(Role::Tab)
                    .aria_label(self.first_label)
                    .debug_selector(move || first_selector.into())
                    .text_color(if first_selected {
                        active_fg
                    } else {
                        inactive_fg
                    })
                    .when(!first_selected, |this| {
                        this.hover(move |s| s.text_color(active_fg))
                    })
                    .on_hover(crate::motion::hover_listener(
                        self.hover_owner,
                        self.first_hover_key,
                    ))
                    .on_click(move |_, window, cx| on_select_first(0, window, cx))
                    .child(self.first_content),
            )
            .child(
                div()
                    .id(second_selector)
                    .relative()
                    .flex_1()
                    .h(rems(2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(Role::Tab)
                    .aria_label(self.second_label)
                    .debug_selector(move || second_selector.into())
                    .text_color(if second_selected {
                        active_fg
                    } else {
                        inactive_fg
                    })
                    .when(!second_selected, |this| {
                        this.hover(move |s| s.text_color(active_fg))
                    })
                    .on_hover(crate::motion::hover_listener(
                        self.hover_owner,
                        self.second_hover_key,
                    ))
                    .on_click(move |_, window, cx| on_select_second(1, window, cx))
                    .child(self.second_content),
            )
    }
}

/// Active conversation target in the embedded Bot workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BotSpaceTarget {
    Bot(BotId),
    Room(String),
    PeerBot { instance_id: String, bot_id: BotId },
    NewGroup,
}

/// Identifies a Bot action card (permission approval, Needs-You/Inspector item,
/// inbox entry, or inline offer) currently suppressed or optimistically patched
/// while its backend mutation is in flight or waiting for a post-mutation
/// snapshot to settle.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum BotCardSuppressionKey {
    PermissionRequest(String),
    NeedsYouItem(BotItemId),
    InboxEntry(String),
    Offer { bot_id: BotId, offer_id: String },
}

impl BotCardSuppressionKey {
    fn matches_needs_you(&self, entry: &BotNeedsYouEntry) -> bool {
        match self {
            Self::PermissionRequest(request_id) => {
                entry.approval_request_id.as_deref() == Some(request_id.as_str())
                    || entry.id.strip_prefix("perm:") == Some(request_id.as_str())
            }
            Self::NeedsYouItem(item_id) => {
                entry.item_id.as_ref() == Some(item_id)
                    || entry.id.strip_prefix("item:") == Some(item_id.as_str())
            }
            Self::InboxEntry(item_key) => entry.id == *item_key,
            Self::Offer { .. } => false,
        }
    }

    fn matches_open_item(&self, item: &BotItem) -> bool {
        matches!(self, Self::NeedsYouItem(item_id) if item.id == *item_id)
    }

    fn matches_offer(&self, bot_id: &BotId, offer_id: &str) -> bool {
        matches!(
            self,
            Self::Offer {
                bot_id: suppressed_bot,
                offer_id: suppressed_offer,
            } if suppressed_bot == bot_id && suppressed_offer == offer_id
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OptimisticCardEffect {
    /// Hide matching Needs-You entries or pending offers immediately.
    HideCard,
    /// Hide matching Needs-You entries and mark matching `open_items` as snoozed.
    SnoozeItem { until_ms: i64 },
    /// Update matching `open_items` status (removing terminal `Done`/`Canceled`
    /// items from `open_items`) and hide matching Needs-You entries when the
    /// new status is no longer `NeedsYou`.
    UpdateItemStatus { status: BotItemStatus },
    /// Update the `unread` flag of matching Needs-You entries without removing them.
    SetInboxUnread { unread: bool },
}

impl OptimisticCardEffect {
    fn hides_needs_you(self) -> bool {
        match self {
            Self::HideCard | Self::SnoozeItem { .. } => true,
            Self::UpdateItemStatus { status } => status != BotItemStatus::NeedsYou,
            Self::SetInboxUnread { .. } => false,
        }
    }

    fn removes_open_item(self) -> bool {
        matches!(
            self,
            Self::UpdateItemStatus {
                status: BotItemStatus::Done | BotItemStatus::Canceled
            }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuppressionState {
    /// Mutation RPC is currently in flight; suppress across every snapshot.
    InFlight,
    /// Mutation succeeded while an earlier snapshot was still in flight; keep
    /// suppressing until a snapshot started at or after `min_sync_generation`
    /// completes so stale snapshots never flash the card back.
    AwaitingSnapshotGen(u64),
}

impl SuppressionState {
    fn is_active_for_generation(self, snapshot_generation: u64) -> bool {
        match self {
            Self::InFlight => true,
            Self::AwaitingSnapshotGen(min_gen) => snapshot_generation < min_gen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CardSuppression {
    state: SuppressionState,
    effect: OptimisticCardEffect,
}

#[derive(Debug, Default, Clone)]
struct BotCardOptimisticBackup {
    global_needs_you: Vec<BotNeedsYouEntry>,
    status_needs_you: Vec<(BotId, Vec<BotNeedsYouEntry>)>,
    global_needs_you_unread: Vec<(String, bool)>,
    status_needs_you_unread: Vec<(BotId, String, bool)>,
    status_open_items_removed: Vec<(BotId, Vec<BotItem>)>,
    status_open_item_patches: Vec<(BotId, BotItemId, BotItemStatus, Option<i64>)>,
    status_offers: Vec<(BotId, Vec<BotOfferCard>)>,
}

fn is_needs_you_hidden(
    suppressed: &HashMap<BotCardSuppressionKey, CardSuppression>,
    entry: &BotNeedsYouEntry,
    snapshot_generation: u64,
) -> bool {
    suppressed.iter().any(|(key, suppression)| {
        suppression
            .state
            .is_active_for_generation(snapshot_generation)
            && suppression.effect.hides_needs_you()
            && key.matches_needs_you(entry)
    })
}

fn active_inbox_unread_override(
    suppressed: &HashMap<BotCardSuppressionKey, CardSuppression>,
    entry: &BotNeedsYouEntry,
    snapshot_generation: u64,
) -> Option<bool> {
    suppressed.iter().find_map(|(key, suppression)| {
        if !suppression
            .state
            .is_active_for_generation(snapshot_generation)
            || !key.matches_needs_you(entry)
        {
            return None;
        }
        match suppression.effect {
            OptimisticCardEffect::SetInboxUnread { unread } => Some(unread),
            _ => None,
        }
    })
}

fn active_open_item_effect(
    suppressed: &HashMap<BotCardSuppressionKey, CardSuppression>,
    item: &BotItem,
    snapshot_generation: u64,
) -> Option<OptimisticCardEffect> {
    suppressed.iter().find_map(|(key, suppression)| {
        if suppression
            .state
            .is_active_for_generation(snapshot_generation)
            && key.matches_open_item(item)
        {
            Some(suppression.effect)
        } else {
            None
        }
    })
}

fn is_offer_suppressed(
    suppressed: &HashMap<BotCardSuppressionKey, CardSuppression>,
    bot_id: &BotId,
    offer_id: &str,
    snapshot_generation: u64,
) -> bool {
    suppressed.iter().any(|(key, suppression)| {
        suppression
            .state
            .is_active_for_generation(snapshot_generation)
            && key.matches_offer(bot_id, offer_id)
    })
}

fn reconcile_status_after_needs_you_change(
    status: &mut BotStatusSnapshot,
    home_session_running: bool,
) {
    status.unread_count = status.needs_you.iter().filter(|entry| entry.unread).count();
    if status.needs_you.is_empty() {
        if status.expression == BotExpressionState::NeedsYou {
            status.expression = if status.bot.paused {
                BotExpressionState::Paused
            } else if home_session_running
                || !status.active_workers.is_empty()
                || status.managed_sessions.iter().any(|s| {
                    matches!(
                        s.session_state,
                        AgentSessionState::Running | AgentSessionState::Initializing
                    )
                })
            {
                BotExpressionState::Working
            } else if status
                .pending_waits
                .iter()
                .any(|wait| matches!(wait.kind, BotWaitKind::CheckBack | BotWaitKind::WatchPr))
            {
                BotExpressionState::Waiting
            } else {
                BotExpressionState::Idle
            };
        }
    } else if !status.bot.paused {
        status.expression = BotExpressionState::NeedsYou;
    }
}

/// Deferred Bot Space navigation target executed as soon as a cross-instance
/// runtime switch delivers the incoming runtime's Bot snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PendingScopedBotTarget {
    Default,
    Bot(BotId),
    BotTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    Room(String),
    CreateBot,
    NewGroup,
}

/// Shared `(main_stage_bounds, main_window_bounds)` cell captured during GPUI
/// layout of `render_bot_nsh_main` for SayGo avatar flight anchoring.
pub(super) type BotStageGeometryCell =
    Rc<std::cell::Cell<Option<(gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>)>>>;

/// Initial number of persisted messages fetched per Multi-Bot Group Room.
pub(super) const BOT_ROOM_MESSAGE_PAGE_SIZE: usize = 200;
/// Maximum persisted message window supported by `list_bot_room_messages`.
pub(super) const BOT_ROOM_MESSAGE_MAX_LIMIT: usize = 1000;

/// All Bot-layer state owned by [`VibexWorkbench`].
#[derive(Default)]
pub(super) struct BotShellState {
    /// Whether the desktop workbench is currently showing the `Bots` tab
    /// (`true`) or the `Projects` tab (`false`).
    pub bot_mode: bool,
    /// Whether the user has explicitly navigated between `Projects` and `Bots`
    /// (or another top-level destination) during this launch, so a deferred
    /// startup `apply_loaded_ui_state` reload does not override their choice.
    pub mode_manually_chosen: bool,
    pub space_target: Option<BotSpaceTarget>,
    /// Last non-Bot Projects session remembered before entering `Bots` mode so
    /// switching back to `Projects` never lands on a Bot home session.
    pub last_non_bot_session_id: Option<VibexSessionId>,
    /// Lightweight per-runtime Bot & Group Room mirrors for non-focal online
    /// instances and across focal runtime switches.
    pub runtime_mirrors: BTreeMap<String, crate::sidebar_mirror::BotRuntimeMirror>,
    /// Deferred `(runtime_id, target)` queued when clicking a Bot, Topic, Room,
    /// or create action belonging to a non-focal runtime in multi-instance mode.
    pub pending_scoped_target: Option<(String, PendingScopedBotTarget)>,
    pub nsh_host: Option<super::bot_nsh_host::BotNshHostState>,
    pub nsh_subview: Option<super::bot_nsh_host::BotNshSubView>,
    pub nsh_workspace_bot_id: Option<BotId>,
    pub nsh_workspace_dir: String,
    pub nsh_workspace_files: Vec<vibex_bot_ui::BotWorkspaceFileItem>,
    pub nsh_file_preview: Option<vibex_bot_ui::BotFilePreviewSnapshot>,
    pub nsh_idle_review_open: bool,
    /// Dedicated Bot Agent Canvas manager (live inline NSH components + pure
    /// Bot Canvas Side Panel, completely decoupled from `CodeWorkbench`).
    pub canvas_manager: super::bot_canvas::BotCanvasManager,
    /// Unified desktop `Bot Live Stage` manager coordinating Embedded Browser,
    /// Computer Use, Phone Control, and Agent Canvas beside `bot-nsh-main`.
    pub stage_manager: bot_stage::BotStageManager,
    /// Monotonic render frame counter incremented once at the start of
    /// `VibexWorkbench::render`, used to ensure `ensure_bot_nsh_host` syncs at
    /// most once per frame when both Bot sidebar and Bot main stage render.
    pub nsh_render_frame_id: u64,
    /// Monotonic sequence counter for one-shot reply-quote pushes from the
    /// desktop Preview Panel into the active Bot NSH composer.
    pub reply_quote_seq: u64,
    /// Pending `(seq, scope_key, sender_title, excerpt)` forwarded once to the
    /// NSH Bot composer when quoting from the desktop Preview Panel.
    pub pending_reply_quote: Option<(u64, String, String, String)>,
    pub bots: Vec<BotRecord>,
    pub statuses: Vec<BotStatusSnapshot>,
    pub needs_you: Vec<BotNeedsYouEntry>,
    pub bot_rooms: Vec<BotRoomRecord>,
    pub selected_bot_id: Option<BotId>,
    /// Currently viewed direct topic session per Bot (client-only view selection;
    /// switching topics never mutates the Bot's fixed `home_session_id` in DB).
    pub selected_session_by_bot: HashMap<BotId, VibexSessionId>,
    /// All direct topic summaries (main `is_home=1` + parallel sub-topics `is_home=0`,
    /// including archived ones) keyed by Bot id.
    pub home_sessions_by_bot: HashMap<BotId, Vec<BotHomeSessionSummary>>,
    pub selected_memory: Option<BotMemorySnapshot>,
    pub selected_dream_report: Option<BotDreamReport>,
    pub selected_routines: Vec<ScheduledTask>,
    pub selected_routine_runs: HashMap<ScheduledTaskId, vibex_core::ScheduledTaskRun>,
    pub selected_suggestions: Vec<BotUpNextSuggestion>,
    pub selected_today_digest: Option<BotTodayDigest>,
    pub selected_closed_items_bot_id: Option<BotId>,
    pub selected_closed_items: Vec<vibex_core::BotItem>,
    pub closed_items_task: Option<Task<()>>,
    pub peer_instances: Vec<vibex_core::PeerInstanceSummary>,
    pub selected_remote_grants: Vec<vibex_core::BotRemoteGrant>,
    pub selected_remote_delegations: Vec<vibex_core::BotRemoteDelegationRecord>,
    pub remote_peer_bots: HashMap<String, Vec<vibex_core::DiscoverablePeerBotSummary>>,
    pub remote_peer_workspaces: HashMap<String, Vec<vibex_core::PeerWorkspaceSummary>>,
    pub room_unreachable_members: HashMap<String, Vec<vibex_core::QualifiedBotRef>>,
    pub selected_peer_inbound_collaborations: Vec<vibex_core::BotPeerInboundCollaborationRecord>,
    pub selected_peer_link_overrides: Vec<vibex_core::BotPeerLinkOverride>,
    pub selected_room_shared_items: Vec<vibex_core::BotRoomSharedItemRecord>,
    pub colleague_link_dialog: vibex_bot_ui::bridge::BotColleagueLinkDialogState,
    pub colleague_link_task: Option<Task<()>>,
    pub colleague_lan_scan_task: Option<Task<()>>,
    pub colleague_lan_window_task: Option<Task<()>>,
    pub cloud_assistant_connectors: Vec<vibex_core::CloudAssistantConnectorSummary>,
    pub cloud_assistant_accounts: Vec<vibex_core::CloudAssistantAccountView>,
    pub cloud_assistant_conversations: HashMap<
        vibex_core::CloudAssistantAccountId,
        Vec<vibex_core::CloudAssistantConversationView>,
    >,
    pub cloud_assistant_handoffs: Vec<vibex_core::CloudAssistantHandoffRecord>,
    pub cloud_assistant_grants: Vec<vibex_core::CloudAssistantHandoffGrant>,
    pub cloud_assistant_dialog: vibex_bot_ui::bridge::BotCloudAssistantDialogState,
    pub cloud_assistant_task: Option<Task<()>>,
    pub peer_direct_messages: Vec<vibex_core::PeerDirectChatMessage>,
    pub peer_direct_messages_cache:
        HashMap<(String, BotId), Vec<vibex_core::PeerDirectChatMessage>>,
    pub peer_direct_sending: bool,
    pub peer_direct_task: Option<Task<()>>,
    pub inbound_peer_links: Vec<vibex_core::InboundPeerLinkSummary>,
    pub reciprocal_peer_rx_task: Option<Task<()>>,
    /// Currently active host-wide Bot Live Co-Pilot session snapshot (synced from `BackendFacade`).
    pub active_live_copilot: Option<vibex_core::BotLiveCoPilotSnapshot>,
    /// Latest measured `(main_stage_bounds, main_window_bounds)` captured from
    /// `render_bot_nsh_main` (excluding any open Bot Canvas Side Panel) so SayGo
    /// takeoff & return animations anchor directly to the Bot chat avatar slot.
    pub nsh_main_stage_geometry: BotStageGeometryCell,
    /// Bot whose SayGo Companion Pill is awaiting its first configured takeoff
    /// frame (keeps the chat top avatar visible until `TakeoffStarted` fires).
    pub takeoff_pending_live_bot_id: Option<BotId>,
    /// Defensive timeout clearing `takeoff_pending_live_bot_id` if the OS
    /// compositor never delivers an initial configure frame.
    pub takeoff_pending_fallback_task: Option<Task<()>>,
    /// Bot whose SayGo Companion Pill is currently flying back to its direct
    /// chat header (keeps the chat avatar hidden until touchdown).
    pub returning_live_bot_id: Option<BotId>,
    /// Monotonic sequence counter incremented when a SayGo return flight lands
    /// back in a Bot's direct chat header.
    pub live_avatar_landed_seq: u64,
    /// Latest one-shot `(seq, bot_id)` SayGo return landing forwarded to `vibex-bot-ui`.
    pub live_avatar_landed: Option<(u64, BotId)>,
    /// Latest host capability probe shown in Bot Inspector -> This computer.
    pub live_platform_capabilities: Option<vibex_core::BotLivePlatformCapabilities>,
    /// True while a host capability probe is in flight (prevents duplicate startup probes).
    pub live_capabilities_probing: bool,
    /// True after an automatic startup capability probe has been attempted for
    /// the current backend authority (prevents render-loop re-probing when an
    /// offline or failing backend returns `Err`).
    pub live_capabilities_attempted: bool,
    /// In-flight capability probe task.
    pub live_capabilities_task: Option<Task<()>>,
    /// Monotonic sequence counter for Bot composer speech dictation insertions.
    pub speech_dictation_insert_seq: u64,
    /// Pending `(seq, scope_key, transcript, auto_send)` forwarded to the NSH Bot composer.
    pub pending_dictation_insert: Option<(u64, String, String, bool)>,
    /// Active `/btw` side-question overlay scoped to `(bot_id, session_id)` via
    /// the direct topic's `VibexSessionId`.
    pub selected_btw_by_session: HashMap<VibexSessionId, BotBtwResponse>,
    pub selected_room_messages: Vec<BotRoomMessage>,
    /// Per-room cached message history so switching between visited rooms
    /// renders immediately without flashing the previous room's transcript.
    pub room_messages_cache: HashMap<String, Vec<BotRoomMessage>>,
    /// Per-room progressive fetch limit (starts at 200, grows by +200 up to
    /// 1000 when scrolling upward for earlier room history).
    pub room_message_limits: HashMap<String, usize>,
    /// Whether a room's latest fetch filled its requested limit and may still
    /// have older messages below the currently loaded window.
    pub room_messages_has_older: HashMap<String, bool>,
    /// Room ID whose initial (uncached) message history fetch is in flight.
    pub loading_room_messages_id: Option<String>,
    /// Room ID whose older-history expansion fetch is currently in flight.
    pub loading_older_room_messages_id: Option<String>,
    pub bot_previews: HashMap<BotId, String>,
    pub bot_last_activity_ms: HashMap<BotId, i64>,
    pub room_previews: HashMap<String, String>,
    /// Unread reply counts per Bot direct topic session.
    pub unread_session_counts: HashMap<VibexSessionId, usize>,
    /// Aggregated unread reply counts per Bot (derived from `unread_session_counts`).
    pub unread_bot_counts: HashMap<BotId, usize>,
    /// Unread reply counts per Group Room.
    pub unread_room_counts: HashMap<String, usize>,
    /// Highest timeline sequence already accounted for per Bot topic session so
    /// replayed events never double-count unread badges.
    pub bot_unread_watermarks: BTreeMap<String, i64>,
    /// Bot sessions whose current turn called `vibex_bot_noop` so final replies
    /// do not increment unread counts or overwrite sidebar previews.
    pub noop_sessions: HashSet<VibexSessionId>,
    /// Live in-flight streaming replies inside group rooms:
    /// `(room_id, bot_id) -> (sender_label, accumulated_text)`.
    pub room_streaming_replies: HashMap<(String, BotId), (String, String)>,
    /// Completed streaming replies kept mounted while `refresh_bot_room_messages`
    /// fetches the newly persisted `BotRoomMessage`, ensuring an atomic swap
    /// with zero vanish-then-pop flash.
    pub settling_room_streaming_replies: HashSet<(String, BotId)>,
    pub optimistic_bot_runtimes: HashMap<BotId, SessionRuntimeSelection>,
    pub session_to_bot: HashMap<VibexSessionId, BotId>,
    pub linked_sessions: Vec<BotSessionLink>,
    pub selected_home_sessions: Vec<BotHomeSessionSummary>,
    /// Per-Bot previous `home_session_id` remembered when starting a fresh chat
    /// so the user can one-click undo back to the previous conversation.
    pub fresh_chat_undo_targets: HashMap<BotId, VibexSessionId>,
    pub export_notice: Option<String>,
    pub copy_notice: Option<String>,
    pub action_error: Option<String>,
    /// Monotonic revision incremented every time a new `action_error` is
    /// recorded, so consecutive identical errors are still detected by the Bot
    /// NSH chat composer's optimistic state machine.
    pub action_error_revision: u64,
    /// Per-Bot in-flight direct send tracking (fallback when no session exists yet).
    pub sending_bot_ids: HashSet<BotId>,
    /// Per-topic-session in-flight direct send tracking so parallel topics of
    /// the same Bot run independently without cross-blocking.
    pub sending_session_ids: HashSet<VibexSessionId>,
    /// Per-Room in-flight send tracking.
    pub sending_room_ids: HashSet<String>,
    pub creating_bot: Option<vibex_bot_ui::BotCreatingSnapshot>,
    pub creating_bot_created_id: Option<BotId>,
    pub dismissed_idle_bot_ids: HashSet<BotId>,
    pub bot_owned_workspace_ids: HashSet<WorkspaceId>,
    pub bot_home_workspace_ids: HashSet<WorkspaceId>,
    /// All Bot-managed project sessions across active Bots (including released
    /// custody records) so sidebar filters recognize Bot-created sessions even
    /// after custody is released.
    pub all_managed_sessions: Vec<BotManagedSessionSummary>,
    /// Cached project session IDs created by any Bot, derived from
    /// `all_managed_sessions`, `statuses`, and live `ManagedSessionUpdated`
    /// events for O(1) sidebar filtering.
    pub bot_created_session_ids: HashSet<VibexSessionId>,
    /// Cached project session IDs currently under active Bot write control,
    /// derived from `all_managed_sessions`, `statuses`, and live
    /// `ManagedSessionUpdated` events for O(1) sidebar filtering.
    pub bot_controlled_session_ids: HashSet<VibexSessionId>,
    /// Optimistically suppressed or patched cards while their mutation RPC is
    /// in flight or awaiting a post-mutation snapshot.
    suppressed_cards: HashMap<BotCardSuppressionKey, CardSuppression>,
    /// Removed/patched local card entries kept for immediate rollback on failure.
    optimistic_card_backups: HashMap<BotCardSuppressionKey, BotCardOptimisticBackup>,
    /// Per-card in-flight mutation tasks keyed by suppression key so rapid clicks
    /// across multiple cards never drop an earlier card's completion callback.
    pub card_action_tasks: HashMap<BotCardSuppressionKey, Task<()>>,
    pub sync_task: Option<Task<()>>,
    pub sync_in_flight: bool,
    pub sync_pending: bool,
    pub sync_generation: u64,
    pub sync_retry_attempt: u8,
    pub sync_retry_task: Option<Task<()>>,
    /// Set by [`Self::reset_for_backend_switch`] and cleared once
    /// `apply_bots_snapshot` lands for the incoming backend so sidebar filters,
    /// mirrored badges, and outgoing mirror snapshots know `statuses` / control
    /// sets do not yet belong to the newly attached runtime.
    pub snapshot_stale_after_switch: bool,
    /// Becomes `true` once `apply_bots_snapshot` has settled at least once for
    /// the current backend, distinguishing initial startup sync from later
    /// refreshes on a backend that genuinely has zero Bots.
    pub has_applied_backend_snapshot: bool,
    pub events_task: Option<Task<()>>,
    pub event_refresh_debounce_task: Option<Task<()>>,
    pub pending_event_refresh_detail: bool,
    pub detail_task: Option<Task<()>>,
    pub room_detail_task: Option<Task<()>>,
    pub routine_task: Option<Task<()>>,
    pub bot_send_tasks: HashMap<BotId, Task<()>>,
    pub session_send_tasks: HashMap<VibexSessionId, Task<()>>,
    pub room_send_tasks: HashMap<String, Task<()>>,
    /// Staged outgoing attachments keyed by `bot:{bot_id}:session:{session_id}`,
    /// `bot:{id}`, or `room:{id}`.
    pub composer_attachments: HashMap<String, Vec<MessageAttachment>>,
    /// Per-scope composer text drafts keyed by `bot:{bot_id}:session:{session_id}`,
    /// `bot:{id}`, or `room:{id}`.
    pub composer_drafts: HashMap<String, String>,
    /// Pre-send queued messages keyed by `bot:{bot_id}:session:{session_id}`,
    /// `bot:{id}`, or `room:{id}`.
    pub composer_queue: HashMap<String, Vec<vibex_bot_ui::BotComposerQueueItem>>,
    pub composer_queue_serial: u64,
    /// Scope keys whose queue auto-drain is paused (e.g. after explicit Stop).
    pub composer_queue_paused: HashSet<String>,
    /// Per-scope in-flight queue send-now / native steer / interrupt transition
    /// keyed by `scope_key -> queue_id` so duplicate clicks are ignored and
    /// auto-drain does not race ahead of the target item.
    pub in_flight_queue_steers: HashMap<String, u64>,
    /// Per-scope armed `queue_id` waiting for an interrupted Bot or Room turn
    /// to settle before being dequeued and dispatched ahead of the queue head
    /// (without unpausing remaining queued items).
    pub pending_queue_steer_after_interrupt: HashMap<String, u64>,
    /// Dedicated per-scope async tasks for queue steer / interrupt-and-settle so
    /// concurrent steers across topics/rooms or unrelated Bot actions never cancel
    /// one another via `action_task`.
    pub queue_steer_tasks: HashMap<String, Task<()>>,
    pub attachment_picker_task: Option<Task<()>>,
    pub mutation_task: Option<Task<()>>,
    pub action_task: Option<Task<()>>,
    /// Dedicated task slot for topic rename/archive mutations so they never cancel
    /// an in-flight `/btw` LLM request or stop action.
    pub topic_mutation_task: Option<Task<()>>,
    /// Per-session `/btw` side-question tasks so concurrent `/btw` requests across
    /// topics or unrelated topic actions never drop an in-flight answer.
    pub btw_tasks: HashMap<VibexSessionId, Task<()>>,
    /// Dedicated per-Bot task slot for `start_fresh_home_chat` / `switch_home_session`
    /// so unrelated Bot actions cannot cancel them and rapid double-clicks are ignored.
    pub home_session_tasks: HashMap<BotId, Task<()>>,
    pub home_sessions_refresh_task: Option<Task<()>>,
}

pub(super) fn format_bot_backend_error(err: &vibex_backend::BackendError) -> String {
    let code = err.code.trim();
    let msg = err.message.trim();
    if code.is_empty() || msg.contains(code) {
        err.message.clone()
    } else if msg.is_empty() {
        code.to_string()
    } else {
        format!("{code}: {msg}")
    }
}

impl BotShellState {
    pub fn set_action_error(&mut self, error: String) {
        self.action_error = Some(error);
        self.action_error_revision = self.action_error_revision.wrapping_add(1).max(1);
    }

    pub fn any_sending(&self) -> bool {
        !self.sending_bot_ids.is_empty()
            || !self.sending_session_ids.is_empty()
            || !self.sending_room_ids.is_empty()
    }

    pub fn active_session_id_for_bot(&self, bot_id: &BotId) -> Option<VibexSessionId> {
        if let Some(selected) = self.selected_session_by_bot.get(bot_id) {
            return Some(selected.clone());
        }
        self.bots
            .iter()
            .find(|b| &b.id == bot_id)
            .and_then(|b| b.home_session_id.clone())
    }

    pub fn direct_scope_key_for_bot(
        &self,
        bot_id: &BotId,
        explicit_session_id: Option<&VibexSessionId>,
    ) -> String {
        match explicit_session_id
            .cloned()
            .or_else(|| self.active_session_id_for_bot(bot_id))
        {
            Some(sid) => vibex_bot_ui::BotSpaceSnapshot::bot_session_scope_key(bot_id, &sid),
            None => vibex_bot_ui::BotSpaceSnapshot::bot_scope_key(bot_id),
        }
    }

    pub fn bot_id_for_direct_topic_session(&self, session_id: &VibexSessionId) -> Option<BotId> {
        if let Some(bot) = self
            .bots
            .iter()
            .find(|bot| bot.home_session_id.as_ref() == Some(session_id))
        {
            return Some(bot.id.clone());
        }
        for (bot_id, topics) in &self.home_sessions_by_bot {
            if topics.iter().any(|t| &t.session_id == session_id) {
                return Some(bot_id.clone());
            }
        }
        self.selected_home_sessions
            .iter()
            .find(|t| &t.session_id == session_id)
            .map(|t| t.bot_id.clone())
    }

    pub fn recompute_unread_bot_count(&mut self, bot_id: &BotId) {
        let mut seen = HashSet::new();
        let mut total = 0usize;
        if let Some(home_sid) = self
            .bots
            .iter()
            .find(|b| &b.id == bot_id)
            .and_then(|b| b.home_session_id.as_ref())
            && seen.insert(home_sid.clone())
        {
            total = total.saturating_add(
                self.unread_session_counts
                    .get(home_sid)
                    .copied()
                    .unwrap_or(0),
            );
        }
        if let Some(topics) = self.home_sessions_by_bot.get(bot_id) {
            for topic in topics {
                // Always mark every known topic session as seen so archived
                // topics are excluded from loop 3 rather than re-added.
                if seen.insert(topic.session_id.clone()) && topic.archived_at_ms.is_none() {
                    total = total.saturating_add(
                        self.unread_session_counts
                            .get(&topic.session_id)
                            .copied()
                            .unwrap_or(0),
                    );
                }
            }
        }
        for (sid, count) in &self.unread_session_counts {
            if self.session_to_bot.get(sid) == Some(bot_id) && seen.insert(sid.clone()) {
                total = total.saturating_add(*count);
            }
        }
        if total == 0 {
            self.unread_bot_counts.remove(bot_id);
        } else {
            self.unread_bot_counts.insert(bot_id.clone(), total);
        }
    }

    pub fn record_topic_unread(&mut self, bot_id: &BotId, session_id: &VibexSessionId) {
        *self
            .unread_session_counts
            .entry(session_id.clone())
            .or_insert(0) += 1;
        self.recompute_unread_bot_count(bot_id);
    }

    pub fn mark_topic_session_read(&mut self, bot_id: &BotId, session_id: &VibexSessionId) {
        self.unread_session_counts.remove(session_id);
        self.recompute_unread_bot_count(bot_id);
    }

    /// Removes all local per-bot and per-topic state for a deleted or archived Bot
    /// so phantom unread badges, `/btw` cards, and sending indicators never linger.
    pub fn purge_deleted_bot(&mut self, bot_id: &BotId) {
        let mut owned_sids: HashSet<VibexSessionId> = HashSet::new();
        if let Some(topics) = self.home_sessions_by_bot.remove(bot_id) {
            for topic in topics {
                owned_sids.insert(topic.session_id);
            }
        }
        if let Some(selected_sid) = self.selected_session_by_bot.remove(bot_id) {
            owned_sids.insert(selected_sid);
        }
        for (sid, bid) in &self.session_to_bot {
            if bid == bot_id {
                owned_sids.insert(sid.clone());
            }
        }
        self.session_to_bot.retain(|_, bid| bid != bot_id);
        for sid in &owned_sids {
            self.unread_session_counts.remove(sid);
            self.selected_btw_by_session.remove(sid);
            self.sending_session_ids.remove(sid);
            self.session_send_tasks.remove(sid);
            self.btw_tasks.remove(sid);
        }
        self.unread_bot_counts.remove(bot_id);
        self.sending_bot_ids.remove(bot_id);
        self.bot_send_tasks.remove(bot_id);
        self.home_session_tasks.remove(bot_id);
        self.bot_previews.remove(bot_id);
        self.bot_last_activity_ms.remove(bot_id);
        self.optimistic_bot_runtimes.remove(bot_id);
        self.clear_fresh_chat_undo_target(bot_id);
        let bot_prefix = vibex_bot_ui::BotSpaceSnapshot::bot_scope_key(bot_id);
        let session_prefix = format!("{bot_prefix}:session:");
        let matches_bot = |key: &String| key == &bot_prefix || key.starts_with(&session_prefix);
        self.in_flight_queue_steers
            .retain(|key, _| !matches_bot(key));
        self.pending_queue_steer_after_interrupt
            .retain(|key, _| !matches_bot(key));
        self.queue_steer_tasks.retain(|key, _| !matches_bot(key));
    }

    /// Returns true if any non-settling streaming reply is currently active for `room_id`.
    pub fn has_active_room_streaming(&self, room_id: &str) -> bool {
        self.room_streaming_replies
            .keys()
            .any(|key| key.0 == room_id && !self.settling_room_streaming_replies.contains(key))
    }

    /// Records a live streaming chunk for `(room_id, bot_id)` and clears any
    /// prior settling marker so a fresh turn never gets cleared by an older refresh.
    pub fn record_room_reply_streaming(
        &mut self,
        room_id: String,
        bot_id: BotId,
        sender_label: String,
        text: String,
    ) {
        let key = (room_id, bot_id);
        self.settling_room_streaming_replies.remove(&key);
        self.room_streaming_replies
            .insert(key, (sender_label, text));
    }

    /// Handles `BotEvent::RoomReplyCompleted`: while viewing the room, marks the
    /// streaming reply as settling so it stays rendered until the triggered room
    /// message refresh swaps in the persisted row atomically.
    ///
    /// Returns `true` when the completed reply carried visible content (or had
    /// no live streaming placeholder) so silent `[[QUIET]]` completions that
    /// only clear an empty typing indicator do not increment unread counts.
    pub fn record_room_reply_completed(
        &mut self,
        room_id: &str,
        bot_id: &BotId,
        viewing_room: bool,
    ) -> bool {
        let key = (room_id.to_string(), bot_id.clone());
        if viewing_room && self.room_streaming_replies.contains_key(&key) {
            let had_visible = self
                .room_streaming_replies
                .get(&key)
                .is_none_or(|(_, text)| vibex_core::sanitize_bot_preview_text(text).is_some());
            self.settling_room_streaming_replies.insert(key);
            had_visible
        } else {
            let had_visible = self
                .room_streaming_replies
                .remove(&key)
                .is_none_or(|(_, text)| vibex_core::sanitize_bot_preview_text(&text).is_some());
            self.settling_room_streaming_replies.remove(&key);
            had_visible
        }
    }

    /// Clears all live and settling streaming entries associated with `room_id`.
    pub fn clear_room_streaming_for_room(&mut self, room_id: &str) {
        self.room_streaming_replies
            .retain(|(rid, _), _| rid != room_id);
        self.settling_room_streaming_replies
            .retain(|(rid, _)| rid != room_id);
    }

    /// Prepares room selection state immediately on switching rooms: clears
    /// stale settling entries from other rooms, hydrates cached history if
    /// available (never leaking another room's messages), and flags initial
    /// loading when uncached.
    pub fn prepare_room_selection(&mut self, room_id: &str) {
        let stale_settling: Vec<(String, BotId)> = self
            .settling_room_streaming_replies
            .iter()
            .filter(|(rid, _)| rid != room_id)
            .cloned()
            .collect();
        for key in stale_settling {
            self.settling_room_streaming_replies.remove(&key);
            self.room_streaming_replies.remove(&key);
        }
        if let Some(cached) = self.room_messages_cache.get(room_id).cloned() {
            self.selected_room_messages = cached;
            self.loading_room_messages_id = None;
        } else {
            self.selected_room_messages.clear();
            self.loading_room_messages_id = Some(room_id.to_string());
        }
    }

    pub fn room_message_limit_for(&self, room_id: &str) -> usize {
        self.room_message_limits
            .get(room_id)
            .copied()
            .unwrap_or(BOT_ROOM_MESSAGE_PAGE_SIZE)
            .clamp(BOT_ROOM_MESSAGE_PAGE_SIZE, BOT_ROOM_MESSAGE_MAX_LIMIT)
    }

    pub fn room_messages_has_older_for(&self, room_id: &str) -> bool {
        self.room_messages_has_older
            .get(room_id)
            .copied()
            .unwrap_or(false)
    }

    /// Commits a completed `refresh_bot_room_messages` fetch and atomically
    /// removes the settling streaming entries that were already pending when
    /// that fetch started.
    pub fn finish_room_messages_refresh(
        &mut self,
        room_id: &str,
        messages: Option<Vec<BotRoomMessage>>,
        settling_snapshot: &[(String, BotId)],
        viewing_room: bool,
    ) {
        for key in settling_snapshot {
            if self.settling_room_streaming_replies.remove(key) {
                self.room_streaming_replies.remove(key);
            }
        }
        if self.loading_room_messages_id.as_deref() == Some(room_id) {
            self.loading_room_messages_id = None;
        }
        if self.loading_older_room_messages_id.as_deref() == Some(room_id) {
            self.loading_older_room_messages_id = None;
        }
        if let Some(messages) = messages {
            self.room_messages_cache
                .insert(room_id.to_string(), messages.clone());
            if viewing_room {
                self.selected_room_messages = messages;
            }
        }
    }

    /// Updates the room's pagination availability after a `list_bot_room_messages`
    /// fetch returns `fetched_count` rows for a requested `fetched_limit`.
    pub fn record_room_messages_window(
        &mut self,
        room_id: &str,
        fetched_limit: usize,
        fetched_count: usize,
    ) {
        let clamped_limit =
            fetched_limit.clamp(BOT_ROOM_MESSAGE_PAGE_SIZE, BOT_ROOM_MESSAGE_MAX_LIMIT);
        let has_older =
            fetched_count >= clamped_limit && clamped_limit < BOT_ROOM_MESSAGE_MAX_LIMIT;
        self.room_messages_has_older
            .insert(room_id.to_string(), has_older);
    }

    /// Expands a room's fetch limit by one page if older messages are available.
    /// Returns `true` when the caller should issue a refresh for the wider window.
    pub fn begin_load_older_room_messages(&mut self, room_id: &str) -> bool {
        if self.loading_room_messages_id.as_deref() == Some(room_id)
            || self.loading_older_room_messages_id.as_deref() == Some(room_id)
            || !self.room_messages_has_older_for(room_id)
        {
            return false;
        }
        let current_limit = self.room_message_limit_for(room_id);
        let next_limit = current_limit
            .saturating_add(BOT_ROOM_MESSAGE_PAGE_SIZE)
            .min(BOT_ROOM_MESSAGE_MAX_LIMIT);
        if next_limit <= current_limit {
            self.room_messages_has_older
                .insert(room_id.to_string(), false);
            return false;
        }
        self.room_message_limits
            .insert(room_id.to_string(), next_limit);
        self.loading_older_room_messages_id = Some(room_id.to_string());
        true
    }

    pub fn is_queue_steer_active(&self, scope_key: &str) -> bool {
        self.in_flight_queue_steers.contains_key(scope_key)
            || self
                .pending_queue_steer_after_interrupt
                .contains_key(scope_key)
    }

    pub fn composer_queue_steering_snapshot(&self) -> HashMap<String, u64> {
        let mut map = self.pending_queue_steer_after_interrupt.clone();
        map.extend(
            self.in_flight_queue_steers
                .iter()
                .map(|(k, v)| (k.clone(), *v)),
        );
        map
    }

    pub fn find_queued_message(
        &self,
        scope_key: &str,
        queue_id: u64,
    ) -> Option<&vibex_bot_ui::BotComposerQueueItem> {
        self.composer_queue
            .get(scope_key)
            .and_then(|list| list.iter().find(|entry| entry.id == queue_id))
    }

    /// Removes only `queue_id` from `scope_key`'s queue while preserving
    /// `composer_queue_paused` whenever remaining items stay queued.
    pub fn take_queued_message_preserving_pause(
        &mut self,
        scope_key: &str,
        queue_id: u64,
    ) -> Option<vibex_bot_ui::BotComposerQueueItem> {
        let item = self.composer_queue.get_mut(scope_key).and_then(|list| {
            let idx = list.iter().position(|entry| entry.id == queue_id)?;
            Some(list.remove(idx))
        });
        if self
            .composer_queue
            .get(scope_key)
            .is_some_and(Vec::is_empty)
        {
            self.composer_queue.remove(scope_key);
            self.composer_queue_paused.remove(scope_key);
        }
        if self.pending_queue_steer_after_interrupt.get(scope_key) == Some(&queue_id) {
            self.pending_queue_steer_after_interrupt.remove(scope_key);
        }
        item
    }

    pub fn remove_queued_message(&mut self, scope_key: &str, queue_id: u64) -> bool {
        self.take_queued_message_preserving_pause(scope_key, queue_id)
            .is_some()
    }

    pub fn clear_queue_steer_for_scope(&mut self, scope_key: &str) {
        self.in_flight_queue_steers.remove(scope_key);
        self.pending_queue_steer_after_interrupt.remove(scope_key);
        self.queue_steer_tasks.remove(scope_key);
    }

    /// Marks `queue_id` as in-flight for a native hot-steer attempt while keeping
    /// the entry in `composer_queue` and preserving `composer_queue_paused`.
    pub fn begin_native_queue_steer(&mut self, scope_key: &str, queue_id: u64) -> bool {
        if self.is_queue_steer_active(scope_key)
            || self.find_queued_message(scope_key, queue_id).is_none()
        {
            return false;
        }
        self.in_flight_queue_steers
            .insert(scope_key.to_string(), queue_id);
        true
    }

    /// Completes a successful native hot-steer (`SteerMessageOutcome::Injected`):
    /// clears in-flight state and removes only `queue_id` while preserving
    /// remaining queued entries and any pause state.
    pub fn finish_native_queue_steer_injected(
        &mut self,
        scope_key: &str,
        queue_id: u64,
    ) -> Option<vibex_bot_ui::BotComposerQueueItem> {
        self.in_flight_queue_steers.remove(scope_key);
        self.queue_steer_tasks.remove(scope_key);
        self.take_queued_message_preserving_pause(scope_key, queue_id)
    }

    /// Arms `queue_id` to be dispatched after an interrupt settles without
    /// popping it from `composer_queue` or lifting `composer_queue_paused`.
    pub fn arm_queue_steer_after_interrupt(
        &mut self,
        scope_key: &str,
        queue_id: u64,
        interrupt_in_flight: bool,
    ) -> bool {
        if self.find_queued_message(scope_key, queue_id).is_none() {
            self.clear_queue_steer_for_scope(scope_key);
            return false;
        }
        self.pending_queue_steer_after_interrupt
            .insert(scope_key.to_string(), queue_id);
        if interrupt_in_flight {
            self.in_flight_queue_steers
                .insert(scope_key.to_string(), queue_id);
        } else {
            self.in_flight_queue_steers.remove(scope_key);
        }
        true
    }

    /// Handles a failed interrupt during send-now: clears in-flight/armed steer
    /// state, records `action_error`, and preserves all queued items and pause state.
    pub fn fail_queue_steer_interrupt(&mut self, scope_key: &str, error_message: String) {
        self.clear_queue_steer_for_scope(scope_key);
        self.set_action_error(error_message);
    }

    /// Finishes the interrupt RPC for an armed steer. If the turn has already
    /// settled (`!is_still_busy`), consumes and returns the armed queue entry
    /// while preserving pause for remaining entries; otherwise leaves the armed
    /// entry pending for `next_drainable_queued_message`.
    pub fn complete_queue_steer_interrupt(
        &mut self,
        scope_key: &str,
        is_still_busy: bool,
    ) -> Option<vibex_bot_ui::BotComposerQueueItem> {
        self.in_flight_queue_steers.remove(scope_key);
        self.queue_steer_tasks.remove(scope_key);
        if is_still_busy {
            return None;
        }
        let armed_id = self.pending_queue_steer_after_interrupt.remove(scope_key)?;
        self.take_queued_message_preserving_pause(scope_key, armed_id)
    }

    /// Selects the next queued message eligible to drain for `scope_key`.
    /// Never drains while a steer/interrupt RPC is in flight or the scope is busy.
    /// Prioritizes an armed post-interrupt steer entry ahead of the queue head
    /// even when the remaining queue is paused.
    pub fn next_drainable_queued_message(
        &mut self,
        scope_key: &str,
        is_busy: bool,
    ) -> Option<vibex_bot_ui::BotComposerQueueItem> {
        if self.in_flight_queue_steers.contains_key(scope_key) || is_busy {
            return None;
        }
        if let Some(armed_id) = self.pending_queue_steer_after_interrupt.remove(scope_key)
            && let Some(item) = self.take_queued_message_preserving_pause(scope_key, armed_id)
        {
            return Some(item);
        }
        if self.composer_queue_paused.contains(scope_key) {
            return None;
        }
        let head_id = self
            .composer_queue
            .get(scope_key)
            .and_then(|list| list.first())
            .map(|entry| entry.id)?;
        self.take_queued_message_preserving_pause(scope_key, head_id)
    }

    pub fn bot_for_session(&self, session_id: &VibexSessionId) -> Option<&BotRecord> {
        if let Some(bot) = self
            .bots
            .iter()
            .find(|bot| bot.home_session_id.as_ref() == Some(session_id))
        {
            return Some(bot);
        }
        if let Some(cached_bot_id) = self.session_to_bot.get(session_id)
            && let Some(bot) = self.bots.iter().find(|bot| &bot.id == cached_bot_id)
        {
            return Some(bot);
        }
        if let Some(topic_bot_id) = self
            .home_sessions_by_bot
            .iter()
            .find_map(|(bot_id, topics)| {
                topics
                    .iter()
                    .any(|topic| &topic.session_id == session_id)
                    .then_some(bot_id)
            })
            && let Some(bot) = self.bots.iter().find(|bot| &bot.id == topic_bot_id)
        {
            return Some(bot);
        }
        let linked_bot_id = self
            .linked_sessions
            .iter()
            .find(|link| &link.session_id == session_id)
            .map(|link| &link.bot_id)?;
        self.bots.iter().find(|bot| &bot.id == linked_bot_id)
    }

    pub fn register_direct_topic_summary(
        &mut self,
        bot_id: &BotId,
        session: &AgentSession,
        is_home: bool,
    ) {
        self.session_to_bot
            .insert(session.id.clone(), bot_id.clone());
        let summary = BotHomeSessionSummary {
            bot_id: bot_id.clone(),
            session_id: session.id.clone(),
            is_home,
            title: session.title.clone(),
            message_count: 0,
            preview: None,
            created_at_ms: session.created_at_ms,
            updated_at_ms: session.updated_at_ms,
            state: session.state,
            unread_count: 0,
            pending_attention_count: 0,
            archived_at_ms: session.archived_at_ms,
            pending_context_reset_at_ms: None,
        };
        let list = self.home_sessions_by_bot.entry(bot_id.clone()).or_default();
        if let Some(existing) = list.iter_mut().find(|s| s.session_id == session.id) {
            existing.title = session.title.clone();
            existing.updated_at_ms = session.updated_at_ms;
            existing.state = session.state;
            existing.archived_at_ms = session.archived_at_ms;
            if is_home {
                existing.is_home = true;
            }
        } else {
            list.push(summary.clone());
        }
        if self.selected_bot_id.as_ref() == Some(bot_id) {
            if let Some(existing) = self
                .selected_home_sessions
                .iter_mut()
                .find(|s| s.session_id == session.id)
            {
                existing.title = session.title.clone();
                existing.updated_at_ms = session.updated_at_ms;
                existing.state = session.state;
                existing.archived_at_ms = session.archived_at_ms;
                if is_home {
                    existing.is_home = true;
                }
            } else {
                self.selected_home_sessions.push(summary);
            }
        }
    }

    /// Synchronizes an updated session snapshot's title, state, and timestamp
    /// into cached Bot direct-topic summaries (`home_sessions_by_bot` and
    /// `selected_home_sessions`). Returns `true` if any cached entry changed.
    pub fn sync_home_session_snapshot(&mut self, session: &AgentSession) -> bool {
        let mut changed = false;
        let updated_at_ms = session.last_message_at_ms.max(session.updated_at_ms);
        for topics in self.home_sessions_by_bot.values_mut() {
            for topic in topics.iter_mut().filter(|t| t.session_id == session.id) {
                if updated_at_ms >= topic.updated_at_ms
                    && !session.title.is_empty()
                    && topic.title != session.title
                {
                    topic.title = session.title.clone();
                    changed = true;
                }
                if topic.state != session.state {
                    topic.state = session.state;
                    changed = true;
                }
                if topic.archived_at_ms != session.archived_at_ms {
                    topic.archived_at_ms = session.archived_at_ms;
                    changed = true;
                }
                if updated_at_ms > topic.updated_at_ms {
                    topic.updated_at_ms = updated_at_ms;
                    changed = true;
                }
            }
        }
        for topic in self
            .selected_home_sessions
            .iter_mut()
            .filter(|t| t.session_id == session.id)
        {
            if updated_at_ms >= topic.updated_at_ms
                && !session.title.is_empty()
                && topic.title != session.title
            {
                topic.title = session.title.clone();
                changed = true;
            }
            if topic.state != session.state {
                topic.state = session.state;
                changed = true;
            }
            if topic.archived_at_ms != session.archived_at_ms {
                topic.archived_at_ms = session.archived_at_ms;
                changed = true;
            }
            if updated_at_ms > topic.updated_at_ms {
                topic.updated_at_ms = updated_at_ms;
                changed = true;
            }
        }
        for convs in self.cloud_assistant_conversations.values_mut() {
            if session.archived_at_ms.is_some() {
                let before = convs.len();
                convs.retain(|c| c.session_id.as_ref() != Some(&session.id));
                if convs.len() != before {
                    changed = true;
                }
            } else {
                for conv in convs
                    .iter_mut()
                    .filter(|c| c.session_id.as_ref() == Some(&session.id))
                {
                    if updated_at_ms >= conv.updated_at_ms.unwrap_or(0)
                        && !session.title.is_empty()
                        && conv.title != session.title
                    {
                        conv.title = session.title.clone();
                        changed = true;
                    }
                    if updated_at_ms > conv.updated_at_ms.unwrap_or(0) {
                        conv.updated_at_ms = Some(updated_at_ms);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub fn set_direct_context_reset_pending(
        &mut self,
        bot_id: &BotId,
        session_id: &VibexSessionId,
        pending_at_ms: Option<i64>,
    ) {
        if let Some(topics) = self.home_sessions_by_bot.get_mut(bot_id)
            && let Some(topic) = topics.iter_mut().find(|t| &t.session_id == session_id)
        {
            topic.pending_context_reset_at_ms = pending_at_ms;
        }
        if let Some(topic) = self
            .selected_home_sessions
            .iter_mut()
            .find(|t| &t.bot_id == bot_id && &t.session_id == session_id)
        {
            topic.pending_context_reset_at_ms = pending_at_ms;
        }
    }

    pub fn total_unread_count(&self) -> usize {
        let direct_unread: usize = self.unread_bot_counts.values().copied().sum();
        let room_unread: usize = self.unread_room_counts.values().copied().sum();
        let backend_unread: usize = self.statuses.iter().map(|status| status.unread_count).sum();
        direct_unread + room_unread + backend_unread + self.needs_you.len()
    }

    /// Starts a snapshot sync if idle, returning the new sync generation. If a
    /// sync is already in flight, marks `sync_pending = true` and returns `None`
    /// so the active task finishes instead of being dropped and restarted.
    pub(super) fn begin_snapshot_sync(&mut self) -> Option<u64> {
        if self.sync_in_flight {
            self.sync_pending = true;
            return None;
        }
        self.sync_in_flight = true;
        self.sync_pending = false;
        self.sync_generation = self.sync_generation.wrapping_add(1);
        Some(self.sync_generation)
    }

    /// Drops any older in-flight snapshot sync after a local topic mutation
    /// (create, fork, rename, archive, fresh chat) so its stale topic list
    /// cannot overwrite optimistic selection and snap the viewport back to Main.
    pub(super) fn invalidate_in_flight_snapshot_sync(&mut self) {
        if self.sync_in_flight {
            self.sync_generation = self.sync_generation.wrapping_add(1);
            self.sync_in_flight = false;
            self.sync_pending = false;
            self.sync_task = None;
        }
    }

    /// Marks snapshot sync `generation` complete, prunes any settled card
    /// suppressions satisfied by this generation, and returns `true` when one
    /// coalesced follow-up refresh should start immediately.
    pub(super) fn complete_snapshot_sync(&mut self, generation: u64) -> bool {
        if generation != self.sync_generation {
            return false;
        }
        self.sync_in_flight = false;
        self.sync_task = None;
        self.suppressed_cards
            .retain(|_, suppression| match suppression.state {
                SuppressionState::InFlight => true,
                SuppressionState::AwaitingSnapshotGen(min_gen) => generation < min_gen,
            });
        std::mem::take(&mut self.sync_pending)
    }

    /// Resets in-flight sync/event tasks and optimistic card suppressions when
    /// switching or disconnecting backend authorities.
    pub(super) fn reset_for_backend_switch(&mut self) {
        self.sync_task = None;
        self.sync_in_flight = false;
        self.sync_pending = false;
        self.sync_generation = self.sync_generation.wrapping_add(1);
        self.sync_retry_attempt = 0;
        self.sync_retry_task = None;
        self.events_task = None;
        self.event_refresh_debounce_task = None;
        self.pending_event_refresh_detail = false;
        self.detail_task = None;
        self.room_detail_task = None;
        self.routine_task = None;
        self.closed_items_task = None;
        self.live_capabilities_task = None;
        self.live_capabilities_probing = false;
        self.live_capabilities_attempted = false;
        self.live_platform_capabilities = None;
        self.active_live_copilot = None;
        self.mutation_task = None;
        self.action_task = None;
        self.attachment_picker_task = None;
        self.card_action_tasks.clear();
        self.suppressed_cards.clear();
        self.optimistic_card_backups.clear();
        self.selected_session_by_bot.clear();
        self.home_sessions_by_bot.clear();
        self.selected_home_sessions.clear();
        self.selected_memory = None;
        self.selected_dream_report = None;
        self.selected_routines.clear();
        self.selected_routine_runs.clear();
        self.selected_suggestions.clear();
        self.selected_today_digest = None;
        self.selected_closed_items_bot_id = None;
        self.selected_closed_items.clear();
        self.peer_instances.clear();
        self.selected_remote_grants.clear();
        self.selected_remote_delegations.clear();
        self.remote_peer_bots.clear();
        self.remote_peer_workspaces.clear();
        self.room_unreachable_members.clear();
        self.selected_peer_inbound_collaborations.clear();
        self.selected_peer_link_overrides.clear();
        self.selected_room_shared_items.clear();
        self.colleague_link_dialog = Default::default();
        self.colleague_link_task = None;
        self.colleague_lan_scan_task = None;
        self.colleague_lan_window_task = None;
        self.cloud_assistant_connectors.clear();
        self.cloud_assistant_accounts.clear();
        self.cloud_assistant_conversations.clear();
        self.cloud_assistant_handoffs.clear();
        self.cloud_assistant_grants.clear();
        self.cloud_assistant_dialog = Default::default();
        self.cloud_assistant_task = None;
        self.peer_direct_messages.clear();
        self.peer_direct_messages_cache.clear();
        self.peer_direct_sending = false;
        self.peer_direct_task = None;
        self.inbound_peer_links.clear();
        self.nsh_workspace_bot_id = None;
        self.nsh_workspace_dir.clear();
        self.nsh_workspace_files.clear();
        self.nsh_file_preview = None;
        self.nsh_idle_review_open = false;
        self.pending_reply_quote = None;
        self.pending_dictation_insert = None;
        self.selected_btw_by_session.clear();
        self.selected_room_messages.clear();
        self.room_messages_cache.clear();
        self.room_message_limits.clear();
        self.room_messages_has_older.clear();
        self.loading_room_messages_id = None;
        self.loading_older_room_messages_id = None;
        self.room_streaming_replies.clear();
        self.settling_room_streaming_replies.clear();
        self.bot_previews.clear();
        self.bot_last_activity_ms.clear();
        self.room_previews.clear();
        self.unread_session_counts.clear();
        self.unread_bot_counts.clear();
        self.unread_room_counts.clear();
        self.bot_unread_watermarks.clear();
        self.noop_sessions.clear();
        self.optimistic_bot_runtimes.clear();
        self.session_to_bot.clear();
        self.linked_sessions.clear();
        self.fresh_chat_undo_targets.clear();
        self.dismissed_idle_bot_ids.clear();
        self.export_notice = None;
        self.copy_notice = None;
        self.action_error = None;
        self.creating_bot = None;
        self.creating_bot_created_id = None;
        self.sending_session_ids.clear();
        self.sending_bot_ids.clear();
        self.sending_room_ids.clear();
        self.session_send_tasks.clear();
        self.bot_send_tasks.clear();
        self.room_send_tasks.clear();
        self.in_flight_queue_steers.clear();
        self.pending_queue_steer_after_interrupt.clear();
        self.queue_steer_tasks.clear();
        self.home_session_tasks.clear();
        self.takeoff_pending_live_bot_id = None;
        self.takeoff_pending_fallback_task = None;
        self.returning_live_bot_id = None;
        self.live_avatar_landed = None;
        self.stage_manager.reset_for_backend_switch();
        self.home_sessions_refresh_task = None;
        self.btw_tasks.clear();
        self.topic_mutation_task = None;
        self.bot_owned_workspace_ids.clear();
        self.bot_home_workspace_ids.clear();
        self.all_managed_sessions.clear();
        self.bot_created_session_ids.clear();
        self.bot_controlled_session_ids.clear();
        self.canvas_manager.reset_transport_cache();
        self.snapshot_stale_after_switch = true;
        self.has_applied_backend_snapshot = false;
    }

    /// Recomputes `bot_created_session_ids` and `bot_controlled_session_ids`
    /// from the latest `all_managed_sessions` and `statuses` snapshots.
    ///
    /// Returns `true` when either cached set changed.
    pub(super) fn rebuild_session_control_sets(&mut self) -> bool {
        let mut managed_pairs: HashMap<
            (BotId, VibexSessionId),
            (BotManagedSessionOrigin, BotManagedSessionState),
        > = HashMap::new();
        for managed in &self.all_managed_sessions {
            managed_pairs.insert(
                (managed.bot_id.clone(), managed.session_id.clone()),
                (managed.origin, managed.custody_state),
            );
        }
        // Active status snapshots override `all_managed_sessions` for the same
        // `(bot_id, session_id)` pair so freshly applied status state wins.
        for status in &self.statuses {
            for managed in &status.managed_sessions {
                managed_pairs.insert(
                    (status.bot.id.clone(), managed.session_id.clone()),
                    (managed.origin, managed.custody_state),
                );
            }
        }

        let mut next_created = HashSet::new();
        let mut next_controlled = HashSet::new();
        let mut managed_sessions_seen = HashSet::new();

        for ((_, sid), (origin, state)) in managed_pairs {
            managed_sessions_seen.insert(sid.clone());
            if origin == BotManagedSessionOrigin::Created {
                next_created.insert(sid.clone());
            }
            if state == BotManagedSessionState::Controlled {
                next_controlled.insert(sid);
            }
        }

        for status in &self.statuses {
            for worker in &status.active_workers {
                let Some(sid) = worker.child_session_id.as_ref() else {
                    continue;
                };
                next_created.insert(sid.clone());
                if !managed_sessions_seen.contains(sid) && !worker.human_controlled {
                    next_controlled.insert(sid.clone());
                }
            }
        }

        let changed = self.bot_created_session_ids != next_created
            || self.bot_controlled_session_ids != next_controlled;
        self.bot_created_session_ids = next_created;
        self.bot_controlled_session_ids = next_controlled;
        changed
    }

    /// Applies an incremental `BotEvent::ManagedSessionUpdated` record locally
    /// before the debounced full snapshot refresh lands.
    pub(super) fn apply_managed_session_event(&mut self, record: &BotManagedSessionRecord) -> bool {
        if self.snapshot_stale_after_switch {
            let mut changed = false;
            if record.origin == BotManagedSessionOrigin::Created {
                changed |= self
                    .bot_created_session_ids
                    .insert(record.session_id.clone());
            }
            if record.state == BotManagedSessionState::Controlled {
                changed |= self
                    .bot_controlled_session_ids
                    .insert(record.session_id.clone());
            } else {
                changed |= self.bot_controlled_session_ids.remove(&record.session_id);
            }
            return changed;
        }
        let mut patched_all = false;
        for managed in &mut self.all_managed_sessions {
            if managed.bot_id == record.bot_id && managed.session_id == record.session_id {
                managed.origin = record.origin;
                managed.custody_state = record.state;
                managed.updated_at_ms = managed.updated_at_ms.max(record.updated_at_ms);
                patched_all = true;
            }
        }
        let mut patched_status = false;
        for status in &mut self.statuses {
            if status.bot.id != record.bot_id {
                continue;
            }
            for managed in &mut status.managed_sessions {
                if managed.session_id == record.session_id {
                    managed.origin = record.origin;
                    managed.custody_state = record.state;
                    managed.updated_at_ms = managed.updated_at_ms.max(record.updated_at_ms);
                    patched_status = true;
                }
            }
        }
        let mut changed = self.rebuild_session_control_sets();
        if !patched_all && !patched_status {
            if record.origin == BotManagedSessionOrigin::Created {
                changed |= self
                    .bot_created_session_ids
                    .insert(record.session_id.clone());
            }
            if record.state == BotManagedSessionState::Controlled {
                changed |= self
                    .bot_controlled_session_ids
                    .insert(record.session_id.clone());
            }
        }
        changed
    }

    pub(super) fn session_control_kind(
        &self,
        session_id: &VibexSessionId,
    ) -> SidebarSessionControlKind {
        SidebarSessionControlKind::from_bot_flags(
            self.bot_created_session_ids.contains(session_id),
            self.bot_controlled_session_ids.contains(session_id),
        )
    }

    pub(super) fn has_any_bot_linked_sessions(&self) -> bool {
        !self.bot_created_session_ids.is_empty() || !self.bot_controlled_session_ids.is_empty()
    }

    /// Returns `true` while the active backend's Bot snapshot has not yet
    /// landed (immediately after a backend switch or during initial startup
    /// sync), so sidebar filtering, mirrored badges, and focal mirror snapshots
    /// should fall back to cached/mirrored Bot custody metadata.
    pub(super) fn is_awaiting_backend_snapshot(&self) -> bool {
        self.snapshot_stale_after_switch
            || (!self.has_applied_backend_snapshot
                && self.statuses.is_empty()
                && !self.has_any_bot_linked_sessions()
                && self.sync_task.is_some())
    }

    pub(super) fn is_card_action_in_flight(&self, key: &BotCardSuppressionKey) -> bool {
        matches!(
            self.suppressed_cards.get(key),
            Some(CardSuppression {
                state: SuppressionState::InFlight,
                ..
            })
        )
    }

    /// Sorted permission request IDs currently suppressed locally so Bot chat
    /// avatar derivation does not stay in `Blocked` while the approval RPC is
    /// still in flight or awaiting a post-mutation snapshot.
    pub(super) fn active_suppressed_permission_request_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .suppressed_cards
            .iter()
            .filter_map(|(key, suppression)| {
                if !suppression.effect.hides_needs_you() {
                    return None;
                }
                match key {
                    BotCardSuppressionKey::PermissionRequest(request_id) => {
                        Some(request_id.clone())
                    }
                    BotCardSuppressionKey::InboxEntry(item_key) => {
                        item_key.strip_prefix("perm:").map(str::to_string)
                    }
                    _ => None,
                }
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    pub(super) fn has_active_needs_you_suppression(&self) -> bool {
        self.suppressed_cards.iter().any(|(key, suppression)| {
            !matches!(key, BotCardSuppressionKey::Offer { .. })
                && suppression.effect.hides_needs_you()
        })
    }

    /// Guards live `BotEvent::BotExpressionChanged` updates so a stale
    /// pre-mutation `NeedsYou` event never flashes back while Needs-You cards
    /// are optimistically suppressed and `status.needs_you` is empty.
    pub(super) fn should_apply_expression_event(
        &self,
        status: &BotStatusSnapshot,
        expression: BotExpressionState,
    ) -> bool {
        !(expression == BotExpressionState::NeedsYou
            && status.needs_you.is_empty()
            && self.has_active_needs_you_suppression())
    }

    /// Records `key` as in-flight, optimistically updates or removes matching
    /// cards in local `needs_you` and `statuses`, and reconciles each affected
    /// Bot's `unread_count` and `expression`.
    pub(super) fn begin_optimistic_card_action(
        &mut self,
        key: BotCardSuppressionKey,
        effect: OptimisticCardEffect,
        running_home_bot_ids: &HashSet<BotId>,
    ) {
        self.suppressed_cards.insert(
            key.clone(),
            CardSuppression {
                state: SuppressionState::InFlight,
                effect,
            },
        );

        let mut removed_global = Vec::new();
        let mut unread_global = Vec::new();
        if effect.hides_needs_you() {
            self.needs_you.retain(|entry| {
                if key.matches_needs_you(entry) {
                    removed_global.push(entry.clone());
                    false
                } else {
                    true
                }
            });
        } else if let OptimisticCardEffect::SetInboxUnread { unread } = effect {
            for entry in &mut self.needs_you {
                if key.matches_needs_you(entry) && entry.unread != unread {
                    unread_global.push((entry.id.clone(), entry.unread));
                    entry.unread = unread;
                }
            }
        }

        let mut removed_status_needs_you = Vec::new();
        let mut unread_status_needs_you = Vec::new();
        let mut removed_status_open_items = Vec::new();
        let mut patched_status_open_items = Vec::new();
        let mut removed_status_offers = Vec::new();
        for status in &mut self.statuses {
            let bot_id = status.bot.id.clone();
            let home_running = running_home_bot_ids.contains(&bot_id);
            let mut needs_you_changed = false;

            if effect.hides_needs_you() {
                let mut removed_entries = Vec::new();
                status.needs_you.retain(|entry| {
                    if key.matches_needs_you(entry) {
                        removed_entries.push(entry.clone());
                        false
                    } else {
                        true
                    }
                });
                if !removed_entries.is_empty() {
                    needs_you_changed = true;
                    removed_status_needs_you.push((bot_id.clone(), removed_entries));
                }
            } else if let OptimisticCardEffect::SetInboxUnread { unread } = effect {
                for entry in &mut status.needs_you {
                    if key.matches_needs_you(entry) && entry.unread != unread {
                        unread_status_needs_you.push((
                            bot_id.clone(),
                            entry.id.clone(),
                            entry.unread,
                        ));
                        entry.unread = unread;
                        needs_you_changed = true;
                    }
                }
            }

            if needs_you_changed {
                reconcile_status_after_needs_you_change(status, home_running);
            }

            if effect.removes_open_item() {
                let mut removed_items = Vec::new();
                status.open_items.retain(|item| {
                    if key.matches_open_item(item) {
                        removed_items.push(item.clone());
                        false
                    } else {
                        true
                    }
                });
                if !removed_items.is_empty() {
                    removed_status_open_items.push((bot_id.clone(), removed_items));
                }
            } else {
                match effect {
                    OptimisticCardEffect::SnoozeItem { until_ms } => {
                        for item in &mut status.open_items {
                            if key.matches_open_item(item) {
                                patched_status_open_items.push((
                                    bot_id.clone(),
                                    item.id.clone(),
                                    item.status,
                                    item.snoozed_until_ms,
                                ));
                                item.snoozed_until_ms = Some(until_ms);
                            }
                        }
                    }
                    OptimisticCardEffect::UpdateItemStatus { status: new_status } => {
                        for item in &mut status.open_items {
                            if key.matches_open_item(item) {
                                patched_status_open_items.push((
                                    bot_id.clone(),
                                    item.id.clone(),
                                    item.status,
                                    item.snoozed_until_ms,
                                ));
                                item.status = new_status;
                            }
                        }
                    }
                    OptimisticCardEffect::HideCard
                    | OptimisticCardEffect::SetInboxUnread { .. } => {}
                }
            }

            let mut removed_offers = Vec::new();
            status.pending_offers.retain(|offer| {
                if key.matches_offer(&bot_id, &offer.offer_id) {
                    removed_offers.push(offer.clone());
                    false
                } else {
                    true
                }
            });
            if !removed_offers.is_empty() {
                removed_status_offers.push((bot_id, removed_offers));
            }
        }

        let backup = self.optimistic_card_backups.entry(key).or_default();
        backup.global_needs_you.extend(removed_global);
        backup.status_needs_you.extend(removed_status_needs_you);
        backup.global_needs_you_unread.extend(unread_global);
        backup
            .status_needs_you_unread
            .extend(unread_status_needs_you);
        backup
            .status_open_items_removed
            .extend(removed_status_open_items);
        backup
            .status_open_item_patches
            .extend(patched_status_open_items);
        backup.status_offers.extend(removed_status_offers);
    }

    /// Marks an optimistic card action as settled on the backend. If a snapshot
    /// started before this mutation is still in flight, keeps the suppression
    /// active until the next post-mutation snapshot completes so stale data
    /// cannot bounce the card back.
    pub(super) fn finish_optimistic_card_action_success(&mut self, key: &BotCardSuppressionKey) {
        self.optimistic_card_backups.remove(key);
        if self.sync_in_flight {
            if let Some(suppression) = self.suppressed_cards.get_mut(key) {
                suppression.state =
                    SuppressionState::AwaitingSnapshotGen(self.sync_generation.wrapping_add(1));
            }
        } else {
            self.suppressed_cards.remove(key);
        }
    }

    /// Removes suppression for `key` and restores the optimistically removed or
    /// patched local card entries so real backend errors immediately roll back.
    pub(super) fn rollback_optimistic_card_action(
        &mut self,
        key: &BotCardSuppressionKey,
        running_home_bot_ids: &HashSet<BotId>,
    ) {
        self.suppressed_cards.remove(key);
        let Some(backup) = self.optimistic_card_backups.remove(key) else {
            return;
        };

        let sync_gen = self.sync_generation;
        for entry in backup.global_needs_you {
            if !is_needs_you_hidden(&self.suppressed_cards, &entry, sync_gen)
                && !self
                    .needs_you
                    .iter()
                    .any(|existing| existing.id == entry.id)
            {
                self.needs_you.push(entry);
            }
        }
        for (entry_id, prev_unread) in backup.global_needs_you_unread {
            if let Some(entry) = self.needs_you.iter_mut().find(|e| e.id == entry_id)
                && active_inbox_unread_override(&self.suppressed_cards, entry, sync_gen).is_none()
            {
                entry.unread = prev_unread;
            }
        }
        self.needs_you
            .sort_by_key(|entry| std::cmp::Reverse(entry.created_at_ms));

        for (bot_id, entries) in backup.status_needs_you {
            let home_running = running_home_bot_ids.contains(&bot_id);
            if let Some(status) = self.statuses.iter_mut().find(|s| s.bot.id == bot_id) {
                let mut restored = false;
                for entry in entries {
                    if !is_needs_you_hidden(&self.suppressed_cards, &entry, sync_gen)
                        && !status
                            .needs_you
                            .iter()
                            .any(|existing| existing.id == entry.id)
                    {
                        status.needs_you.push(entry);
                        restored = true;
                    }
                }
                if restored {
                    status
                        .needs_you
                        .sort_by_key(|entry| std::cmp::Reverse(entry.created_at_ms));
                    reconcile_status_after_needs_you_change(status, home_running);
                }
            }
        }

        for (bot_id, entry_id, prev_unread) in backup.status_needs_you_unread {
            let home_running = running_home_bot_ids.contains(&bot_id);
            if let Some(status) = self.statuses.iter_mut().find(|s| s.bot.id == bot_id)
                && let Some(entry) = status.needs_you.iter_mut().find(|e| e.id == entry_id)
                && active_inbox_unread_override(&self.suppressed_cards, entry, sync_gen).is_none()
            {
                entry.unread = prev_unread;
                reconcile_status_after_needs_you_change(status, home_running);
            }
        }

        for (bot_id, items) in backup.status_open_items_removed {
            if let Some(status) = self.statuses.iter_mut().find(|s| s.bot.id == bot_id) {
                let mut restored = false;
                for item in items {
                    let suppressed_remove =
                        active_open_item_effect(&self.suppressed_cards, &item, sync_gen)
                            .is_some_and(OptimisticCardEffect::removes_open_item);
                    if !suppressed_remove
                        && !status
                            .open_items
                            .iter()
                            .any(|existing| existing.id == item.id)
                    {
                        status.open_items.push(item);
                        restored = true;
                    }
                }
                if restored {
                    status
                        .open_items
                        .sort_by_key(|item| std::cmp::Reverse(item.updated_at_ms));
                }
            }
        }

        for (bot_id, item_id, prev_status, prev_snoozed_until_ms) in backup.status_open_item_patches
        {
            if let Some(status) = self.statuses.iter_mut().find(|s| s.bot.id == bot_id)
                && let Some(item) = status.open_items.iter_mut().find(|i| i.id == item_id)
                && active_open_item_effect(&self.suppressed_cards, item, sync_gen).is_none()
            {
                item.status = prev_status;
                item.snoozed_until_ms = prev_snoozed_until_ms;
            }
        }

        for (bot_id, offers) in backup.status_offers {
            if let Some(status) = self.statuses.iter_mut().find(|s| s.bot.id == bot_id) {
                for offer in offers {
                    if !is_offer_suppressed(
                        &self.suppressed_cards,
                        &bot_id,
                        &offer.offer_id,
                        sync_gen,
                    ) && !status
                        .pending_offers
                        .iter()
                        .any(|existing| existing.offer_id == offer.offer_id)
                    {
                        status.pending_offers.push(offer);
                    }
                }
            }
        }
    }

    /// Filters and patches incoming snapshot entries against active optimistic
    /// suppressions for `snapshot_generation` so older snapshots never flash
    /// back clicked cards or stale item states.
    pub(super) fn filter_snapshot_with_suppressions(
        &self,
        statuses: &mut [BotStatusSnapshot],
        needs_you: &mut Vec<BotNeedsYouEntry>,
        snapshot_generation: u64,
        running_home_bot_ids: &HashSet<BotId>,
    ) {
        let has_active = self.suppressed_cards.values().any(|suppression| {
            suppression
                .state
                .is_active_for_generation(snapshot_generation)
        });
        if !has_active {
            return;
        }
        needs_you.retain(|entry| {
            !is_needs_you_hidden(&self.suppressed_cards, entry, snapshot_generation)
        });
        for entry in needs_you.iter_mut() {
            if let Some(unread) =
                active_inbox_unread_override(&self.suppressed_cards, entry, snapshot_generation)
            {
                entry.unread = unread;
            }
        }
        for status in statuses {
            let bot_id = status.bot.id.clone();
            let home_running = running_home_bot_ids.contains(&bot_id);
            let before_needs_you = status.needs_you.len();
            status.needs_you.retain(|entry| {
                !is_needs_you_hidden(&self.suppressed_cards, entry, snapshot_generation)
            });
            let mut unread_changed = false;
            for entry in &mut status.needs_you {
                if let Some(unread) =
                    active_inbox_unread_override(&self.suppressed_cards, entry, snapshot_generation)
                    && entry.unread != unread
                {
                    entry.unread = unread;
                    unread_changed = true;
                }
            }
            if status.needs_you.len() != before_needs_you || unread_changed {
                reconcile_status_after_needs_you_change(status, home_running);
            }

            status.open_items.retain(|item| {
                !active_open_item_effect(&self.suppressed_cards, item, snapshot_generation)
                    .is_some_and(OptimisticCardEffect::removes_open_item)
            });
            for item in &mut status.open_items {
                if let Some(effect) =
                    active_open_item_effect(&self.suppressed_cards, item, snapshot_generation)
                {
                    match effect {
                        OptimisticCardEffect::SnoozeItem { until_ms } => {
                            item.snoozed_until_ms = Some(until_ms);
                        }
                        OptimisticCardEffect::UpdateItemStatus { status: new_status } => {
                            item.status = new_status;
                        }
                        OptimisticCardEffect::HideCard
                        | OptimisticCardEffect::SetInboxUnread { .. } => {}
                    }
                }
            }

            status.pending_offers.retain(|offer| {
                !is_offer_suppressed(
                    &self.suppressed_cards,
                    &bot_id,
                    &offer.offer_id,
                    snapshot_generation,
                )
            });
        }
    }

    pub fn record_fresh_chat_undo_target(
        &mut self,
        bot_id: &BotId,
        previous_home_session_id: Option<VibexSessionId>,
        new_home_session_id: &VibexSessionId,
    ) {
        if let Some(prev) = previous_home_session_id
            && &prev != new_home_session_id
        {
            self.fresh_chat_undo_targets.insert(bot_id.clone(), prev);
        } else {
            self.fresh_chat_undo_targets.remove(bot_id);
        }
    }

    pub fn clear_fresh_chat_undo_target(&mut self, bot_id: &BotId) -> bool {
        self.fresh_chat_undo_targets.remove(bot_id).is_some()
    }

    pub fn active_fresh_chat_undo_target(
        &self,
        bot_id: &BotId,
        active_home_session_id: Option<&VibexSessionId>,
    ) -> Option<VibexSessionId> {
        self.fresh_chat_undo_targets
            .get(bot_id)
            .filter(|prev| active_home_session_id != Some(*prev))
            .cloned()
    }

    pub fn projected_home_sessions_for(
        &self,
        bot_id: &BotId,
        active_home_session_id: Option<&VibexSessionId>,
    ) -> Vec<BotHomeSessionSummary> {
        let source: &[BotHomeSessionSummary] = self
            .home_sessions_by_bot
            .get(bot_id)
            .filter(|list| !list.is_empty())
            .map(Vec::as_slice)
            .unwrap_or(self.selected_home_sessions.as_slice());
        let mut out: Vec<BotHomeSessionSummary> = source
            .iter()
            .filter(|summary| &summary.bot_id == bot_id)
            .cloned()
            .collect();
        if let Some(active_sid) = active_home_session_id {
            for summary in &mut out {
                summary.is_home = &summary.session_id == active_sid;
            }
        }
        out.sort_by(|a, b| {
            b.is_home
                .cmp(&a.is_home)
                .then_with(|| a.archived_at_ms.is_some().cmp(&b.archived_at_ms.is_some()))
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
                .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str()))
        });
        out
    }
}

/// Applies optional custom-group reassignment for a manual Bot drag-and-drop
/// reorder while defensively skipping Cloud Assistant Bots (which live in their
/// own dedicated section and must never accumulate orphaned group assignments).
/// Returns `(bot_id, resolved_group_id)` mutations that actually changed.
pub(super) fn apply_bot_reorder_group_assignments(
    bot_sidebar: &mut vibex_desktop_model::BotSidebarUiState,
    moved_bot_ids: &[BotId],
    target_group_id: Option<Option<String>>,
    cloud_assistant_ids: &HashSet<BotId>,
) -> Vec<(String, Option<String>)> {
    let mut remote_group_mutations: Vec<(String, Option<String>)> = Vec::new();
    let Some(group_id) = target_group_id else {
        return remote_group_mutations;
    };
    let resolved_group_id = group_id.filter(|gid| bot_sidebar.groups.iter().any(|g| g.id == *gid));
    for bot_id in moved_bot_ids {
        if cloud_assistant_ids.contains(bot_id) {
            continue;
        }
        let key = bot_id.as_str().to_string();
        let prev = bot_sidebar.bot_group_assignments.get(&key).cloned();
        if prev != resolved_group_id {
            match resolved_group_id.clone() {
                Some(gid) => {
                    bot_sidebar.bot_group_assignments.insert(key.clone(), gid);
                }
                None => {
                    bot_sidebar.bot_group_assignments.remove(&key);
                }
            }
            remote_group_mutations.push((key, resolved_group_id.clone()));
        }
    }
    remote_group_mutations
}

impl VibexWorkbench {
    pub(super) fn restore_bot_home_topic_after_removal(
        &mut self,
        bot_id: &BotId,
        home_sid: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self.is_bot_stage_open() {
            self.bot_shell.mark_topic_session_read(bot_id, &home_sid);
            self.select_session_with_history(home_sid, false, cx);
        } else {
            self.selected_session_id = Some(home_sid);
        }
    }

    /// Returns the set of Bots whose home session is currently `Running` or
    /// `Initializing` so optimistic Needs-You expression downgrades match
    /// backend `compute_expression_from_parts` without flashing `Idle`.
    fn running_home_bot_ids(&self, statuses: &[BotStatusSnapshot]) -> HashSet<BotId> {
        statuses
            .iter()
            .filter_map(|status| {
                let mut running = status.bot.home_session_id.as_ref().is_some_and(|home_sid| {
                    self.registered_session(home_sid.as_str()).is_some_and(|s| {
                        matches!(
                            s.state,
                            AgentSessionState::Running | AgentSessionState::Initializing
                        )
                    })
                });
                if !running
                    && let Some(topics) = self.bot_shell.home_sessions_by_bot.get(&status.bot.id)
                {
                    running = topics.iter().any(|t| {
                        t.archived_at_ms.is_none()
                            && (self
                                .registered_session(t.session_id.as_str())
                                .is_some_and(|s| {
                                    matches!(
                                        s.state,
                                        AgentSessionState::Running
                                            | AgentSessionState::Initializing
                                    )
                                })
                                || matches!(
                                    t.state,
                                    AgentSessionState::Running | AgentSessionState::Initializing
                                ))
                    });
                }
                running.then(|| status.bot.id.clone())
            })
            .collect()
    }

    /// Starts or restarts Bot data sync and live event streaming whenever a
    /// local or remote [`BackendFacade`] attaches to the workbench.
    pub(super) fn sync_bots_from_backend(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.reset_for_backend_switch();
        self.refresh_bots_snapshot(cx);
        self.start_bot_event_stream(cx);
    }

    pub(super) fn refresh_bots_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(generation) = self.bot_shell.begin_snapshot_sync() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bot_api = backend.bot();
            let (bots_res, statuses_res, rooms_res, all_managed_res) = tokio::join!(
                bot_api.list_bots(true),
                bot_api.list_bot_statuses(),
                bot_api.list_bot_rooms(),
                bot_api.list_managed_sessions(None, true),
            );
            let bots = bots_res?;
            let statuses = statuses_res?;
            let rooms = rooms_res.unwrap_or_default();
            let all_managed = match all_managed_res {
                Ok(managed) => managed,
                Err(_) => statuses
                    .iter()
                    .flat_map(|status| status.managed_sessions.iter().cloned())
                    .collect(),
            };
            let topic_futs = bots
                .iter()
                .filter(|bot| bot.archived_at_ms.is_none())
                .map(|bot| {
                    let bot_id = bot.id.clone();
                    let api = backend.bot();
                    async move { (bot_id.clone(), api.list_home_sessions(bot_id).await) }
                });
            let mut home_sessions_by_bot: HashMap<BotId, Vec<BotHomeSessionSummary>> =
                HashMap::new();
            for (bot_id, res) in futures_util::future::join_all(topic_futs).await {
                if let Ok(topics) = res {
                    home_sessions_by_bot.insert(bot_id, topics);
                }
            }
            // `list_bot_statuses` already computes every active Bot's `needs_you`
            // list in a single shared DB pass; derive the combined list locally
            // rather than triggering a duplicate full scan via `list_needs_you(None)`.
            let mut seen_ids = HashSet::new();
            let mut needs_you: Vec<BotNeedsYouEntry> = Vec::new();
            for status in &statuses {
                for entry in &status.needs_you {
                    if seen_ids.insert(entry.id.clone()) {
                        needs_you.push(entry.clone());
                    }
                }
            }
            needs_you.sort_by_key(|entry| std::cmp::Reverse(entry.created_at_ms));
            Ok::<_, vibex_backend::BackendError>((
                bots,
                statuses,
                needs_you,
                rooms,
                home_sessions_by_bot,
                all_managed,
            ))
        });
        self.bot_shell.sync_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if this.bot_shell.sync_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((
                        bots,
                        statuses,
                        needs_you,
                        rooms,
                        home_sessions_by_bot,
                        all_managed,
                    ))) => {
                        this.apply_bots_snapshot(
                            bots,
                            statuses,
                            needs_you,
                            rooms,
                            home_sessions_by_bot,
                            all_managed,
                            generation,
                            cx,
                        );
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            error_message = %error.message,
                            "Bot snapshot sync failed"
                        );
                        if !this.bot_shell.sync_pending
                            && this.bot_shell.creating_bot_created_id.is_some()
                        {
                            this.bot_shell.creating_bot = None;
                            this.bot_shell.creating_bot_created_id = None;
                            cx.notify();
                        }
                        this.schedule_bot_snapshot_retry_after_error(
                            generation,
                            format_bot_backend_error(&error),
                            cx,
                        );
                    }
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error = %error,
                            "Bot snapshot sync task failed"
                        );
                        if !this.bot_shell.sync_pending
                            && this.bot_shell.creating_bot_created_id.is_some()
                        {
                            this.bot_shell.creating_bot = None;
                            this.bot_shell.creating_bot_created_id = None;
                            cx.notify();
                        }
                        this.schedule_bot_snapshot_retry_after_error(
                            generation,
                            error.to_string(),
                            cx,
                        );
                    }
                }
                if this.bot_shell.complete_snapshot_sync(generation) {
                    this.refresh_bots_snapshot(cx);
                }
            });
        }));
    }

    fn schedule_bot_snapshot_retry_after_error(
        &mut self,
        generation: u64,
        detail: String,
        cx: &mut Context<Self>,
    ) {
        const RETRY_DELAYS_MS: &[u64] = &[500, 1_500, 3_000, 5_000];
        if self.backend.is_none()
            || self.bot_shell.sync_pending
            || (self.bot_shell.has_applied_backend_snapshot
                && !self.bot_shell.snapshot_stale_after_switch)
        {
            return;
        }
        let attempt = usize::from(self.bot_shell.sync_retry_attempt);
        if let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt) {
            self.bot_shell.sync_retry_attempt = self.bot_shell.sync_retry_attempt.saturating_add(1);
            self.bot_shell.sync_retry_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay_ms))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.bot_shell.sync_retry_task = None;
                    if this.bot_shell.sync_generation != generation
                        || this.backend.is_none()
                        || (this.bot_shell.has_applied_backend_snapshot
                            && !this.bot_shell.snapshot_stale_after_switch)
                    {
                        return;
                    }
                    this.refresh_bots_snapshot(cx);
                });
            }));
        } else {
            self.bot_shell.set_action_error(format!(
                "{} ({detail})",
                crate::locale::text(
                    "Could not load Bot data from the runtime.",
                    "无法从运行时加载 Bot 数据。",
                    "無法從執行階段載入 Bot 資料。",
                )
            ));
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_bots_snapshot(
        &mut self,
        bots: Vec<BotRecord>,
        mut statuses: Vec<BotStatusSnapshot>,
        mut needs_you: Vec<BotNeedsYouEntry>,
        rooms: Vec<BotRoomRecord>,
        home_sessions_by_bot: HashMap<BotId, Vec<BotHomeSessionSummary>>,
        all_managed_sessions: Vec<BotManagedSessionSummary>,
        snapshot_generation: u64,
        cx: &mut Context<Self>,
    ) {
        let running_home_bot_ids = self.running_home_bot_ids(&statuses);
        self.bot_shell.filter_snapshot_with_suppressions(
            &mut statuses,
            &mut needs_you,
            snapshot_generation,
            &running_home_bot_ids,
        );
        let mut owned_workspaces = HashSet::new();
        let mut home_workspaces = HashSet::new();
        for bot in &bots {
            owned_workspaces.insert(bot.home_workspace_id.clone());
            home_workspaces.insert(bot.home_workspace_id.clone());
            if let Some(sid) = &bot.home_session_id {
                self.bot_shell
                    .session_to_bot
                    .insert(sid.clone(), bot.id.clone());
            }
        }
        for (bot_id, topics) in &home_sessions_by_bot {
            for topic in topics {
                self.bot_shell
                    .session_to_bot
                    .insert(topic.session_id.clone(), bot_id.clone());
            }
        }
        // Only private Bot home workspaces belong in `bot_owned_workspace_ids`.
        // Active workers frequently run inside user project workspaces, user
        // worktrees, or visible Bot-created project worktrees; adding their
        // `workspace_id` here caused those worktrees and all their sessions to
        // disappear from the Projects sidebar while a worker was active.
        let workspace_sets_changed = self.bot_shell.bot_owned_workspace_ids != owned_workspaces
            || self.bot_shell.bot_home_workspace_ids != home_workspaces;
        self.bot_shell.bots = bots
            .into_iter()
            .filter(|bot| bot.archived_at_ms.is_none())
            .collect();
        let active_bot_id_set: HashSet<BotId> =
            self.bot_shell.bots.iter().map(|b| b.id.clone()).collect();
        let stale_bot_ids: Vec<BotId> = self
            .bot_shell
            .home_sessions_by_bot
            .keys()
            .chain(self.bot_shell.unread_bot_counts.keys())
            .chain(self.bot_shell.selected_session_by_bot.keys())
            .filter(|bid| !active_bot_id_set.contains(*bid))
            .cloned()
            .collect();
        for stale_bot_id in stale_bot_ids {
            self.bot_shell.purge_deleted_bot(&stale_bot_id);
        }
        // Merge freshly fetched topic lists while keeping cached lists for any
        // active bot whose `list_home_sessions` transiently failed.
        for (bot_id, topics) in home_sessions_by_bot {
            if active_bot_id_set.contains(&bot_id) {
                self.bot_shell.home_sessions_by_bot.insert(bot_id, topics);
            }
        }
        if let Some(selected_bot_id) = self.bot_shell.selected_bot_id.as_ref()
            && let Some(topics) = self.bot_shell.home_sessions_by_bot.get(selected_bot_id)
        {
            self.bot_shell.selected_home_sessions = topics.clone();
        }
        self.bot_shell
            .selected_session_by_bot
            .retain(|bot_id, sid| {
                let Some(bot) = self.bot_shell.bots.iter().find(|b| &b.id == bot_id) else {
                    return false;
                };
                if bot.home_session_id.as_ref() == Some(sid) {
                    return true;
                }
                self.bot_shell
                    .home_sessions_by_bot
                    .get(bot_id)
                    .is_none_or(|topics| topics.iter().any(|t| &t.session_id == sid))
            });
        let active_bot_ids: Vec<BotId> = self.bot_shell.bots.iter().map(|b| b.id.clone()).collect();
        for bot_id in &active_bot_ids {
            self.bot_shell.recompute_unread_bot_count(bot_id);
        }
        self.bot_shell
            .fresh_chat_undo_targets
            .retain(|bot_id, _| self.bot_shell.bots.iter().any(|bot| &bot.id == bot_id));
        self.bot_shell
            .optimistic_bot_runtimes
            .retain(|bot_id, opt| {
                self.bot_shell
                    .bots
                    .iter()
                    .find(|bot| &bot.id == bot_id)
                    .is_some_and(|bot| bot.default_runtime.as_ref() != Some(opt))
            });
        self.bot_shell.statuses = statuses;
        self.bot_shell.all_managed_sessions = all_managed_sessions;
        self.bot_shell.needs_you = needs_you;
        self.bot_shell.bot_rooms = rooms;
        self.bot_shell.bot_owned_workspace_ids = owned_workspaces;
        self.bot_shell.bot_home_workspace_ids = home_workspaces;
        self.bot_shell.snapshot_stale_after_switch = false;
        self.bot_shell.has_applied_backend_snapshot = true;
        self.bot_shell.sync_retry_attempt = 0;
        self.bot_shell.sync_retry_task = None;
        let active_rt_id = self.runtime_registry.active_runtime_id().to_string();
        let focal_bot_mirror = self.snapshot_focal_bot_mirror();
        self.bot_shell
            .runtime_mirrors
            .insert(active_rt_id.clone(), focal_bot_mirror);
        let control_sets_changed = self.bot_shell.rebuild_session_control_sets();
        if let Some(created_id) = self.bot_shell.creating_bot_created_id.as_ref()
            && self
                .bot_shell
                .statuses
                .iter()
                .any(|s| &s.bot.id == created_id)
        {
            self.bot_shell.creating_bot = None;
            self.bot_shell.creating_bot_created_id = None;
        }
        if workspace_sets_changed {
            self.invalidate_sidebar_projection_cache();
        }
        if control_sets_changed && self.sidebar_session_filter.narrowed() {
            self.publish_sidebar_invalidation();
        }

        if let Some((pending_rt, _)) = self.bot_shell.pending_scoped_target.as_ref()
            && pending_rt == &active_rt_id
        {
            if let Some((_, target)) = self.bot_shell.pending_scoped_target.take() {
                self.apply_scoped_bot_target_on_active_runtime(target, cx);
            }
            self.maybe_drain_bot_composer_queue(cx);
            cx.notify();
            return;
        }

        if self.is_bot_stage_open() {
            let preserved_non_focal_tab = if self.is_sidebar_instance_tabs_view_active() {
                self.sidebar_multi_instance_selected_tab_id
                    .clone()
                    .filter(|id| id != &active_rt_id)
            } else {
                None
            };
            let valid = match &self.bot_shell.space_target {
                Some(BotSpaceTarget::Bot(id)) => {
                    self.bot_shell.statuses.iter().any(|s| &s.bot.id == id)
                }
                Some(BotSpaceTarget::Room(id)) => {
                    self.bot_shell.bot_rooms.iter().any(|r| &r.id == id)
                }
                Some(BotSpaceTarget::PeerBot { .. }) => true,
                Some(BotSpaceTarget::NewGroup) => true,
                None => false,
            };
            if !valid {
                if let Some(first) = self.bot_shell.statuses.first().map(|s| s.bot.id.clone()) {
                    self.select_bot_space_bot(first, cx);
                } else {
                    self.bot_shell.space_target = None;
                }
            } else if let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() {
                if let Some(active_sid) = self.bot_shell.active_session_id_for_bot(&bot_id)
                    && (self.selected_session_id.as_ref() != Some(&active_sid)
                        || self.view_session_id.as_ref() != Some(&active_sid)
                        || (self.timeline.session_id.as_ref() != Some(&active_sid)
                            && !self.agent_loading
                            && self.timeline_load_updates.upgrade().is_none()))
                {
                    self.select_session(active_sid, cx);
                }
                self.auto_mark_visible_needs_you_read(&bot_id, cx);
            }
            if let Some(tab_id) = preserved_non_focal_tab {
                self.sidebar_multi_instance_selected_tab_id = Some(tab_id);
            }
        } else if self.bot_shell.bot_mode {
            // Bot sidebar stays active while a full-stage page is open; keep
            // stale targets updated passively without leaving the stage page.
            let valid = match &self.bot_shell.space_target {
                Some(BotSpaceTarget::Bot(id)) => {
                    self.bot_shell.statuses.iter().any(|s| &s.bot.id == id)
                }
                Some(BotSpaceTarget::Room(id)) => {
                    self.bot_shell.bot_rooms.iter().any(|r| &r.id == id)
                }
                Some(BotSpaceTarget::PeerBot { .. }) => true,
                Some(BotSpaceTarget::NewGroup) => true,
                None => false,
            };
            if !valid {
                let first = self.bot_shell.statuses.first().map(|s| s.bot.id.clone());
                self.bot_shell.space_target = first.clone().map(BotSpaceTarget::Bot);
                self.bot_shell.selected_bot_id = first;
            }
        } else if self.sessions_loaded {
            // Never allow a Bot home session to remain selected in Projects mode
            // (for example after restoring persisted session state on startup).
            let current_is_bot = self
                .selected_session_id
                .as_ref()
                .or(self.view_session_id.as_ref())
                .is_some_and(|sid| self.is_bot_session(sid));
            if current_is_bot {
                self.restore_non_bot_session_for_projects(cx);
            }
        }
        self.maybe_drain_bot_composer_queue(cx);
        cx.notify();
    }

    pub(super) fn schedule_bot_event_refresh(
        &mut self,
        refresh_detail: bool,
        cx: &mut Context<Self>,
    ) {
        self.bot_shell.pending_event_refresh_detail |= refresh_detail;
        self.bot_shell.event_refresh_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(80))
                .await;
            let _ = this.update(cx, |this, cx| {
                let include_detail =
                    std::mem::take(&mut this.bot_shell.pending_event_refresh_detail);
                this.bot_shell.event_refresh_debounce_task = None;
                this.refresh_bots_snapshot(cx);
                if include_detail {
                    if let Some(bot_id) = this.bot_shell.selected_bot_id.clone() {
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    if let Some(BotSpaceTarget::Room(room_id)) = this.bot_shell.space_target.clone()
                    {
                        this.refresh_bot_room_messages(room_id, cx);
                    }
                    for popped_room_id in this.session_popouts.popped_out_room_ids() {
                        if this.bot_shell.space_target.as_ref()
                            != Some(&BotSpaceTarget::Room(popped_room_id.clone()))
                        {
                            this.refresh_bot_room_messages(popped_room_id, cx);
                        }
                    }
                }
            });
        }));
    }

    pub(super) fn start_bot_event_stream(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.bot_shell.events_task = None;
            return;
        };
        let is_remote_backend = self.local_authority().is_none();
        let initial_sub = backend.bot().subscribe_bot_events().ok();
        if initial_sub.is_none() && !is_remote_backend {
            return;
        }
        self.bot_shell.events_task = Some(cx.spawn(async move |this, cx| {
            let mut subscription = initial_sub;
            let mut retry_delay_ms: u64 = 500;
            loop {
                let Some(mut active_sub) = subscription.take() else {
                    if !is_remote_backend {
                        break;
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(retry_delay_ms))
                        .await;
                    retry_delay_ms = (retry_delay_ms.saturating_mul(2)).min(3_000);
                    let next_sub = this.update(cx, |this, cx| {
                        let backend = this.backend.clone()?;
                        let sub = backend.bot().subscribe_bot_events().ok()?;
                        this.refresh_bots_snapshot(cx);
                        Some(sub)
                    });
                    match next_sub {
                        Ok(Some(sub)) => {
                            subscription = Some(sub);
                            retry_delay_ms = 500;
                            continue;
                        }
                        Ok(None) => continue,
                        Err(_) => break,
                    }
                };
                let next = gpui_tokio::Tokio::spawn(cx, async move {
                    let event = active_sub.next().await;
                    (active_sub, event)
                });
                let Ok((sub, event)) = next.await else {
                    if !is_remote_backend {
                        break;
                    }
                    continue;
                };
                let Ok(Some(event)) = event else {
                    if !is_remote_backend {
                        break;
                    }
                    continue;
                };
                subscription = Some(sub);
                retry_delay_ms = 500;
                let alive = this.update(cx, |this, cx| match event {
                    BotEvent::RoomReplyStreaming {
                        room_id,
                        bot_id,
                        sender_label,
                        text,
                    } => {
                        this.bot_shell.record_room_reply_streaming(
                            room_id,
                            bot_id,
                            sender_label,
                            text,
                        );
                        cx.notify();
                    }
                    BotEvent::RoomReplyCompleted { room_id, bot_id } => {
                        let viewing_room = (this.is_bot_stage_open()
                            && this.bot_shell.space_target.as_ref()
                                == Some(&BotSpaceTarget::Room(room_id.clone())))
                            || this.session_popouts.has_bot_room(&room_id);
                        let had_visible_reply = this.bot_shell.record_room_reply_completed(
                            &room_id,
                            &bot_id,
                            viewing_room,
                        );
                        if !viewing_room && had_visible_reply {
                            *this
                                .bot_shell
                                .unread_room_counts
                                .entry(room_id.clone())
                                .or_insert(0) += 1;
                            this.notify_sidebar_surface(cx);
                        }
                        if viewing_room {
                            this.refresh_bot_room_messages(room_id, cx);
                        }
                        this.schedule_bot_event_refresh(false, cx);
                        this.maybe_drain_bot_composer_queue(cx);
                        cx.notify();
                    }
                    BotEvent::NeedsYouUpdated { .. } => {
                        this.schedule_bot_event_refresh(false, cx);
                    }
                    BotEvent::BotExpressionChanged { bot_id, expression } => {
                        let should_apply = this
                            .bot_shell
                            .statuses
                            .iter()
                            .find(|status| status.bot.id == bot_id)
                            .is_some_and(|status| {
                                this.bot_shell
                                    .should_apply_expression_event(status, expression)
                            });
                        if should_apply
                            && let Some(status) = this
                                .bot_shell
                                .statuses
                                .iter_mut()
                                .find(|status| status.bot.id == bot_id)
                        {
                            status.expression = expression;
                            cx.notify();
                        }
                        this.schedule_bot_event_refresh(false, cx);
                    }
                    BotEvent::NoopTurn { session_id, .. } => {
                        this.bot_shell.noop_sessions.insert(session_id);
                    }
                    BotEvent::BotUpdated { bot } => {
                        let viewing_bot = this.is_bot_stage_open()
                            && this.bot_shell.space_target.as_ref()
                                == Some(&BotSpaceTarget::Bot(bot.id.clone()));
                        if let Some(home_sid) = bot.home_session_id.clone() {
                            this.register_bot_home_session(&bot.id, &home_sid);
                            // Respect explicit parallel topic selection so a
                            // `BotUpdated` event never snaps a sub-topic back
                            // to the fixed main topic.
                            let target_sid = this
                                .bot_shell
                                .active_session_id_for_bot(&bot.id)
                                .unwrap_or(home_sid);
                            if viewing_bot
                                && (this.selected_session_id.as_ref() != Some(&target_sid)
                                    || this.view_session_id.as_ref() != Some(&target_sid))
                            {
                                this.select_session(target_sid, cx);
                            }
                        }
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    BotEvent::ManagedSessionUpdated { record } => {
                        if this.bot_shell.apply_managed_session_event(&record)
                            && this.sidebar_session_filter.narrowed()
                        {
                            this.publish_sidebar_invalidation();
                        }
                        this.notify_sidebar_surface(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    BotEvent::LiveCoPilotEvent { event } => {
                        if matches!(
                            event.kind,
                            vibex_core::BotLiveCoPilotEventKind::SessionEnded { .. }
                        ) {
                            this.schedule_bot_event_refresh(true, cx);
                        }
                    }
                    BotEvent::PeerCollaborationUpdated { .. } => {
                        if let Some(BotSpaceTarget::PeerBot {
                            instance_id,
                            bot_id,
                        }) = this.bot_shell.space_target.clone()
                        {
                            this.refresh_peer_direct_messages(instance_id, bot_id, cx);
                        }
                        for (instance_id, bot_id) in this.session_popouts.popped_out_peer_targets()
                        {
                            let is_main = matches!(
                                this.bot_shell.space_target.as_ref(),
                                Some(BotSpaceTarget::PeerBot {
                                    instance_id: cur_i,
                                    bot_id: cur_b,
                                }) if cur_i == &instance_id && cur_b == &bot_id
                            );
                            if !is_main {
                                this.refresh_peer_direct_messages(instance_id, bot_id, cx);
                            }
                        }
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    BotEvent::CloudAssistantAccountUpdated { .. }
                    | BotEvent::CloudAssistantHandoffUpdated { .. }
                    | BotEvent::CloudAssistantApprovalUpdated { .. }
                    | BotEvent::CloudAssistantProactiveMessage { .. } => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    _ => {
                        this.schedule_bot_event_refresh(true, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Tracks unseen final replies for Bot direct-chat topic sessions (both the
    /// fixed main topic and parallel sub-topics) so the `Bots` tab and sidebar
    /// display per-topic unread badges without polluting Projects unread badges.
    pub(super) fn update_unread_bot_replies(&mut self, events: &[TimelineLiveEvent]) -> bool {
        let mut changed = false;
        for event in events {
            if !timeline_live_event_is_well_formed(event) {
                continue;
            }
            match &event.item.payload {
                TimelinePayload::UserMessage(_) => {
                    self.bot_shell.noop_sessions.remove(&event.session_id);
                    continue;
                }
                TimelinePayload::SystemNotice(_) => {
                    if event
                        .item
                        .provider_correlation_id
                        .as_deref()
                        .is_some_and(|c| c.starts_with(BOT_NOOP_CORRELATION_PREFIX))
                    {
                        self.bot_shell
                            .noop_sessions
                            .insert(event.session_id.clone());
                    }
                    continue;
                }
                TimelinePayload::AgentMessage(_) => {}
                _ => continue,
            }
            let TimelinePayload::AgentMessage(msg) = &event.item.payload else {
                continue;
            };
            if !msg.is_final {
                continue;
            }
            let Some(preview_text) = vibex_core::sanitize_bot_preview_text(&msg.text) else {
                // Silent `[[QUIET]]` or empty replies must not trigger unread
                // badges or overwrite Bot/topic previews.
                continue;
            };
            // Only Bot 1:1 direct topic sessions (main + parallel sub-topics)
            // trigger direct Bot unread counts; group room threads emit
            // `BotEvent::RoomReplyCompleted` instead.
            let Some(bot_id) = self
                .bot_shell
                .bot_id_for_direct_topic_session(&event.session_id)
            else {
                continue;
            };
            let key = event.session_id.as_str().to_string();
            let watermark = self
                .bot_shell
                .bot_unread_watermarks
                .get(&key)
                .copied()
                .unwrap_or(0);
            if event.sequence <= watermark {
                continue;
            }
            self.bot_shell
                .bot_unread_watermarks
                .insert(key, event.sequence);

            if self.bot_shell.noop_sessions.remove(&event.session_id) {
                continue;
            }

            let viewing_topic = self.is_bot_stage_open()
                && self.bot_shell.space_target.as_ref()
                    == Some(&BotSpaceTarget::Bot(bot_id.clone()))
                && self.bot_shell.active_session_id_for_bot(&bot_id).as_ref()
                    == Some(&event.session_id);
            if !viewing_topic {
                self.bot_shell
                    .record_topic_unread(&bot_id, &event.session_id);
                changed = true;
            }
            if let Some(topics) = self.bot_shell.home_sessions_by_bot.get_mut(&bot_id)
                && let Some(topic) = topics.iter_mut().find(|t| t.session_id == event.session_id)
            {
                topic.preview = Some(preview_text.clone());
                if event.item.timestamp_ms > 0 {
                    topic.updated_at_ms = topic.updated_at_ms.max(event.item.timestamp_ms);
                }
            }
            if event.item.timestamp_ms > 0 {
                self.bot_shell
                    .bot_last_activity_ms
                    .insert(bot_id.clone(), event.item.timestamp_ms);
            }
            self.bot_shell.bot_previews.insert(bot_id, preview_text);
        }
        changed
    }

    /// Returns the Bot owning `session_id` if it is a Bot home/thread/routine
    /// session.
    pub(super) fn bot_for_session(&self, session_id: &VibexSessionId) -> Option<&BotRecord> {
        self.bot_shell.bot_for_session(session_id)
    }

    /// Synchronously records a newly created or switched Bot home session so
    /// an immediate `select_session` stays in Bot mode even before the async
    /// `refresh_bots_snapshot` round-trip returns.
    pub(super) fn register_bot_home_session(
        &mut self,
        bot_id: &BotId,
        session_id: &VibexSessionId,
    ) {
        self.bot_shell
            .session_to_bot
            .insert(session_id.clone(), bot_id.clone());
        if let Some(bot) = self.bot_shell.bots.iter_mut().find(|b| &b.id == bot_id) {
            bot.home_session_id = Some(session_id.clone());
        }
        if let Some(status) = self
            .bot_shell
            .statuses
            .iter_mut()
            .find(|s| &s.bot.id == bot_id)
        {
            status.bot.home_session_id = Some(session_id.clone());
        }
    }

    /// Returns `true` when `root_path` points to an isolated Bot home directory
    /// (`<vibex-home>/bots/<slug>/home`).
    pub(super) fn is_bot_home_root_path(&self, root_path: &str) -> bool {
        vibex_core::is_bot_home_root_path(
            root_path,
            self.config.as_ref().map(|config| config.home_dir.as_path()),
        )
    }

    /// Returns `true` when `workspace` is any Bot's isolated home workspace
    /// (active, archived, or not yet synced from the Bot snapshot).
    pub(super) fn is_bot_home_workspace_record(&self, workspace: &WorkspaceRecord) -> bool {
        self.bot_shell
            .bot_home_workspace_ids
            .contains(&workspace.id)
            || self.is_bot_home_root_path(&workspace.root_path)
    }

    /// Returns `true` when `workspace_id` refers to any Bot's isolated home
    /// workspace.
    pub(super) fn is_bot_home_workspace_id(&self, workspace_id: &WorkspaceId) -> bool {
        if self.bot_shell.bot_home_workspace_ids.contains(workspace_id) {
            return true;
        }
        self.workspaces
            .iter()
            .find(|(_, ws)| &ws.id == workspace_id)
            .is_some_and(|(_, ws)| self.is_bot_home_root_path(&ws.root_path))
    }

    /// Returns `true` when `session` belongs to a Bot (directly, via a Bot
    /// home workspace id, or via an isolated Bot home `workspace_root`).
    pub(super) fn is_bot_session_record(&self, session: &AgentSession) -> bool {
        self.bot_for_session(&session.id).is_some()
            || self.bot_shell.session_to_bot.contains_key(&session.id)
            || self.is_bot_home_workspace_id(&session.workspace_id)
            || self.is_bot_home_root_path(&session.workspace_root)
    }

    /// Resolves a clean user-facing display title for `session`, stripping the
    /// legacy `"{bot_name} Home"` suffix for Bot sessions across all desktop
    /// surfaces (tray panel, search, drafts, settings, plugins).
    pub(super) fn display_session_title(&self, session: &AgentSession) -> String {
        if let Some(bot) = self.bot_for_session(&session.id) {
            let is_home = bot.home_session_id.as_ref() == Some(&session.id)
                || self
                    .bot_shell
                    .home_sessions_by_bot
                    .get(&bot.id)
                    .and_then(|topics| topics.iter().find(|t| t.session_id == session.id))
                    .is_some_and(|t| t.is_home);
            return vibex_core::resolve_bot_session_display_title(
                &session.title,
                &bot.name,
                is_home,
            );
        }
        if self.is_bot_session_record(session) {
            return vibex_core::resolve_bot_session_display_title(&session.title, "", true);
        }
        session.title.clone()
    }

    /// Returns workspaces and sessions with all Bot isolated `home` workspaces
    /// and Bot home sessions removed, for project lists, sidebar projections,
    /// and project pickers.
    pub(super) fn sidebar_visible_workspaces_and_sessions(
        &self,
    ) -> (Vec<(ProjectRecord, WorkspaceRecord)>, Vec<AgentSession>) {
        let workspaces = self
            .workspaces
            .iter()
            .filter(|(_, workspace)| !self.is_bot_home_workspace_record(workspace))
            .cloned()
            .collect();
        let sessions = self
            .sessions
            .iter()
            .filter(|session| !self.is_bot_session_record(session))
            .cloned()
            .collect();
        (workspaces, sessions)
    }

    /// Returns `true` when `session_id` belongs to a Bot (directly or via a
    /// Bot home workspace).
    pub(super) fn is_bot_session(&self, session_id: &VibexSessionId) -> bool {
        if self.bot_for_session(session_id).is_some()
            || self.bot_shell.session_to_bot.contains_key(session_id)
        {
            return true;
        }
        self.registered_session(session_id.as_str())
            .is_some_and(|s| self.is_bot_session_record(s))
    }

    /// Returns `true` when a permission request/resolution on `session_id` can
    /// surface on a Bot's `needs_you` list (Bot home/direct topic, delegated
    /// worker, or Bot managed session).
    pub(super) fn is_bot_permission_session(&self, session_id: &VibexSessionId) -> bool {
        if self.is_bot_session(session_id) {
            return true;
        }
        self.bot_shell.statuses.iter().any(|status| {
            status
                .active_workers
                .iter()
                .any(|worker| worker.child_session_id.as_ref() == Some(session_id))
                || status
                    .managed_sessions
                    .iter()
                    .any(|managed| &managed.session_id == session_id)
        })
    }

    pub(super) fn bot_host_is_offline(&self) -> bool {
        if let Some(client) = self.remote_client.as_ref() {
            return matches!(
                client.backend.connection_state().state,
                RemoteConnectionState::Offline
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            );
        }
        self.local_attached.as_ref().is_some_and(|attached| {
            matches!(
                attached.backend.connection_state().state,
                RemoteConnectionState::Offline
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            )
        })
    }

    pub(super) fn refresh_bot_detail(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let requested_id = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bot_api = backend.bot();
            let (
                memory,
                sessions,
                home_sessions,
                routines,
                suggestions,
                today_digest,
                peer_instances,
                remote_grants,
                remote_delegations,
                peer_inbound_collaborations,
                peer_link_overrides,
            ) = tokio::join!(
                bot_api.memory_snapshot(bot_id.clone()),
                bot_api.list_bot_sessions(bot_id.clone()),
                bot_api.list_home_sessions(bot_id.clone()),
                bot_api.list_bot_routines(bot_id.clone()),
                bot_api.list_suggestions(bot_id.clone()),
                bot_api.get_today_digest(Some(bot_id.clone()), Some(24)),
                bot_api.list_peer_instances(),
                bot_api.list_remote_grants(bot_id.clone()),
                bot_api.list_remote_delegations(Some(bot_id.clone()), true),
                bot_api.list_peer_inbound_collaborations(bot_id.clone(), true),
                bot_api.list_bot_peer_link_overrides(bot_id),
            );
            let routines = routines.unwrap_or_default();
            let mgmt_api = backend.management();
            let mut routine_runs = HashMap::new();
            for routine in &routines {
                if let Ok(runs) = mgmt_api
                    .scheduled_task_runs(vibex_core::ScheduledTaskRunListRequest {
                        task_id: Some(routine.id.clone()),
                        session_id: None,
                        status: None,
                        limit: Some(1),
                    })
                    .await
                    && let Some(latest) = runs.into_iter().next()
                {
                    routine_runs.insert(routine.id.clone(), latest);
                }
            }
            let peer_instances = peer_instances.unwrap_or_default();
            let mut remote_peer_bots = HashMap::new();
            let mut remote_peer_workspaces = HashMap::new();
            for peer in &peer_instances {
                if peer.online {
                    let (bots, workspaces) = tokio::join!(
                        bot_api.list_remote_discoverable_peer_bots(peer.instance_id.clone()),
                        bot_api.list_peer_workspaces(peer.instance_id.clone()),
                    );
                    if let Ok(bots) = bots {
                        remote_peer_bots.insert(peer.instance_id.clone(), bots);
                    }
                    if let Ok(workspaces) = workspaces {
                        remote_peer_workspaces.insert(peer.instance_id.clone(), workspaces);
                    }
                }
            }
            (
                memory.ok(),
                sessions.unwrap_or_default(),
                home_sessions.unwrap_or_default(),
                routines,
                routine_runs,
                suggestions.unwrap_or_default(),
                today_digest.ok(),
                peer_instances,
                remote_grants.unwrap_or_default(),
                remote_delegations.unwrap_or_default(),
                peer_inbound_collaborations.unwrap_or_default(),
                peer_link_overrides.unwrap_or_default(),
                remote_peer_bots,
                remote_peer_workspaces,
            )
        });
        self.bot_shell.detail_task = Some(cx.spawn(async move |this, cx| {
            let Ok((
                memory,
                sessions,
                home_sessions,
                routines,
                routine_runs,
                suggestions,
                today_digest,
                peer_instances,
                remote_grants,
                remote_delegations,
                peer_inbound_collaborations,
                peer_link_overrides,
                remote_peer_bots,
                remote_peer_workspaces,
            )) = runner.await
            else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for link in &sessions {
                    this.bot_shell
                        .session_to_bot
                        .insert(link.session_id.clone(), link.bot_id.clone());
                }
                for summary in &home_sessions {
                    this.bot_shell
                        .session_to_bot
                        .insert(summary.session_id.clone(), summary.bot_id.clone());
                }
                this.bot_shell
                    .home_sessions_by_bot
                    .insert(requested_id.clone(), home_sessions.clone());
                this.bot_shell.recompute_unread_bot_count(&requested_id);
                this.bot_shell.peer_instances = peer_instances;
                this.bot_shell.remote_peer_bots = remote_peer_bots;
                this.bot_shell.remote_peer_workspaces = remote_peer_workspaces;
                if this.bot_shell.selected_bot_id.as_ref() == Some(&requested_id) {
                    this.bot_shell.selected_memory = memory;
                    this.bot_shell.linked_sessions = sessions;
                    this.bot_shell.selected_home_sessions = home_sessions;
                    this.bot_shell.selected_routines = routines;
                    this.bot_shell.selected_routine_runs = routine_runs;
                    this.bot_shell.selected_suggestions = suggestions;
                    this.bot_shell.selected_today_digest = today_digest;
                    this.bot_shell.selected_remote_grants = remote_grants;
                    this.bot_shell.selected_remote_delegations = remote_delegations;
                    this.bot_shell.selected_peer_inbound_collaborations =
                        peer_inbound_collaborations;
                    this.bot_shell.selected_peer_link_overrides = peer_link_overrides;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn refresh_peer_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bot_api = backend.bot();
            let (peer_instances, inbound_peer_links) = tokio::join!(
                bot_api.list_peer_instances(),
                bot_api.list_inbound_peer_links(),
            );
            let peer_instances = peer_instances.unwrap_or_default();
            let inbound_peer_links = inbound_peer_links.unwrap_or_default();
            let mut remote_peer_bots = HashMap::new();
            let mut remote_peer_workspaces = HashMap::new();
            for peer in &peer_instances {
                if peer.online {
                    let (bots, workspaces) = tokio::join!(
                        bot_api.list_remote_discoverable_peer_bots(peer.instance_id.clone()),
                        bot_api.list_peer_workspaces(peer.instance_id.clone()),
                    );
                    if let Ok(bots) = bots {
                        remote_peer_bots.insert(peer.instance_id.clone(), bots);
                    }
                    if let Ok(workspaces) = workspaces {
                        remote_peer_workspaces.insert(peer.instance_id.clone(), workspaces);
                    }
                }
            }
            (
                peer_instances,
                inbound_peer_links,
                remote_peer_bots,
                remote_peer_workspaces,
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok((peer_instances, inbound_peer_links, remote_peer_bots, remote_peer_workspaces)) =
                runner.await
            else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.peer_instances = peer_instances;
                this.bot_shell.inbound_peer_links = inbound_peer_links;
                this.bot_shell.remote_peer_bots = remote_peer_bots;
                this.bot_shell.remote_peer_workspaces = remote_peer_workspaces;
                cx.notify();
            });
        })
        .detach();
        self.refresh_cloud_assistant_catalog(cx);
    }

    pub(super) fn refresh_cloud_assistant_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bot_api = backend.bot();
            let (connectors, accounts, handoffs, grants) = tokio::join!(
                bot_api.list_cloud_assistant_connectors(),
                bot_api.list_cloud_assistant_accounts(),
                bot_api.list_cloud_assistant_handoffs(None, false),
                bot_api.list_cloud_assistant_handoff_grants(None),
            );
            let accounts = accounts.unwrap_or_default();
            let mut conversations = HashMap::new();
            for acc in &accounts {
                if acc.capabilities.list_conversations
                    && let Ok(list) = bot_api
                        .list_cloud_assistant_conversations(acc.account_id.clone())
                        .await
                {
                    conversations.insert(acc.account_id.clone(), list);
                }
            }
            (
                connectors.unwrap_or_default(),
                accounts,
                conversations,
                handoffs.unwrap_or_default(),
                grants.unwrap_or_default(),
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok((connectors, accounts, conversations, handoffs, grants)) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let accounts_for_mgmt = accounts.clone();
                let mut needs_bots_refresh = false;
                for acc in &accounts {
                    if let Some(convs) = conversations.get(&acc.account_id) {
                        let existing = this.bot_shell.home_sessions_by_bot.get(&acc.bot_id);
                        let mismatch = convs.iter().any(|conv| {
                            let Some(sid) = conv.session_id.as_ref() else {
                                return true;
                            };
                            match existing
                                .and_then(|list| list.iter().find(|t| &t.session_id == sid))
                            {
                                None => true,
                                Some(topic) => {
                                    !conv.title.trim().is_empty() && topic.title != conv.title
                                }
                            }
                        });
                        if mismatch {
                            needs_bots_refresh = true;
                        }
                    }
                }
                this.bot_shell.cloud_assistant_connectors = connectors;
                this.bot_shell.cloud_assistant_accounts = accounts;
                this.bot_shell.cloud_assistant_conversations = conversations;
                this.bot_shell.cloud_assistant_handoffs = handoffs;
                this.bot_shell.cloud_assistant_grants = grants;
                this.management_view.update(cx, |mgmt, cx| {
                    mgmt.set_cloud_assistant_accounts(accounts_for_mgmt, cx);
                });
                if needs_bots_refresh {
                    this.schedule_bot_event_refresh(true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_peer_direct_messages(
        &mut self,
        instance_id: String,
        remote_bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let req_iid = instance_id.clone();
        let req_bid = remote_bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .list_peer_direct_messages(instance_id, remote_bot_id)
                .await
        });
        self.bot_shell.peer_direct_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(messages)) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.bot_shell
                    .peer_direct_messages_cache
                    .insert((req_iid.clone(), req_bid.clone()), messages.clone());
                let still_target = matches!(
                    this.bot_shell.space_target.as_ref(),
                    Some(BotSpaceTarget::PeerBot { instance_id, bot_id })
                        if instance_id == &req_iid && bot_id == &req_bid
                );
                let popped_out = this.session_popouts.has_bot_peer(&req_iid, &req_bid);
                if still_target {
                    this.bot_shell.peer_direct_messages = messages;
                    cx.notify();
                } else if popped_out {
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn refresh_bot_home_sessions(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let requested_id = bot_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().list_home_sessions(bot_id).await },
            );
        self.bot_shell.home_sessions_refresh_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(home_sessions)) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for summary in &home_sessions {
                    this.bot_shell
                        .session_to_bot
                        .insert(summary.session_id.clone(), summary.bot_id.clone());
                }
                this.bot_shell
                    .home_sessions_by_bot
                    .insert(requested_id.clone(), home_sessions.clone());
                this.bot_shell.recompute_unread_bot_count(&requested_id);
                if this.bot_shell.selected_bot_id.as_ref() == Some(&requested_id) {
                    this.bot_shell.selected_home_sessions = home_sessions;
                    cx.notify();
                }
            });
        }));
    }

    /// Whether a sidebar workspace should be hidden because it is a Bot home
    /// workspace or a Bot-created worktree while `hide_bot_created_worktrees`
    /// is enabled.
    pub(super) fn should_hide_sidebar_workspace(&self, workspace_id: &WorkspaceId) -> bool {
        if self.is_bot_home_workspace_id(workspace_id) {
            return true;
        }
        let hide_worktrees = self
            .ui_state
            .sidebar
            .organization
            .hides_bot_created_worktrees();
        should_hide_bot_worktree(
            workspace_id,
            &self.bot_shell.bot_owned_workspace_ids,
            hide_worktrees,
        )
    }

    /// Routes messages targeting a Bot session through `BotBackend::send_bot_message`.
    /// Returns `true` when handled.
    pub(super) fn try_dispatch_bot_composer_message(
        &mut self,
        session_id: &VibexSessionId,
        text_msg: &str,
        attachments: &[MessageAttachment],
        desired_runtime: Option<SessionRuntimeSelection>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bot_id) = self.bot_for_session(session_id).map(|b| b.id.clone()) else {
            return false;
        };
        let Some(backend) = self.backend.clone() else {
            return false;
        };

        self.bot_shell.clear_fresh_chat_undo_target(&bot_id);

        let scope_key = self
            .bot_shell
            .direct_scope_key_for_bot(&bot_id, Some(session_id));
        let persisted_user_count_before = self.count_persisted_user_messages(session_id);
        let submitted_text = text_msg.to_string();
        let submitted_attachments = attachments.to_vec();

        let request = SendBotMessageRequest {
            bot_id: bot_id.clone(),
            session_id: Some(session_id.clone()),
            text: submitted_text.clone(),
            attachments: submitted_attachments.clone(),
            sender_label: Some("Owner (Desktop)".to_string()),
            desired_runtime,
        };
        self.bot_shell
            .sending_session_ids
            .insert(session_id.clone());
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or_default();
        self.bot_shell
            .bot_last_activity_ms
            .insert(bot_id.clone(), now_ms);
        self.bot_shell.action_error = None;
        cx.notify();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().send_bot_message(request).await },
            );
        let task_bot_id = bot_id.clone();
        let task_sid = session_id.clone();
        let map_sid = session_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.sending_session_ids.remove(&task_sid);
                this.bot_shell.session_send_tasks.remove(&task_sid);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.set_direct_context_reset_pending(
                            &task_bot_id,
                            &task_sid,
                            None,
                        );
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(task_bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        let msg = format_bot_backend_error(&err);
                        this.agent_error = Some(msg.clone());
                        this.bot_shell.set_action_error(msg);
                        if this.count_persisted_user_messages(&task_sid)
                            <= persisted_user_count_before
                        {
                            this.restore_unsent_bot_draft_if_inactive(
                                &scope_key,
                                &submitted_text,
                                &submitted_attachments,
                            );
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        this.agent_error = Some(msg.clone());
                        this.bot_shell.set_action_error(msg);
                        if this.count_persisted_user_messages(&task_sid)
                            <= persisted_user_count_before
                        {
                            this.restore_unsent_bot_draft_if_inactive(
                                &scope_key,
                                &submitted_text,
                                &submitted_attachments,
                            );
                        }
                        cx.notify();
                    }
                }
                this.maybe_drain_bot_composer_queue(cx);
            });
        });
        self.bot_shell.session_send_tasks.insert(map_sid, task);
        true
    }

    pub(super) fn build_inline_offer_cards(&self, bot: &BotRecord) -> Vec<BotOfferCard> {
        self.bot_shell
            .statuses
            .iter()
            .find(|status| status.bot.id == bot.id)
            .map(|status| {
                status
                    .pending_offers
                    .iter()
                    .filter(|card| {
                        !card.accepted
                            && !card.dismissed
                            && !bot.accepted_offers.contains(&card.offer_id)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn delete_idle_bots_from_ui(&mut self, bot_ids: Vec<BotId>, cx: &mut Context<Self>) {
        if bot_ids.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let purge_ids = bot_ids.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            for bot_id in bot_ids {
                let _ = backend.bot().delete_bot(bot_id).await;
            }
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                for bot_id in &purge_ids {
                    this.bot_shell.purge_deleted_bot(bot_id);
                }
                this.bot_shell.nsh_idle_review_open = false;
                this.bot_shell.invalidate_in_flight_snapshot_sync();
                this.refresh_bots_snapshot(cx);
                this.load_agent_overview(cx);
                cx.notify();
            });
        }));
    }

    /// Opens a Bot by id directly inside the NSH Bots tab (used by `@Bot`
    /// inline token activations).
    pub(super) fn select_bot_by_id(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        if !self.ui_state.bot_sidebar.enabled {
            return;
        }
        if !self.is_bot_stage_open() {
            self.enter_bot_mode(cx);
        }
        self.bot_shell.nsh_subview = None;
        self.bot_shell.nsh_file_preview = None;
        self.select_bot_space_bot(bot_id, cx);
    }

    pub(super) fn pause_all_bots_from_ui(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let all_paused = !self.bot_shell.bots.is_empty()
            && self
                .bot_shell
                .bots
                .iter()
                .filter(|b| b.archived_at_ms.is_none())
                .all(|b| b.paused);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if all_paused {
                backend.bot().resume_all_bots().await
            } else {
                backend.bot().pause_all_bots().await
            }
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
            });
        }));
    }

    pub(super) fn start_fresh_bot_chat_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.bot_shell.home_session_tasks.contains_key(&bot_id) {
            return;
        }
        let previous_home_session_id = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .and_then(|b| b.home_session_id.clone());
        let target_bot_id = bot_id.clone();
        let task_bot_id = bot_id.clone();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().start_fresh_home_chat(bot_id).await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.home_session_tasks.remove(&target_bot_id);
                match result {
                    Ok(Ok(session)) => {
                        this.bot_shell.record_fresh_chat_undo_target(
                            &target_bot_id,
                            previous_home_session_id,
                            &session.id,
                        );
                        let viewing_target_bot = this.is_bot_stage_open()
                            && this.bot_shell.space_target.as_ref()
                                == Some(&BotSpaceTarget::Bot(target_bot_id.clone()));
                        if viewing_target_bot && let Some(host) = this.bot_shell.nsh_host.as_ref() {
                            host.bridge.clear_active_bubble_selection();
                        }
                        this.bot_shell
                            .bot_home_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.bot_shell
                            .bot_owned_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.register_bot_home_session(&target_bot_id, &session.id);
                        this.bot_shell
                            .selected_session_by_bot
                            .insert(target_bot_id.clone(), session.id.clone());
                        this.bot_shell.register_direct_topic_summary(
                            &target_bot_id,
                            &session,
                            true,
                        );
                        this.bot_shell.bot_previews.remove(&target_bot_id);
                        if let Some(existing) =
                            this.sessions.iter_mut().find(|s| s.id == session.id)
                        {
                            *existing = session.clone();
                        } else {
                            this.sessions.insert(0, session.clone());
                        }
                        if viewing_target_bot {
                            this.select_session(session.id, cx);
                        }
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&target_bot_id) {
                            this.refresh_bot_detail(target_bot_id, cx);
                        }
                        this.load_agent_overview(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        });
        self.bot_shell.home_session_tasks.insert(task_bot_id, task);
    }

    pub(super) fn switch_bot_home_session_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.bot_shell.home_session_tasks.contains_key(&bot_id) {
            return;
        }
        let already_active = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .and_then(|b| b.home_session_id.as_ref())
            == Some(&session_id);
        if already_active && self.view_session_id.as_ref() == Some(&session_id) {
            if self.bot_shell.clear_fresh_chat_undo_target(&bot_id) {
                cx.notify();
            }
            return;
        }
        let target_bot_id = bot_id.clone();
        let task_bot_id = bot_id.clone();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().switch_home_session(bot_id, session_id).await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.home_session_tasks.remove(&target_bot_id);
                match result {
                    Ok(Ok(session)) => {
                        this.bot_shell.clear_fresh_chat_undo_target(&target_bot_id);
                        let viewing_target_bot = this.is_bot_stage_open()
                            && this.bot_shell.space_target.as_ref()
                                == Some(&BotSpaceTarget::Bot(target_bot_id.clone()));
                        if viewing_target_bot && let Some(host) = this.bot_shell.nsh_host.as_ref() {
                            host.bridge.clear_active_bubble_selection();
                        }
                        this.bot_shell
                            .bot_home_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.bot_shell
                            .bot_owned_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.register_bot_home_session(&target_bot_id, &session.id);
                        this.bot_shell
                            .selected_session_by_bot
                            .insert(target_bot_id.clone(), session.id.clone());
                        this.bot_shell.register_direct_topic_summary(
                            &target_bot_id,
                            &session,
                            true,
                        );
                        if let Some(preview) = this
                            .bot_shell
                            .selected_home_sessions
                            .iter()
                            .find(|s| s.bot_id == target_bot_id && s.session_id == session.id)
                            .and_then(|s| s.preview.clone())
                            .filter(|p| !p.trim().is_empty())
                        {
                            this.bot_shell
                                .bot_previews
                                .insert(target_bot_id.clone(), preview);
                        } else {
                            this.bot_shell.bot_previews.remove(&target_bot_id);
                        }
                        if let Some(existing) =
                            this.sessions.iter_mut().find(|s| s.id == session.id)
                        {
                            *existing = session.clone();
                        } else {
                            this.sessions.insert(0, session.clone());
                        }
                        if viewing_target_bot {
                            this.select_session(session.id, cx);
                        }
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&target_bot_id) {
                            this.refresh_bot_detail(target_bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        });
        self.bot_shell.home_session_tasks.insert(task_bot_id, task);
    }

    pub(super) fn create_direct_topic_from_ui(
        &mut self,
        bot_id: BotId,
        title: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.bot_shell.home_session_tasks.contains_key(&bot_id) {
            return;
        }
        let target_bot_id = bot_id.clone();
        let task_bot_id = bot_id.clone();
        let saved_by_agent = self.ui_state.composer.runtime_selections_by_agent.clone();
        let catalog = self.runtime_catalog.as_deref().cloned();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let session = backend.bot().create_direct_topic(bot_id, title).await?;
            let mut patched_state: Option<AgentSessionRuntimeSelectionState> = None;
            if let Ok(state) = backend.agent().runtime_selection(session.id.clone()).await
                && let Some(patched) = merge_saved_agent_defaults_for_topic(
                    &state.desired,
                    &saved_by_agent,
                    catalog.as_ref(),
                )
                && let Ok(updated) = backend
                    .agent()
                    .set_desired_runtime(MutationRequest::new(
                        SetDesiredAgentSessionRuntimeRequest {
                            session_id: session.id.clone(),
                            idempotency_key: format!(
                                "bot-direct-topic-default-{}",
                                session.id.as_str()
                            ),
                            expected_revision: state.session_revision,
                            expected_selection_revision: state.selection_revision,
                            desired: patched,
                            interaction: RuntimeSelectionInteraction::Seamless,
                        },
                    ))
                    .await
            {
                patched_state = Some(updated);
            }
            Ok::<_, vibex_backend::BackendError>((session, patched_state))
        });
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.home_session_tasks.remove(&target_bot_id);
                match result {
                    Ok(Ok((session, patched_state))) => {
                        this.bot_shell
                            .bot_home_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.bot_shell
                            .bot_owned_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.bot_shell.register_direct_topic_summary(
                            &target_bot_id,
                            &session,
                            false,
                        );
                        if let Some(updated_state) = patched_state {
                            this.optimistic_runtime_selections.insert(
                                session.id.as_str().to_string(),
                                updated_state.desired.clone(),
                            );
                            this.apply_runtime_selection_state(&session.id, updated_state, cx);
                        }
                        if let Some(existing) =
                            this.sessions.iter_mut().find(|s| s.id == session.id)
                        {
                            *existing = session.clone();
                        } else {
                            this.sessions.insert(0, session.clone());
                        }
                        this.select_bot_space_topic(target_bot_id.clone(), session.id, cx);
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(target_bot_id, cx);
                        this.load_agent_overview(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        });
        self.bot_shell.home_session_tasks.insert(task_bot_id, task);
    }

    pub(super) fn rename_direct_topic_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = title.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let target_bot_id = bot_id.clone();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .rename_direct_topic(bot_id, session_id, trimmed)
                .await
        });
        self.bot_shell.topic_mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(session)) => {
                        this.upsert_session_snapshot(session.clone());
                        if let Some(topics) =
                            this.bot_shell.home_sessions_by_bot.get_mut(&target_bot_id)
                            && let Some(t) = topics.iter_mut().find(|t| t.session_id == session.id)
                        {
                            t.title = session.title.clone();
                            t.updated_at_ms = session.updated_at_ms;
                        }
                        if let Some(t) = this
                            .bot_shell
                            .selected_home_sessions
                            .iter_mut()
                            .find(|t| t.session_id == session.id)
                        {
                            t.title = session.title.clone();
                            t.updated_at_ms = session.updated_at_ms;
                        }
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&target_bot_id) {
                            this.refresh_bot_detail(target_bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn archive_direct_topic_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        archived: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let target_bot_id = bot_id.clone();
        let target_sid = session_id.clone();
        self.bot_shell.action_error = None;

        // Apply the archive/restore transition optimistically so the sidebar
        // moves the topic immediately without waiting for a full refresh pass
        // or racing live session snapshots.
        let optimistic_ts = archived.then(vibex_core::unix_timestamp_ms);
        if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == target_sid) {
            existing.archived_at_ms = optimistic_ts;
        }
        if let Some(topics) = self.bot_shell.home_sessions_by_bot.get_mut(&target_bot_id)
            && let Some(t) = topics.iter_mut().find(|t| t.session_id == target_sid)
        {
            t.archived_at_ms = optimistic_ts;
        }
        if let Some(t) = self
            .bot_shell
            .selected_home_sessions
            .iter_mut()
            .find(|t| t.session_id == target_sid)
        {
            t.archived_at_ms = optimistic_ts;
        }
        if archived {
            for convs in self.bot_shell.cloud_assistant_conversations.values_mut() {
                convs.retain(|c| c.session_id.as_ref() != Some(&target_sid));
            }
            let scope_key = self
                .bot_shell
                .direct_scope_key_for_bot(&target_bot_id, Some(&target_sid));
            self.bot_shell.composer_queue.remove(&scope_key);
            self.bot_shell.composer_queue_paused.remove(&scope_key);
            self.bot_shell.clear_queue_steer_for_scope(&scope_key);
            self.bot_shell.selected_btw_by_session.remove(&target_sid);
            self.bot_shell.btw_tasks.remove(&target_sid);
            self.bot_shell
                .mark_topic_session_read(&target_bot_id, &target_sid);
            if self.bot_shell.selected_session_by_bot.get(&target_bot_id) == Some(&target_sid) {
                self.bot_shell
                    .selected_session_by_bot
                    .remove(&target_bot_id);
                let viewing_target_bot = self.is_bot_stage_open()
                    && self.bot_shell.space_target.as_ref()
                        == Some(&BotSpaceTarget::Bot(target_bot_id.clone()));
                if viewing_target_bot {
                    if let Some(host) = self.bot_shell.nsh_host.as_ref() {
                        host.bridge.clear_active_bubble_selection();
                    }
                    if let Some(home_sid) = self
                        .bot_shell
                        .bots
                        .iter()
                        .find(|b| b.id == target_bot_id)
                        .and_then(|b| b.home_session_id.clone())
                    {
                        self.bot_shell
                            .mark_topic_session_read(&target_bot_id, &home_sid);
                        self.select_session(home_sid, cx);
                    }
                }
            }
        }
        self.notify_sidebar_surface(cx);
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .archive_direct_topic(bot_id, session_id, archived)
                .await
        });
        self.bot_shell.topic_mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(session)) => {
                        if let Some(existing) =
                            this.sessions.iter_mut().find(|s| s.id == session.id)
                        {
                            existing.archived_at_ms = session.archived_at_ms;
                            existing.updated_at_ms = session.updated_at_ms;
                        }
                        if let Some(topics) =
                            this.bot_shell.home_sessions_by_bot.get_mut(&target_bot_id)
                            && let Some(t) = topics.iter_mut().find(|t| t.session_id == session.id)
                        {
                            t.archived_at_ms = session.archived_at_ms;
                            t.updated_at_ms = session.updated_at_ms;
                        }
                        if let Some(t) = this
                            .bot_shell
                            .selected_home_sessions
                            .iter_mut()
                            .find(|t| t.session_id == session.id)
                        {
                            t.archived_at_ms = session.archived_at_ms;
                            t.updated_at_ms = session.updated_at_ms;
                        }
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        let is_cloud_bot = this
                            .bot_shell
                            .cloud_assistant_accounts
                            .iter()
                            .any(|a| a.bot_id == target_bot_id);
                        if is_cloud_bot {
                            this.refresh_cloud_assistant_catalog(cx);
                        }
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&target_bot_id) {
                            this.refresh_bot_detail(target_bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        let is_cloud_bot = this
                            .bot_shell
                            .cloud_assistant_accounts
                            .iter()
                            .any(|a| a.bot_id == target_bot_id);
                        if is_cloud_bot {
                            this.refresh_cloud_assistant_catalog(cx);
                        }
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        let is_cloud_bot = this
                            .bot_shell
                            .cloud_assistant_accounts
                            .iter()
                            .any(|a| a.bot_id == target_bot_id);
                        if is_cloud_bot {
                            this.refresh_cloud_assistant_catalog(cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn delete_direct_topic_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let target_bot_id = bot_id.clone();
        let target_sid = session_id.clone();
        self.bot_shell.action_error = None;

        // Optimistically detach the deleted topic and switch back to the Bot's
        // home topic before the backend broadcasts `SessionsRemoved`, keeping
        // the user firmly in Bots mode with zero blank-timeline flash.
        self.sessions.retain(|s| s.id != target_sid);
        if let Some(topics) = self.bot_shell.home_sessions_by_bot.get_mut(&target_bot_id) {
            topics.retain(|t| t.session_id != target_sid);
        }
        self.bot_shell
            .selected_home_sessions
            .retain(|t| t.session_id != target_sid);
        let scope_key = self
            .bot_shell
            .direct_scope_key_for_bot(&target_bot_id, Some(&target_sid));
        self.bot_shell.composer_queue.remove(&scope_key);
        self.bot_shell.composer_queue_paused.remove(&scope_key);
        self.bot_shell.clear_queue_steer_for_scope(&scope_key);
        self.bot_shell.selected_btw_by_session.remove(&target_sid);
        self.bot_shell.btw_tasks.remove(&target_sid);
        self.bot_shell
            .mark_topic_session_read(&target_bot_id, &target_sid);
        let was_selected_for_bot =
            self.bot_shell.selected_session_by_bot.get(&target_bot_id) == Some(&target_sid);
        let was_selected_globally = self.selected_session_id.as_ref() == Some(&target_sid);
        if was_selected_for_bot {
            self.bot_shell
                .selected_session_by_bot
                .remove(&target_bot_id);
        }
        if was_selected_for_bot || was_selected_globally {
            let viewing_target_bot = self.is_bot_stage_open()
                && self.bot_shell.space_target.as_ref()
                    == Some(&BotSpaceTarget::Bot(target_bot_id.clone()));
            if viewing_target_bot {
                if let Some(host) = self.bot_shell.nsh_host.as_ref() {
                    host.bridge.clear_active_bubble_selection();
                }
                if let Some(home_sid) = self
                    .bot_shell
                    .bots
                    .iter()
                    .find(|b| b.id == target_bot_id)
                    .and_then(|b| b.home_session_id.clone())
                {
                    self.bot_shell
                        .mark_topic_session_read(&target_bot_id, &home_sid);
                    self.select_session(home_sid, cx);
                }
            }
        }
        self.notify_sidebar_surface(cx);
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().delete_direct_topic(bot_id, session_id).await
        });
        self.bot_shell.topic_mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&target_bot_id) {
                            this.refresh_bot_detail(target_bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn request_direct_context_reset_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let session_busy = self.bot_shell.sending_session_ids.contains(&session_id)
            || self
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .is_some_and(|s| {
                    matches!(
                        s.state,
                        AgentSessionState::Initializing
                            | AgentSessionState::Running
                            | AgentSessionState::NeedsInput
                    )
                });
        if session_busy {
            self.bot_shell.action_error = Some(
                bot_text(
                    "Please use /stop to stop the current reply before resetting context.",
                    "请先使用 /stop 停止当前回复后再重置上下文。",
                    "請先使用 /stop 停止目前回覆後再重設上下文。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let target_bot_id = bot_id.clone();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .request_direct_context_reset(bot_id, session_id)
                .await
        });
        self.bot_shell.topic_mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(state)) => {
                        this.bot_shell.set_direct_context_reset_pending(
                            &state.bot_id,
                            &state.session_id,
                            state.pending_at_ms,
                        );
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bot_home_sessions(target_bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        let message = match err.code.as_str() {
                            "bot_reset_session_busy" => bot_text(
                                "Please use /stop to stop the current reply before resetting context.",
                                "请先使用 /stop 停止当前回复后再重置上下文。",
                                "請先使用 /stop 停止目前回覆後再重設上下文。",
                            )
                            .to_string(),
                            "bot_reset_direct_only" => bot_text(
                                "/reset is only available in direct Bot chats.",
                                "/reset 仅支持在 Bot 直聊中使用。",
                                "/reset 僅支援在 Bot 直聊中使用。",
                            )
                            .to_string(),
                            _ => err.message,
                        };
                        this.bot_shell.action_error = Some(message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn cancel_direct_context_reset_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let target_bot_id = bot_id.clone();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .cancel_direct_context_reset(bot_id, session_id)
                .await
        });
        self.bot_shell.topic_mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(state)) => {
                        this.bot_shell.set_direct_context_reset_pending(
                            &state.bot_id,
                            &state.session_id,
                            state.pending_at_ms,
                        );
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bot_home_sessions(target_bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        this.refresh_bot_home_sessions(target_bot_id, cx);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn fork_btw_to_topic_from_ui(
        &mut self,
        bot_id: BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.bot_shell.home_session_tasks.contains_key(&bot_id) {
            return;
        }
        let target_bot_id = bot_id.clone();
        let task_bot_id = bot_id.clone();
        let source_sid = source_session_id.clone();
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .fork_btw_to_topic(bot_id, source_session_id, question, answer)
                .await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.home_session_tasks.remove(&target_bot_id);
                match result {
                    Ok(Ok(session)) => {
                        this.bot_shell.selected_btw_by_session.remove(&source_sid);
                        this.bot_shell
                            .bot_home_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.bot_shell
                            .bot_owned_workspace_ids
                            .insert(session.workspace_id.clone());
                        this.bot_shell.register_direct_topic_summary(
                            &target_bot_id,
                            &session,
                            false,
                        );
                        if let Some(existing) =
                            this.sessions.iter_mut().find(|s| s.id == session.id)
                        {
                            *existing = session.clone();
                        } else {
                            this.sessions.insert(0, session.clone());
                        }
                        this.select_bot_space_topic(target_bot_id.clone(), session.id, cx);
                        this.bot_shell.invalidate_in_flight_snapshot_sync();
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(target_bot_id, cx);
                        this.load_agent_overview(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        });
        self.bot_shell.home_session_tasks.insert(task_bot_id, task);
    }

    pub(super) fn set_bot_paused_from_ui(
        &mut self,
        bot_id: BotId,
        paused: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if paused {
                backend.bot().pause_bot(bot_id).await
            } else {
                backend.bot().resume_bot(bot_id).await
            }
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| this.refresh_bots_snapshot(cx));
        }));
    }

    fn begin_optimistic_bot_card_action(
        &mut self,
        key: BotCardSuppressionKey,
        effect: OptimisticCardEffect,
    ) {
        let running_home_bot_ids = self.running_home_bot_ids(&self.bot_shell.statuses);
        self.bot_shell
            .begin_optimistic_card_action(key, effect, &running_home_bot_ids);
    }

    fn rollback_optimistic_bot_card_action(&mut self, key: &BotCardSuppressionKey) {
        let running_home_bot_ids = self.running_home_bot_ids(&self.bot_shell.statuses);
        self.bot_shell
            .rollback_optimistic_card_action(key, &running_home_bot_ids);
    }

    pub(super) fn dismiss_bot_item_from_ui(
        &mut self,
        bot_id: BotId,
        item_id: BotItemId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::NeedsYouItem(item_id.clone());
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::HideCard,
        );
        cx.notify();

        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().dismiss_item(item_id).await });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn resolve_bot_permission_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        request_id: String,
        response: vibex_core::PermissionResponseKind,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_request_id) = vibex_core::RequestId::parse(request_id) else {
            return;
        };
        let suppression_key =
            BotCardSuppressionKey::PermissionRequest(parsed_request_id.as_str().to_string());
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        let resolved_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or_default();
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::HideCard,
        );
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .resolve_permission(vibex_backend::MutationRequest::new(
                    vibex_core::ResolvePermissionRequest {
                        session_id: session_id.clone(),
                        request_id: parsed_request_id.clone(),
                        resolution: vibex_core::PermissionResolution {
                            request_id: parsed_request_id,
                            session_id,
                            response,
                            responder_device_id: None,
                            provider_resolution_id: None,
                            note: None,
                            resolved_at_ms,
                            responder: Some(vibex_core::ApprovalResponder::Human),
                        },
                    },
                ))
                .await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    // Stale permission rows from before a restart are already resolved in SQLite
                    // even if the previous ACP process is gone; refresh silently to clear the card.
                    Ok(Err(err)) if err.code == "acp_permission_process_missing" => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn resolve_bot_remote_approval_from_ui(
        &mut self,
        bot_id: BotId,
        local_approval_id: String,
        response: vibex_core::PermissionResponseKind,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::PermissionRequest(local_approval_id.clone());
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::HideCard,
        );
        cx.notify();

        let approval_id_for_rpc = local_approval_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .resolve_remote_approval(approval_id_for_rpc, response, None)
                .await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn accept_bot_offer_from_ui(
        &mut self,
        bot_id: BotId,
        offer_key: String,
        grant_project_id: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::Offer {
            bot_id: bot_id.clone(),
            offer_id: offer_key.clone(),
        };
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::HideCard,
        );
        cx.notify();

        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .accept_offer(bot_id, offer_key, grant_project_id)
                .await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid.clone(), cx);
                if this.bot_shell.selected_closed_items_bot_id.as_ref() == Some(&bid) {
                    this.load_bot_closed_items_from_ui(bid, cx);
                }
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn dismiss_bot_offer_from_ui(
        &mut self,
        bot_id: BotId,
        offer_key: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::Offer {
            bot_id: bot_id.clone(),
            offer_id: offer_key.clone(),
        };
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::HideCard,
        );
        cx.notify();

        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().dismiss_offer(bot_id, offer_key).await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid.clone(), cx);
                if this.bot_shell.selected_closed_items_bot_id.as_ref() == Some(&bid) {
                    this.load_bot_closed_items_from_ui(bid, cx);
                }
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn export_bot_bundle_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().export_bundle(bot_id, true).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(exported)) => {
                    let bytes =
                        base64::engine::general_purpose::STANDARD.decode(&exported.archive_base64);
                    match bytes {
                        Ok(raw) => {
                            let dest = default_bundle_export_path(&exported.file_name);
                            match write_exported_bot_bundle_atomic(&dest, &raw) {
                                Ok(()) => {
                                    this.bot_shell.export_notice = Some(bot_text_filled(
                                        "Exported to {path} ({count} secret(s) scrubbed).",
                                        "已导出至 {path}（已脱敏 {count} 处密钥）。",
                                        "已匯出至 {path}（已脫敏 {count} 處金鑰）。",
                                        &[
                                            ("path", dest.display().to_string()),
                                            ("count", exported.redacted_secret_count.to_string()),
                                        ],
                                    ));
                                }
                                Err(err) => {
                                    this.bot_shell.export_notice = Some(bot_text_filled(
                                        "Export write failed: {err}",
                                        "导出写入失败：{err}",
                                        "匯出寫入失敗：{err}",
                                        &[("err", err.to_string())],
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            this.bot_shell.export_notice = Some(bot_text_filled(
                                "Bundle decode failed: {err}",
                                "迁移包解码失败：{err}",
                                "遷移包解碼失敗：{err}",
                                &[("err", err.to_string())],
                            ));
                        }
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    this.bot_shell.export_notice = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.bot_shell.export_notice = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn resolve_bot_soul_drift_from_ui(
        &mut self,
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().resolve_soul_drift(bot_id, resolution).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    pub(super) fn toggle_bot_look_around_from_ui(
        &mut self,
        bot_id: BotId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mut config = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .map(|b| b.look_around.clone())
            .unwrap_or_default();
        config.enabled = enabled;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_bot(
                    bot_id.clone(),
                    UpdateBotRequest {
                        bot_id,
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
                        look_around: Some(config),
                    },
                )
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    pub(super) fn run_bot_dream_from_ui(
        &mut self,
        bot_id: BotId,
        apply_immediately: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .run_dream_distillation(bot_id, apply_immediately)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(report)) => {
                    this.bot_shell.selected_dream_report = Some(report);
                    if apply_immediately {
                        this.refresh_bot_detail(bid, cx);
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    this.bot_shell.action_error = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.bot_shell.action_error = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    // -------------------------------------------------------------------------
    // Sidebar Mode Switch (`Projects | Bots`) & NSH Bot Space navigation
    // -------------------------------------------------------------------------

    /// Projects eligible for Bot authorization (excludes every Bot's isolated
    /// Home workspace).
    pub(super) fn projects_for_bot_ui(&self) -> Vec<ProjectRecord> {
        let mut projects: Vec<ProjectRecord> = Vec::new();
        for (project, workspace) in &self.workspaces {
            if self.is_bot_home_workspace_record(workspace) {
                continue;
            }
            if !projects.iter().any(|p| p.id == project.id) {
                projects.push(project.clone());
            }
        }
        projects
    }

    pub(super) fn bot_host_label(&self) -> String {
        if let Some(label) = self
            .bot_shell
            .statuses
            .first()
            .map(|s| s.authority_host_label.trim())
            .filter(|s| !s.is_empty())
        {
            return label.to_string();
        }
        std::env::var("HOSTNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| bot_text("This computer", "本机", "本機").to_string())
    }

    fn render_mode_tab_unread_badge(
        count: usize,
        is_active: bool,
        theme: &gpui_component::Theme,
    ) -> Option<gpui::Div> {
        (count > 0).then(|| {
            let is_dark = theme.is_dark();
            let count_label = if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            };
            let pill_bg = theme.success.opacity(if is_active {
                if is_dark { 0.14 } else { 0.12 }
            } else if is_dark {
                0.18
            } else {
                0.15
            });
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .min_w(px(16.0))
                .h(px(16.0))
                .px(px(5.0))
                .rounded_full()
                .bg(pill_bg)
                .text_color(theme.success)
                .text_size(crate::typography::ui_rems(10.5))
                .line_height(crate::typography::ui_rems(12.0))
                .font_weight(FontWeight::MEDIUM)
                .child(count_label)
        })
    }

    /// Renders the segmented "Filling Space" mode switch at the top of the
    /// desktop left sidebar (`Projects | Bots`) using `gpui-component`'s
    /// [`TabBar`] so switching modes plays the kit's spring-sliding active pill
    /// indicator, with a subtle unread count pill on whichever side has unseen
    /// messages.
    pub(super) fn render_sidebar_mode_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let projects_label = text("Projects", "项目", "專案");
        let bots_label = bot_text("Bots", "Bots", "Bots");
        let bot_mode = self.bot_shell.bot_mode;
        let tab_order = self.ui_state.workbench.sidebar_mode_tab_order;
        let selected_index = tab_order.selected_index(bot_mode);
        let projects_unread = self.projects_unread_count();
        let bots_unread = self.bots_mode_tab_unread_count();
        let theme = cx.theme();

        let projects_unread_badge =
            Self::render_mode_tab_unread_badge(projects_unread, !bot_mode, theme);
        let bots_unread_badge = if self.ui_state.bot_sidebar.show_unread_badge {
            Self::render_mode_tab_unread_badge(bots_unread, bot_mode, theme)
        } else {
            None
        };

        const PROJECTS_TAB_HOVER_KEY: &str = "sidebar-mode-tab-icon:projects";
        const BOTS_TAB_HOVER_KEY: &str = "sidebar-mode-tab-icon:bots";

        let projects_content = h_flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .text_size(crate::typography::ui_rems(12.5))
            .font_weight(if !bot_mode {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .child(
                crate::animated_icon::AnimatedIcon::for_hover_key(
                    crate::animated_icon::AnimatedIconKind::MessageLinesFill,
                    PROJECTS_TAB_HOVER_KEY,
                )
                .size(px(14.0)),
            )
            .child(projects_label)
            .children(projects_unread_badge);

        let bots_content = h_flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .text_size(crate::typography::ui_rems(12.5))
            .font_weight(if bot_mode {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .child(
                crate::animated_icon::AnimatedIcon::for_hover_key(
                    crate::animated_icon::AnimatedIconKind::BotCircleFill,
                    BOTS_TAB_HOVER_KEY,
                )
                .size(px(14.0)),
            )
            .child(bots_label)
            .children(bots_unread_badge);

        let hover_owner = cx.entity_id();

        if self.ui_state.appearance.sidebar_frosted_glass {
            let (
                first_selector,
                first_hover_key,
                first_label,
                first_content,
                second_selector,
                second_hover_key,
                second_label,
                second_content,
            ) = match tab_order {
                SidebarModeTabOrder::ProjectsFirst => (
                    "sidebar-mode-tab-projects",
                    PROJECTS_TAB_HOVER_KEY,
                    projects_label,
                    projects_content.into_any_element(),
                    "sidebar-mode-tab-bots",
                    BOTS_TAB_HOVER_KEY,
                    bots_label,
                    bots_content.into_any_element(),
                ),
                SidebarModeTabOrder::BotsFirst => (
                    "sidebar-mode-tab-bots",
                    BOTS_TAB_HOVER_KEY,
                    bots_label,
                    bots_content.into_any_element(),
                    "sidebar-mode-tab-projects",
                    PROJECTS_TAB_HOVER_KEY,
                    projects_label,
                    projects_content.into_any_element(),
                ),
            };
            let entity = cx.weak_entity();
            return FrostedSidebarModeTabs {
                selected_index,
                hover_owner,
                first_selector,
                second_selector,
                first_hover_key,
                second_hover_key,
                first_label,
                second_label,
                first_content,
                second_content,
                on_select: Rc::new(move |index, _window, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        match this
                            .ui_state
                            .workbench
                            .sidebar_mode_tab_order
                            .bot_mode_for_index(index)
                        {
                            Some(false) => this.exit_bot_mode(cx),
                            Some(true) => this.enter_bot_mode(cx),
                            None => {}
                        }
                    });
                }),
            }
            .into_any_element();
        }

        let projects_tab = Tab::new()
            .flex_1()
            .aria_label(projects_label)
            .debug_selector(|| "sidebar-mode-tab-projects".into())
            .on_hover(crate::motion::hover_listener(
                hover_owner,
                PROJECTS_TAB_HOVER_KEY,
            ))
            .child(projects_content);
        let bots_tab = Tab::new()
            .flex_1()
            .aria_label(bots_label)
            .debug_selector(|| "sidebar-mode-tab-bots".into())
            .on_hover(crate::motion::hover_listener(
                hover_owner,
                BOTS_TAB_HOVER_KEY,
            ))
            .child(bots_content);
        let (first_tab, second_tab) = match tab_order {
            SidebarModeTabOrder::ProjectsFirst => (projects_tab, bots_tab),
            SidebarModeTabOrder::BotsFirst => (bots_tab, projects_tab),
        };

        // The kit's "Filling Space" recipe: a full-width segmented `TabBar`
        // whose `flex_1()` tabs split the track evenly and inherit the spring
        // sliding indicator painted by `TabBar::render_indicator`. Keeping the
        // icon, label, and unread pill inside each tab's child keeps them one
        // centered group rather than pinning the icon to the leading edge.
        TabBar::new("sidebar-mode-tabs")
            .w_full()
            .segmented()
            .selected_index(selected_index)
            .child(first_tab)
            .child(second_tab)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                match this
                    .ui_state
                    .workbench
                    .sidebar_mode_tab_order
                    .bot_mode_for_index(*index)
                {
                    Some(false) => this.exit_bot_mode(cx),
                    Some(true) => this.enter_bot_mode(cx),
                    None => {}
                }
            }))
            .into_any_element()
    }

    /// Switches the workbench into the `Bots` tab.
    pub(super) fn enter_bot_mode(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.bot_sidebar.enabled {
            return;
        }
        if !self.bot_shell.bot_mode {
            // Remember the user's current Projects session before selecting any
            // Bot home session so switching back to Projects restores it cleanly.
            if let Some(sid) = self
                .selected_session_id
                .clone()
                .or_else(|| self.view_session_id.clone())
                && !self.is_bot_session(&sid)
            {
                self.bot_shell.last_non_bot_session_id = Some(sid);
            }
        }
        self.bot_shell.bot_mode = true;
        self.bot_shell.mode_manually_chosen = true;
        self.settings_open = false;
        self.new_session_open = false;
        let primary_tab_changed = self.ui_state.workbench.active_tab != "agent";
        if primary_tab_changed {
            self.sync_current_navigation_entry();
            self.usage_session_filter = None;
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.queue_ui_state();
        }
        self.sync_activity_rail_stage_auto_collapse(false);
        self.sync_agent_streaming_surface_visibility();
        self.sync_bot_browser_surface_activity(cx);
        self.bot_shell.action_error = None;
        if self.runtime_catalog.is_none() {
            self.load_agent_runtime_catalog(cx);
        }

        // In multi-instance `Tabs` view, if the user already switched the
        // sidebar instance tab to a non-focal runtime before clicking `Bots`,
        // keep that selected instance instead of snapping back to the previous
        // focal runtime. When that target instance is already online, switch
        // focal authority to it so both sidebar and Bot conversation show it.
        if self.is_sidebar_instance_tabs_view_active()
            && !self.runtime_registry.runtimes.is_empty()
            && let Some(target_rt) = self
                .sidebar_multi_instance_selected_tab_id
                .clone()
                .filter(|id| id != self.runtime_registry.active_runtime_id())
        {
            let target_online = target_rt == crate::remote_client::LOCAL_RUNTIME_ID
                || self.runtime_pool.has_online_client(&target_rt);
            if target_online && self.runtime_switch_pending.is_none() {
                self.select_scoped_bot_target(target_rt, PendingScopedBotTarget::Default, cx);
                if primary_tab_changed {
                    self.push_current_navigation_entry();
                }
                return;
            }
            if primary_tab_changed {
                self.push_current_navigation_entry();
            }
            cx.notify();
            return;
        }

        self.refresh_bots_snapshot(cx);

        if self.bot_shell.space_target.is_none() {
            if let Some(bot_id) = self
                .bot_shell
                .selected_bot_id
                .clone()
                .filter(|id| self.bot_shell.statuses.iter().any(|s| &s.bot.id == id))
                .or_else(|| self.bot_shell.statuses.first().map(|s| s.bot.id.clone()))
            {
                self.select_bot_space_bot(bot_id, cx);
            }
        } else if let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() {
            self.select_bot_space_bot(bot_id, cx);
        } else if let Some(BotSpaceTarget::Room(room_id)) = self.bot_shell.space_target.clone() {
            self.select_bot_space_room(room_id, cx);
        }
        if primary_tab_changed {
            self.push_current_navigation_entry();
        }
        cx.notify();
    }

    /// Returns the workbench to the `Projects` tab, restoring the previous
    /// non-Bot session so a Bot home session never stays active in Projects.
    pub(super) fn exit_bot_mode(&mut self, cx: &mut Context<Self>) {
        let active_rt_id = self.runtime_registry.active_runtime_id().to_string();
        let preserved_non_focal_tab = if self.is_sidebar_instance_tabs_view_active() {
            self.sidebar_multi_instance_selected_tab_id
                .clone()
                .filter(|id| id != &active_rt_id)
        } else {
            None
        };
        let keep_stage_page = !self.ui_state.bot_sidebar.enabled && self.is_stage_page_open();
        let primary_tab_changed = !keep_stage_page && self.ui_state.workbench.active_tab != "agent";
        if primary_tab_changed {
            self.sync_current_navigation_entry();
            self.usage_session_filter = None;
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.queue_ui_state();
        }
        self.bot_shell.bot_mode = false;
        self.bot_shell.mode_manually_chosen = true;
        self.bot_shell.nsh_subview = None;
        self.bot_shell.nsh_file_preview = None;
        self.bot_shell.nsh_idle_review_open = false;
        self.pause_bot_canvases(cx);
        if self.ui_state.bot_sidebar.enabled {
            self.pause_bot_nsh_host();
        } else {
            self.stop_bot_nsh_host(cx);
        }
        self.sync_agent_streaming_surface_visibility();
        self.sync_bot_browser_surface_activity(cx);
        if !keep_stage_page {
            self.sync_activity_rail_stage_auto_collapse(false);
        }

        let active_is_bot = self
            .selected_session_id
            .as_ref()
            .or(self.view_session_id.as_ref())
            .is_some_and(|sid| self.is_bot_session(sid));
        if keep_stage_page {
            if active_is_bot {
                self.selected_session_id = self
                    .bot_shell
                    .last_non_bot_session_id
                    .clone()
                    .filter(|sid| {
                        self.sessions.iter().any(|s| &s.id == sid) && !self.is_bot_session(sid)
                    })
                    .or_else(|| {
                        self.sessions
                            .iter()
                            .find(|s| !self.is_bot_session_record(s))
                            .map(|s| s.id.clone())
                    });
            }
        } else if active_is_bot {
            self.restore_non_bot_session_for_projects(cx);
        } else if self.ui_state.workbench.active_tab == "agent" && !self.new_session_open {
            if let Some(session_id) = self.selected_session_id.clone() {
                if self.timeline.session_id.as_ref() != Some(&session_id) {
                    if self.sessions.iter().any(|s| s.id == session_id) {
                        self.select_session_with_history(session_id, false, cx);
                    } else {
                        self.restore_non_bot_session_for_projects(cx);
                    }
                } else if self.mark_project_session_read(&session_id) {
                    self.publish_sidebar_invalidation();
                }
            } else if !self.sessions.is_empty() {
                self.restore_non_bot_session_for_projects(cx);
            }
        }
        if primary_tab_changed {
            self.push_current_navigation_entry();
        }
        if let Some(tab_id) = preserved_non_focal_tab {
            self.sidebar_multi_instance_selected_tab_id = Some(tab_id);
        }
        cx.notify();
    }

    /// Captures the active focal runtime's live Bot state into a
    /// [`BotRuntimeMirror`] for non-focal preview and seamless switches.
    pub(super) fn snapshot_focal_bot_mirror(&self) -> crate::sidebar_mirror::BotRuntimeMirror {
        let mut statuses = self.bot_shell.statuses.clone();
        for status in &mut statuses {
            if let Some(&unread) = self.bot_shell.unread_bot_counts.get(&status.bot.id) {
                status.unread_count = status.unread_count.max(unread);
            }
        }
        let locale = bot_locale();
        let topic_sort = match self.ui_state.bot_sidebar.topic_sort_mode {
            vibex_desktop_model::BotTopicSortMode::Created => vibex_bot_ui::BotTopicSort::Created,
            vibex_desktop_model::BotTopicSortMode::Updated => vibex_bot_ui::BotTopicSort::Updated,
            vibex_desktop_model::BotTopicSortMode::Name => vibex_bot_ui::BotTopicSort::Name,
        };
        let mut bot_topics = HashMap::new();
        for status in &statuses {
            let mut topics = self
                .bot_shell
                .projected_home_sessions_for(&status.bot.id, status.bot.home_session_id.as_ref());
            let effective_topic_sort = if status.bot.backing_kind
                == vibex_core::BotBackingKind::CloudAssistant
                && topic_sort == vibex_bot_ui::BotTopicSort::Created
            {
                vibex_bot_ui::BotTopicSort::Updated
            } else {
                topic_sort
            };
            vibex_bot_ui::sidebar::sort_bot_topics(
                &mut topics,
                &status.bot.name,
                locale,
                effective_topic_sort,
            );
            if !topics.is_empty() {
                bot_topics.insert(status.bot.id.clone(), topics);
            }
        }
        let mut bot_last_activity_ms = self.bot_shell.bot_last_activity_ms.clone();
        for status in &statuses {
            let ts = bot_last_activity_ms
                .get(&status.bot.id)
                .copied()
                .unwrap_or(0)
                .max(status.bot.updated_at_ms);
            if ts > 0 {
                bot_last_activity_ms.insert(status.bot.id.clone(), ts);
            }
        }
        crate::sidebar_mirror::BotRuntimeMirror {
            statuses,
            rooms: self.bot_shell.bot_rooms.clone(),
            bot_topics,
            bot_previews: self.bot_shell.bot_previews.clone(),
            bot_last_activity_ms,
            room_previews: self.bot_shell.room_previews.clone(),
            room_unread_counts: self.bot_shell.unread_room_counts.clone(),
            selected_session_by_bot: self.bot_shell.selected_session_by_bot.clone(),
        }
    }

    /// Saves the outgoing focal runtime's live Bot state right before switching
    /// authorities so the outgoing runtime stays populated in multi-instance
    /// `Tabs` and `Grouped` views with zero empty flash.
    pub(super) fn capture_outgoing_focal_bot_mirror(&mut self) {
        if self.bot_shell.snapshot_stale_after_switch
            || !self.bot_shell.has_applied_backend_snapshot
        {
            return;
        }
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let snapshot = self.snapshot_focal_bot_mirror();
        self.bot_shell.runtime_mirrors.insert(active_id, snapshot);
    }

    /// Returns the unread Bot & Group Room count for a specific runtime
    /// instance, using live focal state for the active runtime (once loaded)
    /// and the lightweight background mirror for non-focal online runtimes.
    pub(super) fn bots_unread_count_for_runtime(&self, runtime_id: &str) -> usize {
        let active_id = self.runtime_registry.active_runtime_id();
        if runtime_id == active_id {
            if self.bot_shell.snapshot_stale_after_switch {
                self.bot_shell
                    .runtime_mirrors
                    .get(active_id)
                    .map(|m| {
                        m.statuses.iter().map(|s| s.unread_count).sum::<usize>()
                            + m.room_unread_counts.values().sum::<usize>()
                    })
                    .unwrap_or(0)
            } else {
                self.bot_shell.total_unread_count()
            }
        } else if self.is_runtime_online(runtime_id)
            && let Some(mirror) = self.bot_shell.runtime_mirrors.get(runtime_id)
        {
            let bot_sum: usize = mirror.statuses.iter().map(|s| s.unread_count).sum();
            let room_sum: usize = mirror.room_unread_counts.values().sum();
            bot_sum.saturating_add(room_sum)
        } else {
            0
        }
    }

    /// Returns the unread count displayed on the `Bots` sidebar mode tab:
    /// - Single scope: active runtime's Bot unread count.
    /// - Multi-instance `Tabs` view: only the currently selected instance tab's
    ///   Bot unread count (unselected tabs carry their own unread pill).
    /// - Multi-instance `Grouped` view: aggregated across all visible runtimes.
    pub(super) fn bots_mode_tab_unread_count(&self) -> usize {
        let active_id = self.runtime_registry.active_runtime_id();
        if !self.ui_state.sidebar.runtime_scope.is_aggregated()
            || self.runtime_registry.runtimes.is_empty()
        {
            return self.bots_unread_count_for_runtime(active_id);
        }
        if let Some(selected_rt) = self.selected_sidebar_instance_tab_runtime_id() {
            return self.bots_unread_count_for_runtime(&selected_rt);
        }
        let mut total = 0usize;
        for rt_id in self.visible_aggregated_runtime_ids() {
            total = total.saturating_add(self.bots_unread_count_for_runtime(&rt_id));
        }
        total
    }

    /// Selects a Bot, direct Topic, Group Room, or creation flow owned by
    /// `runtime_id`. Swaps focal authority on demand when `runtime_id` is not
    /// yet the active runtime.
    pub(super) fn select_scoped_bot_target(
        &mut self,
        runtime_id: String,
        target: PendingScopedBotTarget,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        let already_active = self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == crate::remote_client::LOCAL_RUNTIME_ID
                || self.remote_client.is_some());
        self.reveal_runtime_in_sidebar(&runtime_id, false);
        if already_active && !self.bot_shell.snapshot_stale_after_switch {
            self.bot_shell.pending_scoped_target = None;
            self.apply_scoped_bot_target_on_active_runtime(target, cx);
            return;
        }
        self.bot_shell.bot_mode = true;
        self.bot_shell.mode_manually_chosen = true;
        self.settings_open = false;
        self.new_session_open = false;
        self.return_to_bot_stage(cx);
        self.bot_shell.pending_scoped_target = Some((runtime_id.clone(), target));
        if already_active {
            self.refresh_bots_snapshot(cx);
            cx.notify();
        } else {
            self.switch_to_runtime(runtime_id, cx);
        }
    }

    fn apply_scoped_bot_target_on_active_runtime(
        &mut self,
        target: PendingScopedBotTarget,
        cx: &mut Context<Self>,
    ) {
        if !self.bot_shell.bot_mode {
            self.enter_bot_mode(cx);
        } else {
            self.return_to_bot_stage(cx);
        }
        self.bot_shell.nsh_subview = None;
        self.bot_shell.nsh_file_preview = None;
        self.bot_shell.action_error = None;
        match target {
            PendingScopedBotTarget::Default => {
                if let Some(bot_id) = self
                    .bot_shell
                    .selected_bot_id
                    .clone()
                    .filter(|id| self.bot_shell.statuses.iter().any(|s| &s.bot.id == id))
                    .or_else(|| self.bot_shell.statuses.first().map(|s| s.bot.id.clone()))
                {
                    self.select_bot_space_bot(bot_id, cx);
                } else if let Some(room_id) = self.bot_shell.bot_rooms.first().map(|r| r.id.clone())
                {
                    self.select_bot_space_room(room_id, cx);
                } else {
                    self.bot_shell.space_target = None;
                    cx.notify();
                }
            }
            PendingScopedBotTarget::Bot(bot_id) => {
                if self.bot_shell.statuses.iter().any(|s| s.bot.id == bot_id) {
                    self.select_bot_space_bot(bot_id, cx);
                } else if let Some(first) =
                    self.bot_shell.statuses.first().map(|s| s.bot.id.clone())
                {
                    self.select_bot_space_bot(first, cx);
                } else {
                    self.bot_shell.space_target = None;
                    cx.notify();
                }
            }
            PendingScopedBotTarget::BotTopic { bot_id, session_id } => {
                self.select_bot_space_topic(bot_id, session_id, cx);
            }
            PendingScopedBotTarget::Room(room_id) => {
                if self.bot_shell.bot_rooms.iter().any(|r| r.id == room_id) {
                    self.select_bot_space_room(room_id, cx);
                } else if let Some(first) =
                    self.bot_shell.statuses.first().map(|s| s.bot.id.clone())
                {
                    self.select_bot_space_bot(first, cx);
                } else {
                    self.bot_shell.space_target = None;
                    cx.notify();
                }
            }
            PendingScopedBotTarget::CreateBot => {
                self.open_create_bot_home(cx);
            }
            PendingScopedBotTarget::NewGroup => {
                self.bot_shell.space_target = Some(BotSpaceTarget::NewGroup);
                self.refresh_peer_catalog(cx);
                cx.notify();
            }
        }
    }

    /// Opens Create Bot on the currently selected sidebar instance tab (in
    /// multi-instance `Tabs` mode) or on the active runtime otherwise.
    pub(super) fn open_create_bot_for_sidebar_target(&mut self, cx: &mut Context<Self>) {
        if self.is_sidebar_instance_tabs_view_active()
            && !self.runtime_registry.runtimes.is_empty()
            && let Some(target_rt) = self.sidebar_multi_instance_selected_tab_id.clone()
            && target_rt != self.runtime_registry.active_runtime_id()
        {
            self.select_scoped_bot_target(target_rt, PendingScopedBotTarget::CreateBot, cx);
            return;
        }
        self.open_create_bot_home(cx);
    }

    fn restore_non_bot_session_for_projects(&mut self, cx: &mut Context<Self>) {
        let remembered = self
            .bot_shell
            .last_non_bot_session_id
            .clone()
            .filter(|sid| self.sessions.iter().any(|s| &s.id == sid) && !self.is_bot_session(sid));
        let restore_id = remembered.or_else(|| {
            self.sessions
                .iter()
                .find(|s| !self.is_bot_session_record(s))
                .map(|s| s.id.clone())
        });
        if let Some(session_id) = restore_id {
            self.select_session(session_id, cx);
            return;
        }

        // No non-Bot session exists yet: clear the Bot session selection and
        // show the clean New Session home in Projects mode.
        self.clear_child_agent_context();
        self.session_generation = self.session_generation.saturating_add(1);
        self.selected_session_id = None;
        self.view_session_id = None;
        self.timeline = TimelineModel::default();
        self.timeline_scroll = gpui::ListState::new(0, gpui::ListAlignment::Top, px(0.0));
        self.timeline_row_sizes = Rc::new(Vec::new());
        self.invalidate_timeline_render_caches();
        self.runtime_selection = None;
        self.token_usage = None;
        self.agent_loading = false;
        self.agent_turn_pending = false;
        self.composer_attachments.clear();
        self.composer_command_entry = None;
        self.clear_suggestions();
        self.new_session_open = true;
        self.reset_new_session_right_panels(cx);
        self.sync_code_workbench_for_new_session(cx);
        self.sync_agent_streaming_surface_visibility();
    }

    /// Fire-and-forget trigger asking the runtime to pre-warm a hidden standby
    /// direct topic for `bot_id` without blocking UI rendering or input.
    pub(super) fn trigger_bot_standby_prewarm(&self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .is_some_and(|b| {
                b.archived_at_ms.is_some()
                    || b.paused
                    || b.backing_kind == vibex_core::BotBackingKind::CloudAssistant
            })
        {
            return;
        }
        gpui_tokio::Tokio::spawn(cx, async move {
            let _ = backend.bot().prepare_standby_topic(bot_id).await;
        })
        .detach();
    }

    pub(super) fn active_bot_direct_session_id(&self) -> Option<VibexSessionId> {
        let active_bot_id = match &self.bot_shell.space_target {
            Some(BotSpaceTarget::Bot(id)) => Some(id),
            _ => self.bot_shell.selected_bot_id.as_ref(),
        }?;
        self.bot_shell.active_session_id_for_bot(active_bot_id)
    }

    pub(super) fn close_bot_canvas_preview(&mut self, cx: &mut Context<Self>) {
        self.close_bot_canvas_side_panel(cx);
    }

    pub(super) fn select_bot_space_bot(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        self.dismiss_sidebar_for_navigation();
        self.bot_shell.action_error = None;
        self.bot_shell.copy_notice = None;
        self.bot_shell.export_notice = None;
        self.bot_shell.selected_dream_report = None;
        let switching_bot = self.bot_shell.selected_bot_id.as_ref() != Some(&bot_id);
        if switching_bot {
            self.close_bot_canvas_preview(cx);
        }
        self.bot_shell.space_target = Some(BotSpaceTarget::Bot(bot_id.clone()));
        self.bot_shell.selected_bot_id = Some(bot_id.clone());
        if switching_bot {
            self.bot_shell.selected_home_sessions = self
                .bot_shell
                .home_sessions_by_bot
                .get(&bot_id)
                .cloned()
                .unwrap_or_default();
            self.bot_shell.home_sessions_refresh_task = None;
        }
        self.refresh_bot_detail(bot_id.clone(), cx);
        self.trigger_bot_standby_prewarm(bot_id.clone(), cx);
        let cloud_acc = self
            .bot_shell
            .cloud_assistant_accounts
            .iter()
            .find(|a| a.bot_id == bot_id)
            .map(|a| (a.account_id.clone(), a.capabilities.list_conversations));
        if let Some((account_id, can_list)) = cloud_acc.as_ref()
            && *can_list
        {
            self.refresh_cloud_assistant_conversations_from_nsh(account_id.clone(), cx);
        }
        if let Some(session_id) = self.bot_shell.active_session_id_for_bot(&bot_id) {
            self.bot_shell.mark_topic_session_read(&bot_id, &session_id);
            self.select_session(session_id.clone(), cx);
            if let Some((account_id, _)) = cloud_acc {
                self.sync_cloud_assistant_topic_on_open(account_id, session_id, cx);
            }
        } else {
            self.bot_shell.unread_bot_counts.remove(&bot_id);
        }
        self.return_to_bot_stage(cx);
        self.auto_mark_visible_needs_you_read(&bot_id, cx);
        self.notify_sidebar_surface(cx);
        cx.notify();
    }

    /// Pure client-side topic view switch: selects `(bot_id, session_id)` in
    /// the desktop shell without modifying the Bot's fixed `home_session_id` in
    /// SQLite, clears unread count for that specific topic, and loads its
    /// timeline (triggering lazy remote history sync for Cloud Assistant topics).
    pub(super) fn select_bot_space_topic(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        self.select_bot_space_topic_with_cloud_sync(bot_id, session_id, true, cx);
    }

    pub(super) fn select_bot_space_topic_with_cloud_sync(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        sync_cloud_history: bool,
        cx: &mut Context<Self>,
    ) {
        let is_bot_home = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .and_then(|b| b.home_session_id.as_ref())
            == Some(&session_id);
        if !is_bot_home
            && let Some(topics) = self.bot_shell.home_sessions_by_bot.get(&bot_id)
            && !topics.iter().any(|t| t.session_id == session_id)
        {
            self.select_bot_space_bot(bot_id, cx);
            return;
        }
        self.bot_shell.action_error = None;
        self.bot_shell.copy_notice = None;
        self.bot_shell.export_notice = None;
        self.bot_shell.selected_dream_report = None;
        if !self.bot_shell.bot_mode {
            self.enter_bot_mode(cx);
        }
        self.bot_shell.nsh_subview = None;
        self.bot_shell.nsh_file_preview = None;
        let switching_bot = self.bot_shell.selected_bot_id.as_ref() != Some(&bot_id);
        let switching_session =
            self.bot_shell.active_session_id_for_bot(&bot_id).as_ref() != Some(&session_id);
        if switching_bot || switching_session {
            self.close_bot_canvas_preview(cx);
        }
        self.bot_shell.space_target = Some(BotSpaceTarget::Bot(bot_id.clone()));
        self.bot_shell.selected_bot_id = Some(bot_id.clone());
        self.bot_shell
            .selected_session_by_bot
            .insert(bot_id.clone(), session_id.clone());
        self.bot_shell
            .session_to_bot
            .insert(session_id.clone(), bot_id.clone());
        self.bot_shell.mark_topic_session_read(&bot_id, &session_id);
        if let Some(host) = self.bot_shell.nsh_host.as_ref() {
            host.bridge.clear_active_bubble_selection();
        }
        let bot_id_for_read = bot_id.clone();
        let cloud_account_id = sync_cloud_history
            .then(|| {
                self.bot_shell
                    .cloud_assistant_accounts
                    .iter()
                    .find(|a| a.bot_id == bot_id)
                    .map(|a| a.account_id.clone())
            })
            .flatten();
        if switching_bot {
            self.bot_shell.selected_home_sessions = self
                .bot_shell
                .home_sessions_by_bot
                .get(&bot_id)
                .cloned()
                .unwrap_or_default();
            self.bot_shell.home_sessions_refresh_task = None;
            self.refresh_bot_detail(bot_id.clone(), cx);
            self.trigger_bot_standby_prewarm(bot_id, cx);
        } else if !self.bot_shell.home_sessions_by_bot.contains_key(&bot_id) {
            self.refresh_bot_home_sessions(bot_id, cx);
        }
        if self.selected_session_id.as_ref() != Some(&session_id)
            || self.view_session_id.as_ref() != Some(&session_id)
            || (self.timeline.session_id.as_ref() != Some(&session_id)
                && !self.agent_loading
                && self.timeline_load_updates.upgrade().is_none())
        {
            self.select_session(session_id.clone(), cx);
        } else {
            self.dismiss_sidebar_for_navigation();
        }
        if let Some(account_id) = cloud_account_id {
            self.sync_cloud_assistant_topic_on_open(account_id, session_id, cx);
        }
        self.return_to_bot_stage(cx);
        self.auto_mark_visible_needs_you_read(&bot_id_for_read, cx);
        self.notify_sidebar_surface(cx);
        cx.notify();
    }

    pub(super) fn select_bot_space_room(&mut self, room_id: String, cx: &mut Context<Self>) {
        self.dismiss_sidebar_for_navigation();
        self.close_bot_canvas_preview(cx);
        self.reclaim_bot_canvases_outside_session(None, cx);
        self.bot_shell.action_error = None;
        self.bot_shell.unread_room_counts.remove(&room_id);
        self.bot_shell.space_target = Some(BotSpaceTarget::Room(room_id.clone()));
        self.bot_shell.prepare_room_selection(&room_id);
        self.return_to_bot_stage(cx);
        self.refresh_bot_room_messages(room_id, cx);
        self.notify_sidebar_surface(cx);
        cx.notify();
    }

    pub(super) fn toggle_bot_space_pin(&mut self, key: String, cx: &mut Context<Self>) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let pins = &mut self.ui_state.bot_sidebar.pinned_keys;
        let next_pinned = if let Some(pos) = pins.iter().position(|k| k == &key) {
            pins.remove(pos);
            false
        } else {
            pins.push(key.clone());
            true
        };
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        if self.remote_client.is_some() {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetBotPinned {
                    key,
                    pinned: next_pinned,
                },
                cx,
            );
        } else {
            self.publish_sidebar_invalidation();
        }
        cx.notify();
    }

    pub(super) fn create_bot_sidebar_group(&mut self, name: String, cx: &mut Context<Self>) {
        let trimmed: String = name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return;
        }
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let id = format!("grp-{}", uuid::Uuid::new_v4().simple());
        self.ui_state
            .bot_sidebar
            .groups
            .push(vibex_desktop_model::BotCustomGroupState {
                id: id.clone(),
                name: trimmed.clone(),
                collapsed: false,
            });
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        if self.remote_client.is_some() {
            self.enqueue_remote_sidebar_mutation_with_created_group(
                vibex_core::RemoteSidebarOrganizationMutation::CreateBotGroup { name: trimmed },
                id,
                cx,
            );
        } else {
            self.publish_sidebar_invalidation();
        }
        cx.notify();
    }

    pub(super) fn rename_bot_sidebar_group(
        &mut self,
        group_id: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed: String = name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return;
        }
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        if let Some(group) = self
            .ui_state
            .bot_sidebar
            .groups
            .iter_mut()
            .find(|g| g.id == group_id)
        {
            group.name = trimmed.clone();
            self.ui_state.bot_sidebar.normalize();
            self.queue_ui_state();
            if self.remote_client.is_some() {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::RenameBotGroup {
                        group_id,
                        name: trimmed,
                    },
                    cx,
                );
            } else {
                self.publish_sidebar_invalidation();
            }
            cx.notify();
        }
    }

    pub(super) fn delete_bot_sidebar_group(&mut self, group_id: String, cx: &mut Context<Self>) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let before = self.ui_state.bot_sidebar.groups.len();
        self.ui_state
            .bot_sidebar
            .groups
            .retain(|g| g.id != group_id);
        if self.ui_state.bot_sidebar.groups.len() != before {
            self.ui_state
                .bot_sidebar
                .bot_group_assignments
                .retain(|_, assigned| assigned != &group_id);
            self.ui_state.bot_sidebar.normalize();
            self.queue_ui_state();
            if self.remote_client.is_some() {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup { group_id },
                    cx,
                );
            } else {
                self.publish_sidebar_invalidation();
            }
            cx.notify();
        }
    }

    pub(super) fn move_bot_sidebar_group(
        &mut self,
        group_id: String,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let groups = &mut self.ui_state.bot_sidebar.groups;
        let Some(idx) = groups.iter().position(|g| g.id == group_id) else {
            return;
        };
        let target_idx = if delta < 0 {
            idx.checked_sub(1)
        } else if delta > 0 && idx + 1 < groups.len() {
            Some(idx + 1)
        } else {
            None
        };
        if let Some(next_idx) = target_idx {
            groups.swap(idx, next_idx);
            self.ui_state.bot_sidebar.normalize();
            self.queue_ui_state();
            if self.remote_client.is_some() {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::MoveBotGroup { group_id, delta },
                    cx,
                );
            } else {
                self.publish_sidebar_invalidation();
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_bot_sidebar_group_collapsed(
        &mut self,
        group_id: String,
        cx: &mut Context<Self>,
    ) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        if let Some(group) = self
            .ui_state
            .bot_sidebar
            .groups
            .iter_mut()
            .find(|g| g.id == group_id)
        {
            group.collapsed = !group.collapsed;
            let collapsed = group.collapsed;
            self.queue_ui_state();
            if self.remote_client.is_some() {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::SetBotGroupCollapsed {
                        group_id,
                        collapsed,
                    },
                    cx,
                );
            } else {
                self.publish_sidebar_invalidation();
            }
            cx.notify();
        }
    }

    pub(super) fn assign_bot_sidebar_group(
        &mut self,
        bot_id: BotId,
        group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let key = bot_id.as_str().to_string();
        let resolved_group_id = match group_id {
            Some(gid) if self.ui_state.bot_sidebar.groups.iter().any(|g| g.id == gid) => {
                self.ui_state
                    .bot_sidebar
                    .bot_group_assignments
                    .insert(key.clone(), gid.clone());
                Some(gid)
            }
            _ => {
                self.ui_state.bot_sidebar.bot_group_assignments.remove(&key);
                None
            }
        };
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        if self.remote_client.is_some() {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup {
                    bot_id: key,
                    group_id: resolved_group_id,
                },
                cx,
            );
        } else {
            self.publish_sidebar_invalidation();
        }
        cx.notify();
    }

    pub(super) fn set_bot_sidebar_tag(
        &mut self,
        bot_id: BotId,
        tag: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let key = bot_id.as_str().to_string();
        let clean = tag
            .map(|t| t.trim().chars().take(24).collect::<String>())
            .filter(|t| !t.is_empty());
        match clean.clone() {
            Some(value) => {
                self.ui_state
                    .bot_sidebar
                    .bot_tags
                    .insert(key.clone(), value);
            }
            None => {
                self.ui_state.bot_sidebar.bot_tags.remove(&key);
            }
        }
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        if self.remote_client.is_some() {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetBotTag {
                    bot_id: key,
                    tag: clean,
                },
                cx,
            );
        } else {
            self.publish_sidebar_invalidation();
        }
        cx.notify();
    }

    pub(super) fn set_bot_sidebar_sort_mode(
        &mut self,
        sort_mode: vibex_desktop_model::BotSidebarSortMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.bot_sidebar.sort_mode == sort_mode {
            return;
        }
        self.ui_state.bot_sidebar.sort_mode = sort_mode;
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        cx.notify();
    }

    pub(super) fn set_bot_topic_sort_mode(
        &mut self,
        topic_sort_mode: vibex_desktop_model::BotTopicSortMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.bot_sidebar.topic_sort_mode == topic_sort_mode {
            return;
        }
        self.ui_state.bot_sidebar.topic_sort_mode = topic_sort_mode;
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        cx.notify();
    }

    pub(super) fn reorder_bot_sidebar_bots(
        &mut self,
        bot_order: Vec<BotId>,
        moved_bot_ids: Vec<BotId>,
        target_group_id: Option<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        self.ui_state.bot_sidebar.bot_order = bot_order
            .into_iter()
            .map(|id| id.as_str().to_string())
            .collect();
        self.ui_state.bot_sidebar.sort_mode = vibex_desktop_model::BotSidebarSortMode::Manual;

        let cloud_assistant_ids: HashSet<BotId> = self
            .bot_shell
            .bots
            .iter()
            .filter(|b| b.backing_kind == vibex_core::BotBackingKind::CloudAssistant)
            .map(|b| b.id.clone())
            .chain(
                self.bot_shell
                    .statuses
                    .iter()
                    .filter(|s| s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant)
                    .map(|s| s.bot.id.clone()),
            )
            .collect();
        let remote_group_mutations = apply_bot_reorder_group_assignments(
            &mut self.ui_state.bot_sidebar,
            &moved_bot_ids,
            target_group_id,
            &cloud_assistant_ids,
        );

        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        if self.remote_client.is_some() {
            for (bot_id, group_id) in remote_group_mutations {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup {
                        bot_id,
                        group_id,
                    },
                    cx,
                );
            }
        } else if !remote_group_mutations.is_empty() {
            self.publish_sidebar_invalidation();
        }
        cx.notify();
    }

    pub(super) fn set_bot_inspector_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if !width.is_finite() {
            return;
        }
        let clamped = width.round().clamp(280.0, 560.0) as u32;
        if self.ui_state.bot_sidebar.inspector_width == Some(clamped) {
            return;
        }
        self.ui_state.bot_sidebar.inspector_width = Some(clamped);
        self.ui_state.bot_sidebar.normalize();
        self.queue_ui_state();
        cx.notify();
    }

    pub(super) fn load_older_bot_room_messages(&mut self, room_id: String, cx: &mut Context<Self>) {
        if !self.bot_shell.begin_load_older_room_messages(&room_id) {
            cx.notify();
            return;
        }
        cx.notify();
        self.refresh_bot_room_messages(room_id, cx);
    }

    pub(super) fn refresh_bot_room_messages(&mut self, room_id: String, cx: &mut Context<Self>) {
        let settling_snapshot: Vec<(String, BotId)> = self
            .bot_shell
            .settling_room_streaming_replies
            .iter()
            .filter(|(rid, _)| rid == &room_id)
            .cloned()
            .collect();
        let Some(backend) = self.backend.clone() else {
            self.bot_shell
                .finish_room_messages_refresh(&room_id, None, &settling_snapshot, false);
            return;
        };
        let fetch_limit = self.bot_shell.room_message_limit_for(&room_id);
        let requested_id = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bot_api = backend.bot();
            let (messages, shared_items) = tokio::join!(
                bot_api.list_bot_room_messages(room_id.clone(), Some(fetch_limit)),
                bot_api.list_bot_room_shared_items(room_id),
            );
            (messages, shared_items.unwrap_or_default())
        });
        self.bot_shell.room_detail_task = Some(cx.spawn(async move |this, cx| {
            let (fetched, shared_items) = match runner.await {
                Ok((msgs, items)) => (msgs.ok(), Some(items)),
                Err(_) => (None, None),
            };
            let _ = this.update(cx, |this, cx| {
                let viewing_room = this.bot_shell.space_target.as_ref()
                    == Some(&BotSpaceTarget::Room(requested_id.clone()));
                if viewing_room && let Some(items) = shared_items {
                    this.bot_shell.selected_room_shared_items = items;
                }
                if let Some(messages) = fetched {
                    this.bot_shell.record_room_messages_window(
                        &requested_id,
                        fetch_limit,
                        messages.len(),
                    );
                    let last_visible = messages.iter().rev().find_map(|msg| {
                        if msg.sender_kind == BotRoomSenderKind::System {
                            return None;
                        }
                        let clean = vibex_core::sanitize_bot_preview_text(&msg.text)?;
                        let preview = if msg.sender_kind == BotRoomSenderKind::Bot {
                            format!("{}: {}", msg.sender_label, clean)
                        } else {
                            clean
                        };
                        Some(preview)
                    });
                    if let Some(preview) = last_visible {
                        this.bot_shell
                            .room_previews
                            .insert(requested_id.clone(), preview);
                    } else {
                        this.bot_shell.room_previews.remove(&requested_id);
                    }
                    this.bot_shell.finish_room_messages_refresh(
                        &requested_id,
                        Some(messages),
                        &settling_snapshot,
                        viewing_room,
                    );
                    if viewing_room || !settling_snapshot.is_empty() {
                        cx.notify();
                    }
                } else {
                    let was_loading = this.bot_shell.loading_room_messages_id.as_deref()
                        == Some(&requested_id)
                        || this.bot_shell.loading_older_room_messages_id.as_deref()
                            == Some(&requested_id);
                    this.bot_shell.finish_room_messages_refresh(
                        &requested_id,
                        None,
                        &settling_snapshot,
                        viewing_room,
                    );
                    if was_loading || !settling_snapshot.is_empty() {
                        cx.notify();
                    }
                }
            });
        }));
    }

    pub(super) fn set_bot_routine_paused_from_ui(
        &mut self,
        bot_id: BotId,
        task_id: ScheduledTaskId,
        paused: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().set_bot_routine_paused(task_id, paused).await
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn run_bot_routine_now_from_ui(
        &mut self,
        bot_id: BotId,
        task_id: ScheduledTaskId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .run_bot_routine_now(bot_id, task_id)
                .await
                .map_err(|e| e.message)
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        this.bot_shell.action_error = None;
                    }
                    Ok(Err(msg)) => {
                        this.bot_shell.action_error = Some(msg);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bot_detail(bid, cx);
                this.refresh_bots_snapshot(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn delete_bot_routine_from_ui(
        &mut self,
        bot_id: BotId,
        task_id: ScheduledTaskId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().delete_bot_routine(task_id).await
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn delete_single_bot_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let deleted_id = bot_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().delete_bot(bot_id).await });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                } else {
                    if this.bot_shell.space_target.as_ref()
                        == Some(&BotSpaceTarget::Bot(deleted_id.clone()))
                    {
                        this.bot_shell.space_target = None;
                    }
                    if this.bot_shell.selected_bot_id.as_ref() == Some(&deleted_id) {
                        this.bot_shell.selected_bot_id = None;
                    }
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn delete_bot_room_from_ui(&mut self, room_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let deleted_id = room_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().delete_bot_room(room_id).await },
            );
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                } else {
                    this.bot_shell.room_messages_cache.remove(&deleted_id);
                    this.bot_shell.room_message_limits.remove(&deleted_id);
                    this.bot_shell.room_messages_has_older.remove(&deleted_id);
                    this.bot_shell.clear_room_streaming_for_room(&deleted_id);
                    if this.bot_shell.loading_room_messages_id.as_deref()
                        == Some(deleted_id.as_str())
                    {
                        this.bot_shell.loading_room_messages_id = None;
                    }
                    if this.bot_shell.loading_older_room_messages_id.as_deref()
                        == Some(deleted_id.as_str())
                    {
                        this.bot_shell.loading_older_room_messages_id = None;
                    }
                    if this.bot_shell.space_target.as_ref()
                        == Some(&BotSpaceTarget::Room(deleted_id))
                    {
                        this.bot_shell.space_target = None;
                        this.bot_shell.selected_room_messages.clear();
                    }
                    this.refresh_bots_snapshot(cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn undo_bot_memory_from_ui(
        &mut self,
        bot_id: BotId,
        journal_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().undo_memory(bot_id, journal_id).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.copy_notice = Some(
                            bot_text(
                                "Memory change undone.",
                                "已撤销记忆变更。",
                                "已復原記憶變更。",
                            )
                            .to_string(),
                        );
                        this.refresh_bot_detail(bid, cx);
                        this.refresh_bots_snapshot(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn forget_bot_memory_from_ui(
        &mut self,
        bot_id: BotId,
        scope: BotMemoryScope,
        topic: Option<String>,
        query: String,
        cx: &mut Context<Self>,
    ) {
        let target = query.trim().to_string();
        if target.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .forget_memory(ForgetBotMemoryRequest {
                    bot_id,
                    scope,
                    topic,
                    target,
                })
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(_))) => {
                        this.bot_shell.copy_notice = Some(
                            bot_text(
                                "Removed matching memory entry.",
                                "已遗忘匹配的记忆条目。",
                                "已遺忘相符的記憶條目。",
                            )
                            .to_string(),
                        );
                        this.refresh_bot_detail(bid, cx);
                        this.refresh_bots_snapshot(cx);
                    }
                    Ok(Ok(None)) => {
                        this.bot_shell.copy_notice = Some(
                            bot_text(
                                "No matching memory lines found.",
                                "未找到匹配的记忆条目。",
                                "未找到相符的記憶條目。",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn import_bot_bundle_from_ui(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let picker_title = bot_text("Import Bot Bundle", "导入 Bot 导出包", "匯入 Bot 匯出套件");
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title(picker_title)
                .add_filter("Vibex Bot Bundle", &["zip", "vibex-bot", "bot"])
                .pick_file()
                .await
            else {
                return Ok::<Option<BotRecord>, String>(None);
            };
            let bytes = read_bot_bundle_import_file(file.path())?;
            let archive_base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            backend
                .bot()
                .import_bundle(archive_base64, None)
                .await
                .map(Some)
                .map_err(|err| err.message)
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(bot))) => {
                        let name = bot.name.clone();
                        let bot_id = bot.id.clone();
                        this.bot_shell.export_notice = Some(bot_text_filled(
                            "Imported bot \"{name}\".",
                            "已导入 Bot「{name}」。",
                            "已匯入 Bot「{name}」。",
                            &[("name", name)],
                        ));
                        this.refresh_bots_snapshot(cx);
                        this.select_bot_space_bot(bot_id, cx);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn hand_over_workspace_to_bot_from_ui(
        &mut self,
        bot_id: BotId,
        workspace_id: WorkspaceId,
        goal: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .hand_over_workspace(HandOverWorkspaceRequest {
                    workspace_id,
                    target: HandOverTarget::ExistingBot { bot_id },
                    goal,
                })
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(outcome)) => {
                        this.bot_shell.copy_notice = Some(bot_text_filled(
                            "Handed workspace over to {name}.",
                            "已将工作区移交给 {name}。",
                            "已將工作區移交給 {name}。",
                            &[("name", outcome.bot.name.clone())],
                        ));
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                        this.load_agent_overview(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn cancel_bot_wait_from_ui(
        &mut self,
        bot_id: BotId,
        wait_id: BotWaitId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let bid = bot_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().cancel_wait(wait_id).await });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                } else {
                    this.refresh_bots_snapshot(cx);
                    this.refresh_bot_detail(bid, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn update_bot_item_status_from_ui(
        &mut self,
        bot_id: BotId,
        item_id: BotItemId,
        status: BotItemStatus,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::NeedsYouItem(item_id.clone());
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::UpdateItemStatus { status },
        );
        cx.notify();

        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_item_status(item_id, status, None)
                .await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid.clone(), cx);
                if this.bot_shell.selected_closed_items_bot_id.as_ref() == Some(&bid) {
                    this.load_bot_closed_items_from_ui(bid, cx);
                }
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn snooze_bot_item_from_ui(
        &mut self,
        bot_id: BotId,
        item_id: BotItemId,
        until_ms: i64,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::NeedsYouItem(item_id.clone());
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        self.bot_shell.action_error = None;
        self.begin_optimistic_bot_card_action(
            suppression_key.clone(),
            OptimisticCardEffect::SnoozeItem { until_ms },
        );
        cx.notify();

        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().snooze_item(item_id, until_ms).await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid.clone(), cx);
                if this.bot_shell.selected_closed_items_bot_id.as_ref() == Some(&bid) {
                    this.load_bot_closed_items_from_ui(bid, cx);
                }
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    fn auto_mark_visible_needs_you_read(&mut self, bot_id: &BotId, cx: &mut Context<Self>) {
        if !self.is_bot_stage_open() {
            return;
        }
        let unread_keys: Vec<String> = self
            .bot_shell
            .statuses
            .iter()
            .find(|s| &s.bot.id == bot_id)
            .map(|status| {
                status
                    .needs_you
                    .iter()
                    .filter(|entry| entry.unread)
                    .map(|entry| entry.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in unread_keys {
            self.mark_bot_inbox_state_inner(
                bot_id.clone(),
                key,
                BotInboxMarkState::Read,
                false,
                cx,
            );
        }
    }

    pub(super) fn mark_bot_inbox_state_from_ui(
        &mut self,
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
        cx: &mut Context<Self>,
    ) {
        self.mark_bot_inbox_state_inner(bot_id, item_key, state, true, cx);
    }

    fn mark_bot_inbox_state_inner(
        &mut self,
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
        clear_error: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let suppression_key = BotCardSuppressionKey::InboxEntry(item_key.clone());
        if self.bot_shell.is_card_action_in_flight(&suppression_key) {
            return;
        }
        let effect = match state {
            BotInboxMarkState::Cleared => OptimisticCardEffect::HideCard,
            BotInboxMarkState::Read => OptimisticCardEffect::SetInboxUnread { unread: false },
            BotInboxMarkState::Unread => OptimisticCardEffect::SetInboxUnread { unread: true },
        };
        if clear_error {
            self.bot_shell.action_error = None;
        }
        self.begin_optimistic_bot_card_action(suppression_key.clone(), effect);
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .mark_inbox_state(bot_id, item_key, state)
                .await
        });
        let key_for_task = suppression_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.card_action_tasks.remove(&key_for_task);
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell
                            .finish_optimistic_card_action_success(&key_for_task);
                    }
                    Ok(Err(err)) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.rollback_optimistic_bot_card_action(&key_for_task);
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bots_snapshot(cx);
                cx.notify();
            });
        });
        self.bot_shell
            .card_action_tasks
            .insert(suppression_key, task);
    }

    pub(super) fn update_bot_suggestion_from_ui(
        &mut self,
        bot_id: BotId,
        suggestion_id: String,
        status: BotSuggestionStatus,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_suggestion(bot_id, suggestion_id, status)
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn load_bot_closed_items_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let requested_id = bot_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().list_items(bot_id, true).await },
            );
        self.bot_shell.closed_items_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(items)) => {
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&requested_id) {
                            let mut closed: Vec<vibex_core::BotItem> = items
                                .into_iter()
                                .filter(|item| !item.status.is_open())
                                .collect();
                            closed.sort_by(|a, b| {
                                b.updated_at_ms
                                    .cmp(&a.updated_at_ms)
                                    .then_with(|| b.number.cmp(&a.number))
                            });
                            closed.truncate(50);
                            this.bot_shell.selected_closed_items = closed;
                            this.bot_shell.selected_closed_items_bot_id = Some(requested_id);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_bot_today_digest_from_ui(
        &mut self,
        bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let requested_id = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().get_today_digest(Some(bot_id), Some(24)).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(digest)) => {
                        if this.bot_shell.selected_bot_id.as_ref() == Some(&requested_id) {
                            this.bot_shell.selected_today_digest = Some(digest);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn run_bot_tidy_up_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let snapshot = backend.bot().memory_snapshot(bot_id.clone()).await?;
            let proposal = build_deterministic_tidy_up_proposal(&snapshot.global_markdown);
            backend.bot().run_tidy_up(bot_id, proposal).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(outcome)) => {
                        this.bot_shell.copy_notice = Some(outcome.summary);
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn ask_bot_btw_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
        question: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = question.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let session_id = session_id
            .or_else(|| self.bot_shell.active_session_id_for_bot(&bot_id))
            .or_else(|| {
                self.bot_shell
                    .linked_sessions
                    .iter()
                    .find(|l| l.bot_id == bot_id)
                    .map(|l| l.session_id.clone())
            });
        let Some(session_id) = session_id else {
            self.bot_shell.action_error = Some(
                bot_text(
                    "Start a conversation with this bot before using /btw.",
                    "请先与该 Bot 开始对话，再使用 /btw 侧问。",
                    "請先與該 Bot 開始對話，再使用 /btw 側問。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        self.bot_shell.action_error = None;
        let target_sid = session_id.clone();
        let task_sid = session_id.clone();
        let request = BotBtwRequest {
            bot_id,
            session_id,
            anchor_sequence: None,
            question: trimmed,
        };
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().ask_btw(request).await });
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.btw_tasks.remove(&target_sid);
                match result {
                    Ok(Ok(response)) => {
                        this.bot_shell
                            .selected_btw_by_session
                            .insert(target_sid, response);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        });
        self.bot_shell.btw_tasks.insert(task_sid, task);
    }

    pub(super) fn collaborate_between_bots_from_ui(
        &mut self,
        from_bot_id: BotId,
        to_bot_id: BotId,
        kind: BotPeerMessageKind,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = message.trim().to_string();
        if trimmed.is_empty() || from_bot_id == to_bot_id {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let from_session_id = self.bot_shell.active_session_id_for_bot(&from_bot_id);
        let title: String = trimmed
            .lines()
            .next()
            .unwrap_or(&trimmed)
            .chars()
            .take(60)
            .collect();
        self.bot_shell.action_error = None;
        let bid = from_bot_id.clone();
        let request = BotPeerCollaborationRequest {
            from_bot_id,
            from_session_id,
            to_bot_id,
            kind,
            title,
            message: trimmed,
            item_id: None,
            prefer_steer: true,
            from_instance_id: None,
            to_instance_id: None,
            envelope: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().collaborate_between_bots(request).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(outcome)) => {
                        this.bot_shell.copy_notice = Some(outcome.note);
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn bot_record_by_id(&self, bot_id: &BotId) -> Option<&BotRecord> {
        self.bot_shell
            .statuses
            .iter()
            .find(|status| status.bot.id == *bot_id)
            .map(|status| &status.bot)
            .or_else(|| self.bot_shell.bots.iter().find(|bot| bot.id == *bot_id))
    }

    pub(super) fn active_bot_managed_session(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<(&BotRecord, &BotManagedSessionSummary)> {
        if !self.ui_state.bot_sidebar.enabled {
            return None;
        }
        let mut paused_match: Option<(&BotRecord, &BotManagedSessionSummary)> = None;
        for status in &self.bot_shell.statuses {
            for managed in &status.managed_sessions {
                if managed.session_id != *session_id {
                    continue;
                }
                match managed.custody_state {
                    BotManagedSessionState::Controlled => {
                        return Some((&status.bot, managed));
                    }
                    BotManagedSessionState::PausedByHuman => {
                        if paused_match.is_none() {
                            paused_match = Some((&status.bot, managed));
                        }
                    }
                    BotManagedSessionState::Released => {}
                }
            }
        }
        paused_match
    }

    fn active_bots_for_handover(&self) -> Vec<BotRecord> {
        if !self.ui_state.bot_sidebar.enabled {
            return Vec::new();
        }
        let mut bots: Vec<BotRecord> = self
            .bot_shell
            .bots
            .iter()
            .filter(|bot| bot.archived_at_ms.is_none())
            .cloned()
            .collect();
        bots.sort_by_key(|bot| bot.name.to_lowercase());
        bots
    }

    fn bot_submenu_choice_item(avatar: BotAvatar, name: String) -> PopupMenuItem {
        let a11y_label = format!("@{name}");
        PopupMenuItem::element(move |_, cx| {
            let (_, _, accent) = inline_tokens::bot_avatar_accent_colors(&avatar, cx);
            h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(
                    h_flex()
                        .size_4()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(inline_tokens::render_bot_avatar_icon(&avatar, px(16.0), cx)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent)
                        .child(format!("@{name}")),
                )
        })
        .accessibility_label(a11y_label)
    }

    fn bot_open_chat_menu_item(avatar: BotAvatar, name: String) -> PopupMenuItem {
        let a11y_label = bot_text_filled(
            "Open @{bot}",
            "去 @{bot} 对话",
            "前往 @{bot} 對話",
            &[("bot", name.clone())],
        );
        let (prefix, suffix) = match bot_locale() {
            BotSpaceLocale::ZhCn => ("去 ", " 对话"),
            BotSpaceLocale::ZhTw => ("前往 ", " 對話"),
            _ => ("Open ", ""),
        };
        PopupMenuItem::element(move |_, cx| {
            let (_, _, accent) = inline_tokens::bot_avatar_accent_colors(&avatar, cx);
            h_flex()
                .w_full()
                .ml(px(-16.0))
                .items_center()
                .gap_2()
                .child(
                    h_flex()
                        .size_4()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(inline_tokens::render_bot_avatar_icon(&avatar, px(16.0), cx)),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .child(prefix)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(accent)
                                .child(format!("@{name}")),
                        )
                        .when(!suffix.is_empty(), |this| this.child(suffix)),
                )
        })
        .accessibility_label(a11y_label)
    }

    pub(super) fn hand_over_session_to_bot_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = HandOverSessionRequest {
            session_id,
            bot_id,
            note: None,
        };
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().hand_over_session(request).await },
            );
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.action_error = None;
                        this.refresh_bots_snapshot(cx);
                        this.notify_sidebar_surface(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn release_managed_session_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .release_managed_session(bot_id, session_id)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.action_error = None;
                        this.refresh_bots_snapshot(cx);
                        this.notify_sidebar_surface(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn resume_managed_session_from_ui(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .resume_managed_session(bot_id, session_id)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.action_error = None;
                        this.refresh_bots_snapshot(cx);
                        this.notify_sidebar_surface(cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn append_bot_session_handover_menu_items(
        mut menu: PopupMenu,
        session_id: VibexSessionId,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let state = entity
            .read_with(cx, |this, _| {
                if !this.ui_state.bot_sidebar.enabled
                    || this.bot_shell.session_to_bot.contains_key(&session_id)
                {
                    return None;
                }
                let active_custody =
                    this.active_bot_managed_session(&session_id)
                        .map(|(bot, managed)| {
                            (
                                bot.id.clone(),
                                bot.name.clone(),
                                bot.avatar.clone(),
                                managed.custody_state,
                            )
                        });
                let bots = this.active_bots_for_handover();
                Some((active_custody, bots))
            })
            .ok()
            .flatten();

        let Some((active_custody, active_bots)) = state else {
            return menu;
        };

        if let Some((owner_bot_id, owner_bot_name, owner_bot_avatar, custody_state)) =
            active_custody
        {
            let open_entity = entity.clone();
            let open_bot_id = owner_bot_id.clone();
            menu = menu.separator().item(
                Self::bot_open_chat_menu_item(owner_bot_avatar, owner_bot_name.clone()).on_click(
                    move |_, _, cx| {
                        let _ = open_entity.update(cx, |this, cx| {
                            this.select_bot_by_id(open_bot_id.clone(), cx);
                        });
                    },
                ),
            );

            if custody_state == BotManagedSessionState::PausedByHuman {
                let resume_entity = entity.clone();
                let resume_bot_id = owner_bot_id.clone();
                let resume_session_id = session_id.clone();
                let resume_label = bot_text_filled(
                    "Resume @{bot} custody",
                    "恢复 @{bot} 托管",
                    "恢復 @{bot} 託管",
                    &[("bot", owner_bot_name.clone())],
                );
                menu = menu.item(
                    PopupMenuItem::new(resume_label)
                        .icon(sidebar_icon("icons/vibex/sparkles.svg"))
                        .on_click(move |_, _, cx| {
                            let _ = resume_entity.update(cx, |this, cx| {
                                this.resume_managed_session_from_ui(
                                    resume_bot_id.clone(),
                                    resume_session_id.clone(),
                                    cx,
                                );
                            });
                        }),
                );
            }

            let release_entity = entity.clone();
            let release_bot_id = owner_bot_id.clone();
            let release_session_id = session_id.clone();
            menu = menu.item(
                PopupMenuItem::new(bot_text("Release custody", "释放托管", "釋放託管"))
                    .icon(Icon::new(IconName::Close))
                    .on_click(move |_, _, cx| {
                        let _ = release_entity.update(cx, |this, cx| {
                            this.release_managed_session_from_ui(
                                release_bot_id.clone(),
                                release_session_id.clone(),
                                cx,
                            );
                        });
                    }),
            );

            let other_bots: Vec<BotRecord> = active_bots
                .into_iter()
                .filter(|bot| bot.id != owner_bot_id)
                .collect();
            if !other_bots.is_empty() {
                let transfer_entity = entity.clone();
                let transfer_session_id = session_id.clone();
                menu = menu.submenu_with_icon(
                    Some(sidebar_icon("icons/vibex/corner-down-right.svg")),
                    bot_text(
                        "Transfer to another Bot",
                        "转交给其他 Bot",
                        "轉交給其他 Bot",
                    ),
                    window,
                    cx,
                    move |mut submenu, _, _| {
                        for target_bot in &other_bots {
                            let target_bot_id = target_bot.id.clone();
                            let target_session_id = transfer_session_id.clone();
                            let click_entity = transfer_entity.clone();
                            submenu = submenu.item(
                                Self::bot_submenu_choice_item(
                                    target_bot.avatar.clone(),
                                    target_bot.name.clone(),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = click_entity.update(cx, |this, cx| {
                                        this.hand_over_session_to_bot_from_ui(
                                            target_bot_id.clone(),
                                            target_session_id.clone(),
                                            cx,
                                        );
                                    });
                                }),
                            );
                        }
                        submenu
                    },
                );
            }
        } else if !active_bots.is_empty() {
            let handover_entity = entity.clone();
            let handover_session_id = session_id;
            menu = menu.separator().submenu_with_icon(
                Some(sidebar_icon("icons/vibex/bot-circle-fill.svg")),
                bot_text("Hand over to Bot", "交给 Bot 托管", "交給 Bot 託管"),
                window,
                cx,
                move |mut submenu, _, _| {
                    for target_bot in &active_bots {
                        let target_bot_id = target_bot.id.clone();
                        let target_session_id = handover_session_id.clone();
                        let click_entity = handover_entity.clone();
                        submenu = submenu.item(
                            Self::bot_submenu_choice_item(
                                target_bot.avatar.clone(),
                                target_bot.name.clone(),
                            )
                            .on_click(move |_, _, cx| {
                                let _ = click_entity.update(cx, |this, cx| {
                                    this.hand_over_session_to_bot_from_ui(
                                        target_bot_id.clone(),
                                        target_session_id.clone(),
                                        cx,
                                    );
                                });
                            }),
                        );
                    }
                    submenu
                },
            );
        }

        menu
    }

    pub(super) fn render_sidebar_bot_session_badge(
        &self,
        session_id: &VibexSessionId,
        cx: &App,
    ) -> Option<AnyElement> {
        let (bot, managed) = self.active_bot_managed_session(session_id)?;
        let (badge_bg, badge_border, bot_accent) =
            inline_tokens::bot_avatar_accent_colors(&bot.avatar, cx);
        let (dot_color, tooltip_text) = match managed.custody_state {
            BotManagedSessionState::Controlled => {
                let copy = match managed.origin {
                    BotManagedSessionOrigin::Created => bot_text_filled(
                        "Created & managed by @{bot}",
                        "由 @{bot} 新建 · 托管中",
                        "由 @{bot} 新建 · 託管中",
                        &[("bot", bot.name.clone())],
                    ),
                    BotManagedSessionOrigin::HandedOver => bot_text_filled(
                        "Managed by @{bot}",
                        "由 @{bot} 托管中",
                        "由 @{bot} 託管中",
                        &[("bot", bot.name.clone())],
                    ),
                };
                (bot_accent, copy)
            }
            BotManagedSessionState::PausedByHuman => (
                cx.theme().warning,
                bot_text_filled(
                    "Taken over by you · @{bot} paused",
                    "你已接管 · @{bot} 已暂停",
                    "你已接管 · @{bot} 已暫停",
                    &[("bot", bot.name.clone())],
                ),
            ),
            BotManagedSessionState::Released => return None,
        };

        Some(
            h_flex()
                .id(format!("sidebar-session-bot-badge-{}", session_id.as_str()))
                .flex_none()
                .items_center()
                .gap(px(3.0))
                .px(px(4.0))
                .py(px(1.5))
                .rounded_full()
                .bg(badge_bg)
                .border_1()
                .border_color(badge_border)
                .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
                .child(inline_tokens::render_bot_avatar_icon(
                    &bot.avatar,
                    px(13.0),
                    cx,
                ))
                .child(div().size(px(5.0)).rounded_full().bg(dot_color))
                .into_any_element(),
        )
    }

    /// Renders the active Bot custody strip docked directly above the composer
    /// input, wearing the same extension shell as the active phone control
    /// strip and queued-message tray.
    pub(super) fn render_bot_session_custody_strip(
        &self,
        session_id: Option<&VibexSessionId>,
        attached_below_extension: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = session_id?;
        let (bot, managed) = self.active_bot_managed_session(session_id)?;
        let bot_id = bot.id.clone();
        let bot_name = bot.name.clone();
        let session_id_owned = session_id.clone();
        let (_, _, bot_accent) = inline_tokens::bot_avatar_accent_colors(&bot.avatar, cx);
        let is_paused = managed.custody_state == BotManagedSessionState::PausedByHuman;

        let (dot_color, status_text) = if is_paused {
            (
                cx.theme().warning,
                bot_text_filled(
                    "You took over this session · @{bot} is paused",
                    "你已接管此会话，@{bot} 已暂停写入",
                    "你已接管此會話，@{bot} 已暫停寫入",
                    &[("bot", bot_name.clone())],
                ),
            )
        } else {
            let copy = match managed.origin {
                BotManagedSessionOrigin::Created => bot_text_filled(
                    "Created and managed by @{bot}",
                    "由 @{bot} 新建并托管中",
                    "由 @{bot} 新建並託管中",
                    &[("bot", bot_name.clone())],
                ),
                BotManagedSessionOrigin::HandedOver => bot_text_filled(
                    "Managed by @{bot}",
                    "由 @{bot} 托管中",
                    "由 @{bot} 託管中",
                    &[("bot", bot_name.clone())],
                ),
            };
            (bot_accent, copy)
        };

        let branch_chip = (managed.workspace_mode == WorkspaceMode::VibexWorktree)
            .then(|| {
                managed
                    .branch_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|b| !b.is_empty())
                    .map(str::to_string)
            })
            .flatten();

        let open_bot_id = bot_id.clone();
        let open_label = bot_text_filled(
            "Open @{bot}",
            "去 @{bot} 对话",
            "前往 @{bot} 對話",
            &[("bot", bot_name)],
        );

        let mut actions = h_flex().flex_none().items_center().gap_1p5().child(
            Button::new(format!("bot-custody-open-{}", session_id_owned.as_str()))
                .xsmall()
                .secondary()
                .label(open_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_bot_by_id(open_bot_id.clone(), cx);
                })),
        );

        if is_paused {
            let resume_bot_id = bot_id.clone();
            let resume_sid = session_id_owned.clone();
            let release_bot_id = bot_id;
            let release_sid = session_id_owned.clone();
            actions = actions
                .child(
                    Button::new(format!("bot-custody-resume-{}", session_id_owned.as_str()))
                        .xsmall()
                        .secondary()
                        .label(bot_text("Resume custody", "恢复托管", "恢復託管"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.resume_managed_session_from_ui(
                                resume_bot_id.clone(),
                                resume_sid.clone(),
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new(format!("bot-custody-end-{}", session_id_owned.as_str()))
                        .xsmall()
                        .ghost()
                        .label(bot_text("End custody", "结束托管", "結束託管"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.release_managed_session_from_ui(
                                release_bot_id.clone(),
                                release_sid.clone(),
                                cx,
                            );
                        })),
                );
        } else {
            let release_bot_id = bot_id;
            let release_sid = session_id_owned.clone();
            actions = actions.child(
                Button::new(format!("bot-custody-release-{}", session_id_owned.as_str()))
                    .xsmall()
                    .secondary()
                    .label(bot_text("Take over & release", "接管并释放", "接管並釋放"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.release_managed_session_from_ui(
                            release_bot_id.clone(),
                            release_sid.clone(),
                            cx,
                        );
                    })),
            );
        }

        Some(
            h_flex()
                .id(format!(
                    "bot-session-custody-strip-{}",
                    session_id_owned.as_str()
                ))
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex_wrap()
                .flex_none()
                .min_h(px(COMPOSER_GOAL_BAR_HEIGHT))
                .items_center()
                .justify_between()
                .gap_2()
                .when(!attached_below_extension, |this| {
                    this.rounded_tl(px(COMPOSER_SURFACE_RADIUS))
                        .rounded_tr(px(COMPOSER_SURFACE_RADIUS))
                })
                .border_1()
                .border_b_0()
                .border_color(if is_paused && !attached_below_extension {
                    cx.theme().warning.opacity(0.38)
                } else {
                    cx.theme().border
                })
                .bg(composer_queue_surface_background(cx.theme().is_dark()))
                .px_3()
                .py_1p5()
                .child(
                    h_flex()
                        .min_w(px(160.0))
                        .flex_1()
                        .items_center()
                        .gap_2()
                        .child(inline_tokens::render_bot_avatar_icon(
                            &bot.avatar,
                            px(16.0),
                            cx,
                        ))
                        .child(div().size(px(6.0)).flex_none().rounded_full().bg(dot_color))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().foreground)
                                .child(status_text),
                        )
                        .when_some(branch_chip, |this, branch| {
                            this.child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_1()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(cx.theme().muted)
                                    .text_color(cx.theme().muted_foreground)
                                    .text_xs()
                                    .child(
                                        sidebar_icon("icons/vibex/git-branch.svg")
                                            .size(px(11.0))
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .child(branch),
                            )
                        }),
                )
                .child(actions)
                .into_any_element(),
        )
    }
}

pub(super) fn bot_delegated_input_attribution(
    provenance: Option<&vibex_core::MessageProvenance>,
) -> Option<(Option<&BotId>, Option<&str>)> {
    let vibex_core::MessageProvenance::DelegatedInput {
        actor_bot_id,
        actor_bot_name,
        ..
    } = provenance?
    else {
        return None;
    };
    let trimmed_name = actor_bot_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if actor_bot_id.is_some() || trimmed_name.is_some() {
        Some((actor_bot_id.as_ref(), trimmed_name))
    } else {
        None
    }
}

impl VibexWorkbench {
    pub(super) fn render_bot_delegated_user_message(
        &self,
        row_id: &str,
        bot_id: Option<&BotId>,
        bot_name: Option<&str>,
        body: AnyElement,
        edge_reactions: Option<BubbleReactions>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bot_record = bot_id.and_then(|bot_id| self.bot_record_by_id(bot_id));
        let display_name = bot_record
            .map(|bot| bot.name.clone())
            .or_else(|| {
                bot_name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Bot".to_string());

        let (bubble_bg, bubble_border, accent_color) = if let Some(bot) = bot_record {
            inline_tokens::bot_avatar_accent_colors(&bot.avatar, cx)
        } else {
            let accent = cx.theme().accent;
            (accent.opacity(0.08), accent.opacity(0.28), accent)
        };

        let avatar_el = if let Some(bot) = bot_record {
            inline_tokens::render_bot_avatar_icon(&bot.avatar, px(14.0), cx)
        } else {
            sidebar_icon("icons/vibex/bot-circle-fill.svg")
                .size(px(14.0))
                .text_color(accent_color)
                .into_any_element()
        };

        let eyebrow_label = bot_text_filled(
            "Sent by @{bot}",
            "由 @{bot} 代发",
            "由 @{bot} 代發",
            &[("bot", display_name)],
        );

        let eyebrow = h_flex()
            .id(format!("bot-delegated-eyebrow-{row_id}"))
            .items_center()
            .gap(px(5.0))
            .px(px(6.0))
            .py(px(1.5))
            .rounded_full()
            .when_some(bot_id.cloned(), |this, click_bot_id| {
                this.cursor_pointer()
                    .hover(|style| style.bg(cx.theme().muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_bot_by_id(click_bot_id.clone(), cx);
                    }))
            })
            .child(avatar_el)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().muted_foreground)
                    .child(eyebrow_label),
            );

        let bubble = Bubble::new()
            .alignment(MessageAlignment::End)
            .flex_shrink(1.0)
            .max_w_full()
            .when_some(edge_reactions, |this, reactions| {
                this.mb(px(USER_MESSAGE_EDGE_REACTION_HANG))
                    .reactions(reactions)
            })
            .content(
                BubbleContent::new()
                    .bg(bubble_bg)
                    .border_1()
                    .border_color(bubble_border)
                    .text_color(cx.theme().foreground)
                    .rounded(px(12.0))
                    .pl(px(10.0))
                    .pr(px(14.0))
                    .py(px(10.0))
                    .text_sm()
                    .line_height(relative(1.5))
                    .shadow_sm()
                    .child(
                        h_flex()
                            .min_w_0()
                            .max_w_full()
                            .items_stretch()
                            .gap(px(10.0))
                            .child(div().w(px(2.5)).flex_none().rounded_full().bg(accent_color))
                            .child(div().min_w_0().flex_1().child(body)),
                    ),
            );

        v_flex()
            .min_w_0()
            .items_end()
            .gap(px(4.0))
            .max_w_full()
            .child(eyebrow)
            .child(bubble)
            .into_any_element()
    }

    pub(super) fn bot_managed_composer_placeholder(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<String> {
        let (bot, managed) = self.active_bot_managed_session(session_id)?;
        if managed.custody_state != BotManagedSessionState::Controlled {
            return None;
        }
        Some(bot_text_filled(
            "Message directly to take over and pause @{bot}",
            "直接输入消息即可接管并暂停 @{bot} 的写入",
            "直接輸入訊息即可接管並暫停 @{bot} 的寫入",
            &[("bot", bot.name.clone())],
        ))
    }
}

fn build_deterministic_tidy_up_proposal(current_markdown: &str) -> BotTidyUpProposal {
    let mut seen_keys = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut removed_duplicates = 0usize;
    let mut last_blank = true;

    for raw in current_markdown.replace('\r', "").lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if !last_blank {
                lines.push(String::new());
                last_blank = true;
            }
            continue;
        }
        last_blank = false;
        if trimmed.starts_with('#') {
            lines.push(raw.trim_end().to_string());
            continue;
        }
        let key = trimmed.trim_start_matches('-').trim().to_lowercase();
        if seen_keys.insert(key) {
            lines.push(raw.trim_end().to_string());
        } else {
            removed_duplicates += 1;
        }
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }

    let mut archived_lines = Vec::new();
    let fact_indices = |buf: &[String]| -> Vec<usize> {
        buf.iter()
            .enumerate()
            .filter_map(|(idx, line)| {
                let t = line.trim();
                (!t.is_empty() && !t.starts_with('#')).then_some(idx)
            })
            .collect()
    };

    let mut indices = fact_indices(&lines);
    if indices.len() > vibex_bot::TIDY_UP_MAX_TARGET_LINES {
        let overflow = indices.len() - vibex_bot::TIDY_UP_MAX_TARGET_LINES;
        let to_archive: HashSet<usize> = indices.drain(..overflow).collect();
        let mut kept = Vec::with_capacity(lines.len());
        for (idx, line) in lines.into_iter().enumerate() {
            if to_archive.contains(&idx) {
                archived_lines.push(line);
            } else {
                kept.push(line);
            }
        }
        lines = kept;
    }

    let mut assembled = lines.join("\n");
    while assembled.len() + usize::from(!assembled.is_empty()) > BOT_MEMORY_MAX_BYTES {
        let Some(first_fact) = fact_indices(&lines).into_iter().next() else {
            break;
        };
        archived_lines.push(lines.remove(first_fact));
        assembled = lines.join("\n");
    }

    let mut notes = Vec::new();
    if removed_duplicates > 0 {
        notes.push(format!("deduplicated {removed_duplicates} line(s)"));
    }
    if !archived_lines.is_empty() {
        notes.push(format!(
            "archived {} overflow line(s)",
            archived_lines.len()
        ));
    }

    BotTidyUpProposal {
        proposed_global_markdown: assembled,
        archived_lines,
        recategorized_count: 0,
        note: (!notes.is_empty()).then(|| notes.join(", ")),
    }
}

fn default_bundle_export_path(file_name: &str) -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let downloads = PathBuf::from(&home).join("Downloads");
        if downloads.is_dir() {
            return downloads.join(file_name);
        }
        return PathBuf::from(home).join("tmp").join(file_name);
    }
    PathBuf::from(file_name)
}

static BOT_BUNDLE_EXPORT_TMP_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

fn rename_bot_bundle_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_exported_bot_bundle_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::ffi::OsString;
    use std::io::Write as _;
    use std::sync::atomic::Ordering;

    let Some(file_name) = dest.file_name().filter(|name| !name.is_empty()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "export destination must include a file name",
        ));
    };
    if let Some(parent) = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = BOT_BUNDLE_EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = dest.with_file_name(tmp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate unique temp file for bot bundle export",
        ));
    };

    let write_result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    if let Err(error) = rename_bot_bundle_replacing(&tmp_path, dest) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    Ok(())
}

fn merge_saved_agent_defaults_for_topic(
    desired: &SessionRuntimeSelection,
    saved_by_agent: &BTreeMap<AgentId, SessionRuntimeSelection>,
    catalog: Option<&SessionRuntimeOptionCatalog>,
) -> Option<SessionRuntimeSelection> {
    let saved = saved_by_agent.get(&desired.agent_id)?;
    let catalog_option = catalog.and_then(|cat| {
        cat.options
            .iter()
            .find(|opt| {
                opt.selection.agent_id == desired.agent_id
                    && opt.selection.auth_source == desired.auth_source
                    && opt.selection.model == desired.model
            })
            .or_else(|| {
                cat.options.iter().find(|opt| {
                    opt.selection.agent_id == desired.agent_id
                        && opt.selection.model == desired.model
                })
            })
    });

    let mut next = desired.clone();
    let mut changed = false;

    if next.mode_id.is_none()
        && let Some(mode) = saved.mode_id.as_deref()
        && catalog_option
            .filter(|opt| !opt.modes.is_empty())
            .map(|opt| opt.modes.iter().any(|v| v.value == mode))
            .unwrap_or(true)
    {
        next.mode_id = Some(mode.to_string());
        changed = true;
    }

    if next.reasoning_effort.is_none()
        && let Some(effort) = saved.reasoning_effort.as_deref()
        && catalog_option
            .filter(|opt| !opt.reasoning_efforts.is_empty())
            .map(|opt| opt.reasoning_efforts.iter().any(|v| v.value == effort))
            .unwrap_or(true)
    {
        next.reasoning_effort = Some(effort.to_string());
        changed = true;
    }

    changed.then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentDelegationId, AgentSessionSafety, BotAutonomyPreset, BotExecutionPolicy,
        BotLookAroundConfig, BotMemoryConfig, BotReplyStyle, BotWait, BotWaitStatus,
        BotWorkerSummary, SessionToolSettings,
    };

    fn sample_bot(bot_id: BotId, paused: bool) -> BotRecord {
        BotRecord {
            id: bot_id,
            slug: "nova".to_string(),
            name: "Nova".to_string(),
            description: String::new(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::default(),
            soul: String::new(),
            soul_sha256: String::new(),
            paused,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: Some(VibexSessionId::new()),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        }
    }

    fn sample_permission_entry(
        bot_id: &BotId,
        request_id: &str,
        created_at_ms: i64,
    ) -> BotNeedsYouEntry {
        BotNeedsYouEntry {
            id: format!("perm:{request_id}"),
            bot_id: bot_id.clone(),
            bot_name: "Nova".to_string(),
            item_id: None,
            item_number: None,
            session_id: VibexSessionId::new(),
            worker_session_id: None,
            title: "Run cargo test".to_string(),
            detail: "Approval required".to_string(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: Some(request_id.to_string()),
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms,
        }
    }

    fn sample_item_entry(
        bot_id: &BotId,
        item_id: &BotItemId,
        created_at_ms: i64,
    ) -> BotNeedsYouEntry {
        BotNeedsYouEntry {
            id: format!("item:{}", item_id.as_str()),
            bot_id: bot_id.clone(),
            bot_name: "Nova".to_string(),
            item_id: Some(item_id.clone()),
            item_number: Some(7),
            session_id: VibexSessionId::new(),
            worker_session_id: None,
            title: "#7 Confirm deployment target".to_string(),
            detail: "Needs your decision".to_string(),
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
            created_at_ms,
        }
    }

    fn sample_offer(offer_id: &str) -> BotOfferCard {
        BotOfferCard {
            offer_id: offer_id.to_string(),
            kind: "grant_project".to_string(),
            title: "Grant access to vibex".to_string(),
            description: "Allow Nova to inspect vibex".to_string(),
            action_label: "Allow".to_string(),
            payload: serde_json::json!({}),
            accepted: false,
            dismissed: false,
            created_at_ms: 0,
            session_id: None,
        }
    }

    fn sample_status(
        bot: BotRecord,
        expression: BotExpressionState,
        needs_you: Vec<BotNeedsYouEntry>,
        pending_offers: Vec<BotOfferCard>,
    ) -> BotStatusSnapshot {
        let unread_count = needs_you.iter().filter(|e| e.unread).count();
        BotStatusSnapshot {
            bot,
            expression,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you,
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count,
            first_look: None,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers,
        }
    }

    fn sample_open_item(
        bot_id: &BotId,
        item_id: &BotItemId,
        status: BotItemStatus,
        updated_at_ms: i64,
    ) -> BotItem {
        BotItem {
            id: item_id.clone(),
            bot_id: bot_id.clone(),
            number: 7,
            title: "Confirm deployment target".to_string(),
            summary: None,
            status,
            origin_session_id: None,
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: 1_000,
            updated_at_ms,
        }
    }

    #[test]
    fn optimistic_permission_collapse_prevents_stale_bounce_and_rolls_back_on_error() {
        let bot_id = BotId::new();
        let no_running_homes = HashSet::new();
        let perm_entry = sample_permission_entry(&bot_id, "req-allow-1", 2_000);
        let mut status = sample_status(
            sample_bot(bot_id.clone(), false),
            BotExpressionState::NeedsYou,
            vec![perm_entry.clone()],
            Vec::new(),
        );
        status.active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: bot_id.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: None,
            project_id: None,
            workspace_id: None,
            title: "Worker".to_string(),
            status: "running".to_string(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 2_000,
        });

        let mut shell = BotShellState {
            statuses: vec![status.clone()],
            needs_you: vec![perm_entry.clone()],
            ..Default::default()
        };

        // Suppose snapshot generation 1 is already in flight before user clicks Allow.
        let gen1 = shell.begin_snapshot_sync().expect("start gen 1");
        assert_eq!(gen1, 1);

        let key = BotCardSuppressionKey::PermissionRequest("req-allow-1".to_string());
        shell.begin_optimistic_card_action(
            key.clone(),
            OptimisticCardEffect::HideCard,
            &no_running_homes,
        );

        // Immediately removed locally, unread count drops to 0, expression downgrades to Working.
        assert!(shell.needs_you.is_empty());
        assert!(shell.statuses[0].needs_you.is_empty());
        assert_eq!(shell.statuses[0].unread_count, 0);
        assert_eq!(shell.statuses[0].expression, BotExpressionState::Working);
        assert!(shell.is_card_action_in_flight(&key));
        assert_eq!(
            shell.active_suppressed_permission_request_ids(),
            vec!["req-allow-1".to_string()]
        );

        // Stale snapshot from gen 1 arrives while mutation is still in flight -> filtered out.
        let mut stale_statuses = vec![status.clone()];
        let mut stale_needs_you = vec![perm_entry.clone()];
        shell.filter_snapshot_with_suppressions(
            &mut stale_statuses,
            &mut stale_needs_you,
            gen1,
            &no_running_homes,
        );
        assert!(stale_needs_you.is_empty());
        assert!(stale_statuses[0].needs_you.is_empty());
        assert_eq!(stale_statuses[0].unread_count, 0);
        assert_eq!(stale_statuses[0].expression, BotExpressionState::Working);

        // Mutation succeeds while gen 1 is still in flight -> suppression stays active for gen 1
        // until post-mutation gen 2 completes.
        shell.finish_optimistic_card_action_success(&key);
        assert!(!shell.is_card_action_in_flight(&key));
        assert_eq!(
            shell.active_suppressed_permission_request_ids(),
            vec!["req-allow-1".to_string()]
        );
        assert!(shell.begin_snapshot_sync().is_none()); // marks sync_pending = true

        let mut stale_after_ok_statuses = vec![status.clone()];
        let mut stale_after_ok_needs_you = vec![perm_entry.clone()];
        shell.filter_snapshot_with_suppressions(
            &mut stale_after_ok_statuses,
            &mut stale_after_ok_needs_you,
            gen1,
            &no_running_homes,
        );
        assert!(
            stale_after_ok_needs_you.is_empty(),
            "stale pre-mutation snapshot must not bounce card back after mutation settled"
        );
        assert!(stale_after_ok_statuses[0].needs_you.is_empty());

        // Completing gen 1 triggers follow-up gen 2; gen 2 expires the settled suppression.
        assert!(shell.complete_snapshot_sync(gen1));
        let gen2 = shell.begin_snapshot_sync().expect("start gen 2");
        assert_eq!(gen2, 2);
        let mut fresh_statuses = vec![status.clone()];
        let mut fresh_needs_you = vec![perm_entry.clone()];
        shell.filter_snapshot_with_suppressions(
            &mut fresh_statuses,
            &mut fresh_needs_you,
            gen2,
            &no_running_homes,
        );
        assert_eq!(
            fresh_needs_you.len(),
            1,
            "generation >= min_sync_generation must trust authoritative backend snapshot"
        );
        assert!(!shell.complete_snapshot_sync(gen2));
        assert!(shell.active_suppressed_permission_request_ids().is_empty());

        // Now test real error rollback + Waiting/Idle expression downgrade.
        let perm2 = sample_permission_entry(&bot_id, "req-fail-2", 3_000);
        let mut waiting_status = sample_status(
            sample_bot(bot_id.clone(), false),
            BotExpressionState::NeedsYou,
            vec![perm2.clone()],
            Vec::new(),
        );
        waiting_status.pending_waits.push(BotWait {
            id: BotWaitId::new(),
            bot_id: bot_id.clone(),
            session_id: VibexSessionId::new(),
            item_id: None,
            kind: BotWaitKind::CheckBack,
            trigger: serde_json::json!({}),
            prompt: "Check CI".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: 9_000,
            status: BotWaitStatus::Pending,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        shell.statuses = vec![waiting_status];
        shell.needs_you = vec![perm2];

        let fail_key = BotCardSuppressionKey::PermissionRequest("req-fail-2".to_string());
        shell.begin_optimistic_card_action(
            fail_key.clone(),
            OptimisticCardEffect::HideCard,
            &no_running_homes,
        );
        assert!(shell.needs_you.is_empty());
        assert_eq!(shell.statuses[0].expression, BotExpressionState::Waiting);

        // Backend returns a real error -> immediate rollback restores card, unread_count, NeedsYou.
        shell.rollback_optimistic_card_action(&fail_key, &no_running_homes);
        assert!(!shell.is_card_action_in_flight(&fail_key));
        assert_eq!(shell.needs_you.len(), 1);
        assert_eq!(shell.statuses[0].needs_you.len(), 1);
        assert_eq!(shell.statuses[0].unread_count, 1);
        assert_eq!(shell.statuses[0].expression, BotExpressionState::NeedsYou);
    }

    #[test]
    fn optimistic_item_and_offer_collapse_prevent_bounce_and_rollback_on_error() {
        let bot_id = BotId::new();
        let no_running_homes = HashSet::new();
        let item_id = BotItemId::new();
        let item_entry = sample_item_entry(&bot_id, &item_id, 4_000);
        let offer = sample_offer("offer-grant-1");
        let status = sample_status(
            sample_bot(bot_id.clone(), false),
            BotExpressionState::NeedsYou,
            vec![item_entry.clone()],
            vec![offer.clone()],
        );

        let mut shell = BotShellState {
            statuses: vec![status.clone()],
            needs_you: vec![item_entry.clone()],
            ..Default::default()
        };

        let item_key = BotCardSuppressionKey::NeedsYouItem(item_id);
        let offer_key = BotCardSuppressionKey::Offer {
            bot_id: bot_id.clone(),
            offer_id: "offer-grant-1".to_string(),
        };

        shell.begin_optimistic_card_action(
            item_key.clone(),
            OptimisticCardEffect::HideCard,
            &no_running_homes,
        );
        shell.begin_optimistic_card_action(
            offer_key.clone(),
            OptimisticCardEffect::HideCard,
            &no_running_homes,
        );

        assert!(shell.needs_you.is_empty());
        assert!(shell.statuses[0].needs_you.is_empty());
        assert!(shell.statuses[0].pending_offers.is_empty());
        assert_eq!(shell.statuses[0].unread_count, 0);
        assert_eq!(shell.statuses[0].expression, BotExpressionState::Idle);

        // Stale snapshot cannot bring either card back while in flight.
        let mut stale_statuses = vec![status];
        let mut stale_needs_you = vec![item_entry];
        shell.filter_snapshot_with_suppressions(
            &mut stale_statuses,
            &mut stale_needs_you,
            1,
            &no_running_homes,
        );
        assert!(stale_needs_you.is_empty());
        assert!(stale_statuses[0].needs_you.is_empty());
        assert!(stale_statuses[0].pending_offers.is_empty());
        assert_eq!(stale_statuses[0].expression, BotExpressionState::Idle);

        // Rolling back both restores both cards and Bot expression.
        shell.rollback_optimistic_card_action(&item_key, &no_running_homes);
        shell.rollback_optimistic_card_action(&offer_key, &no_running_homes);
        assert_eq!(shell.needs_you.len(), 1);
        assert_eq!(shell.statuses[0].needs_you.len(), 1);
        assert_eq!(shell.statuses[0].pending_offers.len(), 1);
        assert_eq!(shell.statuses[0].unread_count, 1);
        assert_eq!(shell.statuses[0].expression, BotExpressionState::NeedsYou);
    }

    #[test]
    fn optimistic_snooze_and_item_status_patch_open_items_and_roll_back() {
        let bot_id = BotId::new();
        let no_running_homes = HashSet::new();
        let item_id = BotItemId::new();
        let item_entry = sample_item_entry(&bot_id, &item_id, 4_000);
        let open_item = sample_open_item(&bot_id, &item_id, BotItemStatus::NeedsYou, 4_000);
        let mut status = sample_status(
            sample_bot(bot_id.clone(), false),
            BotExpressionState::NeedsYou,
            vec![item_entry.clone()],
            Vec::new(),
        );
        status.open_items.push(open_item.clone());

        let mut shell = BotShellState {
            statuses: vec![status.clone()],
            needs_you: vec![item_entry.clone()],
            ..Default::default()
        };

        // 1. Snooze hides Needs-You entry and immediately marks open_item as snoozed.
        let key = BotCardSuppressionKey::NeedsYouItem(item_id.clone());
        shell.begin_optimistic_card_action(
            key.clone(),
            OptimisticCardEffect::SnoozeItem { until_ms: 99_000 },
            &no_running_homes,
        );
        assert!(shell.needs_you.is_empty());
        assert!(shell.statuses[0].needs_you.is_empty());
        assert_eq!(shell.statuses[0].open_items.len(), 1);
        assert_eq!(
            shell.statuses[0].open_items[0].snoozed_until_ms,
            Some(99_000)
        );

        let mut stale_statuses = vec![status.clone()];
        let mut stale_needs_you = vec![item_entry.clone()];
        shell.filter_snapshot_with_suppressions(
            &mut stale_statuses,
            &mut stale_needs_you,
            1,
            &no_running_homes,
        );
        assert!(stale_needs_you.is_empty());
        assert_eq!(
            stale_statuses[0].open_items[0].snoozed_until_ms,
            Some(99_000)
        );

        shell.rollback_optimistic_card_action(&key, &no_running_homes);
        assert_eq!(shell.statuses[0].open_items[0].snoozed_until_ms, None);
        assert_eq!(shell.statuses[0].needs_you.len(), 1);

        // 2. UpdateItemStatus(Done) removes from both needs_you and open_items,
        // and rolls back cleanly (e.g. if close guard rejects closing).
        shell.begin_optimistic_card_action(
            key.clone(),
            OptimisticCardEffect::UpdateItemStatus {
                status: BotItemStatus::Done,
            },
            &no_running_homes,
        );
        assert!(shell.needs_you.is_empty());
        assert!(shell.statuses[0].needs_you.is_empty());
        assert!(shell.statuses[0].open_items.is_empty());

        let mut stale_done_statuses = vec![status.clone()];
        let mut stale_done_needs_you = vec![item_entry.clone()];
        shell.filter_snapshot_with_suppressions(
            &mut stale_done_statuses,
            &mut stale_done_needs_you,
            1,
            &no_running_homes,
        );
        assert!(stale_done_needs_you.is_empty());
        assert!(stale_done_statuses[0].open_items.is_empty());

        shell.rollback_optimistic_card_action(&key, &no_running_homes);
        assert_eq!(shell.statuses[0].open_items.len(), 1);
        assert_eq!(shell.statuses[0].open_items[0].id, item_id);
        assert_eq!(shell.statuses[0].needs_you.len(), 1);

        // 3. Non-terminal UpdateItemStatus(Waiting) updates open_items status in place.
        shell.begin_optimistic_card_action(
            key.clone(),
            OptimisticCardEffect::UpdateItemStatus {
                status: BotItemStatus::Waiting,
            },
            &no_running_homes,
        );
        assert!(shell.statuses[0].needs_you.is_empty());
        assert_eq!(shell.statuses[0].open_items.len(), 1);
        assert_eq!(
            shell.statuses[0].open_items[0].status,
            BotItemStatus::Waiting
        );
        shell.rollback_optimistic_card_action(&key, &no_running_homes);
        assert_eq!(
            shell.statuses[0].open_items[0].status,
            BotItemStatus::NeedsYou
        );
    }

    #[test]
    fn optimistic_inbox_mark_read_and_cleared_update_unread_and_roll_back() {
        let bot_id = BotId::new();
        let no_running_homes = HashSet::new();
        let perm_entry = sample_permission_entry(&bot_id, "req-inbox-1", 5_000);
        let status = sample_status(
            sample_bot(bot_id.clone(), false),
            BotExpressionState::NeedsYou,
            vec![perm_entry.clone()],
            Vec::new(),
        );
        let mut shell = BotShellState {
            statuses: vec![status.clone()],
            needs_you: vec![perm_entry.clone()],
            ..Default::default()
        };

        let inbox_key = BotCardSuppressionKey::InboxEntry(perm_entry.id.clone());

        // Mark Read keeps entry visible while clearing unread count immediately.
        shell.begin_optimistic_card_action(
            inbox_key.clone(),
            OptimisticCardEffect::SetInboxUnread { unread: false },
            &no_running_homes,
        );
        assert_eq!(shell.needs_you.len(), 1);
        assert!(!shell.needs_you[0].unread);
        assert_eq!(shell.statuses[0].needs_you.len(), 1);
        assert!(!shell.statuses[0].needs_you[0].unread);
        assert_eq!(shell.statuses[0].unread_count, 0);
        assert!(shell.active_suppressed_permission_request_ids().is_empty());

        // Stale snapshot with unread=true is patched to unread=false.
        let mut stale_statuses = vec![status.clone()];
        let mut stale_needs_you = vec![perm_entry.clone()];
        shell.filter_snapshot_with_suppressions(
            &mut stale_statuses,
            &mut stale_needs_you,
            1,
            &no_running_homes,
        );
        assert!(!stale_needs_you[0].unread);
        assert_eq!(stale_statuses[0].unread_count, 0);

        // Rollback restores unread=true and unread_count=1.
        shell.rollback_optimistic_card_action(&inbox_key, &no_running_homes);
        assert!(shell.needs_you[0].unread);
        assert!(shell.statuses[0].needs_you[0].unread);
        assert_eq!(shell.statuses[0].unread_count, 1);

        // Mark Cleared hides entry and suppresses matching permission avatar state.
        shell.begin_optimistic_card_action(
            inbox_key.clone(),
            OptimisticCardEffect::HideCard,
            &no_running_homes,
        );
        assert!(shell.needs_you.is_empty());
        assert!(shell.statuses[0].needs_you.is_empty());
        assert_eq!(shell.statuses[0].unread_count, 0);
        assert_eq!(
            shell.active_suppressed_permission_request_ids(),
            vec!["req-inbox-1".to_string()]
        );

        shell.rollback_optimistic_card_action(&inbox_key, &no_running_homes);
        assert_eq!(shell.needs_you.len(), 1);
        assert_eq!(shell.statuses[0].needs_you.len(), 1);
        assert_eq!(shell.statuses[0].unread_count, 1);
    }

    #[test]
    fn running_home_session_and_expression_event_guard_prevent_flashes() {
        let bot_id = BotId::new();
        let running_homes = HashSet::from([bot_id.clone()]);
        let perm_entry = sample_permission_entry(&bot_id, "req-home-1", 6_000);
        let status = sample_status(
            sample_bot(bot_id.clone(), false),
            BotExpressionState::NeedsYou,
            vec![perm_entry.clone()],
            Vec::new(),
        );
        let mut shell = BotShellState {
            statuses: vec![status.clone()],
            needs_you: vec![perm_entry.clone()],
            ..Default::default()
        };

        let key = BotCardSuppressionKey::PermissionRequest("req-home-1".to_string());
        shell.begin_optimistic_card_action(
            key.clone(),
            OptimisticCardEffect::HideCard,
            &running_homes,
        );

        // Active home session downgrades expression to Working (not Idle).
        assert_eq!(shell.statuses[0].expression, BotExpressionState::Working);

        // Stale BotExpressionChanged(NeedsYou) event is rejected while suppressed & empty.
        assert!(
            !shell.should_apply_expression_event(&shell.statuses[0], BotExpressionState::NeedsYou)
        );
        assert!(
            shell.should_apply_expression_event(&shell.statuses[0], BotExpressionState::Working)
        );

        // Once settled with no in-flight sync, subsequent NeedsYou events apply normally.
        shell.finish_optimistic_card_action_success(&key);
        assert!(
            shell.should_apply_expression_event(&shell.statuses[0], BotExpressionState::NeedsYou)
        );
    }

    #[test]
    fn sidebar_mode_tabs_uses_filling_space_segmented_tab_bar() {
        let source = include_str!("bot_wiring.rs");
        let tabs = source
            .split_once("    pub(super) fn render_sidebar_mode_tabs(")
            .and_then(|(_, tail)| {
                tail.split_once("\n    /// Switches the workbench into the `Bots` tab.")
            })
            .map(|(body, _)| body)
            .expect("render_sidebar_mode_tabs should remain inspectable");
        assert!(tabs.contains("TabBar::new(\"sidebar-mode-tabs\")"));
        assert!(tabs.contains(".w_full()"));
        assert!(tabs.contains(".segmented()"));
        assert!(tabs.contains(".selected_index(selected_index)"));
        assert!(tabs.contains("tab_order.selected_index(bot_mode)"));
        assert!(tabs.contains("SidebarModeTabOrder::BotsFirst"));
        assert!(tabs.contains(".bot_mode_for_index(*index)"));
        assert!(tabs.contains(".flex_1()"));
        assert!(tabs.contains("this.exit_bot_mode(cx)"));
        assert!(tabs.contains("this.enter_bot_mode(cx)"));
        assert!(!tabs.contains(".prefix("));
    }

    #[test]
    fn refresh_bots_snapshot_coalesces_in_flight_and_resets_on_backend_switch() {
        let mut shell = BotShellState::default();
        let no_running_homes = HashSet::new();

        // First call starts generation 1.
        assert_eq!(shell.begin_snapshot_sync(), Some(1));
        assert!(shell.sync_in_flight);
        assert!(!shell.sync_pending);

        // Repeated calls while in flight coalesce into a single pending dirty flag
        // instead of dropping the active task and bumping the generation.
        assert_eq!(shell.begin_snapshot_sync(), None);
        assert_eq!(shell.begin_snapshot_sync(), None);
        assert_eq!(shell.begin_snapshot_sync(), None);
        assert!(shell.sync_in_flight);
        assert!(shell.sync_pending);
        assert_eq!(shell.sync_generation, 1);

        // Completing generation 1 requests exactly one follow-up refresh.
        assert!(shell.complete_snapshot_sync(1));
        assert!(!shell.sync_in_flight);
        assert!(!shell.sync_pending);

        // Follow-up starts generation 2 and completes cleanly without further reruns.
        assert_eq!(shell.begin_snapshot_sync(), Some(2));
        assert!(!shell.complete_snapshot_sync(2));
        assert!(!shell.sync_in_flight);
        assert!(!shell.sync_pending);

        // Backend switch resets in-flight flags, dirty flag, suppressions, and invalidates
        // any stale generation completion callback.
        assert_eq!(shell.begin_snapshot_sync(), Some(3));
        assert_eq!(shell.begin_snapshot_sync(), None);
        shell.begin_optimistic_card_action(
            BotCardSuppressionKey::PermissionRequest("req-switch".to_string()),
            OptimisticCardEffect::HideCard,
            &no_running_homes,
        );
        shell.reset_for_backend_switch();

        assert!(!shell.sync_in_flight);
        assert!(!shell.sync_pending);
        assert!(
            !shell.is_card_action_in_flight(&BotCardSuppressionKey::PermissionRequest(
                "req-switch".to_string(),
            ))
        );
        // Outdated generation 3 completion is ignored after backend switch.
        assert!(!shell.complete_snapshot_sync(3));
        assert_eq!(shell.begin_snapshot_sync(), Some(5));
    }

    #[test]
    fn bot_session_control_sets_track_origins_custody_and_live_events() {
        let bot_id = BotId::new();
        let project_id = ProjectId::parse("project_bot_ctrl").expect("project id");
        let workspace_id = WorkspaceId::new();
        let worker_active_sid = VibexSessionId::parse("session_worker_active").expect("worker sid");
        let bot_active_sid = VibexSessionId::parse("session_bot_active").expect("active sid");
        let bot_paused_sid = VibexSessionId::parse("session_bot_paused").expect("paused sid");
        let user_handed_sid = VibexSessionId::parse("session_user_handed").expect("handed sid");
        let plain_user_sid = VibexSessionId::parse("session_plain_user").expect("plain sid");

        let bot = sample_bot(bot_id.clone(), false);
        let mut status = sample_status(bot, BotExpressionState::Idle, Vec::new(), Vec::new());

        let make_summary =
            |sid: &VibexSessionId,
             origin: BotManagedSessionOrigin,
             state: BotManagedSessionState| BotManagedSessionSummary {
                bot_id: bot_id.clone(),
                bot_name: "Bot".to_string(),
                bot_avatar: BotAvatar::default(),
                session_id: sid.clone(),
                project_id: project_id.clone(),
                project_name: "Repo".to_string(),
                workspace_id: workspace_id.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                branch_name: None,
                title: "Task".to_string(),
                session_state: AgentSessionState::Idle,
                origin,
                custody_state: state,
                keep_open: false,
                needs_attention: false,
                item_id: None,
                item_number: None,
                created_at_ms: 1,
                updated_at_ms: 2,
            };

        status.managed_sessions = vec![
            make_summary(
                &bot_active_sid,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Controlled,
            ),
            make_summary(
                &bot_paused_sid,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::PausedByHuman,
            ),
            make_summary(
                &user_handed_sid,
                BotManagedSessionOrigin::HandedOver,
                BotManagedSessionState::Controlled,
            ),
        ];
        status.active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: bot_id.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: Some(worker_active_sid.clone()),
            project_id: Some(project_id.clone()),
            workspace_id: Some(workspace_id.clone()),
            title: "Worker".to_string(),
            status: "running".to_string(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 2,
        });

        let mut shell = BotShellState {
            statuses: vec![status],
            ..Default::default()
        };
        assert!(shell.rebuild_session_control_sets());
        assert!(!shell.rebuild_session_control_sets());

        assert!(shell.has_any_bot_linked_sessions());
        // Active delegated worker session is Bot-created and Bot-controlled.
        assert_eq!(
            shell.session_control_kind(&worker_active_sid),
            SidebarSessionControlKind::from_bot_flags(true, true),
        );
        // Bot-created controlled session is Bot-created and Bot-controlled.
        assert_eq!(
            shell.session_control_kind(&bot_active_sid),
            SidebarSessionControlKind::from_bot_flags(true, true),
        );
        // Bot-created paused session stays Bot-created, and returns to user control.
        assert_eq!(
            shell.session_control_kind(&bot_paused_sid),
            SidebarSessionControlKind::from_bot_flags(true, false),
        );
        // User-created handed-over controlled session is NOT Bot-created, IS Bot-controlled.
        assert_eq!(
            shell.session_control_kind(&user_handed_sid),
            SidebarSessionControlKind::from_bot_flags(false, true),
        );
        // Unrelated user session is plain user-controlled.
        assert_eq!(
            shell.session_control_kind(&plain_user_sid),
            SidebarSessionControlKind::user_only(),
        );

        let make_record =
            |sid: &VibexSessionId,
             origin: BotManagedSessionOrigin,
             state: BotManagedSessionState| BotManagedSessionRecord {
                bot_id: bot_id.clone(),
                session_id: sid.clone(),
                project_id: project_id.clone(),
                workspace_id: workspace_id.clone(),
                origin,
                state,
                keep_open: false,
                item_id: None,
                note: None,
                created_at_ms: 1,
                updated_at_ms: 3,
            };

        // Live event: user reclaims the handed-over session (Released) -> plain user session again.
        assert!(shell.apply_managed_session_event(&make_record(
            &user_handed_sid,
            BotManagedSessionOrigin::HandedOver,
            BotManagedSessionState::Released,
        )));
        assert_eq!(
            shell.session_control_kind(&user_handed_sid),
            SidebarSessionControlKind::user_only(),
        );

        // Live event: Bot resumes the paused Bot-created session -> Bot-controlled again.
        assert!(shell.apply_managed_session_event(&make_record(
            &bot_paused_sid,
            BotManagedSessionOrigin::Created,
            BotManagedSessionState::Controlled,
        )));
        assert_eq!(
            shell.session_control_kind(&bot_paused_sid),
            SidebarSessionControlKind::from_bot_flags(true, true),
        );

        // Backend switch clears the cached sets and marks the snapshot stale
        // even while previous-runtime `statuses` remain populated.
        shell.reset_for_backend_switch();
        assert!(shell.snapshot_stale_after_switch);
        assert!(shell.is_awaiting_backend_snapshot());
        assert!(!shell.has_any_bot_linked_sessions());
        assert_eq!(
            shell.session_control_kind(&bot_active_sid),
            SidebarSessionControlKind::user_only(),
        );

        // An incremental event arriving before the incoming backend's snapshot
        // lands must not resurrect previous-backend sessions from stale `statuses`.
        let incoming_sid = VibexSessionId::parse("session_incoming_bot").expect("incoming sid");
        assert!(shell.apply_managed_session_event(&make_record(
            &incoming_sid,
            BotManagedSessionOrigin::Created,
            BotManagedSessionState::Controlled,
        )));
        assert_eq!(
            shell.session_control_kind(&incoming_sid),
            SidebarSessionControlKind::from_bot_flags(true, true),
        );
        assert_eq!(
            shell.session_control_kind(&bot_active_sid),
            SidebarSessionControlKind::user_only(),
        );
    }

    #[test]
    fn bot_shell_action_error_revision_bumps_and_formats_backend_error_code() {
        let mut shell = BotShellState::default();
        assert_eq!(shell.action_error_revision, 0);

        let err = vibex_backend::BackendError::new(
            vibex_backend::BackendErrorKind::Failed,
            "acp_restore_fresh_allowed",
            "message submission could not be prepared for dispatch",
        );
        let formatted = format_bot_backend_error(&err);
        assert_eq!(
            formatted,
            "acp_restore_fresh_allowed: message submission could not be prepared for dispatch"
        );
        shell.set_action_error(formatted.clone());
        assert_eq!(shell.action_error.as_deref(), Some(formatted.as_str()));
        assert_eq!(shell.action_error_revision, 1);

        // Setting the exact same error text again still advances the revision.
        shell.action_error = None;
        shell.set_action_error(formatted);
        assert_eq!(shell.action_error_revision, 2);

        // Already-prefixed or code-free messages are not duplicated.
        let dup = vibex_backend::BackendError::new(
            vibex_backend::BackendErrorKind::Failed,
            "bot_paused",
            "bot_paused: automated turns are skipped",
        );
        assert_eq!(
            format_bot_backend_error(&dup),
            "bot_paused: automated turns are skipped"
        );
    }

    #[test]
    fn bot_for_session_checks_home_sessions_by_bot_before_detail_refresh() {
        let mut shell = BotShellState::default();
        let bot_id = BotId::new();
        let bot = sample_bot(bot_id.clone(), false);
        let home_sid = bot.home_session_id.clone().expect("home session");
        let topic_sid = VibexSessionId::new();
        let unrelated_sid = VibexSessionId::new();

        shell.bots.push(bot);
        // Intentionally populate ONLY `home_sessions_by_bot` (not `session_to_bot`
        // or `linked_sessions`) to verify the lookup gap before `refresh_bot_detail`.
        shell.home_sessions_by_bot.insert(
            bot_id.clone(),
            vec![BotHomeSessionSummary {
                bot_id: bot_id.clone(),
                session_id: topic_sid.clone(),
                is_home: false,
                title: "Side topic".to_string(),
                message_count: 0,
                preview: None,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                state: AgentSessionState::Idle,
                unread_count: 0,
                pending_attention_count: 0,
                archived_at_ms: None,
                pending_context_reset_at_ms: None,
            }],
        );

        assert_eq!(
            shell.bot_for_session(&home_sid).map(|b| &b.id),
            Some(&bot_id)
        );
        assert_eq!(
            shell.bot_for_session(&topic_sid).map(|b| &b.id),
            Some(&bot_id)
        );
        assert!(shell.bot_for_session(&unrelated_sid).is_none());
    }

    #[test]
    fn merge_saved_agent_defaults_for_topic_fills_missing_valid_fields_only() {
        let ag_agent = AgentId::parse("antigravity").expect("agent id");
        let auth_ctx = vibex_core::AgentAuthContextId::new();
        let mut desired =
            SessionRuntimeSelection::agent_default(ag_agent.clone(), auth_ctx.clone());
        desired.mode_id = None;
        desired.reasoning_effort = None;

        let mut saved = desired.clone();
        saved.mode_id = Some("yolo".to_string());
        saved.reasoning_effort = Some("high".to_string());
        let mut saved_by_agent = BTreeMap::new();
        saved_by_agent.insert(ag_agent.clone(), saved);

        let catalog = SessionRuntimeOptionCatalog {
            revision: 1,
            agents: Vec::new(),
            auth_sources: Vec::new(),
            options: vec![vibex_core::SessionRuntimeOption {
                selection: desired.clone(),
                agent_label: "Antigravity".to_string(),
                auth_source_label: "Default".to_string(),
                model_label: "Default".to_string(),
                reasoning_efforts: vec![vibex_core::SessionConfigValue {
                    value: "high".to_string(),
                    label: None,
                }],
                modes: vec![
                    vibex_core::SessionConfigValue {
                        value: "ask".to_string(),
                        label: None,
                    },
                    vibex_core::SessionConfigValue {
                        value: "yolo".to_string(),
                        label: None,
                    },
                ],
                features: Vec::new(),
                availability: vibex_core::RuntimeOptionAvailability::Available,
                member_count: 1,
                auto_routes: false,
            }],
        };

        let merged =
            merge_saved_agent_defaults_for_topic(&desired, &saved_by_agent, Some(&catalog))
                .expect("should inherit saved yolo/high");
        assert_eq!(merged.mode_id.as_deref(), Some("yolo"));
        assert_eq!(merged.reasoning_effort.as_deref(), Some("high"));

        // Already configured desired runtime returns None (no redundant RPC).
        let mut explicit = desired.clone();
        explicit.mode_id = Some("ask".to_string());
        explicit.reasoning_effort = Some("high".to_string());
        assert!(
            merge_saved_agent_defaults_for_topic(&explicit, &saved_by_agent, Some(&catalog))
                .is_none()
        );

        // Disallowed saved mode is ignored.
        let mut invalid_saved = desired.clone();
        invalid_saved.mode_id = Some("unsupported".to_string());
        let mut invalid_map = BTreeMap::new();
        invalid_map.insert(ag_agent, invalid_saved);
        assert!(
            merge_saved_agent_defaults_for_topic(&desired, &invalid_map, Some(&catalog)).is_none()
        );
    }

    #[test]
    fn sync_home_session_snapshot_updates_cached_topic_title_and_state() {
        let mut shell = BotShellState::default();
        let bot_id = BotId::new();
        let topic_sid = VibexSessionId::new();
        let other_sid = VibexSessionId::new();
        let summary = vibex_core::BotHomeSessionSummary {
            bot_id: bot_id.clone(),
            session_id: topic_sid.clone(),
            title: "Nova Topic".to_string(),
            is_home: false,
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 0,
            preview: None,
            created_at_ms: 100,
            updated_at_ms: 100,
            archived_at_ms: None,
            pending_context_reset_at_ms: None,
        };
        shell
            .home_sessions_by_bot
            .insert(bot_id.clone(), vec![summary.clone()]);
        shell.selected_home_sessions = vec![summary];

        let mut updated = AgentSession {
            id: topic_sid.clone(),
            project_id: vibex_core::ProjectId::new(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/tmp/bot-home".to_string(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("claude").unwrap(),
            title: "Investigate WAL stall".to_string(),
            state: AgentSessionState::Running,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: vibex_core::SessionToolSettings::default(),
            created_at_ms: 100,
            updated_at_ms: 250,
            last_message_at_ms: 300,
            archived_at_ms: None,
            deleted_at_ms: None,
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        assert!(shell.sync_home_session_snapshot(&updated));
        assert_eq!(
            shell.home_sessions_by_bot[&bot_id][0].title,
            "Investigate WAL stall"
        );
        assert_eq!(
            shell.home_sessions_by_bot[&bot_id][0].state,
            AgentSessionState::Running
        );
        assert_eq!(shell.home_sessions_by_bot[&bot_id][0].updated_at_ms, 300);
        assert_eq!(
            shell.selected_home_sessions[0].title,
            "Investigate WAL stall"
        );
        assert_eq!(shell.selected_home_sessions[0].updated_at_ms, 300);

        // Repeat with identical snapshot is a no-op.
        assert!(!shell.sync_home_session_snapshot(&updated));

        // Stale session snapshot must not overwrite a fresher cached topic title
        // (e.g. after a Mobile or Bot MCP rename updated home_sessions_by_bot).
        let mut stale = updated.clone();
        stale.title = "Stale Old Title".to_string();
        stale.updated_at_ms = 200;
        stale.last_message_at_ms = 200;
        assert!(!shell.sync_home_session_snapshot(&stale));
        assert_eq!(
            shell.home_sessions_by_bot[&bot_id][0].title,
            "Investigate WAL stall"
        );
        assert_eq!(
            shell.selected_home_sessions[0].title,
            "Investigate WAL stall"
        );

        // Unrelated session returns false and does not touch cached topics.
        updated.id = other_sid;
        updated.title = "Unrelated".to_string();
        assert!(!shell.sync_home_session_snapshot(&updated));
        assert_eq!(
            shell.selected_home_sessions[0].title,
            "Investigate WAL stall"
        );
    }

    #[test]
    fn room_streaming_completion_settles_atomically_and_room_cache_isolates_rooms() {
        let mut shell = BotShellState::default();
        let bot_a = BotId::parse("bot_room_settle_a").unwrap();
        let bot_b = BotId::parse("bot_room_settle_b").unwrap();

        let make_msg = |id: &str, room_id: &str, bot: &BotId, text: &str| BotRoomMessage {
            id: id.into(),
            room_id: room_id.into(),
            sender_kind: BotRoomSenderKind::Bot,
            sender_bot_id: Some(bot.clone()),
            sender_instance_id: None,
            sender_label: "Alpha".into(),
            text: text.into(),
            routed_bot_ids: Vec::new(),
            created_at_ms: 1_000,
        };

        // Streaming starts in room-1.
        shell.record_room_reply_streaming(
            "room-1".into(),
            bot_a.clone(),
            "Alpha".into(),
            "Hello team".into(),
        );
        assert!(shell.has_active_room_streaming("room-1"));

        // RoomReplyCompleted while viewing room-1 keeps the last frame rendered
        // in `room_streaming_replies` until the DB refresh completes, while
        // immediately marking active streaming false so queues can drain.
        shell.record_room_reply_completed("room-1", &bot_a, true);
        assert!(
            shell
                .room_streaming_replies
                .contains_key(&("room-1".into(), bot_a.clone())),
            "completed reply must remain visible while refresh is in flight"
        );
        assert!(
            !shell.has_active_room_streaming("room-1"),
            "settling reply must not block queue draining or report active generation"
        );

        let settling_snapshot = vec![("room-1".to_string(), bot_a.clone())];
        // A concurrent new streaming reply from bot_b must not be touched by room-1's refresh.
        shell.record_room_reply_streaming(
            "room-1".into(),
            bot_b.clone(),
            "Beta".into(),
            "Follow-up".into(),
        );

        // Atomic refresh commits persisted history & clears ONLY the snapshotted settling entry.
        let room1_msgs = vec![make_msg("m1", "room-1", &bot_a, "Hello team")];
        shell.finish_room_messages_refresh(
            "room-1",
            Some(room1_msgs.clone()),
            &settling_snapshot,
            true,
        );
        assert!(
            !shell
                .room_streaming_replies
                .contains_key(&("room-1".into(), bot_a.clone()))
        );
        assert!(
            shell
                .room_streaming_replies
                .contains_key(&("room-1".into(), bot_b.clone()))
        );
        assert_eq!(shell.selected_room_messages.len(), 1);
        assert_eq!(shell.selected_room_messages[0].id, "m1");
        assert_eq!(shell.loading_room_messages_id, None);

        // Switching to uncached room-2 clears room-1's messages immediately and marks loading.
        shell.prepare_room_selection("room-2");
        assert!(shell.selected_room_messages.is_empty());
        assert_eq!(shell.loading_room_messages_id.as_deref(), Some("room-2"));

        // Switching back to cached room-1 restores cached messages immediately without loading flash.
        shell.prepare_room_selection("room-1");
        assert_eq!(shell.selected_room_messages.len(), 1);
        assert_eq!(shell.selected_room_messages[0].id, "m1");
        assert_eq!(shell.loading_room_messages_id, None);
    }

    #[test]
    fn archiving_or_deleting_bot_topic_never_exits_bot_mode_or_triggers_new_session() {
        let app_source = crate::app::app_source();

        // Live archived snapshots of Bot direct topics must not tear down the open Bot view.
        let upsert = app_source
            .split_once("    fn upsert_session_snapshot(&mut self, session: AgentSession) {")
            .and_then(|(_, tail)| {
                tail.split_once("        let session = self.retain_known_terminal_link(session);")
            })
            .map(|(body, _)| body)
            .expect("upsert_session_snapshot should remain inspectable");
        assert!(upsert.contains("if self.is_bot_session_record(&session)"));

        let session_updated = app_source
            .split_once("            DesktopEvent::SessionUpdated(session) => {")
            .and_then(|(_, tail)| {
                tail.split_once("                let session_id = session.id.clone();")
            })
            .map(|(body, _)| body)
            .expect("SessionUpdated arm should remain inspectable");
        assert!(session_updated.contains("if self.is_bot_session_record(&session)"));

        // `forget_session_row` and deferred `session_removal_new_session_pending` must never
        // invoke `open_new_session` (which forces `bot_mode = false`) while in Bots mode.
        let forget = app_source
            .split_once("    fn forget_session_row(&mut self, session_id: &str) {")
            .and_then(|(_, tail)| tail.split_once("\n    fn confirm_delete_project("))
            .map(|(body, _)| body)
            .expect("forget_session_row should remain inspectable");
        assert!(forget.contains("!self.bot_shell.bot_mode"));

        let pending_guard = app_source
            .split_once("        if self.session_removal_new_session_pending {")
            .and_then(|(_, tail)| tail.split_once("        if self.appearance_reload_pending {"))
            .map(|(body, _)| body)
            .expect("session_removal_new_session_pending block should remain inspectable");
        assert!(pending_guard.contains("!this.bot_shell.bot_mode"));
    }

    #[test]
    fn reset_for_backend_switch_scrubs_cross_instance_bot_caches() {
        let bot_id = BotId::new();
        let workspace_id = WorkspaceId::new();
        let session_id = VibexSessionId::parse("session_switch_leak").expect("session id");
        let mut shell = BotShellState {
            nsh_workspace_bot_id: Some(bot_id.clone()),
            nsh_workspace_dir: "/srv/instance-a".to_string(),
            nsh_idle_review_open: true,
            selected_closed_items_bot_id: Some(bot_id.clone()),
            action_error: Some("stale error".to_string()),
            copy_notice: Some("copied".to_string()),
            export_notice: Some("exported".to_string()),
            live_capabilities_probing: true,
            live_capabilities_attempted: true,
            has_applied_backend_snapshot: true,
            snapshot_stale_after_switch: false,
            ..Default::default()
        };
        shell
            .bot_previews
            .insert(bot_id.clone(), "Instance A preview".to_string());
        shell.bot_last_activity_ms.insert(bot_id.clone(), 42);
        shell
            .room_previews
            .insert("room-a".to_string(), "Room A".to_string());
        shell.unread_room_counts.insert("room-a".to_string(), 3);
        shell.bot_unread_watermarks.insert("s1".to_string(), 9);
        shell.noop_sessions.insert(session_id.clone());
        shell
            .fresh_chat_undo_targets
            .insert(bot_id.clone(), session_id.clone());
        shell.dismissed_idle_bot_ids.insert(bot_id);
        shell.sending_room_ids.insert("room-a".to_string());
        shell.bot_owned_workspace_ids.insert(workspace_id.clone());
        shell.bot_home_workspace_ids.insert(workspace_id);

        shell.reset_for_backend_switch();

        assert!(shell.bot_previews.is_empty());
        assert!(shell.bot_last_activity_ms.is_empty());
        assert!(shell.room_previews.is_empty());
        assert!(shell.unread_room_counts.is_empty());
        assert!(shell.bot_unread_watermarks.is_empty());
        assert!(shell.noop_sessions.is_empty());
        assert!(shell.fresh_chat_undo_targets.is_empty());
        assert!(shell.dismissed_idle_bot_ids.is_empty());
        assert!(shell.sending_room_ids.is_empty());
        assert!(shell.bot_owned_workspace_ids.is_empty());
        assert!(shell.bot_home_workspace_ids.is_empty());
        assert!(shell.nsh_workspace_bot_id.is_none());
        assert!(shell.nsh_workspace_dir.is_empty());
        assert!(!shell.nsh_idle_review_open);
        assert!(shell.selected_closed_items_bot_id.is_none());
        assert!(shell.action_error.is_none());
        assert!(shell.copy_notice.is_none());
        assert!(shell.export_notice.is_none());
        assert!(!shell.live_capabilities_probing);
        assert!(!shell.live_capabilities_attempted);
        assert!(!shell.has_applied_backend_snapshot);
        assert!(shell.snapshot_stale_after_switch);

        // Guard against future regressions dropping Bot sidebar authority switching in `app.rs`.
        let app_source = crate::app::app_source();
        let activate_body = app_source
            .split_once("    fn activate_sidebar_authority(")
            .and_then(|(_, tail)| tail.split_once("\n        self.delegated_collapsed_ids ="))
            .map(|(body, _)| body)
            .expect("activate_sidebar_authority should remain inspectable");
        assert!(
            activate_body.contains("self.ui_state.bot_sidebar.switch_authority(authority);"),
            "activate_sidebar_authority must switch bot_sidebar authority alongside sidebar"
        );
    }

    #[test]
    fn write_exported_bot_bundle_atomic_enforces_0600_overwrites_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("exports").join("nova.tar.gz");

        write_exported_bot_bundle_atomic(&dest, b"bundle-v1").expect("initial atomic export");
        assert_eq!(std::fs::read(&dest).expect("read v1"), b"bundle-v1");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dest)
                .expect("metadata v1")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            // Widen existing file mode before overwrite to confirm atomic replace restores 0600.
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644))
                .expect("chmod 0644");
        }

        write_exported_bot_bundle_atomic(&dest, b"bundle-v2-longer")
            .expect("atomic overwrite export");
        assert_eq!(std::fs::read(&dest).expect("read v2"), b"bundle-v2-longer");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dest)
                .expect("metadata v2")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let export_dir = dest.parent().expect("export parent");
        let entries: Vec<String> = std::fs::read_dir(export_dir)
            .expect("read export dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["nova.tar.gz".to_string()]);

        // Replace destination with a non-empty directory so rename fails and verify temp cleanup.
        std::fs::remove_file(&dest).expect("remove dest file");
        std::fs::create_dir_all(&dest).expect("create blocking dir");
        std::fs::write(dest.join("blocker"), b"busy").expect("write blocker");

        assert!(
            write_exported_bot_bundle_atomic(&dest, b"bundle-v3").is_err(),
            "rename onto non-empty directory must fail"
        );
        let remaining: Vec<String> = std::fs::read_dir(export_dir)
            .expect("read export dir after failure")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            remaining,
            vec!["nova.tar.gz".to_string()],
            "failed bundle export must remove its sibling temp file"
        );
    }

    #[test]
    fn read_bot_bundle_import_file_bounds_size_allows_symlinks_and_rejects_non_files() {
        let dir = tempfile::tempdir().expect("tempdir");

        let valid = dir.path().join("nova.vibex-bot");
        std::fs::write(&valid, b"PK\x03\x04bundle-bytes").expect("write bundle");
        assert_eq!(
            read_bot_bundle_import_file(&valid).expect("valid bundle"),
            b"PK\x03\x04bundle-bytes"
        );

        // User-picked symlinks to regular files are allowed.
        #[cfg(unix)]
        {
            let link = dir.path().join("downloads-link.vibex-bot");
            std::os::unix::fs::symlink(&valid, &link).expect("create symlink");
            assert_eq!(
                read_bot_bundle_import_file(&link).expect("symlink to regular bundle"),
                b"PK\x03\x04bundle-bytes"
            );
        }

        // Oversized (> 64 MiB) bundle is rejected.
        let oversized = dir.path().join("oversized.vibex-bot");
        let file = std::fs::File::create(&oversized).expect("create oversized");
        file.set_len((MAX_BOT_BUNDLE_IMPORT_BYTES as u64) + 1)
            .expect("extend oversized");
        drop(file);
        let err = read_bot_bundle_import_file(&oversized).expect_err("oversized bundle must fail");
        assert!(err.contains("maximum allowed size"));

        // Exact limit succeeds, limit - 1 fails.
        assert!(
            read_bot_bundle_import_file_with_limit(&valid, b"PK\x03\x04bundle-bytes".len()).is_ok()
        );
        assert!(
            read_bot_bundle_import_file_with_limit(&valid, b"PK\x03\x04bundle-bytes".len() - 1)
                .is_err()
        );

        // Directory is rejected.
        let subdir = dir.path().join("folder.vibex-bot");
        std::fs::create_dir(&subdir).expect("create dir");
        assert!(read_bot_bundle_import_file(&subdir).is_err());

        // FIFO fails immediately without blocking.
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            let fifo = dir.path().join("bundle.fifo");
            let c_path = CString::new(fifo.as_os_str().as_bytes()).expect("cstr fifo");
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            assert!(
                read_bot_bundle_import_file(&fifo).is_err(),
                "FIFO must fail immediately without blocking"
            );
        }
    }

    #[test]
    fn room_messages_progressive_window_expands_until_exhausted_or_capped() {
        let mut shell = BotShellState::default();
        assert_eq!(
            shell.room_message_limit_for("room-1"),
            BOT_ROOM_MESSAGE_PAGE_SIZE
        );
        assert!(!shell.room_messages_has_older_for("room-1"));
        assert!(!shell.begin_load_older_room_messages("room-1"));

        // Filling the 200-row initial window enables older-history expansion.
        shell.record_room_messages_window("room-1", 200, 200);
        assert!(shell.room_messages_has_older_for("room-1"));
        assert!(shell.begin_load_older_room_messages("room-1"));
        assert_eq!(shell.room_message_limit_for("room-1"), 400);
        assert_eq!(
            shell.loading_older_room_messages_id.as_deref(),
            Some("room-1")
        );
        // Duplicate load while in flight is suppressed.
        assert!(!shell.begin_load_older_room_messages("room-1"));

        // Completing the refresh clears in-flight state; fewer rows than limit exhausts history.
        shell.finish_room_messages_refresh("room-1", Some(Vec::new()), &[], true);
        assert_eq!(shell.loading_older_room_messages_id, None);
        shell.record_room_messages_window("room-1", 400, 312);
        assert!(!shell.room_messages_has_older_for("room-1"));
        assert!(!shell.begin_load_older_room_messages("room-1"));

        // Hitting the 1000-row backend cap also marks older history exhausted.
        shell.record_room_messages_window("room-2", BOT_ROOM_MESSAGE_MAX_LIMIT, 1000);
        assert!(!shell.room_messages_has_older_for("room-2"));
    }

    #[test]
    fn bot_reorder_group_assignments_skips_cloud_assistants() {
        let regular_bot = BotId::parse("bot_regular_1").unwrap();
        let cloud_bot = BotId::parse("bot_cloud_1").unwrap();
        let cloud_ids: HashSet<BotId> = [cloud_bot.clone()].into_iter().collect();

        let mut sb = vibex_desktop_model::BotSidebarUiState::default();
        sb.groups.push(vibex_desktop_model::BotCustomGroupState {
            id: "grp-1".to_string(),
            name: "Core".to_string(),
            collapsed: false,
        });

        let mutations = apply_bot_reorder_group_assignments(
            &mut sb,
            &[regular_bot.clone(), cloud_bot.clone()],
            Some(Some("grp-1".to_string())),
            &cloud_ids,
        );
        assert_eq!(
            sb.bot_group_assignments
                .get(regular_bot.as_str())
                .map(String::as_str),
            Some("grp-1")
        );
        assert!(
            !sb.bot_group_assignments.contains_key(cloud_bot.as_str()),
            "Cloud Assistant Bots must never receive custom group assignments"
        );
        assert_eq!(
            mutations,
            vec![(regular_bot.as_str().to_string(), Some("grp-1".to_string()))]
        );
    }
}
