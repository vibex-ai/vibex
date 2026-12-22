//! Mobile Bot sidebar strip, dedicated Bot chat floating header, and compact
//! inline notice/offer cards rendered inside the mobile session screen.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{
    AccessibilityRole, TouchEvent, TouchPhase,
    element::{
        ClaimRequest, ImageSrc, PointerEvents, PressEvent, ResponderEvent, Spring, TouchClaim,
    },
    prelude::*,
};

use crate::{
    copy,
    screens::session::pager,
    theme,
    ui::{
        action,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
};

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
/// Callback invoked when a Bot topic row in the sidebar is long-pressed (`topic, anchor_y`).
pub type BotTopicLongPressCallback = Rc<dyn Fn(&BotDirectTopicView, f32)>;
/// Callback invoked when the topics sheet requests renaming a topic (`bot_id, session_id, current_title`).
pub type BotTopicRenameRequestCallback = Rc<dyn Fn(&str, &str, &str)>;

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
}

/// One compact Bot entry rendered inside the mobile sidebar drawer's `Bots` section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotSidebarRowView {
    pub bot_id: String,
    pub name: String,
    pub avatar_svg: Option<String>,
    pub expression_label: String,
    pub active_workers: usize,
    pub needs_you_count: usize,
    pub unread_count: usize,
    pub is_running: bool,
    pub is_paused: bool,
    pub active: bool,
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
    pub expression_label: String,
    pub is_paused: bool,
    pub authority_host_label: String,
    pub is_headless_server: bool,
    pub avatar_svg: Option<String>,
    pub active_worker_count: usize,
    pub needs_you_count: usize,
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

/// Host callbacks and reactive state for the active mobile Bot chat surface.
#[derive(Clone)]
pub struct BotChatBannerHost {
    pub banner: Signal<Option<BotChatBannerView>>,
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
        copy::text("Untitled topic", "未命名旁聊", "未命名旁聊").to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Returns `true` when the compact in-chat direct-topic switcher bar should render
/// below the floating Bot header (always on a side topic, or when the Bot has
/// multiple active direct topics).
pub fn has_bot_chat_topic_bar(banner: &Option<BotChatBannerView>) -> bool {
    banner
        .as_ref()
        .is_some_and(|v| v.topics_supported && (!v.active_topic_is_home || v.topic_count > 1))
}

/// Returns `true` when the active Bot chat has any genuinely actionable notice
/// or inline offer card to render below the floating Bot header.
pub fn has_bot_chat_notices(banner: &Option<BotChatBannerView>) -> bool {
    banner.as_ref().is_some_and(|v| {
        v.active_topic_is_archived
            || v.is_paused
            || v.quota_resume_caption.is_some()
            || v.first_look_summary.is_some()
            || !visible_bot_offers(&v.offers).is_empty()
    })
}

/// Returns `true` when either the topic bar or notice strip occupies space above
/// the Bot chat transcript.
pub fn has_bot_chat_strip(banner: &Option<BotChatBannerView>) -> bool {
    has_bot_chat_topic_bar(banner) || has_bot_chat_notices(banner)
}

/// Returns whether a Bot should display its compact direct-topics sub-list in
/// the expanded sidebar `Bots` section.
pub(crate) fn should_show_sidebar_topics(row: &BotSidebarRowView, total_bots: usize) -> bool {
    row.topics_supported
        && !row.topics.is_empty()
        && (row.active
            || total_bots == 1
            || row.topics.iter().any(|t| !t.is_home && !t.is_archived))
}

/// Returns topics visible in the sidebar sub-list: main chat first, followed by
/// unarchived side topics (plus an archived topic if it is currently active).
pub(crate) fn sidebar_visible_topics(topics: &[BotDirectTopicView]) -> Vec<BotDirectTopicView> {
    let mut main = Vec::new();
    let mut side = Vec::new();
    for topic in topics {
        if topic.is_home {
            main.push(topic.clone());
        } else if !topic.is_archived || topic.is_active {
            side.push(topic.clone());
        }
    }
    main.extend(side);
    main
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
                                    surface::round_button(
                                        icon!("circle-question-mark"),
                                        copy::text("Needs you", "待你确认", "待你確認"),
                                        move || on_open_needs_you(),
                                    )
                                    .bg(theme::header_pane)
                                    .shadow(theme::floating_pane_shadow())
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
/// header pill as soon as messages appear.
pub(crate) fn bot_chat_identity_overlay(
    host: BotChatBannerHost,
    active_session: Signal<Option<String>>,
    empty_hero: Memo<bool>,
    transcript_bounds: Signal<Option<(f32, f32)>>,
) -> impl IntoElement {
    let banner = host.banner;
    let render_avatar = host.render_avatar.clone();
    let on_open_activity = host.on_open_activity.clone();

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
                    button()
                        .test_id("mobile-bot-chat-header-avatar")
                        .mt(px(-4.0))
                        // Expand hit area down over the hero Bot name when centered,
                        // and keep it strictly inside the 76px header band when docked.
                        .pb(move || if empty_hero.get() { px(32.0) } else { px(0.0) })
                        .flex_col()
                        .items_center()
                        .justify_start()
                        .active(|style| style.opacity(0.72))
                        .bind_translate_y(&group_y)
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
                                if let Some(id) =
                                    banner.with_untracked(|b| b.as_ref().map(|v| v.bot_id.clone()))
                                {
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
                        )
                        .child(
                            view()
                                .mt(px(-20.0))
                                .h(px(26.0))
                                .w(move || {
                                    if show_docked_pill.get() {
                                        px(164.0)
                                    } else {
                                        px(260.0)
                                    }
                                })
                                .relative()
                                .items_center()
                                .justify_center()
                                .bind_translate_y(&label_y)
                                .child(when(
                                    move || show_docked_pill.get(),
                                    move || {
                                        view()
                                            .test_id("mobile-bot-chat-header-pill")
                                            .h(px(22.0))
                                            .px(px(10.0))
                                            .max_w(px(164.0))
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(5.0))
                                            .rounded_full()
                                            .bg(theme::header_pane)
                                            .shadow(theme::floating_pane_shadow())
                                            .bind_opacity(&pill_opacity)
                                            .child(when(
                                                move || {
                                                    banner.with(|b| {
                                                        b.as_ref().is_some_and(|v| {
                                                            v.needs_you_count > 0
                                                                || v.is_paused
                                                                || v.active_worker_count > 0
                                                        })
                                                    })
                                                },
                                                move || {
                                                    view()
                                                        .size(px(6.0))
                                                        .rounded_full()
                                                        .flex_shrink_0()
                                                        .bg(move || {
                                                            banner.with(|b| match b.as_ref() {
                                                                Some(v)
                                                                    if v.needs_you_count > 0 =>
                                                                {
                                                                    theme::accent_yellow()
                                                                }
                                                                Some(v) if v.is_paused => {
                                                                    theme::text_muted()
                                                                }
                                                                Some(v)
                                                                    if v.active_worker_count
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
                                                .min_w(px(0.0))
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::foreground),
                                            )
                                    },
                                ))
                                .child(when(
                                    move || show_empty_copy.get(),
                                    move || {
                                        view()
                                            .absolute()
                                            .inset(px(0.0))
                                            .items_center()
                                            .justify_center()
                                            .pointer_events(PointerEvents::None)
                                            .bind_opacity(&hero_name_opacity)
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
                                    },
                                )),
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
                            .items_center()
                            .pointer_events(PointerEvents::None)
                            .bind_translate_y(&subtitle_y)
                            .bind_opacity(&subtitle_opacity)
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

/// Compact in-chat direct-topic bar rendered below the floating Bot header
/// whenever the user is viewing a side topic or the Bot has multiple active
/// direct topics. Lets users see the active topic at a glance, open the topic
/// switcher sheet, or start a new side topic in one tap.
pub fn bot_chat_topic_bar(
    host: BotChatBannerHost,
    on_open_topics: Rc<dyn Fn()>,
) -> impl IntoElement {
    let banner = host.banner;
    let busy = host.busy;
    let on_create_topic = host.on_create_topic.clone();

    when(
        move || banner.with(has_bot_chat_topic_bar),
        move || {
            let on_open_topics = on_open_topics.clone();
            let on_create_topic = on_create_topic.clone();
            view()
                .test_id("mobile-bot-chat-topic-bar")
                .w_full()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .pb(px(theme::SPACING_XS))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_XS))
                .child(
                    button()
                        .test_id("mobile-bot-chat-topic-pill")
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(36.0))
                        .px(px(theme::SPACING_MD))
                        .rounded(px(14.0))
                        .bg(theme::block_surface)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_XS))
                        .active(|style| style.opacity(0.7))
                        .accessibility_label(copy::text("Switch topic", "切换话题", "切換話題"))
                        .on_press(move || {
                            crate::motion::tick();
                            on_open_topics();
                        })
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(dynamic(move || {
                                    let is_home = banner.with(|b| {
                                        b.as_ref().is_none_or(|v| v.active_topic_is_home)
                                    });
                                    svg(if is_home {
                                        icon!("message-square")
                                    } else {
                                        icon!("hash")
                                    })
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme::text_secondary)
                                }))
                                .child(
                                    text(move || {
                                        banner.with(|b| {
                                            let Some(v) = b.as_ref() else {
                                                return String::new();
                                            };
                                            if v.active_topic_is_home {
                                                copy::text("Main chat", "主聊", "主聊").to_owned()
                                            } else {
                                                let trimmed = v.active_topic_title.trim();
                                                if trimmed.is_empty() {
                                                    copy::text(
                                                        "Untitled topic",
                                                        "未命名旁聊",
                                                        "未命名旁聊",
                                                    )
                                                    .to_owned()
                                                } else {
                                                    trimmed.to_owned()
                                                }
                                            }
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                                )
                                .child(when(
                                    move || {
                                        banner.with(|b| {
                                            b.as_ref().is_some_and(|v| v.active_topic_is_archived)
                                        })
                                    },
                                    move || {
                                        surface::badge(
                                            copy::text("Archived", "已归档", "已封存"),
                                            theme::text_muted,
                                        )
                                    },
                                )),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(when(
                                    move || {
                                        banner
                                            .with(|b| b.as_ref().is_some_and(|v| v.topic_count > 1))
                                    },
                                    move || {
                                        text(move || {
                                            let count = banner.with(|b| {
                                                b.as_ref().map(|v| v.topic_count).unwrap_or(0)
                                            });
                                            format!("· {count}")
                                        })
                                        .text_size(px(theme::font_micro()))
                                        .text_color(theme::text_muted)
                                    },
                                ))
                                .child(
                                    svg(icon!("chevron-down"))
                                        .size(px(14.0))
                                        .flex_shrink_0()
                                        .text_color(theme::text_muted),
                                ),
                        ),
                )
                .child(
                    button()
                        .test_id("mobile-bot-chat-new-topic-button")
                        .accessibility_label(copy::text("New topic", "新建旁聊", "新增旁聊"))
                        .size(px(36.0))
                        .flex_shrink_0()
                        .rounded(px(14.0))
                        .bg(theme::block_surface)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.7))
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if let Some(bot_id) =
                                banner.with_untracked(|b| b.as_ref().map(|v| v.bot_id.clone()))
                            {
                                crate::motion::tick();
                                on_create_topic(&bot_id, None);
                            }
                        })
                        .child(
                            svg(icon!("plus"))
                                .size(px(15.0))
                                .text_color(theme::foreground),
                        ),
                )
        },
    )
}

/// Compact floating inline notice cards rendered below the Bot chat header ONLY
/// when there is actionable context (paused / quota notice, First Look checklist,
/// or inline authorization offer cards). Completely hidden during normal chat.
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

            view()
                .w_full()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .pb(px(theme::SPACING_XS))
                .gap(px(theme::SPACING_XS))
                // Archived direct-topic read-only notice with one-tap Restore
                .child(when(
                    move || banner.with(|b| b.as_ref().is_some_and(|v| v.active_topic_is_archived)),
                    move || {
                        let on_archive_topic = on_archive_topic.clone();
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
                                action::tonal(
                                    copy::text("Restore", "恢复", "恢復"),
                                    move || {
                                        if let Some((bot_id, sid)) = banner.with_untracked(|b| {
                                            b.as_ref().and_then(|v| {
                                                v.active_session_id
                                                    .clone()
                                                    .map(|sid| (v.bot_id.clone(), sid))
                                            })
                                        }) {
                                            on_archive_topic(&bot_id, &sid, false);
                                        }
                                    },
                                )
                                .test_id("mobile-bot-archived-topic-restore")
                                .h(px(theme::SEGMENT_HEIGHT))
                                .disabled(move || busy.get()),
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
) -> (String, Vec<BotDirectTopicView>) {
    let Some(bot_id) = bot_id else {
        return (String::new(), Vec::new());
    };
    if let Some(row) = sidebar_bots.iter().find(|row| row.bot_id == bot_id) {
        return (row.name.clone(), row.topics.clone());
    }
    if let Some(view) = banner.filter(|view| view.bot_id == bot_id) {
        return (view.bot_name.clone(), view.topics.clone());
    }
    (String::new(), Vec::new())
}

#[allow(clippy::too_many_arguments)]
fn bot_topic_sheet_row(
    topic: ReadSignal<BotDirectTopicView>,
    busy: Signal<bool>,
    on_select: BotSelectTopicCallback,
    on_request_rename: BotTopicRenameRequestCallback,
    on_archive: BotArchiveTopicCallback,
) -> impl IntoElement {
    let bot_id = topic.with_untracked(|t| t.bot_id.clone());
    let session_id = topic.with_untracked(|t| t.session_id.clone());
    let is_home = topic.with_untracked(|t| t.is_home);

    let row_test_id = format!("mobile-bot-topic-sheet-row-{session_id}");
    let rename_test_id = format!("mobile-bot-topic-rename-{session_id}");
    let archive_test_id = format!("mobile-bot-topic-archive-{session_id}");
    let unarchive_test_id = format!("mobile-bot-topic-unarchive-{session_id}");

    let select_bot = bot_id.clone();
    let select_session = session_id.clone();
    let rename_bot = bot_id.clone();
    let rename_session = session_id.clone();
    let archive_bot = bot_id.clone();
    let archive_session = session_id.clone();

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
                let rename_bot = rename_bot.clone();
                let rename_session = rename_session.clone();
                let archive_bot = archive_bot.clone();
                let archive_session = archive_session.clone();
                let rename_test_id = rename_test_id.clone();
                let archive_test_id = archive_test_id.clone();
                let unarchive_test_id = unarchive_test_id.clone();

                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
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
                            ),
                    )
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
            },
        ))
}

/// Bottom sheet for switching between a Bot's main chat and parallel side topics,
/// creating a new side topic, renaming side topics, and archiving/restoring them.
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
        computed(move || resolved.with(|(_, topics)| partition_direct_topics(topics)));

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
                                let name = resolved.with(|(name, _)| name.clone());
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
                    .child(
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
                        .disabled(move || busy.get()),
                    ),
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
                                move |topic, _| {
                                    bot_topic_sheet_row(
                                        topic,
                                        busy,
                                        select_and_close.clone(),
                                        on_request_rename.clone(),
                                        on_archive_topic.clone(),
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
                                            sheet_card().child(each(
                                                move || {
                                                    partitioned
                                                        .with(|(_, archived)| archived.clone())
                                                },
                                                |topic| topic.session_id.clone(),
                                                move |topic, _| {
                                                    bot_topic_sheet_row(
                                                        topic,
                                                        busy,
                                                        select_and_close.clone(),
                                                        on_request_rename.clone(),
                                                        on_archive_topic.clone(),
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

/// Compact per-Bot direct-topics sub-list rendered beneath the horizontal Bot
/// strip inside the expanded sidebar `Bots` section.
fn bot_sidebar_topics_list(
    bots: Signal<Vec<BotSidebarRowView>>,
    on_select_topic: BotSelectTopicCallback,
    on_create_topic: BotCreateTopicCallback,
    on_long_press_topic: BotTopicLongPressCallback,
) -> impl IntoElement {
    let visible_bots = computed(move || {
        bots.with(|items| {
            let total = items.len();
            items
                .iter()
                .filter(|row| should_show_sidebar_topics(row, total))
                .cloned()
                .collect::<Vec<_>>()
        })
    });

    when(
        move || visible_bots.with(|items| !items.is_empty()),
        move || {
            let on_select_topic = on_select_topic.clone();
            let on_create_topic = on_create_topic.clone();
            let on_long_press_topic = on_long_press_topic.clone();

            view()
                .test_id("mobile-sidebar-bot-topics")
                .w_full()
                .flex_col()
                .gap(px(theme::SPACING_XS))
                .px(px(theme::SIDEBAR_LIST_PADDING))
                .pt(px(2.0))
                .child(each(
                    move || visible_bots.get(),
                    |row| row.bot_id.clone(),
                    move |row, _| {
                        let bot_id = row.with_untracked(|r| r.bot_id.clone());
                        let create_bot_id = bot_id.clone();
                        let new_topic_test_id = format!("mobile-sidebar-bot-new-topic-{bot_id}");
                        let group_test_id = format!("mobile-sidebar-bot-topics-{bot_id}");
                        let on_select_topic = on_select_topic.clone();
                        let on_create_topic = on_create_topic.clone();
                        let on_long_press_topic = on_long_press_topic.clone();

                        view()
                            .test_id(&group_test_id)
                            .w_full()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                view()
                                    .w_full()
                                    .min_h(px(28.0))
                                    .pl(px(theme::SIDEBAR_ROW_INSET))
                                    .pr(px(4.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(theme::SPACING_XS))
                                    .child(
                                        text(move || row.with(|r| r.name.clone()))
                                            .truncate()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .text_size(px(theme::font_micro()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::sidebar_text_muted),
                                    )
                                    .child(
                                        button()
                                            .test_id(&new_topic_test_id)
                                            .accessibility_label(copy::text(
                                                "New topic",
                                                "新建旁聊",
                                                "新增旁聊",
                                            ))
                                            .h(px(28.0))
                                            .min_w(px(28.0))
                                            .px(px(6.0))
                                            .flex_shrink_0()
                                            .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                            .items_center()
                                            .justify_center()
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                crate::motion::tick();
                                                on_create_topic(&create_bot_id, None);
                                            })
                                            .child(
                                                svg(icon!("plus"))
                                                    .size(px(13.0))
                                                    .text_color(theme::sidebar_text_muted),
                                            ),
                                    ),
                            )
                            .child(each(
                                move || row.with(|r| sidebar_visible_topics(&r.topics)),
                                |topic| topic.session_id.clone(),
                                move |topic, _| {
                                    let topic_bot_id = topic.with_untracked(|t| t.bot_id.clone());
                                    let topic_session_id =
                                        topic.with_untracked(|t| t.session_id.clone());
                                    let is_home = topic.with_untracked(|t| t.is_home);
                                    let topic_label = topic.with_untracked(bot_topic_display_title);
                                    let row_test_id =
                                        format!("mobile-sidebar-bot-topic-{topic_session_id}");
                                    let on_select = on_select_topic.clone();
                                    let on_long_press = on_long_press_topic.clone();

                                    view()
                                        .test_id(&row_test_id)
                                        .role(AccessibilityRole::Button)
                                        .label(topic_label)
                                        .focusable(true)
                                        .w_full()
                                        .min_h(px(38.0))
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
                                        .active(|style| style.bg(theme::row_pressed_bg()))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            on_select(&topic_bot_id, &topic_session_id);
                                        })
                                        .on_long_press(move |event: &PressEvent| {
                                            crate::motion::tick();
                                            let snapshot = topic.get_untracked();
                                            on_long_press(&snapshot, event.page_position.y.0);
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
                                                                    let count = topic
                                                                        .with(|t| t.unread_count);
                                                                    if count > 99 {
                                                                        "99+".to_owned()
                                                                    } else {
                                                                        count.to_string()
                                                                    }
                                                                })
                                                                .text_size(px(10.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(
                                                                    theme::primary_foreground,
                                                                ),
                                                            )
                                                    },
                                                ))
                                                .child(when(
                                                    move || {
                                                        topic.with(|t| {
                                                            t.pending_attention_count > 0
                                                                || t.is_running
                                                        })
                                                    },
                                                    move || {
                                                        view().size(px(7.0)).rounded_full().bg(
                                                            move || {
                                                                if topic.with(|t| {
                                                                    t.pending_attention_count > 0
                                                                }) {
                                                                    theme::accent_yellow()
                                                                } else {
                                                                    theme::accent_green()
                                                                }
                                                            },
                                                        )
                                                    },
                                                )),
                                        )
                                },
                            ))
                    },
                ))
        },
    )
}

/// Horizontal animated `Bots` strip rendered above `Projects` inside the mobile
/// sidebar drawer. Hidden completely when the user has not created any Bots yet.
///
/// Supports tap to open a Bot chat, long-press to lift a context action menu,
/// long-press + horizontal drag to reorder Bots, collapsing the strip into
/// compact shrunken avatars tucked onto the right of the header row, and
/// direct-topic switching/creation/management underneath.
#[allow(clippy::too_many_arguments)]
pub fn bot_sidebar_section(
    bots: Signal<Vec<BotSidebarRowView>>,
    needs_you_count: Signal<usize>,
    collapsed: Signal<bool>,
    on_toggle_collapsed: Rc<dyn Fn()>,
    render_avatar: Option<BotAvatarRenderer>,
    armed_menu_key: Rc<dyn Fn() -> Option<String>>,
    on_dismiss_menu: Rc<dyn Fn()>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_long_press_bot: BotSidebarLongPressCallback,
    on_reorder_bot: BotReorderCallback,
    on_open_needs_you: Rc<dyn Fn()>,
    on_select_topic: BotSelectTopicCallback,
    on_create_topic: BotCreateTopicCallback,
    on_long_press_topic: BotTopicLongPressCallback,
) -> impl IntoElement {
    let drag: Signal<Option<BotStripDrag>> = signal(None);

    when(
        move || bots.with(|items| !items.is_empty()),
        move || {
            let render_avatar_collapsed = render_avatar.clone();
            let render_avatar_expanded = render_avatar.clone();
            let armed_menu_key = armed_menu_key.clone();
            let on_dismiss_menu = on_dismiss_menu.clone();
            let on_select_bot_collapsed = on_select_bot.clone();
            let on_select_bot_expanded = on_select_bot.clone();
            let on_long_press_bot = on_long_press_bot.clone();
            let on_reorder_bot = on_reorder_bot.clone();
            let on_open_needs_you = on_open_needs_you.clone();
            let on_toggle_collapsed_btn = on_toggle_collapsed.clone();
            let on_toggle_collapsed_overflow = on_toggle_collapsed.clone();
            let on_select_topic = on_select_topic.clone();
            let on_create_topic = on_create_topic.clone();
            let on_long_press_topic = on_long_press_topic.clone();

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
                                    move || collapsed.get(),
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
                                                    if collapsed.get() {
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
                                .child(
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
                                        })),
                                ),
                        ),
                )
                .child(when(move || !collapsed.get(), move || {
                    let render_avatar = render_avatar_expanded.clone();
                    let armed_menu_key = armed_menu_key.clone();
                    let on_dismiss_menu = on_dismiss_menu.clone();
                    let on_select_bot = on_select_bot_expanded.clone();
                    let on_long_press_bot = on_long_press_bot.clone();
                    let on_reorder_bot = on_reorder_bot.clone();
                    let on_select_topic = on_select_topic.clone();
                    let on_create_topic = on_create_topic.clone();
                    let on_long_press_topic = on_long_press_topic.clone();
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
                                            move || bots.get(),
                                            |row| row.bot_id.clone(),
                                            move |row, _| {
                                                let bot_id =
                                                    row.with_untracked(|r| r.bot_id.clone());
                                                let menu_key = format!("bot:{bot_id}");
                                                let render_avatar = render_avatar.clone();
                                                let armed_menu_key = armed_menu_key.clone();
                                                let on_dismiss_menu = on_dismiss_menu.clone();
                                                let on_select = on_select_bot.clone();
                                                let on_long_press = on_long_press_bot.clone();
                                                let on_reorder = on_reorder_bot.clone();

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
                                                    .child(
                                                        // Borderless tinted avatar stage
                                                        view()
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
                                                                    48.0,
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
                                                            )),
                                                    )
                                                    .child(
                                                        text(move || row.with(|r| r.name.clone()))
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
                                                    )
                                            },
                                        )),
                                ),
                        )
                        .child(bot_sidebar_topics_list(
                            bots,
                            on_select_topic,
                            on_create_topic,
                            on_long_press_topic,
                        ))
                }))
        },
    )
}

/// Corner radius for standalone Bot chat IM bubbles, matching Desktop `bot-ui`.
const BOT_BUBBLE_RADIUS: f32 = 19.0;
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
            if has_edge_marks.get() {
                px(BOT_REACTION_HANG + 2.0)
            } else {
                px(0.0)
            }
        })
        .child(
            view()
                .max_w(relative(0.86))
                .relative()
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
                            on_activate_inline_token,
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
                                        == Some(crate::screens::session::MessageDelivery::Resend)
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
                )),
        )
        .child(when(
            move || !attachments.with(|items| items.is_empty()),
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
    clock: crate::ui::activity::ActivityClock,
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
                .max_w(relative(0.86))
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
                .px(px(surface::ROW_INSET))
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
                        move |view| {
                            view.selectable(true).streaming_caret(when(
                                move || {
                                    streaming.get()
                                        && !crate::motion::reduce_motion()
                                        && !paced_body.with(String::is_empty)
                                },
                                move || crate::ui::activity::streaming_caret(clock, theme::primary),
                            ))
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
                .max_w(relative(0.86))
                .rounded(px(BOT_BUBBLE_RADIUS))
                .style_when(
                    move || same_as_prev.get(),
                    |style| style.rounded_tl(px(BOT_BUBBLE_GROUPED_RADIUS)),
                )
                .rounded_bl(px(BOT_BUBBLE_TAIL_RADIUS))
                .bg(theme::block_surface)
                .px(px(surface::ROW_INSET))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_banner() -> BotChatBannerView {
        BotChatBannerView {
            bot_id: "bot-1".to_string(),
            bot_name: "Nova".to_string(),
            expression_label: "Idle".to_string(),
            is_paused: false,
            authority_host_label: "mac-mini".to_string(),
            is_headless_server: false,
            avatar_svg: None,
            active_worker_count: 0,
            needs_you_count: 0,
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
        assert!(!has_bot_chat_topic_bar(&Some(idle.clone())));
        assert!(!has_bot_chat_strip(&Some(idle)));
        assert!(!has_bot_chat_notices(&None));
    }

    #[test]
    fn topic_bar_shows_for_side_topics_or_multiple_topics_when_supported() {
        let mut single_home = sample_banner();
        assert!(!has_bot_chat_topic_bar(&Some(single_home.clone())));

        single_home.topic_count = 2;
        assert!(has_bot_chat_topic_bar(&Some(single_home.clone())));
        assert!(has_bot_chat_strip(&Some(single_home.clone())));

        let mut side_topic = sample_banner();
        side_topic.active_topic_is_home = false;
        side_topic.active_topic_title = "Release triage".to_string();
        assert!(has_bot_chat_topic_bar(&Some(side_topic.clone())));

        // Older hosts without direct-topic RPCs hide the topic bar even if fields vary.
        side_topic.topics_supported = false;
        assert!(!has_bot_chat_topic_bar(&Some(side_topic)));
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
        assert_eq!(bot_topic_display_title(&side_unnamed), "Untitled topic");

        copy::set_preference(copy::LanguagePreference::SimplifiedChinese);
        assert_eq!(bot_topic_display_title(&home), "主聊");
        assert_eq!(bot_topic_display_title(&side_unnamed), "未命名旁聊");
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

        // Sidebar hides non-active archived side topics, keeps main chat + unarchived side topics.
        let visible = sidebar_visible_topics(&[side_named, side_archived, home]);
        let visible_ids: Vec<&str> = visible.iter().map(|t| t.session_id.as_str()).collect();
        assert_eq!(visible_ids, vec!["home-1", "side-1"]);
    }

    #[test]
    fn should_show_sidebar_topics_respects_support_active_and_side_topics() {
        let home = sample_topic("home-1", "Main chat", true, false, false);
        let side = sample_topic("side-1", "Release", false, false, false);
        let archived = sample_topic("side-2", "Old", false, true, false);

        let base_row = BotSidebarRowView {
            bot_id: "bot-1".to_string(),
            name: "Nova".to_string(),
            avatar_svg: None,
            expression_label: "Idle".to_string(),
            active_workers: 0,
            needs_you_count: 0,
            unread_count: 0,
            is_running: false,
            is_paused: false,
            active: false,
            topics_supported: true,
            topics: vec![home.clone()],
        };

        // Single Bot with topics supported shows its topics section (with + New topic).
        assert!(should_show_sidebar_topics(&base_row, 1));
        // Inactive Bot among multiple Bots with only main chat stays compact.
        assert!(!should_show_sidebar_topics(&base_row, 2));

        // Active Bot among multiple Bots expands its topics.
        let mut active_row = base_row.clone();
        active_row.active = true;
        assert!(should_show_sidebar_topics(&active_row, 2));

        // Inactive Bot with an unarchived side topic expands its topics; archived-only does not.
        let mut with_side = base_row.clone();
        with_side.topics.push(side);
        assert!(should_show_sidebar_topics(&with_side, 2));

        let mut with_archived = base_row.clone();
        with_archived.topics.push(archived);
        assert!(!should_show_sidebar_topics(&with_archived, 2));

        // Unsupported host never renders sidebar topics.
        let mut unsupported = active_row;
        unsupported.topics_supported = false;
        assert!(!should_show_sidebar_topics(&unsupported, 1));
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
}
