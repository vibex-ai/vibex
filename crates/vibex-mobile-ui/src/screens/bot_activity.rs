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

/// Dual-section 24-hour `Today` digest summary for mobile Bot activity (`P2-T02`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotTodaySummaryView {
    pub delivered: Vec<String>,
    pub blockers: Vec<String>,
}

/// One proactive `Up next` suggestion row inside mobile Bot activity (`P2-T08`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotUpNextRowView {
    pub id: String,
    pub title: String,
    pub detail: String,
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

/// One multi-Bot collaboration room row inside the mobile Bot activity sheet (`P3-T02`).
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

/// Callbacks and reactive state for the mobile Bot activity sheet.
#[derive(Clone)]
pub struct BotActivityHost {
    pub open: Signal<bool>,
    pub bot_name: Signal<SharedString>,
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
    pub on_refresh: Rc<dyn Fn()>,
    pub on_open_worker_session: Rc<dyn Fn(&str)>,
    pub on_open_worker_diff: Rc<dyn Fn(&str)>,
    pub on_dismiss_item: Rc<dyn Fn(&str)>,
    pub on_start_suggestion: Rc<dyn Fn(&str)>,
    pub on_dismiss_suggestion: Rc<dyn Fn(&str)>,
    pub on_toggle_look_around: Rc<dyn Fn(bool)>,
    pub on_close: Rc<dyn Fn()>,
}

pub fn bot_activity(host: BotActivityHost) -> impl IntoElement {
    let open = host.open;
    let bot_name = host.bot_name;
    let today = host.today;
    let today_collapsed = host.today_collapsed;
    let workers = host.workers;
    let items = host.items;
    let suggestions = host.suggestions;
    let rooms = host.rooms;
    let dream = host.dream;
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
                                SharedString::from(copy::fill(
                                    "{name} · {workers} workers · {items} items",
                                    "{name} · {workers} 个工作代理 · {items} 个事项",
                                    "{name} · {workers} 個工作代理 · {items} 個事項",
                                    &[
                                        ("name", bot_name.get().to_string()),
                                        ("workers", workers.with(Vec::len).to_string()),
                                        ("items", items.with(Vec::len).to_string()),
                                    ],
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
                        // Collapsible Today (24h) digest (P2-T02)
                        .child(
                            sheet_card()
                                .p(px(surface::ROW_INSET))
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(move || {
                                                today.with(|t| {
                                                    copy::fill(
                                                        "Today (24h) · {delivered} delivered · {blockers} blockers",
                                                        "今日（24 小时）· 已交付 {delivered} · 阻塞 {blockers}",
                                                        "今日（24 小時）· 已交付 {delivered} · 阻塞 {blockers}",
                                                        &[
                                                            (
                                                                "delivered",
                                                                t.delivered.len().to_string(),
                                                            ),
                                                            (
                                                                "blockers",
                                                                t.blockers.len().to_string(),
                                                            ),
                                                        ],
                                                    )
                                                })
                                            })
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                        )
                                        .child(
                                            action::link(
                                                copy::text("Toggle", "展开/收起", "展開/收合"),
                                                move || {
                                                    today_collapsed.set(!today_collapsed.get());
                                                },
                                            ),
                                        ),
                                )
                                .child(when(
                                    move || !today_collapsed.get(),
                                    move || {
                                        view()
                                            .gap(px(theme::SPACING_XS))
                                            .child(when(
                                                move || today.with(|t| !t.blockers.is_empty()),
                                                move || {
                                                    text(move || {
                                                        today.with(|t| {
                                                            copy::fill(
                                                                "Blockers: {list}",
                                                                "阻塞项：{list}",
                                                                "阻塞項：{list}",
                                                                &[("list", t.blockers.join(" · "))],
                                                            )
                                                        })
                                                    })
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::accent_red)
                                                },
                                            ))
                                            .child(
                                                text(move || {
                                                    today.with(|t| {
                                                        if t.delivered.is_empty() {
                                                            copy::text(
                                                                "No completed deliveries in the past 24 hours.",
                                                                "过去 24 小时内暂无完成交付。",
                                                                "過去 24 小時內暫無完成交付。",
                                                            )
                                                            .to_string()
                                                        } else {
                                                            copy::fill(
                                                                "Delivered: {list}",
                                                                "已交付：{list}",
                                                                "已交付：{list}",
                                                                &[(
                                                                    "list",
                                                                    t.delivered.join(" · "),
                                                                )],
                                                            )
                                                        }
                                                    })
                                                })
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::text_secondary),
                                            )
                                    },
                                )),
                        )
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
                        // Up next proactive suggestions (P2-T08)
                        .child(when(
                            move || suggestions.with(|list| !list.is_empty()),
                            {
                                let on_start = host.on_start_suggestion.clone();
                                let on_dismiss = host.on_dismiss_suggestion.clone();
                                move || {
                                    let on_start = on_start.clone();
                                    let on_dismiss = on_dismiss.clone();
                                    view()
                                        .gap(px(theme::SPACING_SM))
                                        .child(section_label(copy::text(
                                            "Up next",
                                            "下一步建议",
                                            "下一步建議",
                                        )))
                                        .child(each(
                                            move || suggestions.get(),
                                            |sug| sug.id.clone(),
                                            move |sug, _| {
                                                suggestion_row(
                                                    sug,
                                                    busy,
                                                    on_start.clone(),
                                                    on_dismiss.clone(),
                                                )
                                            },
                                        ))
                                }
                            },
                        ))
                        // Multi-Bot collaboration rooms (P3-T02)
                        .child(when(
                            move || rooms.with(|list| !list.is_empty()),
                            move || {
                                view()
                                    .gap(px(theme::SPACING_SM))
                                    .child(section_label(copy::text(
                                        "Bot rooms",
                                        "Bot 协作房间",
                                        "Bot 協作房間",
                                    )))
                                    .child(each(
                                        move || rooms.get(),
                                        |room| room.id.clone(),
                                        move |room, _| room_row(room),
                                    ))
                            },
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
                                            copy::fill(
                                                "MEMORY.md · {lines}/{max_lines} lines · {kib}/{max_kib} KiB",
                                                "MEMORY.md · {lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                                                "MEMORY.md · {lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                                                &[
                                                    ("lines", m.global_lines.to_string()),
                                                    ("max_lines", m.global_max_lines.to_string()),
                                                    ("kib", m.global_kib.to_string()),
                                                    ("max_kib", m.global_max_kib.to_string()),
                                                ],
                                            )
                                        })
                                    })
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                                )
                                .child(when(
                                    move || dream.with(|d| d.scanned_sessions > 0),
                                    move || {
                                        text(move || {
                                            dream.with(|d| {
                                                copy::fill(
                                                    "DREAM · {sessions} sessions · {candidates} candidates · {applied} applied",
                                                    "DREAM · {sessions} 个会话 · {candidates} 条候选 · 已应用 {applied} 条",
                                                    "DREAM · {sessions} 個工作階段 · {candidates} 條候選 · 已套用 {applied} 條",
                                                    &[
                                                        ("sessions", d.scanned_sessions.to_string()),
                                                        ("candidates", d.candidate_count.to_string()),
                                                        ("applied", d.applied_count.to_string()),
                                                    ],
                                                )
                                            })
                                        })
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted)
                                    },
                                ))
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
                                                        copy::fill(
                                                            "Look around: every {minutes}m",
                                                            "定时巡检：每 {minutes} 分钟",
                                                            "定時巡檢：每 {minutes} 分鐘",
                                                            &[(
                                                                "minutes",
                                                                m.look_around_interval_minutes
                                                                    .to_string(),
                                                            )],
                                                        )
                                                    } else {
                                                        copy::text(
                                                            "Look around: off",
                                                            "定时巡检：已关闭",
                                                            "定時巡檢：已關閉",
                                                        )
                                                        .to_string()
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

fn room_row(room: ReadSignal<BotRoomRowView>) -> impl IntoElement {
    sheet_card()
        .p(px(surface::ROW_INSET))
        .gap(px(theme::SPACING_XS))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(move || room.with(|r| r.title.clone()))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(surface::badge(
                    move || {
                        SharedString::from(room.with(|r| {
                            copy::fill(
                                "{count} bots",
                                "{count} 个 Bot",
                                "{count} 個 Bot",
                                &[("count", r.member_count.to_string())],
                            )
                        }))
                    },
                    theme::text_secondary,
                )),
        )
        .child(
            text(move || {
                room.with(|r| match &r.last_addressed_name {
                    Some(last) => copy::fill(
                        "Lead: {lead} · Sticky: @{last}",
                        "主控：{lead} · 粘性：@{last}",
                        "主控：{lead} · 黏性：@{last}",
                        &[("lead", r.lead_name.clone()), ("last", last.clone())],
                    ),
                    None => copy::fill(
                        "Lead: {lead}",
                        "主控：{lead}",
                        "主控：{lead}",
                        &[("lead", r.lead_name.clone())],
                    ),
                })
            })
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        )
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
                                copy::text("Human", "人工接管", "人工接管").to_string()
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

fn suggestion_row(
    suggestion: ReadSignal<BotUpNextRowView>,
    busy: Signal<bool>,
    on_start: Rc<dyn Fn(&str)>,
    on_dismiss: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let sug_id_a = suggestion.with(|s| s.id.clone());
    let sug_id_b = sug_id_a.clone();

    sheet_card()
        .p(px(surface::ROW_INSET))
        .gap(px(theme::SPACING_SM))
        .child(
            text(move || suggestion.with(|s| s.title.clone()))
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        )
        .child(when(
            move || suggestion.with(|s| !s.detail.is_empty()),
            move || {
                text(move || suggestion.with(|s| s.detail.clone()))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_secondary)
            },
        ))
        .child(
            view()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(
                    action::solid(copy::text("Start", "开始", "開始"), move || {
                        on_start(&sug_id_a)
                    })
                    .h(px(theme::SEGMENT_HEIGHT))
                    .disabled(move || busy.get()),
                )
                .child(
                    action::tonal(copy::text("Dismiss", "忽略", "忽略"), move || {
                        on_dismiss(&sug_id_b)
                    })
                    .h(px(theme::SEGMENT_HEIGHT))
                    .disabled(move || busy.get()),
                ),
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

    #[test]
    fn bot_today_and_up_next_views_are_compact() {
        let today = BotTodaySummaryView {
            delivered: vec!["Fix reconnect race".to_string()],
            blockers: vec!["Approve deploy".to_string()],
        };
        let suggestion = BotUpNextRowView {
            id: "sug-1".to_string(),
            title: "Clean stale worktree".to_string(),
            detail: "Untouched for 9 days.".to_string(),
        };
        assert_eq!(today.delivered.len(), 1);
        assert_eq!(today.blockers.len(), 1);
        assert_eq!(suggestion.id, "sug-1");
    }

    #[test]
    fn bot_room_and_dream_views_capture_phase3_state() {
        let room = BotRoomRowView {
            id: "room-1".to_string(),
            title: "Release Room".to_string(),
            member_count: 2,
            lead_name: "Nova".to_string(),
            last_addressed_name: Some("Atlas".to_string()),
        };
        let dream = BotDreamSummaryView {
            scanned_sessions: 5,
            candidate_count: 2,
            applied_count: 1,
        };
        assert_eq!(room.member_count, 2);
        assert_eq!(room.last_addressed_name.as_deref(), Some("Atlas"));
        assert_eq!(dream.candidate_count, 2);
    }
}
