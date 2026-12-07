//! Three-tab Bot Inspector rendered in the desktop right rail when a Bot
//! session is active and the Bot inspector is open:
//! 1. `Activity` — Collapsible 24h `Today` digest, active worktree workers,
//!    filterable `Items` list with auto-collapsed `Stale (>5d)` bucket and
//!    inline detail drawer (`Snooze` / `Mark done` / `Dismiss`), `Up next`
//!    proactive suggestions, and pending check-backs.
//! 2. `Memory` — `SOUL.md` drift resolution, overnight `Tidy-up` summary
//!    banner with one-click whole-run `Undo`, 200-line / 24 KiB budget meter,
//!    global & topic memory preview, journal with one-click `Undo`, home folder.
//! 3. `Automation` — Quota-resume notice, `Look around` toggle,
//!    persona/autonomy/policy summary, IM `/bots` channel commands, always-on
//!    `vibex-server` Home guidance, and `.vibex-bot.tar.gz` bundle export.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{
    BotDreamReport, BotId, BotItem, BotItemFilter, BotItemId, BotItemStatus, BotMemorySnapshot,
    BotRoomRecord, BotSnoozePreset, BotSoulDriftResolution, BotStatusSnapshot, BotSuggestionStatus,
    BotTodayDigest, BotUpNextSuggestion, BotWait, BotWaitId, VibexSessionId, WorkspaceId,
    unix_timestamp_ms,
};
use vibex_desktop_model::{
    BotItemsPanelProjection, BotTidyUpBannerProjection, BotUpNextProjection,
};
use vibex_ui::{
    bot_autonomy_label_for_locale, bot_execution_policy_label_for_locale,
    bot_item_filter_label_for_locale, bot_item_status_label_for_locale,
    bot_reply_style_label_for_locale,
};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar};
use crate::bot_today::{
    format_quota_resume_caption, render_bot_today_card, render_smart_snooze_bar,
};
use crate::locale::{shared_locale, text, text_filled};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotInspectorTab {
    #[default]
    Activity,
    Memory,
    Workspace,
    Automation,
}

/// One file inside a Bot's isolated Home directory shown in the `Workspace` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotWorkspaceFileEntry {
    pub relative_path: String,
    pub bytes: u64,
    pub modified_ms: i64,
}

/// Inline preview of a selected file inside a Bot's Home workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotWorkspacePreview {
    pub relative_path: String,
    pub content: String,
    pub truncated: bool,
    pub is_binary: bool,
}

/// Maximum number of files collected when scanning a Bot's Home workspace.
const MAX_BOT_WORKSPACE_FILES: usize = 120;
/// Maximum UTF-8 bytes displayed inline in the Workspace file preview.
const MAX_BOT_WORKSPACE_PREVIEW_BYTES: usize = 48 * 1024;

/// Scans a Bot's `home_dir` (up to 3 levels deep) into sorted relative paths.
pub fn scan_bot_workspace_files(home_dir: &str) -> Vec<BotWorkspaceFileEntry> {
    let root = Path::new(home_dir);
    if home_dir.trim().is_empty() || !root.is_dir() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    collect_workspace_files(root, root, 0, &mut entries);
    entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    entries
}

fn collect_workspace_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<BotWorkspaceFileEntry>,
) {
    if depth > 3 || out.len() >= MAX_BOT_WORKSPACE_FILES {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = read_dir
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_BOT_WORKSPACE_FILES {
            break;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_workspace_files(root, &path, depth + 1, out);
        } else if path.is_file() {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let meta = std::fs::metadata(&path).ok();
            let bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified_ms = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            out.push(BotWorkspaceFileEntry {
                relative_path: rel.to_string_lossy().replace('\\', "/"),
                bytes,
                modified_ms,
            });
        }
    }
}

/// Safely reads a UTF-8 preview for a file inside `home_dir`.
pub fn read_bot_workspace_preview(
    home_dir: &str,
    relative_path: &str,
) -> Option<BotWorkspacePreview> {
    if home_dir.trim().is_empty()
        || relative_path.trim().is_empty()
        || relative_path.contains("..")
        || Path::new(relative_path).is_absolute()
    {
        return None;
    }
    let full_path = Path::new(home_dir).join(relative_path);
    let raw = std::fs::read(&full_path).ok()?;
    let truncated = raw.len() > MAX_BOT_WORKSPACE_PREVIEW_BYTES;
    let slice = if truncated {
        &raw[..MAX_BOT_WORKSPACE_PREVIEW_BYTES]
    } else {
        raw.as_slice()
    };
    if slice.contains(&0) {
        return Some(BotWorkspacePreview {
            relative_path: relative_path.to_string(),
            content: String::new(),
            truncated,
            is_binary: true,
        });
    }
    match std::str::from_utf8(slice) {
        Ok(text_body) => Some(BotWorkspacePreview {
            relative_path: relative_path.to_string(),
            content: text_body.to_string(),
            truncated,
            is_binary: false,
        }),
        Err(_) => Some(BotWorkspacePreview {
            relative_path: relative_path.to_string(),
            content: String::new(),
            truncated,
            is_binary: true,
        }),
    }
}

/// Phase 2, Phase 3 & Workspace state passed into the Bot right panel.
pub struct BotInspectorExtras<'a> {
    pub today_digest: Option<&'a BotTodayDigest>,
    pub today_collapsed: bool,
    pub items_filter: BotItemFilter,
    pub show_stale_items: bool,
    pub selected_item_detail_id: Option<&'a BotItemId>,
    pub suggestions: &'a [BotUpNextSuggestion],
    pub snooze_presets: &'a [BotSnoozePreset],
    pub export_notice: Option<&'a str>,
    pub rooms: &'a [BotRoomRecord],
    pub dream_report: Option<&'a BotDreamReport>,
    pub workspace_files: &'a [BotWorkspaceFileEntry],
    pub workspace_preview: Option<&'a BotWorkspacePreview>,
}

impl Default for BotInspectorExtras<'_> {
    fn default() -> Self {
        Self {
            today_digest: None,
            today_collapsed: false,
            items_filter: BotItemFilter::All,
            show_stale_items: false,
            selected_item_detail_id: None,
            suggestions: &[],
            snooze_presets: &[],
            export_notice: None,
            rooms: &[],
            dream_report: None,
            workspace_files: &[],
            workspace_preview: None,
        }
    }
}

/// Actions emitted by the Bot Inspector right panel.
#[derive(Clone)]
pub struct BotInspectorActions {
    pub on_select_tab: Rc<dyn Fn(BotInspectorTab, &mut Window, &mut App)>,
    pub on_close_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_worker_session:
        Rc<dyn Fn(VibexSessionId, Option<WorkspaceId>, &mut Window, &mut App)>,
    pub on_dismiss_item: Rc<dyn Fn(BotId, BotItemId, &mut Window, &mut App)>,
    pub on_cancel_wait: Rc<dyn Fn(BotId, BotWaitId, &mut Window, &mut App)>,
    pub on_undo_memory: Rc<dyn Fn(BotId, String, &mut Window, &mut App)>,
    pub on_resolve_soul_drift: Rc<dyn Fn(BotId, BotSoulDriftResolution, &mut Window, &mut App)>,
    pub on_toggle_look_around: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_refresh_memory: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_open_global_memory_doc: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_open_topic_memory_doc: Rc<dyn Fn(BotId, String, String, &mut Window, &mut App)>,
    pub on_new_memory_note: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_refresh_workspace: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_select_workspace_file: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>,
    pub on_copy_workspace_path: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_toggle_today: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_items_filter: Rc<dyn Fn(BotItemFilter, &mut Window, &mut App)>,
    pub on_toggle_stale_items: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_item_detail: Rc<dyn Fn(Option<BotItemId>, &mut Window, &mut App)>,
    pub on_update_item_status: Rc<dyn Fn(BotId, BotItemId, BotItemStatus, &mut Window, &mut App)>,
    pub on_snooze_item_until: Rc<dyn Fn(BotId, BotItemId, i64, &mut Window, &mut App)>,
    pub on_update_suggestion: Rc<dyn Fn(BotId, String, BotSuggestionStatus, &mut Window, &mut App)>,
    pub on_export_bundle: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_run_dream: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_create_room: Rc<dyn Fn(&mut Window, &mut App)>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_bot_right_panel(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    items: &[BotItem],
    waits: &[BotWait],
    active_tab: BotInspectorTab,
    extras: BotInspectorExtras<'_>,
    actions: BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let border = cx.theme().border;
    let warning = cx.theme().warning;
    let accent = cx.theme().accent;

    let has_needs_you = !status.needs_you.is_empty();
    let has_memory_alert = memory.is_some_and(|m| m.soul_drift.is_some());
    let bot_id_refresh = status.bot.id.clone();
    let on_refresh_mem = actions.on_refresh_memory.clone();
    let on_refresh_ws = actions.on_refresh_workspace.clone();

    let tab_bar = h_flex()
        .id("bot-right-rail-tabs")
        .w_full()
        .h(px(36.0))
        .px_2()
        .border_b_1()
        .border_color(border)
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(2.0))
                .child(render_bot_avatar(
                    &status.bot.avatar,
                    status.expression,
                    18.0,
                    cx,
                ))
                .child(tab_button(
                    text("Activity", "动态", "動態"),
                    BotInspectorTab::Activity,
                    active_tab,
                    has_needs_you.then_some(warning),
                    actions.on_select_tab.clone(),
                ))
                .child(tab_button(
                    text("Memory", "记忆", "記憶"),
                    BotInspectorTab::Memory,
                    active_tab,
                    has_memory_alert.then_some(accent),
                    actions.on_select_tab.clone(),
                ))
                .child(tab_button(
                    text("Workspace", "工作区", "工作區"),
                    BotInspectorTab::Workspace,
                    active_tab,
                    None,
                    actions.on_select_tab.clone(),
                ))
                .child(tab_button(
                    text("Settings", "设置", "設定"),
                    BotInspectorTab::Automation,
                    active_tab,
                    None,
                    actions.on_select_tab.clone(),
                )),
        )
        .child(
            Button::new("bot-inspector-refresh")
                .xsmall()
                .ghost()
                .icon(IconName::RefreshCw)
                .tooltip(text("Refresh", "刷新", "重新整理"))
                .on_click(move |_, window, cx| {
                    if active_tab == BotInspectorTab::Workspace {
                        (on_refresh_ws)(bot_id_refresh.clone(), window, cx);
                    } else {
                        (on_refresh_mem)(bot_id_refresh.clone(), window, cx);
                    }
                }),
        );

    let body: AnyElement = match active_tab {
        BotInspectorTab::Activity => {
            render_activity_tab(status, items, waits, &extras, &actions, cx)
        }
        BotInspectorTab::Memory => render_memory_tab(status, memory, &extras, &actions, cx),
        BotInspectorTab::Workspace => render_workspace_tab(status, memory, &extras, &actions, cx),
        BotInspectorTab::Automation => render_automation_tab(status, &extras, &actions, cx),
    };

    v_flex()
        .id("bot-right-inspector-panel")
        .size_full()
        .bg(bg)
        .child(tab_bar)
        .child(
            v_flex()
                .id("bot-right-inspector-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_3()
                .gap_3()
                .child(body),
        )
        .into_any_element()
}

fn tab_button(
    label: &'static str,
    tab: BotInspectorTab,
    active: BotInspectorTab,
    dot_color: Option<gpui::Hsla>,
    on_select: Rc<dyn Fn(BotInspectorTab, &mut Window, &mut App)>,
) -> AnyElement {
    let selected = tab == active;
    div()
        .relative()
        .child(
            Button::new(SharedString::from(format!("bot-inspector-tab-{tab:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(label)
                .on_click(move |_, window, cx| (on_select)(tab, window, cx)),
        )
        .when_some(dot_color, |wrap, color| {
            wrap.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(2.0))
                    .size(px(6.0))
                    .rounded_full()
                    .bg(color),
            )
        })
        .into_any_element()
}

fn render_activity_tab(
    status: &BotStatusSnapshot,
    items: &[BotItem],
    waits: &[BotWait],
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;
    let success = cx.theme().success;
    let bot_accent = bot_accent_color(status.bot.avatar.tile_color);

    let mut root = v_flex().gap_3();

    // 1. Collapsible 24-hour Today digest
    if let Some(digest) = extras.today_digest {
        let on_open_worker = actions.on_open_worker_session.clone();
        let on_open_session: Rc<dyn Fn(VibexSessionId, &mut Window, &mut App)> =
            Rc::new(move |sid, window, cx| {
                (on_open_worker)(sid, None, window, cx);
            });
        root = root.child(render_bot_today_card(
            digest,
            extras.today_collapsed,
            actions.on_toggle_today.clone(),
            on_open_session,
            cx,
        ));
    }

    // 2. Active workers section
    let mut workers_col = v_flex().gap_1p5();
    if status.active_workers.is_empty() {
        workers_col = workers_col.child(div().text_xs().text_color(muted).child(text(
            "No active worktree workers.",
            "暂无运行中的工作树代理。",
            "暫無執行中的工作樹代理。",
        )));
    } else {
        for worker in &status.active_workers {
            let open_worker = actions.on_open_worker_session.clone();
            let sid = worker.child_session_id.clone();
            let wid = worker.workspace_id.clone();
            let btn_id =
                SharedString::from(format!("bot-insp-worker-{}", worker.delegation_id.as_str()));
            workers_col = workers_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.45))
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .truncate()
                                    .text_color(fg)
                                    .child(worker.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(worker.status.clone()),
                            ),
                    )
                    .when_some(sid, |row, child_sid| {
                        row.child(
                            Button::new(btn_id)
                                .xsmall()
                                .outline()
                                .label(text("Open", "打开", "開啟"))
                                .on_click(move |_, window, cx| {
                                    (open_worker)(child_sid.clone(), wid.clone(), window, cx);
                                }),
                        )
                    }),
            );
        }
    }
    root = root.child(inspector_section(
        text("Active workers", "活跃工作代理", "活躍工作代理"),
        workers_col,
        muted,
    ));

    // 3. Filterable Items section with Stale (>5d) auto-collapse & inline detail drawer
    let now_ms = unix_timestamp_ms();
    let projection = BotItemsPanelProjection::build(
        items,
        extras.items_filter,
        extras.selected_item_detail_id,
        now_ms,
    );

    let mut filter_bar = h_flex().flex_wrap().items_center().gap_1();
    for filter in BotItemFilter::ALL {
        let selected = filter == extras.items_filter;
        let on_filter = actions.on_select_items_filter.clone();
        filter_bar = filter_bar.child(
            Button::new(SharedString::from(format!("bot-item-filter-{filter:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(bot_item_filter_label_for_locale(filter, locale))
                .on_click(move |_, window, cx| (on_filter)(filter, window, cx)),
        );
    }

    let mut items_col = v_flex().gap_1p5().child(filter_bar);

    if let Some(selected_item) = projection.selected_item.as_ref() {
        items_col = items_col.child(render_item_detail_drawer(
            selected_item,
            extras.snooze_presets,
            actions,
            bot_accent,
            cx,
        ));
    }

    if projection.active_items.is_empty() && projection.stale_items.is_empty() {
        items_col = items_col.child(div().text_xs().text_color(muted).child(text(
            "No matching items.",
            "没有匹配事项。",
            "沒有符合的事項。",
        )));
    } else {
        for item in projection.active_items.iter().take(12) {
            items_col = items_col.child(render_item_row(
                item,
                extras.selected_item_detail_id == Some(&item.id),
                actions,
                bot_accent,
                warning,
                success,
                cx,
            ));
        }
        if !projection.stale_items.is_empty() {
            let stale_count = projection.stale_items.len();
            let on_toggle_stale = actions.on_toggle_stale_items.clone();
            let stale_label = if extras.show_stale_items {
                text_filled(
                    "Hide stale ({count})",
                    "隐藏陈旧项（{count}）",
                    "隱藏陳舊項（{count}）",
                    &[("count", stale_count.to_string())],
                )
            } else {
                text_filled(
                    "Show stale ({count})",
                    "显示陈旧项（{count}）",
                    "顯示陳舊項（{count}）",
                    &[("count", stale_count.to_string())],
                )
            };
            items_col = items_col.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .pt_1()
                    .child(div().text_xs().text_color(muted).child(text(
                        "Untouched for more than 5 days",
                        "超过 5 天未更新",
                        "超過 5 天未更新",
                    )))
                    .child(
                        Button::new("bot-insp-toggle-stale")
                            .xsmall()
                            .ghost()
                            .label(stale_label)
                            .on_click(move |_, window, cx| (on_toggle_stale)(window, cx)),
                    ),
            );
            if extras.show_stale_items {
                for item in projection.stale_items.iter().take(12) {
                    items_col = items_col.child(render_item_row(
                        item,
                        extras.selected_item_detail_id == Some(&item.id),
                        actions,
                        bot_accent,
                        warning,
                        success,
                        cx,
                    ));
                }
            }
        }
    }
    root = root.child(inspector_section(
        text("Items", "事项", "事項"),
        items_col,
        muted,
    ));

    // 4. Up next proactive suggestions (P2-T08)
    let up_next = BotUpNextProjection::build(extras.suggestions);
    if !up_next.listed.is_empty() {
        let mut sug_col = v_flex().gap_1p5();
        for suggestion in up_next.listed.iter().take(6) {
            let on_start = actions.on_update_suggestion.clone();
            let on_dismiss = actions.on_update_suggestion.clone();
            let bid_a = suggestion.bot_id.clone();
            let bid_b = suggestion.bot_id.clone();
            let sid_a = suggestion.id.clone();
            let sid_b = suggestion.id.clone();
            sug_col = sug_col.child(
                v_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.4))
                    .border_1()
                    .border_color(border)
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(fg)
                            .child(suggestion.title.clone()),
                    )
                    .when(!suggestion.detail.trim().is_empty(), |card| {
                        card.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(suggestion.detail.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "bot-upnext-start-{}",
                                    suggestion.id
                                )))
                                .xsmall()
                                .primary()
                                .label(text("Start", "开始", "開始"))
                                .on_click(
                                    move |_, window, cx| {
                                        (on_start)(
                                            bid_a.clone(),
                                            sid_a.clone(),
                                            BotSuggestionStatus::Started,
                                            window,
                                            cx,
                                        );
                                    },
                                ),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "bot-upnext-dismiss-{}",
                                    suggestion.id
                                )))
                                .xsmall()
                                .ghost()
                                .label(text("Dismiss", "忽略", "忽略"))
                                .on_click(
                                    move |_, window, cx| {
                                        (on_dismiss)(
                                            bid_b.clone(),
                                            sid_b.clone(),
                                            BotSuggestionStatus::Dismissed,
                                            window,
                                            cx,
                                        );
                                    },
                                ),
                            ),
                    ),
            );
        }
        root = root.child(inspector_section(
            text("Up next", "下一步建议", "下一步建議"),
            sug_col,
            muted,
        ));
    }

    // 5. Pending waits section
    let mut waits_col = v_flex().gap_1p5();
    if waits.is_empty() {
        waits_col = waits_col.child(div().text_xs().text_color(muted).child(text(
            "No scheduled check-backs.",
            "暂无定时回访。",
            "暫無定時回訪。",
        )));
    } else {
        for wait in waits.iter().take(8) {
            let on_cancel = actions.on_cancel_wait.clone();
            let bid = wait.bot_id.clone();
            let wid = wait.id.clone();
            waits_col = waits_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.4))
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .truncate()
                            .text_color(fg)
                            .child(wait.prompt.clone()),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "bot-insp-wait-{}",
                            wait.id.as_str()
                        )))
                        .xsmall()
                        .ghost()
                        .label(text("Cancel", "取消", "取消"))
                        .on_click(move |_, window, cx| {
                            (on_cancel)(bid.clone(), wid.clone(), window, cx);
                        }),
                    ),
            );
        }
    }
    root = root.child(inspector_section(
        text(
            "Pending check-backs",
            "待执行的定时回访",
            "待執行的定時回訪",
        ),
        waits_col,
        muted,
    ));

    root.into_any_element()
}

fn render_item_row(
    item: &BotItem,
    selected: bool,
    actions: &BotInspectorActions,
    bot_accent: gpui::Hsla,
    warning: gpui::Hsla,
    success: gpui::Hsla,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;

    let on_select = actions.on_select_item_detail.clone();
    let on_dismiss = actions.on_dismiss_item.clone();
    let bid = item.bot_id.clone();
    let iid_detail = item.id.clone();
    let iid_dismiss = item.id.clone();
    let badge_color = match item.status {
        BotItemStatus::NeedsYou => warning,
        BotItemStatus::Working => bot_accent,
        BotItemStatus::Done => success,
        _ => muted,
    };

    h_flex()
        .w_full()
        .p_2()
        .rounded(px(6.0))
        .bg(if selected {
            bot_accent.opacity(0.12)
        } else {
            secondary.opacity(0.4)
        })
        .border_1()
        .border_color(if selected {
            bot_accent.opacity(0.45)
        } else {
            border
        })
        .items_center()
        .justify_between()
        .gap_1p5()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .truncate()
                        .text_color(fg)
                        .child(format!("#{} {}", item.number, item.title)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(badge_color)
                        .child(bot_item_status_label_for_locale(item.status, locale)),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(
                    Button::new(SharedString::from(format!(
                        "bot-insp-detail-{}",
                        item.id.as_str()
                    )))
                    .xsmall()
                    .outline()
                    .label(if selected {
                        text("Hide", "收起", "收合")
                    } else {
                        text("Details", "详情", "詳情")
                    })
                    .on_click(move |_, window, cx| {
                        let next = if selected {
                            None
                        } else {
                            Some(iid_detail.clone())
                        };
                        (on_select)(next, window, cx);
                    }),
                )
                .when(
                    !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled),
                    |row| {
                        row.child(
                            Button::new(SharedString::from(format!(
                                "bot-insp-dismiss-{}",
                                item.id.as_str()
                            )))
                            .xsmall()
                            .ghost()
                            .label(text("Dismiss", "忽略", "忽略"))
                            .on_click(move |_, window, cx| {
                                (on_dismiss)(bid.clone(), iid_dismiss.clone(), window, cx);
                            }),
                        )
                    },
                ),
        )
        .into_any_element()
}

fn render_item_detail_drawer(
    item: &BotItem,
    snooze_presets: &[BotSnoozePreset],
    actions: &BotInspectorActions,
    bot_accent: gpui::Hsla,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let secondary = cx.theme().secondary;

    let on_close = actions.on_select_item_detail.clone();
    let on_done = actions.on_update_item_status.clone();
    let on_dismiss = actions.on_dismiss_item.clone();
    let bid_done = item.bot_id.clone();
    let iid_done = item.id.clone();
    let bid_dismiss = item.bot_id.clone();
    let iid_dismiss = item.id.clone();

    let mut drawer = v_flex()
        .w_full()
        .p_2p5()
        .rounded(px(7.0))
        .bg(secondary.opacity(0.6))
        .border_1()
        .border_color(bot_accent.opacity(0.4))
        .gap_2()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_semibold()
                        .text_color(fg)
                        .child(format!("#{} {}", item.number, item.title)),
                )
                .child(
                    Button::new("bot-item-drawer-close")
                        .xsmall()
                        .ghost()
                        .label(text("Close", "关闭", "關閉"))
                        .on_click(move |_, window, cx| (on_close)(None, window, cx)),
                ),
        );

    if let Some(summary) = item.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        drawer = drawer.child(div().text_xs().text_color(muted).child(summary.to_string()));
    }

    if !item.linked_pr_refs.is_empty() {
        let prs = item
            .linked_pr_refs
            .iter()
            .map(|pr| format!("{}#{}", pr.repo, pr.number))
            .collect::<Vec<_>>()
            .join(", ");
        drawer = drawer.child(div().text_xs().text_color(muted).child(text_filled(
            "Linked PRs: {prs}",
            "关联 PR：{prs}",
            "關聯 PR：{prs}",
            &[("prs", prs)],
        )));
    }

    if !item.linked_delegation_ids.is_empty() {
        drawer = drawer.child(div().text_xs().text_color(muted).child(text_filled(
            "Linked workers: {count}",
            "关联工作代理：{count}",
            "關聯工作代理：{count}",
            &[("count", item.linked_delegation_ids.len().to_string())],
        )));
    }

    if !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled)
        && !snooze_presets.is_empty()
    {
        drawer = drawer.child(render_smart_snooze_bar(
            item.bot_id.clone(),
            item.id.clone(),
            snooze_presets,
            actions.on_snooze_item_until.clone(),
            cx,
        ));
    }

    let mut action_row = h_flex().items_center().gap_1p5();
    if item.status != BotItemStatus::Done {
        action_row = action_row.child(
            Button::new(SharedString::from(format!(
                "bot-item-drawer-done-{}",
                item.id.as_str()
            )))
            .xsmall()
            .primary()
            .label(text("Mark done", "标记完成", "標記完成"))
            .on_click(move |_, window, cx| {
                (on_done)(
                    bid_done.clone(),
                    iid_done.clone(),
                    BotItemStatus::Done,
                    window,
                    cx,
                );
            }),
        );
    }
    if !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled) {
        action_row = action_row.child(
            Button::new(SharedString::from(format!(
                "bot-item-drawer-dismiss-{}",
                item.id.as_str()
            )))
            .xsmall()
            .outline()
            .label(text("Dismiss", "忽略", "忽略"))
            .on_click(move |_, window, cx| {
                (on_dismiss)(bid_dismiss.clone(), iid_dismiss.clone(), window, cx);
            }),
        );
    }
    drawer = drawer.child(action_row);

    drawer.into_any_element()
}

fn render_memory_tab(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;
    let accent = cx.theme().accent;
    let bot_id = status.bot.id.clone();
    let on_refresh = actions.on_refresh_memory.clone();

    let Some(mem) = memory else {
        return v_flex()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(text(
                "Memory snapshot not loaded yet.",
                "尚未加载记忆快照。",
                "尚未載入記憶快照。",
            )))
            .child(
                Button::new("bot-mem-load")
                    .xsmall()
                    .outline()
                    .label(text("Load memory", "加载记忆", "載入記憶"))
                    .on_click(move |_, window, cx| {
                        (on_refresh)(bot_id.clone(), window, cx);
                    }),
            )
            .into_any_element();
    };

    let mut col = v_flex().gap_3();

    // Cross-session DREAM distillation card (P3-T02)
    {
        let on_scan = actions.on_run_dream.clone();
        let on_apply = actions.on_run_dream.clone();
        let bid_scan = bot_id.clone();
        let bid_apply = bot_id.clone();
        let mut dream_card = v_flex()
            .p_2p5()
            .rounded(px(6.0))
            .bg(secondary.opacity(0.4))
            .border_1()
            .border_color(border)
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_xs().font_semibold().text_color(fg).child(text(
                                "Cross-session DREAM",
                                "跨会话 DREAM 提炼",
                                "跨工作階段 DREAM 提煉",
                            )))
                            .child(div().text_xs().text_color(muted).child(text(
                                "Distills recurring human preferences across 2–20 sessions.",
                                "从最近 2–20 次人工会话中提炼反复出现的偏好。",
                                "從最近 2–20 次人工工作階段中提煉反覆出現的偏好。",
                            ))),
                    )
                    .child(
                        Button::new("bot-dream-scan")
                            .xsmall()
                            .outline()
                            .label(text("Scan DREAM", "扫描 DREAM", "掃描 DREAM"))
                            .on_click(move |_, window, cx| {
                                (on_scan)(bid_scan.clone(), false, window, cx);
                            }),
                    ),
            );
        if let Some(report) = extras.dream_report {
            dream_card = dream_card.child(div().text_xs().text_color(muted).child(text_filled(
                "Scanned {scanned} human sessions (excluded {excluded} routines) · {candidates} candidates · {applied} applied",
                "已扫描 {scanned} 个人工会话（已排除 {excluded} 个例行任务）· {candidates} 条候选 · 已应用 {applied} 条",
                "已掃描 {scanned} 個人工工作階段（已排除 {excluded} 個例行任務）· {candidates} 條候選 · 已套用 {applied} 條",
                &[
                    ("scanned", report.scanned_session_count.to_string()),
                    ("excluded", report.excluded_non_human_count.to_string()),
                    ("candidates", report.candidates.len().to_string()),
                    ("applied", report.applied_count.to_string()),
                ],
            )));
            for cand in report.candidates.iter().take(4) {
                let pct = (cand.confidence * 100.0).round() as u32;
                let topic_label = cand
                    .topic
                    .as_deref()
                    .unwrap_or(text("global", "全局", "全域"));
                let has_evidence = !cand.evidence_excerpt.trim().is_empty();
                let evidence = cand.evidence_excerpt.clone();
                dream_card = dream_card.child(
                    v_flex()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(secondary.opacity(0.35))
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(fg)
                                .child(format!("[{topic_label} · {pct}%] {}", cand.fact)),
                        )
                        .when(has_evidence, |card| {
                            card.child(div().text_xs().truncate().text_color(muted).child(
                                text_filled(
                                    "Evidence: \"{excerpt}\"",
                                    "依据：“{excerpt}”",
                                    "依據：「{excerpt}」",
                                    &[("excerpt", evidence)],
                                ),
                            ))
                        }),
                );
            }
            if !report.candidates.is_empty() && report.applied_count == 0 {
                dream_card = dream_card.child(
                    Button::new("bot-dream-apply")
                        .xsmall()
                        .primary()
                        .label(text("Apply to memory", "写入记忆", "寫入記憶"))
                        .on_click(move |_, window, cx| {
                            (on_apply)(bid_apply.clone(), true, window, cx);
                        }),
                );
            }
        }
        col = col.child(dream_card);
    }

    // SOUL.md drift warning banner
    if mem.soul_drift.is_some() {
        let on_accept = actions.on_resolve_soul_drift.clone();
        let on_restore = actions.on_resolve_soul_drift.clone();
        let bid_a = bot_id.clone();
        let bid_b = bot_id.clone();
        col = col.child(
            v_flex()
                .p_2p5()
                .rounded(px(6.0))
                .bg(warning.opacity(0.12))
                .border_1()
                .border_color(warning.opacity(0.35))
                .gap_2()
                .child(div().text_xs().font_semibold().text_color(fg).child(text(
                    "SOUL.md changed on disk",
                    "磁盘上的 SOUL.md 已变更",
                    "磁碟上的 SOUL.md 已變更",
                )))
                .child(div().text_xs().text_color(muted).child(text(
                    "Choose whether to accept the external file edit or restore the saved persona.",
                    "选择接受外部文件编辑，或恢复已保存的人格设定。",
                    "選擇接受外部檔案編輯，或還原已儲存的人格設定。",
                )))
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Button::new("bot-soul-accept-disk")
                                .xsmall()
                                .primary()
                                .label(text("Accept disk", "采用磁盘版本", "採用磁碟版本"))
                                .on_click(move |_, window, cx| {
                                    (on_accept)(
                                        bid_a.clone(),
                                        BotSoulDriftResolution::ApplyDiskToDb,
                                        window,
                                        cx,
                                    );
                                }),
                        )
                        .child(
                            Button::new("bot-soul-restore-db")
                                .xsmall()
                                .outline()
                                .label(text("Restore DB", "恢复数据库版本", "還原資料庫版本"))
                                .on_click(move |_, window, cx| {
                                    (on_restore)(
                                        bid_b.clone(),
                                        BotSoulDriftResolution::KeepDbAndOverwriteDisk,
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                ),
        );
    }

    // Overnight Tidy-up summary banner with 1-click whole-run Undo (P2-T07)
    if let Some(tidy) = BotTidyUpBannerProjection::latest_from_journal(&mem.recent_journal) {
        let on_undo = actions.on_undo_memory.clone();
        let bid_u = bot_id.clone();
        let jid_u = tidy.journal_id.clone();
        col = col.child(
            h_flex()
                .w_full()
                .p_2p5()
                .rounded(px(6.0))
                .bg(accent.opacity(0.1))
                .border_1()
                .border_color(accent.opacity(0.32))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_xs().font_semibold().text_color(fg).child(text(
                            "Overnight memory tidy-up",
                            "夜间记忆整理",
                            "夜間記憶整理",
                        )))
                        .child(div().text_xs().text_color(muted).child(text_filled(
                            "{summary} ({count} archived)",
                            "{summary}（已归档 {count} 条）",
                            "{summary}（已歸檔 {count} 條）",
                            &[
                                ("summary", tidy.summary.clone()),
                                ("count", tidy.archived_count.to_string()),
                            ],
                        ))),
                )
                .when(tidy.can_undo, |row| {
                    row.child(
                        Button::new("bot-tidyup-undo")
                            .xsmall()
                            .outline()
                            .label(text("Undo", "撤销", "復原"))
                            .on_click(move |_, window, cx| {
                                (on_undo)(bid_u.clone(), jid_u.clone(), window, cx);
                            }),
                    )
                }),
        );
    }

    // Memory budget summary + home path
    col = col.child(
        v_flex()
            .p_2p5()
            .rounded(px(6.0))
            .bg(secondary.opacity(0.45))
            .border_1()
            .border_color(border)
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_xs().font_semibold().text_color(fg).child(text(
                        "MEMORY.md budget",
                        "MEMORY.md 预算",
                        "MEMORY.md 預算",
                    )))
                    .child(div().text_xs().text_color(muted).child(text_filled(
                        "{lines}/{max_lines} lines · {kib}/{max_kib} KiB",
                        "{lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                        "{lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                        &[
                            ("lines", mem.global_lines.to_string()),
                            ("max_lines", mem.global_max_lines.to_string()),
                            ("kib", (mem.global_bytes / 1024).to_string()),
                            ("max_kib", (mem.global_max_bytes / 1024).to_string()),
                        ],
                    ))),
            )
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(muted)
                    .child(text_filled(
                        "Home: {path}",
                        "主目录：{path}",
                        "主目錄：{path}",
                        &[("path", mem.home_dir.clone())],
                    )),
            ),
    );

    // Global MEMORY.md excerpt + direct full-width editor triggers
    let excerpt = if mem.global_markdown.trim().is_empty() {
        text(
            "No durable memories recorded yet.",
            "尚未记录长期记忆。",
            "尚未記錄長期記憶。",
        )
        .to_string()
    } else {
        mem.global_markdown
            .lines()
            .take(16)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let on_edit_global = actions.on_open_global_memory_doc.clone();
    let on_new_note = actions.on_new_memory_note.clone();
    let bid_global = bot_id.clone();
    let bid_note = bot_id.clone();
    col = col.child(
        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(muted)
                            .child("MEMORY.md"),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("bot-memory-new-note")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .label(text("New note", "新建笔记", "新增筆記"))
                                    .on_click(move |_, window, cx| {
                                        (on_new_note)(bid_note.clone(), window, cx);
                                    }),
                            )
                            .child(
                                Button::new("bot-memory-edit-global")
                                    .xsmall()
                                    .outline()
                                    .label(text("Edit", "编辑", "編輯"))
                                    .on_click(move |_, window, cx| {
                                        (on_edit_global)(bid_global.clone(), window, cx);
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .id("bot-memory-global-preview")
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.35))
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(fg)
                    .child(excerpt),
            ),
    );

    // Topic files (clickable to open in full-width memory editor)
    if !mem.topic_files.is_empty() {
        let mut topics = v_flex().gap_1();
        for topic in &mem.topic_files {
            let on_open_topic = actions.on_open_topic_memory_doc.clone();
            let bid_t = bot_id.clone();
            let slug_t = topic.slug.clone();
            let title_t = topic.title.clone();
            topics = topics.child(
                h_flex()
                    .id(SharedString::from(format!("bot-topic-{}", topic.slug)))
                    .justify_between()
                    .items_center()
                    .px_2()
                    .py_1p5()
                    .rounded(px(5.0))
                    .bg(secondary.opacity(0.35))
                    .hover(|s| s.bg(secondary.opacity(0.65)))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        (on_open_topic)(bid_t.clone(), slug_t.clone(), title_t.clone(), window, cx);
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(Icon::new(IconName::FileText).xsmall().text_color(muted))
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(fg)
                                    .child(topic.title.clone()),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child(text_filled(
                        "{lines} lines",
                        "{lines} 行",
                        "{lines} 行",
                        &[("lines", topic.lines.to_string())],
                    ))),
            );
        }
        col = col.child(inspector_section(
            text("Topic notes", "主题笔记", "主題筆記"),
            topics,
            muted,
        ));
    }

    // Recent journal with Undo
    let mut journal_col = v_flex().gap_1p5();
    if mem.recent_journal.is_empty() {
        journal_col = journal_col.child(div().text_xs().text_color(muted).child(text(
            "No memory updates yet.",
            "暂无记忆更新记录。",
            "暫無記憶更新記錄。",
        )));
    } else {
        for entry in mem.recent_journal.iter().take(6) {
            let on_undo = actions.on_undo_memory.clone();
            let bid = entry.bot_id.clone();
            let jid = entry.id.clone();
            journal_col = journal_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.35))
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(fg)
                                    .child(entry.summary.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(entry.target_file.clone()),
                            ),
                    )
                    .when(!entry.undone, |row| {
                        row.child(
                            Button::new(SharedString::from(format!("bot-mem-undo-{}", entry.id)))
                                .xsmall()
                                .ghost()
                                .label(text("Undo", "撤销", "復原"))
                                .on_click(move |_, window, cx| {
                                    (on_undo)(bid.clone(), jid.clone(), window, cx);
                                }),
                        )
                    }),
            );
        }
    }
    col = col.child(inspector_section(
        text(
            "Recent memory journal",
            "近期记忆变更日志",
            "近期記憶變更日誌",
        ),
        journal_col,
        muted,
    ));

    col.into_any_element()
}

fn render_automation_tab(
    status: &BotStatusSnapshot,
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;

    let bot = &status.bot;
    let look_enabled = bot.look_around.enabled;
    let bid_look = bot.id.clone();
    let bid_export = bot.id.clone();
    let on_toggle_look = actions.on_toggle_look_around.clone();
    let on_export = actions.on_export_bundle.clone();
    let on_create_room = actions.on_create_room.clone();

    let mut root = v_flex().gap_3();

    if let Some(resume_at) = status.quota_resume_at_ms {
        root = root.child(
            v_flex()
                .p_2p5()
                .rounded(px(6.0))
                .bg(warning.opacity(0.12))
                .border_1()
                .border_color(warning.opacity(0.35))
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(fg)
                        .child(format_quota_resume_caption(resume_at)),
                )
                .child(div().text_xs().text_color(muted).child(text(
                    "Bot routines and queued workers are paused until the provider quota window resets.",
                    "在供应商配额窗口重置前，Bot 例行巡检与排队中的工作代理已暂停。",
                    "在供應商配額視窗重設前，Bot 例行巡檢與排隊中的工作代理已暫停。",
                ))),
        );
    }

    let look_card = h_flex()
        .w_full()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.45))
        .border_1()
        .border_color(border)
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_xs().font_semibold().text_color(fg).child(text(
                    "Look around routine",
                    "定时巡检例程",
                    "定時巡檢例程",
                )))
                .child(div().text_xs().text_color(muted).child(text_filled(
                    "Every {minutes}m · silent when quiet",
                    "每 {minutes} 分钟一次 · 无变化时保持安静",
                    "每 {minutes} 分鐘一次 · 無變化時保持安靜",
                    &[("minutes", bot.look_around.interval_minutes.to_string())],
                ))),
        )
        .child(
            Button::new("bot-look-around-toggle")
                .xsmall()
                .when(look_enabled, |b| b.primary())
                .when(!look_enabled, |b| b.outline())
                .label(if look_enabled {
                    text("Enabled", "已开启", "已開啟")
                } else {
                    text("Disabled", "已关闭", "已關閉")
                })
                .on_click(move |_, window, cx| {
                    (on_toggle_look)(bid_look.clone(), !look_enabled, window, cx);
                }),
        );

    let allowed_projects_value = text_filled(
        "{count} allowed",
        "已授权 {count} 个",
        "已授權 {count} 個",
        &[("count", bot.allowed_project_ids.len().to_string())],
    );
    let config_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1()
        .child(kv_row(
            text("Reply style", "回复风格", "回覆風格"),
            bot_reply_style_label_for_locale(bot.reply_style, locale),
            fg,
            muted,
        ))
        .child(kv_row(
            text("Autonomy", "自主度", "自主度"),
            bot_autonomy_label_for_locale(bot.autonomy_preset, locale),
            fg,
            muted,
        ))
        .child(kv_row(
            text("Execution", "执行方式", "執行方式"),
            bot_execution_policy_label_for_locale(bot.execution_policy.clone(), locale),
            fg,
            muted,
        ))
        .child(kv_row(
            text("Projects", "项目", "專案"),
            &allowed_projects_value,
            fg,
            muted,
        ));

    let channels_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1()
        .child(div().text_xs().font_semibold().text_color(fg).child(text(
            "IM channel commands",
            "IM 通道命令",
            "IM 通道命令",
        )))
        .child(div().text_xs().text_color(muted).child(text(
            "Use /bots, /fresh, /pause, or /btw in any bound Telegram, Slack, Discord, or Feishu chat.",
            "在任意已绑定的 Telegram、Slack、Discord 或飞书会话中可使用 /bots、/fresh、/pause 或 /btw。",
            "在任意已綁定的 Telegram、Slack、Discord 或飛書對話中可使用 /bots、/fresh、/pause 或 /btw。",
        )));

    let home_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1()
        .child(div().text_xs().font_semibold().text_color(fg).child(text(
            "Always-on Home",
            "常驻主机",
            "常駐主機",
        )))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(if status.is_headless_server {
                    text_filled(
                        "Connected to headless vibex-server ({host}). Scheduled routines stay online 24/7.",
                        "已连接无头 vibex-server（{host}），定时例程 7×24 小时在线运行。",
                        "已連線無頭 vibex-server（{host}），定時例程 7×24 小時在線執行。",
                        &[("host", status.authority_host_label.clone())],
                    )
                } else {
                    text(
                        "Running on local Desktop Home. Deploy vibex-server on a VPS or Mac mini to keep Bots online when this laptop sleeps.",
                        "当前运行在本地桌面主机。将 vibex-server 部署到 VPS 或 Mac mini 可在笔记本休眠时保持 Bot 在线。",
                        "目前執行於本機桌面主機。將 vibex-server 部署至 VPS 或 Mac mini 可在筆電休眠時保持 Bot 在線。",
                    )
                    .to_string()
                }),
        );

    let bundle_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1p5()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_xs().font_semibold().text_color(fg).child(text(
                            "Portable Bot bundle",
                            "便携 Bot 迁移包",
                            "可攜式 Bot 遷移包",
                        )))
                        .child(div().text_xs().text_color(muted).child(text(
                            "Exports persona, scrubbed memory, and avatar to .vibex-bot.tar.gz.",
                            "将人格设定、脱敏记忆与头像导出为 .vibex-bot.tar.gz。",
                            "將人格設定、脫敏記憶與頭像匯出為 .vibex-bot.tar.gz。",
                        ))),
                )
                .child(
                    Button::new("bot-export-bundle")
                        .xsmall()
                        .outline()
                        .label(text("Export Bot", "导出 Bot", "匯出 Bot"))
                        .on_click(move |_, window, cx| {
                            (on_export)(bid_export.clone(), window, cx);
                        }),
                ),
        )
        .when_some(extras.export_notice, |card, notice| {
            card.child(div().text_xs().text_color(muted).child(notice.to_string()))
        });

    let mut rooms_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1p5()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_xs().font_semibold().text_color(fg).child(text(
                            "Multi-Bot rooms",
                            "多 Bot 协作房间",
                            "多 Bot 協作房間",
                        )))
                        .child(div().text_xs().text_color(muted).child(text(
                            "Sticky routing, mention dedup, and single-entry @everyone funnel.",
                            "支持粘性路由、提及去重与 @everyone 单入口汇总。",
                            "支援黏性路由、提及去重與 @everyone 單入口彙整。",
                        ))),
                )
                .child(
                    Button::new("bot-room-create")
                        .xsmall()
                        .outline()
                        .label(text("Create Room", "创建房间", "建立房間"))
                        .on_click(move |_, window, cx| {
                            (on_create_room)(window, cx);
                        }),
                ),
        );

    if extras.rooms.is_empty() {
        rooms_card = rooms_card.child(div().text_xs().text_color(muted).child(text(
            "No collaboration rooms created yet.",
            "尚未创建协作房间。",
            "尚未建立協作房間。",
        )));
    } else {
        for room in extras.rooms.iter().take(6) {
            let sticky_label = room
                .last_addressed_bot_id
                .as_ref()
                .map(|id| {
                    text_filled(
                        "sticky {target}",
                        "粘性对象 {target}",
                        "黏性對象 {target}",
                        &[("target", id.as_str().to_string())],
                    )
                })
                .unwrap_or_else(|| {
                    text("no sticky target", "无粘性对象", "無黏性對象").to_string()
                });
            rooms_card = rooms_card.child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .bg(secondary.opacity(0.35))
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .truncate()
                            .text_color(fg)
                            .child(room.title.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(text_filled(
                        "{count} bots · {sticky}",
                        "{count} 个 Bot · {sticky}",
                        "{count} 個 Bot · {sticky}",
                        &[
                            ("count", room.member_bot_ids.len().to_string()),
                            ("sticky", sticky_label),
                        ],
                    ))),
            );
        }
    }

    root.child(inspector_section(
        text("Proactive routine", "主动巡检例程", "主動巡檢例程"),
        look_card,
        muted,
    ))
    .child(inspector_section(
        text("Behavior & policy", "行为与策略", "行為與策略"),
        config_card,
        muted,
    ))
    .child(inspector_section(
        text("Bot Rooms", "Bot 协作房间", "Bot 協作房間"),
        rooms_card,
        muted,
    ))
    .child(inspector_section(
        text("Channels", "消息通道", "訊息通道"),
        channels_card,
        muted,
    ))
    .child(inspector_section(
        text("Authority host", "权威主机", "權威主機"),
        home_card,
        muted,
    ))
    .child(inspector_section(
        text("Migration", "迁移与备份", "遷移與備份"),
        bundle_card,
        muted,
    ))
    .into_any_element()
}

fn render_workspace_tab(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let accent = cx.theme().accent;

    let bot_id = status.bot.id.clone();
    let home_dir = memory.map(|m| m.home_dir.clone()).unwrap_or_default();

    let mut root = v_flex().gap_3();

    // Header summary bar: Home path + Copy + Refresh
    let on_copy = actions.on_copy_workspace_path.clone();
    let on_refresh = actions.on_refresh_workspace.clone();
    let home_for_copy = home_dir.clone();
    let bid_refresh = bot_id.clone();
    root = root.child(
        v_flex()
            .p_2p5()
            .rounded(px(6.0))
            .bg(secondary.opacity(0.45))
            .border_1()
            .border_color(border)
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(fg)
                            .child(text_filled(
                                "Home files · {count}",
                                "主目录文件 · {count}",
                                "主目錄檔案 · {count}",
                                &[("count", extras.workspace_files.len().to_string())],
                            )),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .when(!home_dir.is_empty(), |row| {
                                row.child(
                                    Button::new("bot-ws-copy-path")
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Copy)
                                        .tooltip(text("Copy path", "复制路径", "複製路徑"))
                                        .on_click(move |_, window, cx| {
                                            (on_copy)(home_for_copy.clone(), window, cx);
                                        }),
                                )
                            })
                            .child(
                                Button::new("bot-ws-refresh")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::RefreshCw)
                                    .tooltip(text("Refresh", "刷新", "重新整理"))
                                    .on_click(move |_, window, cx| {
                                        (on_refresh)(bid_refresh.clone(), window, cx);
                                    }),
                            ),
                    ),
            )
            .when(!home_dir.is_empty(), |card| {
                card.child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(muted)
                        .child(home_dir.clone()),
                )
            }),
    );

    // Inline file preview when a file is selected
    if let Some(preview) = extras.workspace_preview {
        let on_close = actions.on_select_workspace_file.clone();
        let mut preview_actions = h_flex().items_center().gap_1();
        if preview.relative_path == "memory/MEMORY.md" {
            let on_edit_global = actions.on_open_global_memory_doc.clone();
            let bid_e = bot_id.clone();
            preview_actions = preview_actions.child(
                Button::new("bot-ws-edit-memory")
                    .xsmall()
                    .outline()
                    .label(text("Edit", "编辑", "編輯"))
                    .on_click(move |_, window, cx| {
                        (on_edit_global)(bid_e.clone(), window, cx);
                    }),
            );
        } else if let Some(rest) = preview.relative_path.strip_prefix("memory/")
            && let Some(slug) = rest.strip_suffix(".md")
            && !slug.contains('/')
            && slug != "archive"
        {
            let on_edit_topic = actions.on_open_topic_memory_doc.clone();
            let bid_t = bot_id.clone();
            let slug_owned = slug.to_string();
            let title_owned = slug.to_string();
            preview_actions = preview_actions.child(
                Button::new("bot-ws-edit-topic")
                    .xsmall()
                    .outline()
                    .label(text("Edit", "编辑", "編輯"))
                    .on_click(move |_, window, cx| {
                        (on_edit_topic)(
                            bid_t.clone(),
                            slug_owned.clone(),
                            title_owned.clone(),
                            window,
                            cx,
                        );
                    }),
            );
        }
        preview_actions = preview_actions.child(
            Button::new("bot-ws-close-preview")
                .xsmall()
                .ghost()
                .icon(IconName::Close)
                .tooltip(text("Close", "关闭", "關閉"))
                .on_click(move |_, window, cx| {
                    (on_close)(None, window, cx);
                }),
        );

        let body_text = if preview.is_binary {
            text(
                "Binary file preview is not supported.",
                "暂不支持预览二进制文件。",
                "暫不支援預覽二進位檔案。",
            )
            .to_string()
        } else if preview.content.trim().is_empty() {
            text("Empty file.", "空文件。", "空檔案。").to_string()
        } else {
            preview
                .content
                .lines()
                .take(80)
                .collect::<Vec<_>>()
                .join("\n")
        };

        root = root.child(
            v_flex()
                .p_2p5()
                .rounded(px(6.0))
                .bg(secondary.opacity(0.35))
                .border_1()
                .border_color(accent.opacity(0.35))
                .gap_1p5()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .truncate()
                                .text_color(fg)
                                .child(preview.relative_path.clone()),
                        )
                        .child(preview_actions),
                )
                .child(
                    div()
                        .id("bot-workspace-preview-scroll")
                        .max_h(px(280.0))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded(px(4.0))
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(fg)
                        .child(body_text),
                )
                .when(preview.truncated, |card| {
                    card.child(div().text_xs().text_color(muted).child(text(
                        "Preview truncated to first 48 KiB.",
                        "预览已截断至前 48 KiB。",
                        "預覽已截斷至前 48 KiB。",
                    )))
                }),
        );
    }

    // File list
    if extras.workspace_files.is_empty() {
        root = root.child(div().text_xs().text_color(muted).child(text(
            "No files in this Bot's Home workspace yet.",
            "此 Bot 的主目录工作区中暂无文件。",
            "此 Bot 的主目錄工作區中暫無檔案。",
        )));
    } else {
        let selected_rel = extras.workspace_preview.map(|p| p.relative_path.as_str());
        let mut list = v_flex().gap_1();
        for entry in extras.workspace_files {
            let is_selected = selected_rel == Some(entry.relative_path.as_str());
            let on_select = actions.on_select_workspace_file.clone();
            let rel_for_click = entry.relative_path.clone();
            let icon = if entry.relative_path.ends_with(".md") {
                IconName::FileText
            } else {
                IconName::File
            };
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "bot-ws-file-{}",
                        entry.relative_path
                    )))
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .rounded(px(5.0))
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .when(is_selected, |row| {
                        row.bg(accent.opacity(0.14))
                            .border_1()
                            .border_color(accent.opacity(0.35))
                    })
                    .when(!is_selected, |row| {
                        row.bg(secondary.opacity(0.3))
                            .hover(|s| s.bg(secondary.opacity(0.6)))
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let next = if is_selected {
                            None
                        } else {
                            Some(rel_for_click.clone())
                        };
                        (on_select)(next, window, cx);
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(Icon::new(icon).xsmall().text_color(muted))
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(fg)
                                    .child(entry.relative_path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(format_file_bytes(entry.bytes)),
                    ),
            );
        }
        root = root.child(inspector_section(
            text("Workspace files", "工作区文件", "工作區檔案"),
            list,
            muted,
        ));
    }

    root.into_any_element()
}

fn format_file_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn inspector_section(title: &str, body: impl IntoElement, muted: gpui::Hsla) -> AnyElement {
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(title.to_string()),
        )
        .child(body)
        .into_any_element()
}

fn kv_row(key: &str, value: &str, fg: gpui::Hsla, muted: gpui::Hsla) -> AnyElement {
    h_flex()
        .w_full()
        .justify_between()
        .gap_2()
        .child(div().text_xs().text_color(muted).child(key.to_string()))
        .child(
            div()
                .text_xs()
                .truncate()
                .text_color(fg)
                .child(value.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_scanner_and_preview_reject_traversal_and_read_files() {
        let dir = std::env::temp_dir().join(format!("vibex-bot-ws-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("memory")).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "# Rules\n").unwrap();
        std::fs::write(dir.join("memory/MEMORY.md"), "- Always run tests\n").unwrap();

        let home = dir.to_string_lossy().to_string();
        let files = scan_bot_workspace_files(&home);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].relative_path, "AGENTS.md");
        assert_eq!(files[1].relative_path, "memory/MEMORY.md");

        let preview = read_bot_workspace_preview(&home, "memory/MEMORY.md").unwrap();
        assert!(!preview.is_binary);
        assert!(preview.content.contains("Always run tests"));

        assert!(read_bot_workspace_preview(&home, "../escape.txt").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
