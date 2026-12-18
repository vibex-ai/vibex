//! Clean 52px top workspace chrome for the NSH Repo Hub.
//!
//! Structure:
//! - Left: Scope & Repo switcher button (opens Scope + Account popover)
//! - Center: Segmented tab strip (`visible_repo_hub_tabs(&capabilities)`)
//! - Right: Single quiet `+ New` menu button + icon-only Refresh button

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_ui::visible_repo_hub_tabs;

use crate::{
    bridge::{CreateComposerMode, ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot},
    controls::{forge_tone_color, menu_row, secondary_btn, spinning_icon_btn, tab_icon, tab_label},
    icons,
    theme::{ForgeTheme, with_alpha},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HeaderPopover {
    None,
    Scope,
    Create,
}

pub fn render_header(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    header_popover: Signal<HeaderPopover>,
) -> impl IntoElement {
    let locale = snap.locale;
    let repo_label = snap
        .repo
        .as_ref()
        .map(|r| format!("{}/{}", r.owner, r.name))
        .unwrap_or_else(|| {
            locale
                .tr("No Remote Repo", "未检测到远程仓库", "未偵測到遠端倉庫")
                .to_string()
        });
    let scope_label = if snap.all_projects_scope {
        locale
            .tr("All Projects", "全部项目", "全部專案")
            .to_string()
    } else {
        repo_label
    };

    let tabs = visible_repo_hub_tabs(&snap.capabilities);
    let mut tab_strip = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme.pill_track);

    for desc in tabs {
        let tab = desc.tab;
        let active = snap.active_tab == tab;
        let b_tab = bridge.clone();
        let bg = if active {
            theme.surface_card
        } else {
            rgba(0x00000000).into()
        };
        let fg = if active { theme.fg } else { theme.fg_muted };
        let hover = if active {
            theme.surface_card
        } else {
            theme.surface_hover
        };

        let steward_attention = snap.steward_pending_offers.len()
            + snap
                .steward_workflows
                .iter()
                .filter(|wf| wf.stage == vibex_core::StewardWorkflowStage::Escalated)
                .count();
        let badge_count = match tab {
            vibex_ui::RepoHubTab::ChangeRequests => snap.open_pr_count,
            vibex_ui::RepoHubTab::Issues => snap.open_issue_count,
            vibex_ui::RepoHubTab::Automation if steward_attention > 0 => Some(steward_attention),
            _ => None,
        };

        let mut item = button()
            .on_press(move || {
                header_popover.set(HeaderPopover::None);
                b_tab.send(ForgeHubCommand::SelectTab(tab));
            })
            .flex_row()
            .items_center()
            .gap(px(5.5))
            .h(px(28.0))
            .px(px(10.5))
            .rounded(px(7.5))
            .bg(bg)
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(svg(tab_icon(tab)).size(px(13.5)).text_color(fg))
            .child(
                text(tab_label(tab, locale))
                    .text_size(px(12.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .truncate(),
            );

        if let Some(count) = badge_count.filter(|c| *c > 0) {
            item = item.child(
                view()
                    .min_w(px(18.0))
                    .px(px(5.0))
                    .h(px(16.0))
                    .rounded_full()
                    .bg(if active {
                        theme.surface_active
                    } else {
                        theme.surface_subtle
                    })
                    .items_center()
                    .justify_center()
                    .child(
                        text(count.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if active { theme.fg } else { theme.fg_muted }),
                    ),
            );
        }

        if active {
            item = item.shadow_xs();
        }
        tab_strip = tab_strip.child(item);
    }

    let can_create = !snap.all_projects_scope && snap.repo.is_some();
    let scope_open = header_popover.get() == HeaderPopover::Scope;
    let b_refresh = bridge.clone();
    let list_busy = snap.loading || snap.refreshing;
    let any_syncing = list_busy
        || snap.detail_loading
        || snap.detail_refreshing
        || snap.diff_loading
        || snap.jobs_loading
        || snap.release_detail_loading
        || snap.log_loading
        || snap.steward_loading;

    let steward_capsule: AnyElement = if can_create {
        render_steward_header_capsule(snap, theme, bridge.clone(), header_popover)
    } else {
        view().into_element()
    };

    view()
        .relative()
        .w_full()
        .h(px(52.0))
        .flex_shrink_0()
        .px(px(16.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .bg(theme.canvas_bg)
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        // Left: Repo / Scope selector (flex_1 so center tab strip stays pinned)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_start()
                .gap(px(8.0))
                .child(
                    button()
                        .on_press(move || {
                            let next = if header_popover.get_untracked() == HeaderPopover::Scope {
                                HeaderPopover::None
                            } else {
                                HeaderPopover::Scope
                            };
                            header_popover.set(next);
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .h(px(32.0))
                        .px(px(10.0))
                        .max_w(px(260.0))
                        .rounded(px(8.0))
                        .bg(if scope_open {
                            theme.surface_active
                        } else {
                            theme.surface_subtle
                        })
                        .transition_all()
                        .duration(120.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            svg(if snap.all_projects_scope {
                                icons::layers()
                            } else {
                                icons::git_branch()
                            })
                            .size(px(14.0))
                            .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(scope_label)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            svg(icons::chevron_down())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        // Center: Segmented Tab Bar (pinned at horizontal center)
        .child(tab_strip)
        // Right: Steward capsule + "+ New" menu + fixed-slot Refresh button
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(steward_capsule)
                .child(if can_create {
                    secondary_btn(
                        locale.tr("New", "新建", "新建"),
                        Some(icons::plus()),
                        snap.busy_action,
                        theme,
                        move || {
                            let next = if header_popover.get_untracked() == HeaderPopover::Create {
                                HeaderPopover::None
                            } else {
                                HeaderPopover::Create
                            };
                            header_popover.set(next);
                        },
                    )
                    .into_element()
                } else {
                    view().into_element()
                })
                .child(spinning_icon_btn(
                    icons::refresh(),
                    30.0,
                    14.0,
                    if any_syncing {
                        theme.fg_muted
                    } else {
                        theme.fg_secondary
                    },
                    any_syncing,
                    list_busy,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_refresh.send(ForgeHubCommand::Refresh);
                    },
                )),
        )
}

fn render_steward_header_capsule(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    header_popover: Signal<HeaderPopover>,
) -> AnyElement {
    let locale = snap.locale;
    let bot_name = snap.steward_binding.as_ref().and_then(|binding| {
        snap.steward_bots
            .iter()
            .find(|b| b.id == binding.bot_id)
            .map(|b| b.name.as_str())
    });
    let summary = vibex_ui::project_steward_status(
        snap.steward_binding.as_ref(),
        bot_name,
        &snap.steward_runs,
        snap.now_ms,
        locale.shared(),
    );

    if !summary.bound {
        let b_open = bridge.clone();
        return button()
            .on_press(move || {
                header_popover.set(HeaderPopover::None);
                b_open.send(ForgeHubCommand::SelectTab(vibex_ui::RepoHubTab::Automation));
            })
            .flex_row()
            .items_center()
            .gap(px(5.5))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .flex_shrink_0()
            .bg(theme.surface_subtle)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .transition_all()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(svg(icons::bot()).size(px(13.5)).text_color(theme.fg_muted))
            .child(
                text(locale.tr("Assign Steward", "指派管家", "指派管家"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary)
                    .truncate(),
            )
            .into_element();
    }

    let health = vibex_ui::project_steward_health(
        &summary,
        snap.steward_binding.as_ref(),
        &snap.steward_workflows,
        &snap.steward_runs,
        snap.steward_active_worker_count,
        snap.steward_pending_offers.len(),
        snap.steward_quota_resume_at_ms,
        snap.now_ms,
        locale.shared(),
    );

    let tone_color = forge_tone_color(health.effective_tone, theme);
    let enabled = summary.enabled;
    let b_open = bridge.clone();
    let b_toggle = bridge;
    let hover = theme.surface_hover;
    let pause_bg = with_alpha(tone_color, if theme.dark { 0.16 } else { 0.11 });

    let mut summary_btn = button()
        .on_press(move || {
            header_popover.set(HeaderPopover::None);
            b_open.send(ForgeHubCommand::SelectTab(vibex_ui::RepoHubTab::Automation));
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h_full()
        .px(px(9.0))
        .max_w(px(268.0))
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            view()
                .size(px(7.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(tone_color),
        )
        .child(
            text(summary.bot_name.unwrap_or_default())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(
            text(summary.capsule_metric)
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if health.pending_approval_count > 0 {
        summary_btn = summary_btn.child(
            view()
                .min_w(px(18.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .bg(with_alpha(
                    theme.warning,
                    if theme.dark { 0.22 } else { 0.14 },
                ))
                .child(
                    text(health.pending_approval_count.to_string())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.warning),
                ),
        );
    }

    view()
        .flex_row()
        .items_center()
        .h(px(30.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border)
        .overflow_hidden()
        .child(summary_btn)
        .child(view().w(px(1.0)).h(px(16.0)).bg(theme.border_subtle))
        .child(
            button()
                .disabled(snap.steward_saving)
                .on_press(move || {
                    header_popover.set(HeaderPopover::None);
                    b_toggle.send(ForgeHubCommand::SetRepoStewardEnabled(!enabled));
                })
                .h_full()
                .px(px(8.0))
                .items_center()
                .justify_center()
                .opacity(if snap.steward_saving { 0.45 } else { 1.0 })
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(pause_bg))
                .child(
                    svg(if enabled {
                        icons::pause()
                    } else {
                        icons::play()
                    })
                    .size(px(11.5))
                    .text_color(if enabled {
                        theme.fg_secondary
                    } else {
                        theme.success
                    }),
                ),
        )
        .into_element()
}

/// Floating popovers anchored below the top header (Scope switcher & New menu).
pub fn render_header_popover_overlay(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    header_popover: Signal<HeaderPopover>,
) -> AnyElement {
    let active = header_popover.get();
    if active == HeaderPopover::None {
        return view().into_element();
    }

    let locale = snap.locale;
    let card: AnyElement = match active {
        HeaderPopover::Scope => {
            let repo_label = snap
                .repo
                .as_ref()
                .map(|r| format!("{}/{}", r.owner, r.name))
                .unwrap_or_else(|| {
                    locale
                        .tr("Current Workspace", "当前工作区", "目前工作區")
                        .to_string()
                });
            let account_info = snap.readiness.as_ref().and_then(|r| {
                r.active_login.as_ref().map(|login| {
                    if r.host.is_empty() {
                        format!("@{login}")
                    } else {
                        format!("@{login} · {}", r.host)
                    }
                })
            });
            let b_curr = bridge.clone();
            let b_all = bridge.clone();

            let mut menu = view()
                .w(px(268.0))
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(theme.surface_elevated)
                .border(px(1.0))
                .border_color(theme.border)
                .shadow_lg()
                .flex_col()
                .gap(px(2.0))
                .on_press(|_ev: &PressEvent| {})
                .child(
                    view().px(px(10.0)).pt(px(4.0)).pb(px(5.0)).child(
                        text(locale.tr("Scope", "仓库范围", "倉庫範圍"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_muted),
                    ),
                )
                .child(menu_row(
                    repo_label,
                    icons::git_branch(),
                    !snap.all_projects_scope,
                    false,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_curr.send(ForgeHubCommand::SetAllProjectsScope(false));
                    },
                ))
                .child(menu_row(
                    locale.tr("All Projects", "全部项目", "全部專案"),
                    icons::layers(),
                    snap.all_projects_scope,
                    false,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_all.send(ForgeHubCommand::SetAllProjectsScope(true));
                    },
                ));

            if let Some(acct) = account_info {
                menu = menu
                    .child(
                        view()
                            .my(px(4.0))
                            .h(px(1.0))
                            .w_full()
                            .bg(theme.border_subtle),
                    )
                    .child(
                        view()
                            .px(px(10.0))
                            .py(px(6.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr("Account", "登录账号", "登入帳號"))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                text(acct)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary)
                                    .truncate(),
                            ),
                    );
            }

            view()
                .absolute()
                .inset(px(0.0))
                .z_index(30)
                .flex_col()
                .items_start()
                .justify_start()
                .pt(px(56.0))
                .pl(px(16.0))
                .on_press(move || header_popover.set(HeaderPopover::None))
                .child(menu)
                .into_element()
        }
        HeaderPopover::Create => {
            let b_pr = bridge.clone();
            let b_issue = bridge.clone();
            let mut menu = view()
                .w(px(224.0))
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(theme.surface_elevated)
                .border(px(1.0))
                .border_color(theme.border)
                .shadow_lg()
                .flex_col()
                .gap(px(2.0))
                .on_press(|_ev: &PressEvent| {})
                .child(menu_row(
                    locale.tr("New Pull Request", "新建 Pull Request", "新建 Pull Request"),
                    icons::git_pull_request(),
                    false,
                    false,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_pr.send(ForgeHubCommand::OpenCreateModal(
                            CreateComposerMode::CreatePr,
                        ));
                    },
                ))
                .child(menu_row(
                    locale.tr("New Issue", "新建 Issue", "新建 Issue"),
                    icons::circle_dot(),
                    false,
                    false,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_issue.send(ForgeHubCommand::OpenCreateModal(
                            CreateComposerMode::CreateIssue,
                        ));
                    },
                ));

            let has_single_repo = !snap.all_projects_scope && snap.repo.is_some();
            if has_single_repo && (snap.capabilities.ci_runs || snap.capabilities.releases) {
                menu = menu.child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(4.0))
                        .bg(theme.border_subtle),
                );
            }
            if has_single_repo && snap.capabilities.ci_runs {
                let b_wf = bridge.clone();
                menu = menu.child(menu_row(
                    locale.tr("Run Workflow", "手动触发工作流", "手動觸發工作流"),
                    icons::play_circle(),
                    false,
                    snap.busy_action,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_wf.send(ForgeHubCommand::OpenDispatchWorkflowModal);
                    },
                ));
            }
            if has_single_repo && snap.capabilities.releases {
                let b_rel = bridge.clone();
                menu = menu.child(menu_row(
                    locale.tr("New Release Draft", "新建发布草稿", "新建發佈草稿"),
                    icons::tag(),
                    false,
                    snap.busy_action,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_rel.send(ForgeHubCommand::OpenCreateReleaseDraftModal);
                    },
                ));
            }

            view()
                .absolute()
                .inset(px(0.0))
                .z_index(30)
                .flex_col()
                .items_end()
                .justify_start()
                .pt(px(56.0))
                .pr(px(52.0))
                .on_press(move || header_popover.set(HeaderPopover::None))
                .child(menu)
                .into_element()
        }
        HeaderPopover::None => view().into_element(),
    };

    card
}
