//! Work-mode `Library` tab (`MEMORY.md`, `SOUL.md`, Topic Notes, Home
//! Workspace files, and Recent Memory Changes) using flat borderless sections.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{BotAvatarColor, BotMemoryScope, BotStatusSnapshot};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    controls::{badge_pill, format_bytes, icon_btn, pill_button},
    icons,
    theme::{SpaceTheme, bot_palette, mix_hsla, with_alpha},
};

use super::{
    BotInspectorRoute, BotInspectorSignals, BotSettingsPage,
    primitives::{
        card_box, card_section_header, clean_journal_summary, expand_list_toggle_btn,
        humanize_memory_journal_action,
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

    let mem = snap.direct_memory.as_ref();
    let lines = mem.map(|m| m.global_lines).unwrap_or(0);
    let max_lines = mem.map(|m| m.global_max_lines.max(1)).unwrap_or(200);
    let bytes = mem.map(|m| m.global_bytes).unwrap_or(0);
    let fill_ratio = (lines as f32 / max_lines as f32).clamp(0.0, 1.0);
    let forget_open = sig.forget_open.get();

    let b_mem = bridge.clone();
    let bid_mem = bot.id.clone();
    let b_mem_row = bridge.clone();
    let bid_mem_row = bot.id.clone();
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

    // 1. Long-term Memory (`MEMORY.md`) — dedicated warm amber-tinted card block
    let memory_accent = bot_palette(BotAvatarColor::Amber, theme.dark).accent;
    let memory_bg = mix_hsla(
        theme.surface_card,
        memory_accent,
        if theme.dark { 0.12 } else { 0.085 },
    );
    let memory_border = with_alpha(memory_accent, if theme.dark { 0.28 } else { 0.24 });
    let memory_badge_bg = with_alpha(memory_accent, if theme.dark { 0.20 } else { 0.15 });
    let memory_hover_bg = with_alpha(memory_accent, if theme.dark { 0.18 } else { 0.12 });
    let memory_track_bg = with_alpha(memory_accent, if theme.dark { 0.22 } else { 0.16 });

    let mut memory_card = view()
        .w_full()
        .min_w(px(0.0))
        .p(px(13.0))
        .rounded(px(14.0))
        .bg(memory_bg)
        .border_1()
        .border_color(memory_border)
        .gap(px(9.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    button()
                        .on_press(move || {
                            b_mem_row.send(BotSpaceCommand::OpenGlobalMemory(bid_mem_row.clone()))
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(9.0))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.84))
                        .child(
                            view()
                                .size(px(28.0))
                                .flex_shrink_0()
                                .rounded(px(8.0))
                                .bg(memory_badge_bg)
                                .items_center()
                                .justify_center()
                                .child(
                                    svg(icons::book_open())
                                        .size(px(14.5))
                                        .text_color(memory_accent),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(1.5))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            text(locale.tr(
                                                "Long-term Memory",
                                                "长期记忆",
                                                "長期記憶",
                                            ))
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg)
                                            .truncate(),
                                        ),
                                )
                                .child(
                                    text("MEMORY.md")
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(icon_btn(
                            icons::sparkles(),
                            24.0,
                            12.5,
                            theme.fg_secondary,
                            memory_hover_bg,
                            None,
                            move || b_tidy.send(BotSpaceCommand::RunTidyUp(bid_tidy.clone())),
                        ))
                        .child(icon_btn(
                            icons::edit_pencil(),
                            24.0,
                            12.5,
                            theme.fg_secondary,
                            memory_hover_bg,
                            None,
                            move || b_mem.send(BotSpaceCommand::OpenGlobalMemory(bid_mem.clone())),
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(4.5))
                .rounded_full()
                .bg(memory_track_bg)
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .w(percentage(fill_ratio))
                        .rounded_full()
                        .bg(memory_accent),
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
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            button()
                                .on_press(move || sig.forget_open.set(!sig.forget_open.get()))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(memory_hover_bg))
                                .child(
                                    text(if forget_open {
                                        locale.tr("Hide forget", "收起遗忘", "收合遺忘")
                                    } else {
                                        locale.tr("Forget keyword", "按关键词遗忘", "按關鍵詞遺忘")
                                    })
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    sig.route.set(BotInspectorRoute::SettingsSubpage(
                                        BotSettingsPage::MemoryMaintenance,
                                    ));
                                })
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(memory_hover_bg))
                                .child(
                                    text(locale.tr("Consolidate", "历史整理", "歷史整理"))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_secondary),
                                ),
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
                        .h(px(28.0))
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

    // 2. Personality & Principles (`SOUL.md`) — dedicated cool indigo-tinted card block
    let has_drift = mem.is_some_and(|m| m.soul_drift.is_some());
    let soul_accent = bot_palette(BotAvatarColor::Indigo, theme.dark).accent;
    let soul_bg = mix_hsla(
        theme.surface_card,
        soul_accent,
        if theme.dark { 0.13 } else { 0.08 },
    );
    let soul_hover_bg = mix_hsla(
        theme.surface_card,
        soul_accent,
        if theme.dark { 0.18 } else { 0.125 },
    );
    let soul_border = with_alpha(soul_accent, if theme.dark { 0.28 } else { 0.23 });
    let soul_badge_bg = with_alpha(soul_accent, if theme.dark { 0.22 } else { 0.15 });

    let soul_card = button()
        .on_press(move || b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone())))
        .w_full()
        .min_w(px(0.0))
        .p(px(13.0))
        .rounded(px(14.0))
        .bg(soul_bg)
        .border_1()
        .border_color(soul_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(9.0))
        .cursor_pointer()
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(soul_hover_bg))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .child(
                    view()
                        .size(px(28.0))
                        .flex_shrink_0()
                        .rounded(px(8.0))
                        .bg(soul_badge_bg)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::sparkles())
                                .size(px(14.5))
                                .text_color(soul_accent),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(locale.tr(
                                        "Personality & Principles",
                                        "性格与原则",
                                        "性格與原則",
                                    ))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                                )
                                .child(
                                    text("SOUL.md")
                                        .flex_shrink_0()
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted),
                                )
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
                        .child(
                            text(locale.tr(
                                "Defines tone, boundaries, and collaboration principles",
                                "定义 Bot 的语气风格、行为边界与协作原则",
                                "定義 Bot 的語氣風格、行為邊界與協作原則",
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                        ),
                ),
        )
        .child(
            svg(icons::chevron_right())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(with_alpha(
                    soul_accent,
                    if theme.dark { 0.85 } else { 0.78 },
                )),
        );

    // 2. Topic Notes (flat collapsible section)
    let topic_count = mem.map(|m| m.topic_files.len()).unwrap_or(0);
    let topics_collapsed = sig.section_collapsed.get().contains("library_topics");
    let topics_open = !topics_collapsed;
    let mut topics_section = card_box(theme).child(card_section_header(
        locale.tr("Topic Notes", "主题笔记", "主題筆記"),
        (topic_count > 0).then(|| topic_count.to_string()),
        topics_open,
        move || sig.toggle_section_collapsed("library_topics"),
        Some(
            icon_btn(
                icons::plus(),
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || b_new_topic.send(BotSpaceCommand::NewTopicNote(bid_new_topic.clone())),
            )
            .into_element(),
        ),
        theme,
    ));

    if topics_open && let Some(m) = mem {
        if m.topic_files.is_empty() {
            topics_section = topics_section.child(
                view().px(px(6.0)).py(px(4.0)).child(
                    text(locale.tr(
                        "Save project notes or playbooks here — the Bot reads them automatically.",
                        "按项目或领域沉淀长期参考资料，对话时 Bot 会自动查阅。",
                        "按專案或領域沉澱長期參考資料，對話時 Bot 會自動查閱。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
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
                topics_section = topics_section.child(
                    button()
                        .on_press(move || {
                            b_t.send(BotSpaceCommand::OpenTopicMemory {
                                bot_id: bid.clone(),
                                slug: slug.clone(),
                                title: title.clone(),
                            })
                        })
                        .w_full()
                        .px(px(6.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .transition_colors()
                        .duration(120.0)
                        .hover(move |s| s.bg(theme.surface_hover))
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
                                        .flex_shrink_0()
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
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            }
        }
    }

    // 3. Home Workspace Files (migrated from old Computer tab into Library!)
    let cur_dir = snap.workspace_dir.clone();
    let parent_dir = std::path::Path::new(&cur_dir)
        .parent()
        .map(|p| p.to_string_lossy().to_string());
    let home_root = mem.map(|m| m.home_dir.clone()).unwrap_or_default();
    let can_go_up = !cur_dir.is_empty()
        && cur_dir != home_root
        && parent_dir
            .as_deref()
            .is_some_and(|p| p.starts_with(&home_root));

    let b_up = bridge.clone();
    let bid_up = bot.id.clone();
    let files_expanded = sig.files_expanded.get();
    let file_count = snap.workspace_files.len();

    let files_trailing = if files_expanded && can_go_up {
        let up = parent_dir.unwrap_or_default();
        Some(
            button()
                .on_press(move || {
                    b_up.send(BotSpaceCommand::BrowseWorkspaceDir {
                        bot_id: bid_up.clone(),
                        path: up.clone(),
                    })
                })
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    svg(icons::chevron_left())
                        .size(px(11.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr("Up", "上级", "上層"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .into_element(),
        )
    } else {
        None
    };

    let mut files_section = card_box(theme).child(card_section_header(
        locale.tr("Home Workspace", "工作区文件", "工作區檔案"),
        Some(file_count.to_string()),
        files_expanded,
        move || sig.files_expanded.set(!sig.files_expanded.get()),
        files_trailing,
        theme,
    ));

    if files_expanded {
        if snap.workspace_files.is_empty() {
            files_section = files_section.child(
                view().px(px(6.0)).py(px(4.0)).child(
                    text(locale.tr("Empty folder", "空目录", "空目錄"))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
            );
        } else {
            for item in &snap.workspace_files {
                let b_f = bridge.clone();
                let bid = bot.id.clone();
                let path = item.path.clone();
                let is_dir = item.is_dir;

                files_section = files_section.child(
                    button()
                        .on_press(move || {
                            if is_dir {
                                b_f.send(BotSpaceCommand::BrowseWorkspaceDir {
                                    bot_id: bid.clone(),
                                    path: path.clone(),
                                });
                            } else {
                                b_f.send(BotSpaceCommand::PreviewWorkspaceFile {
                                    bot_id: bid.clone(),
                                    path: path.clone(),
                                });
                            }
                        })
                        .w_full()
                        .px(px(6.0))
                        .py(px(5.5))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .transition_colors()
                        .duration(120.0)
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(if is_dir {
                                        icons::folder()
                                    } else {
                                        icons::file_text()
                                    })
                                    .size(px(13.5))
                                    .flex_shrink_0()
                                    .text_color(if is_dir {
                                        theme.fg_secondary
                                    } else {
                                        theme.fg_muted
                                    }),
                                )
                                .child(
                                    text(item.name.clone())
                                        .text_size(px(12.0))
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(if is_dir {
                                String::new()
                            } else {
                                format_bytes(item.size_bytes)
                            })
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                );
            }
        }
    }

    let mut library_col = view()
        .w_full()
        .p(px(14.0))
        .gap(px(12.0))
        .child(memory_card)
        .child(soul_card)
        .child(topics_section)
        .child(files_section);

    // 4. Recent Memory Changes (conditional)
    if let Some(mem) = mem {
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
            let journal_collapsed = sig.section_collapsed.get().contains("library_journal");
            let journal_open = !journal_collapsed;
            let visible_limit = if journal_expanded { undoable.len() } else { 3 };
            let total_count = undoable.len();

            let mut journal_section = card_box(theme).child(card_section_header(
                locale.tr("Recent Memory Changes", "最近记忆变更", "最近記憶變更"),
                Some(total_count.to_string()),
                journal_open,
                move || sig.toggle_section_collapsed("library_journal"),
                None,
                theme,
            ));

            if journal_open {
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
                    journal_section = journal_section.child(
                        view()
                            .w_full()
                            .px(px(6.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(3.0))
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
                            .child(icon_btn(
                                icons::undo_ccw(),
                                24.0,
                                12.5,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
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
                    journal_section = journal_section.child(expand_list_toggle_btn(
                        toggle_label,
                        theme,
                        move || sig.journal_expanded.set(!sig.journal_expanded.get()),
                    ));
                }
            }

            library_col = library_col.child(journal_section);
        }
    }

    library_col
}
