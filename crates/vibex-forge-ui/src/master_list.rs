//! High-density, calm master list pane for the NSH Repo Hub.
//!
//! Features:
//! - Single unified search input with inline clear icon (Enter submits)
//! - Compact single-line state segmented control + quick filter toggle
//! - Borderless selectable rows with fixed metadata spines and max 1 subtle status signal
//! - Selectable rows across all 5 tabs (PRs, Issues, CI Runs, Releases, Projects)

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{ChangeRequestState, CheckRollupState};
use vibex_ui::{RepoHubTab, compute_pr_stacks};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot, PrQuickFilter},
    controls::{
        check_state_color, check_state_icon, format_duration_ms, format_relative_time, ghost_btn,
        icon_btn, issue_state_icon, label_chip, pr_state_color, pr_state_icon,
        user_avatar_for_repo,
    },
    icons,
    theme::{ForgeTheme, with_alpha},
};

type PendingStateFilterSlide = (u8, String, f32, f32, std::time::Instant);
type SegmentRects = std::rc::Rc<std::cell::RefCell<Vec<Option<(f32, f32)>>>>;

const STATE_FILTER_SLIDE_WINDOW: std::time::Duration = std::time::Duration::from_millis(500);

thread_local! {
    static LAST_STATE_FILTER_SLIDE: std::cell::RefCell<Option<PendingStateFilterSlide>> =
        const { std::cell::RefCell::new(None) };
}

fn record_state_filter_slide(tab_tag: u8, to_state: &str, delta_x: f32, scale_x: f32) {
    LAST_STATE_FILTER_SLIDE.with(|slot| {
        *slot.borrow_mut() = Some((
            tab_tag,
            to_state.to_string(),
            delta_x,
            scale_x,
            std::time::Instant::now(),
        ));
    });
}

fn take_state_filter_slide(tab_tag: u8, state_filter: &str) -> Option<(f32, f32)> {
    LAST_STATE_FILTER_SLIDE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let (recorded_tab, to_state, delta_x, scale_x, at) = guard.as_ref()?;
        if at.elapsed() > STATE_FILTER_SLIDE_WINDOW {
            *guard = None;
            return None;
        }
        if *recorded_tab == tab_tag && to_state == state_filter {
            let delta = (*delta_x, *scale_x);
            *guard = None;
            return Some(delta);
        }
        None
    })
}

pub use crate::bridge::CiStatusFilter;

#[derive(Clone, Copy)]
pub struct CiListFilterSignals {
    pub search_draft: Signal<String>,
}

impl CiListFilterSignals {
    pub fn new() -> Self {
        Self {
            search_draft: signal(String::new()),
        }
    }

    pub fn reset(&self) {
        self.search_draft.set(String::new());
    }
}

impl Default for CiListFilterSignals {
    fn default() -> Self {
        Self::new()
    }
}

pub fn render_master_list(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    search_draft: Signal<String>,
    quick_filter_open: Signal<bool>,
    ci_filters: CiListFilterSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let show_filters = matches!(
        snap.active_tab,
        RepoHubTab::ChangeRequests | RepoHubTab::Issues
    );

    let mut container = view().size_full().flex_col().bg(theme.sidebar_bg);

    if show_filters {
        let has_snap_query = !snap.search_query.trim().is_empty();
        let b_submit = bridge.clone();
        let b_clear = bridge.clone();
        let clear_btn_slot = dynamic(move || {
            let has_query = !search_draft.get().trim().is_empty() || has_snap_query;
            if has_query {
                let b_clear = b_clear.clone();
                icon_btn(
                    icons::x_mark(),
                    20.0,
                    11.5,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || {
                        search_draft.set(String::new());
                        b_clear.send(ForgeHubCommand::ClearSearch);
                    },
                )
                .into_element()
            } else {
                view().size(px(0.0)).into_element()
            }
        });

        let search_bar = view()
            .w_full()
            .h(px(32.0))
            .px(px(9.0))
            .rounded(px(8.0))
            .bg(theme.input_bg)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                svg(icons::search())
                    .size(px(13.5))
                    .text_color(theme.fg_muted),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    input()
                        .w_full()
                        .value(move || search_draft.get())
                        .placeholder(locale.tr(
                            "Search title, author, or #number",
                            "搜索标题、作者或编号",
                            "搜尋標題、作者或編號",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.fg)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| {
                            search_draft.set(v.to_string());
                        })
                        .on_submit(move |v: &str| {
                            b_submit.send(ForgeHubCommand::ApplySearch(v.to_string()));
                        }),
                ),
            )
            .child(clear_btn_slot);

        // Compact state filter pills on a single row
        let states: &[(&str, &str, &str, &str)] = if snap.active_tab == RepoHubTab::ChangeRequests {
            &[
                ("open", "Open", "进行中", "進行中"),
                ("merged", "Merged", "已合并", "已合併"),
                ("closed", "Closed", "已关闭", "已關閉"),
                ("all", "All", "全部", "全部"),
            ]
        } else {
            &[
                ("open", "Open", "进行中", "進行中"),
                ("closed", "Closed", "已关闭", "已關閉"),
                ("all", "All", "全部", "全部"),
            ]
        };

        let active_pos = states
            .iter()
            .position(|(key, _, _, _)| snap.state_filter == *key);
        let tab_tag: u8 = match snap.active_tab {
            RepoHubTab::ChangeRequests => 1,
            RepoHubTab::Issues => 2,
            RepoHubTab::CiRuns => 3,
            RepoHubTab::Releases => 4,
            RepoHubTab::Projects => 5,
            RepoHubTab::Branches => 6,
            RepoHubTab::Automation => 7,
        };
        let entering = take_state_filter_slide(tab_tag, snap.state_filter.as_str());
        let active_ref = element_ref();
        let rects: SegmentRects =
            std::rc::Rc::new(std::cell::RefCell::new(vec![None; states.len()]));

        let mut state_row = view()
            .role(AccessibilityRole::Tablist)
            .relative()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(7.5))
            .bg(theme.pill_track)
            .flex_1()
            .min_w(px(0.0));

        if active_pos.is_some() {
            let mut indicator = view()
                .absolute()
                .top(px(2.0))
                .h(px(23.0))
                .rounded(px(5.5))
                .bg(theme.surface_card)
                .shadow_xs()
                .pointer_events(PointerEvents::None)
                .accessibility_elements_hidden(true)
                .follow(Some(active_ref));

            if let Some((delta_x, scale_x)) = entering
                && !reduce_motion()
            {
                let mut spec = nsh_core::animation::MotionSpec::new(
                    nsh_core::animation::KeyframeTiming::new(280.0),
                )
                .spring(Spring::new(280.0).damping_ratio(0.85))
                .values(
                    nsh_core::animation::MotionChannel::TranslateX,
                    [delta_x, 0.0],
                );
                if (scale_x - 1.0).abs() > 0.005 {
                    spec = spec.values(nsh_core::animation::MotionChannel::ScaleX, [scale_x, 1.0]);
                }
                let slide_motion = motion().entering(spec);
                indicator = indicator.bind_motion(&slide_motion);
            }
            state_row = state_row.child(indicator);
        }

        for (pos, (key, en, zh_cn, zh_tw)) in states.iter().enumerate() {
            let active = snap.state_filter == *key;
            let key_owned = (*key).to_string();
            let b_state = bridge.clone();
            let rects_layout = rects.clone();
            let rects_press = rects.clone();
            let fg = if active { theme.fg } else { theme.fg_muted };
            let mut seg = button()
                .role(AccessibilityRole::Tab)
                .selected(active)
                .on_layout(move |bounds: &Bounds<nsh_core::geometry::Points>| {
                    if let Some(slot) = rects_layout.borrow_mut().get_mut(pos) {
                        *slot = Some((bounds.origin.x.0, bounds.size.width.0));
                    }
                })
                .on_press(move || {
                    if let Some(old_pos) = active_pos
                        && old_pos != pos
                    {
                        let rects = rects_press.borrow();
                        if let (Some(Some((ox, ow))), Some(Some((nx, nw)))) =
                            (rects.get(old_pos), rects.get(pos))
                            && *ow > 0.5
                            && *nw > 0.5
                        {
                            let delta_x = (ox + ow * 0.5) - (nx + nw * 0.5);
                            let scale_x = (ow / nw).clamp(0.25, 4.0);
                            if delta_x.abs() > 0.5 || (scale_x - 1.0).abs() > 0.005 {
                                record_state_filter_slide(tab_tag, &key_owned, delta_x, scale_x);
                            }
                        }
                    }
                    b_state.send(ForgeHubCommand::SelectStateFilter(key_owned.clone()));
                })
                .flex_1()
                .h(px(23.0))
                .px(px(6.0))
                .rounded(px(5.5))
                .items_center()
                .justify_center()
                .bg(rgba(0x00000000))
                .child(
                    text(locale.tr(en, zh_cn, zh_tw))
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(fg)
                        .truncate(),
                );
            if active {
                seg = seg.element_ref(&active_ref);
            } else {
                seg = seg
                    .transition_colors()
                    .duration(120.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover));
            }
            state_row = state_row.child(seg);
        }

        let mut filter_bar = view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(state_row);

        if snap.active_tab == RepoHubTab::ChangeRequests {
            let has_quick = snap.quick_filter.is_some();
            let open_now = quick_filter_open.get();
            filter_bar = filter_bar.child(
                button()
                    .on_press(move || {
                        quick_filter_open.set(!quick_filter_open.get_untracked());
                    })
                    .size(px(27.0))
                    .flex_shrink_0()
                    .rounded(px(7.5))
                    .items_center()
                    .justify_center()
                    .bg(if has_quick || open_now {
                        theme.surface_active
                    } else {
                        rgba(0x00000000).into()
                    })
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        view()
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(
                                svg(icons::sliders())
                                    .size(px(13.5))
                                    .text_color(if has_quick { theme.fg } else { theme.fg_muted }),
                            )
                            .child(if has_quick {
                                view()
                                    .absolute()
                                    .top(px(-2.0))
                                    .right(px(-2.0))
                                    .size(px(5.5))
                                    .rounded_full()
                                    .bg(theme.info)
                                    .into_element()
                            } else {
                                view().into_element()
                            }),
                    ),
            );
        }

        let mut filter_header = view()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .flex_col()
            .gap(px(8.0))
            .border_b(px(1.0))
            .border_color(theme.border_subtle)
            .child(search_bar)
            .child(filter_bar);

        // Expandable compact quick filter drawer only when toggled or active
        if snap.active_tab == RepoHubTab::ChangeRequests
            && (quick_filter_open.get() || snap.quick_filter.is_some())
        {
            let quick_items = [
                (
                    PrQuickFilter::Mine,
                    locale.tr("Mine", "我创建的", "我建立的"),
                ),
                (
                    PrQuickFilter::ReviewRequested,
                    locale.tr("Review", "待我审阅", "待我審閱"),
                ),
                (PrQuickFilter::Draft, locale.tr("Draft", "草稿", "草稿")),
            ];
            let mut qrow = view().flex_row().items_center().gap(px(4.0));
            for (qf, label) in quick_items {
                let active = snap.quick_filter == Some(qf);
                let b_qf = bridge.clone();
                qrow = qrow.child(ghost_btn(label, None, active, false, theme, move || {
                    b_qf.send(ForgeHubCommand::ToggleQuickFilter(qf));
                }));
            }
            filter_header = filter_header.child(qrow);
        }

        container = container.child(filter_header);
    } else if snap.active_tab == RepoHubTab::CiRuns {
        let ci_query = ci_filters.search_draft.get();
        let has_ci_query = !ci_query.trim().is_empty();
        let active_status = snap.ci_status_filter;
        let active_workflow = snap.ci_workflow_filter.clone();

        let search_bar = view()
            .w_full()
            .h(px(32.0))
            .px(px(9.0))
            .rounded(px(8.0))
            .bg(theme.input_bg)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                svg(icons::search())
                    .size(px(13.5))
                    .text_color(theme.fg_muted),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    input()
                        .w_full()
                        .value(ci_query)
                        .placeholder(locale.tr(
                            "Filter workflow, branch, commit, or #run",
                            "筛选工作流、分支、提交或编号",
                            "篩選工作流、分支、提交或編號",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.fg)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| {
                            ci_filters.search_draft.set(v.to_string());
                        }),
                ),
            )
            .child(if has_ci_query {
                icon_btn(
                    icons::x_mark(),
                    20.0,
                    11.5,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || {
                        ci_filters.search_draft.set(String::new());
                    },
                )
                .into_element()
            } else {
                view().into_element()
            });

        let status_items = [
            (CiStatusFilter::All, "All", "全部", "全部"),
            (CiStatusFilter::Failing, "Failed", "失败", "失敗"),
            (CiStatusFilter::Passing, "Passed", "通过", "通過"),
            (CiStatusFilter::Running, "Running", "运行中", "執行中"),
        ];

        let mut status_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(7.5))
            .bg(theme.pill_track);

        for (st, en, zh_cn, zh_tw) in status_items {
            let active = active_status == st;
            let bg = if active {
                theme.surface_card
            } else {
                rgba(0x00000000).into()
            };
            let fg = if active { theme.fg } else { theme.fg_muted };
            let b_status = bridge.clone();
            let mut seg = button()
                .on_press(move || {
                    b_status.send(ForgeHubCommand::SetCiStatusFilter(st));
                })
                .flex_1()
                .h(px(23.0))
                .px(px(6.0))
                .rounded(px(5.5))
                .items_center()
                .justify_center()
                .bg(bg)
                .transition_all()
                .duration(120.0)
                .ease_out()
                .child(
                    text(locale.tr(en, zh_cn, zh_tw))
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(fg)
                        .truncate(),
                );
            if active {
                seg = seg.shadow_xs();
            }
            status_row = status_row.child(seg);
        }

        let mut ci_header = view()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .flex_col()
            .gap(px(8.0))
            .border_b(px(1.0))
            .border_color(theme.border_subtle)
            .child(search_bar)
            .child(status_row);

        // Workflow quick-filter chips derived from loaded runs when multiple workflows exist.
        let mut distinct_workflows: Vec<String> = Vec::new();
        for run in &snap.ci_runs {
            if !run.workflow_name.trim().is_empty()
                && !distinct_workflows.iter().any(|w| w == &run.workflow_name)
            {
                distinct_workflows.push(run.workflow_name.clone());
            }
        }
        if let Some(active_wf) = active_workflow.as_ref()
            && !active_wf.trim().is_empty()
            && !distinct_workflows.iter().any(|w| w == active_wf)
        {
            distinct_workflows.insert(0, active_wf.clone());
        }
        if distinct_workflows.len() > 1 || active_workflow.is_some() {
            let mut wf_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(4.0));
            for wf in distinct_workflows.into_iter().take(6) {
                let active = active_workflow.as_deref() == Some(wf.as_str());
                let wf_toggle = wf.clone();
                let b_wf = bridge.clone();
                wf_row = wf_row.child(
                    button()
                        .on_press(move || {
                            let next = if active {
                                None
                            } else {
                                Some(wf_toggle.clone())
                            };
                            b_wf.send(ForgeHubCommand::SetCiWorkflowFilter(next));
                        })
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .bg(if active {
                            with_alpha(theme.info, if theme.dark { 0.22 } else { 0.14 })
                        } else {
                            theme.surface_subtle
                        })
                        .hover(move |s| {
                            s.bg(if active {
                                with_alpha(theme.info, if theme.dark { 0.28 } else { 0.18 })
                            } else {
                                theme.surface_hover
                            })
                        })
                        .child(
                            text(wf)
                                .text_size(px(11.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    theme.info
                                } else {
                                    theme.fg_secondary
                                })
                                .truncate(),
                        ),
                );
            }
            ci_header = ci_header.child(wf_row);
        }

        if snap.capabilities.ci_runs && !snap.all_projects_scope && snap.repo.is_some() {
            let b_dispatch = bridge.clone();
            let wf_summary = if snap.ci_workflows.is_empty() {
                locale.tr("Actions", "工作流", "工作流").to_string()
            } else {
                locale.tr_fmt(
                    "{count} workflows",
                    "{count} 个工作流",
                    "{count} 個工作流",
                    &[("count", snap.ci_workflows.len().to_string())],
                )
            };
            ci_header = ci_header.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(wf_summary)
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(ghost_btn(
                        locale.tr("Run Workflow", "手动触发", "手動觸發"),
                        Some(icons::play_circle()),
                        false,
                        snap.busy_action,
                        theme,
                        move || b_dispatch.send(ForgeHubCommand::OpenDispatchWorkflowModal),
                    )),
            );
        }

        container = container.child(ci_header);
    } else if snap.active_tab == RepoHubTab::Releases
        && snap.capabilities.releases
        && !snap.all_projects_scope
        && snap.repo.is_some()
    {
        let b_draft = bridge.clone();
        let rel_count = locale.tr_fmt(
            "{count} releases",
            "{count} 个版本",
            "{count} 個版本",
            &[("count", snap.releases.len().to_string())],
        );
        container = container.child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(rel_count)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(ghost_btn(
                    locale.tr("New Draft", "新建草稿", "新建草稿"),
                    Some(icons::plus()),
                    false,
                    snap.busy_action,
                    theme,
                    move || b_draft.send(ForgeHubCommand::OpenCreateReleaseDraftModal),
                )),
        );
    }

    let mut list_col = view().w_full().flex_col().p(px(8.0)).gap(px(2.0));

    if snap.loading && is_active_list_empty(snap) {
        let skeleton_widths: &[(f32, f32)] = &[
            (210.0, 132.0),
            (180.0, 148.0),
            (225.0, 118.0),
            (196.0, 140.0),
            (168.0, 124.0),
            (204.0, 136.0),
        ];
        for (title_w, meta_w) in skeleton_widths {
            list_col = list_col.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .size(px(7.5))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(theme.surface_subtle),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .max_w(px(*title_w))
                                    .h(px(12.5))
                                    .rounded(px(4.0))
                                    .bg(theme.surface_subtle),
                            ),
                    )
                    .child(
                        view().pl(px(15.5)).child(
                            view()
                                .w(px(*meta_w))
                                .h(px(9.5))
                                .rounded(px(4.0))
                                .bg(with_alpha(theme.surface_subtle, 0.72)),
                        ),
                    ),
            );
        }
    } else {
        match snap.active_tab {
            RepoHubTab::ChangeRequests => {
                if snap.prs.is_empty() {
                    list_col = list_col.child(list_empty_note(
                        locale.tr(
                            "No pull requests match the current filter",
                            "当前筛选条件下暂无 Pull Request",
                            "目前篩選條件下暫無 Pull Request",
                        ),
                        theme,
                    ));
                } else {
                    let stacks = compute_pr_stacks(&snap.prs);
                    for pr in &snap.prs {
                        let num = pr.number;
                        let selected = snap.selected_pr_number == Some(num);
                        let state_color = pr_state_color(pr.state, theme);
                        let rel_time = format_relative_time(pr.updated_at_ms, snap.now_ms, locale);
                        let stack_pos = stacks
                            .iter()
                            .find(|s| s.pr_number == pr.number && s.stack_size > 1);
                        let b_sel = bridge.clone();

                        let mut meta_parts =
                            vec![format!("#{num}"), format!("@{}", pr.author_login)];
                        if snap.all_projects_scope {
                            meta_parts.insert(0, pr.repo.name.clone());
                        }
                        if !rel_time.is_empty() {
                            meta_parts.push(rel_time);
                        }

                        // Compact right-hand signals: review verdict + comment count + checks ratio/status
                        let mut right_signals = view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0();

                        match pr.review_decision.as_deref() {
                            Some("APPROVED") => {
                                right_signals = right_signals.child(
                                    svg(icons::check()).size(px(12.0)).text_color(theme.success),
                                );
                            }
                            Some("CHANGES_REQUESTED") => {
                                right_signals = right_signals.child(
                                    svg(icons::alert_circle())
                                        .size(px(12.0))
                                        .text_color(theme.danger),
                                );
                            }
                            _ => {}
                        }

                        if pr.comment_count > 0 {
                            right_signals = right_signals.child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(
                                        svg(icons::message_square())
                                            .size(px(11.0))
                                            .text_color(theme.fg_muted),
                                    )
                                    .child(
                                        text(pr.comment_count.to_string())
                                            .text_size(px(11.0))
                                            .text_color(theme.fg_muted),
                                    ),
                            );
                        }

                        if pr.checks_total > 0 {
                            let chk_color = check_state_color(pr.check_rollup, theme);
                            let chk_icon = check_state_icon(pr.check_rollup);
                            right_signals = right_signals.child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(svg(chk_icon).size(px(11.5)).text_color(chk_color))
                                    .child(
                                        text(format!("{}/{}", pr.checks_passed, pr.checks_total))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(chk_color),
                                    ),
                            );
                        } else if pr.check_rollup == CheckRollupState::Failing {
                            right_signals = right_signals.child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.5))
                                    .child(
                                        svg(icons::x_circle())
                                            .size(px(11.5))
                                            .text_color(theme.danger),
                                    )
                                    .child(
                                        text(locale.tr("CI Failed", "CI 失败", "CI 失敗"))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.danger),
                                    ),
                            );
                        } else if pr.state == ChangeRequestState::Draft {
                            right_signals = right_signals.child(
                                text(locale.tr("Draft", "草稿", "草稿"))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            );
                        } else if let Some(st) = stack_pos {
                            right_signals = right_signals.child(
                                text(format!("{}/{}", st.stack_position, st.stack_size))
                                    .text_size(px(11.0))
                                    .text_color(theme.info),
                            );
                        } else if pr.additions > 0 || pr.deletions > 0 {
                            right_signals = right_signals.child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.5))
                                    .child(
                                        text(format!("+{}", pr.additions))
                                            .text_size(px(11.0))
                                            .text_color(theme.success),
                                    )
                                    .child(
                                        text(format!("-{}", pr.deletions))
                                            .text_size(px(11.0))
                                            .text_color(theme.danger),
                                    ),
                            );
                        }

                        list_col = list_col.child(
                            button()
                                .on_press(move || b_sel.send(ForgeHubCommand::SelectPr(num)))
                                .w_full()
                                .px(px(10.0))
                                .py(px(9.5))
                                .rounded(px(9.0))
                                .flex_col()
                                .gap(px(5.0))
                                .bg(if selected {
                                    theme.surface_active
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .transition_all()
                                .duration(110.0)
                                .ease_out()
                                .hover(move |s| {
                                    s.bg(if selected {
                                        theme.surface_active
                                    } else {
                                        theme.surface_hover
                                    })
                                })
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_start()
                                        .gap(px(8.0))
                                        .child(
                                            svg(pr_state_icon(pr.state))
                                                .mt(px(2.0))
                                                .size(px(14.0))
                                                .flex_shrink_0()
                                                .text_color(state_color),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .max_h(px(36.0))
                                                .overflow_hidden()
                                                .child(
                                                    text(pr.title.clone())
                                                        .text_size(px(13.0))
                                                        .line_height(px(18.0))
                                                        .font_weight(if selected {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::MEDIUM
                                                        })
                                                        .text_color(theme.fg),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .pl(px(22.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(meta_parts.join(" · "))
                                                .flex_1()
                                                .text_size(px(11.5))
                                                .text_color(theme.fg_muted)
                                                .truncate(),
                                        )
                                        .child(right_signals),
                                ),
                        );
                    }
                    if snap.pr_next_cursor.is_some() && !snap.all_projects_scope {
                        list_col = list_col.child(render_load_more(snap, theme, bridge.clone()));
                    }
                }
            }
            RepoHubTab::Issues => {
                if snap.issues.is_empty() {
                    list_col = list_col.child(list_empty_note(
                        locale.tr(
                            "No issues match the current filter",
                            "当前筛选条件下暂无 Issue",
                            "目前篩選條件下暫無 Issue",
                        ),
                        theme,
                    ));
                } else {
                    for issue in &snap.issues {
                        let num = issue.number;
                        let selected = snap.selected_issue_number == Some(num);
                        let is_closed = issue.state.eq_ignore_ascii_case("closed");
                        let state_color = if is_closed {
                            theme.merged
                        } else {
                            theme.success
                        };
                        let rel_time =
                            format_relative_time(issue.updated_at_ms, snap.now_ms, locale);
                        let b_sel = bridge.clone();

                        let mut meta = vec![format!("#{num}"), format!("@{}", issue.author_login)];
                        if snap.all_projects_scope {
                            meta.insert(0, issue.repo.name.clone());
                        }
                        if !rel_time.is_empty() {
                            meta.push(rel_time);
                        }

                        let mut right_signals = view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0();

                        if let Some(lbl) = issue.labels.first() {
                            right_signals = right_signals.child(
                                view()
                                    .max_w(px(92.0))
                                    .overflow_hidden()
                                    .child(label_chip(lbl, theme)),
                            );
                        }
                        if issue.comment_count > 0 {
                            right_signals = right_signals.child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(
                                        svg(icons::message_square())
                                            .size(px(11.0))
                                            .text_color(theme.fg_muted),
                                    )
                                    .child(
                                        text(issue.comment_count.to_string())
                                            .text_size(px(11.0))
                                            .text_color(theme.fg_muted),
                                    ),
                            );
                        }
                        if !issue.assignees.is_empty() {
                            let mut avatars = view().flex_row().items_center().gap(px(2.0));
                            for assignee in issue.assignees.iter().take(2) {
                                avatars = avatars.child(user_avatar_for_repo(
                                    &issue.repo,
                                    assignee,
                                    16.0,
                                    theme,
                                ));
                            }
                            right_signals = right_signals.child(avatars);
                        }

                        list_col = list_col.child(
                            button()
                                .on_press(move || b_sel.send(ForgeHubCommand::SelectIssue(num)))
                                .w_full()
                                .px(px(10.0))
                                .py(px(9.5))
                                .rounded(px(9.0))
                                .flex_col()
                                .gap(px(5.0))
                                .bg(if selected {
                                    theme.surface_active
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .transition_all()
                                .duration(110.0)
                                .ease_out()
                                .hover(move |s| {
                                    s.bg(if selected {
                                        theme.surface_active
                                    } else {
                                        theme.surface_hover
                                    })
                                })
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_start()
                                        .gap(px(8.0))
                                        .child(
                                            svg(issue_state_icon(&issue.state))
                                                .mt(px(2.0))
                                                .size(px(14.0))
                                                .flex_shrink_0()
                                                .text_color(state_color),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .max_h(px(36.0))
                                                .overflow_hidden()
                                                .child(
                                                    text(issue.title.clone())
                                                        .text_size(px(13.0))
                                                        .line_height(px(18.0))
                                                        .font_weight(if selected {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::MEDIUM
                                                        })
                                                        .text_color(theme.fg),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .pl(px(22.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(meta.join(" · "))
                                                .flex_1()
                                                .text_size(px(11.5))
                                                .text_color(theme.fg_muted)
                                                .truncate(),
                                        )
                                        .child(right_signals),
                                ),
                        );
                    }
                    if snap.issue_next_cursor.is_some() && !snap.all_projects_scope {
                        list_col = list_col.child(render_load_more(snap, theme, bridge.clone()));
                    }
                }
            }
            RepoHubTab::CiRuns => {
                if snap.ci_runs.is_empty() {
                    list_col = list_col.child(list_empty_note(
                        locale.tr(
                            "No CI runs recorded",
                            "暂无 CI 运行记录",
                            "暫無 CI 執行紀錄",
                        ),
                        theme,
                    ));
                } else {
                    let status_filter = snap.ci_status_filter;
                    let workflow_filter = snap.ci_workflow_filter.as_deref();
                    let query_lower = ci_filters.search_draft.get().trim().to_ascii_lowercase();
                    let filtered_runs: Vec<_> = snap
                        .ci_runs
                        .iter()
                        .filter(|run| {
                            let status_ok = match status_filter {
                                CiStatusFilter::All => true,
                                CiStatusFilter::Failing => run.status == CheckRollupState::Failing,
                                CiStatusFilter::Passing => run.status == CheckRollupState::Passing,
                                CiStatusFilter::Running => run.status == CheckRollupState::Pending,
                            };
                            if !status_ok {
                                return false;
                            }
                            if let Some(wf) = workflow_filter
                                && run.workflow_name != wf
                            {
                                return false;
                            }
                            if !query_lower.is_empty() {
                                let needle = query_lower.trim_start_matches('#');
                                let id_str = run.run_id.to_string();
                                let matched = run
                                    .display_title
                                    .to_ascii_lowercase()
                                    .contains(&query_lower)
                                    || run
                                        .workflow_name
                                        .to_ascii_lowercase()
                                        .contains(&query_lower)
                                    || run.head_branch.to_ascii_lowercase().contains(&query_lower)
                                    || run.head_sha.to_ascii_lowercase().contains(&query_lower)
                                    || run.event.to_ascii_lowercase().contains(&query_lower)
                                    || id_str.contains(needle);
                                if !matched {
                                    return false;
                                }
                            }
                            true
                        })
                        .collect();

                    if filtered_runs.is_empty() {
                        list_col = list_col.child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(28.0))
                                .flex_col()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    text(locale.tr(
                                        "No workflow runs match the current filter",
                                        "当前筛选条件下暂无 CI 运行记录",
                                        "目前篩選條件下暫無 CI 執行紀錄",
                                    ))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_muted),
                                )
                                .child({
                                    let b_reset = bridge.clone();
                                    ghost_btn(
                                        locale.tr("Reset filters", "重置筛选", "重設篩選"),
                                        None,
                                        false,
                                        false,
                                        theme,
                                        move || {
                                            ci_filters.reset();
                                            b_reset.send(ForgeHubCommand::ResetCiFilters);
                                        },
                                    )
                                }),
                        );
                    }

                    for run in filtered_runs {
                        let rid = run.run_id;
                        let selected = snap.selected_ci_run_id == Some(rid);
                        let state_color = check_state_color(run.status, theme);
                        let rel_time = format_relative_time(run.updated_at_ms, snap.now_ms, locale);
                        let duration = if run.status != CheckRollupState::Pending {
                            format_duration_ms(run.created_at_ms, run.updated_at_ms)
                        } else {
                            None
                        };
                        let right_time = match (duration, rel_time.is_empty()) {
                            (Some(dur), false) => format!("{dur} · {rel_time}"),
                            (Some(dur), true) => dur,
                            (None, _) => rel_time,
                        };
                        let b_sel = bridge.clone();
                        let title = if run.display_title.trim().is_empty() {
                            run.workflow_name.clone()
                        } else {
                            run.display_title.clone()
                        };

                        list_col = list_col.child(
                            button()
                                .on_press(move || b_sel.send(ForgeHubCommand::SelectCiRun(rid)))
                                .w_full()
                                .px(px(10.0))
                                .py(px(9.5))
                                .rounded(px(9.0))
                                .flex_col()
                                .gap(px(4.5))
                                .bg(if selected {
                                    theme.surface_active
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .transition_all()
                                .duration(110.0)
                                .ease_out()
                                .hover(move |s| {
                                    s.bg(if selected {
                                        theme.surface_active
                                    } else {
                                        theme.surface_hover
                                    })
                                })
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_start()
                                        .gap(px(8.0))
                                        .child(
                                            svg(check_state_icon(run.status))
                                                .mt(px(2.0))
                                                .size(px(14.0))
                                                .flex_shrink_0()
                                                .text_color(state_color),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .max_h(px(36.0))
                                                .overflow_hidden()
                                                .child(
                                                    text(title)
                                                        .text_size(px(13.0))
                                                        .line_height(px(18.0))
                                                        .font_weight(if selected {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::MEDIUM
                                                        })
                                                        .text_color(theme.fg),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .pl(px(22.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(format!(
                                                "{} · {}",
                                                run.workflow_name, run.head_branch
                                            ))
                                            .flex_1()
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                        )
                                        .child({
                                            if let Some(mins) =
                                                crate::ci_release::stuck_ci_elapsed_minutes(
                                                    run,
                                                    snap.now_ms,
                                                )
                                            {
                                                text(locale.tr_fmt(
                                                    "Stuck {mins}m",
                                                    "卡死 {mins}m",
                                                    "卡死 {mins}m",
                                                    &[("mins", mins.to_string())],
                                                ))
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.warning)
                                            } else {
                                                text(right_time)
                                                    .flex_shrink_0()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.fg_muted)
                                            }
                                        }),
                                ),
                        );
                    }
                }
            }
            RepoHubTab::Releases => {
                if snap.releases.is_empty() {
                    list_col = list_col.child(list_empty_note(
                        locale.tr(
                            "No releases published yet",
                            "暂无已发布版本",
                            "暫無已發佈版本",
                        ),
                        theme,
                    ));
                } else {
                    for rel in &snap.releases {
                        let tag = rel.tag_name.clone();
                        let selected = snap.selected_release_tag.as_deref() == Some(tag.as_str());
                        let b_sel = bridge.clone();
                        let rel_time = rel
                            .published_at_ms
                            .map(|ts| format_relative_time(ts, snap.now_ms, locale))
                            .unwrap_or_default();

                        let badge: AnyElement = if rel.is_latest {
                            view()
                                .px(px(6.0))
                                .h(px(18.0))
                                .rounded_full()
                                .bg(with_alpha(
                                    theme.success,
                                    if theme.dark { 0.16 } else { 0.12 },
                                ))
                                .items_center()
                                .justify_center()
                                .child(
                                    text(locale.tr("Latest", "最新", "最新"))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.success),
                                )
                                .into_element()
                        } else if rel.is_prerelease {
                            text(locale.tr("Pre-release", "预发布", "預發佈"))
                                .text_size(px(11.0))
                                .text_color(theme.warning)
                                .into_element()
                        } else if rel.is_draft {
                            text(locale.tr("Draft", "草稿", "草稿"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .into_element()
                        } else {
                            view().into_element()
                        };

                        list_col = list_col.child(
                            button()
                                .on_press(move || {
                                    b_sel.send(ForgeHubCommand::SelectRelease(tag.clone()));
                                })
                                .w_full()
                                .px(px(10.0))
                                .py(px(9.5))
                                .rounded(px(9.0))
                                .flex_col()
                                .gap(px(4.0))
                                .bg(if selected {
                                    theme.surface_active
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .transition_all()
                                .duration(110.0)
                                .ease_out()
                                .hover(move |s| {
                                    s.bg(if selected {
                                        theme.surface_active
                                    } else {
                                        theme.surface_hover
                                    })
                                })
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(rel.tag_name.clone())
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(badge),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(if rel.name.trim().is_empty() {
                                                rel.tag_name.clone()
                                            } else {
                                                rel.name.clone()
                                            })
                                            .flex_1()
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                        )
                                        .child(
                                            text(rel_time)
                                                .text_size(px(11.0))
                                                .text_color(theme.fg_muted),
                                        ),
                                ),
                        );
                    }
                }
            }
            RepoHubTab::Projects => {
                if snap.project_boards.is_empty() {
                    let msg = if snap
                        .error_message
                        .as_deref()
                        .is_some_and(crate::ci_release::is_missing_project_scope_error)
                    {
                        locale.tr(
                            "Grant read:project scope to load boards",
                            "需要 read:project 权限以加载看板",
                            "需要 read:project 權限以載入看板",
                        )
                    } else {
                        locale.tr(
                            "No linked Projects V2 boards",
                            "暂无关联的 Projects V2 看板",
                            "暫無關聯的 Projects V2 看板",
                        )
                    };
                    list_col = list_col.child(list_empty_note(msg, theme));
                } else {
                    for board in &snap.project_boards {
                        let board_id = board.id.clone();
                        let selected = snap.selected_board_id.as_deref() == Some(board.id.as_str());
                        let item_count: usize = board.columns.iter().map(|c| c.items.len()).sum();
                        let b_sel = bridge.clone();
                        let subtitle = locale.tr_fmt(
                            "#{num} · {cols} columns · {items} items",
                            "#{num} · {cols} 列 · {items} 项",
                            "#{num} · {cols} 欄 · {items} 項",
                            &[
                                ("num", board.number.to_string()),
                                ("cols", board.columns.len().to_string()),
                                ("items", item_count.to_string()),
                            ],
                        );

                        list_col = list_col.child(
                            button()
                                .on_press(move || {
                                    b_sel.send(ForgeHubCommand::SelectProjectBoard(
                                        board_id.clone(),
                                    ));
                                })
                                .w_full()
                                .px(px(10.0))
                                .py(px(9.5))
                                .rounded(px(9.0))
                                .flex_col()
                                .gap(px(4.0))
                                .bg(if selected {
                                    theme.surface_active
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .transition_all()
                                .duration(110.0)
                                .ease_out()
                                .hover(move |s| {
                                    s.bg(if selected {
                                        theme.surface_active
                                    } else {
                                        theme.surface_hover
                                    })
                                })
                                .child(
                                    text(board.title.clone())
                                        .text_size(px(13.0))
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(subtitle)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        );
                    }
                }
            }
            RepoHubTab::Branches | RepoHubTab::Automation => {}
        }
    }

    container.child(scroll().flex_1().min_h(px(0.0)).w_full().child(list_col))
}

fn is_active_list_empty(snap: &ForgeHubSnapshot) -> bool {
    match snap.active_tab {
        RepoHubTab::ChangeRequests => snap.prs.is_empty(),
        RepoHubTab::Issues => snap.issues.is_empty(),
        RepoHubTab::CiRuns => snap.ci_runs.is_empty(),
        RepoHubTab::Releases => snap.releases.is_empty(),
        RepoHubTab::Projects => snap.project_boards.is_empty(),
        RepoHubTab::Branches => snap.git_history.is_empty(),
        RepoHubTab::Automation => snap.steward_runs.is_empty(),
    }
}

fn list_empty_note(message: &'static str, theme: ForgeTheme) -> impl IntoElement {
    view()
        .w_full()
        .py(px(28.0))
        .px(px(16.0))
        .items_center()
        .justify_center()
        .child(text(message).text_size(px(12.5)).text_color(theme.fg_muted))
}

fn render_load_more(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    view().w_full().pt(px(6.0)).items_center().child(ghost_btn(
        locale.tr("Load More", "加载更多", "載入更多"),
        None,
        false,
        snap.loading_more,
        theme,
        move || bridge.send(ForgeHubCommand::LoadMore),
    ))
}
