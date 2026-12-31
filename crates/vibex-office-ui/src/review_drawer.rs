//! Right Agent/Bot Proposal Review Drawer (`review_drawer.rs`).
//!
//! Displays attributed proposals, lossless OPC `OfficeVerifyReport` checks,
//! recalculation impact counts, textual hunks, cropped Before/After visual diff
//! renders, and 1-click undoable decisions (`Accept`, `Keep as tracked changes`
//! for DOCX, `Reject`).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeEngineFamily, OfficeProposalDecision, OfficeProposalStatus,
    OfficeProposalSummary,
};
use vibex_nsh_ui::{danger_btn, icon_btn, icons, primary_btn, secondary_btn, status_pill};

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    theme::{OfficeTheme, REVIEW_DRAWER_WIDTH_PX},
};

pub fn render_review_drawer(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let b_close = Arc::clone(&bridge);

    let header = view()
        .w_full()
        .h(px(34.0))
        .px(px(12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(base.divider_border)
        .child(
            text(locale.tr("Review proposals", "审阅提案", "審閱提案"))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(base.fg),
        )
        .child(icon_btn(
            icons::x_mark(),
            24.0,
            13.0,
            base.fg_muted,
            false,
            base,
            move || b_close.send(OfficeUiCommand::ToggleReviewDrawer),
        ));

    let mut cards = view().w_full().p(px(10.0)).flex_col().gap(px(10.0));
    for proposal in &doc.proposals {
        cards = cards.child(render_proposal_card(
            snap,
            doc,
            proposal,
            theme,
            Arc::clone(&bridge),
        ));
    }

    let width = if snap.compact_mode {
        360.0
    } else {
        REVIEW_DRAWER_WIDTH_PX
    };

    view()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .bg(base.sidebar_bg)
        .border_l_1()
        .border_color(base.divider_border)
        .child(header)
        .child(scroll().flex_1().w_full().child(cards))
        .into_element()
}

fn render_proposal_card(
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
        OfficeProposalStatus::Accepted => (locale.tr("Accepted", "已接受", "已接受"), base.success),
        OfficeProposalStatus::AcceptedTracked => (
            locale.tr("Tracked changes", "已存为修订", "已存為修訂"),
            base.info,
        ),
        OfficeProposalStatus::Rejected => {
            (locale.tr("Rejected", "已拒绝", "已拒絕"), base.fg_muted)
        }
        OfficeProposalStatus::Stale => (
            locale.tr("Stale version", "版本已过期", "版本已過期"),
            base.danger,
        ),
    };

    let pid_select = proposal.proposal_id.clone();
    let b_select = Arc::clone(&bridge);

    let mut card = view()
        .w_full()
        .p(px(10.0))
        .rounded(px(9.0))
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
                .gap(px(8.0))
                .child(
                    text(proposal.author.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg)
                        .truncate(),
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

    // Verification & recalculation metadata strip.
    let mut facts = Vec::new();
    if let Some(report) = proposal.verify_report.as_ref()
        && report.passed
    {
        facts.push(locale.tr_fmt(
            "Lossless verified ({n} untouched parts)",
            "无损校验通过（{n} 个未触碰部件字节一致）",
            "無損驗證通過（{n} 個未觸碰組件位元組一致）",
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

    // Before / After cropped visual diff previews when available for this proposal.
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
                    .child(image(before.image_src.clone()).w_full().h(px(96.0))),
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
                    .child(image(after.image_src.clone()).w_full().h(px(96.0))),
            );
        }
        card = card.child(visual_row);
    }

    // Textual hunks.
    for hunk in proposal.hunks.iter().take(12) {
        let anchor = hunk.anchor.clone();
        let b_jump = Arc::clone(&bridge);
        card = card.child(
            button()
                .on_press(move || b_jump.send(OfficeUiCommand::SelectOutlineAnchor(anchor.clone())))
                .w_full()
                .p(px(7.0))
                .rounded(px(6.0))
                .bg(base.tile_surface)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(format!("#{}", hunk.anchor))
                        .text_size(px(10.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary),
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

    // Decision buttons for Pending proposals.
    if proposal.status == OfficeProposalStatus::Pending {
        let pid_accept = proposal.proposal_id.clone();
        let pid_tracked = proposal.proposal_id.clone();
        let pid_reject = proposal.proposal_id.clone();
        let b_accept = Arc::clone(&bridge);
        let b_tracked = Arc::clone(&bridge);
        let b_reject = bridge;

        let mut action_row = view()
            .w_full()
            .pt(px(4.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(primary_btn(
                locale.tr("Accept", "接受修改", "接受修改"),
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
                locale.tr("Keep as tracked changes", "存为修订", "存為修訂"),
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
            locale.tr("Reject", "拒绝", "拒絕"),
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
