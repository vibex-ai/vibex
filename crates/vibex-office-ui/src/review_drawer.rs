//! Floating rounded Right Review Stream Island (`review_drawer.rs`).
//!
//! Unifies two complementary review workflows in one spatial island:
//! 1. **AI Lossless Proposals (`P1`, `P2`)**: Attributed operations, OPC byte-identity
//!    verification facts, recalculation counts, cropped Before/After visual diffs,
//!    and 1-click undoable decisions (`Accept`, `Keep tracked` for DOCX, `Reject`).
//! 2. **Anchored Review Notes (`#1`, `#2`)**: User-pinned notes tied to specific
//!    slides, paragraphs, tables, or cells, ready for 1-click jump or batch dispatch
//!    to the active Project/Bot conversation.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeEngineFamily, OfficeProposalDecision, OfficeProposalStatus,
    OfficeProposalSummary,
};
use vibex_nsh_ui::{danger_btn, icon_btn, icons, primary_btn, secondary_btn, status_pill};

use crate::{
    bridge::{
        OfficeBridge, OfficeReviewFilter, OfficeReviewNote, OfficeUiCommand, OfficeUiSnapshot,
        clean_human_label,
    },
    theme::{
        FLOATING_BOTTOM_CLEARANCE_PX, FLOATING_EDGE_INSET_PX, OfficeTheme, REVIEW_DRAWER_WIDTH_PX,
    },
};

pub fn render_review_drawer(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    note_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let b_close = Arc::clone(&bridge);

    let pending_count = snap.pending_proposal_count();
    let notes_count = snap.review_notes.len();
    let all_count = doc.proposals.len() + notes_count;

    // Filter segment strip (`全部` | `待审提案` | `批注`).
    let mut filter_bar = view()
        .w_full()
        .p(px(2.5))
        .rounded(px(8.0))
        .bg(theme.sub_well_bg)
        .border_1()
        .border_color(base.card_border)
        .flex_row()
        .items_center()
        .gap(px(2.0));

    for (filter, label) in [
        (
            OfficeReviewFilter::All,
            format!("{} ({all_count})", locale.tr("All", "全部", "全部")),
        ),
        (
            OfficeReviewFilter::Proposals,
            format!(
                "{} ({pending_count})",
                locale.tr("Proposals", "待审提案", "待審提案")
            ),
        ),
        (
            OfficeReviewFilter::Notes,
            format!("{} ({notes_count})", locale.tr("Notes", "批注", "註解")),
        ),
    ] {
        let active = snap.review_filter == filter;
        let b_flt = Arc::clone(&bridge);
        filter_bar = filter_bar.child(
            button()
                .on_press(move || b_flt.send(OfficeUiCommand::SetReviewFilter(filter)))
                .flex_1()
                .h(px(22.0))
                .px(px(6.0))
                .rounded(px(6.0))
                .bg(if active {
                    theme.island_bg
                } else {
                    rgba(0x00000000).into()
                })
                .hover(move |s| if active { s } else { s.bg(base.surface_hover) })
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    text(label)
                        .text_size(px(11.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .tabular_nums()
                        .text_color(if active { base.fg } else { base.fg_secondary })
                        .truncate(),
                ),
        );
    }

    // Inline quick-pin note composer anchored to active selection or current view.
    let target_scope = snap.human_selection_scope();
    let target_anchor = default_note_anchor(snap, doc);
    let b_enter_note = Arc::clone(&bridge);
    let anchor_enter = target_anchor.clone();
    let label_enter = target_scope.clone();
    let b_btn_note = Arc::clone(&bridge);
    let anchor_btn = target_anchor;
    let label_btn = target_scope.clone();

    let composer = view()
        .w_full()
        .p(px(8.0))
        .rounded(px(10.0))
        .bg(theme.sub_well_bg)
        .border_1()
        .border_color(base.card_border)
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    svg(icons::message_square())
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(base.primary),
                )
                .child(
                    text(target_scope)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(base.fg_secondary)
                        .truncate(),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || note_draft.get())
                                .placeholder(locale.tr(
                                    "Pin a review note here",
                                    "输入批注内容，按 Enter 记录",
                                    "輸入註解內容，按 Enter 記錄",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| note_draft.set(v.to_owned()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_owned();
                                    if !trimmed.is_empty() {
                                        b_enter_note.send(OfficeUiCommand::AddReviewNote {
                                            anchor: anchor_enter.clone(),
                                            target_label: label_enter.clone(),
                                            text: trimmed,
                                        });
                                        note_draft.set(String::new());
                                    }
                                }),
                        ),
                )
                .child(icon_btn(
                    icons::plus(),
                    26.0,
                    13.0,
                    base.primary,
                    false,
                    base,
                    move || {
                        let trimmed = note_draft.get_untracked().trim().to_owned();
                        if !trimmed.is_empty() {
                            b_btn_note.send(OfficeUiCommand::AddReviewNote {
                                anchor: anchor_btn.clone(),
                                target_label: label_btn.clone(),
                                text: trimmed,
                            });
                            note_draft.set(String::new());
                        }
                    },
                )),
        );

    let show_proposals = matches!(
        snap.review_filter,
        OfficeReviewFilter::All | OfficeReviewFilter::Proposals
    );
    let show_notes = matches!(
        snap.review_filter,
        OfficeReviewFilter::All | OfficeReviewFilter::Notes
    );

    let mut stream_col = view()
        .w_full()
        .p(px(10.0))
        .flex_col()
        .gap(px(8.0))
        .child(composer);

    let mut rendered_any = false;

    if show_proposals {
        for (idx, proposal) in doc.proposals.iter().enumerate() {
            rendered_any = true;
            stream_col = stream_col.child(render_proposal_card(
                idx + 1,
                snap,
                doc,
                proposal,
                theme,
                Arc::clone(&bridge),
            ));
        }
    }

    if show_notes {
        for (idx, note) in snap.review_notes.iter().enumerate() {
            rendered_any = true;
            stream_col =
                stream_col.child(render_note_card(idx + 1, note, theme, Arc::clone(&bridge)));
        }
    }

    if !rendered_any {
        stream_col = stream_col.child(
            view()
                .w_full()
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(theme.sub_well_bg)
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr(
                        "No review items in this filter",
                        "当前筛选下暂无待办审阅项",
                        "目前篩選下暫無待辦審閱項",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(base.fg_secondary),
                )
                .child(
                    text(locale.tr(
                        "Select any block, cell, or shape to pin a note, or invoke AI from the bottom pod to stage a lossless proposal.",
                        "选中任意段落、单元格或幻灯片元素即可记录批注，也可通过底部 AI 发起无损修改提案。",
                        "選取任意段落、儲存格或投影片元素即可記錄註解，也可透過底部 AI 發起無損修改提案。",
                    ))
                    .text_size(px(11.0))
                    .text_color(base.fg_muted),
                ),
        );
    }

    let mut body_panel = view().w_full().h_full().flex_col().bg(theme.island_bg);

    if !snap.compact_mode {
        body_panel = body_panel.child(
            view()
                .w_full()
                .h(px(34.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(base.divider_border)
                .child(
                    text(locale.tr("Review stream", "审阅流", "審閱流"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_secondary),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    base.fg_muted,
                    false,
                    base,
                    move || b_close.send(OfficeUiCommand::ToggleReviewDrawer),
                )),
        );
    }

    body_panel = body_panel
        .child(
            view()
                .w_full()
                .px(px(10.0))
                .pt(px(8.0))
                .flex_shrink_0()
                .child(filter_bar),
        )
        .child(scroll().flex_1().w_full().child(stream_col));

    if !snap.review_notes.is_empty() {
        let b_dispatch = bridge;
        let dispatch_label = locale.tr_fmt(
            "Send notes to chat ({n})",
            "派发批注至会话 ({n})",
            "派發註解至對話 ({n})",
            &[("n", notes_count.to_string())],
        );
        body_panel = body_panel.child(
            view()
                .w_full()
                .p(px(10.0))
                .flex_shrink_0()
                .border_t_1()
                .border_color(base.divider_border)
                .child(primary_btn(
                    dispatch_label,
                    Some(icons::sparkles()),
                    snap.busy,
                    28.0,
                    base,
                    move || {
                        b_dispatch.send(OfficeUiCommand::DispatchReviewNotesToChat {
                            summary_instruction: None,
                        });
                    },
                )),
        );
    }

    if snap.compact_mode {
        return body_panel.into_element();
    }

    view()
        .absolute()
        .top(px(FLOATING_EDGE_INSET_PX))
        .right(px(FLOATING_EDGE_INSET_PX))
        .bottom(px(FLOATING_BOTTOM_CLEARANCE_PX - 4.0))
        .w(px(REVIEW_DRAWER_WIDTH_PX))
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .child(body_panel)
        .into_element()
}

pub(crate) fn default_note_anchor(snap: &OfficeUiSnapshot, doc: &OfficeDocumentSnapshot) -> String {
    if let Some(sel) = snap.selection.as_ref() {
        return sel.anchor.clone();
    }
    match doc.engine {
        OfficeEngineFamily::Pptx => format!("slide-{}", snap.active_page_or_slide + 1),
        OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
            let sheet = snap
                .xlsx_viewport
                .as_ref()
                .map(|v| v.sheet_name.clone())
                .unwrap_or_else(|| format!("Sheet{}", snap.active_sheet_index + 1));
            format!("{sheet}!A1")
        }
        _ => "p0".to_owned(),
    }
}

fn render_note_card(
    ordinal: usize,
    note: &OfficeReviewNote,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let anchor = note.anchor.clone();
    let note_id = note.id;
    let b_jump = Arc::clone(&bridge);
    let b_del = bridge;

    view()
        .w_full()
        .p(px(9.0))
        .rounded(px(10.0))
        .bg(base.card_surface)
        .border_1()
        .border_color(base.card_border)
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    button()
                        .on_press(move || {
                            b_jump.send(OfficeUiCommand::SelectOutlineAnchor(anchor.clone()));
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            view()
                                .h(px(16.0))
                                .px(px(5.0))
                                .rounded(px(4.5))
                                .bg(base.warning)
                                .flex_row()
                                .items_center()
                                .flex_shrink_0()
                                .child(
                                    text(format!("#{ordinal}"))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(SharedString::from("monospace"))
                                        .text_color(base.canvas_bg),
                                ),
                        )
                        .child(
                            text(note.target_label.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(base.fg_secondary)
                                .truncate(),
                        ),
                )
                .child(icon_btn(
                    icons::trash(),
                    20.0,
                    11.5,
                    base.fg_muted,
                    false,
                    base,
                    move || b_del.send(OfficeUiCommand::RemoveReviewNote(note_id)),
                )),
        )
        .child(
            text(note.text.clone())
                .text_size(px(12.0))
                .text_color(base.fg),
        )
        .into_element()
}

fn render_proposal_card(
    ordinal: usize,
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    proposal: &OfficeProposalSummary,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let is_selected = snap
        .selected_proposal_id
        .as_ref()
        .is_some_and(|id| id == &proposal.proposal_id)
        || (snap.selected_proposal_id.is_none()
            && proposal.status == OfficeProposalStatus::Pending);

    let (status_label, status_color) = match proposal.status {
        OfficeProposalStatus::Pending => (locale.tr("Pending", "待审阅", "待審閱"), base.warning),
        OfficeProposalStatus::Accepted => (locale.tr("Adopted", "已采纳", "已採納"), base.success),
        OfficeProposalStatus::AcceptedTracked => {
            (locale.tr("Tracked", "已存为修订", "已存為修訂"), base.info)
        }
        OfficeProposalStatus::Rejected => {
            (locale.tr("Returned", "已退回", "已退回"), base.fg_muted)
        }
        OfficeProposalStatus::Stale => (
            locale.tr("Outdated", "版本已过期", "版本已過期"),
            base.danger,
        ),
    };

    let pid_select = proposal.proposal_id.clone();
    let b_select = Arc::clone(&bridge);

    let mut card = view()
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(base.card_surface)
        .border_1()
        .border_color(if is_selected {
            theme.proposal_border
        } else {
            base.card_border
        })
        .flex_col()
        .gap(px(8.0))
        .child(
            button()
                .on_press(move || {
                    b_select.send(OfficeUiCommand::SelectProposal(pid_select.clone()))
                })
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
                            view()
                                .h(px(16.0))
                                .px(px(5.0))
                                .rounded(px(4.5))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .flex_shrink_0()
                                .child(
                                    text(format!("P{ordinal}"))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(SharedString::from("monospace"))
                                        .text_color(base.primary_fg),
                                ),
                        )
                        .child(
                            text(proposal.author.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg)
                                .truncate(),
                        ),
                )
                .child(status_pill(status_label, status_color, true, base)),
        );

    if let Some(note) = proposal.note.as_ref().filter(|n| !n.trim().is_empty()) {
        card = card.child(
            text(note.clone())
                .text_size(px(12.0))
                .text_color(base.fg_secondary),
        );
    }

    let mut facts = Vec::new();
    if let Some(report) = proposal.verify_report.as_ref()
        && report.passed
    {
        facts.push(locale.tr_fmt(
            "Lossless verified ({n} untouched parts)",
            "无损校验通过（{n} 部件字节一致）",
            "無損驗證通過（{n} 組件位元組一致）",
            &[("n", report.untouched_identical_parts.to_string())],
        ));
    }
    if proposal.recalculated_cells > 0 {
        facts.push(locale.tr_fmt(
            "{n} cells recalculated",
            "重算 {n} 个公式单元格",
            "重算 {n} 個公式儲存格",
            &[("n", proposal.recalculated_cells.to_string())],
        ));
    }
    if !facts.is_empty() {
        card = card.child(
            text(facts.join(" · "))
                .text_size(px(11.0))
                .text_color(base.success),
        );
    }

    if let Some(diff) = snap.active_proposal_diff.as_ref()
        && diff.proposal_id == proposal.proposal_id
        && (diff.before_page.is_some() || diff.after_page.is_some())
    {
        let mut visual_row = view().w_full().flex_row().gap(px(6.0));
        if let Some(before) = diff.before_page.as_ref() {
            visual_row = visual_row.child(
                view()
                    .flex_1()
                    .p(px(4.0))
                    .rounded(px(6.0))
                    .bg(theme.stage_well_bg)
                    .border_1()
                    .border_color(base.card_border)
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        text(locale.tr("Before", "修改前", "修改前"))
                            .text_size(px(10.5))
                            .text_color(base.fg_muted),
                    )
                    .child(image(before.image_src.clone()).w_full().h(px(90.0))),
            );
        }
        if let Some(after) = diff.after_page.as_ref() {
            visual_row = visual_row.child(
                view()
                    .flex_1()
                    .p(px(4.0))
                    .rounded(px(6.0))
                    .bg(theme.stage_well_bg)
                    .border_1()
                    .border_color(theme.proposal_border)
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        text(locale.tr("After", "修改后", "修改後"))
                            .text_size(px(10.5))
                            .text_color(base.warning),
                    )
                    .child(image(after.image_src.clone()).w_full().h(px(90.0))),
            );
        }
        card = card.child(visual_row);
    }

    for hunk in proposal.hunks.iter().take(12) {
        let anchor = hunk.anchor.clone();
        let target_title = format_hunk_target_title(&hunk.anchor, snap);
        let b_jump = Arc::clone(&bridge);
        card = card.child(
            button()
                .on_press(move || b_jump.send(OfficeUiCommand::SelectOutlineAnchor(anchor.clone())))
                .w_full()
                .p(px(7.0))
                .rounded(px(7.0))
                .bg(theme.sub_well_bg)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(target_title)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(base.primary)
                        .truncate(),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(theme.diff_removed_bg)
                        .child(
                            text(format!("− {}", hunk.before_excerpt))
                                .text_size(px(11.0))
                                .text_color(theme.diff_removed_fg)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(theme.diff_added_bg)
                        .child(
                            text(format!("+ {}", hunk.after_excerpt))
                                .text_size(px(11.0))
                                .text_color(theme.diff_added_fg)
                                .truncate(),
                        ),
                ),
        );
    }

    if proposal.status == OfficeProposalStatus::Pending {
        let pid_accept = proposal.proposal_id.clone();
        let pid_tracked = proposal.proposal_id.clone();
        let pid_reject = proposal.proposal_id.clone();
        let b_accept = Arc::clone(&bridge);
        let b_tracked = Arc::clone(&bridge);
        let b_reject = bridge;

        let mut action_row = view()
            .w_full()
            .pt(px(2.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(primary_btn(
                locale.tr("Adopt", "采纳", "採納"),
                Some(icons::check()),
                snap.busy,
                26.0,
                base,
                move || {
                    b_accept.send(OfficeUiCommand::DecideProposal {
                        proposal_id: pid_accept.clone(),
                        decision: OfficeProposalDecision::Accept,
                    });
                },
            ));

        if doc.engine == OfficeEngineFamily::Docx {
            action_row = action_row.child(secondary_btn(
                locale.tr("Keep tracked", "存为修订", "存為修訂"),
                None,
                snap.busy,
                false,
                26.0,
                base,
                move || {
                    b_tracked.send(OfficeUiCommand::DecideProposal {
                        proposal_id: pid_tracked.clone(),
                        decision: OfficeProposalDecision::AcceptTracked,
                    });
                },
            ));
        }

        action_row = action_row.child(danger_btn(
            locale.tr("Return", "退回", "退回"),
            Some(icons::x_mark()),
            false,
            snap.busy,
            26.0,
            base,
            move || {
                b_reject.send(OfficeUiCommand::DecideProposal {
                    proposal_id: pid_reject.clone(),
                    decision: OfficeProposalDecision::Reject,
                });
            },
        ));

        card = card.child(action_row);
    }

    card.into_element()
}

fn format_hunk_target_title(anchor: &str, snap: &OfficeUiSnapshot) -> String {
    if let Some((sheet, coord)) = anchor.split_once('!') {
        return format!("{sheet} · {coord}");
    }
    if let Some(outline) = snap.outline.as_ref()
        && let Some(item) = outline.items.iter().find(|it| it.anchor == anchor)
    {
        return clean_human_label(&item.label, anchor, snap.locale);
    }
    if let Some(rest) = anchor.strip_prefix("slide-") {
        let slide_s = rest.split('/').next().unwrap_or(rest);
        if let Ok(n) = slide_s.parse::<usize>() {
            return snap.locale.tr_fmt(
                "Slide {n}",
                "第 {n} 页幻灯片",
                "第 {n} 頁投影片",
                &[("n", format!("{n:02}"))],
            );
        }
    }
    clean_human_label(anchor, anchor, snap.locale)
}
