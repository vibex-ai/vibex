//! Classic `Library` (`知识库`) tab rendered with warm `card_box` containers
//! (`MEMORY.md`, `SOUL.md`, Topic Notes, Automatic Memory Consolidation / Dream,
//! and Recent Memory Changes).

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{BotMemoryScope, BotStatusSnapshot};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    controls::{badge_pill, format_bytes, pill_button, section_header},
    icons,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorSignals,
    primitives::{
        card_box, clean_journal_summary, expand_list_toggle_btn, humanize_memory_journal_action,
        inspector_group_eyebrow,
    },
};

pub(crate) fn render_bot_library_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);

    let mem = snap.direct_memory.as_ref();
    let lines = mem.map(|m| m.global_lines).unwrap_or(0);
    let max_lines = mem.map(|m| m.global_max_lines.max(1)).unwrap_or(200);
    let bytes = mem.map(|m| m.global_bytes).unwrap_or(0);
    let fill_ratio = (lines as f32 / max_lines as f32).clamp(0.0, 1.0);
    let forget_open = sig.forget_open.get();

    let b_mem = bridge.clone();
    let bid_mem = bot.id.clone();
    let b_tidy = bridge.clone();
    let bid_tidy = bot.id.clone();
    let b_soul = bridge.clone();
    let bid_soul = bot.id.clone();
    let b_new_topic = bridge.clone();
    let bid_new_topic = bot.id.clone();
    let forget_val = sig.forget_query.get();
    let b_forget = bridge.clone();
    let bid_forget = bot.id.clone();
    let forget_submit = forget_val.clone();

    let capacity_caption = locale.tr_fmt(
        "{lines} / {max} entries · {size}",
        "已记录 {lines} / {max} 条 · {size}",
        "已記錄 {lines} / {max} 條 · {size}",
        &[
            ("lines", lines.to_string()),
            ("max", max_lines.to_string()),
            ("size", format_bytes(bytes as u64)),
        ],
    );

    let mut memory_card = card_box(theme)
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
                        .gap(px(6.0))
                        .child(
                            svg(icons::book_open())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        )
                        .child(
                            text(locale.tr("Long-term Memory", "长期记忆", "長期記憶"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill(
                            "MEMORY.md",
                            theme.surface_subtle,
                            theme.fg_muted,
                        )),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(pill_button(
                            locale.tr("Tidy", "整理", "整理"),
                            Some(icons::sparkles()),
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || b_tidy.send(BotSpaceCommand::RunTidyUp(bid_tidy.clone())),
                        ))
                        .child(pill_button(
                            locale.tr("Edit", "编辑", "編輯"),
                            Some(icons::edit_pencil()),
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg,
                            Some(theme.border),
                            move || b_mem.send(BotSpaceCommand::OpenGlobalMemory(bid_mem.clone())),
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(5.0))
                .rounded_full()
                .bg(theme.pill_track)
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .w(percentage(fill_ratio))
                        .rounded_full()
                        .bg(pal.accent),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(capacity_caption)
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    button()
                        .on_press(move || sig.forget_open.set(!sig.forget_open.get()))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(if forget_open {
                                locale.tr("Hide forget", "收起遗忘", "收合遺忘")
                            } else {
                                locale.tr("Forget keyword", "按关键词遗忘", "按關鍵詞遺忘")
                            })
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                        ),
                ),
        );

    if forget_open {
        memory_card = memory_card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(29.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .justify_center()
                        .child(
                            input()
                                .w_full()
                                .value(forget_val.clone())
                                .placeholder(locale.tr(
                                    "Enter keyword to forget",
                                    "输入想让 Bot 忘掉的关键词",
                                    "輸入想讓 Bot 忘掉的關鍵詞",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| sig.forget_query.set(v.to_string())),
                        ),
                )
                .child(pill_button(
                    locale.tr("Forget", "遗忘", "遺忘"),
                    Some(icons::trash()),
                    with_alpha(theme.danger, 0.09),
                    with_alpha(theme.danger, 0.16),
                    theme.danger,
                    None,
                    move || {
                        let q = forget_submit.trim().to_string();
                        if !q.is_empty() {
                            b_forget.send(BotSpaceCommand::ForgetMemory {
                                bot_id: bid_forget.clone(),
                                scope: BotMemoryScope::Global,
                                topic: None,
                                query: q,
                            });
                            sig.forget_query.set(String::new());
                            sig.forget_open.set(false);
                        }
                    },
                )),
        );
    }

    let has_drift = mem.is_some_and(|m| m.soul_drift.is_some());
    let soul_card = card_box(theme)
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
                        .gap(px(6.0))
                        .child(
                            svg(icons::sparkles())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        )
                        .child(
                            text(locale.tr("Personality & Principles", "性格与原则", "性格與原則"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill("SOUL.md", theme.surface_subtle, theme.fg_muted))
                        .child(when(
                            move || has_drift,
                            move || {
                                badge_pill(
                                    locale.tr("Drifted", "有差异", "有差異"),
                                    with_alpha(theme.warning, 0.14),
                                    theme.warning,
                                )
                            },
                        )),
                )
                .child(pill_button(
                    locale.tr("Edit", "编辑", "編輯"),
                    Some(icons::edit_pencil()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border),
                    move || b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone())),
                )),
        )
        .child(
            text(locale.tr(
                "Defines how this Bot speaks, collaborates, and makes decisions.",
                "定义这个 Bot 的说话风格、工作习惯与协作边界。",
                "定義這個 Bot 的說話風格、工作習慣與協作邊界。",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        );

    // Topic notes
    let topic_count = mem.map(|m| m.topic_files.len()).unwrap_or(0);
    let mut topics_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Topic Notes", "主题笔记", "主題筆記"),
                        theme,
                    ))
                    .child(when(
                        move || topic_count > 0,
                        move || {
                            badge_pill(
                                topic_count.to_string(),
                                theme.surface_subtle,
                                theme.fg_muted,
                            )
                        },
                    )),
            )
            .child(pill_button(
                locale.tr("New", "新建", "新建"),
                Some(icons::plus()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                move || b_new_topic.send(BotSpaceCommand::NewTopicNote(bid_new_topic.clone())),
            )),
    );

    if let Some(m) = mem {
        if m.topic_files.is_empty() {
            topics_card = topics_card.child(
                text(locale.tr(
                    "Save project notes or playbooks here — the Bot reads them automatically.",
                    "按项目或领域沉淀长期参考资料，对话时 Bot 会自动查阅。",
                    "按專案或領域沉澱長期參考資料，對話時 Bot 會自動查閱。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        } else {
            for topic in &m.topic_files {
                let b_t = bridge.clone();
                let bid = bot.id.clone();
                let slug = topic.slug.clone();
                let title = topic.title.clone();
                let lines_label = locale.tr_fmt(
                    "{n} lines",
                    "{n} 行",
                    "{n} 行",
                    &[("n", topic.lines.to_string())],
                );
                topics_card = topics_card.child(
                    button()
                        .on_press(move || {
                            b_t.send(BotSpaceCommand::OpenTopicMemory {
                                bot_id: bid.clone(),
                                slug: slug.clone(),
                                title: title.clone(),
                            })
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.985))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(icons::file_text())
                                        .size(px(13.0))
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(topic.title.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(lines_label)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            }
        }
    }

    // Memory consolidation (previously geeky "Cross-Session DREAM")
    let b_dry = bridge.clone();
    let bid_dry = bot.id.clone();
    let b_apply = bridge.clone();
    let bid_apply = bot.id.clone();

    let mut dream_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Memory Consolidation", "历史记忆整理", "歷史記憶整理"),
                    theme,
                )),
        )
        .child(
            text(locale.tr(
                "Review past conversations and extract reusable preferences into long-term memory.",
                "回顾过往人工对话，自动提炼值得长期记住的偏好与经验。",
                "回顧過往人工對話，自動提煉值得長期記住的偏好與經驗。",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(pill_button(
                    locale.tr("Preview", "预览候选", "預覽候選"),
                    Some(icons::sparkles()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border),
                    move || {
                        b_dry.send(BotSpaceCommand::RunDream {
                            bot_id: bid_dry.clone(),
                            dry_run: true,
                        })
                    },
                ))
                .child(pill_button(
                    locale.tr("Consolidate", "提炼并写入", "提煉並寫入"),
                    None,
                    pal.soft_tint,
                    with_alpha(pal.accent, 0.22),
                    pal.accent,
                    Some(with_alpha(pal.accent, 0.30)),
                    move || {
                        b_apply.send(BotSpaceCommand::RunDream {
                            bot_id: bid_apply.clone(),
                            dry_run: false,
                        })
                    },
                )),
        );

    if let Some(report) = &snap.direct_dream_report {
        let report_line = locale.tr_fmt(
            "Scanned {s} sessions · {c} candidates · {a} applied",
            "已扫描 {s} 个会话 · {c} 条候选 · 已写入 {a} 条",
            "已掃描 {s} 個會話 · {c} 條候選 · 已寫入 {a} 條",
            &[
                ("s", report.scanned_session_count.to_string()),
                ("c", report.candidates.len().to_string()),
                ("a", report.applied_count.to_string()),
            ],
        );
        dream_card = dream_card.child(
            view()
                .w_full()
                .p(px(9.0))
                .rounded(px(10.0))
                .bg(theme.surface_subtle)
                .child(
                    text(report_line)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    let mut library_col = view()
        .w_full()
        .p(px(14.0))
        .gap(px(10.0))
        .child(inspector_group_eyebrow(
            locale.tr("Core Memory", "核心记忆", "核心記憶"),
            theme,
        ))
        .child(memory_card)
        .child(soul_card)
        .child(topics_card)
        .child(inspector_group_eyebrow(
            locale.tr("Maintenance & History", "整理与记录", "整理與記錄"),
            theme,
        ))
        .child(dream_card);

    if let Some(mem) = &snap.direct_memory {
        let undoable: Vec<_> = mem
            .recent_journal
            .iter()
            .rev()
            .filter(|entry| !entry.undone)
            .take(8)
            .cloned()
            .collect();
        if !undoable.is_empty() {
            let journal_expanded = sig.journal_expanded.get();
            let visible_limit = if journal_expanded { undoable.len() } else { 3 };
            let total_count = undoable.len();
            let mut journal_card = card_box(theme).child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_header(
                        locale.tr("Recent Memory Changes", "最近记忆变更", "最近記憶變更"),
                        theme,
                    ))
                    .child(badge_pill(
                        &total_count.to_string(),
                        theme.surface_subtle,
                        theme.fg_secondary,
                    )),
            );
            for entry in undoable.into_iter().take(visible_limit) {
                let b_undo = bridge.clone();
                let bid_undo = bot.id.clone();
                let jid_undo = entry.id.clone();
                let raw_summary = if entry.summary.trim().is_empty() {
                    entry.target_file.clone()
                } else {
                    entry.summary.clone()
                };
                let title_text = clean_journal_summary(&raw_summary);
                let (action_label, action_bg, action_fg) =
                    humanize_memory_journal_action(&entry.action, locale, theme);
                journal_card = journal_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(4.0))
                                .child(view().flex_row().items_center().child(badge_pill(
                                    action_label,
                                    action_bg,
                                    action_fg,
                                )))
                                .child(
                                    text(title_text)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_secondary)
                                        .truncate(),
                                ),
                        )
                        .child(pill_button(
                            locale.tr("Undo", "撤销", "復原"),
                            Some(icons::undo_ccw()),
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || {
                                b_undo.send(BotSpaceCommand::UndoMemory {
                                    bot_id: bid_undo.clone(),
                                    journal_id: jid_undo.clone(),
                                })
                            },
                        )),
                );
            }
            if total_count > 3 {
                let toggle_label = if journal_expanded {
                    locale.tr("Show less", "收起", "收合").to_string()
                } else {
                    locale.tr_fmt(
                        "Show all ({count})",
                        "展开全部（{count}）",
                        "展開全部（{count}）",
                        &[("count", total_count.to_string())],
                    )
                };
                journal_card =
                    journal_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                        sig.journal_expanded.set(!sig.journal_expanded.get())
                    }));
            }
            library_col = library_col.child(journal_card);
        }
    }

    library_col
}
