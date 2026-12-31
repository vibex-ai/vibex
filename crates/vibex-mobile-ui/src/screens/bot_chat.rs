//! Mobile Bot sidebar strip, dedicated Bot chat floating header, and compact
//! inline notice/offer cards rendered inside the mobile session screen.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    rc::Rc,
};

use nsh_base::button;
use nsh_core::{
    AccessibilityRole, TouchEvent, TouchPhase,
    element::{
        ClaimRequest, ImageSrc, PointerEvents, PressEvent, ResponderEvent, ScrollEvent, Spring,
        TouchClaim,
    },
    prelude::*,
};

use vibex_ui::bot::{BotToolActivityState, TurnToolActivitySummary};

use crate::{
    copy,
    screens::{
        bot_room::{
            BotRoomSidebarLongPressCallback, BotRoomSidebarRowView, render_bot_room_avatar,
        },
        session::{self, SidebarRowKind, SidebarRowView, pager},
    },
    theme,
    ui::{
        action, compose, markdown,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
};

/// Delay (ms) after the Bot finishes replying with no ongoing tool calls,
/// background workers, or pending approvals before the docked mobile header
/// capsule restores to displaying the Bot's name.
const BOT_TURN_ACTIVITY_SETTLE_RESTORE_MS: u64 = 4_000;

/// Height of the dedicated floating Bot chat header (excluding safe-area inset).
/// Gives breathing room for the centered live animated Bot avatar and its tucked
/// name pill while timeline messages scroll underneath.
pub const BOT_HEADER_HEIGHT: f32 = 76.0;
/// Full-size Bot avatar rendered in the centered empty-session hero.
const BOT_HERO_AVATAR_SIZE: f32 = 72.0;
/// Docked Bot avatar diameter once messages appear in the Bot chat.
const BOT_DOCKED_AVATAR_SIZE: f32 = 52.0;
/// Scale factor shrinking the 72px hero avatar smoothly into the 52px top header slot.
const BOT_DOCKED_AVATAR_SCALE: f32 = BOT_DOCKED_AVATAR_SIZE / BOT_HERO_AVATAR_SIZE;
/// Spring response (ms) for docking the empty-state Bot avatar into the top header.
const BOT_DOCK_SPRING_RESPONSE_MS: f32 = 380.0;
/// Gently damped spring ratio for a smooth, crisp settle without jitter.
const BOT_DOCK_SPRING_DAMPING: f32 = 0.90;

/// Width of one Bot tile inside the horizontal sidebar strip.
const BOT_TILE_WIDTH: f32 = 74.0;
/// Horizontal spacing between adjacent Bot tiles in the sidebar strip.
const BOT_TILE_GAP: f32 = 10.0;
/// Center-to-center pitch used to compute horizontal drag-reorder steps.
const BOT_TILE_PITCH: f32 = BOT_TILE_WIDTH + BOT_TILE_GAP;
/// Horizontal travel (points) after long-press required to begin reordering.
const BOT_DRAG_SLOP: f32 = 8.0;

/// Injectable renderer for live animated volumetric Bot avatars.
///
/// Arguments: `(bot_id, size_px, interactive)`.
pub type BotAvatarRenderer = Rc<dyn Fn(&str, f32, bool) -> AnyElement>;
/// Callback invoked when a Bot tile is dragged horizontally by `delta` slots.
pub type BotReorderCallback = Rc<dyn Fn(&str, isize)>;
/// Callback invoked when a Bot tile in the sidebar is long-pressed (`row, anchor_y`).
pub type BotSidebarLongPressCallback = Rc<dyn Fn(&BotSidebarRowView, f32)>;
/// Callback invoked when a Bot direct topic is selected (`bot_id, session_id`).
pub type BotSelectTopicCallback = Rc<dyn Fn(&str, &str)>;
/// Callback invoked when creating a new Bot direct topic (`bot_id, optional_title`).
pub type BotCreateTopicCallback = Rc<dyn Fn(&str, Option<String>)>;
/// Callback invoked when renaming a Bot direct topic (`bot_id, session_id, new_title`).
pub type BotRenameTopicCallback = Rc<dyn Fn(&str, &str, &str)>;
/// Callback invoked when archiving or restoring a Bot direct topic (`bot_id, session_id, archived`).
pub type BotArchiveTopicCallback = Rc<dyn Fn(&str, &str, bool)>;
/// Callback invoked when permanently deleting an archived Bot direct topic (`bot_id, session_id`).
pub type BotDeleteTopicCallback = Rc<dyn Fn(&str, &str)>;
/// Callback invoked when a Bot topic row in the sidebar is long-pressed (`topic, anchor_y`).
pub type BotTopicLongPressCallback = Rc<dyn Fn(&BotDirectTopicView, f32)>;
/// Callback invoked when toggling a Bot's persisted expanded topics state (`bot_id, expanded`).
pub type BotTopicsExpandCallback = Rc<dyn Fn(&str, bool)>;
/// Callback invoked when the topics sheet requests renaming a topic (`bot_id, session_id, current_title`).
pub type BotTopicRenameRequestCallback = Rc<dyn Fn(&str, &str, &str)>;
/// Callback invoked when renaming a user-defined Bot sidebar group (`group_id, new_name`).
pub type BotGroupRenameCallback = Rc<dyn Fn(&str, &str)>;
/// Callback invoked when collapsing or expanding a Bot sidebar group (`group_id, collapsed`).
pub type BotGroupCollapseCallback = Rc<dyn Fn(&str, bool)>;
/// Callback invoked when reordering a Bot sidebar group (`group_id, delta`).
pub type BotGroupMoveCallback = Rc<dyn Fn(&str, i32)>;
/// Callback invoked when assigning a Bot to a custom group or removing it (`bot_id, group_id`).
pub type BotGroupAssignCallback = Rc<dyn Fn(&str, Option<&str>)>;
/// Callback invoked when opening a Bot sidebar group's context menu (`group, anchor_y`).
pub type BotGroupMenuCallback = Rc<dyn Fn(&BotCustomGroupView, f32)>;
/// Callback invoked when setting or clearing a Bot's short custom display tag (`bot_id, tag`).
pub type BotTagSetCallback = Rc<dyn Fn(&str, Option<&str>)>;

/// One user-defined collapsible Bot sidebar group, mirrored from Desktop's
/// `ui_state.bot_sidebar.groups`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotCustomGroupView {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
}

/// Custom Bot groups state and callbacks passed into [`bot_sidebar_full_section`].
#[derive(Clone)]
pub struct BotSidebarCustomGroupsHost {
    pub groups: Signal<Vec<BotCustomGroupView>>,
    pub assignments: Signal<BTreeMap<String, String>>,
    pub on_new_group: Rc<dyn Fn()>,
    pub on_set_collapsed: BotGroupCollapseCallback,
    pub on_open_menu: BotGroupMenuCallback,
    pub on_manage_members: Rc<dyn Fn(&str)>,
}

/// Semantic emphasis for a Bot row's second-line status summary, aligned with
/// Desktop `vibex-bot-ui`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BotSecondLineTone {
    Warning,
    Accent,
    #[default]
    Muted,
}

/// One direct conversation topic (the fixed main chat or a parallel side topic)
/// belonging to a persistent Vibex Bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotDirectTopicView {
    pub bot_id: String,
    pub session_id: String,
    pub title: String,
    pub is_home: bool,
    pub is_archived: bool,
    pub is_active: bool,
    pub is_running: bool,
    pub unread_count: usize,
    pub pending_attention_count: usize,
    pub preview: Option<String>,
    pub updated_at_ms: i64,
}

/// One compact Bot entry rendered inside the mobile sidebar drawer's `Bots` section.
/// Backing archetype of a Bot row in the mobile sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BotSidebarBotKind {
    #[default]
    Local,
    CloudAssistant,
    Linked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotSidebarRowView {
    pub bot_id: String,
    pub name: String,
    pub avatar_svg: Option<String>,
    pub accent_hex: Option<u32>,
    pub tag: Option<String>,
    pub expression_label: String,
    pub second_line: String,
    pub second_line_tone: BotSecondLineTone,
    pub activity_ts_ms: i64,
    pub active_workers: usize,
    pub managed_session_count: usize,
    pub needs_you_count: usize,
    pub unread_count: usize,
    pub is_running: bool,
    pub is_paused: bool,
    pub is_quota_limited: bool,
    pub active: bool,
    pub bot_kind: BotSidebarBotKind,
    pub topics_supported: bool,
    pub topics: Vec<BotDirectTopicView>,
}

/// Idempotent inline interactive offer card shown inside mobile Bot chat (`P2-T03`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotOfferCardView {
    pub offer_id: String,
    pub title: String,
    pub description: String,
    pub action_label: String,
    pub accepted: bool,
}

/// Summary for the active Bot chat header and optional inline notices on mobile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotChatBannerView {
    pub bot_id: String,
    pub bot_name: String,
    pub bot_description: String,
    pub is_cloud_assistant: bool,
    pub expression_label: String,
    pub is_paused: bool,
    pub authority_host_label: String,
    pub is_headless_server: bool,
    pub avatar_svg: Option<String>,
    pub active_worker_count: usize,
    pub managed_session_count: usize,
    pub managed_controlled_count: usize,
    pub needs_you_count: usize,
    pub needs_you_preview_title: Option<String>,
    pub first_look_summary: Option<String>,
    pub quota_resume_caption: Option<String>,
    pub offers: Vec<BotOfferCardView>,
    pub active_session_id: Option<String>,
    pub active_topic_title: String,
    pub active_topic_is_home: bool,
    pub active_topic_is_archived: bool,
    pub topic_count: usize,
    pub topics_supported: bool,
    pub topics: Vec<BotDirectTopicView>,
}

pub type BotPauseCallback = Rc<dyn Fn(&str, bool)>;
pub type BotOfferAcceptCallback = Rc<dyn Fn(&str, &str)>;

/// Current-turn humanized tool and background-worker activity displayed in the
/// mobile Bot chat header capsule and expandable detail sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotTurnActivityView {
    pub session_id: String,
    pub summary: TurnToolActivitySummary,
    pub is_working_indicator: bool,
    pub is_turn_active: bool,
    pub headline: String,
}

/// Host callbacks and reactive state for the active mobile Bot chat surface.
#[derive(Clone)]
pub struct BotChatBannerHost {
    pub banner: Signal<Option<BotChatBannerView>>,
    pub turn_activity: Signal<Option<BotTurnActivityView>>,
    pub busy: Signal<bool>,
    pub topics_error: Signal<Option<SharedString>>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_start_fresh: Rc<dyn Fn(&str)>,
    pub on_toggle_pause: BotPauseCallback,
    pub on_open_activity: Rc<dyn Fn(&str)>,
    pub on_open_needs_you: Rc<dyn Fn()>,
    pub on_accept_offer: BotOfferAcceptCallback,
    pub on_select_topic: BotSelectTopicCallback,
    pub on_create_topic: BotCreateTopicCallback,
    pub on_rename_topic: BotRenameTopicCallback,
    pub on_archive_topic: BotArchiveTopicCallback,
    pub on_delete_topic: BotDeleteTopicCallback,
}

/// Prompts with a native destructive alert before permanently deleting an
/// archived Bot direct topic. Runs under a detached owner so dismissing a menu
/// or sheet before the user taps Confirm never cancels the alert.
pub(crate) fn confirm_delete_archived_topic(title: String, run: impl FnOnce() + 'static) {
    Owner::detached().run(move || {
        spawn(async move {
            let answer = nsh_base::alert_dialog()
                .title(copy::text(
                    "Delete this topic?",
                    "删除该已归档话题？",
                    "刪除該已封存話題？",
                ))
                .description(copy::fill(
                    "“{title}” and its messages will be permanently deleted.",
                    "「{title}」及其对话记录将被永久删除，无法恢复。",
                    "「{title}」及其對話紀錄將被永久刪除，無法復原。",
                    &[("title", title)],
                ))
                .cancel("cancel", copy::text("Cancel", "取消", "取消"))
                .destructive("delete", copy::text("Delete", "删除", "刪除"))
                .show()
                .await;
            if matches!(answer, Ok(answer) if answer.action.as_deref() == Some("delete")) {
                run();
            }
        });
    });
}

/// Prompts with a native destructive alert before deleting a custom Bot sidebar
/// group. Mirrors Desktop reassurance: only dissolves the group; Bots stay intact.
pub(crate) fn confirm_delete_bot_group(name: String, run: impl FnOnce() + 'static) {
    Owner::detached().run(move || {
        spawn(async move {
            let answer = nsh_base::alert_dialog()
                .title(copy::fill(
                    "Delete group “{name}”?",
                    "删除分组「{name}」？",
                    "刪除分組「{name}」？",
                    &[("name", name)],
                ))
                .description(copy::text(
                    "Only dissolves the group; Bots stay intact.",
                    "仅解散分组，不会删除组内 Bot。",
                    "僅解散分組，不會刪除組內 Bot。",
                ))
                .cancel("cancel", copy::text("Cancel", "取消", "取消"))
                .destructive("delete", copy::text("Delete", "删除", "刪除"))
                .show()
                .await;
            if matches!(answer, Ok(answer) if answer.action.as_deref() == Some("delete")) {
                run();
            }
        });
    });
}

/// Renders a Bot avatar via the injected live volumetric canvas renderer when
/// available, gracefully falling back to static SVG or the monochrome icon.
pub(crate) fn render_bot_avatar(
    render_avatar: &Option<BotAvatarRenderer>,
    bot_id: &str,
    fallback_svg: Option<&str>,
    size_px: f32,
    interactive: bool,
) -> AnyElement {
    if let Some(renderer) = render_avatar {
        return renderer(bot_id, size_px, interactive);
    }
    if let Some(markup) = fallback_svg.filter(|s| !s.is_empty()) {
        return image(ImageSrc::svg_markup(markup))
            .size(px(size_px))
            .rounded(px((size_px * 0.24).round()))
            .flex_shrink_0()
            .into_element();
    }
    let icon_size = (size_px * 0.56).max(16.0);
    view()
        .size(px(size_px))
        .rounded_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(theme::block_surface)
        .child(
            svg(icon!("bot"))
                .size(px(icon_size))
                .text_color(theme::text_secondary),
        )
        .into_element()
}

/// Returns inline offers permitted in direct Bot chat.
///
/// Project authorization offers (`authorize_project:*`) are never rendered in
/// direct Bot chat (they belong exclusively in Bot Detail -> Computer).
pub(crate) fn visible_bot_offers(offers: &[BotOfferCardView]) -> Vec<BotOfferCardView> {
    offers
        .iter()
        .filter(|offer| !offer.offer_id.starts_with("authorize_project:"))
        .cloned()
        .collect()
}

/// Localized display title for a Bot direct topic (main chat or side topic).
pub fn bot_topic_display_title(topic: &BotDirectTopicView) -> String {
    if topic.is_home {
        return copy::text("Main chat", "主聊", "主聊").to_owned();
    }
    let trimmed = topic.title.trim();
    if trimmed.is_empty() {
        copy::text("New session", "新会话", "新會話").to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Legal topic actions for a Mobile Bot chat/sidebar menu or sheet row,
/// aligned with Desktop's `topic_context_menu_capabilities` and backend guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MobileBotTopicMenuCapabilities {
    pub can_create_topic: bool,
    pub can_rename_topic: bool,
    pub can_archive_or_restore: bool,
    pub can_delete_topic: bool,
}

pub const fn mobile_bot_topic_menu_capabilities(
    is_cloud_assistant: bool,
    is_home: bool,
    is_archived: bool,
) -> MobileBotTopicMenuCapabilities {
    if is_cloud_assistant {
        MobileBotTopicMenuCapabilities {
            can_create_topic: false,
            can_rename_topic: false,
            can_archive_or_restore: !is_home,
            can_delete_topic: false,
        }
    } else {
        MobileBotTopicMenuCapabilities {
            can_create_topic: true,
            can_rename_topic: !is_home,
            can_archive_or_restore: !is_home,
            can_delete_topic: !is_home && is_archived,
        }
    }
}

/// Returns `true` when the active Bot chat has any genuinely actionable notice
/// or live work / needs-you summary strip to render below the floating Bot header.
pub fn has_bot_chat_notices(banner: &Option<BotChatBannerView>) -> bool {
    banner.as_ref().is_some_and(|v| {
        v.active_topic_is_archived
            || v.is_paused
            || v.quota_resume_caption.is_some()
            || v.first_look_summary.is_some()
            || v.needs_you_count > 0
            || v.active_worker_count > 0
            || v.managed_session_count > 0
            || !visible_bot_offers(&v.offers).is_empty()
    })
}

/// Maximum recent non-home subtopics shown before folding older (>24h inactive)
/// subtopics in Full Bot Mode, aligned with Desktop `vibex-bot-ui`.
const RECENT_ACTIVE_SUBTOPIC_LIMIT: usize = 4;
/// Inactivity threshold (24 hours) for folding older subtopics beyond the top 4.
const OLDER_SUBTOPIC_THRESHOLD_MS: i64 = 24 * 60 * 60 * 1000;

fn current_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Short relative timestamp (`now`/`刚刚`, `25m`, `19h`, `Yesterday`/`昨天`, `3d`),
/// aligned with Desktop's `vibex-bot-ui::controls::format_short_relative_time`.
pub fn format_short_relative_time(ts_ms: i64, now_ms: i64) -> String {
    if ts_ms <= 0 || now_ms <= 0 {
        return String::new();
    }
    let delta_secs = now_ms.saturating_sub(ts_ms).max(0) / 1000;
    if delta_secs < 60 {
        return copy::text("now", "刚刚", "剛剛").to_owned();
    }
    let mins = delta_secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    if days == 1 {
        return copy::text("Yesterday", "昨天", "昨天").to_owned();
    }
    if days < 14 {
        return format!("{days}d");
    }
    let weeks = days / 7;
    format!("{weeks}w")
}

/// Highest-priority live state among a Bot's non-archived subtopics, surfaced
/// beside the fold chevron when the Bot's topic sub-tree is collapsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CollapsedSubtopicStatus {
    None,
    Running,
    NeedsYou,
}

pub(crate) fn collapsed_subtopic_status(topics: &[BotDirectTopicView]) -> CollapsedSubtopicStatus {
    let mut has_running = false;
    for topic in topics {
        if topic.is_archived {
            continue;
        }
        if topic.pending_attention_count > 0 {
            return CollapsedSubtopicStatus::NeedsYou;
        }
        if topic.is_running {
            has_running = true;
        }
    }
    if has_running {
        CollapsedSubtopicStatus::Running
    } else {
        CollapsedSubtopicStatus::None
    }
}

/// Splits non-home active subtopics into `(visible_recent, folded_older)` using
/// Desktop's rule: keep the top 4 recent subtopics plus any active, urgent, or
/// updated-within-24h topic visible; fold the rest behind a stable toggle.
pub(crate) fn split_recent_and_older_topics(
    active_subtopics: &[BotDirectTopicView],
    now_ms: i64,
) -> (Vec<BotDirectTopicView>, Vec<BotDirectTopicView>) {
    if active_subtopics.len() <= RECENT_ACTIVE_SUBTOPIC_LIMIT {
        return (active_subtopics.to_vec(), Vec::new());
    }
    let mut recent = Vec::with_capacity(active_subtopics.len());
    let mut older = Vec::new();
    for (idx, topic) in active_subtopics.iter().enumerate() {
        let is_urgent = topic.pending_attention_count > 0 || topic.is_running;
        let is_recent_time = topic.updated_at_ms > 0
            && now_ms.saturating_sub(topic.updated_at_ms) <= OLDER_SUBTOPIC_THRESHOLD_MS;
        if idx < RECENT_ACTIVE_SUBTOPIC_LIMIT || topic.is_active || is_urgent || is_recent_time {
            recent.push(topic.clone());
        } else {
            older.push(topic.clone());
        }
    }
    (recent, older)
}

/// Sort order for the Full Bot Mode vertical sidebar list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BotSidebarSort {
    /// Respect the user's configured / smart Bot order.
    #[default]
    Smart,
    /// Most recently active Bots first.
    Recent,
    /// Alphabetical by Bot name.
    Name,
}

/// Status filter applied to the Full Bot Mode vertical sidebar list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BotSidebarStatusFilter {
    #[default]
    All,
    Running,
    NeedsYou,
    Unread,
}

const AUTO_COLLAPSE_SECONDARY_THRESHOLD: usize = 6;

/// Top-level conversation category pill in mobile Full Bot Mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BotSidebarCategory {
    #[default]
    All,
    Bots,
    Groups,
    Cloud,
    Linked,
}

impl BotSidebarCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => copy::text("All", "全部", "全部"),
            Self::Bots => copy::text("Bots", "Bots", "Bots"),
            Self::Groups => copy::text("Groups", "群聊", "群聊"),
            Self::Cloud => copy::text("Cloud", "云端", "雲端"),
            Self::Linked => copy::text("Linked", "互联", "互聯"),
        }
    }

    pub fn test_id(self) -> &'static str {
        match self {
            Self::All => "mobile-sidebar-bot-category-all",
            Self::Bots => "mobile-sidebar-bot-category-bots",
            Self::Groups => "mobile-sidebar-bot-category-groups",
            Self::Cloud => "mobile-sidebar-bot-category-cloud",
            Self::Linked => "mobile-sidebar-bot-category-linked",
        }
    }
}

/// Descriptor for one visible mobile category pill with cross-tab attention and unread counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BotSidebarCategoryTab {
    pub category: BotSidebarCategory,
    pub needs_attention: usize,
    pub unread_count: usize,
}

/// Computes the ordered category pills for mobile Full Bot Mode.
///
/// Follows zero-clutter progressive disclosure: each concrete category is
/// included only when it has content, and when fewer than two concrete
/// categories exist, returns an empty `Vec` so the strip stays hidden.
pub fn compute_mobile_bot_category_tabs(
    bots: &[BotSidebarRowView],
    rooms: &[BotRoomSidebarRowView],
    custom_groups: &[BotCustomGroupView],
) -> Vec<BotSidebarCategoryTab> {
    let mut local_count = 0usize;
    let mut local_needs = 0usize;
    let mut local_unread = 0usize;
    let mut cloud_count = 0usize;
    let mut cloud_needs = 0usize;
    let mut cloud_unread = 0usize;
    let mut linked_count = 0usize;
    let mut linked_needs = 0usize;
    let mut linked_unread = 0usize;

    for row in bots {
        let attention = row.needs_you_count + usize::from(row.is_quota_limited);
        match row.bot_kind {
            BotSidebarBotKind::Local => {
                local_count += 1;
                local_needs += attention;
                local_unread += row.unread_count;
            }
            BotSidebarBotKind::CloudAssistant => {
                cloud_count += 1;
                cloud_needs += attention;
                cloud_unread += row.unread_count;
            }
            BotSidebarBotKind::Linked => {
                linked_count += 1;
                linked_needs += attention;
                linked_unread += row.unread_count;
            }
        }
    }

    let mut concrete = Vec::with_capacity(4);
    if local_count > 0 || !custom_groups.is_empty() {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Bots,
            needs_attention: local_needs,
            unread_count: local_unread,
        });
    }
    if !rooms.is_empty() {
        let room_needs: usize = rooms.iter().map(|r| r.needs_you_count).sum();
        let room_unread: usize = rooms.iter().map(|r| r.unread_count).sum();
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Groups,
            needs_attention: room_needs,
            unread_count: room_unread,
        });
    }
    if cloud_count > 0 {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Cloud,
            needs_attention: cloud_needs,
            unread_count: cloud_unread,
        });
    }
    if linked_count > 0 {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Linked,
            needs_attention: linked_needs,
            unread_count: linked_unread,
        });
    }

    if concrete.len() < 2 {
        return Vec::new();
    }

    let mut tabs = Vec::with_capacity(concrete.len() + 1);
    tabs.push(BotSidebarCategoryTab {
        category: BotSidebarCategory::All,
        needs_attention: 0,
        unread_count: 0,
    });
    tabs.extend(concrete);
    tabs
}

/// Resolves the active category against the currently visible `tabs`,
/// falling back to [`BotSidebarCategory::All`] if the requested category disappeared.
pub fn resolve_mobile_effective_category(
    requested: BotSidebarCategory,
    tabs: &[BotSidebarCategoryTab],
) -> BotSidebarCategory {
    if tabs.is_empty() || requested == BotSidebarCategory::All {
        return BotSidebarCategory::All;
    }
    if tabs.iter().any(|tab| tab.category == requested) {
        requested
    } else {
        BotSidebarCategory::All
    }
}

/// Returns whether a mobile Bot sidebar row belongs to `category`.
pub fn bot_row_matches_category(row: &BotSidebarRowView, category: BotSidebarCategory) -> bool {
    match category {
        BotSidebarCategory::All => true,
        BotSidebarCategory::Bots => row.bot_kind == BotSidebarBotKind::Local,
        BotSidebarCategory::Cloud => row.bot_kind == BotSidebarBotKind::CloudAssistant,
        BotSidebarCategory::Linked => row.bot_kind == BotSidebarBotKind::Linked,
        BotSidebarCategory::Groups => false,
    }
}

/// Returns the `(stable_key, category)` for whichever mobile Bot or Group Room
/// is currently marked active.
pub fn active_mobile_target_category(
    bots: &[BotSidebarRowView],
    rooms: &[BotRoomSidebarRowView],
) -> Option<(String, BotSidebarCategory)> {
    if let Some(room) = rooms.iter().find(|r| r.active) {
        return Some((format!("room:{}", room.room_id), BotSidebarCategory::Groups));
    }
    if let Some(bot) = bots.iter().find(|b| b.active) {
        let cat = match bot.bot_kind {
            BotSidebarBotKind::Local => BotSidebarCategory::Bots,
            BotSidebarBotKind::CloudAssistant => BotSidebarCategory::Cloud,
            BotSidebarBotKind::Linked => BotSidebarCategory::Linked,
        };
        return Some((format!("bot:{}", bot.bot_id), cat));
    }
    None
}

/// Combined status filter and sort settings for Full Bot Mode, edited via
/// [`bot_sidebar_filter_sheet`]. Category navigation is decoupled and owned
/// by the top category pill strip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BotSidebarFilters {
    pub status: BotSidebarStatusFilter,
    pub hide_paused: bool,
    pub sort: BotSidebarSort,
}

impl BotSidebarFilters {
    pub fn has_active_filters(&self) -> bool {
        self.status != BotSidebarStatusFilter::All
            || self.hide_paused
            || self.sort != BotSidebarSort::Smart
    }

    pub fn active_count(&self) -> usize {
        usize::from(self.status != BotSidebarStatusFilter::All)
            + usize::from(self.hide_paused)
            + usize::from(self.sort != BotSidebarSort::Smart)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Returns `true` when a Bot group room row matches a lowercased sidebar search needle.
pub(crate) fn bot_room_matches_needle(room: &BotRoomSidebarRowView, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    room.title.to_lowercase().contains(needle)
        || room.preview.to_lowercase().contains(needle)
        || room
            .members
            .iter()
            .any(|m| m.name.to_lowercase().contains(needle))
}

/// Compact Bot tile fields projected into the Full Bot Mode Favorites Showcase.
/// Keeps streaming preview/topic churn out of the showcase `Memo` so live
/// favorite avatars never rebuild unnecessarily during Bot replies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BotFavoriteBotTile {
    pub bot_id: String,
    pub name: String,
    pub avatar_svg: Option<String>,
    pub accent_hex: Option<u32>,
    pub tag: Option<String>,
    pub active: bool,
    pub unread_count: usize,
    pub needs_you_count: usize,
    pub is_running: bool,
}

/// Compact Group Room tile fields projected into the Favorites Showcase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BotFavoriteRoomTile {
    pub room_id: String,
    pub title: String,
    pub members: Vec<crate::screens::bot_room::BotRoomMemberView>,
    pub active: bool,
    pub unread_count: usize,
    pub needs_you_count: usize,
    pub is_running: bool,
}

/// One pinned entry in the Full Bot Mode top Favorites Showcase (Desktop-aligned).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BotFavoriteTile {
    Bot(BotFavoriteBotTile),
    Room(BotFavoriteRoomTile),
}

impl BotFavoriteTile {
    fn key(&self) -> String {
        match self {
            Self::Bot(b) => format!("bot:{}", b.bot_id),
            Self::Room(r) => format!("room:{}", r.room_id),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Bot(b) => &b.name,
            Self::Room(r) => &r.title,
        }
    }
}

/// Resolves `pinned_keys` (`"bot:{id}"` / `"room:{id}"`) against the currently
/// visible filtered Bots and Group Rooms in exact user-pinned order.
pub(crate) fn collect_pinned_favorites(
    pinned_keys: &[String],
    bots: &[BotSidebarRowView],
    rooms: &[BotRoomSidebarRowView],
) -> Vec<BotFavoriteTile> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw_key in pinned_keys {
        let key = raw_key.trim();
        if key.is_empty() || !seen.insert(key.to_owned()) {
            continue;
        }
        if let Some(bot_id) = key.strip_prefix("bot:") {
            if let Some(bot) = bots.iter().find(|item| item.bot_id == bot_id) {
                out.push(BotFavoriteTile::Bot(BotFavoriteBotTile {
                    bot_id: bot.bot_id.clone(),
                    name: bot.name.clone(),
                    avatar_svg: bot.avatar_svg.clone(),
                    accent_hex: bot.accent_hex,
                    tag: bot.tag.clone(),
                    active: bot.active,
                    unread_count: bot.unread_count,
                    needs_you_count: bot.needs_you_count,
                    is_running: bot.is_running,
                }));
            }
        } else if let Some(room_id) = key.strip_prefix("room:")
            && let Some(room) = rooms.iter().find(|item| item.room_id == room_id)
        {
            out.push(BotFavoriteTile::Room(BotFavoriteRoomTile {
                room_id: room.room_id.clone(),
                title: room.title.clone(),
                members: room.members.clone(),
                active: room.active,
                unread_count: room.unread_count,
                needs_you_count: room.needs_you_count,
                is_running: room.is_running,
            }));
        }
    }
    out
}

/// One visible custom Bot group bucket in the Full Bot sidebar, aligned with
/// Desktop `vibex-bot-ui::sidebar`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BotCustomGroupSection {
    pub group: BotCustomGroupView,
    pub members: Vec<BotSidebarRowView>,
    pub is_expanded: bool,
    pub needs_you_count: usize,
    pub first_needs_you_bot_id: Option<String>,
    pub unread_count: usize,
}

/// Partitioned result of visible Bots into custom groups (in user order) plus
/// ungrouped Bots rendered under `"Other Bots"` / `"其他 Bot"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BotSidebarGroupedPartition {
    pub groups: Vec<BotCustomGroupSection>,
    pub ungrouped: Vec<BotSidebarRowView>,
}

/// Buckets `bots` into `custom_groups` using `assignments`, preserving the
/// filtered/sorted order of Bots and matching Desktop visibility rules:
/// - Empty groups hide while searching or filtering, and stay visible otherwise.
/// - Matching groups auto-expand while searching.
pub(crate) fn partition_bots_by_custom_groups(
    bots: &[BotSidebarRowView],
    custom_groups: &[BotCustomGroupView],
    assignments: &BTreeMap<String, String>,
    is_searching: bool,
    has_active_filters: bool,
) -> BotSidebarGroupedPartition {
    let valid_ids: HashSet<&str> = custom_groups.iter().map(|g| g.id.as_str()).collect();
    let mut by_group: BTreeMap<&str, Vec<BotSidebarRowView>> = BTreeMap::new();
    let mut ungrouped = Vec::new();
    for bot in bots {
        if let Some(gid) = assignments
            .get(&bot.bot_id)
            .map(String::as_str)
            .filter(|gid| valid_ids.contains(gid))
        {
            by_group.entry(gid).or_default().push(bot.clone());
        } else {
            ungrouped.push(bot.clone());
        }
    }

    let mut groups = Vec::new();
    for group in custom_groups {
        let members = by_group.remove(group.id.as_str()).unwrap_or_default();
        if (is_searching || has_active_filters) && members.is_empty() {
            continue;
        }
        let needs_you_count: usize = members.iter().map(|b| b.needs_you_count).sum();
        let first_needs_you_bot_id = members
            .iter()
            .find(|b| b.needs_you_count > 0)
            .map(|b| b.bot_id.clone());
        let unread_count: usize = members.iter().map(|b| b.unread_count).sum();
        groups.push(BotCustomGroupSection {
            group: group.clone(),
            members,
            is_expanded: !group.collapsed || is_searching,
            needs_you_count,
            first_needs_you_bot_id,
            unread_count,
        });
    }

    BotSidebarGroupedPartition { groups, ungrouped }
}

/// Filters and sorts Bot group rooms for the sidebar by the shared search query,
/// active top category pill, and Full Bot filter sheet settings.
pub(crate) fn filter_and_sort_sidebar_rooms(
    rooms: &[BotRoomSidebarRowView],
    query: &str,
    category: BotSidebarCategory,
    filters: &BotSidebarFilters,
) -> Vec<BotRoomSidebarRowView> {
    if !matches!(
        category,
        BotSidebarCategory::All | BotSidebarCategory::Groups
    ) {
        return Vec::new();
    }
    let needle = query.trim().to_lowercase();
    let mut out: Vec<BotRoomSidebarRowView> = rooms
        .iter()
        .filter(|room| {
            let status_ok = match filters.status {
                BotSidebarStatusFilter::All => true,
                BotSidebarStatusFilter::Running => room.is_running,
                BotSidebarStatusFilter::NeedsYou => room.needs_you_count > 0,
                BotSidebarStatusFilter::Unread => room.unread_count > 0,
            };
            if !status_ok {
                return false;
            }
            bot_room_matches_needle(room, &needle)
        })
        .cloned()
        .collect();
    match filters.sort {
        BotSidebarSort::Smart | BotSidebarSort::Recent => {
            out.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            });
        }
        BotSidebarSort::Name => {
            out.sort_by_key(|a| a.title.to_lowercase());
        }
    }
    out
}

/// Resolves whether a Bot's topic sub-tree should be expanded in Full Bot Mode.
/// Defaults to collapsed (`false`) so every Bot starts compact; only Bots
/// present in the persisted `expanded_set` render expanded.
pub(crate) fn is_full_bot_topics_expanded(
    row: &BotSidebarRowView,
    expanded_set: &BTreeSet<String>,
) -> bool {
    row.topics_supported && expanded_set.contains(&row.bot_id)
}

/// Returns `true` when a Bot direct topic matches a lowercased sidebar search needle.
pub(crate) fn bot_topic_matches_needle(topic: &BotDirectTopicView, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    bot_topic_display_title(topic)
        .to_lowercase()
        .contains(needle)
        || topic
            .preview
            .as_deref()
            .is_some_and(|preview| preview.to_lowercase().contains(needle))
}

/// Returns `true` when a Bot row matches a lowercased sidebar search needle by
/// its name, status summary, or any of its direct topics.
pub(crate) fn bot_row_matches_needle(row: &BotSidebarRowView, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    row.name.to_lowercase().contains(needle)
        || row.second_line.to_lowercase().contains(needle)
        || row
            .tag
            .as_deref()
            .is_some_and(|tag| tag.to_lowercase().contains(needle))
        || row
            .topics
            .iter()
            .any(|topic| bot_topic_matches_needle(topic, needle))
}

/// Filters and sorts Bots in the sidebar by the shared search query,
/// active top category pill, and structured Full Bot filter sheet settings.
pub(crate) fn filter_and_sort_full_sidebar_bots(
    bots: &[BotSidebarRowView],
    query: &str,
    category: BotSidebarCategory,
    filters: &BotSidebarFilters,
) -> Vec<BotSidebarRowView> {
    if category == BotSidebarCategory::Groups {
        return Vec::new();
    }
    let needle = query.trim().to_lowercase();
    let mut out: Vec<BotSidebarRowView> = bots
        .iter()
        .filter(|row| {
            if !bot_row_matches_category(row, category) {
                return false;
            }
            if filters.hide_paused && row.is_paused {
                return false;
            }
            let status_ok = match filters.status {
                BotSidebarStatusFilter::All => true,
                BotSidebarStatusFilter::Running => row.is_running || row.active_workers > 0,
                BotSidebarStatusFilter::NeedsYou => row.needs_you_count > 0 || row.is_quota_limited,
                BotSidebarStatusFilter::Unread => row.unread_count > 0,
            };
            if !status_ok {
                return false;
            }
            bot_row_matches_needle(row, &needle)
        })
        .cloned()
        .collect();
    match filters.sort {
        BotSidebarSort::Smart => {}
        BotSidebarSort::Recent => {
            out.sort_by(|a, b| {
                b.activity_ts_ms
                    .cmp(&a.activity_ts_ms)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
        }
        BotSidebarSort::Name => {
            out.sort_by_key(|a| a.name.to_lowercase());
        }
    }
    out
}

/// Native bottom sheet presenting status filters, pause hiding, and sort order
/// for Full Bot Mode.
pub fn bot_sidebar_filter_sheet(
    open: Signal<bool>,
    filters: Signal<BotSidebarFilters>,
) -> impl IntoElement {
    let status_row = move |test_id_str: &'static str,
                           target: BotSidebarStatusFilter,
                           row_icon: ImageSrc,
                           label: &'static str| {
        let on_tap = move || {
            crate::motion::tick();
            filters.update(|f| f.status = target);
            open.set(false);
        };
        surface::row(row_icon, label, on_tap)
            .test_id(test_id_str)
            .child(when(
                move || filters.with(|f| f.status == target),
                || {
                    svg(icon!("check"))
                        .size(px(16.0))
                        .flex_shrink_0()
                        .text_color(theme::primary)
                },
            ))
    };

    let sort_row = move |test_id_str: &'static str,
                         target: BotSidebarSort,
                         row_icon: ImageSrc,
                         label: &'static str| {
        let on_tap = move || {
            crate::motion::tick();
            filters.update(|f| f.sort = target);
            open.set(false);
        };
        surface::row(row_icon, label, on_tap)
            .test_id(test_id_str)
            .child(when(
                move || filters.with(|f| f.sort == target),
                || {
                    svg(icon!("check"))
                        .size(px(16.0))
                        .flex_shrink_0()
                        .text_color(theme::primary)
                },
            ))
    };

    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .test_id("mobile-sidebar-bots-filter-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.82))
            .min_h(px(0.0))
            .flex_col()
            .child(sheet_header(
                copy::text("Filter & sort Bots", "筛选与排序 Bot", "篩選與排序 Bot"),
                move || open.set(false),
            ))
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).w_full().child(
                    sheet_body()
                        .gap(px(theme::SPACING_MD))
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(surface::group_label(copy::text("Status", "状态", "狀態")))
                                .child(
                                    sheet_card()
                                        .child(status_row(
                                            "mobile-bot-filter-status-all",
                                            BotSidebarStatusFilter::All,
                                            icon!("bot"),
                                            copy::text("All Bots", "全部 Bot", "全部 Bot"),
                                        ))
                                        .child(surface::row_divider())
                                        .child(status_row(
                                            "mobile-bot-filter-status-running",
                                            BotSidebarStatusFilter::Running,
                                            icon!("activity"),
                                            copy::text("Running", "运行中", "執行中"),
                                        ))
                                        .child(surface::row_divider())
                                        .child(status_row(
                                            "mobile-bot-filter-status-needs-you",
                                            BotSidebarStatusFilter::NeedsYou,
                                            icon!("circle-question-mark"),
                                            copy::text("Needs you", "待你确认", "待你確認"),
                                        ))
                                        .child(surface::row_divider())
                                        .child(status_row(
                                            "mobile-bot-filter-status-unread",
                                            BotSidebarStatusFilter::Unread,
                                            icon!("message-square"),
                                            copy::text("Unread", "未读", "未讀"),
                                        ))
                                        .child(surface::row_divider())
                                        .child(
                                            surface::row(
                                                icon!("pause"),
                                                copy::text(
                                                    "Hide paused Bots",
                                                    "隐藏已暂停 Bot",
                                                    "隱藏已暫停 Bot",
                                                ),
                                                move || {
                                                    crate::motion::tick();
                                                    filters
                                                        .update(|f| f.hide_paused = !f.hide_paused);
                                                },
                                            )
                                            .test_id("mobile-bot-filter-hide-paused")
                                            .child(
                                                when(
                                                    move || filters.with(|f| f.hide_paused),
                                                    || {
                                                        svg(icon!("check"))
                                                            .size(px(16.0))
                                                            .flex_shrink_0()
                                                            .text_color(theme::primary)
                                                    },
                                                ),
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(surface::group_label(copy::text("Sort by", "排序", "排序")))
                                .child(
                                    sheet_card()
                                        .child(sort_row(
                                            "mobile-bot-sort-smart",
                                            BotSidebarSort::Smart,
                                            icon!("sparkles"),
                                            copy::text("Smart order", "智能排序", "智慧排序"),
                                        ))
                                        .child(surface::row_divider())
                                        .child(sort_row(
                                            "mobile-bot-sort-recent",
                                            BotSidebarSort::Recent,
                                            icon!("clock"),
                                            copy::text("Last updated", "最近更新", "最近更新"),
                                        ))
                                        .child(surface::row_divider())
                                        .child(sort_row(
                                            "mobile-bot-sort-name",
                                            BotSidebarSort::Name,
                                            icon!("file-text"),
                                            copy::text("Name", "名称", "名稱"),
                                        )),
                                ),
                        )
                        .child(when(
                            move || filters.with(BotSidebarFilters::has_active_filters),
                            move || {
                                action::tonal(
                                    copy::text("Reset filters", "重置筛选", "重設篩選"),
                                    move || {
                                        crate::motion::tick();
                                        filters.update(BotSidebarFilters::reset);
                                        open.set(false);
                                    },
                                )
                                .test_id("mobile-bot-filter-reset")
                                .w_full()
                            },
                        )),
                ),
            ),
    )
}

/// Returns `true` when an actionable notice strip occupies space above the Bot
/// chat transcript.
pub fn has_bot_chat_strip(banner: &Option<BotChatBannerView>) -> bool {
    has_bot_chat_notices(banner)
}

/// Transition intent between the compact horizontal Bot avatar strip (Split Mode)
/// and the full-height vertical Bot sidebar (Full Bot Mode when Projects are docked).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotSidebarMorph {
    /// Initial mount or Reduce Motion: snap directly into layout.
    None,
    /// Transitioning from Split Mode into the Full vertical Bot list.
    /// `from_horizontal` is `true` when the horizontal Bot strip was visible
    /// right before Projects collapsed (false when Bots were collapsed to mini avatars).
    ToVertical { from_horizontal: bool },
    /// Transitioning from the Full vertical Bot list back to the horizontal strip.
    ToHorizontal,
}

/// Native spring FLIP transform parameters for one Bot during a sidebar layout morph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BotMorphSpec {
    pub dx: f32,
    pub dy: f32,
    pub start_scale: f32,
    pub response_ms: f32,
}

const BOT_STRIP_AVATAR_PX: f32 = 48.0;
const BOT_FULL_AVATAR_PX: f32 = 40.0;
const BOT_FULL_ROW_PITCH: f32 = 60.0;
const BOT_FULL_TOPIC_ROW_HEIGHT: f32 = 38.0;
const BOT_MORPH_SPRING_DAMPING: f32 = 0.88;
const BOT_MORPH_MAX_DX: f32 = 320.0;
const BOT_MORPH_MAX_DY: f32 = 260.0;

/// Computes the inverted FLIP start offset (`dx`, `dy`, `start_scale`) and spring
/// response for Bot at `index` landing in Full vertical mode at `y_offset`.
pub(crate) fn compute_bot_sidebar_morph_to_vertical(
    index: usize,
    y_offset: f32,
    from_horizontal: bool,
) -> BotMorphSpec {
    let stagger = (index.min(5) as f32) * 24.0;
    if !from_horizontal {
        return BotMorphSpec {
            dx: 28.0 + (index.min(4) as f32) * 18.0,
            dy: -(26.0 + y_offset.min(180.0) * 0.45),
            start_scale: 0.72,
            response_ms: 320.0 + stagger,
        };
    }
    let cx_horiz = theme::SPACING_XL + (index as f32) * BOT_TILE_PITCH + BOT_TILE_WIDTH * 0.5;
    let cy_horiz = theme::SPACING_XS + 2.0 + 29.0;
    let cx_vert = theme::SIDEBAR_LIST_PADDING + 10.0 + BOT_FULL_AVATAR_PX * 0.5;
    let cy_vert = 2.0 + y_offset + 28.0;
    BotMorphSpec {
        dx: (cx_horiz - cx_vert).clamp(-BOT_MORPH_MAX_DX, BOT_MORPH_MAX_DX),
        dy: (cy_horiz - cy_vert).clamp(-BOT_MORPH_MAX_DY, 60.0),
        start_scale: BOT_STRIP_AVATAR_PX / BOT_FULL_AVATAR_PX,
        response_ms: 340.0 + stagger,
    }
}

/// Computes the inverted FLIP start offset (`dx`, `dy`, `start_scale`) and spring
/// response for Bot at `index` returning from Full vertical mode back to the
/// compact horizontal Bot strip. Vertical travel is gently bounded to stay
/// unclipped inside the horizontal scroll strip while sweeping the full X arc.
pub(crate) fn compute_bot_sidebar_morph_to_horizontal(index: usize) -> BotMorphSpec {
    let cx_horiz = theme::SPACING_XL + (index as f32) * BOT_TILE_PITCH + BOT_TILE_WIDTH * 0.5;
    let cx_vert = theme::SIDEBAR_LIST_PADDING + 10.0 + BOT_FULL_AVATAR_PX * 0.5;
    let stagger = (index.min(5) as f32) * 20.0;
    BotMorphSpec {
        dx: (cx_vert - cx_horiz).clamp(-BOT_MORPH_MAX_DX, BOT_MORPH_MAX_DX),
        dy: (index.min(3) as f32) * 8.0,
        start_scale: BOT_FULL_AVATAR_PX / BOT_STRIP_AVATAR_PX,
        response_ms: 320.0 + stagger,
    }
}

/// Estimates each Bot row's vertical Y offset in Full Bot Mode before layout
/// measurement, accounting for persisted expanded direct topics.
pub(crate) fn estimate_full_bot_y_offsets(
    rows: &[BotSidebarRowView],
    expanded_bots: &BTreeSet<String>,
    now_ms: i64,
) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(rows.len());
    let mut y = 0.0f32;
    for row in rows {
        offsets.push(y);
        y += BOT_FULL_ROW_PITCH;
        if is_full_bot_topics_expanded(row, expanded_bots) && !row.topics.is_empty() {
            let (active, archived) = partition_direct_topics(&row.topics);
            let mut has_main = false;
            let mut side = Vec::new();
            for topic in active {
                if topic.is_home && !has_main {
                    has_main = true;
                } else {
                    side.push(topic);
                }
            }
            let (recent_side, older_side) = split_recent_and_older_topics(&side, now_ms);
            let mut sub_rows = usize::from(has_main) + recent_side.len();
            if !older_side.is_empty() {
                sub_rows += 1;
            }
            if !archived.is_empty() {
                sub_rows += 1;
            }
            y += (sub_rows as f32) * BOT_FULL_TOPIC_ROW_HEIGHT;
        }
    }
    offsets
}

/// Splits a Bot's direct topics into `(active_topics, archived_topics)` for the
/// topic switcher bottom sheet, pinning the main chat first.
pub(crate) fn partition_direct_topics(
    topics: &[BotDirectTopicView],
) -> (Vec<BotDirectTopicView>, Vec<BotDirectTopicView>) {
    let mut active = Vec::new();
    let mut archived = Vec::new();
    for topic in topics {
        if topic.is_home {
            active.insert(0, topic.clone());
        } else if topic.is_archived {
            archived.push(topic.clone());
        } else {
            active.push(topic.clone());
        }
    }
    (active, archived)
}

/// Conversational composer placeholder for a direct Bot chat, aligned with Desktop.
pub fn bot_composer_placeholder(banner: &Option<BotChatBannerView>) -> String {
    let name = banner
        .as_ref()
        .map(|v| v.bot_name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or("Bot");
    copy::fill(
        "Message {name}…",
        "给 {name} 发消息…",
        "傳訊息給 {name}…",
        &[("name", name.to_owned())],
    )
}

/// Whether the Bot avatar transition between centered empty hero and docked top
/// header should animate smoothly or snap immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BotDockMotion {
    Snap,
    Animate,
}

/// Snapshot of the active Bot chat state used to decide docking transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BotDockState {
    pub bot_id: String,
    pub session_id: Option<String>,
    pub empty_hero: bool,
}

/// Decides whether transitioning from `prev` to `next` should smoothly animate
/// or snap immediately.
///
/// Only animates when staying in the same Bot chat and transitioning from the
/// centered empty hero into the docked top header (first message sent or
/// received), while reduced motion is off. Initial mount, Bot/session switches,
/// and "Start fresh" always snap cleanly without flashing or flying downward.
pub(crate) fn decide_bot_dock_motion(
    prev: Option<&BotDockState>,
    next: &BotDockState,
    reduce_motion: bool,
) -> BotDockMotion {
    if reduce_motion {
        return BotDockMotion::Snap;
    }
    let Some(prev) = prev else {
        return BotDockMotion::Snap;
    };
    if prev.bot_id == next.bot_id && prev.empty_hero && !next.empty_hero {
        BotDockMotion::Animate
    } else {
        BotDockMotion::Snap
    }
}

/// Computes the vertical travel (points) from the docked top Bot header slot
/// down to the centered empty-state hero position inside `transcript_box`.
pub(crate) fn bot_hero_travel_y(safe_top: f32, transcript_top: f32, transcript_height: f32) -> f32 {
    // Docked 52px avatar center inside the 76px header (6px top padding + 26px half-avatar).
    let docked_avatar_center_y = safe_top + 32.0;
    // Empty-state hero block (72px avatar + 8px gap + ~24px name + 8px gap + ~20px subtitle ≈ 132px)
    // sits centered in the transcript viewport, placing the 72px avatar center 30px above midpoint.
    let target_avatar_center_y = transcript_top + transcript_height * 0.5 - 30.0;
    (target_avatar_center_y - docked_avatar_center_y).max(0.0)
}

/// Dedicated floating top bar rendered when the active conversation belongs to a Bot:
/// left circular sessions + topics switcher triggers and right compact actions.
/// The Bot avatar + name identity is rendered by [`bot_chat_identity_overlay`] so it
/// smoothly docks from the empty-session center into this header without ever
/// duplicating avatars.
pub fn bot_chat_header(
    host: BotChatBannerHost,
    global_needs_you_count: Signal<usize>,
    on_open_sessions: Rc<dyn Fn()>,
    on_open_topics: Rc<dyn Fn()>,
    on_open_menu: Rc<dyn Fn()>,
) -> impl IntoElement {
    let banner = host.banner;
    let on_open_needs_you = host.on_open_needs_you.clone();

    view()
        .w_full()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .z_index(2)
        .pt_safe_area()
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .w_full()
                .h(px(BOT_HEADER_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(theme::SPACING_MD))
                .pointer_events(PointerEvents::BoxNone)
                .child(
                    // Left slot matched in width to the right slot so top controls stay balanced.
                    view()
                        .w(px(84.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_start()
                        .gap(px(theme::SPACING_XS))
                        .pointer_events(PointerEvents::BoxNone)
                        .child(
                            surface::round_button(
                                icon!("menu"),
                                copy::text("Sessions", "会话", "工作階段"),
                                move || on_open_sessions(),
                            )
                            .bg(theme::header_pane)
                            .shadow(theme::floating_pane_shadow()),
                        )
                        .child(when(
                            move || banner.with(|b| b.as_ref().is_some_and(|v| v.topics_supported)),
                            {
                                let on_open_topics = on_open_topics.clone();
                                move || {
                                    let on_open_topics = on_open_topics.clone();
                                    surface::round_button(
                                        icon!("layers"),
                                        copy::text("Topics", "话题", "話題"),
                                        move || on_open_topics(),
                                    )
                                    .test_id("mobile-bot-chat-topics-button")
                                    .bg(theme::header_pane)
                                    .shadow(theme::floating_pane_shadow())
                                }
                            },
                        )),
                )
                .child(
                    // Open center channel reserved for `bot_chat_identity_overlay`.
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .pointer_events(PointerEvents::None),
                )
                .child(
                    // Right slot: conditional Needs-you button + Bot quick menu trigger.
                    view()
                        .w(px(84.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(theme::SPACING_XS))
                        .pointer_events(PointerEvents::BoxNone)
                        .child(when(
                            move || {
                                global_needs_you_count.get() > 0
                                    || banner
                                        .with(|b| b.as_ref().is_some_and(|v| v.needs_you_count > 0))
                            },
                            {
                                let on_open_needs_you = on_open_needs_you.clone();
                                move || {
                                    let on_open_needs_you = on_open_needs_you.clone();
                                    view()
                                        .relative()
                                        .flex_shrink_0()
                                        .child(
                                            surface::round_button(
                                                icon!("circle-question-mark"),
                                                copy::text("Needs you", "待你确认", "待你確認"),
                                                move || on_open_needs_you(),
                                            )
                                            .bg(theme::header_pane)
                                            .shadow(theme::floating_pane_shadow()),
                                        )
                                        .child(
                                            view()
                                                .absolute()
                                                .top(px(-2.0))
                                                .right(px(-2.0))
                                                .h(px(16.0))
                                                .min_w(px(16.0))
                                                .px(px(4.0))
                                                .rounded_full()
                                                .bg(theme::accent_yellow)
                                                .items_center()
                                                .justify_center()
                                                .pointer_events(PointerEvents::None)
                                                .child(
                                                    text(move || {
                                                        let count = global_needs_you_count
                                                            .get()
                                                            .max(banner.with(|b| {
                                                                b.as_ref()
                                                                    .map(|v| v.needs_you_count)
                                                                    .unwrap_or(0)
                                                            }));
                                                        if count > 9 {
                                                            "9+".to_owned()
                                                        } else {
                                                            count.to_string()
                                                        }
                                                    })
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(theme::primary_foreground),
                                                ),
                                        )
                                }
                            },
                        ))
                        .child(
                            surface::round_button(
                                icon!("ellipsis"),
                                copy::text("Bot menu", "Bot 菜单", "Bot 選單"),
                                move || on_open_menu(),
                            )
                            .bg(theme::header_pane)
                            .shadow(theme::floating_pane_shadow()),
                        ),
                ),
        )
}

/// Unified Bot avatar + name overlay that centers as a tappable hero on empty
/// Bot sessions and smoothly springs upward into the persistent top floating
/// header pill as soon as messages appear. When the current turn has recorded
/// tool or worker activity, the docked capsule shows the latest single activity
/// and opens the turn-activity detail sheet on tap, restoring the Bot name when
/// idle.
pub(crate) fn bot_chat_identity_overlay(
    host: BotChatBannerHost,
    active_session: Signal<Option<String>>,
    empty_hero: Memo<bool>,
    transcript_bounds: Signal<Option<(f32, f32)>>,
    turn_activity_open: Signal<bool>,
) -> impl IntoElement {
    let banner = host.banner;
    let turn_activity = host.turn_activity;
    let render_avatar = host.render_avatar.clone();
    let on_open_activity = host.on_open_activity.clone();
    let activity_restored_to_name = signal(false);
    let activity_settle_seq = signal(0u64);

    // Auto-restore the docked mobile capsule back to the Bot name a few
    // seconds after the Bot finishes replying with no ongoing tool calls,
    // background workers, or pending approvals. Defer while the detail sheet
    // is open so the capsule never changes out from under the user.
    {
        let last_settled_sig =
            stored(Option::<(String, i64, usize, Option<(String, BotToolActivityState)>)>::None);
        effect(move || {
            let state = turn_activity.with(|act| {
                act.as_ref().map(|v| {
                    let latest = v
                        .summary
                        .latest_row()
                        .map(|row| (row.label.clone(), row.state));
                    (
                        v.session_id.clone(),
                        v.summary.turn_key,
                        v.summary.items.len(),
                        latest,
                        v.is_turn_active,
                    )
                })
            });
            let sheet_open = turn_activity_open.get();

            let seq = activity_settle_seq.get_untracked().wrapping_add(1);
            activity_settle_seq.set(seq);

            let Some((session_id, turn_key, items_len, latest, is_turn_active)) = state else {
                last_settled_sig.with(|slot| *slot = None);
                if activity_restored_to_name.get_untracked() {
                    activity_restored_to_name.set(false);
                }
                return;
            };

            if is_turn_active {
                last_settled_sig.with(|slot| *slot = None);
                if activity_restored_to_name.get_untracked() {
                    activity_restored_to_name.set(false);
                }
                return;
            }

            let sig = (session_id, turn_key, items_len, latest);
            let sig_changed = last_settled_sig.with(|slot| {
                if slot.as_ref() != Some(&sig) {
                    *slot = Some(sig);
                    true
                } else {
                    false
                }
            });
            if sig_changed && activity_restored_to_name.get_untracked() {
                activity_restored_to_name.set(false);
            }
            if activity_restored_to_name.get_untracked() || sheet_open {
                return;
            }

            set_timeout(
                std::time::Duration::from_millis(BOT_TURN_ACTIVITY_SETTLE_RESTORE_MS),
                move || {
                    if activity_settle_seq.get_untracked() == seq
                        && !turn_activity_open.get_untracked()
                        && turn_activity
                            .with_untracked(|a| a.as_ref().is_some_and(|v| !v.is_turn_active))
                    {
                        activity_restored_to_name.set(true);
                    }
                },
            );
        });
    }

    let avatar_identity = computed(move || {
        banner.with(|b| {
            b.as_ref()
                .map(|v| (v.bot_id.clone(), v.avatar_svg.clone()))
                .unwrap_or_default()
        })
    });

    let initial_travel = untracked(|| {
        let safe_top = safe_area().top.0;
        let (top, height) = transcript_bounds
            .get_untracked()
            .unwrap_or_else(|| (0.0, (window().height.0 - 120.0).max(240.0)));
        bot_hero_travel_y(safe_top, top, height)
    });
    let travel = animated_value(initial_travel);
    effect(move || {
        let safe_top = safe_area().top.0;
        let (top, height) = transcript_bounds
            .get()
            .unwrap_or_else(|| (0.0, (window().height.0 - 120.0).max(240.0)));
        travel.set(bot_hero_travel_y(safe_top, top, height));
    });

    let initial_empty = empty_hero.get_untracked();
    let dock = animated_value(if initial_empty { 0.0 } else { 1.0 });
    let show_empty_copy = signal(initial_empty);
    let show_docked_pill = signal(!initial_empty);
    let run = stored(0u64);
    let prev_state = stored(None::<BotDockState>);

    effect(move || {
        let is_empty = empty_hero.get();
        let bot_id = banner.with(|b| b.as_ref().map(|v| v.bot_id.clone()).unwrap_or_default());
        let session_id = active_session.get();
        let next = BotDockState {
            bot_id,
            session_id,
            empty_hero: is_empty,
        };
        let motion = prev_state.with(|prev| {
            decide_bot_dock_motion(prev.as_ref(), &next, crate::motion::reduce_motion())
        });
        prev_state.replace(Some(next));

        let ticket = run.get().wrapping_add(1);
        run.replace(ticket);
        let target = if is_empty { 0.0 } else { 1.0 };

        match motion {
            BotDockMotion::Snap => {
                dock.set(target);
                show_empty_copy.set(is_empty);
                show_docked_pill.set(!is_empty);
            }
            BotDockMotion::Animate => {
                // Keep both label layers mounted across the cross-fade, then unmount
                // the hero heading & greeting subtitle once settled into the top bar.
                show_empty_copy.set(true);
                show_docked_pill.set(true);
                let end = dock.spring(
                    target,
                    Spring::new(BOT_DOCK_SPRING_RESPONSE_MS).damping_ratio(BOT_DOCK_SPRING_DAMPING),
                );
                spawn(async move {
                    if end.await && run.get() == ticket {
                        show_empty_copy.set(is_empty);
                        show_docked_pill.set(!is_empty);
                    }
                });
            }
        }
    });

    let undocked = dock.interpolate(&[0.0, 1.0], &[1.0, 0.0]);
    let group_y = travel.mul(&undocked);
    let avatar_scale = dock.interpolate(&[0.0, 1.0], &[1.0, BOT_DOCKED_AVATAR_SCALE]);
    let label_y = dock.interpolate(&[0.0, 1.0], &[28.0, 0.0]);
    let pill_opacity = dock.interpolate(&[0.45, 1.0], &[0.0, 1.0]);
    let hero_name_opacity = dock.interpolate(&[0.0, 0.45], &[1.0, 0.0]);
    let subtitle_opacity = dock.interpolate(&[0.0, 0.30], &[1.0, 0.0]);
    let subtitle_lift = dock.interpolate(&[0.0, 0.35], &[0.0, -10.0]);
    let subtitle_y = group_y.add(&subtitle_lift);

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(2)
        .pt_safe_area()
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .relative()
                .w_full()
                .flex_col()
                .items_center()
                .pointer_events(PointerEvents::BoxNone)
                .child(
                    view()
                        .mt(px(-4.0))
                        .flex_col()
                        .items_center()
                        .justify_start()
                        .pointer_events(PointerEvents::BoxNone)
                        .bind_translate_y(&group_y)
                        .child(
                            button()
                                .test_id("mobile-bot-chat-header-avatar")
                                .size(px(BOT_HERO_AVATAR_SIZE))
                                .items_center()
                                .justify_center()
                                .active(|style| style.opacity(0.72))
                                .accessibility_label(move || {
                                    SharedString::from(banner.with(|b| {
                                        b.as_ref()
                                            .map(|v| v.bot_name.clone())
                                            .unwrap_or_else(|| "Bot".to_owned())
                                    }))
                                })
                                .on_press({
                                    let on_open_activity = on_open_activity.clone();
                                    move || {
                                        if let Some(id) = banner.with_untracked(|b| {
                                            b.as_ref().map(|v| v.bot_id.clone())
                                        }) {
                                            crate::motion::tick();
                                            on_open_activity(&id);
                                        }
                                    }
                                })
                                .child(
                                    view()
                                        .size(px(BOT_HERO_AVATAR_SIZE))
                                        .items_center()
                                        .justify_center()
                                        .bind_scale(&avatar_scale)
                                        .child(dynamic({
                                            let render_avatar = render_avatar.clone();
                                            move || {
                                                let (bot_id, fallback_svg) = avatar_identity.get();
                                                render_bot_avatar(
                                                    &render_avatar,
                                                    &bot_id,
                                                    fallback_svg.as_deref(),
                                                    BOT_HERO_AVATAR_SIZE,
                                                    false,
                                                )
                                            }
                                        })),
                                ),
                        )
                        .child(
                            view()
                                .mt(px(-20.0))
                                .h(px(26.0))
                                .w(move || {
                                    if show_docked_pill.get() {
                                        px(196.0)
                                    } else {
                                        px(260.0)
                                    }
                                })
                                .relative()
                                .items_center()
                                .justify_center()
                                .pointer_events(PointerEvents::BoxNone)
                                .bind_translate_y(&label_y)
                                .child(when(move || show_docked_pill.get(), {
                                    let on_open_activity = on_open_activity.clone();
                                    move || {
                                        let on_open_activity = on_open_activity.clone();
                                        button()
                                            .test_id("mobile-bot-chat-header-pill")
                                            .h(px(23.0))
                                            .px(px(10.0))
                                            .max_w(px(196.0))
                                            .min_w(px(0.0))
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(5.0))
                                            .rounded_full()
                                            .bg(theme::header_pane)
                                            .shadow(theme::floating_pane_shadow())
                                            .active(|style| style.opacity(0.76))
                                            .bind_opacity(&pill_opacity)
                                            .accessibility_label(move || {
                                                SharedString::from(if !activity_restored_to_name.get() {
                                                    turn_activity.with(|act| {
                                                        if let Some(v) = act.as_ref()
                                                            && !v.headline.trim().is_empty()
                                                        {
                                                            return v.headline.clone();
                                                        }
                                                        banner.with(|b| {
                                                            b.as_ref()
                                                                .map(|v| v.bot_name.clone())
                                                                .unwrap_or_else(|| "Bot".to_owned())
                                                        })
                                                    })
                                                } else {
                                                    banner.with(|b| {
                                                        b.as_ref()
                                                            .map(|v| v.bot_name.clone())
                                                            .unwrap_or_else(|| "Bot".to_owned())
                                                    })
                                                })
                                            })
                                            .on_press(move || {
                                                let has_items = !activity_restored_to_name
                                                    .get_untracked()
                                                    && turn_activity.with_untracked(|a| {
                                                        a.as_ref().is_some_and(|v| {
                                                            !v.summary.items.is_empty()
                                                        })
                                                    });
                                                if has_items {
                                                    crate::motion::tick();
                                                    turn_activity_open.set(true);
                                                } else if let Some(id) =
                                                    banner.with_untracked(|b| {
                                                        b.as_ref().map(|v| v.bot_id.clone())
                                                    })
                                                {
                                                    crate::motion::tick();
                                                    on_open_activity(&id);
                                                }
                                            })
                                            .child(dynamic(move || {
                                                if !activity_restored_to_name.get()
                                                    && let Some(act) = turn_activity.get()
                                                {
                                                    let is_running = act.summary.running_count > 0
                                                        || act.is_working_indicator;
                                                    let latest_failed = !is_running
                                                        && act.summary.latest_row().is_some_and(
                                                            |row| {
                                                                row.state
                                                                    == BotToolActivityState::Failed
                                                            },
                                                        );
                                                    let count_badge =
                                                        act.summary.count_badge_text();
                                                    let leading: AnyElement = if is_running {
                                                        let mut dot = view()
                                                            .size(px(6.0))
                                                            .rounded_full()
                                                            .flex_shrink_0()
                                                            .bg(theme::primary);
                                                        if !crate::motion::reduce_motion() {
                                                            dot = dot.animate_pulse();
                                                        }
                                                        dot.into_element()
                                                    } else if latest_failed {
                                                        svg(icon!("triangle-alert"))
                                                            .size(px(10.0))
                                                            .flex_shrink_0()
                                                            .text_color(theme::accent_red)
                                                            .into_element()
                                                    } else {
                                                        svg(icon!("check"))
                                                            .size(px(10.0))
                                                            .flex_shrink_0()
                                                            .text_color(theme::accent_green)
                                                            .into_element()
                                                    };

                                                    let mut row = view()
                                                        .min_w(px(0.0))
                                                        .flex_shrink(1.0)
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .child(leading)
                                                        .child(
                                                            text(act.headline)
                                                                .truncate()
                                                                .flex_shrink(1.0)
                                                                .min_w(px(0.0))
                                                                .text_size(px(11.5))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(if latest_failed {
                                                                    theme::accent_red()
                                                                } else if is_running {
                                                                    theme::foreground()
                                                                } else {
                                                                    theme::text_secondary()
                                                                }),
                                                        );
                                                    if let Some(count_text) = count_badge {
                                                        row = row.child(
                                                            view()
                                                                .flex_shrink_0()
                                                                .px(px(5.0))
                                                                .py(px(0.5))
                                                                .rounded_full()
                                                                .bg(if is_running {
                                                                    theme::primary().opacity(0.14)
                                                                } else {
                                                                    theme::block_surface()
                                                                })
                                                                .child(
                                                                    text(count_text)
                                                                        .text_size(px(9.5))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(
                                                                            if is_running {
                                                                                theme::primary()
                                                                            } else {
                                                                                theme::text_muted()
                                                                            },
                                                                        ),
                                                                ),
                                                        );
                                                    }
                                                    return row.into_element();
                                                }

                                                view()
                                                    .min_w(px(0.0))
                                                    .flex_shrink(1.0)
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(when(
                                                        move || {
                                                            banner.with(|b| {
                                                                b.as_ref().is_some_and(|v| {
                                                                    v.needs_you_count > 0
                                                                        || v.is_paused
                                                                        || v.active_worker_count > 0
                                                                        || v.managed_controlled_count
                                                                            > 0
                                                                })
                                                            })
                                                        },
                                                        move || {
                                                            view()
                                                                .size(px(6.0))
                                                                .rounded_full()
                                                                .flex_shrink_0()
                                                                .bg(move || {
                                                                    banner.with(|b| match b.as_ref()
                                                                    {
                                                                        Some(v)
                                                                            if v.needs_you_count
                                                                                > 0 =>
                                                                        {
                                                                            theme::accent_yellow()
                                                                        }
                                                                        Some(v) if v.is_paused => {
                                                                            theme::text_muted()
                                                                        }
                                                                        Some(v)
                                                                            if v.active_worker_count
                                                                                > 0
                                                                                || v.managed_controlled_count
                                                                                    > 0 =>
                                                                        {
                                                                            theme::accent_green()
                                                                        }
                                                                        _ => theme::text_muted(),
                                                                    })
                                                                })
                                                        },
                                                    ))
                                                    .child(
                                                        text(move || {
                                                            banner.with(|b| {
                                                                b.as_ref()
                                                                    .map(|v| v.bot_name.clone())
                                                                    .unwrap_or_default()
                                                            })
                                                        })
                                                        .truncate()
                                                        .flex_shrink(1.0)
                                                        .min_w(px(0.0))
                                                        .text_size(px(12.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::foreground),
                                                    )
                                                    .into_element()
                                            }))
                                    }
                                }))
                                .child(when(move || show_empty_copy.get(), {
                                    let on_open_activity = on_open_activity.clone();
                                    move || {
                                        let on_open_activity = on_open_activity.clone();
                                        button()
                                            .absolute()
                                            .inset(px(0.0))
                                            .items_center()
                                            .justify_center()
                                            .active(|style| style.opacity(0.72))
                                            .bind_opacity(&hero_name_opacity)
                                            .on_press(move || {
                                                if let Some(id) = banner.with_untracked(|b| {
                                                    b.as_ref().map(|v| v.bot_id.clone())
                                                }) {
                                                    crate::motion::tick();
                                                    on_open_activity(&id);
                                                }
                                            })
                                            .child(
                                                text(move || {
                                                    banner.with(|b| {
                                                        b.as_ref()
                                                            .map(|v| v.bot_name.clone())
                                                            .unwrap_or_else(|| "Bot".to_owned())
                                                    })
                                                })
                                                .truncate()
                                                .text_size(px(theme::font_heading()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::foreground)
                                                .text_center(),
                                            )
                                    }
                                })),
                        ),
                )
                .child(when(
                    move || show_empty_copy.get(),
                    move || {
                        view()
                            .test_id("mobile-bot-chat-empty-hero")
                            .absolute()
                            .top(px(108.0))
                            .left(px(theme::SPACING_XL))
                            .right(px(theme::SPACING_XL))
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .pointer_events(PointerEvents::None)
                            .bind_translate_y(&subtitle_y)
                            .bind_opacity(&subtitle_opacity)
                            .child(when(
                                move || {
                                    banner.with(|b| {
                                        b.as_ref()
                                            .is_some_and(|v| !v.bot_description.trim().is_empty())
                                    })
                                },
                                move || {
                                    text(move || {
                                        banner.with(|b| {
                                            b.as_ref()
                                                .map(|v| v.bot_description.trim().to_owned())
                                                .unwrap_or_default()
                                        })
                                    })
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary)
                                    .text_center()
                                },
                            ))
                            .child(
                                text(copy::text(
                                    "Say hi to start a conversation.",
                                    "打个招呼开始聊天吧。",
                                    "打聲招呼開始聊天吧。",
                                ))
                                .text_size(px(theme::font_detail()))
                                .text_color(theme::text_muted)
                                .text_center(),
                            )
                    },
                )),
        )
}

/// Native bottom sheet revealing the full ordered list of current-turn tool
/// and background-worker activities when the user taps the top Bot capsule on
/// mobile.
pub fn bot_turn_activity_sheet(
    open: Signal<bool>,
    banner: Signal<Option<BotChatBannerView>>,
    turn_activity: Signal<Option<BotTurnActivityView>>,
) -> impl IntoElement {
    effect(move || {
        let has_items =
            turn_activity.with(|act| act.as_ref().is_some_and(|v| !v.summary.items.is_empty()));
        if !has_items && open.get_untracked() {
            open.set(false);
        }
    });

    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .test_id("mobile-bot-turn-activity-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.72))
            .min_h(px(0.0))
            .flex_col()
            .child(sheet_header(
                move || {
                    let base = copy::text("Recent activity", "本轮动态", "本輪動態");
                    let bot_name = banner.with(|b| {
                        b.as_ref()
                            .map(|v| v.bot_name.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    });
                    let count = turn_activity
                        .with(|act| act.as_ref().map(|v| v.summary.items.len()).unwrap_or(0));
                    match (bot_name, count) {
                        (Some(name), n) if n > 0 => {
                            SharedString::from(format!("{name} · {base} ({n})"))
                        }
                        (Some(name), _) => SharedString::from(format!("{name} · {base}")),
                        (None, n) if n > 0 => SharedString::from(format!("{base} ({n})")),
                        (None, _) => SharedString::from(base),
                    }
                },
                move || open.set(false),
            ))
            .child(
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .w_full()
                    .child(sheet_body().child(dynamic(move || {
                        let Some(act) = turn_activity.get() else {
                            return view().into_element();
                        };
                        if act.summary.items.is_empty() {
                            return view().into_element();
                        }
                        let mut card = sheet_card();
                        for (idx, row) in act.summary.items.iter().rev().enumerate() {
                            if idx > 0 {
                                card = card.child(surface::row_divider());
                            }
                            let icon_badge: AnyElement = match row.state {
                                BotToolActivityState::Running => {
                                    let mut dot =
                                        view().size(px(7.0)).rounded_full().bg(theme::primary);
                                    if !crate::motion::reduce_motion() {
                                        dot = dot.animate_pulse();
                                    }
                                    view()
                                        .size(px(20.0))
                                        .rounded_full()
                                        .bg(theme::primary().opacity(0.14))
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .child(dot)
                                        .into_element()
                                }
                                BotToolActivityState::Completed => view()
                                    .size(px(20.0))
                                    .rounded_full()
                                    .bg(theme::accent_green().opacity(0.14))
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        svg(icon!("check"))
                                            .size(px(11.0))
                                            .text_color(theme::accent_green),
                                    )
                                    .into_element(),
                                BotToolActivityState::Failed => view()
                                    .size(px(20.0))
                                    .rounded_full()
                                    .bg(theme::accent_red().opacity(0.14))
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        svg(icon!("triangle-alert"))
                                            .size(px(11.0))
                                            .text_color(theme::accent_red),
                                    )
                                    .into_element(),
                            };

                            let mut text_col = view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(row.label.clone())
                                        .text_size(px(theme::font_body()))
                                        .font_weight(
                                            if row.state == BotToolActivityState::Running {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            },
                                        )
                                        .text_color(match row.state {
                                            BotToolActivityState::Failed => theme::accent_red(),
                                            BotToolActivityState::Running => theme::foreground(),
                                            BotToolActivityState::Completed => {
                                                theme::text_secondary()
                                            }
                                        }),
                                );
                            if let Some(detail) = row.detail.as_ref() {
                                text_col = text_col.child(
                                    text(detail.clone())
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                );
                            }

                            card = card.child(
                                view()
                                    .w_full()
                                    .px(px(theme::SPACING_MD))
                                    .py(px(theme::SPACING_SM + 2.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .child(icon_badge)
                                    .child(text_col),
                            );
                        }
                        card.into_element()
                    }))),
            ),
    )
}

/// Compact floating inline notice cards rendered below the Bot chat header ONLY
/// when there is actionable context (needs-you attention dock, active background
/// workers / managed sessions pill, paused / quota notice, First Look checklist,
/// or inline offer cards). Completely hidden during idle normal chat.
pub fn bot_chat_notices(host: BotChatBannerHost) -> impl IntoElement {
    let banner = host.banner;
    let busy = host.busy;
    let topics_error = host.topics_error;
    when(
        move || banner.with(has_bot_chat_notices) || topics_error.with(Option::is_some),
        move || {
            let on_pause = host.on_toggle_pause.clone();
            let on_accept_offer = host.on_accept_offer.clone();
            let on_archive_topic = host.on_archive_topic.clone();
            let on_delete_topic = host.on_delete_topic.clone();
            let on_open_needs_you = host.on_open_needs_you.clone();
            let on_open_activity = host.on_open_activity.clone();

            view()
                .w_full()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .pb(px(theme::SPACING_XS))
                .gap(px(theme::SPACING_XS))
                // Compact Needs-you attention card aligned with Desktop's chat dock
                .child(when(
                    move || banner.with(|b| b.as_ref().is_some_and(|v| v.needs_you_count > 0)),
                    {
                        let on_open_needs_you = on_open_needs_you.clone();
                        move || {
                            let on_open_needs_you = on_open_needs_you.clone();
                            let on_open_needs_you_btn = on_open_needs_you.clone();
                            view()
                                .test_id("mobile-bot-chat-needs-you-notice")
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(theme::SPACING_SM))
                                .px(px(theme::SPACING_MD))
                                .py(px(theme::SPACING_SM))
                                .rounded(px(14.0))
                                .bg(theme::accent_yellow().opacity(0.12))
                                .child(
                                    button()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .active(|style| style.opacity(0.7))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            on_open_needs_you();
                                        })
                                        .child(
                                            view()
                                                .size(px(7.0))
                                                .rounded_full()
                                                .flex_shrink_0()
                                                .bg(theme::accent_yellow),
                                        )
                                        .child(
                                            text(move || {
                                                banner.with(|b| {
                                                    let Some(v) = b.as_ref() else {
                                                        return String::new();
                                                    };
                                                    if let Some(title) = v
                                                        .needs_you_preview_title
                                                        .as_deref()
                                                        .filter(|s| !s.trim().is_empty())
                                                    {
                                                        if v.needs_you_count > 1 {
                                                            copy::fill(
                                                                "Needs you ({count}) · {title}",
                                                                "待你确认 ({count}) · {title}",
                                                                "待你確認 ({count}) · {title}",
                                                                &[
                                                                    (
                                                                        "count",
                                                                        v.needs_you_count
                                                                            .to_string(),
                                                                    ),
                                                                    ("title", title.to_owned()),
                                                                ],
                                                            )
                                                        } else {
                                                            copy::fill(
                                                                "Needs you · {title}",
                                                                "待你确认 · {title}",
                                                                "待你確認 · {title}",
                                                                &[("title", title.to_owned())],
                                                            )
                                                        }
                                                    } else {
                                                        copy::fill(
                                                            "{count} item(s) need you",
                                                            "{count} 项待你确认",
                                                            "{count} 項待你確認",
                                                            &[(
                                                                "count",
                                                                v.needs_you_count.to_string(),
                                                            )],
                                                        )
                                                    }
                                                })
                                            })
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::accent_yellow),
                                        ),
                                )
                                .child(
                                    action::tonal(
                                        copy::text("Review", "查看", "檢視"),
                                        move || {
                                            crate::motion::tick();
                                            on_open_needs_you_btn();
                                        },
                                    )
                                    .test_id("mobile-bot-chat-needs-you-review")
                                    .h(px(theme::SEGMENT_HEIGHT)),
                                )
                        }
                    },
                ))
                // Compact active background work / managed sessions strip aligned with Desktop
                .child(when(
                    move || {
                        banner.with(|b| {
                            b.as_ref().is_some_and(|v| {
                                v.active_worker_count > 0 || v.managed_session_count > 0
                            })
                        })
                    },
                    {
                        let on_open_activity = on_open_activity.clone();
                        move || {
                            let on_open_activity = on_open_activity.clone();
                            button()
                                .test_id("mobile-bot-chat-live-work-notice")
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(theme::SPACING_SM))
                                .px(px(theme::SPACING_MD))
                                .py(px(7.0))
                                .rounded(px(14.0))
                                .bg(theme::block_surface)
                                .active(|style| style.opacity(0.7))
                                .on_press(move || {
                                    if let Some(bot_id) = banner
                                        .with_untracked(|b| b.as_ref().map(|v| v.bot_id.clone()))
                                    {
                                        crate::motion::tick();
                                        on_open_activity(&bot_id);
                                    }
                                })
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            view()
                                                .size(px(7.0))
                                                .rounded_full()
                                                .flex_shrink_0()
                                                .bg(move || {
                                                    banner.with(|b| {
                                                        if b.as_ref().is_some_and(|v| {
                                                            v.active_worker_count > 0
                                                                || v.managed_controlled_count > 0
                                                        }) {
                                                            theme::accent_green()
                                                        } else {
                                                            theme::accent_yellow()
                                                        }
                                                    })
                                                }),
                                        )
                                        .child(
                                            text(move || {
                                                banner.with(|b| {
                                                    let Some(v) = b.as_ref() else {
                                                        return String::new();
                                                    };
                                                    match (
                                                        v.active_worker_count,
                                                        v.managed_session_count,
                                                    ) {
                                                        (w, m) if w > 0 && m > 0 => copy::fill(
                                                            "Running {w} task(s) · {m} managed session(s)",
                                                            "正在运行 {w} 个后台任务 · {m} 个托管会话",
                                                            "正在執行 {w} 個背景任務 · {m} 個託管會話",
                                                            &[
                                                                ("w", w.to_string()),
                                                                ("m", m.to_string()),
                                                            ],
                                                        ),
                                                        (1, _) => copy::text(
                                                            "Running 1 background task",
                                                            "正在运行 1 个后台任务",
                                                            "正在執行 1 個背景任務",
                                                        )
                                                        .to_owned(),
                                                        (w, _) if w > 1 => copy::fill(
                                                            "Running {w} background tasks",
                                                            "正在运行 {w} 个后台任务",
                                                            "正在執行 {w} 個背景任務",
                                                            &[("w", w.to_string())],
                                                        ),
                                                        (_, 1) => copy::text(
                                                            "1 managed session active",
                                                            "1 个托管会话进行中",
                                                            "1 個託管會話進行中",
                                                        )
                                                        .to_owned(),
                                                        (_, m) if m > 1 => copy::fill(
                                                            "{m} managed sessions active",
                                                            "{m} 个托管会话进行中",
                                                            "{m} 個託管會話進行中",
                                                            &[("m", m.to_string())],
                                                        ),
                                                        _ => String::new(),
                                                    }
                                                })
                                            })
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::text_secondary),
                                        ),
                                )
                                .child(
                                    svg(icon!("chevron-right"))
                                        .size(px(14.0))
                                        .flex_shrink_0()
                                        .text_color(theme::text_muted),
                                )
                        }
                    },
                ))
                // Archived direct-topic read-only notice with Restore & Delete actions
                .child(when(
                    move || banner.with(|b| b.as_ref().is_some_and(|v| v.active_topic_is_archived)),
                    move || {
                        let on_archive_topic = on_archive_topic.clone();
                        let on_delete_topic = on_delete_topic.clone();
                        view()
                            .test_id("mobile-bot-archived-topic-notice")
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .px(px(theme::SPACING_MD))
                            .py(px(theme::SPACING_SM))
                            .rounded(px(14.0))
                            .bg(theme::block_surface)
                            .child(
                                text(copy::text(
                                    "Archived topic · Read-only",
                                    "已归档话题 · 只读",
                                    "已封存話題 · 唯讀",
                                ))
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_secondary),
                            )
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_XS))
                                    .child(
                                        action::tonal(
                                            copy::text("Restore", "恢复", "恢復"),
                                            move || {
                                                if let Some((bot_id, sid)) =
                                                    banner.with_untracked(|b| {
                                                        b.as_ref().and_then(|v| {
                                                            v.active_session_id
                                                                .clone()
                                                                .map(|sid| (v.bot_id.clone(), sid))
                                                        })
                                                    })
                                                {
                                                    on_archive_topic(&bot_id, &sid, false);
                                                }
                                            },
                                        )
                                        .test_id("mobile-bot-archived-topic-restore")
                                        .h(px(theme::SEGMENT_HEIGHT))
                                        .disabled(move || busy.get()),
                                    )
                                    .child(when(
                                        move || {
                                            banner.with(|b| {
                                                b.as_ref().is_some_and(|v| {
                                                    mobile_bot_topic_menu_capabilities(
                                                        v.is_cloud_assistant,
                                                        v.active_topic_is_home,
                                                        v.active_topic_is_archived,
                                                    )
                                                    .can_delete_topic
                                                        && v.active_session_id.is_some()
                                                })
                                            })
                                        },
                                        {
                                            let on_delete_topic = on_delete_topic.clone();
                                            move || {
                                                let on_delete_topic = on_delete_topic.clone();
                                                action::tonal_danger(
                                                    copy::text("Delete", "删除", "刪除"),
                                                    move || {
                                                        if let Some((bot_id, sid, title)) = banner
                                                            .with_untracked(|b| {
                                                                b.as_ref().and_then(|v| {
                                                                    if !mobile_bot_topic_menu_capabilities(
                                                                        v.is_cloud_assistant,
                                                                        v.active_topic_is_home,
                                                                        v.active_topic_is_archived,
                                                                    )
                                                                    .can_delete_topic
                                                                    {
                                                                        return None;
                                                                    }
                                                                    v.active_session_id
                                                                        .clone()
                                                                        .map(|sid| {
                                                                            (
                                                                                v.bot_id.clone(),
                                                                                sid,
                                                                                v.active_topic_title
                                                                                    .clone(),
                                                                            )
                                                                        })
                                                                })
                                                            })
                                                        {
                                                            let on_delete = on_delete_topic.clone();
                                                            confirm_delete_archived_topic(
                                                                title,
                                                                move || on_delete(&bot_id, &sid),
                                                            );
                                                        }
                                                    },
                                                )
                                                .test_id("mobile-bot-archived-topic-delete")
                                                .h(px(theme::SEGMENT_HEIGHT))
                                                .disabled(move || busy.get())
                                            }
                                        },
                                    )),
                            )
                    },
                ))
                // Inline direct-topic RPC error notice (surfaces errors even when sheet is closed)
                .child(when(
                    move || topics_error.with(Option::is_some),
                    move || {
                        view()
                            .test_id("mobile-bot-topics-error-notice")
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .px(px(theme::SPACING_MD))
                            .py(px(theme::SPACING_SM))
                            .rounded(px(14.0))
                            .bg(theme::block_surface)
                            .child(
                                text(move || topics_error.get().unwrap_or_default())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::accent_red),
                            )
                            .child(
                                button()
                                    .accessibility_label(copy::text("Dismiss", "关闭", "關閉"))
                                    .size(px(28.0))
                                    .items_center()
                                    .justify_center()
                                    .on_press(move || topics_error.set(None))
                                    .child(
                                        svg(icon!("x"))
                                            .size(px(14.0))
                                            .text_color(theme::text_muted),
                                    ),
                            )
                    },
                ))
                // Paused or quota-resume compact pill card
                .child(when(
                    move || {
                        banner.with(|b| {
                            b.as_ref()
                                .is_some_and(|v| v.is_paused || v.quota_resume_caption.is_some())
                        })
                    },
                    move || {
                        let on_pause = on_pause.clone();
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .px(px(theme::SPACING_MD))
                            .py(px(theme::SPACING_SM))
                            .rounded(px(14.0))
                            .bg(theme::block_surface)
                            .child(
                                text(move || {
                                    banner.with(|b| {
                                        let Some(v) = b.as_ref() else {
                                            return String::new();
                                        };
                                        if let Some(caption) = &v.quota_resume_caption {
                                            caption.clone()
                                        } else {
                                            copy::text("Bot is paused", "Bot 已暂停", "Bot 已暫停")
                                                .to_owned()
                                        }
                                    })
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_secondary),
                            )
                            .child(when(
                                move || banner.with(|b| b.as_ref().is_some_and(|v| v.is_paused)),
                                move || {
                                    let on_pause = on_pause.clone();
                                    action::tonal(
                                        copy::text("Resume", "恢复", "恢復"),
                                        move || {
                                            if let Some(id) = banner.with_untracked(|b| {
                                                b.as_ref().map(|v| v.bot_id.clone())
                                            }) {
                                                on_pause(&id, false);
                                            }
                                        },
                                    )
                                    .h(px(theme::SEGMENT_HEIGHT))
                                    .disabled(move || busy.get())
                                },
                            ))
                    },
                ))
                // First Look checklist progress pill
                .child(when(
                    move || {
                        banner.with(|b| {
                            b.as_ref()
                                .and_then(|v| v.first_look_summary.as_ref())
                                .is_some()
                        })
                    },
                    move || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(theme::SPACING_SM))
                            .px(px(theme::SPACING_MD))
                            .py(px(theme::SPACING_SM))
                            .rounded(px(14.0))
                            .bg(theme::block_surface)
                            .child(
                                svg(icon!("sparkles"))
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme::primary),
                            )
                            .child(
                                text(move || {
                                    banner.with(|b| {
                                        b.as_ref()
                                            .and_then(|v| v.first_look_summary.clone())
                                            .unwrap_or_default()
                                    })
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_secondary),
                            )
                    },
                ))
                // Inline interactive offer cards (excluding authorize_project offers)
                .child(when(
                    move || {
                        banner.with(|b| {
                            b.as_ref()
                                .is_some_and(|v| !visible_bot_offers(&v.offers).is_empty())
                        })
                    },
                    move || {
                        let on_accept_offer = on_accept_offer.clone();
                        view().gap(px(theme::SPACING_XS)).child(each(
                            move || {
                                banner.with(|b| {
                                    b.as_ref()
                                        .map(|v| visible_bot_offers(&v.offers))
                                        .unwrap_or_default()
                                })
                            },
                            |offer| offer.offer_id.clone(),
                            move |offer, _| {
                                let on_accept = on_accept_offer.clone();
                                let oid = offer.with(|o| o.offer_id.clone());
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(theme::SPACING_SM))
                                    .px(px(theme::SPACING_MD))
                                    .py(px(theme::SPACING_SM))
                                    .rounded(px(14.0))
                                    .bg(theme::block_surface)
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .gap(px(2.0))
                                            .child(
                                                text(move || offer.with(|o| o.title.clone()))
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(
                                                text(move || offer.with(|o| o.description.clone()))
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_muted),
                                            ),
                                    )
                                    .child(when(
                                        move || offer.with(|o| o.accepted),
                                        move || {
                                            surface::badge(
                                                move || {
                                                    SharedString::from(
                                                        offer.with(|o| o.action_label.clone()),
                                                    )
                                                },
                                                theme::text_secondary,
                                            )
                                        },
                                    ))
                                    .child(when(move || offer.with(|o| !o.accepted), {
                                        let oid = oid.clone();
                                        let on_accept = on_accept.clone();
                                        move || {
                                            let oid = oid.clone();
                                            let on_accept = on_accept.clone();
                                            let label = offer.with(|o| o.action_label.clone());
                                            action::solid(SharedString::from(label), move || {
                                                if let Some(bot_id) = banner.with_untracked(|b| {
                                                    b.as_ref().map(|v| v.bot_id.clone())
                                                }) {
                                                    on_accept(&bot_id, &oid);
                                                }
                                            })
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get())
                                        }
                                    }))
                            },
                        ))
                    },
                ))
        },
    )
}

fn resolve_topics_sheet_state(
    bot_id: Option<&str>,
    sidebar_bots: &[BotSidebarRowView],
    banner: Option<&BotChatBannerView>,
) -> (String, bool, Vec<BotDirectTopicView>) {
    let Some(bot_id) = bot_id else {
        return (String::new(), false, Vec::new());
    };
    if let Some(row) = sidebar_bots.iter().find(|row| row.bot_id == bot_id) {
        return (
            row.name.clone(),
            row.bot_kind == BotSidebarBotKind::CloudAssistant,
            row.topics.clone(),
        );
    }
    if let Some(view) = banner.filter(|view| view.bot_id == bot_id) {
        return (
            view.bot_name.clone(),
            view.is_cloud_assistant,
            view.topics.clone(),
        );
    }
    (String::new(), false, Vec::new())
}

#[allow(clippy::too_many_arguments)]
fn bot_topic_sheet_row(
    topic: ReadSignal<BotDirectTopicView>,
    is_cloud_assistant: bool,
    busy: Signal<bool>,
    on_select: BotSelectTopicCallback,
    on_request_rename: BotTopicRenameRequestCallback,
    on_archive: BotArchiveTopicCallback,
    on_delete: BotDeleteTopicCallback,
) -> impl IntoElement {
    let bot_id = topic.with_untracked(|t| t.bot_id.clone());
    let session_id = topic.with_untracked(|t| t.session_id.clone());
    let is_home = topic.with_untracked(|t| t.is_home);

    let row_test_id = format!("mobile-bot-topic-sheet-row-{session_id}");
    let rename_test_id = format!("mobile-bot-topic-rename-{session_id}");
    let archive_test_id = format!("mobile-bot-topic-archive-{session_id}");
    let unarchive_test_id = format!("mobile-bot-topic-unarchive-{session_id}");
    let delete_test_id = format!("mobile-bot-topic-delete-{session_id}");

    let select_bot = bot_id.clone();
    let select_session = session_id.clone();
    let rename_bot = bot_id.clone();
    let rename_session = session_id.clone();
    let archive_bot = bot_id.clone();
    let archive_session = session_id.clone();
    let delete_bot = bot_id;
    let delete_session = session_id;

    view()
        .w_full()
        .min_h(px(48.0))
        .px(px(theme::SPACING_SM))
        .py(px(6.0))
        .rounded(px(theme::RADIUS_CHIP))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_XS))
        .bg(move || {
            if topic.with(|t| t.is_active) {
                theme::sidebar_selected_bg()
            } else {
                transparent_black()
            }
        })
        .child(
            button()
                .test_id(&row_test_id)
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(36.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(theme::RADIUS_CHIP))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .active(|style| style.bg(theme::row_pressed_bg()))
                .on_press(move || {
                    crate::motion::tick();
                    on_select(&select_bot, &select_session);
                })
                .child(
                    svg(if is_home {
                        icon!("message-square")
                    } else {
                        icon!("hash")
                    })
                    .size(px(15.0))
                    .flex_shrink_0()
                    .text_color(move || {
                        if topic.with(|t| t.is_active) {
                            theme::foreground()
                        } else {
                            theme::text_secondary()
                        }
                    }),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(move || topic.with(bot_topic_display_title))
                                .truncate()
                                .text_size(px(theme::font_body()))
                                .font_weight(FontWeight::MEDIUM)
                                .style_when(
                                    move || topic.with(|t| t.is_active),
                                    |style| style.font_weight(FontWeight::SEMIBOLD),
                                )
                                .text_color(move || {
                                    if topic.with(|t| t.is_archived && !t.is_active) {
                                        theme::text_muted()
                                    } else {
                                        theme::foreground()
                                    }
                                }),
                        )
                        .child(when(
                            move || {
                                topic.with(|t| {
                                    t.preview.as_deref().is_some_and(|p| !p.trim().is_empty())
                                })
                            },
                            move || {
                                text(move || topic.with(|t| t.preview.clone().unwrap_or_default()))
                                    .truncate()
                                    .text_size(px(theme::font_micro()))
                                    .text_color(theme::text_muted)
                            },
                        )),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(when(
                            move || topic.with(|t| t.unread_count > 0),
                            move || {
                                view()
                                    .h(px(18.0))
                                    .min_w(px(18.0))
                                    .px(px(5.0))
                                    .rounded_full()
                                    .bg(theme::accent_green)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(move || {
                                            let count = topic.with(|t| t.unread_count);
                                            if count > 99 {
                                                "99+".to_owned()
                                            } else {
                                                count.to_string()
                                            }
                                        })
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::primary_foreground),
                                    )
                            },
                        ))
                        .child(when(
                            move || topic.with(|t| t.pending_attention_count > 0 || t.is_running),
                            move || {
                                view().size(px(7.0)).rounded_full().bg(move || {
                                    if topic.with(|t| t.pending_attention_count > 0) {
                                        theme::accent_yellow()
                                    } else {
                                        theme::accent_green()
                                    }
                                })
                            },
                        ))
                        .child(when(
                            move || topic.with(|t| t.is_active),
                            move || {
                                svg(icon!("check"))
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme::primary)
                            },
                        )),
                ),
        )
        .child(when(
            move || !is_home,
            move || {
                let on_request_rename = on_request_rename.clone();
                let on_archive = on_archive.clone();
                let on_delete = on_delete.clone();
                let rename_bot = rename_bot.clone();
                let rename_session = rename_session.clone();
                let archive_bot = archive_bot.clone();
                let archive_session = archive_session.clone();
                let delete_bot = delete_bot.clone();
                let delete_session = delete_session.clone();
                let rename_test_id = rename_test_id.clone();
                let archive_test_id = archive_test_id.clone();
                let unarchive_test_id = unarchive_test_id.clone();
                let delete_test_id = delete_test_id.clone();

                let caps = mobile_bot_topic_menu_capabilities(is_cloud_assistant, is_home, false);
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(when(
                        move || caps.can_rename_topic,
                        move || {
                            let on_request_rename = on_request_rename.clone();
                            let rename_bot = rename_bot.clone();
                            let rename_session = rename_session.clone();
                            let rename_test_id = rename_test_id.clone();
                            button()
                                .test_id(&rename_test_id)
                                .accessibility_label(copy::text(
                                    "Rename topic",
                                    "重命名旁聊",
                                    "重新命名旁聊",
                                ))
                                .size(px(32.0))
                                .rounded(px(theme::RADIUS_CHIP))
                                .items_center()
                                .justify_center()
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .disabled(move || busy.get())
                                .on_press(move || {
                                    crate::motion::tick();
                                    let current_title = topic.with_untracked(|t| t.title.clone());
                                    on_request_rename(&rename_bot, &rename_session, &current_title);
                                })
                                .child(
                                    svg(icon!("pencil"))
                                        .size(px(14.0))
                                        .text_color(theme::text_secondary),
                                )
                        },
                    ))
                    .child(dynamic(move || {
                        let archived = topic.with(|t| t.is_archived);
                        let on_archive = on_archive.clone();
                        let archive_bot = archive_bot.clone();
                        let archive_session = archive_session.clone();
                        let test_id = if archived {
                            unarchive_test_id.clone()
                        } else {
                            archive_test_id.clone()
                        };
                        let label = if archived {
                            copy::text("Unarchive topic", "取消归档旁聊", "取消封存旁聊")
                        } else {
                            copy::text("Archive topic", "归档旁聊", "封存旁聊")
                        };
                        let icon_src = if archived {
                            icon!("rotate-ccw")
                        } else {
                            icon!("file-archive")
                        };
                        button()
                            .test_id(&test_id)
                            .accessibility_label(label)
                            .size(px(32.0))
                            .rounded(px(theme::RADIUS_CHIP))
                            .items_center()
                            .justify_center()
                            .active(|style| style.bg(theme::row_pressed_bg()))
                            .disabled(move || busy.get())
                            .on_press(move || {
                                crate::motion::tick();
                                on_archive(&archive_bot, &archive_session, !archived);
                            })
                            .child(
                                svg(icon_src)
                                    .size(px(14.0))
                                    .text_color(theme::text_secondary),
                            )
                    }))
                    .child(when(
                        move || {
                            topic.with(|t| {
                                mobile_bot_topic_menu_capabilities(
                                    is_cloud_assistant,
                                    t.is_home,
                                    t.is_archived,
                                )
                                .can_delete_topic
                            })
                        },
                        move || {
                            let on_delete = on_delete.clone();
                            let delete_bot = delete_bot.clone();
                            let delete_session = delete_session.clone();
                            button()
                                .test_id(&delete_test_id)
                                .accessibility_label(copy::text(
                                    "Delete topic",
                                    "删除旁聊",
                                    "刪除旁聊",
                                ))
                                .size(px(32.0))
                                .rounded(px(theme::RADIUS_CHIP))
                                .items_center()
                                .justify_center()
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .disabled(move || busy.get())
                                .on_press(move || {
                                    crate::motion::tick();
                                    let title = topic.with_untracked(bot_topic_display_title);
                                    let on_delete = on_delete.clone();
                                    let delete_bot = delete_bot.clone();
                                    let delete_session = delete_session.clone();
                                    confirm_delete_archived_topic(title, move || {
                                        on_delete(&delete_bot, &delete_session);
                                    });
                                })
                                .child(
                                    svg(icon!("trash-2"))
                                        .size(px(14.0))
                                        .text_color(theme::accent_red),
                                )
                        },
                    ))
            },
        ))
}

/// Bottom sheet for switching between a Bot's main chat and parallel side topics,
/// creating a new side topic, renaming side topics, archiving/restoring them,
/// and permanently deleting archived side topics.
#[allow(clippy::too_many_arguments)]
pub fn bot_topics_sheet(
    open_bot_id: Signal<Option<String>>,
    sidebar_bots: Signal<Vec<BotSidebarRowView>>,
    banner: Signal<Option<BotChatBannerView>>,
    busy: Signal<bool>,
    error: Signal<Option<SharedString>>,
    on_select_topic: BotSelectTopicCallback,
    on_create_topic: BotCreateTopicCallback,
    on_request_rename: BotTopicRenameRequestCallback,
    on_archive_topic: BotArchiveTopicCallback,
    on_delete_topic: BotDeleteTopicCallback,
    on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
    let show_archived = signal(false);

    // Reset collapsed state and clear stale errors from another Bot whenever
    // the sheet opens for a (possibly different) Bot or closes.
    effect(move || {
        let cur = open_bot_id.get();
        show_archived.set(false);
        if cur.is_some() {
            error.set(None);
        }
    });

    // Dismiss orphan topics sheet if Bots are reset/disabled or the target Bot is deleted.
    effect(move || {
        let Some(target_bot_id) = open_bot_id.get() else {
            return;
        };
        let exists = sidebar_bots.with(|rows| rows.iter().any(|row| row.bot_id == target_bot_id))
            || banner.with(|view| view.as_ref().is_some_and(|v| v.bot_id == target_bot_id));
        if !exists {
            open_bot_id.set(None);
        }
    });

    let resolved = computed(move || {
        let bot_id = open_bot_id.get();
        sidebar_bots.with(|rows| {
            banner.with(|view| resolve_topics_sheet_state(bot_id.as_deref(), rows, view.as_ref()))
        })
    });
    let partitioned =
        computed(move || resolved.with(|(_, _, topics)| partition_direct_topics(topics)));

    let close_for_backdrop = on_close.clone();
    let close_for_header = on_close.clone();
    let close_for_select = on_close.clone();
    let close_for_create = on_close.clone();

    let select_and_close: BotSelectTopicCallback = Rc::new(move |bot_id, session_id| {
        open_bot_id.set(None);
        close_for_select();
        on_select_topic(bot_id, session_id);
    });

    bottom_sheet(
        move || open_bot_id.with(Option::is_some),
        move || {
            open_bot_id.set(None);
            show_archived.set(false);
            close_for_backdrop();
        },
        view()
            .test_id("mobile-bot-topics-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.80))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Direct topics", "话题列表", "話題列表"),
                move || {
                    open_bot_id.set(None);
                    show_archived.set(false);
                    close_for_header();
                },
            ))
            .child(
                view()
                    .w_full()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::SPACING_SM))
                    .pl(px(theme::SPACING_XL))
                    .pr(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XS))
                    .child(
                        text(move || {
                            if let Some(err) = error.get() {
                                err
                            } else {
                                let name = resolved.with(|(name, _, _)| name.clone());
                                let active_count = partitioned.with(|(active, _)| active.len());
                                if name.is_empty() {
                                    copy::fill(
                                        "{count} active",
                                        "{count} 个活跃话题",
                                        "{count} 個活躍話題",
                                        &[("count", active_count.to_string())],
                                    )
                                    .into()
                                } else {
                                    copy::fill(
                                        "{name} · {count} active",
                                        "{name} · {count} 个活跃话题",
                                        "{name} · {count} 個活躍話題",
                                        &[("name", name), ("count", active_count.to_string())],
                                    )
                                    .into()
                                }
                            }
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_caption()))
                        .text_color(move || {
                            if error.with(Option::is_some) {
                                theme::accent_red()
                            } else {
                                theme::text_muted()
                            }
                        }),
                    )
                    .child(when(
                        move || resolved.with(|(_, is_cloud, _)| !*is_cloud),
                        move || {
                            let close_for_create = close_for_create.clone();
                            let on_create_topic = on_create_topic.clone();
                            action::tonal(
                                copy::text("New topic", "新建旁聊", "新增旁聊"),
                                move || {
                                    if let Some(bot_id) = open_bot_id.get_untracked() {
                                        crate::motion::tick();
                                        open_bot_id.set(None);
                                        show_archived.set(false);
                                        close_for_create();
                                        on_create_topic(&bot_id, None);
                                    }
                                },
                            )
                            .test_id("mobile-bot-topics-sheet-new")
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get())
                        },
                    )),
            )
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    sheet_body()
                        .child(sheet_card().child(each(
                            move || partitioned.with(|(active, _)| active.clone()),
                            |topic| topic.session_id.clone(),
                            {
                                let select_and_close = select_and_close.clone();
                                let on_request_rename = on_request_rename.clone();
                                let on_archive_topic = on_archive_topic.clone();
                                let on_delete_topic = on_delete_topic.clone();
                                move |topic, _| {
                                    let is_cloud = resolved.with_untracked(|(_, c, _)| *c);
                                    bot_topic_sheet_row(
                                        topic,
                                        is_cloud,
                                        busy,
                                        select_and_close.clone(),
                                        on_request_rename.clone(),
                                        on_archive_topic.clone(),
                                        on_delete_topic.clone(),
                                    )
                                }
                            },
                        )))
                        .child(when(
                            move || partitioned.with(|(_, archived)| !archived.is_empty()),
                            move || {
                                let select_and_close = select_and_close.clone();
                                let on_request_rename = on_request_rename.clone();
                                let on_archive_topic = on_archive_topic.clone();
                                let on_delete_topic = on_delete_topic.clone();
                                view()
                                    .w_full()
                                    .flex_col()
                                    .gap(px(theme::SPACING_XS))
                                    .child(
                                        button()
                                            .test_id("mobile-bot-topics-archived-toggle")
                                            .w_full()
                                            .h(px(36.0))
                                            .px(px(theme::SPACING_SM))
                                            .rounded(px(theme::RADIUS_CHIP))
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                crate::motion::tick();
                                                show_archived.update(|open| *open = !*open);
                                            })
                                            .child(
                                                text(move || {
                                                    let count = partitioned
                                                        .with(|(_, archived)| archived.len());
                                                    copy::fill(
                                                        "Archived ({count})",
                                                        "已归档 ({count})",
                                                        "已封存 ({count})",
                                                        &[("count", count.to_string())],
                                                    )
                                                })
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_muted),
                                            )
                                            .child(dynamic(move || {
                                                svg(if show_archived.get() {
                                                    icon!("chevron-up")
                                                } else {
                                                    icon!("chevron-down")
                                                })
                                                .size(px(14.0))
                                                .text_color(theme::text_muted)
                                            })),
                                    )
                                    .child(when(
                                        move || show_archived.get(),
                                        move || {
                                            let select_and_close = select_and_close.clone();
                                            let on_request_rename = on_request_rename.clone();
                                            let on_archive_topic = on_archive_topic.clone();
                                            let on_delete_topic = on_delete_topic.clone();
                                            sheet_card().child(each(
                                                move || {
                                                    partitioned
                                                        .with(|(_, archived)| archived.clone())
                                                },
                                                |topic| topic.session_id.clone(),
                                                move |topic, _| {
                                                    let is_cloud =
                                                        resolved.with_untracked(|(_, c, _)| *c);
                                                    bot_topic_sheet_row(
                                                        topic,
                                                        is_cloud,
                                                        busy,
                                                        select_and_close.clone(),
                                                        on_request_rename.clone(),
                                                        on_archive_topic.clone(),
                                                        on_delete_topic.clone(),
                                                    )
                                                },
                                            ))
                                        },
                                    ))
                            },
                        )),
                ),
            ),
    )
}

#[derive(Clone, Debug, PartialEq)]
struct BotStripDrag {
    bot_id: String,
    start_index: usize,
    delta_x: f32,
}

/// Computes the slot delta for a horizontal drag displacement across the Bots strip.
pub(crate) fn drag_steps_for_delta(delta_x: f32) -> isize {
    (delta_x / BOT_TILE_PITCH).round() as isize
}

fn sibling_shift_x(index: usize, count: usize, drag: &BotStripDrag) -> f32 {
    if count <= 1 {
        return 0.0;
    }
    let steps = drag_steps_for_delta(drag.delta_x);
    let target = (drag.start_index as isize + steps).clamp(0, (count - 1) as isize) as usize;
    if drag.start_index < target && index > drag.start_index && index <= target {
        -BOT_TILE_PITCH
    } else if target < drag.start_index && index >= target && index < drag.start_index {
        BOT_TILE_PITCH
    } else {
        0.0
    }
}

/// Maximum number of mini Bot avatars shown inline on the right of the
/// collapsed `Bots` header row before showing a `+N` overflow badge.
const MAX_COLLAPSED_BOT_AVATARS: usize = 4;

/// Returns `(visible_count, overflow_count)` for the collapsed sidebar Bot preview.
fn collapsed_bot_preview_counts(total: usize) -> (usize, usize) {
    let visible = total.min(MAX_COLLAPSED_BOT_AVATARS);
    (visible, total.saturating_sub(visible))
}

/// Compact row of shrunken circular Bot avatars shown on the right of the
/// collapsed `Bots` header row.
fn collapsed_bot_avatars(
    bots: Signal<Vec<BotSidebarRowView>>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_expand: Rc<dyn Fn()>,
) -> impl IntoElement {
    view()
        .test_id("mobile-sidebar-bots-collapsed-avatars")
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(each(
            move || {
                bots.with(|items| {
                    let (visible, _) = collapsed_bot_preview_counts(items.len());
                    items.iter().take(visible).cloned().collect::<Vec<_>>()
                })
            },
            |row| row.bot_id.clone(),
            move |row, _| {
                let bot_id = row.with_untracked(|r| r.bot_id.clone());
                let tile_name = row.with_untracked(|r| r.name.clone());
                let render_avatar = render_avatar.clone();
                let on_select = on_select_bot.clone();
                let avatar_id = bot_id.clone();
                let press_id = bot_id.clone();

                button()
                    .test_id(&format!("mobile-sidebar-bot-mini-{bot_id}"))
                    .accessibility_label(tile_name)
                    .relative()
                    .size(px(26.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        if row.with(|r| r.active) {
                            theme::sidebar_selected_bg()
                        } else {
                            theme::block_surface()
                        }
                    })
                    .border(px(1.5))
                    .border_color(move || {
                        if row.with(|r| r.active) {
                            theme::foreground()
                        } else {
                            theme::border_subtle()
                        }
                    })
                    .active(|style| style.opacity(0.7))
                    .on_press(move || {
                        crate::motion::tick();
                        on_select(&press_id);
                    })
                    .child(dynamic(move || {
                        let fallback_svg = row.with(|r| r.avatar_svg.clone());
                        render_bot_avatar(
                            &render_avatar,
                            &avatar_id,
                            fallback_svg.as_deref(),
                            20.0,
                            false,
                        )
                    }))
                    .child(when(
                        move || {
                            row.with(|r| {
                                r.needs_you_count > 0
                                    || r.unread_count > 0
                                    || r.is_running
                                    || r.active_workers > 0
                                    || r.is_paused
                            })
                        },
                        move || {
                            view()
                                .absolute()
                                .right(px(-1.0))
                                .bottom(px(-1.0))
                                .size(px(8.0))
                                .rounded_full()
                                .border(px(1.5))
                                .border_color(theme::sidebar_bg)
                                .pointer_events(PointerEvents::None)
                                .bg(move || {
                                    row.with(|r| {
                                        if r.needs_you_count > 0 {
                                            theme::accent_yellow()
                                        } else if r.unread_count > 0
                                            || r.is_running
                                            || r.active_workers > 0
                                        {
                                            theme::accent_green()
                                        } else {
                                            theme::text_muted()
                                        }
                                    })
                                })
                        },
                    ))
            },
        ))
        .child(when(
            move || bots.with(|items| collapsed_bot_preview_counts(items.len()).1 > 0),
            move || {
                let on_expand = on_expand.clone();
                button()
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded_full()
                    .bg(theme::fill)
                    .items_center()
                    .justify_center()
                    .active(|style| style.opacity(0.65))
                    .accessibility_label(copy::text("Expand Bots", "展开 Bots", "展開 Bots"))
                    .on_press(move || {
                        crate::motion::tick();
                        on_expand();
                    })
                    .child(
                        text(move || {
                            let (_, overflow) =
                                bots.with(|items| collapsed_bot_preview_counts(items.len()));
                            format!("+{overflow}")
                        })
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::sidebar_text_muted),
                    )
            },
        ))
}

/// Horizontal animated `Bots` strip rendered above `Projects` inside the mobile
/// sidebar drawer (Split Mode). Hidden completely when the user has not created
/// any Bots yet, or when an active sidebar search matches zero Bots/topics.
///
/// Keeps Split Mode compact by showing ONLY the single horizontal avatar strip
/// (no per-Bot topic sub-list squeezing Projects): tap a Bot to enter its chat
/// and switch topics there, or collapse Projects to morph smoothly into the
/// full-height vertical Bots sidebar. When a search query is active, filters
/// the strip and surfaces matching Bot direct topics inline so unified sidebar
/// search covers both Project sessions and Bot sessions seamlessly.
#[allow(clippy::too_many_arguments)]
pub fn bot_sidebar_section(
    bots: Signal<Vec<BotSidebarRowView>>,
    rooms: Signal<Vec<BotRoomSidebarRowView>>,
    needs_you_count: Signal<usize>,
    query: Signal<String>,
    collapsed: Signal<bool>,
    on_toggle_collapsed: Rc<dyn Fn()>,
    layout_morph: Signal<BotSidebarMorph>,
    render_avatar: Option<BotAvatarRenderer>,
    armed_menu_key: Rc<dyn Fn() -> Option<String>>,
    on_dismiss_menu: Rc<dyn Fn()>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_select_topic: BotSelectTopicCallback,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_reorder_bot: BotReorderCallback,
    on_select_room: Rc<dyn Fn(&str)>,
    on_long_press_room: BotRoomSidebarLongPressCallback,
    on_open_needs_you: Rc<dyn Fn()>,
) -> impl IntoElement {
    let drag: Signal<Option<BotStripDrag>> = signal(None);
    let is_searching = computed(move || !query.with(|q| q.trim().is_empty()));
    let visible_bots = computed(move || {
        let q = query.get();
        if q.trim().is_empty() {
            bots.get()
        } else {
            bots.with(|items| {
                filter_and_sort_full_sidebar_bots(
                    items,
                    &q,
                    BotSidebarCategory::All,
                    &BotSidebarFilters::default(),
                )
            })
        }
    });
    let visible_rooms = computed(move || {
        let q = query.get();
        rooms.with(|items| {
            filter_and_sort_sidebar_rooms(
                items,
                &q,
                BotSidebarCategory::All,
                &BotSidebarFilters::default(),
            )
        })
    });
    let matching_topics = computed(move || {
        let needle = query.with(|q| q.trim().to_lowercase());
        if needle.is_empty() {
            return Vec::<(String, String, BotDirectTopicView)>::new();
        }
        bots.with(|items| {
            let mut out = Vec::new();
            for row in items {
                for topic in &row.topics {
                    if bot_topic_matches_needle(topic, &needle) {
                        out.push((row.bot_id.clone(), row.name.clone(), topic.clone()));
                    }
                }
            }
            out
        })
    });
    let entry_morph = if crate::motion::reduce_motion() {
        BotSidebarMorph::None
    } else {
        layout_morph.get_untracked()
    };
    let play_morph = Rc::new(std::cell::Cell::new(matches!(
        entry_morph,
        BotSidebarMorph::ToHorizontal
    )));
    if play_morph.get() {
        layout_morph.set(BotSidebarMorph::None);
        let play_morph_clear = play_morph.clone();
        spawn(async move {
            nsh_core::element::timer(std::time::Duration::from_millis(50)).await;
            play_morph_clear.set(false);
        });
    }

    when(
        move || {
            visible_bots.with(|items| !items.is_empty())
                || visible_rooms.with(|items| !items.is_empty())
        },
        move || {
            let render_avatar_collapsed = render_avatar.clone();
            let render_avatar_expanded = render_avatar.clone();
            let render_avatar_rooms = render_avatar.clone();
            let armed_menu_key = armed_menu_key.clone();
            let on_dismiss_menu = on_dismiss_menu.clone();
            let on_select_bot_collapsed = on_select_bot.clone();
            let on_select_bot_expanded = on_select_bot.clone();
            let on_select_topic_search = on_select_topic.clone();
            let on_long_press_bot = on_long_press_bot.clone();
            let on_reorder_bot = on_reorder_bot.clone();
            let on_select_room = on_select_room.clone();
            let on_long_press_room = on_long_press_room.clone();
            let on_open_needs_you = on_open_needs_you.clone();
            let on_toggle_collapsed_btn = on_toggle_collapsed.clone();
            let on_toggle_collapsed_overflow = on_toggle_collapsed.clone();
            let play_morph = play_morph.clone();

            view()
                .w_full()
                .flex_shrink_0()
                .flex_col()
                .pb(px(theme::SPACING_XS))
                .child(
                    view()
                        .w_full()
                        .min_h(px(34.0))
                        .pl(px(theme::SPACING_XL + theme::SPACING_XS))
                        .pr(px(theme::SIDEBAR_LIST_PADDING))
                        .pt(px(theme::SPACING_XS))
                        .pb(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(copy::text("Bots", "Bot", "Bot"))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::sidebar_text_muted),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .flex_shrink_0()
                                .gap(px(6.0))
                                .child(when(
                                    move || collapsed.get() && !is_searching.get(),
                                    move || {
                                        collapsed_bot_avatars(
                                            bots,
                                            render_avatar_collapsed.clone(),
                                            on_select_bot_collapsed.clone(),
                                            on_toggle_collapsed_overflow.clone(),
                                        )
                                    },
                                ))
                                .child(when(move || needs_you_count.get() > 0, {
                                    let on_open_needs_you = on_open_needs_you.clone();
                                    move || {
                                        let on_open_needs_you = on_open_needs_you.clone();
                                        button()
                                            .h(px(24.0))
                                            .px(px(10.0))
                                            .rounded_full()
                                            .bg(theme::accent_yellow().opacity(0.16))
                                            .items_center()
                                            .justify_center()
                                            .active(|style| style.opacity(0.65))
                                            .accessibility_label(copy::text(
                                                "Needs you",
                                                "待你确认",
                                                "待你確認",
                                            ))
                                            .on_press(move || on_open_needs_you())
                                            .child(
                                                text(move || {
                                                    let count = needs_you_count.get().to_string();
                                                    if collapsed.get() && !is_searching.get() {
                                                        count
                                                    } else {
                                                        copy::fill(
                                                            "Needs you · {count}",
                                                            "待你确认 · {count}",
                                                            "待你確認 · {count}",
                                                            &[("count", count)],
                                                        )
                                                    }
                                                })
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::accent_yellow),
                                            )
                                    }
                                }))
                                .child(when(
                                    move || !is_searching.get(),
                                    move || {
                                        let on_toggle_collapsed_btn =
                                            on_toggle_collapsed_btn.clone();
                                        button()
                                            .test_id("mobile-sidebar-bots-toggle")
                                            .accessibility_label(move || {
                                                SharedString::from(if collapsed.get() {
                                                    copy::text(
                                                        "Expand Bots",
                                                        "展开 Bots",
                                                        "展開 Bots",
                                                    )
                                                } else {
                                                    copy::text(
                                                        "Collapse Bots",
                                                        "折叠 Bots",
                                                        "摺疊 Bots",
                                                    )
                                                })
                                            })
                                            .h(px(30.0))
                                            .min_w(px(30.0))
                                            .px(px(6.0))
                                            .flex_shrink_0()
                                            .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                            .items_center()
                                            .justify_center()
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                crate::motion::tick();
                                                on_toggle_collapsed_btn();
                                            })
                                            .child(dynamic(move || {
                                                svg(if collapsed.get() {
                                                    icon!("chevron-down")
                                                } else {
                                                    icon!("chevron-up")
                                                })
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .text_color(theme::text_secondary)
                                            }))
                                    },
                                )),
                        ),
                )
                .child(when(move || !collapsed.get() || is_searching.get(), move || {
                    let render_avatar = render_avatar_expanded.clone();
                    let render_avatar_rooms = render_avatar_rooms.clone();
                    let armed_menu_key = armed_menu_key.clone();
                    let on_dismiss_menu = on_dismiss_menu.clone();
                    let on_select_bot = on_select_bot_expanded.clone();
                    let on_select_topic_search = on_select_topic_search.clone();
                    let on_long_press_bot = on_long_press_bot.clone();
                    let on_reorder_bot = on_reorder_bot.clone();
                    let on_select_room = on_select_room.clone();
                    let on_long_press_room = on_long_press_room.clone();
                    let play_morph = play_morph.clone();
                    let touch_lock = pager::track_horizontal_scroll();
                    let scroll_lock = pager::track_horizontal_scroll();
                    let drag_lock = pager::track_horizontal_scroll();
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(theme::SPACING_XS))
                        .child(
                            scroll()
                                .horizontal()
                                .scrollbar(false)
                                .w_full()
                                .on_touch(move |event: &TouchEvent| match event.phase {
                                    TouchPhase::Start => touch_lock.set_active(true),
                                    TouchPhase::End | TouchPhase::Cancel => {
                                        touch_lock.set_active(false)
                                    }
                                    TouchPhase::Move => {}
                                })
                                .on_scroll_drag_start(move |_: &Point<Points>| {
                                    scroll_lock.set_active(true)
                                })
                                .on_scroll_drag_end(move |_: &Point<Points>| {
                                    scroll_lock.set_active(false)
                                })
                                .child(
                                    view()
                                        .flex_row()
                                        .items_start()
                                        .gap(px(BOT_TILE_GAP))
                                        .px(px(theme::SPACING_XL))
                                        .py(px(theme::SPACING_XS))
                                        .child(each(
                                            move || visible_bots.get(),
                                            |row| row.bot_id.clone(),
                                            move |row, index| {
                                                let bot_id =
                                                    row.with_untracked(|r| r.bot_id.clone());
                                                let menu_key = format!("bot:{bot_id}");
                                                let render_avatar = render_avatar.clone();
                                                let armed_menu_key = armed_menu_key.clone();
                                                let on_dismiss_menu = on_dismiss_menu.clone();
                                                let on_select = on_select_bot.clone();
                                                let on_long_press = on_long_press_bot.clone();
                                                let on_reorder = on_reorder_bot.clone();
                                                let morph_anim = if play_morph.get() {
                                                    let spec =
                                                        compute_bot_sidebar_morph_to_horizontal(
                                                            index.get_untracked(),
                                                        );
                                                    let progress = animated_value(0.0);
                                                    let _ = progress.spring(
                                                        1.0,
                                                        Spring::new(spec.response_ms)
                                                            .damping_ratio(
                                                                BOT_MORPH_SPRING_DAMPING,
                                                            ),
                                                    );
                                                    Some((progress, spec))
                                                } else {
                                                    None
                                                };

                                                let claim_key = menu_key.clone();
                                                let claim_id = bot_id.clone();
                                                let grant_id = bot_id.clone();
                                                let move_id = bot_id.clone();
                                                let release_id = bot_id.clone();
                                                let cancel_id = bot_id.clone();
                                                let press_id = bot_id.clone();
                                                let shift_id = bot_id.clone();
                                                let z_id = bot_id.clone();
                                                let dragged_id = bot_id.clone();
                                                let avatar_id = bot_id.clone();
                                                let unread_test_id =
                                                    format!("mobile-sidebar-bot-unread-{bot_id}");

                                                let is_dragged = computed(move || {
                                                    drag.with(|d| {
                                                        d.as_ref()
                                                            .is_some_and(|s| s.bot_id == dragged_id)
                                                    })
                                                });

                                                let tile_name =
                                                    row.with_untracked(|r| r.name.clone());
                                                view()
                                                    .test_id(&format!(
                                                        "mobile-sidebar-bot-{bot_id}"
                                                    ))
                                                    .role(AccessibilityRole::Button)
                                                    .label(tile_name)
                                                    .focusable(true)
                                                    .w(px(BOT_TILE_WIDTH))
                                                    .flex_shrink_0()
                                                    .flex_col()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .py(px(2.0))
                                                    .rounded(px(16.0))
                                                    .active(|style| style.opacity(0.7))
                                                    .relative()
                                                    .z_index(move || {
                                                        if drag.with(|d| {
                                                            d.as_ref()
                                                                .is_some_and(|s| s.bot_id == z_id)
                                                        }) {
                                                            10
                                                        } else {
                                                            1
                                                        }
                                                    })
                                                    .translate_x(move || {
                                                        px(drag.with(|state| {
                                                            let Some(active_drag) = state.as_ref()
                                                            else {
                                                                return 0.0;
                                                            };
                                                            if active_drag.bot_id == shift_id {
                                                                return active_drag.delta_x;
                                                            }
                                                            bots.with(|list| {
                                                                let Some(idx) = list
                                                                    .iter()
                                                                    .position(|r| {
                                                                        r.bot_id == shift_id
                                                                    })
                                                                else {
                                                                    return 0.0;
                                                                };
                                                                sibling_shift_x(
                                                                    idx,
                                                                    list.len(),
                                                                    active_drag,
                                                                )
                                                            })
                                                        }))
                                                    })
                                                    .on_press(move || {
                                                        if drag.with_untracked(Option::is_some) {
                                                            return;
                                                        }
                                                        on_select(&press_id);
                                                    })
                                                    .on_long_press(move |event: &PressEvent| {
                                                        crate::motion::tick();
                                                        let snapshot = row.get_untracked();
                                                        on_long_press(
                                                            &snapshot,
                                                            event.page_position.y.0,
                                                        );
                                                    })
                                                    .claim_touches(TouchClaim::on_move().ask(
                                                        move |request: &ClaimRequest| {
                                                            let armed = armed_menu_key().as_deref()
                                                                == Some(claim_key.as_str())
                                                                || drag.with_untracked(|d| {
                                                                    d.as_ref().is_some_and(|s| {
                                                                        s.bot_id == claim_id
                                                                    })
                                                                });
                                                            if armed
                                                                && request
                                                                    .event
                                                                    .gesture
                                                                    .delta
                                                                    .x
                                                                    .0
                                                                    .abs()
                                                                    > BOT_DRAG_SLOP
                                                            {
                                                                request.claim();
                                                            }
                                                        },
                                                    ))
                                                    .keep_touches(true)
                                                    .on_responder_grant(
                                                        move |ev: &ResponderEvent| {
                                                            drag_lock.set_active(true);
                                                            on_dismiss_menu();
                                                            let start_index = bots.with_untracked(
                                                                |list| {
                                                                    list.iter()
                                                                        .position(|r| {
                                                                            r.bot_id == grant_id
                                                                        })
                                                                        .unwrap_or(0)
                                                                },
                                                            );
                                                            drag.set(Some(BotStripDrag {
                                                                bot_id: grant_id.clone(),
                                                                start_index,
                                                                delta_x: ev.gesture.delta.x.0,
                                                            }));
                                                        },
                                                    )
                                                    .on_responder_move(
                                                        move |ev: &ResponderEvent| {
                                                            drag.update(|state| {
                                                                if let Some(active) = state.as_mut()
                                                                    && active.bot_id == move_id
                                                                {
                                                                    active.delta_x =
                                                                        ev.gesture.delta.x.0;
                                                                }
                                                            });
                                                        },
                                                    )
                                                    .on_responder_release(
                                                        move |_: &ResponderEvent| {
                                                            drag_lock.set_active(false);
                                                            let finished =
                                                                drag.with_untracked(|state| {
                                                                    state
                                                                        .as_ref()
                                                                        .filter(|s| {
                                                                            s.bot_id == release_id
                                                                        })
                                                                        .cloned()
                                                                });
                                                            if let Some(active) = finished {
                                                                drag.set(None);
                                                                let steps = drag_steps_for_delta(
                                                                    active.delta_x,
                                                                );
                                                                if steps != 0 {
                                                                    on_reorder(
                                                                        &active.bot_id,
                                                                        steps,
                                                                    );
                                                                }
                                                            }
                                                        },
                                                    )
                                                    .on_responder_terminate(
                                                        move |_: &ResponderEvent| {
                                                            drag_lock.set_active(false);
                                                            let ours =
                                                                drag.with_untracked(|state| {
                                                                    state.as_ref().is_some_and(
                                                                        |s| s.bot_id == cancel_id,
                                                                    )
                                                                });
                                                            if ours {
                                                                drag.set(None);
                                                            }
                                                        },
                                                    )
                                                    .child({
                                                        // Borderless tinted avatar stage (smoothly glides in from left vertical column on ToHorizontal)
                                                        let avatar_stage = view()
                                                            .relative()
                                                            .size(px(58.0))
                                                            .rounded(px(20.0))
                                                            .items_center()
                                                            .justify_center()
                                                            .bg(move || {
                                                                if is_dragged.get()
                                                                    || row.with(|r| r.active)
                                                                {
                                                                    theme::sidebar_selected_bg()
                                                                } else {
                                                                    theme::block_surface()
                                                                }
                                                            })
                                                            .style_when(
                                                                move || is_dragged.get(),
                                                                |style| {
                                                                    style.shadow(
                                                                        theme::floating_pane_shadow(
                                                                        ),
                                                                    )
                                                                },
                                                            )
                                                            .child(dynamic(move || {
                                                                let fallback_svg = row.with(|r| {
                                                                    r.avatar_svg.clone()
                                                                });
                                                                render_bot_avatar(
                                                                    &render_avatar,
                                                                    &avatar_id,
                                                                    fallback_svg.as_deref(),
                                                                    BOT_STRIP_AVATAR_PX,
                                                                    false,
                                                                )
                                                            }))
                                                            // Top-right borderless unread count badge
                                                            .child(when(
                                                                move || {
                                                                    row.with(|r| r.unread_count > 0)
                                                                },
                                                                {
                                                                    let unread_test_id =
                                                                        unread_test_id.clone();
                                                                    move || {
                                                                        view()
                                                                            .test_id(
                                                                                &unread_test_id,
                                                                            )
                                                                            .absolute()
                                                                            .top(px(-3.0))
                                                                            .right(px(-3.0))
                                                                            .h(px(18.0))
                                                                            .min_w(px(18.0))
                                                                            .px(px(5.0))
                                                                            .rounded_full()
                                                                            .bg(theme::accent_green)
                                                                            .items_center()
                                                                            .justify_center()
                                                                            .pointer_events(
                                                                                PointerEvents::None,
                                                                            )
                                                                            .child(
                                                                                text(move || {
                                                                                    let count = row
                                                                                        .with(|r| {
                                                                                            r.unread_count
                                                                                        });
                                                                                    if count > 99 {
                                                                                        "99+".to_owned()
                                                                                    } else {
                                                                                        count.to_string()
                                                                                    }
                                                                                })
                                                                                .text_size(px(10.0))
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                                .text_color(
                                                                                    theme::primary_foreground,
                                                                                ),
                                                                            )
                                                                    }
                                                                },
                                                            ))
                                                            // Bottom-right borderless status dot
                                                            .child(when(
                                                                move || {
                                                                    row.with(|r| {
                                                                        r.needs_you_count > 0
                                                                            || r.is_paused
                                                                            || r.is_running
                                                                            || r.active_workers > 0
                                                                    })
                                                                },
                                                                move || {
                                                                    view()
                                                                        .absolute()
                                                                        .right(px(3.0))
                                                                        .bottom(px(3.0))
                                                                        .size(px(9.0))
                                                                        .rounded_full()
                                                                        .bg(move || {
                                                                            row.with(|r| {
                                                                                if r.needs_you_count
                                                                                    > 0
                                                                                {
                                                                                    theme::accent_yellow()
                                                                                } else if r.is_paused {
                                                                                    theme::text_muted()
                                                                                } else {
                                                                                    theme::accent_green()
                                                                                }
                                                                            })
                                                                        })
                                                                        .pointer_events(
                                                                            PointerEvents::None,
                                                                        )
                                                                },
                                                            ));
                                                        if let Some((progress, spec)) =
                                                            morph_anim.as_ref()
                                                        {
                                                            let tx = progress.interpolate(
                                                                &[0.0, 1.0],
                                                                &[spec.dx, 0.0],
                                                            );
                                                            let ty = progress.interpolate(
                                                                &[0.0, 1.0],
                                                                &[spec.dy, 0.0],
                                                            );
                                                            let scale = progress.interpolate(
                                                                &[0.0, 1.0],
                                                                &[spec.start_scale, 1.0],
                                                            );
                                                            avatar_stage
                                                                .bind_translate_x(&tx)
                                                                .bind_translate_y(&ty)
                                                                .bind_scale(&scale)
                                                        } else {
                                                            avatar_stage
                                                        }
                                                    })
                                                    .child({
                                                        let name_wrap = view().w_full().child(
                                                            text(move || {
                                                                row.with(|r| r.name.clone())
                                                            })
                                                            .truncate()
                                                            .w_full()
                                                            .text_center()
                                                            .text_size(px(theme::font_caption()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .style_when(
                                                                move || row.with(|r| r.active),
                                                                |style| {
                                                                    style.font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                },
                                                            )
                                                            .text_color(move || {
                                                                if row.with(|r| r.active) {
                                                                    theme::foreground()
                                                                } else {
                                                                    theme::sidebar_text_secondary()
                                                                }
                                                            }),
                                                        );
                                                        if let Some((progress, _)) =
                                                            morph_anim.as_ref()
                                                        {
                                                            let name_opacity = progress
                                                                .interpolate(
                                                                    &[0.0, 0.35, 1.0],
                                                                    &[0.0, 0.0, 1.0],
                                                                );
                                                            name_wrap.bind_opacity(&name_opacity)
                                                        } else {
                                                            name_wrap
                                                        }
                                                    })
                                            },
                                        ))
                                        // Multi-Bot Group Room tiles alongside direct Bots in Split Mode strip
                                        .child(each(
                                            move || visible_rooms.get(),
                                            |room| format!("room:{}", room.room_id),
                                            {
                                                let render_avatar = render_avatar_rooms.clone();
                                                let on_select_room = on_select_room.clone();
                                                let on_long_press_room = on_long_press_room.clone();
                                                move |room: ReadSignal<BotRoomSidebarRowView>, _| {
                                                    let room_id =
                                                        room.with_untracked(|r| r.room_id.clone());
                                                    let title =
                                                        room.with_untracked(|r| r.title.clone());
                                                    let press_id = room_id.clone();
                                                    let unread_test_id = format!(
                                                        "mobile-sidebar-room-unread-{room_id}"
                                                    );
                                                    let render_avatar = render_avatar.clone();
                                                    let on_select = on_select_room.clone();
                                                    let on_long_press = on_long_press_room.clone();
                                                    view()
                                                        .test_id(&format!(
                                                            "mobile-sidebar-room-{room_id}"
                                                        ))
                                                        .role(AccessibilityRole::Button)
                                                        .label(title)
                                                        .focusable(true)
                                                        .w(px(BOT_TILE_WIDTH))
                                                        .flex_shrink_0()
                                                        .flex_col()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .py(px(2.0))
                                                        .rounded(px(16.0))
                                                        .active(|style| style.opacity(0.7))
                                                        .on_press(move || {
                                                            crate::motion::tick();
                                                            on_select(&press_id);
                                                        })
                                                        .on_long_press(move |event: &PressEvent| {
                                                            crate::motion::tick();
                                                            let snap = room.get_untracked();
                                                            on_long_press(
                                                                &snap,
                                                                event.page_position.y.0,
                                                            );
                                                        })
                                                        .child(
                                                            view()
                                                                .relative()
                                                                .size(px(58.0))
                                                                .rounded(px(20.0))
                                                                .items_center()
                                                                .justify_center()
                                                                .bg(move || {
                                                                    if room.with(|r| r.active) {
                                                                        theme::sidebar_selected_bg()
                                                                    } else {
                                                                        theme::block_surface()
                                                                    }
                                                                })
                                                                .child(dynamic(move || {
                                                                    let members = room.with(|r| {
                                                                        r.members.clone()
                                                                    });
                                                                    let bg =
                                                                        if room.with(|r| r.active) {
                                                                            theme::sidebar_selected_bg()
                                                                        } else {
                                                                            theme::block_surface()
                                                                        };
                                                                    render_bot_room_avatar(
                                                                        &render_avatar,
                                                                        &members,
                                                                        46.0,
                                                                        bg,
                                                                    )
                                                                }))
                                                                // Member count badge on bottom-left
                                                                .child(
                                                                    view()
                                                                        .absolute()
                                                                        .left(px(3.0))
                                                                        .bottom(px(3.0))
                                                                        .h(px(16.0))
                                                                        .min_w(px(16.0))
                                                                        .px(px(4.0))
                                                                        .rounded_full()
                                                                        .bg(theme::fill)
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .pointer_events(
                                                                            PointerEvents::None,
                                                                        )
                                                                        .child(
                                                                            text(move || {
                                                                                room.with(|r| {
                                                                                    r.members
                                                                                        .len()
                                                                                        .to_string()
                                                                                })
                                                                            })
                                                                            .text_size(px(9.5))
                                                                            .font_weight(
                                                                                FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(
                                                                                theme::text_secondary,
                                                                            ),
                                                                        ),
                                                                )
                                                                // Unread count badge on top-right
                                                                .child(when(
                                                                    move || {
                                                                        room.with(|r| {
                                                                            r.unread_count > 0
                                                                        })
                                                                    },
                                                                    {
                                                                        let unread_test_id =
                                                                            unread_test_id.clone();
                                                                        move || {
                                                                            view()
                                                                                .test_id(
                                                                                    &unread_test_id,
                                                                                )
                                                                                .absolute()
                                                                                .top(px(-3.0))
                                                                                .right(px(-3.0))
                                                                                .h(px(18.0))
                                                                                .min_w(px(18.0))
                                                                                .px(px(5.0))
                                                                                .rounded_full()
                                                                                .bg(theme::accent_green)
                                                                                .items_center()
                                                                                .justify_center()
                                                                                .pointer_events(
                                                                                    PointerEvents::None,
                                                                                )
                                                                                .child(
                                                                                    text(move || {
                                                                                        let c = room.with(|r| r.unread_count);
                                                                                        if c > 99 {
                                                                                            "99+".to_owned()
                                                                                        } else {
                                                                                            c.to_string()
                                                                                        }
                                                                                    })
                                                                                    .text_size(px(10.0))
                                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                                    .text_color(theme::primary_foreground),
                                                                                )
                                                                        }
                                                                    },
                                                                ))
                                                                // Live streaming dot on bottom-right
                                                                .child(when(
                                                                    move || {
                                                                        room.with(|r| r.is_running)
                                                                    },
                                                                    move || {
                                                                        view()
                                                                            .absolute()
                                                                            .right(px(3.0))
                                                                            .bottom(px(3.0))
                                                                            .size(px(9.0))
                                                                            .rounded_full()
                                                                            .bg(theme::accent_green)
                                                                            .pointer_events(
                                                                                PointerEvents::None,
                                                                            )
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            text(move || {
                                                                room.with(|r| r.title.clone())
                                                            })
                                                            .truncate()
                                                            .w_full()
                                                            .text_center()
                                                            .text_size(px(theme::font_caption()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .style_when(
                                                                move || room.with(|r| r.active),
                                                                |style| {
                                                                    style.font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                },
                                                            )
                                                            .text_color(move || {
                                                                if room.with(|r| r.active) {
                                                                    theme::foreground()
                                                                } else {
                                                                    theme::sidebar_text_secondary()
                                                                }
                                                            }),
                                                        )
                                                }
                                            },
                                        )),
                                ),
                        )
                        // When searching in Split Mode, also surface matching Bot direct topics inline.
                        .child(when(
                            move || is_searching.get() && !matching_topics.with(Vec::is_empty),
                            move || {
                                let on_select_topic_search = on_select_topic_search.clone();
                                view()
                                    .test_id("mobile-sidebar-search-bot-topics")
                                    .w_full()
                                    .px(px(theme::SIDEBAR_LIST_PADDING))
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(each(
                                        move || matching_topics.get(),
                                        |(_, _, topic)| topic.session_id.clone(),
                                        move |entry, _| {
                                            let on_select = on_select_topic_search.clone();
                                            let (bot_id, bot_name, session_id, title, is_home) =
                                                entry.with_untracked(|(bid, bname, topic)| {
                                                    (
                                                        bid.clone(),
                                                        bname.clone(),
                                                        topic.session_id.clone(),
                                                        bot_topic_display_title(topic),
                                                        topic.is_home,
                                                    )
                                                });
                                            let test_id_str = format!(
                                                "mobile-sidebar-search-bot-topic-{session_id}"
                                            );
                                            let tap_bot_id = bot_id.clone();
                                            let tap_session_id = session_id.clone();
                                            button()
                                                .test_id(&test_id_str)
                                                .w_full()
                                                .min_h(px(36.0))
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .active(|style| style.bg(theme::row_pressed_bg()))
                                                .on_press(move || {
                                                    crate::motion::tick();
                                                    on_select(&tap_bot_id, &tap_session_id);
                                                })
                                                .child(
                                                    svg(if is_home {
                                                        icon!("message-square")
                                                    } else {
                                                        icon!("hash")
                                                    })
                                                    .size(px(13.0))
                                                    .flex_shrink_0()
                                                    .text_color(theme::sidebar_text_muted),
                                                )
                                                .child(
                                                    text(title)
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .truncate()
                                                        .text_size(px(theme::font_caption()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(bot_name)
                                                        .flex_shrink_0()
                                                        .text_size(px(theme::font_micro()))
                                                        .text_color(theme::text_muted),
                                                )
                                        },
                                    ))
                            },
                        ))
                }))
        },
    )
}

/// Desktop-inspired full-height vertical Bots list rendered when the mobile
/// Projects section is collapsed down to the bottom dock.
///
/// Mirrors Desktop `vibex-bot-ui::sidebar::bot_row` & `topics`:
/// - Full-width flat Bot rows with live avatar, name, relative timestamp,
///   5-tier second-line status summary, leading pause mark, working dot, and
///   strict attention-only avatar badge
/// - Inline `+` quick new-topic trigger and right-edge fold chevron with
///   collapsed subtopic status indicator; every Bot defaults collapsed and
///   persists its user-toggled expansion state
/// - Indented direct-topic sub-trees with smart folding of older (> 24h) and
///   archived subtopics, structured filter/sort sheet, and unified search
///   covering both Bot topics and Project sessions
#[allow(clippy::too_many_arguments)]
pub fn bot_sidebar_full_section(
    bots: Signal<Vec<BotSidebarRowView>>,
    rooms: Signal<Vec<BotRoomSidebarRowView>>,
    overview_loading: Signal<bool>,
    pinned_keys: Signal<Vec<String>>,
    custom_groups: BotSidebarCustomGroupsHost,
    needs_you_count: Signal<usize>,
    query: Signal<String>,
    expanded_bots: Signal<BTreeSet<String>>,
    on_set_bot_topics_expanded: BotTopicsExpandCallback,
    active_category: Signal<BotSidebarCategory>,
    filters: Signal<BotSidebarFilters>,
    filter_open: Signal<bool>,
    project_rows: Memo<Vec<SidebarRowView>>,
    on_open_project_session: Rc<dyn Fn(&str)>,
    layout_morph: Signal<BotSidebarMorph>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_select_room: Rc<dyn Fn(&str)>,
    on_long_press_room: BotRoomSidebarLongPressCallback,
    on_new_room: Rc<dyn Fn()>,
    on_open_needs_you: Rc<dyn Fn()>,
    on_select_topic: BotSelectTopicCallback,
    on_create_topic: BotCreateTopicCallback,
    on_long_press_topic: BotTopicLongPressCallback,
) -> impl IntoElement {
    let expanded_older_bots: Signal<HashSet<String>> = signal(HashSet::new());
    let expanded_archived_bots: Signal<HashSet<String>> = signal(HashSet::new());
    let cloud_collapsed_override: Signal<Option<bool>> = signal(None);
    let linked_collapsed_override: Signal<Option<bool>> = signal(None);
    let last_active_target: Signal<Option<String>> = signal(bots.with_untracked(|bot_items| {
        rooms.with_untracked(|room_items| {
            active_mobile_target_category(bot_items, room_items).map(|(k, _)| k)
        })
    }));
    let clock_ms = signal(current_unix_ms());

    let entry_morph = if crate::motion::reduce_motion() {
        BotSidebarMorph::None
    } else {
        layout_morph.get_untracked()
    };
    let play_morph = Rc::new(std::cell::Cell::new(matches!(
        entry_morph,
        BotSidebarMorph::ToVertical { .. }
    )));
    let morph_from_horizontal = matches!(
        entry_morph,
        BotSidebarMorph::ToVertical {
            from_horizontal: true
        }
    );
    if play_morph.get() {
        layout_morph.set(BotSidebarMorph::None);
        let play_morph_clear = play_morph.clone();
        spawn(async move {
            nsh_core::element::timer(std::time::Duration::from_millis(50)).await;
            play_morph_clear.set(false);
        });
    }

    spawn(async move {
        loop {
            nsh_core::element::timer(std::time::Duration::from_secs(30)).await;
            clock_ms.set(current_unix_ms());
        }
    });

    let custom_groups_sig = custom_groups.groups;
    let custom_assignments_sig = custom_groups.assignments;
    let category_tabs = computed(move || {
        bots.with(|bot_items| {
            rooms.with(|room_items| {
                custom_groups_sig
                    .with(|groups| compute_mobile_bot_category_tabs(bot_items, room_items, groups))
            })
        })
    });
    let effective_category = computed(move || {
        category_tabs.with(|tabs| resolve_mobile_effective_category(active_category.get(), tabs))
    });
    let local_bot_total = computed(move || {
        bots.with(|items| {
            items
                .iter()
                .filter(|row| row.bot_kind == BotSidebarBotKind::Local)
                .count()
        })
    });

    // Keep the selected category valid if its last item disappears, and reveal
    // newly activated conversations when hidden by the active category or an
    // auto-collapsed secondary section.
    effect(move || {
        let tabs = category_tabs.get();
        let current = active_category.get_untracked();
        let resolved = resolve_mobile_effective_category(current, &tabs);
        if resolved != current {
            active_category.set(resolved);
        }

        let active_target = bots.with(|bot_items| {
            rooms.with(|room_items| active_mobile_target_category(bot_items, room_items))
        });
        let next_key = active_target.as_ref().map(|(k, _)| k.clone());
        let prev_key = last_active_target.get_untracked();
        if next_key != prev_key {
            last_active_target.set(next_key);
            if let Some((_, target_cat)) = active_target {
                let active_now = active_category.get_untracked();
                if active_now != BotSidebarCategory::All && target_cat != active_now {
                    let next = resolve_mobile_effective_category(target_cat, &tabs);
                    active_category.set(next);
                } else if active_now == BotSidebarCategory::All {
                    match target_cat {
                        BotSidebarCategory::Cloud => cloud_collapsed_override.set(Some(false)),
                        BotSidebarCategory::Linked => linked_collapsed_override.set(Some(false)),
                        _ => {}
                    }
                }
            }
        }
    });

    let is_searching = computed(move || !query.with(|q| q.trim().is_empty()));
    let filtered_rooms = computed(move || {
        let q = query.get();
        let cat = effective_category.get();
        let active_filters = filters.get();
        rooms.with(|items| filter_and_sort_sidebar_rooms(items, &q, cat, &active_filters))
    });
    let filtered_bots = computed(move || {
        let q = query.get();
        let cat = effective_category.get();
        let active_filters = filters.get();
        bots.with(|items| filter_and_sort_full_sidebar_bots(items, &q, cat, &active_filters))
    });
    let filtered_local_bots = computed(move || {
        filtered_bots.with(|items| {
            items
                .iter()
                .filter(|row| row.bot_kind == BotSidebarBotKind::Local)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let filtered_cloud_bots = computed(move || {
        filtered_bots.with(|items| {
            items
                .iter()
                .filter(|row| row.bot_kind == BotSidebarBotKind::CloudAssistant)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let filtered_linked_bots = computed(move || {
        filtered_bots.with(|items| {
            items
                .iter()
                .filter(|row| row.bot_kind == BotSidebarBotKind::Linked)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let pinned_favorites = computed(move || {
        if effective_category.get() == BotSidebarCategory::Linked {
            return Vec::new();
        }
        pinned_keys.with(|keys| {
            filtered_bots.with(|visible_bots| {
                filtered_rooms.with(|visible_rooms| {
                    collect_pinned_favorites(keys, visible_bots, visible_rooms)
                })
            })
        })
    });
    let grouped_bots = computed(move || {
        let searching = is_searching.get();
        let cat = effective_category.get();
        if !matches!(cat, BotSidebarCategory::All | BotSidebarCategory::Bots) {
            return BotSidebarGroupedPartition {
                groups: Vec::new(),
                ungrouped: Vec::new(),
            };
        }
        let has_extra = filters.with(BotSidebarFilters::has_active_filters);
        filtered_local_bots.with(|visible_bots| {
            custom_groups_sig.with(|groups| {
                custom_assignments_sig.with(|assignments| {
                    partition_bots_by_custom_groups(
                        visible_bots,
                        groups,
                        assignments,
                        searching,
                        has_extra,
                    )
                })
            })
        })
    });
    let cross_tab_all_hits = computed(move || {
        let cat = effective_category.get();
        if cat == BotSidebarCategory::All || !is_searching.get() {
            return 0usize;
        }
        let q = query.get();
        let active_filters = filters.get();
        let bot_hits = bots.with(|items| {
            filter_and_sort_full_sidebar_bots(items, &q, BotSidebarCategory::All, &active_filters)
                .len()
        });
        let room_hits = rooms.with(|items| {
            filter_and_sort_sidebar_rooms(items, &q, BotSidebarCategory::All, &active_filters).len()
        });
        bot_hits + room_hits
    });
    let matching_project_sessions = computed(move || {
        if !is_searching.get() {
            return Vec::<(String, SidebarRowView)>::new();
        }
        project_rows.with(|rows| {
            let mut current_project = String::new();
            let mut out = Vec::new();
            for row in rows {
                match row.kind {
                    SidebarRowKind::Project => {
                        current_project = row.title.clone();
                    }
                    SidebarRowKind::Session => {
                        out.push((current_project.clone(), row.clone()));
                    }
                    _ => {}
                }
            }
            out
        })
    });
    let initial_y_offsets = Rc::new(if play_morph.get() {
        let now = clock_ms.get_untracked();
        filtered_local_bots.with_untracked(|rows| {
            expanded_bots.with_untracked(|exp| estimate_full_bot_y_offsets(rows, exp, now))
        })
    } else {
        Vec::new()
    });

    view()
        .test_id("mobile-sidebar-bots-full")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        // Section header: Bots title + Needs-you pill + filter bottom sheet trigger
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .min_h(px(34.0))
                .pl(px(theme::SPACING_XL + theme::SPACING_XS))
                .pr(px(theme::SIDEBAR_LIST_PADDING))
                .pt(px(theme::SPACING_XS))
                .pb(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(copy::text("Bots", "Bot", "Bot"))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::sidebar_text_muted),
                        )
                        .child(
                            text(move || bots.with(|items| items.len().to_string()))
                                .text_size(px(theme::font_micro()))
                                .text_color(theme::text_muted),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(6.0))
                        .child(when(move || needs_you_count.get() > 0, {
                            let on_open_needs_you = on_open_needs_you.clone();
                            move || {
                                let on_open_needs_you = on_open_needs_you.clone();
                                button()
                                    .test_id("mobile-sidebar-bots-full-needs-you")
                                    .h(px(24.0))
                                    .px(px(10.0))
                                    .rounded_full()
                                    .bg(theme::accent_yellow().opacity(0.16))
                                    .items_center()
                                    .justify_center()
                                    .active(|style| style.opacity(0.65))
                                    .accessibility_label(copy::text(
                                        "Needs you",
                                        "待你确认",
                                        "待你確認",
                                    ))
                                    .on_press(move || {
                                        crate::motion::tick();
                                        on_open_needs_you();
                                    })
                                    .child(
                                        text(move || {
                                            let count = needs_you_count.get().to_string();
                                            copy::fill(
                                                "Needs you · {count}",
                                                "待你确认 · {count}",
                                                "待你確認 · {count}",
                                                &[("count", count)],
                                            )
                                        })
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::accent_yellow),
                                    )
                            }
                        }))
                        .child(when(
                            move || bots.with(|items| !items.is_empty()),
                            {
                                let on_new_room = on_new_room.clone();
                                move || {
                                    let on_new_room = on_new_room.clone();
                                    button()
                                        .test_id("mobile-sidebar-new-room")
                                        .accessibility_label(copy::text(
                                            "New group chat",
                                            "新建群聊",
                                            "新增群聊",
                                        ))
                                        .h(px(30.0))
                                        .min_w(px(30.0))
                                        .px(px(7.0))
                                        .flex_shrink_0()
                                        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.bg(theme::row_pressed_bg()))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            on_new_room();
                                        })
                                        .child(
                                            svg(icon!("group"))
                                                .size(px(14.0))
                                                .text_color(theme::text_secondary),
                                        )
                                }
                            },
                        ))
                        .child({
                            let on_new_group = custom_groups.on_new_group.clone();
                            button()
                                .test_id("mobile-sidebar-new-bot-group")
                                .accessibility_label(copy::text(
                                    "New Bot group",
                                    "新建 Bot 分组",
                                    "新增 Bot 分組",
                                ))
                                .h(px(30.0))
                                .min_w(px(30.0))
                                .px(px(7.0))
                                .flex_shrink_0()
                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                .items_center()
                                .justify_center()
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .on_press(move || {
                                    crate::motion::tick();
                                    on_new_group();
                                })
                                .child(
                                    svg(icon!("folder-plus"))
                                        .size(px(14.0))
                                        .text_color(theme::text_secondary),
                                )
                        })
                        .child(
                            button()
                                .test_id("mobile-sidebar-bots-filter")
                                .accessibility_label(copy::text(
                                    "Filter and sort Bots",
                                    "筛选与排序 Bot",
                                    "篩選與排序 Bot",
                                ))
                                .h(px(30.0))
                                .min_w(px(30.0))
                                .px(px(7.0))
                                .flex_shrink_0()
                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(4.0))
                                .bg(move || {
                                    if filters.with(BotSidebarFilters::has_active_filters) {
                                        theme::tint(theme::primary())
                                    } else {
                                        transparent_black()
                                    }
                                })
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .on_press(move || {
                                    crate::motion::tick();
                                    filter_open.set(true);
                                })
                                .child(svg(icon!("funnel")).size(px(14.0)).text_color(move || {
                                    if filters.with(BotSidebarFilters::has_active_filters) {
                                        theme::primary()
                                    } else {
                                        theme::text_secondary()
                                    }
                                }))
                                .child(when(
                                    move || filters.with(BotSidebarFilters::active_count) > 0,
                                    move || {
                                        text(move || {
                                            filters
                                                .with(BotSidebarFilters::active_count)
                                                .to_string()
                                        })
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::primary)
                                    },
                                )),
                        ),
                ),
        )
        // Progressive top category pill switcher (All / Bots / Groups / Cloud / Linked)
        // with horizontal scroll lock so swiping pills never triggers the 3-page drawer pager.
        .child(when(
            move || !category_tabs.with(Vec::is_empty),
            move || {
                let touch_lock = pager::track_horizontal_scroll();
                let scroll_lock = pager::track_horizontal_scroll();
                let drag_lock = pager::track_horizontal_scroll();
                view()
                    .test_id("mobile-sidebar-bot-category-bar")
                    .w_full()
                    .flex_shrink_0()
                    .py(px(6.0))
                    .child(
                        scroll()
                            .horizontal()
                            .scrollbar(false)
                            .w_full()
                            .on_touch(move |event: &TouchEvent| match event.phase {
                                TouchPhase::Start => touch_lock.set_active(true),
                                TouchPhase::End | TouchPhase::Cancel => {
                                    touch_lock.set_active(false)
                                }
                                TouchPhase::Move => {}
                            })
                            .on_scroll_drag_start(move |_: &Point<Points>| {
                                scroll_lock.set_active(true)
                            })
                            .on_scroll_drag_end(move |_: &Point<Points>| {
                                scroll_lock.set_active(false)
                            })
                            .child(dynamic(move || {
                                let _ = &drag_lock;
                                let tabs = category_tabs.get();
                                let current = effective_category.get();
                                let mut row = view()
                                    .role(AccessibilityRole::Tablist)
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(theme::SPACING_XL));

                                for tab in tabs {
                                    let cat = tab.category;
                                    let is_active = cat == current;
                                    let mut pill = button()
                                        .test_id(cat.test_id())
                                        .role(AccessibilityRole::Tab)
                                        .selected(is_active)
                                        .h(px(32.0))
                                        .px(px(13.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(if is_active {
                                            theme::primary().opacity(0.32)
                                        } else {
                                            transparent_black()
                                        })
                                        .bg(if is_active {
                                            theme::tint(theme::primary())
                                        } else {
                                            theme::fill()
                                        })
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(5.0))
                                        .active(|style| style.bg(theme::row_pressed_bg()))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            active_category.set(cat);
                                        })
                                        .child(
                                            text(cat.label())
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(if is_active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(if is_active {
                                                    theme::primary()
                                                } else {
                                                    theme::text_secondary()
                                                }),
                                        );

                                    if !is_active && tab.needs_attention > 0 {
                                        pill = pill.child(
                                            view()
                                                .size(px(6.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(theme::accent_yellow),
                                        );
                                    } else if !is_active && tab.unread_count > 0 {
                                        let badge = if tab.unread_count > 99 {
                                            "99+".to_owned()
                                        } else {
                                            tab.unread_count.to_string()
                                        };
                                        pill = pill.child(
                                            view()
                                                .min_w(px(17.0))
                                                .h(px(17.0))
                                                .px(px(5.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(theme::tint(theme::accent_green()))
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(badge)
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(theme::accent_green),
                                                ),
                                        );
                                    }

                                    row = row.child(pill);
                                }
                                row
                            })),
                    )
            },
        ))
        // Active status/sort filter summary chips (1-tap removal, decoupled from category pills)
        .child(when(
            move || filters.with(BotSidebarFilters::has_active_filters),
            move || {
                view()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(theme::SPACING_XL))
                    .pb(px(6.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(when(
                        move || filters.with(|f| f.status != BotSidebarStatusFilter::All),
                        move || {
                            button()
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded_full()
                                .bg(theme::tint(theme::primary()))
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .active(|style| style.opacity(0.7))
                                .on_press(move || {
                                    crate::motion::tick();
                                    filters.update(|f| f.status = BotSidebarStatusFilter::All);
                                })
                                .child(
                                    text(move || match filters.with(|f| f.status) {
                                        BotSidebarStatusFilter::Running => {
                                            copy::text("Running", "运行中", "執行中")
                                        }
                                        BotSidebarStatusFilter::NeedsYou => {
                                            copy::text("Needs you", "待你确认", "待你確認")
                                        }
                                        BotSidebarStatusFilter::Unread => {
                                            copy::text("Unread", "未读", "未讀")
                                        }
                                        BotSidebarStatusFilter::All => "",
                                    })
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::primary),
                                )
                                .child(svg(icon!("x")).size(px(10.0)).text_color(theme::primary))
                        },
                    ))
                    .child(when(
                        move || filters.with(|f| f.hide_paused),
                        move || {
                            button()
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded_full()
                                .bg(theme::tint(theme::primary()))
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .active(|style| style.opacity(0.7))
                                .on_press(move || {
                                    crate::motion::tick();
                                    filters.update(|f| f.hide_paused = false);
                                })
                                .child(
                                    text(copy::text("Hide paused", "隐藏暂停", "隱藏暫停"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::primary),
                                )
                                .child(svg(icon!("x")).size(px(10.0)).text_color(theme::primary))
                        },
                    ))
                    .child(when(
                        move || filters.with(|f| f.sort != BotSidebarSort::Smart),
                        move || {
                            button()
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded_full()
                                .bg(theme::fill)
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .active(|style| style.opacity(0.7))
                                .on_press(move || {
                                    crate::motion::tick();
                                    filters.update(|f| f.sort = BotSidebarSort::Smart);
                                })
                                .child(
                                    text(move || match filters.with(|f| f.sort) {
                                        BotSidebarSort::Recent => {
                                            copy::text("Last updated", "最近更新", "最近更新")
                                        }
                                        BotSidebarSort::Name => copy::text("Name", "名称", "名稱"),
                                        BotSidebarSort::Smart => "",
                                    })
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text_secondary),
                                )
                                .child(
                                    svg(icon!("x"))
                                        .size(px(10.0))
                                        .text_color(theme::text_secondary),
                                )
                        },
                    ))
            },
        ))
        // Full-height scrollable vertical Bot list (+ unified Project search hits)
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .flex_col()
                    .px(px(theme::SIDEBAR_LIST_PADDING))
                    .pt(px(0.0))
                    .pb(px(theme::SPACING_LG))
                    .gap(px(4.0))
                    // Desktop-aligned Pinned Favorites Showcase at top of Full Bot Mode
                    .child(bot_favorites_showcase(
                        pinned_favorites,
                        bots,
                        rooms,
                        render_avatar.clone(),
                        on_select_bot.clone(),
                        on_long_press_bot.clone(),
                        on_select_room.clone(),
                        on_long_press_room.clone(),
                    ))
                    // Desktop-ordered Group Rooms section above Direct Bots
                    .child(when(
                        move || !filtered_rooms.with(Vec::is_empty),
                        {
                            let render_avatar = render_avatar.clone();
                            let on_select_room = on_select_room.clone();
                            let on_long_press_room = on_long_press_room.clone();
                            let on_new_room_bar = on_new_room.clone();
                            move || {
                                let render_avatar = render_avatar.clone();
                                let on_select_room = on_select_room.clone();
                                let on_long_press_room = on_long_press_room.clone();
                                let on_new_room_bar = on_new_room_bar.clone();
                                view()
                                    .test_id("mobile-sidebar-rooms-full-section")
                                    .w_full()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .pb(px(4.0))
                                    .child(dynamic(move || {
                                        if effective_category.get() == BotSidebarCategory::Groups {
                                            let on_new_room = on_new_room_bar.clone();
                                            let count = filtered_rooms.with(Vec::len);
                                            let summary = copy::fill(
                                                "{count} groups",
                                                "{count} 个群聊",
                                                "{count} 個群聊",
                                                &[("count", count.to_string())],
                                            );
                                            view()
                                                .w_full()
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .py(px(3.0))
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    text(summary)
                                                        .text_size(px(theme::font_micro()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::text_muted),
                                                )
                                                .child(when(
                                                    move || bots.with(|items| !items.is_empty()),
                                                    move || {
                                                        let on_new_room = on_new_room.clone();
                                                        button()
                                                            .h(px(28.0))
                                                            .px(px(10.0))
                                                            .rounded_full()
                                                            .bg(theme::fill)
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(4.0))
                                                            .active(|style| {
                                                                style.bg(theme::row_pressed_bg())
                                                            })
                                                            .on_press(move || {
                                                                crate::motion::tick();
                                                                on_new_room();
                                                            })
                                                            .child(
                                                                svg(icon!("plus"))
                                                                    .size(px(12.0))
                                                                    .text_color(
                                                                        theme::text_secondary,
                                                                    ),
                                                            )
                                                            .child(
                                                                text(copy::text(
                                                                    "New group",
                                                                    "新建群聊",
                                                                    "新建群聊",
                                                                ))
                                                                .text_size(px(11.5))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(theme::foreground),
                                                            )
                                                    },
                                                ))
                                                .into_element()
                                        } else {
                                            text(copy::text("Group chats", "群聊", "群聊"))
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .py(px(3.0))
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::text_muted)
                                                .into_element()
                                        }
                                    }))
                                    .child(each(
                                        move || filtered_rooms.get(),
                                        |room| format!("full-room:{}", room.room_id),
                                        move |room, _| {
                                            full_sidebar_room_entry(
                                                room,
                                                clock_ms,
                                                render_avatar.clone(),
                                                on_select_room.clone(),
                                                on_long_press_room.clone(),
                                            )
                                        },
                                    ))
                            }
                        },
                    ))
                    // Desktop-aligned custom collapsible Bot groups
                    .child(each(
                        move || grouped_bots.with(|p| p.groups.clone()),
                        |section| format!("custom-bot-group:{}", section.group.id),
                        {
                            let on_set_collapsed = custom_groups.on_set_collapsed.clone();
                            let on_open_group_menu = custom_groups.on_open_menu.clone();
                            let on_manage_members = custom_groups.on_manage_members.clone();
                            let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                            let render_avatar = render_avatar.clone();
                            let on_select_bot = on_select_bot.clone();
                            let on_long_press_bot = on_long_press_bot.clone();
                            let on_select_topic = on_select_topic.clone();
                            let on_create_topic = on_create_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            move |section: ReadSignal<BotCustomGroupSection>, _| {
                                full_sidebar_custom_group_section(
                                    section,
                                    clock_ms,
                                    query,
                                    expanded_bots,
                                    on_set_bot_topics_expanded.clone(),
                                    expanded_older_bots,
                                    expanded_archived_bots,
                                    render_avatar.clone(),
                                    on_select_bot.clone(),
                                    on_long_press_bot.clone(),
                                    on_select_topic.clone(),
                                    on_create_topic.clone(),
                                    on_long_press_topic.clone(),
                                    on_set_collapsed.clone(),
                                    on_open_group_menu.clone(),
                                    on_manage_members.clone(),
                                )
                            }
                        },
                    ))
                    // Ungrouped Bots header: "Other Bots" / "其他 Bot" when custom groups exist,
                    // otherwise "Bots" when Favorites or Group chats appear above.
                    .child(when(
                        move || {
                            grouped_bots.with(|p| {
                                !p.ungrouped.is_empty()
                                    && (!p.groups.is_empty()
                                        || !pinned_favorites.with(Vec::is_empty)
                                        || !filtered_rooms.with(Vec::is_empty))
                            })
                        },
                        move || {
                            let has_groups =
                                computed(move || grouped_bots.with(|p| !p.groups.is_empty()));
                            text(move || {
                                if has_groups.get() {
                                    copy::text("Other Bots", "其他 Bot", "其他 Bot")
                                } else {
                                    copy::text("Bots", "Bots", "Bots")
                                }
                            })
                            .test_id("mobile-sidebar-other-bots-header")
                            .px(px(theme::SIDEBAR_ROW_INSET))
                            .pt(px(6.0))
                            .pb(px(2.0))
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted)
                        },
                    ))
                    .child(each(
                        move || grouped_bots.with(|p| p.ungrouped.clone()),
                        |row| row.bot_id.clone(),
                        {
                            let play_morph = play_morph.clone();
                            let initial_y_offsets = initial_y_offsets.clone();
                            let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                            let render_avatar = render_avatar.clone();
                            let on_select_bot = on_select_bot.clone();
                            let on_long_press_bot = on_long_press_bot.clone();
                            let on_select_topic = on_select_topic.clone();
                            let on_create_topic = on_create_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            move |row, index| {
                                let morph_spec = if play_morph.get() {
                                    let idx = index.get_untracked();
                                    let y_offset = initial_y_offsets
                                        .get(idx)
                                        .copied()
                                        .unwrap_or((idx as f32) * BOT_FULL_ROW_PITCH);
                                    Some(compute_bot_sidebar_morph_to_vertical(
                                        idx,
                                        y_offset,
                                        morph_from_horizontal,
                                    ))
                                } else {
                                    None
                                };
                                full_sidebar_bot_entry(
                                    row,
                                    clock_ms,
                                    query,
                                    morph_spec,
                                    expanded_bots,
                                    on_set_bot_topics_expanded.clone(),
                                    expanded_older_bots,
                                    expanded_archived_bots,
                                    render_avatar.clone(),
                                    on_select_bot.clone(),
                                    on_long_press_bot.clone(),
                                    on_select_topic.clone(),
                                    on_create_topic.clone(),
                                    on_long_press_topic.clone(),
                                )
                            }
                        },
                    ))
                    // Cloud Assistants section: auto-collapsed in `All` when local Bots >= 6,
                    // directly expanded in dedicated `Cloud` category view.
                    .child(when(
                        move || !filtered_cloud_bots.with(Vec::is_empty),
                        {
                            let render_avatar = render_avatar.clone();
                            let on_select_bot = on_select_bot.clone();
                            let on_long_press_bot = on_long_press_bot.clone();
                            let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                            let on_select_topic = on_select_topic.clone();
                            let on_create_topic = on_create_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            move || {
                                let render_avatar = render_avatar.clone();
                                let on_select_bot = on_select_bot.clone();
                                let on_long_press_bot = on_long_press_bot.clone();
                                let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                                let on_select_topic = on_select_topic.clone();
                                let on_create_topic = on_create_topic.clone();
                                let on_long_press_topic = on_long_press_topic.clone();
                                let cloud_collapsed = computed(move || {
                                    if effective_category.get() == BotSidebarCategory::Cloud
                                        || is_searching.get()
                                    {
                                        return false;
                                    }
                                    cloud_collapsed_override.get().unwrap_or(
                                        local_bot_total.get() >= AUTO_COLLAPSE_SECONDARY_THRESHOLD,
                                    )
                                });
                                view()
                                    .test_id("mobile-sidebar-cloud-full-section")
                                    .w_full()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .pt(px(4.0))
                                    .child(dynamic(move || {
                                        let count = filtered_cloud_bots.with(Vec::len);
                                        let attention: usize = filtered_cloud_bots.with(|items| {
                                            items
                                                .iter()
                                                .map(|b| {
                                                    b.needs_you_count
                                                        + usize::from(b.is_quota_limited)
                                                })
                                                .sum()
                                        });
                                        if effective_category.get() == BotSidebarCategory::Cloud {
                                            let summary = if attention > 0 {
                                                copy::fill(
                                                    "Connected {count} · {attention} need you",
                                                    "已连接 {count} · {attention} 待确认",
                                                    "已連線 {count} · {attention} 待確認",
                                                    &[
                                                        ("count", count.to_string()),
                                                        ("attention", attention.to_string()),
                                                    ],
                                                )
                                            } else {
                                                copy::fill(
                                                    "Connected {count}",
                                                    "已连接 {count}",
                                                    "已連線 {count}",
                                                    &[("count", count.to_string())],
                                                )
                                            };
                                            text(summary)
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .py(px(3.0))
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_muted)
                                                .into_element()
                                        } else {
                                            let collapsed_now = cloud_collapsed.get();
                                            let title = copy::fill(
                                                "Cloud Assistants · {count}",
                                                "云端助手 · {count}",
                                                "雲端助手 · {count}",
                                                &[("count", count.to_string())],
                                            );
                                            button()
                                                .test_id("mobile-sidebar-cloud-accordion-toggle")
                                                .w_full()
                                                .min_h(px(38.0))
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .active(|style| style.bg(theme::row_pressed_bg()))
                                                .on_press(move || {
                                                    crate::motion::tick();
                                                    cloud_collapsed_override
                                                        .set(Some(!collapsed_now));
                                                })
                                                .child(
                                                    svg(if collapsed_now {
                                                        icon!("chevron-right")
                                                    } else {
                                                        icon!("chevron-down")
                                                    })
                                                    .size(px(13.0))
                                                    .text_color(theme::text_muted),
                                                )
                                                .child(
                                                    svg(icon!("globe"))
                                                        .size(px(13.0))
                                                        .text_color(theme::primary),
                                                )
                                                .child(
                                                    text(title)
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .truncate()
                                                        .text_size(px(theme::font_micro()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::text_muted),
                                                )
                                                .child(when(
                                                    move || attention > 0,
                                                    || {
                                                        view()
                                                            .size(px(6.0))
                                                            .flex_shrink_0()
                                                            .rounded_full()
                                                            .bg(theme::accent_yellow)
                                                    },
                                                ))
                                                .into_element()
                                        }
                                    }))
                                    .child(when(
                                        move || !cloud_collapsed.get(),
                                        move || {
                                            let render_avatar = render_avatar.clone();
                                            let on_select_bot = on_select_bot.clone();
                                            let on_long_press_bot = on_long_press_bot.clone();
                                            let on_set_bot_topics_expanded =
                                                on_set_bot_topics_expanded.clone();
                                            let on_select_topic = on_select_topic.clone();
                                            let on_create_topic = on_create_topic.clone();
                                            let on_long_press_topic = on_long_press_topic.clone();
                                            view().w_full().flex_col().gap(px(2.0)).child(each(
                                                move || filtered_cloud_bots.get(),
                                                |row| format!("cloud-bot:{}", row.bot_id),
                                                move |row, _| {
                                                    full_sidebar_bot_entry(
                                                        row,
                                                        clock_ms,
                                                        query,
                                                        None,
                                                        expanded_bots,
                                                        on_set_bot_topics_expanded.clone(),
                                                        expanded_older_bots,
                                                        expanded_archived_bots,
                                                        render_avatar.clone(),
                                                        on_select_bot.clone(),
                                                        on_long_press_bot.clone(),
                                                        on_select_topic.clone(),
                                                        on_create_topic.clone(),
                                                        on_long_press_topic.clone(),
                                                    )
                                                },
                                            ))
                                        },
                                    ))
                            }
                        },
                    ))
                    // Linked Bots section: auto-collapsed in `All` when local Bots >= 6,
                    // directly expanded in dedicated `Linked` category view.
                    .child(when(
                        move || !filtered_linked_bots.with(Vec::is_empty),
                        {
                            let render_avatar = render_avatar.clone();
                            let on_select_bot = on_select_bot.clone();
                            let on_long_press_bot = on_long_press_bot.clone();
                            let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                            let on_select_topic = on_select_topic.clone();
                            let on_create_topic = on_create_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            move || {
                                let render_avatar = render_avatar.clone();
                                let on_select_bot = on_select_bot.clone();
                                let on_long_press_bot = on_long_press_bot.clone();
                                let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                                let on_select_topic = on_select_topic.clone();
                                let on_create_topic = on_create_topic.clone();
                                let on_long_press_topic = on_long_press_topic.clone();
                                let linked_collapsed = computed(move || {
                                    if effective_category.get() == BotSidebarCategory::Linked
                                        || is_searching.get()
                                    {
                                        return false;
                                    }
                                    linked_collapsed_override.get().unwrap_or(
                                        local_bot_total.get() >= AUTO_COLLAPSE_SECONDARY_THRESHOLD,
                                    )
                                });
                                view()
                                    .test_id("mobile-sidebar-linked-full-section")
                                    .w_full()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .pt(px(4.0))
                                    .child(dynamic(move || {
                                        let count = filtered_linked_bots.with(Vec::len);
                                        if effective_category.get() == BotSidebarCategory::Linked {
                                            let summary = copy::fill(
                                                "Linked Bots · {count}",
                                                "Bot 互联 · {count}",
                                                "Bot 互聯 · {count}",
                                                &[("count", count.to_string())],
                                            );
                                            text(summary)
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .py(px(3.0))
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_muted)
                                                .into_element()
                                        } else {
                                            let collapsed_now = linked_collapsed.get();
                                            let title = copy::fill(
                                                "Linked Bots · {count}",
                                                "Bot 互联 · {count}",
                                                "Bot 互聯 · {count}",
                                                &[("count", count.to_string())],
                                            );
                                            button()
                                                .test_id("mobile-sidebar-linked-accordion-toggle")
                                                .w_full()
                                                .min_h(px(38.0))
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .active(|style| style.bg(theme::row_pressed_bg()))
                                                .on_press(move || {
                                                    crate::motion::tick();
                                                    linked_collapsed_override
                                                        .set(Some(!collapsed_now));
                                                })
                                                .child(
                                                    svg(if collapsed_now {
                                                        icon!("chevron-right")
                                                    } else {
                                                        icon!("chevron-down")
                                                    })
                                                    .size(px(13.0))
                                                    .text_color(theme::text_muted),
                                                )
                                                .child(
                                                    svg(icon!("plug-zap"))
                                                        .size(px(13.0))
                                                        .text_color(theme::text_muted),
                                                )
                                                .child(
                                                    text(title)
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .truncate()
                                                        .text_size(px(theme::font_micro()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::text_muted),
                                                )
                                                .into_element()
                                        }
                                    }))
                                    .child(when(
                                        move || !linked_collapsed.get(),
                                        move || {
                                            let render_avatar = render_avatar.clone();
                                            let on_select_bot = on_select_bot.clone();
                                            let on_long_press_bot = on_long_press_bot.clone();
                                            let on_set_bot_topics_expanded =
                                                on_set_bot_topics_expanded.clone();
                                            let on_select_topic = on_select_topic.clone();
                                            let on_create_topic = on_create_topic.clone();
                                            let on_long_press_topic = on_long_press_topic.clone();
                                            view().w_full().flex_col().gap(px(2.0)).child(each(
                                                move || filtered_linked_bots.get(),
                                                |row| format!("linked-bot:{}", row.bot_id),
                                                move |row, _| {
                                                    full_sidebar_bot_entry(
                                                        row,
                                                        clock_ms,
                                                        query,
                                                        None,
                                                        expanded_bots,
                                                        on_set_bot_topics_expanded.clone(),
                                                        expanded_older_bots,
                                                        expanded_archived_bots,
                                                        render_avatar.clone(),
                                                        on_select_bot.clone(),
                                                        on_long_press_bot.clone(),
                                                        on_select_topic.clone(),
                                                        on_create_topic.clone(),
                                                        on_long_press_topic.clone(),
                                                    )
                                                },
                                            ))
                                        },
                                    ))
                            }
                        },
                    ))
                    // Unified search: when searching in Full Bot Mode, show matching Project sessions too
                    .child(when(
                        move || !matching_project_sessions.with(Vec::is_empty),
                        {
                            let on_open_project_session = on_open_project_session.clone();
                            move || {
                                let on_open_project_session = on_open_project_session.clone();
                                view()
                                    .test_id("mobile-sidebar-full-search-projects")
                                    .w_full()
                                    .pt(px(theme::SPACING_SM))
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        text(copy::text(
                                            "Project sessions",
                                            "项目会话",
                                            "專案工作階段",
                                        ))
                                        .px(px(theme::SIDEBAR_ROW_INSET))
                                        .py(px(4.0))
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::sidebar_text_muted),
                                    )
                                    .child(each(
                                        move || matching_project_sessions.get(),
                                        |(_, row)| row.id.clone(),
                                        move |entry, _| {
                                            let on_open = on_open_project_session.clone();
                                            let (project_name, row) = entry.get_untracked();
                                            let session_id = row.id.clone();
                                            let test_id_str = format!(
                                                "mobile-sidebar-full-search-project-session-{session_id}"
                                            );
                                            let tap_id = session_id.clone();
                                            let mark = session::agent_mark_svg(
                                                &row.detail,
                                                &row.detail,
                                                "",
                                            );
                                            let has_project = !project_name.is_empty();
                                            let has_meta = !row.metadata.is_empty();
                                            let meta_text = row.metadata.clone();
                                            button()
                                                .test_id(&test_id_str)
                                                .w_full()
                                                .min_h(px(42.0))
                                                .px(px(theme::SIDEBAR_ROW_INSET))
                                                .py(px(6.0))
                                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .bg(if row.active {
                                                    theme::sidebar_selected_bg()
                                                } else {
                                                    transparent_black()
                                                })
                                                .active(|style| style.bg(theme::row_pressed_bg()))
                                                .on_press(move || {
                                                    crate::motion::tick();
                                                    on_open(&tap_id);
                                                })
                                                .child(
                                                    svg(mark)
                                                        .size(px(15.0))
                                                        .flex_shrink_0()
                                                        .text_color(theme::sidebar_text_secondary),
                                                )
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_col()
                                                        .gap(px(1.0))
                                                        .child(
                                                            text(row.title)
                                                                .truncate()
                                                                .text_size(px(theme::font_detail()))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(theme::foreground),
                                                        )
                                                        .child(when(
                                                            move || has_project,
                                                            {
                                                                let project_name =
                                                                    project_name.clone();
                                                                move || {
                                                                    text(project_name.clone())
                                                                        .truncate()
                                                                        .text_size(px(
                                                                            theme::font_micro(),
                                                                        ))
                                                                        .text_color(
                                                                            theme::text_muted,
                                                                        )
                                                                }
                                                            },
                                                        )),
                                                )
                                                .child(when(
                                                    move || has_meta,
                                                    move || {
                                                        text(meta_text.clone())
                                                            .flex_shrink_0()
                                                            .text_size(px(theme::font_micro()))
                                                            .text_color(theme::text_muted)
                                                    },
                                                ))
                                        },
                                    ))
                            }
                        },
                    ))
                    .child(when(
                        move || {
                            filtered_rooms.with(Vec::is_empty)
                                && grouped_bots
                                    .with(|p| p.groups.is_empty() && p.ungrouped.is_empty())
                                && filtered_cloud_bots.with(Vec::is_empty)
                                && filtered_linked_bots.with(Vec::is_empty)
                                && matching_project_sessions.with(Vec::is_empty)
                        },
                        move || {
                            dynamic(move || {
                                let cat = effective_category.get();
                                let other_hits = cross_tab_all_hits.get();
                                if cat != BotSidebarCategory::All
                                    && is_searching.get()
                                    && other_hits > 0
                                {
                                    let tab_name = cat.label().to_owned();
                                    return view()
                                        .test_id("mobile-sidebar-bot-cross-tab-empty")
                                        .w_full()
                                        .py(px(theme::SPACING_XL))
                                        .px(px(theme::SPACING_MD))
                                        .flex_col()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(copy::fill(
                                                "No matches in {tab}",
                                                "当前「{tab}」无匹配",
                                                "目前「{tab}」沒有符合結果",
                                                &[("tab", tab_name)],
                                            ))
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::foreground),
                                        )
                                        .child(
                                            text(copy::fill(
                                                "Found {count} in All",
                                                "但在「全部」中找到 {count} 个结果",
                                                "但在「全部」中找到 {count} 個結果",
                                                &[("count", other_hits.to_string())],
                                            ))
                                            .text_size(px(theme::font_micro()))
                                            .text_color(theme::text_muted),
                                        )
                                        .child(
                                            action::tonal(
                                                copy::text(
                                                    "Show all results",
                                                    "查看全部结果",
                                                    "查看全部結果",
                                                ),
                                                move || {
                                                    crate::motion::tick();
                                                    active_category.set(BotSidebarCategory::All);
                                                },
                                            )
                                            .test_id("mobile-sidebar-bot-cross-tab-show-all")
                                            .h(px(theme::SEGMENT_HEIGHT)),
                                        )
                                        .into_element();
                                }

                                view()
                                    .w_full()
                                    .py(px(theme::SPACING_XL))
                                    .px(px(theme::SPACING_MD))
                                    .flex_col()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .child(
                                        text(move || {
                                            if is_searching.get() {
                                                copy::text(
                                                    "No matching sessions or Bots",
                                                    "没有匹配的会话或 Bot",
                                                    "沒有符合的工作階段或 Bot",
                                                )
                                            } else if filters
                                                .with(BotSidebarFilters::has_active_filters)
                                            {
                                                copy::text(
                                                    "No matching Bots",
                                                    "没有匹配的 Bot",
                                                    "沒有符合的 Bot",
                                                )
                                            } else if overview_loading.get() {
                                                copy::text(
                                                    "Loading Bots…",
                                                    "正在加载 Bot…",
                                                    "正在載入 Bot…",
                                                )
                                            } else {
                                                copy::text("No Bots yet", "还没有 Bot", "還沒有 Bot")
                                            }
                                        })
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                    )
                                    .child(when(
                                        move || {
                                            filters.with(BotSidebarFilters::has_active_filters)
                                                || is_searching.get()
                                        },
                                        move || {
                                            action::tonal(
                                                copy::text("Show all", "显示全部", "顯示全部"),
                                                move || {
                                                    filters.update(BotSidebarFilters::reset);
                                                    query.set(String::new());
                                                },
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                        },
                                    ))
                                    .into_element()
                            })
                        },
                    )),
            ),
        )
}

#[allow(clippy::too_many_arguments)]
fn full_sidebar_custom_group_section(
    section: ReadSignal<BotCustomGroupSection>,
    clock_ms: Signal<i64>,
    query: Signal<String>,
    expanded_bots: Signal<BTreeSet<String>>,
    on_set_bot_topics_expanded: BotTopicsExpandCallback,
    expanded_older_bots: Signal<HashSet<String>>,
    expanded_archived_bots: Signal<HashSet<String>>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_select_topic: BotSelectTopicCallback,
    on_create_topic: BotCreateTopicCallback,
    on_long_press_topic: BotTopicLongPressCallback,
    on_set_collapsed: BotGroupCollapseCallback,
    on_open_group_menu: BotGroupMenuCallback,
    on_manage_members: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let group_id = section.with_untracked(|s| s.group.id.clone());
    let section_test_id = format!("mobile-sidebar-bot-group-section-{group_id}");
    let header_test_id = format!("mobile-sidebar-bot-group-{group_id}");
    let menu_test_id = format!("mobile-sidebar-bot-group-menu-{group_id}");
    let empty_test_id = format!("mobile-sidebar-bot-group-empty-{group_id}");

    let toggle_gid = group_id.clone();
    let on_toggle_collapse = on_set_collapsed.clone();
    let on_lp_menu = on_open_group_menu.clone();
    let on_btn_menu = on_open_group_menu;
    let on_ny_expand = on_set_collapsed;
    let on_ny_select = on_select_bot.clone();
    let manage_gid = group_id;

    view()
        .test_id(&section_test_id)
        .w_full()
        .flex_col()
        .gap(px(2.0))
        .pb(px(4.0))
        // Collapsible custom group header (matches Desktop `v <group_name>` row)
        .child(
            view()
                .w_full()
                .min_h(px(34.0))
                .px(px(theme::SIDEBAR_ROW_INSET))
                .pt(px(4.0))
                .pb(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .test_id(&header_test_id)
                        .role(AccessibilityRole::Button)
                        .label(move || section.with(|s| s.group.name.clone()))
                        .focusable(true)
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(30.0))
                        .py(px(3.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .active(|style| style.opacity(0.65))
                        .on_press(move || {
                            crate::motion::tick();
                            let next_collapsed = section.with_untracked(|s| !s.group.collapsed);
                            on_toggle_collapse(&toggle_gid, next_collapsed);
                        })
                        .on_long_press(move |event: &PressEvent| {
                            crate::motion::tick();
                            let group = section.with_untracked(|s| s.group.clone());
                            on_lp_menu(&group, event.page_position.y.0);
                        })
                        .child(dynamic(move || {
                            let expanded = section.with(|s| s.is_expanded);
                            svg(if expanded {
                                icon!("chevron-down")
                            } else {
                                icon!("chevron-right")
                            })
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme::text_muted)
                        }))
                        .child(
                            text(move || {
                                section.with(|s| {
                                    if !s.is_expanded && !s.members.is_empty() {
                                        format!("{} · {}", s.group.name, s.members.len())
                                    } else {
                                        s.group.name.clone()
                                    }
                                })
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || {
                                if section.with(|s| !s.is_expanded && s.unread_count > 0) {
                                    theme::foreground()
                                } else {
                                    theme::sidebar_text_muted()
                                }
                            }),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        // Collapsed group attention summary pill
                        .child(when(
                            move || section.with(|s| !s.is_expanded && s.needs_you_count > 0),
                            {
                                let on_ny_expand = on_ny_expand.clone();
                                let on_ny_select = on_ny_select.clone();
                                move || {
                                    let on_ny_expand = on_ny_expand.clone();
                                    let on_ny_select = on_ny_select.clone();
                                    button()
                                        .h(px(20.0))
                                        .px(px(6.0))
                                        .rounded_full()
                                        .bg(theme::accent_yellow().opacity(0.16))
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.opacity(0.7))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            let (gid, target) = section.with_untracked(|s| {
                                                (
                                                    s.group.id.clone(),
                                                    s.first_needs_you_bot_id.clone(),
                                                )
                                            });
                                            on_ny_expand(&gid, false);
                                            if let Some(bot_id) = target {
                                                on_ny_select(&bot_id);
                                            }
                                        })
                                        .child(
                                            text(move || {
                                                let count =
                                                    section.with(|s| s.needs_you_count).to_string();
                                                copy::fill(
                                                    "{count} need you",
                                                    "{count} 待确认",
                                                    "{count} 待確認",
                                                    &[("count", count)],
                                                )
                                            })
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::accent_yellow),
                                        )
                                }
                            },
                        ))
                        // Collapsed group unread badge
                        .child(when(
                            move || section.with(|s| !s.is_expanded && s.unread_count > 0),
                            move || {
                                view()
                                    .min_w(px(16.0))
                                    .h(px(16.0))
                                    .px(px(4.0))
                                    .rounded_full()
                                    .bg(theme::accent_green)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(move || {
                                            let c = section.with(|s| s.unread_count);
                                            if c > 99 {
                                                "99+".to_owned()
                                            } else {
                                                c.to_string()
                                            }
                                        })
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::primary_foreground),
                                    )
                            },
                        ))
                        // Group actions `⋯` button
                        .child(
                            view()
                                .test_id(&menu_test_id)
                                .role(AccessibilityRole::Button)
                                .label(copy::text("Group actions", "分组操作", "分組操作"))
                                .focusable(true)
                                .size(px(28.0))
                                .rounded(px(8.0))
                                .items_center()
                                .justify_center()
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .on_press(move |event: &PressEvent| {
                                    crate::motion::tick();
                                    let group = section.with_untracked(|s| s.group.clone());
                                    on_btn_menu(&group, event.page_position.y.0);
                                })
                                .child(
                                    svg(icon!("ellipsis"))
                                        .size(px(14.0))
                                        .text_color(theme::text_muted),
                                ),
                        ),
                ),
        )
        // Expanded group body: member Bots or empty-group helper action
        .child(when(
            move || section.with(|s| s.is_expanded),
            move || {
                let render_avatar = render_avatar.clone();
                let on_select_bot = on_select_bot.clone();
                let on_long_press_bot = on_long_press_bot.clone();
                let on_select_topic = on_select_topic.clone();
                let on_create_topic = on_create_topic.clone();
                let on_long_press_topic = on_long_press_topic.clone();
                let on_set_bot_topics_expanded = on_set_bot_topics_expanded.clone();
                let on_manage_members = on_manage_members.clone();
                let manage_gid = manage_gid.clone();
                let empty_test_id = empty_test_id.clone();

                view()
                    .w_full()
                    .flex_col()
                    .gap(px(2.0))
                    .child(when(
                        move || section.with(|s| s.members.is_empty()),
                        move || {
                            let on_manage_members = on_manage_members.clone();
                            let manage_gid = manage_gid.clone();
                            let empty_test_id = empty_test_id.clone();
                            button()
                                .test_id(&empty_test_id)
                                .w_full()
                                .px(px(theme::SIDEBAR_ROW_INSET + 14.0))
                                .py(px(8.0))
                                .rounded(px(10.0))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .on_press(move || {
                                    crate::motion::tick();
                                    on_manage_members(&manage_gid);
                                })
                                .child(
                                    svg(icon!("plus"))
                                        .size(px(12.0))
                                        .text_color(theme::text_muted),
                                )
                                .child(
                                    text(copy::text(
                                        "Tap to add Bots to this group",
                                        "点击添加 Bot 到此分组",
                                        "點擊新增 Bot 到此分組",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted),
                                )
                        },
                    ))
                    .child(each(
                        move || section.with(|s| s.members.clone()),
                        |row| row.bot_id.clone(),
                        move |row, _| {
                            full_sidebar_bot_entry(
                                row,
                                clock_ms,
                                query,
                                None,
                                expanded_bots,
                                on_set_bot_topics_expanded.clone(),
                                expanded_older_bots,
                                expanded_archived_bots,
                                render_avatar.clone(),
                                on_select_bot.clone(),
                                on_long_press_bot.clone(),
                                on_select_topic.clone(),
                                on_create_topic.clone(),
                                on_long_press_topic.clone(),
                            )
                        },
                    ))
            },
        ))
}

/// Bottom sheet for toggling which Bots belong to a custom Bot sidebar group.
pub fn bot_group_members_sheet(
    group_id: Signal<Option<String>>,
    groups: Signal<Vec<BotCustomGroupView>>,
    bots: Signal<Vec<BotSidebarRowView>>,
    assignments: Signal<BTreeMap<String, String>>,
    render_avatar: Option<BotAvatarRenderer>,
    on_assign: BotGroupAssignCallback,
) -> impl IntoElement {
    let close = move || group_id.set(None);
    bottom_sheet(
        move || group_id.with(Option::is_some),
        close,
        view()
            .test_id("mobile-bot-group-members-sheet")
            .w_full()
            .child(sheet_header(
                copy::text("Manage group Bots", "管理组内 Bot", "管理組內 Bot"),
                close,
            ))
            .child(sheet_body().child(dynamic(move || {
                let Some(active_gid) = group_id.get() else {
                    return view().into_element();
                };
                let group_name = groups.with(|list| {
                    list.iter()
                        .find(|g| g.id == active_gid)
                        .map(|g| g.name.clone())
                        .unwrap_or_default()
                });
                let group_names: BTreeMap<String, String> = groups.with(|list| {
                    list.iter()
                        .map(|g| (g.id.clone(), g.name.clone()))
                        .collect()
                });
                let all_bots: Vec<BotSidebarRowView> = bots.with(|items| {
                    items
                        .iter()
                        .filter(|row| row.bot_kind == BotSidebarBotKind::Local)
                        .cloned()
                        .collect()
                });
                if all_bots.is_empty() {
                    return view()
                        .w_full()
                        .py(px(theme::SPACING_MD))
                        .items_center()
                        .child(
                            text(copy::text("No Bots yet", "还没有 Bot", "還沒有 Bot"))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted),
                        )
                        .into_element();
                }

                let mut card = sheet_card();
                for (idx, bot) in all_bots.into_iter().enumerate() {
                    if idx > 0 {
                        card = card.child(view().w_full().h(px(1.0)).bg(theme::hairline));
                    }
                    let bot_id = bot.bot_id.clone();
                    let toggle_bot_id = bot_id.clone();
                    let toggle_gid = active_gid.clone();
                    let current_gid = assignments.with(|map| map.get(&bot_id).cloned());
                    let in_this_group = current_gid.as_deref() == Some(active_gid.as_str());
                    let other_group_name = current_gid
                        .as_deref()
                        .filter(|gid| *gid != active_gid.as_str())
                        .and_then(|gid| group_names.get(gid))
                        .cloned();
                    let test_id_str = format!("mobile-bot-group-member-toggle-{bot_id}");
                    let on_assign = on_assign.clone();
                    let avatar = render_bot_avatar(
                        &render_avatar,
                        &bot.bot_id,
                        bot.avatar_svg.as_deref(),
                        30.0,
                        false,
                    );

                    card = card.child(
                        button()
                            .test_id(&test_id_str)
                            .w_full()
                            .min_h(px(50.0))
                            .px(px(theme::SPACING_MD))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .active(|style| style.bg(theme::row_pressed_bg()))
                            .on_press(move || {
                                crate::motion::tick();
                                if in_this_group {
                                    on_assign(&toggle_bot_id, None);
                                } else {
                                    on_assign(&toggle_bot_id, Some(&toggle_gid));
                                }
                            })
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(avatar)
                                    .child({
                                        let mut col = view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                text(bot.name)
                                                    .truncate()
                                                    .text_size(px(theme::font_detail()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            );
                                        if let Some(label) = other_group_name {
                                            col = col.child(
                                                text(copy::fill(
                                                    "Currently in “{group}”",
                                                    "当前在「{group}」",
                                                    "目前在「{group}」",
                                                    &[("group", label)],
                                                ))
                                                .truncate()
                                                .text_size(px(theme::font_micro()))
                                                .text_color(theme::text_muted),
                                            );
                                        }
                                        col
                                    }),
                            )
                            .child(
                                view()
                                    .size(px(22.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .bg(if in_this_group {
                                        theme::primary()
                                    } else {
                                        transparent_black()
                                    })
                                    .border_1()
                                    .border_color(if in_this_group {
                                        theme::primary()
                                    } else {
                                        theme::border_default()
                                    })
                                    .child(when(
                                        move || in_this_group,
                                        move || {
                                            svg(icon!("check"))
                                                .size(px(13.0))
                                                .text_color(theme::primary_foreground)
                                        },
                                    )),
                            ),
                    );
                }

                let mut container = view().w_full().flex_col().gap(px(theme::SPACING_SM));
                if !group_name.is_empty() {
                    container = container.child(
                        text(copy::fill(
                            "Select Bots for “{name}”",
                            "选择属于「{name}」的 Bot",
                            "選擇屬於「{name}」的 Bot",
                            &[("name", group_name)],
                        ))
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_muted),
                    );
                }
                container.child(card).into_element()
            }))),
    )
}

/// Bottom sheet opened from a Bot's long-press menu to assign it to a custom
/// group, remove it back to `"Other Bots"`, or create a new group.
pub fn bot_assign_group_sheet(
    bot_id: Signal<Option<String>>,
    groups: Signal<Vec<BotCustomGroupView>>,
    bots: Signal<Vec<BotSidebarRowView>>,
    assignments: Signal<BTreeMap<String, String>>,
    on_assign: BotGroupAssignCallback,
    on_new_group: Rc<dyn Fn()>,
) -> impl IntoElement {
    let close = move || bot_id.set(None);
    bottom_sheet(
        move || bot_id.with(Option::is_some),
        close,
        view()
            .test_id("mobile-bot-assign-group-sheet")
            .w_full()
            .child(sheet_header(
                copy::text("Move to group", "移动分组", "移動分組"),
                close,
            ))
            .child(sheet_body().child(dynamic(move || {
                let Some(active_bid) = bot_id.get() else {
                    return view().into_element();
                };
                let bot_name = bots.with(|list| {
                    list.iter()
                        .find(|b| b.bot_id == active_bid)
                        .map(|b| b.name.clone())
                        .unwrap_or_default()
                });
                let current_gid = assignments.with(|map| map.get(&active_bid).cloned());
                let all_groups = groups.get();

                let mut card = sheet_card();
                let mut row_count = 0usize;

                for group in all_groups {
                    if row_count > 0 {
                        card = card.child(view().w_full().h(px(1.0)).bg(theme::hairline));
                    }
                    row_count += 1;
                    let selected = current_gid.as_deref() == Some(group.id.as_str());
                    let option_test_id = format!("mobile-bot-assign-group-option-{}", group.id);
                    let assign_bid = active_bid.clone();
                    let assign_gid = group.id.clone();
                    let on_assign = on_assign.clone();
                    card = card.child(
                        button()
                            .test_id(&option_test_id)
                            .w_full()
                            .min_h(px(48.0))
                            .px(px(theme::SPACING_MD))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .active(|style| style.bg(theme::row_pressed_bg()))
                            .on_press(move || {
                                crate::motion::tick();
                                on_assign(&assign_bid, Some(&assign_gid));
                                bot_id.set(None);
                            })
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(svg(icon!("folder")).size(px(15.0)).text_color(
                                        if selected {
                                            theme::primary()
                                        } else {
                                            theme::text_secondary()
                                        },
                                    ))
                                    .child(
                                        text(group.name)
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(if selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if selected {
                                                theme::primary()
                                            } else {
                                                theme::foreground()
                                            }),
                                    ),
                            )
                            .child(when(
                                move || selected,
                                move || {
                                    svg(icon!("check"))
                                        .size(px(16.0))
                                        .text_color(theme::primary)
                                },
                            )),
                    );
                }

                if current_gid.is_some() {
                    if row_count > 0 {
                        card = card.child(view().w_full().h(px(1.0)).bg(theme::hairline));
                    }
                    row_count += 1;
                    let assign_bid = active_bid.clone();
                    let on_assign = on_assign.clone();
                    card = card.child(
                        button()
                            .test_id("mobile-bot-assign-group-none")
                            .w_full()
                            .min_h(px(48.0))
                            .px(px(theme::SPACING_MD))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .active(|style| style.bg(theme::row_pressed_bg()))
                            .on_press(move || {
                                crate::motion::tick();
                                on_assign(&assign_bid, None);
                                bot_id.set(None);
                            })
                            .child(
                                svg(icon!("x"))
                                    .size(px(15.0))
                                    .text_color(theme::text_secondary),
                            )
                            .child(
                                text(copy::text(
                                    "Remove from group (Other Bots)",
                                    "移出分组（其他 Bot）",
                                    "移出分組（其他 Bot）",
                                ))
                                .text_size(px(theme::font_detail()))
                                .text_color(theme::foreground),
                            ),
                    );
                }

                let on_new_group = on_new_group.clone();
                let mut container = view().w_full().flex_col().gap(px(theme::SPACING_SM));
                if !bot_name.is_empty() {
                    container = container.child(
                        text(copy::fill(
                            "Choose a group for “{name}”",
                            "为「{name}」选择分组",
                            "為「{name}」選擇分組",
                            &[("name", bot_name)],
                        ))
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_muted),
                    );
                }
                if row_count > 0 {
                    container = container.child(card);
                }
                container
                    .child(
                        action::tonal(
                            copy::text("New group", "新建分组", "新增分組"),
                            move || {
                                bot_id.set(None);
                                on_new_group();
                            },
                        )
                        .test_id("mobile-bot-assign-group-new")
                        .w_full(),
                    )
                    .into_element()
            }))),
    )
}

fn render_inline_tag_pill(tag: &str, compact: bool, test_id_opt: Option<&str>) -> AnyElement {
    let mut pill = view()
        .flex_shrink_0()
        .max_w(px(if compact { 76.0 } else { 96.0 }))
        .px(px(if compact { 5.0 } else { 6.0 }))
        .py(px(if compact { 1.5 } else { 2.0 }))
        .rounded(px(5.0))
        .bg(theme::fill)
        .child(
            text(tag.to_owned())
                .text_size(px(if compact { 10.0 } else { 10.5 }))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted)
                .truncate(),
        );
    if let Some(tid) = test_id_opt {
        pill = pill.test_id(tid);
    }
    pill.into_element()
}

#[allow(clippy::too_many_arguments)]
fn bot_favorites_showcase(
    favorites: Memo<Vec<BotFavoriteTile>>,
    bots: Signal<Vec<BotSidebarRowView>>,
    rooms: Signal<Vec<BotRoomSidebarRowView>>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_select_room: Rc<dyn Fn(&str)>,
    on_long_press_room: BotRoomSidebarLongPressCallback,
) -> impl IntoElement {
    when(
        move || !favorites.with(Vec::is_empty),
        move || {
            let render_avatar = render_avatar.clone();
            let on_select_bot = on_select_bot.clone();
            let on_long_press_bot = on_long_press_bot.clone();
            let on_select_room = on_select_room.clone();
            let on_long_press_room = on_long_press_room.clone();
            view()
                .test_id("mobile-sidebar-bot-favorites")
                .w_full()
                .flex_col()
                .child(dynamic(move || {
                    let entries = favorites.get();
                    if entries.is_empty() {
                        return view().into_element();
                    }
                    let count = entries.len();
                    if count == 1 {
                        return view()
                            .w_full()
                            .pt(px(0.0))
                            .pb(px(0.0))
                            .items_center()
                            .child(render_favorite_showcase_tile(
                                &entries[0],
                                bots,
                                rooms,
                                render_avatar.clone(),
                                on_select_bot.clone(),
                                on_long_press_bot.clone(),
                                on_select_room.clone(),
                                on_long_press_room.clone(),
                                true,
                                false,
                            ))
                            .into_element();
                    }
                    if count <= 3 {
                        let mut row = view()
                            .w_full()
                            .pt(px(0.0))
                            .pb(px(0.0))
                            .flex_row()
                            .items_start()
                            .justify_center()
                            .gap(px(10.0));
                        for entry in &entries {
                            row = row.child(render_favorite_showcase_tile(
                                entry,
                                bots,
                                rooms,
                                render_avatar.clone(),
                                on_select_bot.clone(),
                                on_long_press_bot.clone(),
                                on_select_room.clone(),
                                on_long_press_room.clone(),
                                false,
                                false,
                            ));
                        }
                        return row.into_element();
                    }

                    // 4+ pinned favorites: horizontally scrollable compact single-row strip
                    // with pager horizontal scroll locking so swipes never close the drawer.
                    let touch_lock = pager::track_horizontal_scroll();
                    let scroll_lock = pager::track_horizontal_scroll();
                    let mut strip = view()
                        .flex_row()
                        .items_start()
                        .gap(px(6.0))
                        .px(px(4.0))
                        .pt(px(0.0))
                        .pb(px(0.0));
                    for entry in &entries {
                        strip = strip.child(render_favorite_showcase_tile(
                            entry,
                            bots,
                            rooms,
                            render_avatar.clone(),
                            on_select_bot.clone(),
                            on_long_press_bot.clone(),
                            on_select_room.clone(),
                            on_long_press_room.clone(),
                            false,
                            true,
                        ));
                    }
                    scroll()
                        .horizontal()
                        .scrollbar(false)
                        .w_full()
                        .on_touch(move |event: &TouchEvent| match event.phase {
                            TouchPhase::Start => touch_lock.set_active(true),
                            TouchPhase::End | TouchPhase::Cancel => touch_lock.set_active(false),
                            TouchPhase::Move => {}
                        })
                        .on_scroll_drag_start(move |_: &Point<Points>| scroll_lock.set_active(true))
                        .on_scroll_drag_end(move |_: &Point<Points>| scroll_lock.set_active(false))
                        .child(strip)
                        .into_element()
                }))
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn render_favorite_showcase_tile(
    entry: &BotFavoriteTile,
    bots: Signal<Vec<BotSidebarRowView>>,
    rooms: Signal<Vec<BotRoomSidebarRowView>>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_select_room: Rc<dyn Fn(&str)>,
    on_long_press_room: BotRoomSidebarLongPressCallback,
    single_hero: bool,
    compact_strip: bool,
) -> AnyElement {
    let bot_av_size = if single_hero {
        58.0
    } else if compact_strip {
        42.0
    } else {
        50.0
    };
    let room_av_size = if single_hero {
        52.0
    } else if compact_strip {
        38.0
    } else {
        46.0
    };

    let (tile_test_id, label_name, is_selected, unread, needs_you, is_running, accent_hex) =
        match entry {
            BotFavoriteTile::Bot(b) => (
                format!("mobile-sidebar-favorite-bot-{}", b.bot_id),
                b.name.clone(),
                b.active,
                b.unread_count,
                b.needs_you_count,
                b.is_running,
                b.accent_hex,
            ),
            BotFavoriteTile::Room(r) => (
                format!("mobile-sidebar-favorite-room-{}", r.room_id),
                r.title.clone(),
                r.active,
                r.unread_count,
                r.needs_you_count,
                r.is_running,
                None,
            ),
        };

    let tile_bg = move || {
        if !is_selected {
            return transparent_black();
        }
        if let Some(hex) = accent_hex {
            theme::tint(rgb(hex).into())
        } else {
            theme::sidebar_selected_bg()
        }
    };
    let cutout_bg = if is_selected {
        theme::sidebar_selected_bg()
    } else {
        theme::sidebar_bg()
    };

    let avatar_node = match entry {
        BotFavoriteTile::Bot(b) => render_bot_avatar(
            &render_avatar,
            &b.bot_id,
            b.avatar_svg.as_deref(),
            bot_av_size,
            false,
        ),
        BotFavoriteTile::Room(r) => {
            render_bot_room_avatar(&render_avatar, &r.members, room_av_size, cutout_bg)
        }
    };

    let mut avatar_frame = view().relative().flex_shrink_0().child(avatar_node);
    if unread > 0 {
        let count_str = if unread > 99 {
            "99+".to_owned()
        } else {
            unread.to_string()
        };
        avatar_frame = avatar_frame.child(
            view()
                .absolute()
                .top(px(-1.0))
                .right(px(-2.0))
                .min_w(px(16.0))
                .h(px(16.0))
                .px(px(4.0))
                .rounded_full()
                .bg(theme::accent_green)
                .border(px(1.5))
                .border_color(cutout_bg)
                .items_center()
                .justify_center()
                .child(
                    text(count_str)
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::primary_foreground),
                ),
        );
    } else if needs_you > 0 || is_running {
        let dot_col: Hsla = if needs_you > 0 {
            theme::accent_yellow()
        } else if let Some(hex) = accent_hex {
            rgb(hex).into()
        } else {
            theme::accent_green()
        };
        avatar_frame = avatar_frame.child(
            view()
                .absolute()
                .bottom(px(1.0))
                .right(px(1.0))
                .size(px(9.0))
                .rounded_full()
                .bg(dot_col)
                .border(px(1.6))
                .border_color(cutout_bg),
        );
    }

    let entry_key = entry.key();
    let press_entry = entry.clone();
    let long_press_entry = entry.clone();

    let mut tile = view()
        .test_id(&tile_test_id)
        .role(AccessibilityRole::Button)
        .label(label_name.clone())
        .focusable(true)
        .flex_col()
        .items_center()
        .gap(px(if compact_strip { 2.0 } else { 3.0 }))
        .px(px(if single_hero {
            18.0
        } else if compact_strip {
            5.0
        } else {
            8.0
        }))
        .pt(px(if single_hero { 2.0 } else { 1.0 }))
        .pb(px(if single_hero {
            4.0
        } else if compact_strip {
            2.0
        } else {
            3.0
        }))
        .rounded(px(if compact_strip { 12.0 } else { 16.0 }))
        .bg(tile_bg)
        .active(|style| style.opacity(0.72))
        .on_press(move || {
            crate::motion::tick();
            match &press_entry {
                BotFavoriteTile::Bot(b) => on_select_bot(&b.bot_id),
                BotFavoriteTile::Room(r) => on_select_room(&r.room_id),
            }
        })
        .on_long_press(move |event: &PressEvent| {
            crate::motion::tick();
            match &long_press_entry {
                BotFavoriteTile::Bot(b) => {
                    if let Some(full) = bots.with_untracked(|items| {
                        items.iter().find(|i| i.bot_id == b.bot_id).cloned()
                    }) {
                        on_long_press_bot(&full, event.page_position.y.0);
                    }
                }
                BotFavoriteTile::Room(r) => {
                    if let Some(full) = rooms.with_untracked(|items| {
                        items.iter().find(|i| i.room_id == r.room_id).cloned()
                    }) {
                        on_long_press_room(&full, event.page_position.y.0);
                    }
                }
            }
        });

    if compact_strip {
        tile = tile.w(px(66.0)).flex_shrink_0();
    } else if !single_hero {
        tile = tile.w(px(84.0)).min_w(px(0.0));
    }

    let _ = entry_key;
    let mut tile = tile.child(avatar_frame).child(
        text(entry.name().to_owned())
            .max_w(px(if single_hero {
                180.0
            } else if compact_strip {
                58.0
            } else {
                72.0
            }))
            .truncate()
            .text_size(px(if single_hero {
                13.0
            } else if compact_strip {
                11.0
            } else {
                12.0
            }))
            .font_weight(if is_selected || single_hero {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(move || {
                if is_selected || single_hero {
                    theme::foreground()
                } else {
                    theme::sidebar_text_muted()
                }
            }),
    );
    if !compact_strip
        && let BotFavoriteTile::Bot(b) = entry
        && let Some(tag) = b.tag.as_deref().filter(|t| !t.trim().is_empty())
    {
        let fav_tag_id = format!("mobile-sidebar-favorite-bot-tag-{}", b.bot_id);
        tile = tile.child(render_inline_tag_pill(tag, !single_hero, Some(&fav_tag_id)));
    }
    tile.into_element()
}

fn full_sidebar_room_entry(
    row: ReadSignal<BotRoomSidebarRowView>,
    clock_ms: Signal<i64>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_room: Rc<dyn Fn(&str)>,
    on_long_press_room: BotRoomSidebarLongPressCallback,
) -> impl IntoElement {
    let room_id = row.with_untracked(|r| r.room_id.clone());
    let title_label = row.with_untracked(|r| r.title.clone());
    let press_id = room_id.clone();
    let row_test_id = format!("mobile-sidebar-full-room-{room_id}");
    let unread_test_id = format!("mobile-sidebar-room-unread-{room_id}");

    view()
        .test_id(&row_test_id)
        .role(AccessibilityRole::Button)
        .label(title_label)
        .focusable(true)
        .w_full()
        .min_h(px(56.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(14.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .bg(move || {
            if row.with(|r| r.active) {
                theme::sidebar_selected_bg()
            } else {
                transparent_black()
            }
        })
        .active(|style| style.opacity(0.72))
        .on_press(move || {
            crate::motion::tick();
            on_select_room(&press_id);
        })
        .on_long_press(move |event: &PressEvent| {
            crate::motion::tick();
            let snapshot = row.get_untracked();
            on_long_press_room(&snapshot, event.page_position.y.0);
        })
        .child(dynamic(move || {
            let members = row.with(|r| r.members.clone());
            let bg = if row.with(|r| r.active) {
                theme::sidebar_selected_bg()
            } else {
                theme::sidebar_bg()
            };
            render_bot_room_avatar(&render_avatar, &members, BOT_FULL_AVATAR_PX, bg)
        }))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    text(move || row.with(|r| r.title.clone()))
                                        .flex_shrink(1.0)
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(move || row.with(|r| format!("({})", r.members.len())))
                                        .flex_shrink_0()
                                        .text_size(px(theme::font_micro()))
                                        .text_color(theme::text_muted),
                                ),
                        )
                        .child(when(
                            move || row.with(|r| r.updated_at_ms > 0),
                            move || {
                                text(move || {
                                    let now = clock_ms.get();
                                    row.with(|r| format_short_relative_time(r.updated_at_ms, now))
                                })
                                .flex_shrink_0()
                                .text_size(px(theme::font_micro()))
                                .text_color(move || {
                                    if row.with(|r| r.is_running) {
                                        theme::primary()
                                    } else {
                                        theme::text_muted()
                                    }
                                })
                            },
                        )),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(move || {
                                row.with(|r| {
                                    if let Some(label) = &r.streaming_label {
                                        copy::fill(
                                            "{name} is replying…",
                                            "{name} 正在回复…",
                                            "{name} 正在回覆…",
                                            &[("name", label.clone())],
                                        )
                                    } else if !r.preview.trim().is_empty() {
                                        r.preview.clone()
                                    } else {
                                        copy::fill(
                                            "{count} Bots · {mode}",
                                            "{count} 位 Bot · {mode}",
                                            "{count} 位 Bot · {mode}",
                                            &[
                                                ("count", r.members.len().to_string()),
                                                ("mode", r.reply_mode.label().to_owned()),
                                            ],
                                        )
                                    }
                                })
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .text_color(move || {
                                if row.with(|r| r.streaming_label.is_some()) {
                                    theme::primary()
                                } else {
                                    theme::sidebar_text_muted()
                                }
                            }),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(when(
                                    move || row.with(|r| r.is_running),
                                    move || {
                                        view().size(px(7.0)).rounded_full().bg(theme::accent_green)
                                    },
                                ))
                                .child(when(move || row.with(|r| r.unread_count > 0), {
                                    let unread_test_id = unread_test_id.clone();
                                    move || {
                                        view()
                                            .test_id(&unread_test_id)
                                            .h(px(17.0))
                                            .min_w(px(17.0))
                                            .px(px(5.0))
                                            .rounded_full()
                                            .bg(theme::accent_green)
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                text(move || {
                                                    let c = row.with(|r| r.unread_count);
                                                    if c > 99 {
                                                        "99+".to_owned()
                                                    } else {
                                                        c.to_string()
                                                    }
                                                })
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::primary_foreground),
                                            )
                                    }
                                })),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn full_sidebar_bot_entry(
    row: ReadSignal<BotSidebarRowView>,
    clock_ms: Signal<i64>,
    query: Signal<String>,
    morph_spec: Option<BotMorphSpec>,
    expanded_bots: Signal<BTreeSet<String>>,
    on_set_bot_topics_expanded: BotTopicsExpandCallback,
    expanded_older_bots: Signal<HashSet<String>>,
    expanded_archived_bots: Signal<HashSet<String>>,
    render_avatar: Option<BotAvatarRenderer>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_select_topic: BotSelectTopicCallback,
    on_create_topic: BotCreateTopicCallback,
    on_long_press_topic: BotTopicLongPressCallback,
) -> impl IntoElement {
    let morph_anim = morph_spec.map(|spec| {
        let progress = animated_value(0.0);
        let _ = progress.spring(
            1.0,
            Spring::new(spec.response_ms).damping_ratio(BOT_MORPH_SPRING_DAMPING),
        );
        (progress, spec)
    });
    let topics_morph_progress = morph_anim.as_ref().map(|(progress, _)| *progress);
    let bot_id = row.with_untracked(|r| r.bot_id.clone());
    let avatar_id = bot_id.clone();
    let press_id = bot_id.clone();
    let create_id = bot_id.clone();
    let toggle_id = bot_id.clone();
    let older_toggle_id = bot_id.clone();
    let archived_toggle_id = bot_id.clone();
    let row_test_id = format!("mobile-sidebar-full-bot-{bot_id}");
    let tag_test_id = format!("mobile-sidebar-bot-tag-{bot_id}");
    let new_topic_test_id = format!("mobile-sidebar-bot-new-topic-{bot_id}");
    let topics_toggle_test_id = format!("mobile-sidebar-bot-topics-toggle-{bot_id}");
    let unread_test_id = format!("mobile-sidebar-bot-unread-{bot_id}");
    let row_label = row.with_untracked(|r| r.name.clone());

    let search_matches_topic = computed(move || {
        let needle = query.with(|q| q.trim().to_lowercase());
        if needle.is_empty() {
            return false;
        }
        row.with(|r| {
            r.topics
                .iter()
                .any(|topic| bot_topic_matches_needle(topic, &needle))
        })
    });
    let topics_expanded = computed(move || {
        expanded_bots.with(|exp| row.with(|r| is_full_bot_topics_expanded(r, exp)))
            || (row.with(|r| r.topics_supported) && search_matches_topic.get())
    });
    // Show the expand/collapse chevron uniformly on every Bot row by default
    // (mobile has no hover), and reveal the `+` create action only when selected.
    let show_fold_toggle = computed(move || row.with(|r| r.topics_supported));
    let collapsed_status = computed(move || {
        if topics_expanded.get() {
            CollapsedSubtopicStatus::None
        } else {
            row.with(|r| collapsed_subtopic_status(&r.topics))
        }
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(2.0))
        // Primary Desktop-style Bot row card
        .child(
            view()
                .w_full()
                .min_h(px(56.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(14.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .bg(move || {
                    if row.with(|r| r.active) {
                        theme::sidebar_selected_bg()
                    } else {
                        transparent_black()
                    }
                })
                .style_when(
                    move || row.with(|r| r.is_paused),
                    |style| style.opacity(0.62),
                )
                .child(
                    // Main tappable / long-pressable area: avatar + 2-line identity & status
                    view()
                        .test_id(&row_test_id)
                        .role(AccessibilityRole::Button)
                        .label(row_label)
                        .focusable(true)
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .active(|style| style.opacity(0.72))
                        .on_press(move || {
                            crate::motion::tick();
                            on_select_bot(&press_id);
                        })
                        .on_long_press(move |event: &PressEvent| {
                            crate::motion::tick();
                            let snapshot = row.get_untracked();
                            on_long_press_bot(&snapshot, event.page_position.y.0);
                        })
                        // Avatar slot: 40px live Bot avatar with FLIP flight from horizontal strip
                        .child({
                            let avatar_slot = view()
                                .relative()
                                .size(px(BOT_FULL_AVATAR_PX))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .child(dynamic(move || {
                                    let fallback_svg = row.with(|r| r.avatar_svg.clone());
                                    render_bot_avatar(
                                        &render_avatar,
                                        &avatar_id,
                                        fallback_svg.as_deref(),
                                        BOT_FULL_AVATAR_PX,
                                        false,
                                    )
                                }))
                                .child(when(
                                    move || {
                                        row.with(|r| r.needs_you_count > 0 || r.is_quota_limited)
                                    },
                                    move || {
                                        view()
                                            .absolute()
                                            .right(px(-1.0))
                                            .bottom(px(-1.0))
                                            .size(px(9.0))
                                            .rounded_full()
                                            .bg(theme::accent_yellow)
                                            .border(px(1.5))
                                            .border_color(theme::sidebar_bg)
                                            .pointer_events(PointerEvents::None)
                                    },
                                ));
                            if let Some((progress, spec)) = morph_anim.as_ref() {
                                let tx = progress.interpolate(&[0.0, 1.0], &[spec.dx, 0.0]);
                                let ty = progress.interpolate(&[0.0, 1.0], &[spec.dy, 0.0]);
                                let scale =
                                    progress.interpolate(&[0.0, 1.0], &[spec.start_scale, 1.0]);
                                avatar_slot
                                    .bind_translate_x(&tx)
                                    .bind_translate_y(&ty)
                                    .bind_scale(&scale)
                            } else {
                                avatar_slot
                            }
                        })
                        // Center 2-line column: Name + relative time, 5-tier summary + live dot + unread pill
                        .child({
                            let details_col = view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(5.0))
                                                .child(
                                                    text(move || row.with(|r| r.name.clone()))
                                                        .flex_shrink(1.0)
                                                        .min_w(px(0.0))
                                                        .truncate()
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::foreground),
                                                )
                                                .child(dynamic({
                                                    let tag_test_id = tag_test_id.clone();
                                                    move || match row.with(|r| r.tag.clone()) {
                                                        Some(tag) if !tag.trim().is_empty() => {
                                                            render_inline_tag_pill(
                                                                &tag,
                                                                true,
                                                                Some(&tag_test_id),
                                                            )
                                                        }
                                                        _ => view().into_element(),
                                                    }
                                                })),
                                        )
                                        .child(when(
                                            move || row.with(|r| r.activity_ts_ms > 0),
                                            move || {
                                                text(move || {
                                                    let now = clock_ms.get();
                                                    row.with(|r| {
                                                        format_short_relative_time(
                                                            r.activity_ts_ms,
                                                            now,
                                                        )
                                                    })
                                                })
                                                .flex_shrink_0()
                                                .text_size(px(theme::font_micro()))
                                                .text_color(move || {
                                                    if row.with(|r| {
                                                        r.is_running || r.active_workers > 0
                                                    }) {
                                                        theme::primary()
                                                    } else {
                                                        theme::text_muted()
                                                    }
                                                })
                                            },
                                        )),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(when(
                                                    move || row.with(|r| r.is_paused),
                                                    move || {
                                                        svg(icon!("pause"))
                                                            .size(px(11.0))
                                                            .flex_shrink_0()
                                                            .text_color(theme::text_muted)
                                                    },
                                                ))
                                                .child(
                                                    text(move || {
                                                        row.with(|r| {
                                                            if !r.second_line.trim().is_empty() {
                                                                r.second_line.clone()
                                                            } else if !r
                                                                .expression_label
                                                                .trim()
                                                                .is_empty()
                                                            {
                                                                r.expression_label.clone()
                                                            } else {
                                                                copy::text(
                                                                    "Ready to chat",
                                                                    "随时可以对话",
                                                                    "隨時可以對話",
                                                                )
                                                                .to_owned()
                                                            }
                                                        })
                                                    })
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .style_when(
                                                        move || {
                                                            row.with(|r| {
                                                                r.second_line_tone
                                                                    != BotSecondLineTone::Muted
                                                            })
                                                        },
                                                        |style| {
                                                            style.font_weight(FontWeight::MEDIUM)
                                                        },
                                                    )
                                                    .text_color(move || {
                                                        row.with(|r| match r.second_line_tone {
                                                            BotSecondLineTone::Warning => {
                                                                theme::accent_yellow()
                                                            }
                                                            BotSecondLineTone::Accent => {
                                                                theme::primary()
                                                            }
                                                            BotSecondLineTone::Muted => {
                                                                theme::sidebar_text_muted()
                                                            }
                                                        })
                                                    }),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .flex_shrink_0()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(5.0))
                                                // Trailing working dot (keeps avatar badge strictly for attention)
                                                .child(when(
                                                    move || {
                                                        row.with(|r| {
                                                            !r.is_paused
                                                                && (r.is_running
                                                                    || r.active_workers > 0)
                                                        })
                                                    },
                                                    move || {
                                                        view()
                                                            .size(px(7.0))
                                                            .rounded_full()
                                                            .bg(theme::accent_green)
                                                    },
                                                ))
                                                // Trailing green unread count badge
                                                .child(when(
                                                    move || row.with(|r| r.unread_count > 0),
                                                    {
                                                        let unread_test_id = unread_test_id.clone();
                                                        move || {
                                                            view()
                                                                .test_id(&unread_test_id)
                                                                .h(px(17.0))
                                                                .min_w(px(17.0))
                                                                .px(px(5.0))
                                                                .rounded_full()
                                                                .bg(theme::accent_green)
                                                                .items_center()
                                                                .justify_center()
                                                                .child(
                                                                    text(move || {
                                                                        let count = row.with(|r| {
                                                                            r.unread_count
                                                                        });
                                                                        if count > 99 {
                                                                            "99+".to_owned()
                                                                        } else {
                                                                            count.to_string()
                                                                        }
                                                                    })
                                                                    .text_size(px(10.0))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(
                                                                        theme::primary_foreground,
                                                                    ),
                                                                )
                                                        }
                                                    },
                                                )),
                                        ),
                                );
                            if let Some((progress, _)) = morph_anim.as_ref() {
                                let details_opacity =
                                    progress.interpolate(&[0.0, 0.25, 1.0], &[0.0, 0.0, 1.0]);
                                let details_x = progress.interpolate(&[0.0, 1.0], &[16.0, 0.0]);
                                details_col
                                    .bind_opacity(&details_opacity)
                                    .bind_translate_x(&details_x)
                            } else {
                                details_col
                            }
                        }),
                )
                // Right action cluster: quick `+` new topic + fold chevron
                .child({
                    let actions_cluster = view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(when(
                            move || {
                                row.with(|r| {
                                    r.topics_supported
                                        && r.active
                                        && r.bot_kind != BotSidebarBotKind::CloudAssistant
                                })
                            },
                            {
                                let on_create_topic = on_create_topic.clone();
                                let on_set_expanded = on_set_bot_topics_expanded.clone();
                                let create_id = create_id.clone();
                                let new_topic_test_id = new_topic_test_id.clone();
                                move || {
                                    let on_create_topic = on_create_topic.clone();
                                    let on_set_expanded = on_set_expanded.clone();
                                    let create_id = create_id.clone();
                                    button()
                                        .test_id(&new_topic_test_id)
                                        .accessibility_label(copy::text(
                                            "New topic",
                                            "新建旁聊",
                                            "新增旁聊",
                                        ))
                                        .size(px(30.0))
                                        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.bg(theme::row_pressed_bg()))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            on_set_expanded(&create_id, true);
                                            on_create_topic(&create_id, None);
                                        })
                                        .child(
                                            svg(icon!("plus"))
                                                .size(px(14.0))
                                                .text_color(theme::sidebar_text_muted),
                                        )
                                }
                            },
                        ))
                        .child(when(move || show_fold_toggle.get(), {
                            let toggle_id = toggle_id.clone();
                            let on_set_expanded = on_set_bot_topics_expanded.clone();
                            let topics_toggle_test_id = topics_toggle_test_id.clone();
                            move || {
                                let toggle_id = toggle_id.clone();
                                let on_set_expanded = on_set_expanded.clone();
                                button()
                                    .test_id(&topics_toggle_test_id)
                                    .accessibility_label(copy::text(
                                        "Toggle Bot topics",
                                        "展开或收起 Bot 话题",
                                        "展開或收起 Bot 話題",
                                    ))
                                    .h(px(30.0))
                                    .min_w(px(28.0))
                                    .px(px(4.0))
                                    .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(3.0))
                                    .active(|style| style.bg(theme::row_pressed_bg()))
                                    .on_press(move || {
                                        crate::motion::tick();
                                        let currently_open = expanded_bots
                                            .with_untracked(|s| s.contains(&toggle_id));
                                        on_set_expanded(&toggle_id, !currently_open);
                                    })
                                    .child(when(
                                        move || {
                                            collapsed_status.get() != CollapsedSubtopicStatus::None
                                        },
                                        move || {
                                            view().size(px(6.0)).rounded_full().bg(move || {
                                                match collapsed_status.get() {
                                                    CollapsedSubtopicStatus::NeedsYou => {
                                                        theme::accent_yellow()
                                                    }
                                                    CollapsedSubtopicStatus::Running => {
                                                        theme::accent_green()
                                                    }
                                                    CollapsedSubtopicStatus::None => {
                                                        transparent_black()
                                                    }
                                                }
                                            })
                                        },
                                    ))
                                    .child(dynamic(move || {
                                        svg(if topics_expanded.get() {
                                            icon!("chevron-down")
                                        } else {
                                            icon!("chevron-right")
                                        })
                                        .size(px(14.0))
                                        .text_color(theme::sidebar_text_muted)
                                    }))
                            }
                        }));
                    if let Some((progress, _)) = morph_anim.as_ref() {
                        let actions_opacity =
                            progress.interpolate(&[0.0, 0.35, 1.0], &[0.0, 0.0, 1.0]);
                        actions_cluster.bind_opacity(&actions_opacity)
                    } else {
                        actions_cluster
                    }
                }),
        )
        // Indented Desktop-style topic sub-tree when expanded
        .child(when(
            move || topics_expanded.get() && row.with(|r| !r.topics.is_empty()),
            move || {
                let on_select_topic = on_select_topic.clone();
                let on_long_press_topic = on_long_press_topic.clone();
                let older_toggle_id = older_toggle_id.clone();
                let archived_toggle_id = archived_toggle_id.clone();
                let partitioned = computed(move || {
                    let now = clock_ms.get();
                    let needle = query.with(|q| q.trim().to_lowercase());
                    row.with(|r| {
                        let (active, archived) = partition_direct_topics(&r.topics);
                        if !needle.is_empty() {
                            let matched: Vec<BotDirectTopicView> = active
                                .iter()
                                .chain(archived.iter())
                                .filter(|topic| bot_topic_matches_needle(topic, &needle))
                                .cloned()
                                .collect();
                            if !matched.is_empty() {
                                return (None, matched, Vec::new(), Vec::new());
                            }
                        }
                        let mut main = None;
                        let mut side = Vec::new();
                        for topic in active {
                            if topic.is_home && main.is_none() {
                                main = Some(topic);
                            } else {
                                side.push(topic);
                            }
                        }
                        let (recent_side, older_side) = split_recent_and_older_topics(&side, now);
                        (main, recent_side, older_side, archived)
                    })
                });
                let older_check_id = older_toggle_id.clone();
                let older_is_open =
                    computed(move || expanded_older_bots.with(|set| set.contains(&older_check_id)));
                let archived_check_id = archived_toggle_id.clone();
                let archived_is_open = computed(move || {
                    expanded_archived_bots.with(|set| set.contains(&archived_check_id))
                });

                let topics_tree = view()
                    .w_full()
                    .pl(px(22.0))
                    .pr(px(4.0))
                    .pb(px(4.0))
                    .flex_col()
                    .gap(px(2.0))
                    // Main chat + recent active side topics
                    .child(each(
                        move || {
                            partitioned.with(|(main, recent, _, _)| {
                                let mut list = Vec::with_capacity(recent.len() + 1);
                                if let Some(home) = main.clone() {
                                    list.push(home);
                                }
                                list.extend(recent.iter().cloned());
                                list
                            })
                        },
                        |topic| topic.session_id.clone(),
                        {
                            let on_select_topic = on_select_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            move |topic, _| {
                                full_sidebar_topic_row(
                                    topic,
                                    clock_ms,
                                    on_select_topic.clone(),
                                    on_long_press_topic.clone(),
                                )
                            }
                        },
                    ))
                    // Folded older (>24h inactive) subtopics
                    .child(when(
                        move || partitioned.with(|(_, _, older, _)| !older.is_empty()),
                        {
                            let on_select_topic = on_select_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            let older_toggle_id = older_toggle_id.clone();
                            move || {
                                let on_select_topic = on_select_topic.clone();
                                let on_long_press_topic = on_long_press_topic.clone();
                                let older_toggle_id = older_toggle_id.clone();
                                view()
                                    .w_full()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(when(
                                        move || older_is_open.get(),
                                        move || {
                                            let on_select_topic = on_select_topic.clone();
                                            let on_long_press_topic = on_long_press_topic.clone();
                                            view().w_full().flex_col().gap(px(2.0)).child(each(
                                                move || {
                                                    partitioned
                                                        .with(|(_, _, older, _)| older.clone())
                                                },
                                                |topic| topic.session_id.clone(),
                                                move |topic, _| {
                                                    full_sidebar_topic_row(
                                                        topic,
                                                        clock_ms,
                                                        on_select_topic.clone(),
                                                        on_long_press_topic.clone(),
                                                    )
                                                },
                                            ))
                                        },
                                    ))
                                    .child(
                                        button()
                                            .w_full()
                                            .h(px(30.0))
                                            .px(px(theme::SIDEBAR_ROW_INSET))
                                            .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                crate::motion::tick();
                                                expanded_older_bots.update(|set| {
                                                    if !set.remove(&older_toggle_id) {
                                                        set.insert(older_toggle_id.clone());
                                                    }
                                                });
                                            })
                                            .child(dynamic(move || {
                                                svg(if older_is_open.get() {
                                                    icon!("chevron-up")
                                                } else {
                                                    icon!("chevron-down")
                                                })
                                                .size(px(12.0))
                                                .text_color(theme::text_muted)
                                            }))
                                            .child(
                                                text(move || {
                                                    let count = partitioned
                                                        .with(|(_, _, older, _)| older.len());
                                                    if older_is_open.get() {
                                                        copy::text(
                                                            "Hide earlier topics",
                                                            "收起更早的话题",
                                                            "收起更早的話題",
                                                        )
                                                        .to_owned()
                                                    } else {
                                                        copy::fill(
                                                            "Show {count} earlier topics",
                                                            "展开更早的 {count} 个话题",
                                                            "展開更早的 {count} 個話題",
                                                            &[("count", count.to_string())],
                                                        )
                                                    }
                                                })
                                                .truncate()
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_muted),
                                            ),
                                    )
                            }
                        },
                    ))
                    // Folded archived subtopics
                    .child(when(
                        move || partitioned.with(|(_, _, _, archived)| !archived.is_empty()),
                        {
                            let on_select_topic = on_select_topic.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            let archived_toggle_id = archived_toggle_id.clone();
                            move || {
                                let on_select_topic = on_select_topic.clone();
                                let on_long_press_topic = on_long_press_topic.clone();
                                let archived_toggle_id = archived_toggle_id.clone();
                                view()
                                    .w_full()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        button()
                                            .w_full()
                                            .h(px(30.0))
                                            .px(px(theme::SIDEBAR_ROW_INSET))
                                            .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                crate::motion::tick();
                                                expanded_archived_bots.update(|set| {
                                                    if !set.remove(&archived_toggle_id) {
                                                        set.insert(archived_toggle_id.clone());
                                                    }
                                                });
                                            })
                                            .child(dynamic(move || {
                                                svg(if archived_is_open.get() {
                                                    icon!("chevron-up")
                                                } else {
                                                    icon!("chevron-down")
                                                })
                                                .size(px(12.0))
                                                .text_color(theme::text_muted)
                                            }))
                                            .child(
                                                text(move || {
                                                    let count = partitioned
                                                        .with(|(_, _, _, archived)| archived.len());
                                                    copy::fill(
                                                        "Archived ({count})",
                                                        "已归档 ({count})",
                                                        "已封存 ({count})",
                                                        &[("count", count.to_string())],
                                                    )
                                                })
                                                .truncate()
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_muted),
                                            ),
                                    )
                                    .child(when(
                                        move || archived_is_open.get(),
                                        move || {
                                            let on_select_topic = on_select_topic.clone();
                                            let on_long_press_topic = on_long_press_topic.clone();
                                            view().w_full().flex_col().gap(px(2.0)).child(each(
                                                move || {
                                                    partitioned.with(|(_, _, _, archived)| {
                                                        archived.clone()
                                                    })
                                                },
                                                |topic| topic.session_id.clone(),
                                                move |topic, _| {
                                                    full_sidebar_topic_row(
                                                        topic,
                                                        clock_ms,
                                                        on_select_topic.clone(),
                                                        on_long_press_topic.clone(),
                                                    )
                                                },
                                            ))
                                        },
                                    ))
                            }
                        },
                    ));
                if let Some(progress) = topics_morph_progress.as_ref() {
                    let topics_opacity = progress.interpolate(&[0.0, 0.35, 1.0], &[0.0, 0.0, 1.0]);
                    let topics_y = progress.interpolate(&[0.0, 1.0], &[-10.0, 0.0]);
                    topics_tree
                        .bind_opacity(&topics_opacity)
                        .bind_translate_y(&topics_y)
                } else {
                    topics_tree
                }
            },
        ))
}

fn full_sidebar_topic_row(
    topic: ReadSignal<BotDirectTopicView>,
    clock_ms: Signal<i64>,
    on_select_topic: BotSelectTopicCallback,
    on_long_press_topic: BotTopicLongPressCallback,
) -> impl IntoElement {
    let topic_bot_id = topic.with_untracked(|t| t.bot_id.clone());
    let topic_session_id = topic.with_untracked(|t| t.session_id.clone());
    let is_home = topic.with_untracked(|t| t.is_home);
    let topic_label = topic.with_untracked(bot_topic_display_title);
    let row_test_id = format!("mobile-sidebar-bot-topic-{topic_session_id}");

    view()
        .test_id(&row_test_id)
        .role(AccessibilityRole::Button)
        .label(topic_label)
        .focusable(true)
        .w_full()
        .min_h(px(36.0))
        .px(px(theme::SIDEBAR_ROW_INSET))
        .py(px(6.0))
        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .bg(move || {
            if topic.with(|t| t.is_active) {
                theme::sidebar_selected_bg()
            } else {
                transparent_black()
            }
        })
        .style_when(
            move || topic.with(|t| t.is_archived),
            |style| style.opacity(0.62),
        )
        .active(|style| style.bg(theme::row_pressed_bg()))
        .on_press(move || {
            crate::motion::tick();
            on_select_topic(&topic_bot_id, &topic_session_id);
        })
        .on_long_press(move |event: &PressEvent| {
            crate::motion::tick();
            let snapshot = topic.get_untracked();
            on_long_press_topic(&snapshot, event.page_position.y.0);
        })
        .child(
            svg(if is_home {
                icon!("message-square")
            } else {
                icon!("hash")
            })
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(move || {
                if topic.with(|t| t.is_active) {
                    theme::foreground()
                } else {
                    theme::sidebar_text_muted()
                }
            }),
        )
        .child(
            text(move || topic.with(bot_topic_display_title))
                .truncate()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .style_when(
                    move || topic.with(|t| t.is_active),
                    |style| style.font_weight(FontWeight::SEMIBOLD),
                )
                .text_color(move || {
                    if topic.with(|t| t.is_active) {
                        theme::foreground()
                    } else {
                        theme::sidebar_text_secondary()
                    }
                }),
        )
        .child(
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(when(
                    move || topic.with(|t| !t.is_home && t.updated_at_ms > 0),
                    move || {
                        text(move || {
                            let now = clock_ms.get();
                            topic.with(|t| format_short_relative_time(t.updated_at_ms, now))
                        })
                        .text_size(px(theme::font_micro()))
                        .text_color(theme::text_muted)
                    },
                ))
                .child(when(
                    move || topic.with(|t| t.unread_count > 0),
                    move || {
                        view()
                            .h(px(16.0))
                            .min_w(px(16.0))
                            .px(px(4.0))
                            .rounded_full()
                            .bg(theme::accent_green)
                            .items_center()
                            .justify_center()
                            .child(
                                text(move || {
                                    let count = topic.with(|t| t.unread_count);
                                    if count > 99 {
                                        "99+".to_owned()
                                    } else {
                                        count.to_string()
                                    }
                                })
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::primary_foreground),
                            )
                    },
                ))
                .child(when(
                    move || topic.with(|t| t.pending_attention_count > 0 || t.is_running),
                    move || {
                        view().size(px(7.0)).rounded_full().bg(move || {
                            if topic.with(|t| t.pending_attention_count > 0) {
                                theme::accent_yellow()
                            } else {
                                theme::accent_green()
                            }
                        })
                    },
                )),
        )
}

/// Corner radius for standalone Bot chat IM bubbles, matching Desktop `bot-ui`.
const BOT_BUBBLE_RADIUS: f32 = 19.0;
/// Maximum horizontal share of the transcript row for right-aligned user bubbles.
const BOT_USER_BUBBLE_MAX_WIDTH: f32 = 0.86;
/// Maximum horizontal share of the transcript row for left-aligned Bot replies:
/// wide enough for comfortable Markdown/code reading on phones while preserving
/// a subtle right-side gap that keeps the left-aligned IM bubble silhouette.
const BOT_AGENT_BUBBLE_MAX_WIDTH: f32 = 0.96;
/// Subtle inner corner radius when adjacent bubbles share the same sender.
const BOT_BUBBLE_GROUPED_RADIUS: f32 = 7.0;
/// Tail corner radius on the trailing edge of a bubble group.
const BOT_BUBBLE_TAIL_RADIUS: f32 = 5.0;
/// Reaction pill size & overlap for Bot user bubbles.
const BOT_REACTION_SIZE: f32 = 22.0;
const BOT_REACTION_HANG: f32 = 6.0;

/// Conversational user bubble for direct Bot chat: right-aligned IM bubble with
/// grouped corners, borderless reaction pill, attachments, and no permanent
/// Copy/Share/Edit action bar cluttering the stream.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bot_user_bubble(
    body: Memo<String>,
    attachments: Memo<Vec<crate::screens::session::AttachmentItem>>,
    reaction: Memo<Option<SharedString>>,
    delivery: Memo<Option<crate::screens::session::MessageDelivery>>,
    same_as_prev: Memo<bool>,
    same_as_next: Memo<bool>,
    on_open_attachment: crate::screens::session::OpenAttachment,
    query: Signal<String>,
    active: Memo<bool>,
    known_entities: Memo<Vec<crate::ui::inline_token::KnownInlineEntity>>,
    on_activate_inline_token: crate::ui::inline_token::InlineTokenAction,
) -> impl IntoElement {
    let has_edge_marks =
        computed(move || reaction.with(Option::is_some) || delivery.with(Option::is_some));
    let show_text_bubble = computed(move || {
        !body.with(|text| text.trim().is_empty())
            || attachments.with(Vec::is_empty)
            || has_edge_marks.get()
    });
    view()
        .w_full()
        .flex_col()
        .items_end()
        .gap(px(theme::SPACING_XS))
        .pt(move || {
            if same_as_prev.get() {
                px(3.0)
            } else {
                px(14.0)
            }
        })
        .pb(move || {
            if has_edge_marks.get()
                && !attachments.with(|items| crate::screens::session::has_chip_attachments(items))
            {
                px(BOT_REACTION_HANG + 2.0)
            } else {
                px(0.0)
            }
        })
        .child(when(
            move || {
                attachments.with(|items| crate::screens::session::has_thumbnail_attachments(items))
            },
            {
                let on_open_attachment = on_open_attachment.clone();
                move || {
                    crate::screens::session::message_image_thumbnails(
                        attachments,
                        on_open_attachment.clone(),
                    )
                }
            },
        ))
        .child(when(move || show_text_bubble.get(), {
            let on_activate_inline_token = on_activate_inline_token.clone();
            move || {
                view()
                    .max_w(relative(BOT_USER_BUBBLE_MAX_WIDTH))
                    .relative()
                    .mb(move || {
                        if has_edge_marks.get()
                            && attachments
                                .with(|items| crate::screens::session::has_chip_attachments(items))
                        {
                            px(BOT_REACTION_HANG)
                        } else {
                            px(0.0)
                        }
                    })
                    .child(
                        view()
                            .rounded(px(BOT_BUBBLE_RADIUS))
                            .style_when(
                                move || same_as_prev.get(),
                                |style| style.rounded_tr(px(BOT_BUBBLE_GROUPED_RADIUS)),
                            )
                            .style_when(
                                move || same_as_next.get(),
                                |style| style.rounded_br(px(BOT_BUBBLE_GROUPED_RADIUS)),
                            )
                            .style_when(
                                move || !same_as_next.get(),
                                |style| style.rounded_br(px(BOT_BUBBLE_TAIL_RADIUS)),
                            )
                            .bg(theme::bubble)
                            .px(px(surface::ROW_INSET))
                            .py(px(10.0))
                            .child(crate::screens::session::find::marked_user_message_view(
                                body,
                                query,
                                active,
                                known_entities,
                                on_activate_inline_token.clone(),
                            )),
                    )
                    .child(when(
                        move || has_edge_marks.get(),
                        move || {
                            view()
                                .absolute()
                                .bottom(px(-BOT_REACTION_HANG))
                                .right(px(theme::SPACING_XS))
                                .h(px(BOT_REACTION_SIZE))
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .px(px(theme::SPACING_SM))
                                .rounded_full()
                                .bg(theme::block_surface)
                                .shadow(theme::floating_pane_shadow())
                                .child(when(
                                    move || reaction.with(Option::is_some),
                                    move || {
                                        text(move || {
                                            reaction
                                                .with(|reaction| reaction.clone())
                                                .unwrap_or_default()
                                        })
                                        .text_size(px(theme::font_caption()))
                                    },
                                ))
                                .child(when(
                                    move || delivery.with(Option::is_some),
                                    move || {
                                        if delivery.get()
                                            == Some(
                                                crate::screens::session::MessageDelivery::Resend,
                                            )
                                        {
                                            svg(icon!("rotate-ccw"))
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme::accent_yellow())
                                        } else {
                                            svg(icon!("corner-down-right"))
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme::accent_success())
                                        }
                                    },
                                ))
                        },
                    ))
            }
        }))
        .child(when(
            move || attachments.with(|items| crate::screens::session::has_chip_attachments(items)),
            move || {
                crate::screens::session::message_attachments(
                    attachments,
                    on_open_attachment.clone(),
                )
            },
        ))
}

/// Conversational Bot reply bubble for direct Bot chat: left-aligned IM bubble
/// with grouped corners so `[[NEXT]]` bursts read as natural consecutive messages.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bot_agent_bubble(
    row_id: Memo<String>,
    body: Memo<String>,
    streaming: Memo<bool>,
    same_as_prev: Memo<bool>,
    same_as_next: Memo<bool>,
    query: Signal<String>,
    active: Memo<bool>,
    known_entities: Memo<Vec<crate::ui::inline_token::KnownInlineEntity>>,
    on_activate_inline_token: crate::ui::inline_token::InlineTokenAction,
) -> impl IntoElement {
    let images = computed(move || crate::screens::session::markdown_images(&body.get()));
    let paced_body = crate::motion::paced_streaming_body(row_id, body, streaming);
    view()
        .w_full()
        .flex_col()
        .items_start()
        .gap(px(theme::SPACING_XS))
        .pt(move || {
            if same_as_prev.get() {
                px(3.0)
            } else {
                px(14.0)
            }
        })
        .child(
            view()
                .max_w(relative(BOT_AGENT_BUBBLE_MAX_WIDTH))
                .rounded(px(BOT_BUBBLE_RADIUS))
                .style_when(
                    move || same_as_prev.get(),
                    |style| style.rounded_tl(px(BOT_BUBBLE_GROUPED_RADIUS)),
                )
                .style_when(
                    move || same_as_next.get(),
                    |style| style.rounded_bl(px(BOT_BUBBLE_GROUPED_RADIUS)),
                )
                .style_when(
                    move || !same_as_next.get(),
                    |style| style.rounded_bl(px(BOT_BUBBLE_TAIL_RADIUS)),
                )
                .bg(theme::block_surface)
                .px(px(14.0))
                .py(px(10.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    crate::screens::session::find::marked_markdown_view_with_tokens(
                        paced_body,
                        query,
                        active,
                        streaming,
                        known_entities,
                        on_activate_inline_token,
                        |view| {
                            view.w_full()
                                .min_w(px(0.0))
                                .selectable(true)
                                .text_size(px(theme::font_body()))
                                .line_height(theme::line_height_for(theme::font_body()))
                                .text_color(theme::foreground)
                        },
                    ),
                )
                .child(when(
                    move || images.with(|images| !images.is_empty()),
                    move || {
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(theme::SPACING_SM))
                            .child(each(
                                move || images.get(),
                                |source| source.clone(),
                                move |source, _| {
                                    image(move || ImageSrc::from(source.get_untracked()))
                                        .w_full()
                                        .max_h(px(280.0))
                                        .rounded(px(theme::RADIUS_CHIP))
                                        .object_fit(nsh_core::ResizeMode::Contain)
                                },
                            ))
                    },
                )),
        )
}

/// Compact left-aligned Bot typing / working bubble with three pulsing dots and
/// an optional short humanized status caption.
pub(crate) fn bot_typing_bubble(body: Memo<String>, same_as_prev: Memo<bool>) -> impl IntoElement {
    view()
        .test_id("bot-typing-bubble")
        .w_full()
        .flex_col()
        .items_start()
        .pt(move || {
            if same_as_prev.get() {
                px(3.0)
            } else {
                px(14.0)
            }
        })
        .pb(px(theme::SPACING_SM))
        .child(
            view()
                .max_w(relative(BOT_AGENT_BUBBLE_MAX_WIDTH))
                .rounded(px(BOT_BUBBLE_RADIUS))
                .style_when(
                    move || same_as_prev.get(),
                    |style| style.rounded_tl(px(BOT_BUBBLE_GROUPED_RADIUS)),
                )
                .rounded_bl(px(BOT_BUBBLE_TAIL_RADIUS))
                .bg(theme::block_surface)
                .px(px(14.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(crate::ui::activity::typing_dots(theme::text_muted))
                .child(when(
                    move || !body.with(|text| text.trim().is_empty()),
                    move || {
                        text(move || body.get())
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_muted)
                    },
                )),
        )
}

/// Compact centered system event pill rendered for structured Bot timeline notices.
pub(crate) fn bot_event_pill(
    body: Memo<String>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    view()
        .w_full()
        .py(px(6.0))
        .items_center()
        .justify_center()
        .child(
            view()
                .max_w(relative(0.88))
                .rounded_full()
                .bg(theme::fill)
                .px(px(theme::SPACING_MD))
                .py(px(5.0))
                .child(crate::screens::session::find::marked_line(
                    body,
                    query,
                    active,
                    |line| {
                        line.text_center()
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_muted)
                    },
                )),
        )
}

/// Active Linked (remote peer) Bot direct-chat header metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerDirectChatActiveView {
    pub row_bot_id: String,
    pub instance_id: String,
    pub peer_name: String,
    pub remote_bot_id: String,
    pub remote_bot_name: String,
    pub description: String,
    pub avatar_svg: Option<String>,
    pub online: bool,
    pub is_paused: bool,
}

/// One persisted or optimistic turn in a mobile direct chat with a linked remote Bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerDirectChatTurnView {
    pub id: String,
    pub prompt_text: String,
    pub reply_text: Option<String>,
    pub error_text: Option<String>,
    pub status_label: Option<String>,
    pub pending: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Callback invoked to send a direct message to a linked remote Bot (`instance_id, remote_bot_id, text`).
pub type PeerDirectSendCallback = Rc<dyn Fn(&str, &str, &str)>;
/// Callback invoked to refresh or clear direct chat history (`instance_id, remote_bot_id`).
pub type PeerDirectTargetCallback = Rc<dyn Fn(&str, &str)>;

/// Reactive state and actions backing the mobile Linked Bot direct chat screen.
#[derive(Clone)]
pub struct PeerDirectChatHost {
    pub active_peer: Signal<Option<PeerDirectChatActiveView>>,
    pub turns: Signal<Vec<PeerDirectChatTurnView>>,
    pub loading: Signal<bool>,
    pub sending: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_send: PeerDirectSendCallback,
    pub on_refresh: PeerDirectTargetCallback,
    pub on_clear: PeerDirectTargetCallback,
    pub on_close: Rc<dyn Fn()>,
}

impl PeerDirectChatHost {
    /// Inert placeholder host used in headless tests or before Bot state connects.
    pub fn inert() -> Self {
        Self {
            active_peer: signal(None),
            turns: signal(Vec::new()),
            loading: signal(false),
            sending: signal(false),
            error: signal(None),
            render_avatar: None,
            on_send: Rc::new(|_, _, _| {}),
            on_refresh: Rc::new(|_, _| {}),
            on_clear: Rc::new(|_, _| {}),
            on_close: Rc::new(|| {}),
        }
    }
}

fn confirm_clear_peer_direct_chat(bot_name: String, run: impl FnOnce() + 'static) {
    Owner::detached().run(move || {
        spawn(async move {
            let answer = nsh_base::alert_dialog()
                .title(copy::text(
                    "Clear direct chat?",
                    "清空直连对话？",
                    "清空直連對話？",
                ))
                .description(copy::fill(
                    "Clear local direct chat history with “{name}”?",
                    "清空与「{name}」的本地直连对话记录？",
                    "清空與「{name}」的本地直連對話紀錄？",
                    &[("name", bot_name)],
                ))
                .cancel("cancel", copy::text("Cancel", "取消", "取消"))
                .destructive("clear", copy::text("Clear", "清空", "清空"))
                .show()
                .await;
            if matches!(answer, Ok(answer) if answer.action.as_deref() == Some("clear")) {
                run();
            }
        });
    });
}

/// Mobile direct chat page for a Linked (remote peer) Bot.
pub fn peer_direct_chat_page(
    host: PeerDirectChatHost,
    on_open_sessions: Rc<dyn Fn()>,
) -> impl IntoElement {
    let active_peer = host.active_peer;
    let turns = host.turns;
    let loading = host.loading;
    let sending = host.sending;
    let error = host.error;
    let render_avatar = host.render_avatar.clone();
    let draft: Signal<String> = signal(String::new());
    let scroll_ref = element_ref();
    let at_bottom = signal(true);
    let clock_ms = signal(current_unix_ms());

    spawn(async move {
        loop {
            nsh_core::element::timer(std::time::Duration::from_secs(30)).await;
            clock_ms.set(current_unix_ms());
        }
    });

    effect(move || {
        let count = turns.with(Vec::len);
        let busy = sending.get();
        if (count > 0 || busy) && at_bottom.get_untracked() {
            spawn(async move {
                nsh_core::element::timer(std::time::Duration::from_millis(16)).await;
                scroll_ref.scroll_to_end(!crate::motion::reduce_motion());
            });
        }
    });

    effect(move || {
        let _key = active_peer.with(|p| p.as_ref().map(|v| v.row_bot_id.clone()));
        at_bottom.set(true);
        spawn(async move {
            nsh_core::element::timer(std::time::Duration::from_millis(32)).await;
            scroll_ref.scroll_to_end(false);
        });
    });

    let can_send = computed(move || {
        active_peer.with(|p| p.as_ref().is_some_and(|v| v.online && !v.is_paused))
            && draft.with(|d| !d.trim().is_empty())
            && !sending.get()
    });

    let on_send_msg = host.on_send.clone();
    let on_refresh = host.on_refresh.clone();
    let on_clear = host.on_clear.clone();
    {
        let on_send_hotkey = on_send_msg.clone();
        on_key_with(
            "mod+enter",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                if !can_send.get_untracked() {
                    return;
                }
                let body = draft.get_untracked();
                let trimmed = body.trim();
                if trimmed.is_empty() {
                    return;
                }
                let Some((iid, rbid)) = active_peer.with_untracked(|p| {
                    p.as_ref()
                        .map(|v| (v.instance_id.clone(), v.remote_bot_id.clone()))
                }) else {
                    return;
                };
                crate::motion::tick();
                draft.set(String::new());
                at_bottom.set(true);
                on_send_hotkey(&iid, &rbid, trimmed);
            },
        );
    }

    view()
        .test_id("mobile-peer-direct-chat-page")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .relative()
        .flex_col()
        .bg(theme::block_page_adaptive())
        .px_safe_area()
        .pb_keyboard()
        // 1. Floating top header
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .pt_safe_area()
                .z_index(2)
                .child(
                    view()
                        .w_full()
                        .h(px(theme::HEADER_HEIGHT + 4.0))
                        .px(px(theme::SPACING_MD))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            surface::round_button(
                                icon!("menu"),
                                copy::text("Sessions", "会话", "工作階段"),
                                move || {
                                    dismiss_keyboard();
                                    on_open_sessions();
                                },
                            )
                            .bg(theme::header_pane)
                            .shadow(theme::floating_pane_shadow()),
                        )
                        .child({
                            let render_avatar_hdr = render_avatar.clone();
                            view()
                                .test_id("mobile-peer-direct-header-title")
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .child(dynamic(move || {
                                    let Some(peer) = active_peer.get() else {
                                        return view().into_element();
                                    };
                                    render_bot_avatar(
                                        &render_avatar_hdr,
                                        &peer.row_bot_id,
                                        peer.avatar_svg.as_deref(),
                                        28.0,
                                        false,
                                    )
                                }))
                                .child(
                                    view()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .items_start()
                                        .child(
                                            text(move || {
                                                active_peer.with(|p| {
                                                    p.as_ref()
                                                        .map(|v| v.remote_bot_name.clone())
                                                        .unwrap_or_default()
                                                })
                                            })
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::foreground),
                                        )
                                        .child(
                                            text(move || {
                                                active_peer.with(|p| {
                                                    let Some(v) = p.as_ref() else {
                                                        return String::new();
                                                    };
                                                    let status = if !v.online {
                                                        copy::text("Offline", "离线", "離線")
                                                    } else if v.is_paused {
                                                        copy::text("Paused", "已暂停", "已暫停")
                                                    } else {
                                                        copy::text("Online", "在线", "在線")
                                                    };
                                                    format!("{} · {status}", v.peer_name)
                                                })
                                            })
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(theme::text_muted),
                                        ),
                                )
                        })
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    surface::round_button(
                                        icon!("rotate-ccw"),
                                        copy::text("Refresh", "刷新", "重新整理"),
                                        {
                                            let on_refresh = on_refresh.clone();
                                            move || {
                                                if let Some((iid, rbid)) =
                                                    active_peer.with_untracked(|p| {
                                                        p.as_ref().map(|v| {
                                                            (
                                                                v.instance_id.clone(),
                                                                v.remote_bot_id.clone(),
                                                            )
                                                        })
                                                    })
                                                {
                                                    on_refresh(&iid, &rbid);
                                                }
                                            }
                                        },
                                    )
                                    .test_id("mobile-peer-direct-refresh")
                                    .bg(theme::header_pane)
                                    .shadow(theme::floating_pane_shadow()),
                                )
                                .child(when(
                                    move || !turns.with(Vec::is_empty),
                                    {
                                        let on_clear = on_clear.clone();
                                        move || {
                                            let on_clear = on_clear.clone();
                                            surface::round_button(
                                                icon!("trash-2"),
                                                copy::text("Clear chat", "清空对话", "清空對話"),
                                                move || {
                                                    let Some((iid, rbid, name)) =
                                                        active_peer.with_untracked(|p| {
                                                            p.as_ref().map(|v| {
                                                                (
                                                                    v.instance_id.clone(),
                                                                    v.remote_bot_id.clone(),
                                                                    v.remote_bot_name.clone(),
                                                                )
                                                            })
                                                        })
                                                    else {
                                                        return;
                                                    };
                                                    let on_clear = on_clear.clone();
                                                    confirm_clear_peer_direct_chat(name, move || {
                                                        on_clear(&iid, &rbid);
                                                    });
                                                },
                                            )
                                            .test_id("mobile-peer-direct-clear")
                                            .bg(theme::header_pane)
                                            .shadow(theme::floating_pane_shadow())
                                        }
                                    },
                                )),
                        ),
                ),
        )
        // 2. Scrollable message timeline
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .relative()
                .child(
                    scroll()
                        .test_id("mobile-peer-direct-transcript")
                        .element_ref(&scroll_ref)
                        .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
                        .flex_1()
                        .size_full()
                        .on_scroll(move |ev: &ScrollEvent| {
                            let dist =
                                (ev.content_size.height.0 - ev.size.height.0 - ev.offset.y.0)
                                    .max(0.0);
                            at_bottom.set(dist <= 56.0);
                        })
                        .child(
                            crate::layout::centered_column(crate::layout::PROSE_MAX_WIDTH)
                                .px(px(theme::SPACING_MD))
                                .pt(px(theme::SPACING_SM))
                                .pb(px(theme::SPACING_LG))
                                .gap(px(14.0))
                                .child(when(
                                    move || loading.get() && turns.with(Vec::is_empty),
                                    move || {
                                        view()
                                            .w_full()
                                            .py(px(36.0))
                                            .items_center()
                                            .child(
                                                text(copy::text(
                                                    "Loading direct chat…",
                                                    "正在加载直连对话…",
                                                    "正在載入直連對話…",
                                                ))
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::text_muted),
                                            )
                                    },
                                ))
                                .child(when(
                                    move || !loading.get() && turns.with(Vec::is_empty),
                                    {
                                        let render_avatar_empty = render_avatar.clone();
                                        move || {
                                            let render_avatar_empty = render_avatar_empty.clone();
                                            view()
                                                .test_id("mobile-peer-direct-empty")
                                                .w_full()
                                                .py(px(40.0))
                                                .flex_col()
                                                .items_center()
                                                .gap(px(10.0))
                                                .child(dynamic(move || {
                                                    let Some(peer) = active_peer.get() else {
                                                        return view().into_element();
                                                    };
                                                    render_bot_avatar(
                                                        &render_avatar_empty,
                                                        &peer.row_bot_id,
                                                        peer.avatar_svg.as_deref(),
                                                        56.0,
                                                        true,
                                                    )
                                                }))
                                                .child(
                                                    text(move || {
                                                        active_peer.with(|p| {
                                                            p.as_ref()
                                                                .map(|v| v.remote_bot_name.clone())
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                    .text_size(px(theme::font_title()))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme::foreground),
                                                )
                                                .child(
                                                    view()
                                                        .px(px(10.0))
                                                        .py(px(3.0))
                                                        .rounded_full()
                                                        .bg(theme::fill)
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .child(
                                                            svg(icon!("plug-zap"))
                                                                .size(px(11.0))
                                                                .text_color(theme::primary),
                                                        )
                                                        .child(
                                                            text(move || {
                                                                active_peer.with(|p| {
                                                                    p.as_ref()
                                                                        .map(|v| {
                                                                            v.peer_name.clone()
                                                                        })
                                                                        .unwrap_or_default()
                                                                })
                                                            })
                                                            .text_size(px(11.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme::text_secondary),
                                                        ),
                                                )
                                                .child(
                                                    text(move || {
                                                        active_peer.with(|p| {
                                                            p.as_ref()
                                                                .map(|v| {
                                                                    if !v.description
                                                                        .trim()
                                                                        .is_empty()
                                                                    {
                                                                        v.description.clone()
                                                                    } else {
                                                                        copy::text(
                                                                            "Send a direct message to this linked Bot.",
                                                                            "发送消息直接与该互联 Bot 对话。",
                                                                            "傳送訊息直接與此互聯 Bot 對話。",
                                                                        )
                                                                        .to_owned()
                                                                    }
                                                                })
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                    .text_center()
                                                    .max_w(px(280.0))
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_muted),
                                                )
                                        }
                                    },
                                ))
                                .child(each(
                                    move || turns.get(),
                                    |turn| turn.id.clone(),
                                    {
                                        let render_avatar_turn = render_avatar.clone();
                                        move |turn: ReadSignal<PeerDirectChatTurnView>, _| {
                                            let snapshot = turn.get_untracked();
                                            let peer_now = active_peer.get_untracked();
                                            let row_bot_id = peer_now
                                                .as_ref()
                                                .map(|p| p.row_bot_id.clone())
                                                .unwrap_or_default();
                                            let bot_name = peer_now
                                                .as_ref()
                                                .map(|p| p.remote_bot_name.clone())
                                                .unwrap_or_default();
                                            let avatar_svg = peer_now
                                                .as_ref()
                                                .and_then(|p| p.avatar_svg.clone());
                                            let turn_id = snapshot.id.clone();
                                            let prompt_text = snapshot.prompt_text.clone();
                                            let reply_text = snapshot.reply_text.clone();
                                            let error_text = snapshot.error_text.clone();
                                            let status_label = snapshot.status_label.clone();
                                            let pending = snapshot.pending;
                                            let updated_at_ms = snapshot.updated_at_ms;
                                            let render_avatar_turn = render_avatar_turn.clone();

                                            view()
                                                .test_id(&format!(
                                                    "mobile-peer-direct-turn-{turn_id}"
                                                ))
                                                .w_full()
                                                .flex_col()
                                                .gap(px(10.0))
                                                // User prompt bubble
                                                .child(
                                                    view()
                                                        .w_full()
                                                        .flex_col()
                                                        .items_end()
                                                        .child(
                                                            view()
                                                                .max_w(relative(0.84))
                                                                .rounded(px(theme::RADIUS_CARD))
                                                                .bg(theme::bubble)
                                                                .px(px(14.0))
                                                                .py(px(10.0))
                                                                .child(
                                                                    text(prompt_text)
                                                                        .text_size(px(
                                                                            theme::font_body(),
                                                                        ))
                                                                        .line_height(
                                                                            theme::line_height_for(
                                                                                theme::font_body(),
                                                                            ),
                                                                        )
                                                                        .text_color(
                                                                            theme::foreground,
                                                                        ),
                                                                ),
                                                        ),
                                                )
                                                // Remote Bot response / status / error
                                                .child(
                                                    view()
                                                        .w_full()
                                                        .flex_col()
                                                        .items_start()
                                                        .gap(px(4.0))
                                                        .child(
                                                            view()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(6.0))
                                                                .child(render_bot_avatar(
                                                                    &render_avatar_turn,
                                                                    &row_bot_id,
                                                                    avatar_svg.as_deref(),
                                                                    22.0,
                                                                    false,
                                                                ))
                                                                .child(
                                                                    text(bot_name)
                                                                        .text_size(px(
                                                                            theme::font_caption(),
                                                                        ))
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(
                                                                            theme::foreground,
                                                                        ),
                                                                )
                                                                .child(when(
                                                                    move || updated_at_ms > 0,
                                                                    move || {
                                                                        text(move || {
                                                                            format_short_relative_time(
                                                                                updated_at_ms,
                                                                                clock_ms.get(),
                                                                            )
                                                                        })
                                                                        .text_size(px(11.0))
                                                                        .text_color(
                                                                            theme::text_muted,
                                                                        )
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            if let Some(reply) = reply_text {
                                                                view()
                                                                    .w_full()
                                                                    .pl(px(28.0))
                                                                    .child(markdown::static_block(
                                                                        reply,
                                                                        theme::font_body(),
                                                                        theme::foreground,
                                                                    ))
                                                                    .into_element()
                                                            } else if let Some(err) = error_text {
                                                                text(err)
                                                                    .pl(px(28.0))
                                                                    .text_size(px(
                                                                        theme::font_caption(),
                                                                    ))
                                                                    .text_color(theme::accent_red)
                                                                    .into_element()
                                                            } else {
                                                                let waiting = status_label
                                                                    .unwrap_or_else(|| {
                                                                        if pending {
                                                                            copy::text(
                                                                                "Waiting for reply…",
                                                                                "等待对方回复…",
                                                                                "等待對方回覆…",
                                                                            )
                                                                            .to_owned()
                                                                        } else {
                                                                            copy::text(
                                                                                "No reply yet",
                                                                                "暂无回复",
                                                                                "暫無回覆",
                                                                            )
                                                                            .to_owned()
                                                                        }
                                                                    });
                                                                view()
                                                                    .pl(px(28.0))
                                                                    .flex_row()
                                                                    .items_center()
                                                                    .gap(px(6.0))
                                                                    .child(when(
                                                                        move || pending,
                                                                        || {
                                                                            view()
                                                                                .size(px(7.0))
                                                                                .rounded_full()
                                                                                .bg(theme::accent_green)
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        text(waiting)
                                                                            .text_size(px(
                                                                                theme::font_caption(),
                                                                            ))
                                                                            .text_color(
                                                                                theme::text_muted,
                                                                            ),
                                                                    )
                                                                    .into_element()
                                                            },
                                                        ),
                                                )
                                        }
                                    },
                                )),
                        ),
                )
                .child(when(
                    move || !at_bottom.get(),
                    move || {
                        view()
                            .absolute()
                            .right(px(theme::SPACING_MD))
                            .bottom(px(theme::SPACING_SM))
                            .z_index(4)
                            .child(
                                surface::round_button(
                                    icon!("chevron-down"),
                                    copy::text("Scroll to bottom", "回到底部", "捲動到底部"),
                                    move || {
                                        at_bottom.set(true);
                                        scroll_ref.scroll_to_end(!crate::motion::reduce_motion());
                                    },
                                )
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow()),
                            )
                    },
                )),
        )
        // 3. Bottom composer dock
        .child(
            crate::layout::centered_column(crate::layout::PROSE_MAX_WIDTH)
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(4.0))
                .pb(px(theme::SPACING_SM))
                .gap(px(6.0))
                .child(when(
                    move || error.with(Option::is_some),
                    move || {
                        text(move || error.get().unwrap_or_default())
                            .px(px(4.0))
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_red)
                    },
                ))
                .child(
                    compose::card()
                        .child(
                            compose::field(
                                draft,
                                move || {
                                    active_peer.with(|p| match p.as_ref() {
                                        Some(v) if !v.online => copy::fill(
                                            "{peer} is offline",
                                            "{peer} 当前离线",
                                            "{peer} 目前離線",
                                            &[("peer", v.peer_name.clone())],
                                        ),
                                        Some(v) if v.is_paused => copy::fill(
                                            "{name} is paused",
                                            "{name} 已暂停",
                                            "{name} 已暫停",
                                            &[("name", v.remote_bot_name.clone())],
                                        ),
                                        Some(v) => copy::fill(
                                            "Message {name}…",
                                            "发消息给 {name}…",
                                            "傳訊息給 {name}…",
                                            &[("name", v.remote_bot_name.clone())],
                                        ),
                                        None => copy::text("Message…", "发消息…", "傳訊息…")
                                            .to_owned(),
                                    })
                                },
                                |_| {},
                            )
                            .test_id("mobile-peer-direct-composer-input"),
                        )
                        .child(
                            compose::controls()
                                .child(
                                    text(move || {
                                        active_peer.with(|p| {
                                            p.as_ref()
                                                .map(|v| {
                                                    copy::fill(
                                                        "Linked via {peer}",
                                                        "通过 {peer} 互联直连",
                                                        "透過 {peer} 互聯直連",
                                                        &[("peer", v.peer_name.clone())],
                                                    )
                                                })
                                                .unwrap_or_default()
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .px(px(6.0))
                                    .text_size(px(12.0))
                                    .text_color(theme::text_muted),
                                )
                                .child(
                                    compose::send_button(
                                        icon!("arrow-up"),
                                        copy::text("Send", "发送", "傳送"),
                                        move || can_send.get(),
                                        {
                                            let on_send_msg = on_send_msg.clone();
                                            move || {
                                                let body = draft.get_untracked();
                                                let trimmed = body.trim();
                                                if trimmed.is_empty() {
                                                    return;
                                                }
                                                let Some((iid, rbid)) = active_peer.with_untracked(
                                                    |p| {
                                                        p.as_ref().map(|v| {
                                                            (
                                                                v.instance_id.clone(),
                                                                v.remote_bot_id.clone(),
                                                            )
                                                        })
                                                    },
                                                ) else {
                                                    return;
                                                };
                                                crate::motion::tick();
                                                draft.set(String::new());
                                                at_bottom.set(true);
                                                on_send_msg(&iid, &rbid, trimmed);
                                            }
                                        },
                                    )
                                    .test_id("mobile-peer-direct-send"),
                                ),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_banner() -> BotChatBannerView {
        BotChatBannerView {
            bot_id: "bot-1".to_string(),
            bot_name: "Nova".to_string(),
            bot_description: String::new(),
            is_cloud_assistant: false,
            expression_label: "Idle".to_string(),
            is_paused: false,
            authority_host_label: "mac-mini".to_string(),
            is_headless_server: false,
            avatar_svg: None,
            active_worker_count: 0,
            managed_session_count: 0,
            managed_controlled_count: 0,
            needs_you_count: 0,
            needs_you_preview_title: None,
            first_look_summary: None,
            quota_resume_caption: None,
            offers: Vec::new(),
            active_session_id: Some("home-1".to_string()),
            active_topic_title: "Main chat".to_string(),
            active_topic_is_home: true,
            active_topic_is_archived: false,
            topic_count: 1,
            topics_supported: true,
            topics: Vec::new(),
        }
    }

    fn sample_topic(
        session_id: &str,
        title: &str,
        is_home: bool,
        is_archived: bool,
        is_active: bool,
    ) -> BotDirectTopicView {
        BotDirectTopicView {
            bot_id: "bot-1".to_string(),
            session_id: session_id.to_string(),
            title: title.to_string(),
            is_home,
            is_archived,
            is_active,
            is_running: false,
            unread_count: 0,
            pending_attention_count: 0,
            preview: None,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn bot_chat_banner_view_keeps_compact_status_and_ignores_authorize_project_offers() {
        let mut view = sample_banner();
        view.expression_label = "Working".to_string();
        view.is_headless_server = true;
        view.active_worker_count = 2;
        view.needs_you_count = 1;
        view.first_look_summary = Some("First Look: 2/3 checks verified".to_string());
        view.quota_resume_caption = Some("Quota paused · Resumes at 14:30".to_string());
        view.offers = vec![BotOfferCardView {
            offer_id: "authorize_project:proj_1".to_string(),
            title: "Authorize access to vibex".to_string(),
            description: "Allow this Bot to delegate worktree workers.".to_string(),
            action_label: "Authorize project".to_string(),
            accepted: false,
        }];
        assert!(view.is_headless_server);
        assert_eq!(view.active_worker_count, 2);
        assert!(visible_bot_offers(&view.offers).is_empty());
        assert!(has_bot_chat_notices(&Some(view)));

        let mut only_auth_offer = sample_banner();
        only_auth_offer.offers = vec![BotOfferCardView {
            offer_id: "authorize_project:proj_1".to_string(),
            title: "Authorize access to vibex".to_string(),
            description: "Allow this Bot to delegate worktree workers.".to_string(),
            action_label: "Authorize project".to_string(),
            accepted: false,
        }];
        assert!(!has_bot_chat_notices(&Some(only_auth_offer)));
    }

    #[test]
    fn bot_composer_placeholder_uses_bot_name() {
        let banner = sample_banner();
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        assert_eq!(
            bot_composer_placeholder(&Some(banner.clone())),
            "Message Nova…"
        );
        copy::set_preference(copy::LanguagePreference::SimplifiedChinese);
        assert_eq!(bot_composer_placeholder(&Some(banner)), "给 Nova 发消息…");
        copy::set_preference(previous);
    }

    #[test]
    fn normal_active_bot_chat_hides_notice_strip() {
        let idle = sample_banner();
        assert!(!has_bot_chat_notices(&Some(idle.clone())));
        assert!(!has_bot_chat_strip(&Some(idle)));
        assert!(!has_bot_chat_notices(&None));
    }

    #[test]
    fn multiple_or_side_topics_do_not_occupy_top_strip_without_notices() {
        let mut multi_home = sample_banner();
        multi_home.topic_count = 2;
        assert!(!has_bot_chat_strip(&Some(multi_home)));

        let mut side_topic = sample_banner();
        side_topic.active_topic_is_home = false;
        side_topic.active_topic_title = "Release triage".to_string();
        assert!(!has_bot_chat_strip(&Some(side_topic.clone())));

        side_topic.active_topic_is_archived = true;
        assert!(has_bot_chat_strip(&Some(side_topic)));
    }

    #[test]
    fn direct_topic_display_title_and_partition_order_main_chat_first() {
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);

        let home = sample_topic("home-1", "", true, false, false);
        let side_named = sample_topic("side-1", "Deploy checklist", false, false, true);
        let side_unnamed = sample_topic("side-2", "   ", false, false, false);
        let side_archived = sample_topic("side-3", "Old sprint", false, true, false);

        assert_eq!(bot_topic_display_title(&home), "Main chat");
        assert_eq!(bot_topic_display_title(&side_named), "Deploy checklist");
        assert_eq!(bot_topic_display_title(&side_unnamed), "New session");

        copy::set_preference(copy::LanguagePreference::SimplifiedChinese);
        assert_eq!(bot_topic_display_title(&home), "主聊");
        assert_eq!(bot_topic_display_title(&side_unnamed), "新会话");
        copy::set_preference(previous);

        let (active, archived) = partition_direct_topics(&[
            side_named.clone(),
            side_archived.clone(),
            home.clone(),
            side_unnamed.clone(),
        ]);
        let active_ids: Vec<&str> = active.iter().map(|t| t.session_id.as_str()).collect();
        let archived_ids: Vec<&str> = archived.iter().map(|t| t.session_id.as_str()).collect();
        assert_eq!(active_ids, vec!["home-1", "side-1", "side-2"]);
        assert_eq!(archived_ids, vec!["side-3"]);
    }

    #[test]
    fn bot_sidebar_morph_computes_horizontal_to_vertical_and_back_offsets() {
        let v0 = compute_bot_sidebar_morph_to_vertical(0, 0.0, true);
        let v1 = compute_bot_sidebar_morph_to_vertical(1, BOT_FULL_ROW_PITCH, true);
        let v2 = compute_bot_sidebar_morph_to_vertical(2, BOT_FULL_ROW_PITCH * 2.0, true);

        // Horizontal bots sit further right as index grows, and start above lower vertical rows.
        assert!(v0.dx > 0.0);
        assert!(v1.dx > v0.dx);
        assert!(v2.dx > v1.dx);
        assert!(v1.dy < 0.0);
        assert!(v2.dy < v1.dy);
        assert!(v0.start_scale > 1.0);
        assert!(v1.response_ms > v0.response_ms);

        // Returning to horizontal reverses X travel from the left column out to each horizontal slot,
        // while keeping vertical lift gently bounded inside the horizontal scroll strip.
        let h0 = compute_bot_sidebar_morph_to_horizontal(0);
        let h1 = compute_bot_sidebar_morph_to_horizontal(1);
        let h2 = compute_bot_sidebar_morph_to_horizontal(2);
        assert!(h0.dx < 0.0);
        assert!(h1.dx < h0.dx);
        assert!(h2.dx < h1.dx);
        assert!(h0.start_scale < 1.0);
        assert!(h2.dy <= 24.0);

        // Expanding from collapsed mini avatars starts from top-right at smaller scale.
        let from_mini = compute_bot_sidebar_morph_to_vertical(1, BOT_FULL_ROW_PITCH, false);
        assert!(from_mini.dx > 0.0);
        assert!(from_mini.dy < 0.0);
        assert!(from_mini.start_scale < 1.0);

        // Y-offset estimator defaults collapsed unless explicitly expanded.
        let active_bot = BotSidebarRowView {
            bot_id: "bot-1".to_string(),
            name: "Nova".to_string(),
            bot_kind: BotSidebarBotKind::Local,
            avatar_svg: None,
            accent_hex: None,
            tag: None,
            expression_label: "Idle".to_string(),
            second_line: "Ready".to_string(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: 1_000,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 0,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active: true,
            topics_supported: true,
            topics: vec![
                sample_topic("home-1", "Main chat", true, false, true),
                sample_topic("side-1", "Release", false, false, false),
            ],
        };
        let second_bot = BotSidebarRowView {
            bot_id: "bot-2".to_string(),
            active: false,
            topics: Vec::new(),
            ..active_bot.clone()
        };
        let collapsed_offsets = estimate_full_bot_y_offsets(
            &[active_bot.clone(), second_bot.clone()],
            &BTreeSet::new(),
            1_000,
        );
        assert_eq!(collapsed_offsets[0], 0.0);
        assert_eq!(
            collapsed_offsets[1], BOT_FULL_ROW_PITCH,
            "Bots default to collapsed in Full Bot Mode"
        );

        let mut expanded = BTreeSet::new();
        expanded.insert("bot-1".to_string());
        let expanded_offsets =
            estimate_full_bot_y_offsets(&[active_bot, second_bot], &expanded, 1_000);
        assert!(
            expanded_offsets[1] > BOT_FULL_ROW_PITCH,
            "second Bot y-offset must shift down when first Bot is persisted expanded"
        );
    }

    #[test]
    fn horizontal_drag_steps_and_sibling_shift_match_tile_pitch() {
        assert_eq!(drag_steps_for_delta(0.0), 0);
        assert_eq!(drag_steps_for_delta(BOT_TILE_PITCH), 1);
        assert_eq!(drag_steps_for_delta(-BOT_TILE_PITCH * 2.0), -2);

        let drag = BotStripDrag {
            bot_id: "a".to_string(),
            start_index: 0,
            delta_x: BOT_TILE_PITCH * 1.1,
        };
        assert_eq!(sibling_shift_x(1, 3, &drag), -BOT_TILE_PITCH);
        assert_eq!(sibling_shift_x(2, 3, &drag), 0.0);
    }

    #[test]
    fn collapsed_bot_preview_counts_caps_inline_avatars_and_tracks_overflow() {
        assert_eq!(collapsed_bot_preview_counts(0), (0, 0));
        assert_eq!(collapsed_bot_preview_counts(2), (2, 0));
        assert_eq!(
            collapsed_bot_preview_counts(MAX_COLLAPSED_BOT_AVATARS),
            (MAX_COLLAPSED_BOT_AVATARS, 0)
        );
        assert_eq!(
            collapsed_bot_preview_counts(MAX_COLLAPSED_BOT_AVATARS + 3),
            (MAX_COLLAPSED_BOT_AVATARS, 3)
        );
    }

    #[test]
    fn bot_dock_motion_animates_only_same_bot_empty_to_docked_with_motion_enabled() {
        let empty_nova = BotDockState {
            bot_id: "bot-nova".to_string(),
            session_id: Some("s1".to_string()),
            empty_hero: true,
        };
        let docked_nova = BotDockState {
            bot_id: "bot-nova".to_string(),
            session_id: Some("s1".to_string()),
            empty_hero: false,
        };
        let empty_echo = BotDockState {
            bot_id: "bot-echo".to_string(),
            session_id: Some("s2".to_string()),
            empty_hero: true,
        };
        let docked_echo = BotDockState {
            bot_id: "bot-echo".to_string(),
            session_id: Some("s2".to_string()),
            empty_hero: false,
        };

        // Initial mount always snaps.
        assert_eq!(
            decide_bot_dock_motion(None, &empty_nova, false),
            BotDockMotion::Snap
        );
        assert_eq!(
            decide_bot_dock_motion(None, &docked_nova, false),
            BotDockMotion::Snap
        );

        // Same Bot transitioning empty -> non-empty animates smoothly upward.
        assert_eq!(
            decide_bot_dock_motion(Some(&empty_nova), &docked_nova, false),
            BotDockMotion::Animate
        );

        // Reduce motion always snaps.
        assert_eq!(
            decide_bot_dock_motion(Some(&empty_nova), &docked_nova, true),
            BotDockMotion::Snap
        );

        // Switching to a different Bot or starting fresh (non-empty -> empty) always snaps.
        assert_eq!(
            decide_bot_dock_motion(Some(&empty_nova), &docked_echo, false),
            BotDockMotion::Snap
        );
        assert_eq!(
            decide_bot_dock_motion(Some(&docked_nova), &empty_nova, false),
            BotDockMotion::Snap
        );
        assert_eq!(
            decide_bot_dock_motion(Some(&docked_nova), &empty_echo, false),
            BotDockMotion::Snap
        );
    }

    #[test]
    fn bot_hero_travel_y_centers_in_transcript_and_clamps_non_negative() {
        // Portrait phone: safe_top = 48, transcript = [0, 720] -> docked center 80, target 330 -> travel 250.
        assert!((bot_hero_travel_y(48.0, 0.0, 720.0) - 250.0).abs() < 0.01);
        // With notices pushing transcript_top down by 60px, center shifts down by 60px.
        assert!((bot_hero_travel_y(48.0, 60.0, 660.0) - 280.0).abs() < 0.01);
        // Ultra-short landscape viewport with keyboard open clamps cleanly at 0 (never negative).
        assert_eq!(bot_hero_travel_y(48.0, 0.0, 120.0), 0.0);
    }

    #[test]
    fn full_bot_sidebar_helpers_match_desktop_rules() {
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        let now = 10 * 24 * 60 * 60 * 1000;
        assert_eq!(format_short_relative_time(now - 20_000, now), "now");
        assert_eq!(format_short_relative_time(now - 25 * 60_000, now), "25m");
        assert_eq!(
            format_short_relative_time(now - 19 * 60 * 60_000, now),
            "19h"
        );
        assert_eq!(
            format_short_relative_time(now - 30 * 60 * 60_000, now),
            "Yesterday"
        );
        assert_eq!(
            format_short_relative_time(now - 4 * 24 * 60 * 60_000, now),
            "4d"
        );

        // Older (>24h) non-urgent subtopics beyond top 4 fold cleanly; active/urgent stay visible.
        let mut subtopics: Vec<BotDirectTopicView> = (0..6)
            .map(|idx| {
                let mut t = sample_topic(
                    &format!("s{idx}"),
                    &format!("Topic {idx}"),
                    false,
                    false,
                    false,
                );
                t.updated_at_ms = now - (idx as i64 + 2) * 24 * 60 * 60_000;
                t
            })
            .collect();
        subtopics[5].pending_attention_count = 1;
        let (recent, older) = split_recent_and_older_topics(&subtopics, now);
        assert_eq!(recent.len(), 5);
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].session_id, "s4");
        assert_eq!(
            collapsed_subtopic_status(&subtopics),
            CollapsedSubtopicStatus::NeedsYou
        );

        let bot_a = BotSidebarRowView {
            bot_id: "bot-a".to_string(),
            name: "FangFang".to_string(),
            avatar_svg: None,
            accent_hex: Some(0x0EA5E9),
            tag: Some("Release".to_string()),
            expression_label: "Working".to_string(),
            second_line: "Running 1 background task".to_string(),
            second_line_tone: BotSecondLineTone::Accent,
            activity_ts_ms: now - 25 * 60_000,
            active_workers: 1,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 0,
            is_running: true,
            is_paused: false,
            is_quota_limited: false,
            active: true,
            bot_kind: BotSidebarBotKind::Local,
            topics_supported: true,
            topics: vec![sample_topic("h1", "Main chat", true, false, true)],
        };
        let bot_b = BotSidebarRowView {
            bot_id: "bot-b".to_string(),
            name: "Tuanzi".to_string(),
            avatar_svg: None,
            accent_hex: None,
            tag: None,
            expression_label: "Idle".to_string(),
            second_line: "Persistent engineering Bot".to_string(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: now - 19 * 60 * 60_000,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 0,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active: false,
            bot_kind: BotSidebarBotKind::Local,
            topics_supported: true,
            topics: vec![sample_topic("h2", "Main chat", true, false, false)],
        };
        let all = vec![bot_a.clone(), bot_b.clone()];
        let running_only = BotSidebarFilters {
            status: BotSidebarStatusFilter::Running,
            ..Default::default()
        };
        assert_eq!(
            filter_and_sort_full_sidebar_bots(&all, "", BotSidebarCategory::All, &running_only)
                .len(),
            1
        );
        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &all,
                "engineering",
                BotSidebarCategory::All,
                &BotSidebarFilters::default()
            )
            .len(),
            1
        );
        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &all,
                "fang",
                BotSidebarCategory::All,
                &BotSidebarFilters::default()
            )
            .len(),
            1
        );
        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &all,
                "release",
                BotSidebarCategory::All,
                &BotSidebarFilters::default()
            )
            .len(),
            1
        );
        let sort_by_name = BotSidebarFilters {
            sort: BotSidebarSort::Name,
            ..Default::default()
        };
        let sorted =
            filter_and_sort_full_sidebar_bots(&all, "", BotSidebarCategory::All, &sort_by_name);
        assert_eq!(sorted[0].bot_id, "bot-a");
        assert_eq!(sorted[1].bot_id, "bot-b");

        let mut exp = BTreeSet::new();
        assert!(!is_full_bot_topics_expanded(&bot_a, &exp));
        assert!(!is_full_bot_topics_expanded(&bot_b, &exp));
        exp.insert("bot-b".to_owned());
        assert!(!is_full_bot_topics_expanded(&bot_a, &exp));
        assert!(is_full_bot_topics_expanded(&bot_b, &exp));
        copy::set_preference(previous);
    }

    #[test]
    fn collect_pinned_favorites_preserves_order_mixes_bots_and_rooms_and_dedupes() {
        let bot_a = BotSidebarRowView {
            bot_id: "bot-capsule".to_string(),
            name: "胶囊".to_string(),
            avatar_svg: None,
            accent_hex: Some(0xF59E0B),
            tag: Some("工程".to_string()),
            expression_label: "Idle".to_string(),
            second_line: "Ready".to_string(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: 1_000,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 2,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active: false,
            bot_kind: BotSidebarBotKind::Local,
            topics_supported: true,
            topics: Vec::new(),
        };
        let bot_b = BotSidebarRowView {
            bot_id: "bot-cloud".to_string(),
            name: "云朵".to_string(),
            accent_hex: Some(0x0EA5E9),
            active: true,
            unread_count: 0,
            ..bot_a.clone()
        };
        let room = BotRoomSidebarRowView {
            room_id: "room-team".to_string(),
            title: "团子, 胶囊, 云朵".to_string(),
            members: Vec::new(),
            lead_bot_id: "bot-capsule".to_string(),
            reply_mode: crate::screens::bot_room::BotRoomReplyModeView::DefaultBot,
            preview: "Hi".to_string(),
            streaming_label: None,
            updated_at_ms: 2_000,
            unread_count: 1,
            is_running: false,
            needs_you_count: 0,
            active: false,
        };
        let pinned = vec![
            "bot:bot-cloud".to_string(),
            "room:room-team".to_string(),
            "bot:bot-cloud".to_string(), // duplicate ignored
            "bot:missing".to_string(),   // unknown ignored
            "bot:bot-capsule".to_string(),
        ];
        let entries = collect_pinned_favorites(&pinned, &[bot_a, bot_b], &[room]);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].key(), "bot:bot-cloud");
        assert_eq!(entries[1].key(), "room:room-team");
        assert_eq!(entries[2].key(), "bot:bot-capsule");
    }

    #[test]
    fn partition_bots_by_custom_groups_buckets_members_and_auto_expands_on_search() {
        let make_bot = |id: &str, name: &str, unread: usize, needs_you: usize| BotSidebarRowView {
            bot_id: id.to_string(),
            name: name.to_string(),
            avatar_svg: None,
            accent_hex: None,
            tag: None,
            expression_label: "Idle".to_string(),
            second_line: "Ready".to_string(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: 1_000,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: needs_you,
            unread_count: unread,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active: false,
            bot_kind: BotSidebarBotKind::Local,
            topics_supported: true,
            topics: Vec::new(),
        };
        let bots = vec![
            make_bot("bot-cat", "小猫", 2, 1),
            make_bot("bot-capsule", "胶囊", 0, 0),
        ];
        let groups = vec![
            BotCustomGroupView {
                id: "grp-test".to_string(),
                name: "test".to_string(),
                collapsed: true,
            },
            BotCustomGroupView {
                id: "grp-empty".to_string(),
                name: "Empty".to_string(),
                collapsed: false,
            },
        ];
        let mut assignments = BTreeMap::new();
        assignments.insert("bot-cat".to_string(), "grp-test".to_string());
        assignments.insert("bot-capsule".to_string(), "grp-stale".to_string());

        // Normal mode keeps empty group visible, respects collapsed state, puts invalid assignment in ungrouped.
        let normal = partition_bots_by_custom_groups(&bots, &groups, &assignments, false, false);
        assert_eq!(normal.groups.len(), 2);
        assert_eq!(normal.groups[0].group.id, "grp-test");
        assert!(!normal.groups[0].is_expanded);
        assert_eq!(normal.groups[0].members.len(), 1);
        assert_eq!(normal.groups[0].unread_count, 2);
        assert_eq!(normal.groups[0].needs_you_count, 1);
        assert_eq!(
            normal.groups[0].first_needs_you_bot_id.as_deref(),
            Some("bot-cat")
        );
        assert!(normal.groups[1].members.is_empty());
        assert_eq!(normal.ungrouped.len(), 1);
        assert_eq!(normal.ungrouped[0].bot_id, "bot-capsule");

        // Search mode hides empty groups and auto-expands collapsed groups that contain matches.
        let searching = partition_bots_by_custom_groups(&bots, &groups, &assignments, true, false);
        assert_eq!(searching.groups.len(), 1);
        assert!(searching.groups[0].is_expanded);
    }

    fn make_mobile_bot(
        id: &str,
        name: &str,
        kind: BotSidebarBotKind,
        unread: usize,
        needs_you: usize,
        active: bool,
    ) -> BotSidebarRowView {
        BotSidebarRowView {
            bot_id: id.to_string(),
            name: name.to_string(),
            avatar_svg: None,
            accent_hex: None,
            tag: None,
            expression_label: "Idle".to_string(),
            second_line: "Ready".to_string(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: 1_000,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: needs_you,
            unread_count: unread,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active,
            bot_kind: kind,
            topics_supported: true,
            topics: Vec::new(),
        }
    }

    fn make_mobile_room(
        id: &str,
        title: &str,
        unread: usize,
        active: bool,
    ) -> BotRoomSidebarRowView {
        BotRoomSidebarRowView {
            room_id: id.to_string(),
            title: title.to_string(),
            members: Vec::new(),
            lead_bot_id: "bot-1".to_string(),
            reply_mode: crate::screens::bot_room::BotRoomReplyModeView::DefaultBot,
            preview: "Latest reply".to_string(),
            streaming_label: None,
            updated_at_ms: 2_000,
            unread_count: unread,
            is_running: false,
            needs_you_count: 0,
            active,
        }
    }

    #[test]
    fn mobile_category_tabs_follow_zero_clutter_disclosure_and_aggregate_attention() {
        // 0 items -> hidden.
        assert!(compute_mobile_bot_category_tabs(&[], &[], &[]).is_empty());

        // Only local Bots (1 concrete category) -> hidden.
        let local_only = vec![
            make_mobile_bot("b1", "Local 1", BotSidebarBotKind::Local, 2, 0, false),
            make_mobile_bot("b2", "Local 2", BotSidebarBotKind::Local, 0, 1, false),
        ];
        assert!(compute_mobile_bot_category_tabs(&local_only, &[], &[]).is_empty());

        // Local Bots + Group Room -> [All, Bots, Groups].
        let rooms = vec![make_mobile_room("r1", "Team", 3, false)];
        let two_cat = compute_mobile_bot_category_tabs(&local_only, &rooms, &[]);
        assert_eq!(
            two_cat,
            vec![
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::All,
                    needs_attention: 0,
                    unread_count: 0,
                },
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::Bots,
                    needs_attention: 1,
                    unread_count: 2,
                },
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::Groups,
                    needs_attention: 0,
                    unread_count: 3,
                },
            ]
        );

        // Add Cloud (with needs_you + quota_limited) & Linked -> all 5 tabs in canonical order.
        let mut all_bots = local_only;
        let mut cloud = make_mobile_bot(
            "c1",
            "Manus",
            BotSidebarBotKind::CloudAssistant,
            1,
            1,
            false,
        );
        cloud.is_quota_limited = true;
        all_bots.push(cloud);
        all_bots.push(make_mobile_bot(
            "l1",
            "Peer Helper",
            BotSidebarBotKind::Linked,
            0,
            0,
            false,
        ));
        let full = compute_mobile_bot_category_tabs(&all_bots, &rooms, &[]);
        assert_eq!(
            full.iter().map(|t| t.category).collect::<Vec<_>>(),
            vec![
                BotSidebarCategory::All,
                BotSidebarCategory::Bots,
                BotSidebarCategory::Groups,
                BotSidebarCategory::Cloud,
                BotSidebarCategory::Linked,
            ]
        );
        let cloud_tab = full
            .iter()
            .find(|t| t.category == BotSidebarCategory::Cloud)
            .expect("Cloud tab present");
        assert_eq!(cloud_tab.needs_attention, 2);
        assert_eq!(cloud_tab.unread_count, 1);

        // Fallback to All when requested category disappears.
        assert_eq!(
            resolve_mobile_effective_category(BotSidebarCategory::Cloud, &two_cat),
            BotSidebarCategory::All
        );
        assert_eq!(
            resolve_mobile_effective_category(BotSidebarCategory::Groups, &two_cat),
            BotSidebarCategory::Groups
        );
        assert_eq!(
            resolve_mobile_effective_category(BotSidebarCategory::Bots, &[]),
            BotSidebarCategory::All
        );
    }

    #[test]
    fn mobile_category_filtering_isolates_all_five_categories_and_decouples_filters() {
        let bots = vec![
            make_mobile_bot("b1", "Alpha Local", BotSidebarBotKind::Local, 0, 0, false),
            make_mobile_bot(
                "c1",
                "Alpha Manus",
                BotSidebarBotKind::CloudAssistant,
                0,
                0,
                false,
            ),
            make_mobile_bot("l1", "Alpha Peer", BotSidebarBotKind::Linked, 0, 0, false),
        ];
        let rooms = vec![make_mobile_room("r1", "Alpha Group", 0, false)];
        let default_filters = BotSidebarFilters::default();
        assert!(!default_filters.has_active_filters());
        assert_eq!(default_filters.active_count(), 0);

        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &bots,
                "alpha",
                BotSidebarCategory::Bots,
                &default_filters
            )
            .iter()
            .map(|b| b.bot_id.as_str())
            .collect::<Vec<_>>(),
            vec!["b1"]
        );
        assert!(
            filter_and_sort_sidebar_rooms(
                &rooms,
                "alpha",
                BotSidebarCategory::Bots,
                &default_filters
            )
            .is_empty()
        );

        assert!(
            filter_and_sort_full_sidebar_bots(
                &bots,
                "alpha",
                BotSidebarCategory::Groups,
                &default_filters
            )
            .is_empty()
        );
        assert_eq!(
            filter_and_sort_sidebar_rooms(
                &rooms,
                "alpha",
                BotSidebarCategory::Groups,
                &default_filters
            )
            .len(),
            1
        );

        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &bots,
                "alpha",
                BotSidebarCategory::Cloud,
                &default_filters
            )
            .iter()
            .map(|b| b.bot_id.as_str())
            .collect::<Vec<_>>(),
            vec!["c1"]
        );
        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &bots,
                "alpha",
                BotSidebarCategory::Linked,
                &default_filters
            )
            .iter()
            .map(|b| b.bot_id.as_str())
            .collect::<Vec<_>>(),
            vec!["l1"]
        );
        assert_eq!(
            filter_and_sort_full_sidebar_bots(
                &bots,
                "alpha",
                BotSidebarCategory::All,
                &default_filters
            )
            .len(),
            3
        );
    }

    #[test]
    fn mobile_full_bot_sidebar_category_pills_switch_views_auto_collapse_and_rescue_cross_tab_search()
     {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        #[component]
        fn MobileCategoryHarness() -> impl IntoElement {
            copy::set_preference(copy::LanguagePreference::SimplifiedChinese);
            let mut initial_bots: Vec<BotSidebarRowView> = (1..=6)
                .map(|idx| {
                    make_mobile_bot(
                        &format!("local-{idx}"),
                        &format!("本地助手{idx}"),
                        BotSidebarBotKind::Local,
                        0,
                        0,
                        idx == 1,
                    )
                })
                .collect();
            initial_bots.push(make_mobile_bot(
                "cloud-manus",
                "Manus",
                BotSidebarBotKind::CloudAssistant,
                0,
                1,
                false,
            ));
            initial_bots.push(make_mobile_bot(
                "linked-be",
                "后端架构 Bot",
                BotSidebarBotKind::Linked,
                0,
                0,
                false,
            ));

            let bots = signal(initial_bots);
            let rooms = signal(vec![make_mobile_room("room-release", "发布群", 2, false)]);
            let overview_loading = signal(false);
            let pinned_keys = signal(Vec::<String>::new());
            let custom_groups = BotSidebarCustomGroupsHost {
                groups: signal(Vec::new()),
                assignments: signal(BTreeMap::new()),
                on_new_group: Rc::new(|| {}),
                on_set_collapsed: Rc::new(|_, _| {}),
                on_open_menu: Rc::new(|_, _| {}),
                on_manage_members: Rc::new(|_| {}),
            };
            let needs_you_count = signal(1usize);
            let query = signal(String::new());
            let expanded_bots = signal(BTreeSet::<String>::new());
            let active_category = signal(BotSidebarCategory::All);
            let filters = signal(BotSidebarFilters::default());
            let filter_open = signal(false);
            let project_rows = computed(Vec::new);
            let layout_morph = signal(BotSidebarMorph::None);

            view()
                .relative()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .gap(px(4.0))
                        .child(
                            button()
                                .test_id("harness-search-manus")
                                .h(px(28.0))
                                .on_press(move || query.set("Manus".to_owned()))
                                .child(text("search-manus")),
                        )
                        .child(
                            button()
                                .test_id("harness-clear-search")
                                .h(px(28.0))
                                .on_press(move || query.set(String::new()))
                                .child(text("clear-search")),
                        )
                        .child(
                            button()
                                .test_id("harness-activate-cloud")
                                .h(px(28.0))
                                .on_press(move || {
                                    bots.update(|items| {
                                        for item in items.iter_mut() {
                                            item.active = item.bot_id == "cloud-manus";
                                        }
                                    });
                                })
                                .child(text("activate-cloud")),
                        ),
                )
                .child(bot_sidebar_full_section(
                    bots,
                    rooms,
                    overview_loading,
                    pinned_keys,
                    custom_groups,
                    needs_you_count,
                    query,
                    expanded_bots,
                    Rc::new(|_, _| {}),
                    active_category,
                    filters,
                    filter_open,
                    project_rows,
                    Rc::new(|_| {}),
                    layout_morph,
                    None,
                    Rc::new(|_| {}),
                    Rc::new(|_, _| {}),
                    Rc::new(|_| {}),
                    Rc::new(|_, _| {}),
                    Rc::new(|| {}),
                    Rc::new(|| {}),
                    Rc::new(|_, _| {}),
                    Rc::new(|_, _| {}),
                    Rc::new(|_, _| {}),
                ))
                .child(bot_sidebar_filter_sheet(filter_open, filters))
        }

        let mut config = EngineConfig::new(Root::of::<MobileCategoryHarness>());
        config.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();

        // 1. All 5 category pills render; secondary Cloud/Linked sections auto-collapse with >= 6 local Bots.
        app.wait_for("id:mobile-sidebar-bot-category-bar").unwrap();
        for id in [
            "id:mobile-sidebar-bot-category-all",
            "id:mobile-sidebar-bot-category-bots",
            "id:mobile-sidebar-bot-category-groups",
            "id:mobile-sidebar-bot-category-cloud",
            "id:mobile-sidebar-bot-category-linked",
            "text:全部",
            "text:Bots",
            "text:群聊",
            "text:云端",
            "text:互联",
        ] {
            app.wait_for(id).unwrap();
        }
        app.wait_for("id:mobile-sidebar-full-bot-local-1").unwrap();
        app.wait_for("id:mobile-sidebar-full-room-room-release")
            .unwrap();
        assert!(
            !app.screen().shows("id:mobile-sidebar-full-bot-cloud-manus"),
            "Cloud Assistants should auto-collapse in All when local Bots >= 6"
        );
        assert!(
            !app.screen().shows("id:mobile-sidebar-full-bot-linked-be"),
            "Linked Bots should auto-collapse in All when local Bots >= 6"
        );

        // 2. Tap Cloud pill: Manus expands directly, local Bots & rooms hide, filter badge stays off.
        app.press("id:mobile-sidebar-bot-category-cloud").unwrap();
        app.wait_for("id:mobile-sidebar-full-bot-cloud-manus")
            .unwrap();
        assert!(!app.screen().shows("id:mobile-sidebar-full-bot-local-1"));
        assert!(
            !app.screen()
                .shows("id:mobile-sidebar-full-room-room-release")
        );

        // 3. Tap Linked pill: linked Bot expands directly and Manus hides.
        app.press("id:mobile-sidebar-bot-category-linked").unwrap();
        app.wait_for("id:mobile-sidebar-full-bot-linked-be")
            .unwrap();
        assert!(!app.screen().shows("id:mobile-sidebar-full-bot-cloud-manus"));

        // 4. Tap Groups pill: only room shows; search "Manus" triggers cross-tab rescue -> Show all results.
        app.press("id:mobile-sidebar-bot-category-groups").unwrap();
        app.wait_for("id:mobile-sidebar-full-room-room-release")
            .unwrap();
        assert!(!app.screen().shows("id:mobile-sidebar-full-bot-local-1"));

        app.press("id:harness-search-manus").unwrap();
        app.wait_for("id:mobile-sidebar-bot-cross-tab-empty")
            .unwrap();
        app.wait_for("text:但在「全部」中找到 1 个结果").unwrap();
        app.press("id:mobile-sidebar-bot-cross-tab-show-all")
            .unwrap();
        app.wait_for("id:mobile-sidebar-full-bot-cloud-manus")
            .unwrap();

        // 5. Clear search, switch to Bots tab, then activate Manus -> auto-syncs to Cloud tab.
        app.press("id:harness-clear-search").unwrap();
        app.press("id:mobile-sidebar-bot-category-bots").unwrap();
        app.wait_for("id:mobile-sidebar-full-bot-local-1").unwrap();
        assert!(
            !app.screen()
                .shows("id:mobile-sidebar-full-room-room-release")
        );
        assert!(!app.screen().shows("id:mobile-sidebar-full-bot-cloud-manus"));

        app.press("id:harness-activate-cloud").unwrap();
        app.wait_for("id:mobile-sidebar-full-bot-cloud-manus")
            .unwrap();

        // 6. Open filter sheet: verify Show/Scope section is gone while Status & Sort remain.
        app.press("id:mobile-sidebar-bots-filter").unwrap();
        app.wait_for("id:mobile-sidebar-bots-filter-sheet").unwrap();
        app.wait_for("id:mobile-bot-filter-status-running").unwrap();
        app.wait_for("id:mobile-bot-sort-name").unwrap();
        assert!(!app.screen().shows("id:mobile-bot-filter-scope-rooms"));
        assert!(!app.screen().shows("text:范围"));
    }

    #[test]
    fn bot_group_members_sheet_lists_only_local_bots_excluding_cloud_and_linked() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        #[component]
        fn GroupMembersHarness() -> impl IntoElement {
            let group_id = signal(Some("grp-1".to_owned()));
            let groups = signal(vec![BotCustomGroupView {
                id: "grp-1".to_owned(),
                name: "Core".to_owned(),
                collapsed: false,
            }]);
            let bots = signal(vec![
                make_mobile_bot(
                    "local-1",
                    "Local Alpha",
                    BotSidebarBotKind::Local,
                    0,
                    0,
                    false,
                ),
                make_mobile_bot(
                    "cloud-1",
                    "Manus",
                    BotSidebarBotKind::CloudAssistant,
                    0,
                    0,
                    false,
                ),
                make_mobile_bot(
                    "peer:box:bot_1",
                    "Backend Peer",
                    BotSidebarBotKind::Linked,
                    0,
                    0,
                    false,
                ),
            ]);
            let assignments = signal(BTreeMap::new());
            view().size_full().child(bot_group_members_sheet(
                group_id,
                groups,
                bots,
                assignments,
                None,
                Rc::new(|_, _| {}),
            ))
        }

        let mut config = EngineConfig::new(Root::of::<GroupMembersHarness>());
        config.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("id:mobile-bot-group-members-sheet").unwrap();
        app.wait_for("id:mobile-bot-group-member-toggle-local-1")
            .unwrap();
        assert!(
            !app.screen()
                .shows("id:mobile-bot-group-member-toggle-cloud-1")
        );
        assert!(
            !app.screen()
                .shows("id:mobile-bot-group-member-toggle-peer:box:bot_1")
        );
    }

    #[test]
    fn peer_direct_chat_page_renders_header_turns_and_dispatches_send_action() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        #[component]
        fn PeerDirectHarness() -> impl IntoElement {
            copy::set_preference(copy::LanguagePreference::SimplifiedChinese);
            let sent_log = signal(String::new());
            let active_peer = signal(Some(PeerDirectChatActiveView {
                row_bot_id: "peer:peer_alice:bot_remote_1".to_owned(),
                instance_id: "peer_alice".to_owned(),
                peer_name: "Alice Mac".to_owned(),
                remote_bot_id: "bot_remote_1".to_owned(),
                remote_bot_name: "后端架构 Bot".to_owned(),
                description: "API 评审助手".to_owned(),
                avatar_svg: None,
                online: true,
                is_paused: false,
            }));
            let turns = signal(vec![PeerDirectChatTurnView {
                id: "turn-1".to_owned(),
                prompt_text: "看下接口兼容吗".to_owned(),
                reply_text: Some("字段向后兼容，可以直接发布。".to_owned()),
                error_text: None,
                status_label: None,
                pending: false,
                created_at_ms: 1_000,
                updated_at_ms: 2_000,
            }]);
            let host = PeerDirectChatHost {
                active_peer,
                turns,
                loading: signal(false),
                sending: signal(false),
                error: signal(None),
                render_avatar: None,
                on_send: Rc::new(move |iid, rbid, text| {
                    sent_log.set(format!("sent:{iid}:{rbid}:{text}"));
                }),
                on_refresh: Rc::new(|_, _| {}),
                on_clear: Rc::new(|_, _| {}),
                on_close: Rc::new(|| {}),
            };
            view()
                .size_full()
                .flex_col()
                .child(text(move || sent_log.get()).test_id("peer-direct-sent-log"))
                .child(peer_direct_chat_page(host, Rc::new(|| {})))
        }

        let mut config = EngineConfig::new(Root::of::<PeerDirectHarness>());
        config.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("id:mobile-peer-direct-chat-page").unwrap();
        app.wait_for("text:后端架构 Bot").unwrap();
        app.wait_for("text:Alice Mac · 在线").unwrap();
        app.wait_for("id:mobile-peer-direct-turn-turn-1").unwrap();
        app.wait_for("text:看下接口兼容吗").unwrap();

        app.type_text("id:mobile-peer-direct-composer-input", "帮我复查下路由")
            .unwrap();
        app.press("id:mobile-peer-direct-send").unwrap();
        app.wait_for("text:sent:peer_alice:bot_remote_1:帮我复查下路由")
            .unwrap();
    }

    #[test]
    fn mobile_bot_topic_menu_capabilities_enforces_cloud_assistant_and_local_rules() {
        // Cloud Assistant home topic: no create, rename, archive, or delete.
        assert_eq!(
            mobile_bot_topic_menu_capabilities(true, true, false),
            MobileBotTopicMenuCapabilities {
                can_create_topic: false,
                can_rename_topic: false,
                can_archive_or_restore: false,
                can_delete_topic: false,
            }
        );
        // Cloud Assistant active side topic: archive only.
        assert_eq!(
            mobile_bot_topic_menu_capabilities(true, false, false),
            MobileBotTopicMenuCapabilities {
                can_create_topic: false,
                can_rename_topic: false,
                can_archive_or_restore: true,
                can_delete_topic: false,
            }
        );
        // Cloud Assistant archived side topic: restore only (no delete / rename).
        assert_eq!(
            mobile_bot_topic_menu_capabilities(true, false, true),
            MobileBotTopicMenuCapabilities {
                can_create_topic: false,
                can_rename_topic: false,
                can_archive_or_restore: true,
                can_delete_topic: false,
            }
        );
        // Local Bot topics retain create, rename, archive/restore, and archived delete.
        assert_eq!(
            mobile_bot_topic_menu_capabilities(false, true, false),
            MobileBotTopicMenuCapabilities {
                can_create_topic: true,
                can_rename_topic: false,
                can_archive_or_restore: false,
                can_delete_topic: false,
            }
        );
        assert_eq!(
            mobile_bot_topic_menu_capabilities(false, false, false),
            MobileBotTopicMenuCapabilities {
                can_create_topic: true,
                can_rename_topic: true,
                can_archive_or_restore: true,
                can_delete_topic: false,
            }
        );
        assert_eq!(
            mobile_bot_topic_menu_capabilities(false, false, true),
            MobileBotTopicMenuCapabilities {
                can_create_topic: true,
                can_rename_topic: true,
                can_archive_or_restore: true,
                can_delete_topic: true,
            }
        );
    }

    #[test]
    fn mobile_cloud_assistant_topics_sheet_and_archived_banner_hide_unsupported_actions() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        #[component]
        fn CloudTopicsHarness() -> impl IntoElement {
            let mut home = sample_topic("home-1", "Muse", true, false, false);
            home.bot_id = "cloud-1".to_owned();
            let mut side_active = sample_topic("side-active", "Active Thread", false, false, false);
            side_active.bot_id = "cloud-1".to_owned();
            let mut side_archived =
                sample_topic("side-archived", "Archived Thread", false, true, true);
            side_archived.bot_id = "cloud-1".to_owned();

            let mut cloud_bot = make_mobile_bot(
                "cloud-1",
                "Muse",
                BotSidebarBotKind::CloudAssistant,
                0,
                0,
                true,
            );
            cloud_bot.topics = vec![home.clone(), side_active.clone(), side_archived.clone()];

            let mut banner_view = sample_banner();
            banner_view.bot_id = "cloud-1".to_owned();
            banner_view.bot_name = "Muse".to_owned();
            banner_view.is_cloud_assistant = true;
            banner_view.active_session_id = Some("side-archived".to_owned());
            banner_view.active_topic_title = "Archived Thread".to_owned();
            banner_view.active_topic_is_home = false;
            banner_view.active_topic_is_archived = true;
            banner_view.topics = vec![home, side_active, side_archived];

            let open_bot_id = signal(Some("cloud-1".to_owned()));
            let sidebar_bots = signal(vec![cloud_bot]);
            let banner = signal(Some(banner_view));
            let busy = signal(false);
            let error = signal(None);

            let noop_str: Rc<dyn Fn(&str)> = Rc::new(|_| {});
            let noop_str_bool: BotPauseCallback = Rc::new(|_, _| {});
            let noop_str_str: BotSelectTopicCallback = Rc::new(|_, _| {});
            let noop_create: BotCreateTopicCallback = Rc::new(|_, _| {});
            let noop_rename: BotRenameTopicCallback = Rc::new(|_, _, _| {});
            let noop_archive: BotArchiveTopicCallback = Rc::new(|_, _, _| {});

            let chat_host = BotChatBannerHost {
                banner,
                turn_activity: signal(None),
                busy,
                topics_error: error,
                render_avatar: None,
                on_start_fresh: noop_str.clone(),
                on_toggle_pause: noop_str_bool,
                on_open_activity: noop_str,
                on_open_needs_you: Rc::new(|| {}),
                on_accept_offer: noop_str_str.clone(),
                on_select_topic: noop_str_str.clone(),
                on_create_topic: noop_create.clone(),
                on_rename_topic: noop_rename,
                on_archive_topic: noop_archive.clone(),
                on_delete_topic: noop_str_str.clone(),
            };

            view()
                .size_full()
                .flex_col()
                .child(bot_chat_notices(chat_host))
                .child(bot_topics_sheet(
                    open_bot_id,
                    sidebar_bots,
                    banner,
                    busy,
                    error,
                    noop_str_str.clone(),
                    noop_create,
                    Rc::new(|_, _, _| {}),
                    noop_archive,
                    noop_str_str,
                    Rc::new(|| {}),
                ))
        }

        let mut config = EngineConfig::new(Root::of::<CloudTopicsHarness>());
        config.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();

        // 1. Archived Cloud Assistant banner shows Restore and hides Delete.
        app.wait_for("id:mobile-bot-archived-topic-notice").unwrap();
        app.wait_for("id:mobile-bot-archived-topic-restore")
            .unwrap();
        assert!(!app.screen().shows("id:mobile-bot-archived-topic-delete"));

        // 2. Topics sheet hides New topic & Rename for Cloud Assistant, while keeping Archive.
        app.wait_for("id:mobile-bot-topics-sheet").unwrap();
        assert!(!app.screen().shows("id:mobile-bot-topics-sheet-new"));
        app.wait_for("id:mobile-bot-topic-archive-side-active")
            .unwrap();
        assert!(!app.screen().shows("id:mobile-bot-topic-rename-side-active"));

        // 3. Expanding Archived section shows Unarchive and hides Rename & Delete.
        app.press("id:mobile-bot-topics-archived-toggle").unwrap();
        app.wait_for("id:mobile-bot-topic-unarchive-side-archived")
            .unwrap();
        assert!(
            !app.screen()
                .shows("id:mobile-bot-topic-rename-side-archived")
        );
        assert!(
            !app.screen()
                .shows("id:mobile-bot-topic-delete-side-archived")
        );
    }
}
