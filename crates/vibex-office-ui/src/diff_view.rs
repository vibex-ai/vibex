//! Two-mode Semantic & Visual Office Git Diff surface (`diff_view.rs`).
//!
//! Renders `OfficeGitDiffSummary` (changed paragraphs/tables/anchors, modified
//! cell formulas & recalculated deltas, affected slides, untouched identical OPC
//! parts) alongside an optional side-by-side page/slide `Visual compare` view.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::OfficeGitDiffSummary;
use vibex_nsh_ui::{empty_state, ghost_btn, icons, muted_pill, status_pill};

use crate::{
    bridge::{OfficeBridge, OfficeGitDiffTab, OfficeUiCommand, OfficeUiSnapshot},
    theme::OfficeTheme,
};

pub fn render_git_diff_stage(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let Some(diff) = snap.git_diff.as_ref() else {
        return view()
            .w_full()
            .h_full()
            .p(px(24.0))
            .bg(base.canvas_bg)
            .child(empty_state(
                icons::git_branch(),
                locale.tr(
                    "Computing semantic Office diff",
                    "正在计算办公文档语义差异",
                    "正在計算辦公文件語意差異",
                ),
                None,
                None,
                base,
            ))
            .into_element();
    };

    let b_sem = Arc::clone(&bridge);
    let b_vis = Arc::clone(&bridge);
    let has_visual = !snap.rendered_pages.is_empty() || !snap.git_base_pages.is_empty();

    let sub_header = view()
        .w_full()
        .h(px(34.0))
        .px(px(12.0))
        .flex_shrink_0()
        .bg(base.card_surface)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(ghost_btn(
                    locale.tr("Semantic changes", "语义变更", "語意變更"),
                    Some(icons::git_branch()),
                    snap.git_diff_tab == OfficeGitDiffTab::Semantic,
                    false,
                    26.0,
                    base,
                    move || b_sem.send(OfficeUiCommand::SetGitDiffTab(OfficeGitDiffTab::Semantic)),
                ))
                .child(ghost_btn(
                    locale.tr("Visual compare", "视觉对比", "視覺對比"),
                    Some(icons::eye()),
                    snap.git_diff_tab == OfficeGitDiffTab::Visual,
                    !has_visual,
                    26.0,
                    base,
                    move || b_vis.send(OfficeUiCommand::SetGitDiffTab(OfficeGitDiffTab::Visual)),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    locale.tr_fmt(
                        "{n} modified parts",
                        "{n} 个变更部件",
                        "{n} 個變更組件",
                        &[("n", diff.modified_parts.len().to_string())],
                    ),
                    base.info,
                    true,
                    base,
                ))
                .child(muted_pill(
                    locale.tr_fmt(
                        "{n} untouched OPC parts identical",
                        "{n} 个未触碰部件字节一致",
                        "{n} 個未觸碰組件位元組一致",
                        &[("n", diff.untouched_identical_parts.to_string())],
                    ),
                    false,
                    base,
                )),
        );

    let body = match snap.git_diff_tab {
        OfficeGitDiffTab::Semantic => render_semantic_diff_body(snap, diff, theme),
        OfficeGitDiffTab::Visual => render_visual_compare_body(snap, theme),
    };

    view()
        .w_full()
        .h_full()
        .flex_col()
        .bg(base.canvas_bg)
        .child(sub_header)
        .child(scroll().flex_1().w_full().child(body))
        .into_element()
}

fn render_semantic_diff_body(
    snap: &OfficeUiSnapshot,
    diff: &OfficeGitDiffSummary,
    theme: OfficeTheme,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    if diff.changed_anchors.is_empty()
        && diff.recalculated_deltas.is_empty()
        && diff.affected_slides.is_empty()
        && diff.modified_parts.is_empty()
    {
        return view()
            .w_full()
            .p(px(24.0))
            .child(empty_state(
                icons::check_circle(),
                locale.tr(
                    "No semantic document differences against Git HEAD",
                    "与 Git HEAD 相比无文档语义差异",
                    "與 Git HEAD 相比無文件語意差異",
                ),
                None,
                None,
                base,
            ))
            .into_element();
    }

    let mut col = view().w_full().p(px(16.0)).flex_col().gap(px(14.0));

    if !diff.affected_slides.is_empty() {
        let slides = diff
            .affected_slides
            .iter()
            .map(|s| format!("#{}", s + 1))
            .collect::<Vec<_>>()
            .join(", ");
        col = col.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(base.card_surface)
                .border_1()
                .border_color(base.card_border)
                .child(
                    text(locale.tr_fmt(
                        "Affected slides: {slides}",
                        "变更幻灯片：{slides}",
                        "變更投影片：{slides}",
                        &[("slides", slides)],
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(base.fg),
                ),
        );
    }

    if !diff.changed_anchors.is_empty() {
        col = col.child(render_hunk_section(
            locale.tr(
                "Authored content & formula changes",
                "正文、单元格与公式变更",
                "內文、儲存格與公式變更",
            ),
            &diff.changed_anchors,
            theme,
        ));
    }

    if !diff.recalculated_deltas.is_empty() {
        col = col.child(render_hunk_section(
            locale.tr(
                "Recalculated dependent cell deltas",
                "公式重算联动结果变更",
                "公式重算連動結果變更",
            ),
            &diff.recalculated_deltas,
            theme,
        ));
    }

    if !diff.modified_parts.is_empty() {
        col = col.child(
            view()
                .w_full()
                .p(px(12.0))
                .rounded(px(9.0))
                .bg(base.card_surface)
                .border_1()
                .border_color(base.card_border)
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "Modified OPC archive parts",
                        "变更的 OPC 包内部件",
                        "變更的 OPC 封裝組件",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg_secondary),
                )
                .child(
                    text(diff.modified_parts.join("  ·  "))
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_muted),
                ),
        );
    }

    col.into_element()
}

fn render_hunk_section(
    heading: &str,
    hunks: &[vibex_core::OfficeProposalChangeHunk],
    theme: OfficeTheme,
) -> AnyElement {
    let base = theme.base;
    let mut section = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(9.0))
        .bg(base.card_surface)
        .border_1()
        .border_color(base.card_border)
        .flex_col()
        .gap(px(8.0))
        .child(
            text(heading.to_owned())
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(base.fg),
        );

    for hunk in hunks {
        section = section.child(
            view()
                .w_full()
                .p(px(8.0))
                .rounded(px(7.0))
                .bg(base.tile_surface)
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(format!("#{}", hunk.anchor))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(theme.diff_removed_bg)
                        .child(
                            text(format!("− {}", hunk.before_excerpt))
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.diff_removed_fg),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(theme.diff_added_bg)
                        .child(
                            text(format!("+ {}", hunk.after_excerpt))
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.diff_added_fg),
                        ),
                ),
        );
    }

    section.into_element()
}

fn render_visual_compare_body(snap: &OfficeUiSnapshot, theme: OfficeTheme) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let max_len = snap.git_base_pages.len().max(snap.rendered_pages.len());

    let mut stack = view()
        .w_full()
        .p(px(16.0))
        .flex_col()
        .gap(px(16.0))
        .bg(theme.stage_well_bg);

    for idx in 0..max_len {
        let before = snap.git_base_pages.get(idx);
        let after = snap.rendered_pages.get(idx);
        let mut pair = view().w_full().flex_row().gap(px(12.0));

        pair = pair.child(
            view()
                .flex_1()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(base.card_surface)
                .border_1()
                .border_color(base.card_border)
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(format!("HEAD · #{}", idx + 1))
                        .text_size(px(11.0))
                        .text_color(base.fg_muted),
                )
                .child(if let Some(p) = before {
                    image(p.image_src.clone()).w_full().into_element()
                } else {
                    text(locale.tr("Added in working tree", "工作区新增", "工作區新增"))
                        .text_size(px(11.5))
                        .text_color(base.fg_muted)
                        .into_element()
                }),
        );

        pair = pair.child(
            view()
                .flex_1()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(base.card_surface)
                .border_1()
                .border_color(base.primary)
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(format!(
                        "{} · #{}",
                        locale.tr("Working tree", "工作区", "工作區"),
                        idx + 1
                    ))
                    .text_size(px(11.0))
                    .text_color(base.primary),
                )
                .child(if let Some(p) = after {
                    image(p.image_src.clone()).w_full().into_element()
                } else {
                    text(locale.tr("Removed in working tree", "工作区已移除", "工作區已移除"))
                        .text_size(px(11.5))
                        .text_color(base.danger)
                        .into_element()
                }),
        );

        stack = stack.child(pair);
    }

    stack.into_element()
}
