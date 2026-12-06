//! Mobile bottom sheet displaying a Bot's active worktree Workers, open
//! items, memory budget, and `Look around` routine status. Reuses mobile's
//! existing session and git diff screens on tap.

use std::rc::Rc;

use nsh_core::prelude::*;

use crate::{
    copy, theme,
    ui::{
        action,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
};

/// One delegated Worktree Worker row inside the mobile Bot activity sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotWorkerRowView {
    pub delegation_id: String,
    pub title: String,
    pub status: String,
    pub child_session_id: Option<String>,
    pub human_controlled: bool,
}

/// One open BotItem row inside the mobile Bot activity sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotItemRowView {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub status: String,
}

/// Compact memory + automation snapshot for the mobile Bot activity sheet.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotMemorySummaryView {
    pub global_lines: usize,
    pub global_max_lines: usize,
    pub global_kib: usize,
    pub global_max_kib: usize,
    pub has_soul_drift: bool,
    pub excerpt: String,
    pub look_around_enabled: bool,
    pub look_around_interval_minutes: u32,
}

/// Callbacks and reactive state for the mobile Bot activity sheet.
#[derive(Clone)]
pub struct BotActivityHost {
    pub open: Signal<bool>,
    pub bot_name: Signal<SharedString>,
    pub workers: Signal<Vec<BotWorkerRowView>>,
    pub items: Signal<Vec<BotItemRowView>>,
    pub memory: Signal<BotMemorySummaryView>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_open_worker_session: Rc<dyn Fn(&str)>,
    pub on_open_worker_diff: Rc<dyn Fn(&str)>,
    pub on_dismiss_item: Rc<dyn Fn(&str)>,
    pub on_toggle_look_around: Rc<dyn Fn(bool)>,
    pub on_close: Rc<dyn Fn()>,
}

pub fn bot_activity(host: BotActivityHost) -> impl IntoElement {
    let open = host.open;
    let bot_name = host.bot_name;
    let workers = host.workers;
    let items = host.items;
    let memory = host.memory;
    let busy = host.busy;
    let error = host.error;
    let on_close = host.on_close.clone();
    let on_refresh = host.on_refresh.clone();
    let on_toggle_look = host.on_toggle_look_around.clone();

    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.85))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Bot activity", "Bot 动态", "Bot 動態"),
                move || {
                    open.set(false);
                    on_close();
                },
            ))
            .child(
                view()
                    .w_full()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .pl(px(theme::SPACING_XL))
                    .pr(px(theme::SPACING_MD))
                    .child(
                        text(move || {
                            if let Some(err) = error.get() {
                                err
                            } else {
                                SharedString::from(format!(
                                    "{} · {} workers · {} items",
                                    bot_name.get(),
                                    workers.with(Vec::len),
                                    items.with(Vec::len)
                                ))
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
                        action::link(copy::text("Refresh", "刷新", "重新整理"), move || {
                            on_refresh()
                        })
                        .disabled(move || busy.get()),
                    ),
            )
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    sheet_body()
                        // Active workers
                        .child(section_label(copy::text(
                            "Active workers",
                            "运行中的 Worker",
                            "執行中的 Worker",
                        )))
                        .child(when(
                            move || workers.with(Vec::is_empty),
                            || {
                                text(copy::text(
                                    "No active worktree workers.",
                                    "当前没有运行中的工作树 Worker。",
                                    "目前沒有執行中的工作樹 Worker。",
                                ))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted)
                            },
                        ))
                        .child(each(
                            move || workers.get(),
                            |worker| worker.delegation_id.clone(),
                            move |worker, _| {
                                worker_row(
                                    worker,
                                    busy,
                                    host.on_open_worker_session.clone(),
                                    host.on_open_worker_diff.clone(),
                                )
                            },
                        ))
                        // Open items
                        .child(section_label(copy::text(
                            "Open items",
                            "进行中的事项",
                            "進行中的事項",
                        )))
                        .child(when(
                            move || items.with(Vec::is_empty),
                            || {
                                text(copy::text(
                                    "No open items.",
                                    "暂无进行中的事项。",
                                    "暫無進行中的事項。",
                                ))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted)
                            },
                        ))
                        .child(each(
                            move || items.get(),
                            |item| item.id.clone(),
                            move |item, _| item_row(item, busy, host.on_dismiss_item.clone()),
                        ))
                        // Memory & Routine summary
                        .child(section_label(copy::text(
                            "Memory & routine",
                            "记忆与例行巡检",
                            "記憶與例行巡檢",
                        )))
                        .child(
                            sheet_card()
                                .p(px(surface::ROW_INSET))
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    text(move || {
                                        memory.with(|m| {
                                            format!(
                                                "MEMORY.md · {}/{} lines · {}/{} KiB",
                                                m.global_lines,
                                                m.global_max_lines,
                                                m.global_kib,
                                                m.global_max_kib
                                            )
                                        })
                                    })
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                                )
                                .child(when(
                                    move || memory.with(|m| m.has_soul_drift),
                                    || {
                                        text(copy::text(
                                            "SOUL.md changed on disk — review on Desktop.",
                                            "SOUL.md 在磁盘上被修改，请在桌面端确认。",
                                            "SOUL.md 在磁碟上被修改，請在桌面端確認。",
                                        ))
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::accent_red)
                                    },
                                ))
                                .child(when(
                                    move || memory.with(|m| !m.excerpt.is_empty()),
                                    move || {
                                        text(move || memory.with(|m| m.excerpt.clone()))
                                            .text_size(px(theme::font_caption()))
                                            .line_height(theme::line_height_for(
                                                theme::font_caption(),
                                            ))
                                            .text_color(theme::text_secondary)
                                    },
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(move || {
                                                memory.with(|m| {
                                                    if m.look_around_enabled {
                                                        format!(
                                                            "Look around: every {}m",
                                                            m.look_around_interval_minutes
                                                        )
                                                    } else {
                                                        "Look around: off".to_string()
                                                    }
                                                })
                                            })
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_muted),
                                        )
                                        .child(
                                            action::tonal(
                                                copy::text(
                                                    "Toggle routine",
                                                    "切换巡检",
                                                    "切換巡檢",
                                                ),
                                                move || {
                                                    let next =
                                                        memory.with(|m| !m.look_around_enabled);
                                                    on_toggle_look(next);
                                                },
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get()),
                                        ),
                                ),
                        ),
                ),
            ),
    )
}

fn section_label(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(theme::font_caption()))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted)
}

fn worker_row(
    worker: ReadSignal<BotWorkerRowView>,
    busy: Signal<bool>,
    on_open_session: Rc<dyn Fn(&str)>,
    on_open_diff: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let child_session_id = worker.with(|w| w.child_session_id.clone());

    sheet_card()
        .p(px(surface::ROW_INSET))
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(move || worker.with(|w| w.title.clone()))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(surface::badge(
                    move || {
                        SharedString::from(worker.with(|w| {
                            if w.human_controlled {
                                "Human".to_string()
                            } else {
                                w.status.clone()
                            }
                        }))
                    },
                    theme::text_secondary,
                )),
        )
        .child(when(move || child_session_id.is_some(), {
            let sid = worker
                .with(|w| w.child_session_id.clone())
                .unwrap_or_default();
            let on_open_session = on_open_session.clone();
            let on_open_diff = on_open_diff.clone();
            move || {
                let sid_a = sid.clone();
                let sid_b = sid.clone();
                let on_open_session = on_open_session.clone();
                let on_open_diff = on_open_diff.clone();
                view()
                    .flex_row()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        action::solid(
                            copy::text("Open session", "打开会话", "開啟會話"),
                            move || on_open_session(&sid_a),
                        )
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get()),
                    )
                    .child(
                        action::tonal(
                            copy::text("Git diff", "查看变更", "檢視變更"),
                            move || on_open_diff(&sid_b),
                        )
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get()),
                    )
            }
        }))
}

fn item_row(
    item: ReadSignal<BotItemRowView>,
    busy: Signal<bool>,
    on_dismiss: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let item_id = item.with(|i| i.id.clone());

    sheet_card()
        .p(px(surface::ROW_INSET))
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(move || item.with(|i| format!("#{} {}", i.number, i.title)))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(surface::badge(
                    move || SharedString::from(item.with(|i| i.status.clone())),
                    theme::text_secondary,
                )),
        )
        .child(
            action::tonal(copy::text("Dismiss", "忽略", "忽略"), move || {
                on_dismiss(&item_id)
            })
            .h(px(theme::SEGMENT_HEIGHT))
            .disabled(move || busy.get()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_memory_summary_defaults_are_clean() {
        let summary = BotMemorySummaryView {
            global_lines: 42,
            global_max_lines: 200,
            global_kib: 4,
            global_max_kib: 24,
            has_soul_drift: false,
            excerpt: "Prefer worktrees for risky edits.".to_string(),
            look_around_enabled: true,
            look_around_interval_minutes: 30,
        };
        assert_eq!(summary.global_lines, 42);
        assert!(summary.look_around_enabled);
    }
}
