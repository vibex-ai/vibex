//! Full-screen mobile Bot Detail page aligned with Desktop's Bot Inspector
//! (`Details` / `Library` / `Computer`). Opened by tapping the Bot's avatar in
//! Bot chat or from the sidebar Bot long-press menu; dismissed via the top-left
//! `×` button or system back gesture.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    copy,
    screens::{
        bot_chat::{BotAvatarRenderer, BotPauseCallback, render_bot_avatar},
        needs_you_inbox::{NeedsYouCardView, SnoozeUntilCallback},
    },
    theme,
    ui::{action, field, surface},
};

/// One delegated Worktree Worker row inside the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotWorkerRowView {
    pub delegation_id: String,
    pub title: String,
    pub status: String,
    pub child_session_id: Option<String>,
    pub human_controlled: bool,
}

/// One open BotItem row inside the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotItemRowView {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub status: String,
}

/// One pending scheduled wait row inside the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotWaitRowView {
    pub id: String,
    pub prompt: String,
    pub due_label: String,
}

/// One scheduled routine row inside the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoutineRowView {
    pub id: String,
    pub title: String,
    pub schedule: String,
    pub enabled: bool,
}

/// One project authorization toggle row inside the `Computer` tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotAuthorizedProjectRowView {
    pub project_id: String,
    pub name: String,
    pub root_path: String,
    pub authorized: bool,
}

/// One Bot-managed project session row inside the `Computer` tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotManagedSessionRowView {
    pub session_id: String,
    pub title: String,
    pub project_name: String,
    pub custody_label: String,
    pub is_paused_by_human: bool,
}

/// One Bot topic memory file inside the `Library` tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotMemoryTopicRowView {
    pub slug: String,
    pub title: String,
    pub lines: usize,
    pub kib: usize,
}

/// One recent memory journal entry inside the `Library` tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotMemoryJournalRowView {
    pub id: String,
    pub action: String,
    pub summary: String,
}

/// Dual-section 24-hour `Today` digest summary for mobile Bot Detail (`P2-T02`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotTodaySummaryView {
    pub delivered: Vec<String>,
    pub blockers: Vec<String>,
}

/// One proactive `Up next` suggestion row inside mobile Bot Detail (`P2-T08`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotUpNextRowView {
    pub id: String,
    pub title: String,
    pub detail: String,
}

/// Memory + workspace snapshot for the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotMemorySummaryView {
    pub home_dir: String,
    pub global_lines: usize,
    pub global_max_lines: usize,
    pub global_kib: usize,
    pub global_max_kib: usize,
    pub has_soul_drift: bool,
    pub excerpt: String,
    pub soul_excerpt: String,
    pub topics: Vec<BotMemoryTopicRowView>,
    pub recent_journal: Vec<BotMemoryJournalRowView>,
    pub look_around_enabled: bool,
    pub look_around_interval_minutes: u32,
}

/// One multi-Bot collaboration room row inside the mobile Bot Detail page (`P3-T02`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomRowView {
    pub id: String,
    pub title: String,
    pub member_count: usize,
    pub lead_name: String,
    pub last_addressed_name: Option<String>,
}

/// Compact summary of the latest cross-session DREAM distillation scan (`P3-T02`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotDreamSummaryView {
    pub scanned_sessions: usize,
    pub candidate_count: usize,
    pub applied_count: usize,
}

/// Active tab inside the mobile Bot Detail page's 3-tab Desktop-aligned bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotDetailTab {
    Details,
    Library,
    Computer,
}

pub type BotProjectAuthCallback = Rc<dyn Fn(&str, bool)>;
pub type BotForgetMemoryCallback = Rc<dyn Fn(&str)>;

/// Callbacks and reactive state for the mobile Bot Detail page.
#[derive(Clone)]
pub struct BotActivityHost {
    pub open: Signal<bool>,
    pub bot_id: Signal<SharedString>,
    pub bot_name: Signal<SharedString>,
    pub avatar_svg: Signal<Option<String>>,
    pub expression_label: Signal<SharedString>,
    pub description: Signal<SharedString>,
    pub is_paused: Signal<bool>,
    pub authority_host_label: Signal<SharedString>,
    pub is_headless_server: Signal<bool>,
    pub runtime_summary: Signal<SharedString>,
    pub autonomy_label: Signal<SharedString>,
    pub reply_style_label: Signal<SharedString>,
    pub execution_policy_label: Signal<SharedString>,
    pub routines: Signal<Vec<BotRoutineRowView>>,
    pub waits: Signal<Vec<BotWaitRowView>>,
    pub authorized_projects: Signal<Vec<BotAuthorizedProjectRowView>>,
    pub managed_sessions: Signal<Vec<BotManagedSessionRowView>>,
    pub needs_you: Signal<Vec<NeedsYouCardView>>,
    pub today: Signal<BotTodaySummaryView>,
    pub today_collapsed: Signal<bool>,
    pub workers: Signal<Vec<BotWorkerRowView>>,
    pub items: Signal<Vec<BotItemRowView>>,
    pub suggestions: Signal<Vec<BotUpNextRowView>>,
    pub rooms: Signal<Vec<BotRoomRowView>>,
    pub dream: Signal<BotDreamSummaryView>,
    pub memory: Signal<BotMemorySummaryView>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_toggle_pause: BotPauseCallback,
    pub on_start_fresh: Rc<dyn Fn(&str)>,
    pub on_new_thread: Rc<dyn Fn(&str)>,
    pub on_open_worker_session: Rc<dyn Fn(&str)>,
    pub on_open_worker_diff: Rc<dyn Fn(&str)>,
    pub on_dismiss_item: Rc<dyn Fn(&str)>,
    pub on_cancel_wait: Rc<dyn Fn(&str)>,
    pub on_start_suggestion: Rc<dyn Fn(&str)>,
    pub on_dismiss_suggestion: Rc<dyn Fn(&str)>,
    pub on_toggle_look_around: Rc<dyn Fn(bool)>,
    pub on_forget_memory: BotForgetMemoryCallback,
    pub on_toggle_project_auth: BotProjectAuthCallback,
    pub on_resume_managed_session: Rc<dyn Fn(&str)>,
    pub on_release_managed_session: Rc<dyn Fn(&str)>,
    pub on_open_needs_you_session: Rc<dyn Fn(&str)>,
    pub on_approve_needs_you: Rc<dyn Fn(&str)>,
    pub on_snooze_needs_you: Rc<dyn Fn(&str)>,
    pub on_snooze_needs_you_until: Option<SnoozeUntilCallback>,
    pub on_dismiss_needs_you: Rc<dyn Fn(&str)>,
    pub on_close: Rc<dyn Fn()>,
}

pub fn bot_activity(host: BotActivityHost) -> impl IntoElement {
    let open = host.open;
    let active_tab = signal(BotDetailTab::Details);
    let forget_query = signal(String::new());

    when(
        move || open.get(),
        move || {
            let host = host.clone();
            let bot_id = host.bot_id;
            let bot_name = host.bot_name;
            let avatar_svg = host.avatar_svg;
            let expression_label = host.expression_label;
            let description = host.description;
            let is_paused = host.is_paused;
            let needs_you = host.needs_you;
            let busy = host.busy;
            let error = host.error;
            let render_avatar = host.render_avatar.clone();
            let on_close = host.on_close.clone();
            let on_refresh = host.on_refresh.clone();
            let on_toggle_pause = host.on_toggle_pause.clone();
            let on_start_fresh = host.on_start_fresh.clone();
            let on_new_thread = host.on_new_thread.clone();

            view()
                .absolute()
                .inset_0()
                .z_index(25)
                .bg(theme::block_page_adaptive())
                .flex_col()
                .test_id("bot-detail-page")
                // Top navigation bar: circular close on left, circular refresh on right.
                .child(
                    view().w_full().flex_shrink_0().pt_safe_area().child(
                        view()
                            .w_full()
                            .h(px(theme::HEADER_HEIGHT))
                            .px(px(theme::SPACING_MD))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                surface::round_button(
                                    icon!("x"),
                                    copy::text("Close", "关闭", "關閉"),
                                    move || {
                                        open.set(false);
                                        on_close();
                                    },
                                )
                                .test_id("bot-detail-close")
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow()),
                            )
                            .child(
                                surface::round_button(
                                    icon!("refresh"),
                                    copy::text("Refresh", "刷新", "重新整理"),
                                    {
                                        let on_refresh = on_refresh.clone();
                                        move || on_refresh()
                                    },
                                )
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow())
                                .disabled(move || busy.get()),
                            ),
                    ),
                )
                // Main scrollable contact-sheet detail column
                .child(
                    scroll().flex_1().min_h(px(0.0)).w_full().child(
                        view()
                            .w_full()
                            .px(px(theme::SPACING_XL))
                            .pb(px(theme::SPACING_XL * 2.0))
                            .gap(px(theme::SPACING_LG))
                            // Centered interactive Bot avatar hero
                            .child(
                                view()
                                    .w_full()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .pt(px(theme::SPACING_XS))
                                    .child(dynamic(move || {
                                        let id = bot_id.get().to_string();
                                        let fallback = avatar_svg.get();
                                        render_bot_avatar(
                                            &render_avatar,
                                            &id,
                                            fallback.as_deref(),
                                            84.0,
                                            true,
                                        )
                                    }))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(theme::SPACING_SM))
                                            .child(
                                                text(move || bot_name.get().to_string())
                                                    .truncate()
                                                    .text_size(px(22.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(
                                                view()
                                                    .h(px(22.0))
                                                    .px(px(9.0))
                                                    .rounded_full()
                                                    .items_center()
                                                    .justify_center()
                                                    .bg(move || {
                                                        if is_paused.get() {
                                                            theme::fill()
                                                        } else {
                                                            theme::accent_green().opacity(0.14)
                                                        }
                                                    })
                                                    .child(
                                                        text(move || {
                                                            if is_paused.get() {
                                                                copy::text(
                                                                    "Paused",
                                                                    "已暂停",
                                                                    "已暫停",
                                                                )
                                                                .to_owned()
                                                            } else {
                                                                let label = expression_label.get();
                                                                if label.is_empty() {
                                                                    copy::text(
                                                                        "Active", "在线", "在線",
                                                                    )
                                                                    .to_owned()
                                                                } else {
                                                                    label.to_string()
                                                                }
                                                            }
                                                        })
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(move || {
                                                            if is_paused.get() {
                                                                theme::text_muted()
                                                            } else {
                                                                theme::accent_green()
                                                            }
                                                        }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        text(move || {
                                            let desc = description.get();
                                            if desc.is_empty() {
                                                copy::text(
                                                    "Specialist Bot",
                                                    "专属助手 Bot",
                                                    "專屬助手 Bot",
                                                )
                                                .to_owned()
                                            } else {
                                                desc.to_string()
                                            }
                                        })
                                        .text_center()
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                    )
                                    // 4-tile borderless quick-action bar (aligned with Desktop Inspector hero)
                                    .child(
                                        view()
                                            .w_full()
                                            .pt(px(theme::SPACING_XS))
                                            .flex_row()
                                            .gap(px(theme::SPACING_SM))
                                            .child(hero_action_tile(
                                                "bot-detail-hero-pause",
                                                icon!("pause"),
                                                move || {
                                                    if is_paused.get() {
                                                        copy::text("Resume", "恢复", "恢復")
                                                            .to_owned()
                                                    } else {
                                                        copy::text("Pause", "暂停", "暫停")
                                                            .to_owned()
                                                    }
                                                },
                                                busy,
                                                {
                                                    let on_toggle_pause = on_toggle_pause.clone();
                                                    move || {
                                                        let id = bot_id.get_untracked().to_string();
                                                        if !id.is_empty() {
                                                            on_toggle_pause(
                                                                &id,
                                                                !is_paused.get_untracked(),
                                                            );
                                                        }
                                                    }
                                                },
                                            ))
                                            .child(hero_action_tile(
                                                "bot-detail-hero-new-chat",
                                                icon!("chat-alt-add"),
                                                move || {
                                                    copy::text("New chat", "新对话", "新對話")
                                                        .to_owned()
                                                },
                                                busy,
                                                {
                                                    let on_start_fresh = on_start_fresh.clone();
                                                    move || {
                                                        let id = bot_id.get_untracked().to_string();
                                                        if !id.is_empty() {
                                                            on_start_fresh(&id);
                                                            open.set(false);
                                                        }
                                                    }
                                                },
                                            ))
                                            .child(hero_action_tile(
                                                "bot-detail-hero-thread",
                                                icon!("message-square"),
                                                move || {
                                                    copy::text("Thread", "新主题", "新主題")
                                                        .to_owned()
                                                },
                                                busy,
                                                {
                                                    let on_new_thread = on_new_thread.clone();
                                                    move || {
                                                        let id = bot_id.get_untracked().to_string();
                                                        if !id.is_empty() {
                                                            on_new_thread(&id);
                                                            open.set(false);
                                                        }
                                                    }
                                                },
                                            ))
                                            .child(hero_action_tile(
                                                "bot-detail-hero-refresh",
                                                icon!("refresh"),
                                                move || {
                                                    copy::text("Refresh", "刷新", "重新整理")
                                                        .to_owned()
                                                },
                                                busy,
                                                move || on_refresh(),
                                            )),
                                    ),
                            )
                            // Borderless 3-tab segmented bar matching Desktop Inspector:
                            // Details / Library / Computer
                            .child(segmented_tab_bar(active_tab, needs_you))
                            // Inline error banner if last Bot RPC failed
                            .child(when(
                                move || error.with(Option::is_some),
                                move || {
                                    view()
                                        .w_full()
                                        .p(px(theme::SPACING_MD))
                                        .rounded(px(theme::RADIUS_GROUP))
                                        .bg(theme::accent_red().opacity(0.12))
                                        .child(
                                            text(move || {
                                                error
                                                    .get()
                                                    .map(|s| s.to_string())
                                                    .unwrap_or_default()
                                            })
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::accent_red),
                                        )
                                },
                            ))
                            // Active tab body
                            .child(dynamic(move || match active_tab.get() {
                                BotDetailTab::Details => details_tab(host.clone()).into_element(),
                                BotDetailTab::Library => {
                                    library_tab(host.clone(), forget_query).into_element()
                                }
                                BotDetailTab::Computer => computer_tab(host.clone()).into_element(),
                            })),
                    ),
                )
        },
    )
}

fn hero_action_tile(
    test_id: &'static str,
    glyph: ImageSrc,
    label: impl Fn() -> String + 'static,
    busy: Signal<bool>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label = Rc::new(label);
    let label_for_a11y = label.clone();
    button()
        .test_id(test_id)
        .flex_1()
        .min_w(px(0.0))
        .py(px(10.0))
        .px(px(6.0))
        .rounded(px(16.0))
        .bg(theme::block_surface)
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .active(|style| style.opacity(0.7))
        .disabled(move || busy.get())
        .accessibility_label(move || SharedString::from(label_for_a11y()))
        .on_press(on_press)
        .child(
            svg(glyph)
                .size(px(18.0))
                .flex_shrink_0()
                .text_color(theme::foreground),
        )
        .child(
            text(move || label())
                .truncate()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_secondary),
        )
}

fn segmented_tab_bar(
    active_tab: Signal<BotDetailTab>,
    needs_you: Signal<Vec<NeedsYouCardView>>,
) -> impl IntoElement {
    view()
        .w_full()
        .h(px(44.0))
        .p(px(4.0))
        .rounded_full()
        .bg(theme::block_surface)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tab_segment(
            active_tab,
            BotDetailTab::Details,
            "bot-detail-tab-details",
            copy::text("Details", "详情", "詳情"),
            move || needs_you.with(Vec::len),
        ))
        .child(tab_segment(
            active_tab,
            BotDetailTab::Library,
            "bot-detail-tab-library",
            copy::text("Library", "知识库", "知識庫"),
            || 0,
        ))
        .child(tab_segment(
            active_tab,
            BotDetailTab::Computer,
            "bot-detail-tab-computer",
            copy::text("Computer", "电脑", "電腦"),
            || 0,
        ))
}

fn tab_segment(
    active_tab: Signal<BotDetailTab>,
    tab: BotDetailTab,
    test_id: &'static str,
    label: &'static str,
    badge_count: impl Fn() -> usize + Copy + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .flex_1()
        .h_full()
        .rounded_full()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .active(|style| style.opacity(0.75))
        .accessibility_label(label)
        .bg(move || {
            if active_tab.get() == tab {
                theme::header_pane()
            } else {
                theme::fill().opacity(0.0)
            }
        })
        .style_when(
            move || active_tab.get() == tab,
            |style| style.shadow(theme::floating_pane_shadow()),
        )
        .on_press(move || active_tab.set(tab))
        .child(
            text(label)
                .truncate()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .style_when(
                    move || active_tab.get() == tab,
                    |style| style.font_weight(FontWeight::SEMIBOLD),
                )
                .text_color(move || {
                    if active_tab.get() == tab {
                        theme::foreground()
                    } else {
                        theme::text_muted()
                    }
                }),
        )
        .child(when(
            move || badge_count() > 0,
            move || {
                view()
                    .h(px(16.0))
                    .min_w(px(16.0))
                    .px(px(4.0))
                    .rounded_full()
                    .bg(theme::accent_yellow().opacity(0.2))
                    .items_center()
                    .justify_center()
                    .child(
                        text(move || badge_count().to_string())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::accent_yellow),
                    )
            },
        ))
}

/// Borderless tinted surface block used consistently across all Bot Detail sections.
fn detail_card() -> View {
    view()
        .w_full()
        .p(px(theme::SPACING_LG))
        .rounded(px(theme::RADIUS_GROUP))
        .bg(theme::block_surface)
        .gap(px(theme::SPACING_MD))
}

fn round_icon_badge(glyph: ImageSrc) -> View {
    view()
        .size(px(32.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(theme::fill)
        .items_center()
        .justify_center()
        .child(svg(glyph).size(px(15.0)).text_color(theme::text_secondary))
}

fn card_header_row(
    glyph: ImageSrc,
    title: impl IntoReactive<SharedString>,
    trailing: Option<AnyElement>,
) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(round_icon_badge(glyph))
        .child(
            text(title)
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
        .children(trailing)
}

fn tinted_pill(
    label: impl IntoReactive<SharedString>,
    fg: impl Fn() -> Hsla + Copy + 'static,
    bg: impl Fn() -> Hsla + Copy + 'static,
) -> View {
    view()
        .h(px(22.0))
        .px(px(9.0))
        .rounded_full()
        .bg(bg)
        .items_center()
        .justify_center()
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg),
        )
}

fn kv_row(label: &'static str, value: impl IntoReactive<SharedString>) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(theme::SPACING_MD))
        .child(
            text(label)
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_muted),
        )
        .child(
            text(value)
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_right()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        )
}

fn empty_hint(copy: &'static str) -> impl IntoElement {
    text(copy)
        .text_size(px(theme::font_caption()))
        .text_color(theme::text_muted)
}

// =========================================================================
// Tab 0 — Details (Agent & Model, Routines, Identity, Needs you, Items &
//         Waits, Up Next, Today (24h), Rooms)
// =========================================================================

fn details_tab(host: BotActivityHost) -> impl IntoElement {
    let runtime_summary = host.runtime_summary;
    let authority_host_label = host.authority_host_label;
    let is_headless_server = host.is_headless_server;
    let autonomy_label = host.autonomy_label;
    let reply_style_label = host.reply_style_label;
    let execution_policy_label = host.execution_policy_label;
    let routines = host.routines;
    let memory = host.memory;
    let needs_you = host.needs_you;
    let items = host.items;
    let waits = host.waits;
    let suggestions = host.suggestions;
    let today = host.today;
    let today_collapsed = host.today_collapsed;
    let rooms = host.rooms;
    let busy = host.busy;
    let on_toggle_look_around = host.on_toggle_look_around.clone();
    let on_dismiss_item = host.on_dismiss_item.clone();
    let on_cancel_wait = host.on_cancel_wait.clone();
    let on_start_suggestion = host.on_start_suggestion.clone();
    let on_dismiss_suggestion = host.on_dismiss_suggestion.clone();
    let on_open_needs_you = host.on_open_needs_you_session.clone();
    let on_approve_needs_you = host.on_approve_needs_you.clone();
    let on_snooze_needs_you = host.on_snooze_needs_you.clone();
    let _on_snooze_until = host.on_snooze_needs_you_until.clone();
    let on_dismiss_needs_you = host.on_dismiss_needs_you.clone();

    view()
        .w_full()
        .gap(px(theme::SPACING_MD))
        // 1. Needs you (surfaced prominently when pending approvals/decisions exist)
        .child(when(
            move || needs_you.with(|list| !list.is_empty()),
            move || {
                let on_open = on_open_needs_you.clone();
                let on_approve = on_approve_needs_you.clone();
                let on_snooze = on_snooze_needs_you.clone();
                let on_dismiss = on_dismiss_needs_you.clone();
                detail_card()
                    .child(card_header_row(
                        icon!("circle-question-mark"),
                        copy::text("Needs you", "待你确认", "待你確認"),
                        Some(
                            tinted_pill(
                                move || needs_you.with(|l| l.len().to_string()),
                                theme::accent_yellow,
                                move || theme::accent_yellow().opacity(0.16),
                            )
                            .into_element(),
                        ),
                    ))
                    .child(each(
                        move || needs_you.get(),
                        |card| card.id.clone(),
                        move |card, _| {
                            let on_open = on_open.clone();
                            let on_approve = on_approve.clone();
                            let on_snooze = on_snooze.clone();
                            let on_dismiss = on_dismiss.clone();
                            let card_id = card.with(|c| c.id.clone());
                            let session_id = card.with(|c| {
                                if c.target_session_id.is_empty() {
                                    None
                                } else {
                                    Some(c.target_session_id.clone())
                                }
                            });
                            let approve_id = card_id.clone();
                            let snooze_id = card_id.clone();
                            let dismiss_id = card_id.clone();

                            view()
                                .w_full()
                                .p(px(theme::SPACING_MD))
                                .rounded(px(theme::RADIUS_BUTTON))
                                .bg(theme::fill)
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    text(move || card.with(|c| c.title.clone()))
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(when(
                                    move || card.with(|c| !c.detail.is_empty()),
                                    move || {
                                        text(move || card.with(|c| c.detail.clone()))
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_secondary)
                                    },
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(theme::SPACING_XS))
                                        .children(session_id.map(move |sid| {
                                            let on_open = on_open.clone();
                                            action::tonal(
                                                copy::text("Open", "打开", "開啟"),
                                                move || on_open(&sid),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                        }))
                                        .child(
                                            action::solid(
                                                copy::text("Approve", "批准", "核准"),
                                                move || on_approve(&approve_id),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        )
                                        .child(
                                            action::tonal(
                                                copy::text("Snooze", "稍后", "稍後"),
                                                move || on_snooze(&snooze_id),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        )
                                        .child(
                                            action::tonal(
                                                copy::text("Dismiss", "忽略", "忽略"),
                                                move || on_dismiss(&dismiss_id),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        ),
                                )
                        },
                    ))
            },
        ))
        // 2. Agent & Model
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("bot"),
                    copy::text("Agent & Model", "Agent 与模型", "Agent 與模型"),
                    Some(
                        tinted_pill(
                            move || {
                                if is_headless_server.get() {
                                    copy::text("Server", "服务端", "伺服器").to_owned()
                                } else {
                                    copy::text("Local", "本机", "本機").to_owned()
                                }
                            },
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                .child(kv_row(
                    copy::text("Runtime", "运行模型", "執行模型"),
                    move || {
                        let summary = runtime_summary.get();
                        if summary.is_empty() {
                            copy::text("Default", "默认", "預設").to_owned()
                        } else {
                            summary.to_string()
                        }
                    },
                ))
                .child(kv_row(
                    copy::text("Authority", "托管主机", "託管主機"),
                    move || {
                        let host_label = authority_host_label.get();
                        if host_label.is_empty() {
                            copy::text("Local host", "本机主机", "本機主機").to_owned()
                        } else {
                            host_label.to_string()
                        }
                    },
                )),
        )
        // 3. Routines (Look Around + scheduled routines)
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("clock"),
                    copy::text("Routines", "例行任务", "例行任務"),
                    None,
                ))
                .child(
                    view()
                        .w_full()
                        .p(px(theme::SPACING_MD))
                        .rounded(px(theme::RADIUS_BUTTON))
                        .bg(theme::fill)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    text(copy::text("Look around", "定期巡检", "定期巡檢"))
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(move || {
                                        memory.with(|m| {
                                            if m.look_around_enabled {
                                                copy::fill(
                                                    "Every {mins} min",
                                                    "每 {mins} 分钟",
                                                    "每 {mins} 分鐘",
                                                    &[(
                                                        "mins",
                                                        m.look_around_interval_minutes.to_string(),
                                                    )],
                                                )
                                            } else {
                                                copy::text("Paused", "已关闭", "已關閉").to_owned()
                                            }
                                        })
                                    })
                                    .text_size(px(11.0))
                                    .text_color(theme::text_muted),
                                ),
                        )
                        .child(
                            action::tonal(
                                move || {
                                    if memory.with(|m| m.look_around_enabled) {
                                        copy::text("Pause", "关闭", "關閉").to_owned()
                                    } else {
                                        copy::text("Enable", "开启", "開啟").to_owned()
                                    }
                                },
                                {
                                    let on_toggle = on_toggle_look_around.clone();
                                    move || {
                                        let next =
                                            !memory.with_untracked(|m| m.look_around_enabled);
                                        on_toggle(next);
                                    }
                                },
                            )
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        ),
                )
                .child(when(
                    move || routines.with(|list| !list.is_empty()),
                    move || {
                        view().w_full().gap(px(theme::SPACING_XS)).child(each(
                            move || routines.get(),
                            |row| row.id.clone(),
                            move |row, _| {
                                view()
                                    .w_full()
                                    .p(px(theme::SPACING_MD))
                                    .rounded(px(theme::RADIUS_BUTTON))
                                    .bg(theme::fill)
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(theme::SPACING_SM))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .gap(px(2.0))
                                            .child(
                                                text(move || row.with(|r| r.title.clone()))
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(
                                                text(move || row.with(|r| r.schedule.clone()))
                                                    .truncate()
                                                    .text_size(px(11.0))
                                                    .text_color(theme::text_muted),
                                            ),
                                    )
                                    .child(tinted_pill(
                                        move || {
                                            if row.with(|r| r.enabled) {
                                                copy::text("On", "开启", "開啟").to_owned()
                                            } else {
                                                copy::text("Off", "停用", "停用").to_owned()
                                            }
                                        },
                                        move || {
                                            if row.with(|r| r.enabled) {
                                                theme::accent_green()
                                            } else {
                                                theme::text_muted()
                                            }
                                        },
                                        move || {
                                            if row.with(|r| r.enabled) {
                                                theme::accent_green().opacity(0.14)
                                            } else {
                                                theme::block_surface()
                                            }
                                        },
                                    ))
                            },
                        ))
                    },
                )),
        )
        // 4. Identity & Behavior
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("settings"),
                    copy::text("Identity & Behavior", "形象与行为", "形象與行為"),
                    None,
                ))
                .child(kv_row(
                    copy::text("Autonomy", "自主程度", "自主程度"),
                    move || autonomy_label.get().to_string(),
                ))
                .child(kv_row(
                    copy::text("Reply style", "回复风格", "回覆風格"),
                    move || reply_style_label.get().to_string(),
                ))
                .child(kv_row(
                    copy::text("Execution policy", "执行策略", "執行策略"),
                    move || execution_policy_label.get().to_string(),
                )),
        )
        // 5. Items & Waits
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("list-checks"),
                    copy::text("Items & Waits", "任务与等待", "任務與等待"),
                    Some(
                        tinted_pill(
                            move || (items.with(Vec::len) + waits.with(Vec::len)).to_string(),
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                .child(when(
                    move || items.with(Vec::is_empty) && waits.with(Vec::is_empty),
                    move || {
                        empty_hint(copy::text(
                            "No open items or scheduled waits.",
                            "暂无待办事项或计划等待。",
                            "暫無待辦事項或排程等待。",
                        ))
                    },
                ))
                .child(each(
                    move || items.get(),
                    |row| row.id.clone(),
                    move |row, _| {
                        let on_dismiss = on_dismiss_item.clone();
                        let item_id = row.with(|r| r.id.clone());
                        view()
                            .w_full()
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(2.0))
                                    .child(
                                        text(move || {
                                            row.with(|r| format!("#{} {}", r.number, r.title))
                                        })
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::foreground),
                                    )
                                    .child(
                                        text(move || row.with(|r| r.status.clone()))
                                            .text_size(px(11.0))
                                            .text_color(theme::text_muted),
                                    ),
                            )
                            .child(
                                action::tonal(
                                    copy::text("Dismiss", "忽略", "忽略"),
                                    move || {
                                        on_dismiss(&item_id);
                                    },
                                )
                                .h(px(theme::SEGMENT_HEIGHT))
                                .disabled(move || busy.get()),
                            )
                    },
                ))
                .child(each(
                    move || waits.get(),
                    |row| row.id.clone(),
                    move |row, _| {
                        let on_cancel = on_cancel_wait.clone();
                        let wait_id = row.with(|r| r.id.clone());
                        view()
                            .w_full()
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(2.0))
                                    .child(
                                        text(move || row.with(|r| r.prompt.clone()))
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                    )
                                    .child(
                                        text(move || row.with(|r| r.due_label.clone()))
                                            .text_size(px(11.0))
                                            .text_color(theme::text_muted),
                                    ),
                            )
                            .child(
                                action::tonal(
                                    copy::text("Cancel", "取消", "取消"),
                                    move || {
                                        on_cancel(&wait_id);
                                    },
                                )
                                .h(px(theme::SEGMENT_HEIGHT))
                                .disabled(move || busy.get()),
                            )
                    },
                )),
        )
        // 6. Up Next (proactive suggestions)
        .child(when(
            move || suggestions.with(|l| !l.is_empty()),
            move || {
                let on_start = on_start_suggestion.clone();
                let on_dismiss = on_dismiss_suggestion.clone();
                detail_card()
                    .child(card_header_row(
                        icon!("sparkles"),
                        copy::text("Up next", "下一步建议", "下一步建議"),
                        None,
                    ))
                    .child(each(
                        move || suggestions.get(),
                        |s| s.id.clone(),
                        move |s, _| {
                            let on_start = on_start.clone();
                            let on_dismiss = on_dismiss.clone();
                            let start_id = s.with(|item| item.id.clone());
                            let dismiss_id = start_id.clone();
                            view()
                                .w_full()
                                .p(px(theme::SPACING_MD))
                                .rounded(px(theme::RADIUS_BUTTON))
                                .bg(theme::fill)
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    text(move || s.with(|item| item.title.clone()))
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(when(
                                    move || s.with(|item| !item.detail.is_empty()),
                                    move || {
                                        text(move || s.with(|item| item.detail.clone()))
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_muted)
                                    },
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(theme::SPACING_XS))
                                        .child(
                                            action::solid(
                                                copy::text("Start", "开始", "開始"),
                                                move || on_start(&start_id),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        )
                                        .child(
                                            action::tonal(
                                                copy::text("Dismiss", "忽略", "忽略"),
                                                move || on_dismiss(&dismiss_id),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        ),
                                )
                        },
                    ))
            },
        ))
        // 7. Today (24h) collapsible digest
        .child(
            detail_card()
                .child(
                    button()
                        .w_full()
                        .active(|style| style.opacity(0.75))
                        .on_press(move || today_collapsed.update(|c| *c = !*c))
                        .child(card_header_row(
                            icon!("activity"),
                            copy::text("Today (24h)", "今日进展 (24h)", "今日進展 (24h)"),
                            Some(
                                svg(if today_collapsed.get() {
                                    icon!("chevron-right")
                                } else {
                                    icon!("chevron-down")
                                })
                                .size(px(16.0))
                                .text_color(theme::text_muted)
                                .into_element(),
                            ),
                        )),
                )
                .child(when(
                    move || !today_collapsed.get(),
                    move || {
                        view()
                            .w_full()
                            .gap(px(theme::SPACING_SM))
                            .child(when(
                                move || {
                                    today.with(|t| t.delivered.is_empty() && t.blockers.is_empty())
                                },
                                move || {
                                    empty_hint(copy::text(
                                        "No deliveries or blockers in the last 24 hours.",
                                        "过去 24 小时暂无交付或阻塞。",
                                        "過去 24 小時暫無交付或阻塞。",
                                    ))
                                },
                            ))
                            .child(when(
                                move || today.with(|t| !t.delivered.is_empty()),
                                move || {
                                    view()
                                        .w_full()
                                        .gap(px(4.0))
                                        .child(
                                            text(copy::text("Delivered", "已完成", "已完成"))
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::accent_green),
                                        )
                                        .child(each(
                                            move || today.with(|t| t.delivered.clone()),
                                            |line| line.clone(),
                                            move |line, _| {
                                                text(move || format!("· {}", line.get()))
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_secondary)
                                            },
                                        ))
                                },
                            ))
                            .child(when(
                                move || today.with(|t| !t.blockers.is_empty()),
                                move || {
                                    view()
                                        .w_full()
                                        .gap(px(4.0))
                                        .child(
                                            text(copy::text("Blockers", "阻塞项", "阻塞項"))
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::accent_yellow),
                                        )
                                        .child(each(
                                            move || today.with(|t| t.blockers.clone()),
                                            |line| line.clone(),
                                            move |line, _| {
                                                text(move || format!("· {}", line.get()))
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_secondary)
                                            },
                                        ))
                                },
                            ))
                    },
                )),
        )
        // 8. Rooms (multi-Bot collaboration rooms, shown when joined)
        .child(when(
            move || rooms.with(|list| !list.is_empty()),
            move || {
                detail_card()
                    .child(card_header_row(
                        icon!("boxes"),
                        copy::text("Rooms", "群聊与协同", "群聊與協同"),
                        None,
                    ))
                    .child(each(
                        move || rooms.get(),
                        |room| room.id.clone(),
                        move |room, _| {
                            view()
                                .w_full()
                                .p(px(theme::SPACING_MD))
                                .rounded(px(theme::RADIUS_BUTTON))
                                .bg(theme::fill)
                                .gap(px(2.0))
                                .child(
                                    text(move || room.with(|r| r.title.clone()))
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(move || {
                                        room.with(|r| {
                                            copy::fill(
                                                "{count} Bots · Lead: {lead}",
                                                "{count} 个 Bot · 主控：{lead}",
                                                "{count} 個 Bot · 主控：{lead}",
                                                &[
                                                    ("count", r.member_count.to_string()),
                                                    ("lead", r.lead_name.clone()),
                                                ],
                                            )
                                        })
                                    })
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(theme::text_muted),
                                )
                        },
                    ))
            },
        ))
}

// =========================================================================
// Tab 1 — Library (MEMORY.md + Forget, SOUL.md, Topic Notes, DREAM,
//         Recent Memory Changes)
// =========================================================================

fn library_tab(host: BotActivityHost, forget_query: Signal<String>) -> impl IntoElement {
    let memory = host.memory;
    let dream = host.dream;
    let busy = host.busy;
    let on_forget_memory = host.on_forget_memory.clone();

    view()
        .w_full()
        .gap(px(theme::SPACING_MD))
        // 1. MEMORY.md + inline Forget
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("brain"),
                    "MEMORY.md",
                    Some(
                        tinted_pill(
                            move || {
                                memory.with(|m| {
                                    format!(
                                        "{}/{} L · {} KiB",
                                        m.global_lines, m.global_max_lines, m.global_kib
                                    )
                                })
                            },
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                // Borderless usage bar
                .child(
                    view()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .bg(theme::fill)
                        .overflow_hidden()
                        .child(
                            view()
                                .h_full()
                                .rounded_full()
                                .bg(theme::primary)
                                .w(move || {
                                    let pct = memory.with(|m| {
                                        if m.global_max_lines == 0 {
                                            0.0
                                        } else {
                                            (m.global_lines as f32 / m.global_max_lines as f32)
                                                .clamp(0.0, 1.0)
                                        }
                                    });
                                    relative(pct)
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(theme::SPACING_MD))
                        .rounded(px(theme::RADIUS_BUTTON))
                        .bg(theme::fill)
                        .child(
                            text(move || {
                                memory.with(|m| {
                                    if m.excerpt.trim().is_empty() {
                                        copy::text(
                                            "No global memory written yet.",
                                            "尚未写入全局记忆。",
                                            "尚未寫入全域記憶。",
                                        )
                                        .to_owned()
                                    } else {
                                        m.excerpt.clone()
                                    }
                                })
                            })
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_secondary),
                        ),
                )
                // Forget keyword row
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            field::text_field_well(
                                forget_query,
                                copy::text(
                                    "Keyword to forget…",
                                    "输入要遗忘的关键词…",
                                    "輸入要遺忘的關鍵字…",
                                ),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(38.0)),
                        )
                        .child(
                            action::tonal(copy::text("Forget", "遗忘", "遺忘"), {
                                let on_forget = on_forget_memory.clone();
                                move || {
                                    let kw = forget_query.get_untracked().trim().to_owned();
                                    if !kw.is_empty() {
                                        on_forget(&kw);
                                        forget_query.set(String::new());
                                    }
                                }
                            })
                            .h(px(38.0))
                            .disabled(move || {
                                busy.get() || forget_query.with(|q| q.trim().is_empty())
                            }),
                        ),
                ),
        )
        // 2. SOUL.md
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("sparkles"),
                    "SOUL.md",
                    Some(
                        tinted_pill(
                            move || {
                                if memory.with(|m| m.has_soul_drift) {
                                    copy::text("Drifted", "已漂移", "已漂移").to_owned()
                                } else {
                                    copy::text("Aligned", "一致", "一致").to_owned()
                                }
                            },
                            move || {
                                if memory.with(|m| m.has_soul_drift) {
                                    theme::accent_yellow()
                                } else {
                                    theme::accent_green()
                                }
                            },
                            move || {
                                if memory.with(|m| m.has_soul_drift) {
                                    theme::accent_yellow().opacity(0.16)
                                } else {
                                    theme::accent_green().opacity(0.14)
                                }
                            },
                        )
                        .into_element(),
                    ),
                ))
                .child(
                    view()
                        .w_full()
                        .p(px(theme::SPACING_MD))
                        .rounded(px(theme::RADIUS_BUTTON))
                        .bg(theme::fill)
                        .child(
                            text(move || {
                                memory.with(|m| {
                                    if m.soul_excerpt.trim().is_empty() {
                                        copy::text(
                                            "No SOUL.md notes yet.",
                                            "暂无 SOUL.md 内容。",
                                            "暫無 SOUL.md 內容。",
                                        )
                                        .to_owned()
                                    } else {
                                        m.soul_excerpt.clone()
                                    }
                                })
                            })
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_secondary),
                        ),
                ),
        )
        // 3. Topic Notes
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("file-text"),
                    copy::text("Topic notes", "主题笔记", "主題筆記"),
                    Some(
                        tinted_pill(
                            move || memory.with(|m| m.topics.len().to_string()),
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                .child(when(
                    move || memory.with(|m| m.topics.is_empty()),
                    move || {
                        empty_hint(copy::text(
                            "No topic notes stored yet.",
                            "暂无主题记忆文件。",
                            "暫無主題記憶檔案。",
                        ))
                    },
                ))
                .child(each(
                    move || memory.with(|m| m.topics.clone()),
                    |topic| topic.slug.clone(),
                    move |topic, _| {
                        view()
                            .w_full()
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(move || topic.with(|t| t.title.clone()))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(move || {
                                    topic.with(|t| format!("{} L · {} KiB", t.lines, t.kib))
                                })
                                .text_size(px(11.0))
                                .text_color(theme::text_muted),
                            )
                    },
                )),
        )
        // 4. Cross-Session DREAM distillation
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("database"),
                    copy::text(
                        "Cross-session DREAM",
                        "跨会话记忆蒸馏",
                        "跨工作階段記憶蒸餾",
                    ),
                    None,
                ))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .gap(px(theme::SPACING_SM))
                        .child(stat_well(
                            copy::text("Scanned", "已扫描", "已掃描"),
                            move || dream.with(|d| d.scanned_sessions.to_string()),
                        ))
                        .child(stat_well(
                            copy::text("Candidates", "候选", "候選"),
                            move || dream.with(|d| d.candidate_count.to_string()),
                        ))
                        .child(stat_well(
                            copy::text("Applied", "已写入", "已寫入"),
                            move || dream.with(|d| d.applied_count.to_string()),
                        )),
                ),
        )
        // 5. Recent Memory Changes
        .child(when(
            move || memory.with(|m| !m.recent_journal.is_empty()),
            move || {
                detail_card()
                    .child(card_header_row(
                        icon!("history"),
                        copy::text("Recent memory changes", "最近记忆变更", "最近記憶變更"),
                        None,
                    ))
                    .child(each(
                        move || memory.with(|m| m.recent_journal.clone()),
                        |entry| entry.id.clone(),
                        move |entry, _| {
                            view()
                                .w_full()
                                .p(px(theme::SPACING_MD))
                                .rounded(px(theme::RADIUS_BUTTON))
                                .bg(theme::fill)
                                .gap(px(2.0))
                                .child(
                                    text(move || entry.with(|e| e.action.clone()))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(move || entry.with(|e| e.summary.clone()))
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_secondary),
                                )
                        },
                    ))
            },
        ))
}

fn stat_well(label: &'static str, value: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .py(px(10.0))
        .px(px(8.0))
        .rounded(px(theme::RADIUS_BUTTON))
        .bg(theme::fill)
        .items_center()
        .gap(px(2.0))
        .child(
            text(value)
                .text_size(px(16.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::foreground),
        )
        .child(
            text(label)
                .truncate()
                .text_size(px(11.0))
                .text_color(theme::text_muted),
        )
}

// =========================================================================
// Tab 2 — Computer (Host & Home Dir, Authorized Projects, Managed Project
//         Sessions, Active Workers)
// =========================================================================

fn computer_tab(host: BotActivityHost) -> impl IntoElement {
    let authority_host_label = host.authority_host_label;
    let is_headless_server = host.is_headless_server;
    let memory = host.memory;
    let authorized_projects = host.authorized_projects;
    let managed_sessions = host.managed_sessions;
    let workers = host.workers;
    let busy = host.busy;
    let open = host.open;
    let on_toggle_project_auth = host.on_toggle_project_auth.clone();
    let on_open_worker_session = host.on_open_worker_session.clone();
    let on_open_worker_diff = host.on_open_worker_diff.clone();
    let on_resume_managed_session = host.on_resume_managed_session.clone();
    let on_release_managed_session = host.on_release_managed_session.clone();

    view()
        .w_full()
        .gap(px(theme::SPACING_MD))
        // 1. Host & Home Workspace
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("square-terminal"),
                    copy::text("Host & home workspace", "主机与工作区", "主機與工作區"),
                    Some(
                        tinted_pill(
                            move || {
                                if is_headless_server.get() {
                                    copy::text("Server", "服务端", "伺服器").to_owned()
                                } else {
                                    copy::text("Local", "本机", "本機").to_owned()
                                }
                            },
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                .child(kv_row(copy::text("Host", "主机", "主機"), move || {
                    let label = authority_host_label.get();
                    if label.is_empty() {
                        copy::text("Local host", "本机主机", "本機主機").to_owned()
                    } else {
                        label.to_string()
                    }
                }))
                .child(when(
                    move || memory.with(|m| !m.home_dir.is_empty()),
                    move || {
                        view()
                            .w_full()
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .child(
                                text(move || memory.with(|m| m.home_dir.clone()))
                                    .text_size(px(11.0))
                                    .text_color(theme::text_secondary),
                            )
                    },
                )),
        )
        // 2. Authorized Projects
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("folder"),
                    copy::text("Authorized projects", "已授权项目", "已授權專案"),
                    Some(
                        tinted_pill(
                            move || {
                                authorized_projects.with(|list| {
                                    list.iter().filter(|p| p.authorized).count().to_string()
                                })
                            },
                            theme::accent_green,
                            move || theme::accent_green().opacity(0.14),
                        )
                        .into_element(),
                    ),
                ))
                .child(when(
                    move || authorized_projects.with(Vec::is_empty),
                    move || {
                        empty_hint(copy::text(
                            "No projects available on this host yet.",
                            "此主机上暂无可用项目。",
                            "此主機上暫無可用專案。",
                        ))
                    },
                ))
                .child(each(
                    move || authorized_projects.get(),
                    |proj| proj.project_id.clone(),
                    move |proj, _| {
                        let on_toggle = on_toggle_project_auth.clone();
                        let project_id = proj.with(|p| p.project_id.clone());
                        view()
                            .w_full()
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(2.0))
                                    .child(
                                        text(move || proj.with(|p| p.name.clone()))
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                    )
                                    .child(when(
                                        move || proj.with(|p| !p.root_path.is_empty()),
                                        move || {
                                            text(move || proj.with(|p| p.root_path.clone()))
                                                .truncate()
                                                .text_size(px(11.0))
                                                .text_color(theme::text_muted)
                                        },
                                    )),
                            )
                            .child(
                                button()
                                    .h(px(28.0))
                                    .px(px(10.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .active(|style| style.opacity(0.7))
                                    .disabled(move || busy.get())
                                    .bg(move || {
                                        if proj.with(|p| p.authorized) {
                                            theme::accent_green().opacity(0.16)
                                        } else {
                                            theme::block_surface()
                                        }
                                    })
                                    .on_press(move || {
                                        let next = !proj.with_untracked(|p| p.authorized);
                                        on_toggle(&project_id, next);
                                    })
                                    .child(
                                        text(move || {
                                            if proj.with(|p| p.authorized) {
                                                copy::text("Allowed", "已授权", "已授權").to_owned()
                                            } else {
                                                copy::text("Allow", "授权", "授權").to_owned()
                                            }
                                        })
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(
                                            move || {
                                                if proj.with(|p| p.authorized) {
                                                    theme::accent_green()
                                                } else {
                                                    theme::text_secondary()
                                                }
                                            },
                                        ),
                                    ),
                            )
                    },
                )),
        )
        // 3. Managed Project Sessions
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("layers"),
                    copy::text(
                        "Managed project sessions",
                        "托管的项目会话",
                        "託管的專案工作階段",
                    ),
                    Some(
                        tinted_pill(
                            move || managed_sessions.with(|l| l.len().to_string()),
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                .child(when(
                    move || managed_sessions.with(Vec::is_empty),
                    move || {
                        empty_hint(copy::text(
                            "No project sessions are currently managed by this Bot.",
                            "当前没有由该 Bot 托管的项目会话。",
                            "目前沒有由該 Bot 託管的專案工作階段。",
                        ))
                    },
                ))
                .child(each(
                    move || managed_sessions.get(),
                    |row| row.session_id.clone(),
                    {
                        let on_open_managed = on_open_worker_session.clone();
                        move |row: ReadSignal<BotManagedSessionRowView>, _| {
                            let on_open = on_open_managed.clone();
                            let on_resume = on_resume_managed_session.clone();
                            let on_release = on_release_managed_session.clone();
                            let open_sid = row.with(|r| r.session_id.clone());
                            let resume_sid = open_sid.clone();
                            let release_sid = open_sid.clone();
                            view()
                                .w_full()
                                .p(px(theme::SPACING_MD))
                                .rounded(px(theme::RADIUS_BUTTON))
                                .bg(theme::fill)
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(move || row.with(|r| r.title.clone()))
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::foreground),
                                        )
                                        .child(tinted_pill(
                                            move || row.with(|r| r.custody_label.clone()),
                                            theme::text_secondary,
                                            theme::block_surface,
                                        )),
                                )
                                .child(when(
                                    move || row.with(|r| !r.project_name.is_empty()),
                                    move || {
                                        text(move || row.with(|r| r.project_name.clone()))
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(theme::text_muted)
                                    },
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(theme::SPACING_XS))
                                        .child(
                                            action::tonal(
                                                copy::text("Open", "打开", "開啟"),
                                                move || {
                                                    on_open(&open_sid);
                                                    open.set(false);
                                                },
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT)),
                                        )
                                        .child(when(
                                            move || row.with(|r| r.is_paused_by_human),
                                            move || {
                                                let on_resume = on_resume.clone();
                                                let resume_sid = resume_sid.clone();
                                                action::solid(
                                                    copy::text(
                                                        "Resume Bot",
                                                        "恢复托管",
                                                        "恢復託管",
                                                    ),
                                                    move || on_resume(&resume_sid),
                                                )
                                                .h(px(theme::SEGMENT_HEIGHT))
                                                .disabled(move || busy.get())
                                            },
                                        ))
                                        .child(
                                            action::tonal(
                                                copy::text("Release", "解除托管", "解除託管"),
                                                move || on_release(&release_sid),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        ),
                                )
                        }
                    },
                )),
        )
        // 4. Active Workers
        .child(
            detail_card()
                .child(card_header_row(
                    icon!("git-branch"),
                    copy::text("Active workers", "进行中的 Worker", "進行中的 Worker"),
                    Some(
                        tinted_pill(
                            move || workers.with(|l| l.len().to_string()),
                            theme::text_secondary,
                            theme::fill,
                        )
                        .into_element(),
                    ),
                ))
                .child(when(
                    move || workers.with(Vec::is_empty),
                    move || {
                        empty_hint(copy::text(
                            "No active delegated workers right now.",
                            "当前没有运行中的委派 Worker。",
                            "目前沒有執行中的委派 Worker。",
                        ))
                    },
                ))
                .child(each(
                    move || workers.get(),
                    |row| row.delegation_id.clone(),
                    move |row, _| {
                        let on_open = on_open_worker_session.clone();
                        let on_diff = on_open_worker_diff.clone();
                        let child_sid = row.with(|r| r.child_session_id.clone());
                        let diff_sid = child_sid.clone();
                        view()
                            .w_full()
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .gap(px(theme::SPACING_SM))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(theme::SPACING_SM))
                                    .child(
                                        text(move || row.with(|r| r.title.clone()))
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::foreground),
                                    )
                                    .child(tinted_pill(
                                        move || row.with(|r| r.status.clone()),
                                        theme::accent_green,
                                        move || theme::accent_green().opacity(0.14),
                                    )),
                            )
                            .child(when(
                                move || row.with(|r| r.human_controlled),
                                move || {
                                    text(copy::text(
                                        "Human took over this worker",
                                        "已由人工接管该 Worker",
                                        "已由人工接管該 Worker",
                                    ))
                                    .text_size(px(11.0))
                                    .text_color(theme::accent_yellow)
                                },
                            ))
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(theme::SPACING_XS))
                                    .children(child_sid.map(move |sid| {
                                        let on_open = on_open.clone();
                                        action::tonal(
                                            copy::text("Open", "打开", "開啟"),
                                            move || {
                                                on_open(&sid);
                                                open.set(false);
                                            },
                                        )
                                        .h(px(theme::SEGMENT_HEIGHT))
                                    }))
                                    .children(diff_sid.map(move |sid| {
                                        let on_diff = on_diff.clone();
                                        action::tonal(
                                            copy::text("Diff", "查看变更", "檢視變更"),
                                            move || {
                                                on_diff(&sid);
                                                open.set(false);
                                            },
                                        )
                                        .h(px(theme::SEGMENT_HEIGHT))
                                    })),
                            )
                    },
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_detail_tab_matches_desktop_inspector_three_tabs() {
        let tabs = [
            BotDetailTab::Details,
            BotDetailTab::Library,
            BotDetailTab::Computer,
        ];
        assert_eq!(tabs.len(), 3);
        assert_ne!(tabs[0], tabs[1]);
        assert_ne!(tabs[1], tabs[2]);
    }
}
