//! Clean 52px top workspace chrome for the NSH Repo Hub.
//!
//! Structure:
//! - Left: Scope & Repo switcher button (opens Scope + Account popover)
//! - Center: Segmented tab strip (`visible_repo_hub_tabs(&capabilities)`)
//! - Right: Steward capsule + single quiet `+ New` menu button

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::BotExpressionState;
use vibex_ui::visible_repo_hub_tabs_for_workspace;

use crate::{
    bot_avatar::bot_avatar_3d,
    bridge::{
        CreateComposerMode, ForgeHubBridge, ForgeHubCommand, ForgeHubLocale, ForgeHubSnapshot,
        ForgeHubWorkspaceOption,
    },
    controls::{
        forge_tone_color, icon_btn, menu_row, secondary_btn, tab_icon, tab_label, tab_short_label,
    },
    icons,
    theme::{ForgeTheme, with_alpha},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HeaderPopover {
    None,
    Scope,
    Create,
}

/// Responsive density tier for the 52px Repo Hub top bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderLayoutTier {
    /// Wide viewport where symmetric centering has guaranteed headroom without collision.
    Wide,
    /// Default/medium desktop viewport: adaptive flow layout, short tab labels, compact steward capsule.
    Medium,
    /// Narrow viewport: icon-compact inactive tabs, icon-only steward/new triggers.
    Compact,
}

/// Computes a discrete responsive layout tier from the measured Repo Hub stage
/// width, visible tab count, and whether a Steward is bound.
pub fn resolve_header_layout_tier(
    stage_width: f32,
    tab_count: usize,
    steward_bound: bool,
) -> HeaderLayoutTier {
    if !stage_width.is_finite() {
        return HeaderLayoutTier::Medium;
    }
    let tabs = tab_count.max(1) as f32;
    let tab_strip_est = tabs * 108.0 + 16.0;
    let right_wing_est = if steward_bound { 340.0 } else { 220.0 };
    let wide_min = (tab_strip_est + right_wing_est * 2.0 + 56.0).max(1220.0);
    if stage_width >= wide_min {
        HeaderLayoutTier::Wide
    } else if stage_width >= 880.0 {
        HeaderLayoutTier::Medium
    } else {
        HeaderLayoutTier::Compact
    }
}

/// Filters available project/workspace options case-insensitively by repository
/// name, project name, path, or active Git branch.
pub fn filter_workspace_options<'a>(
    workspaces: &'a [ForgeHubWorkspaceOption],
    query: &str,
) -> Vec<&'a ForgeHubWorkspaceOption> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return workspaces.iter().collect();
    }
    workspaces
        .iter()
        .filter(|opt| {
            opt.repo_full_name
                .as_deref()
                .is_some_and(|r| r.to_ascii_lowercase().contains(&needle))
                || opt.project_name.to_ascii_lowercase().contains(&needle)
                || opt.display_path.to_ascii_lowercase().contains(&needle)
                || opt
                    .git_branch
                    .as_deref()
                    .is_some_and(|b| b.to_ascii_lowercase().contains(&needle))
        })
        .collect()
}

pub fn render_header(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    header_popover: Signal<HeaderPopover>,
    layout_tier: HeaderLayoutTier,
) -> impl IntoElement {
    let locale = snap.locale;
    let active_workspace_opt = snap.selected_workspace_option_id().and_then(|ws_id| {
        snap.available_workspaces
            .iter()
            .find(|opt| &opt.workspace_id == ws_id)
    });
    let repo_label = snap
        .repo
        .as_ref()
        .map(|r| format!("{}/{}", r.owner, r.name))
        .or_else(|| {
            active_workspace_opt.map(|opt| {
                opt.repo_full_name
                    .clone()
                    .unwrap_or_else(|| opt.project_name.clone())
            })
        })
        .unwrap_or_else(|| {
            if snap.workspace_id.is_some() {
                locale
                    .tr("No Remote Repo", "未检测到远程仓库", "未偵測到遠端倉庫")
                    .to_string()
            } else {
                locale
                    .tr("Select Repository", "选择仓库", "選擇倉庫")
                    .to_string()
            }
        });
    let scope_label = if snap.all_projects_scope {
        locale
            .tr("All Projects", "全部项目", "全部專案")
            .to_string()
    } else {
        repo_label
    };

    let tabs = visible_repo_hub_tabs_for_workspace(
        &snap.capabilities,
        snap.repo.is_some(),
        snap.is_git_repo,
        snap.all_projects_scope,
    );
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

        let show_label = layout_tier != HeaderLayoutTier::Compact || active;
        let tab_text = match layout_tier {
            HeaderLayoutTier::Wide => tab_label(tab, locale),
            HeaderLayoutTier::Medium | HeaderLayoutTier::Compact => tab_short_label(tab, locale),
        };
        let tab_px = match layout_tier {
            HeaderLayoutTier::Wide => 10.5,
            HeaderLayoutTier::Medium => 9.0,
            HeaderLayoutTier::Compact => 7.5,
        };

        let mut item = button()
            .on_press(move || {
                header_popover.set(HeaderPopover::None);
                b_tab.send(ForgeHubCommand::SelectTab(tab));
            })
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(tab_px))
            .rounded(px(7.5))
            .bg(bg)
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(
                svg(tab_icon(tab))
                    .size(px(13.5))
                    .flex_shrink_0()
                    .text_color(fg),
            );

        if show_label {
            item = item.child(
                text(tab_text)
                    .text_size(px(12.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .truncate(),
            );
        }

        if let Some(count) = badge_count.filter(|c| *c > 0) {
            item = item.child(
                view()
                    .min_w(px(18.0))
                    .px(px(5.0))
                    .h(px(16.0))
                    .rounded_full()
                    .flex_shrink_0()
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

    let steward_capsule: AnyElement = if can_create {
        render_steward_header_capsule(snap, theme, bridge.clone(), header_popover, layout_tier)
    } else {
        view().into_element()
    };

    let new_action: AnyElement = if can_create {
        if layout_tier == HeaderLayoutTier::Compact {
            button()
                .disabled(snap.busy_action)
                .on_press(move || {
                    let next = if header_popover.get_untracked() == HeaderPopover::Create {
                        HeaderPopover::None
                    } else {
                        HeaderPopover::Create
                    };
                    header_popover.set(next);
                })
                .size(px(30.0))
                .flex_shrink_0()
                .rounded(px(8.0))
                .items_center()
                .justify_center()
                .bg(theme.surface_card)
                .border(px(1.0))
                .border_color(theme.border)
                .opacity(if snap.busy_action { 0.48 } else { 1.0 })
                .transition_all()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(svg(icons::plus()).size(px(14.0)).text_color(theme.fg))
                .into_element()
        } else {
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
        }
    } else {
        view().into_element()
    };

    let scope_max_w = match layout_tier {
        HeaderLayoutTier::Wide => 260.0,
        HeaderLayoutTier::Medium => 204.0,
        HeaderLayoutTier::Compact => 148.0,
    };

    let scope_button = button()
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
        .min_w(px(0.0))
        .max_w(px(scope_max_w))
        .overflow_hidden()
        .gap(px(7.0))
        .h(px(32.0))
        .px(px(10.0))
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
            .flex_shrink_0()
            .text_color(theme.fg_secondary),
        )
        .child(
            text(scope_label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(
            svg(icons::chevron_down())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );

    let mut header = view()
        .relative()
        .w_full()
        .h(px(52.0))
        .flex_shrink_0()
        .px(px(16.0))
        .flex_row()
        .items_center()
        .gap(px(if layout_tier == HeaderLayoutTier::Compact {
            8.0
        } else {
            12.0
        }))
        .bg(theme.canvas_bg)
        .border_b(px(1.0))
        .border_color(theme.border_subtle);

    if layout_tier == HeaderLayoutTier::Wide {
        // Wide viewports have guaranteed space for symmetric centering without overlap.
        header = header
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex_row()
                    .items_center()
                    .justify_start()
                    .gap(px(8.0))
                    .child(scope_button),
            )
            .child(tab_strip)
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(steward_capsule)
                    .child(new_action),
            );
    } else {
        // Medium & Compact viewports drop rigid symmetric centering so the right-side
        // Steward capsule + New button keep their intrinsic width without colliding
        // leftward into the tab strip, while the center strip scrolls gracefully if tight.
        header = header
            .child(
                view()
                    .flex_shrink(1.0)
                    .min_w(px(88.0))
                    .max_w(px(scope_max_w))
                    .overflow_hidden()
                    .flex_row()
                    .items_center()
                    .justify_start()
                    .child(scope_button),
            )
            .child(
                scroll()
                    .horizontal()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tab_strip),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(steward_capsule)
                    .child(new_action),
            );
    }

    header
}

fn render_steward_header_capsule(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    header_popover: Signal<HeaderPopover>,
    layout_tier: HeaderLayoutTier,
) -> AnyElement {
    let locale = snap.locale;
    let bound_bot = snap
        .steward_binding
        .as_ref()
        .and_then(|binding| snap.steward_bots.iter().find(|b| b.id == binding.bot_id));
    let bot_name = bound_bot.map(|b| b.name.as_str());
    let summary = vibex_ui::project_steward_status(
        snap.steward_binding.as_ref(),
        bot_name,
        &snap.steward_runs,
        snap.now_ms,
        locale.shared(),
    );

    if !summary.bound {
        let b_open = bridge.clone();
        let mut btn = button()
            .on_press(move || {
                header_popover.set(HeaderPopover::None);
                b_open.send(ForgeHubCommand::SelectTab(vibex_ui::RepoHubTab::Automation));
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.5))
            .h(px(30.0))
            .px(px(if layout_tier == HeaderLayoutTier::Compact {
                8.0
            } else {
                10.0
            }))
            .rounded(px(8.0))
            .flex_shrink_0()
            .bg(theme.surface_subtle)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .transition_all()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                svg(icons::bot())
                    .size(px(13.5))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            );

        if layout_tier != HeaderLayoutTier::Compact {
            let label = match layout_tier {
                HeaderLayoutTier::Wide => locale.tr("Assign Steward", "指派管家", "指派管家"),
                HeaderLayoutTier::Medium | HeaderLayoutTier::Compact => {
                    locale.tr("Steward", "管家", "管家")
                }
            };
            btn = btn.child(
                text(label)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary)
                    .truncate(),
            );
        }
        return btn.into_element();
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

    let summary_max_w = match layout_tier {
        HeaderLayoutTier::Wide => 292.0,
        HeaderLayoutTier::Medium => 188.0,
        HeaderLayoutTier::Compact => 92.0,
    };

    let avatar_expr = if !enabled || bound_bot.is_some_and(|b| b.paused) {
        BotExpressionState::Paused
    } else {
        BotExpressionState::Idle
    };

    let mut summary_btn = button()
        .on_press(move || {
            header_popover.set(HeaderPopover::None);
            b_open.send(ForgeHubCommand::SelectTab(vibex_ui::RepoHubTab::Automation));
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h_full()
        .px(px(if layout_tier == HeaderLayoutTier::Compact {
            7.5
        } else {
            9.0
        }))
        .max_w(px(summary_max_w))
        .overflow_hidden()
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
        );

    if let Some(bot) = bound_bot {
        summary_btn = summary_btn.child(bot_avatar_3d(&bot.avatar, avatar_expr, 19.0, theme.dark));
    } else if layout_tier == HeaderLayoutTier::Compact {
        summary_btn = summary_btn.child(
            svg(icons::bot())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        );
    }

    if layout_tier != HeaderLayoutTier::Compact {
        summary_btn = summary_btn.child(
            text(summary.bot_name.unwrap_or_default())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );
        if layout_tier == HeaderLayoutTier::Wide {
            summary_btn = summary_btn.child(
                text(summary.capsule_metric)
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }
    }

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
///
/// The popover frame and repository filter input stay stably mounted while
/// `scope_search` updates only the clear button and filtered workspace rows so
/// typing never remounts the popover or drops input focus.
pub fn render_header_popover_overlay(
    active: HeaderPopover,
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    header_popover: Signal<HeaderPopover>,
    scope_search: Signal<String>,
) -> AnyElement {
    if active == HeaderPopover::None {
        return view().size(px(0.0)).into_element();
    }

    let card: AnyElement = match active {
        HeaderPopover::Scope => {
            let all_projects_memo = computed(move || snapshot.with(|snap| snap.all_projects_scope));
            let ws_count_memo =
                computed(move || snapshot.with(|snap| snap.available_workspaces.len()));
            let show_search_memo = computed(move || {
                snapshot.with(|snap| snap.available_workspaces.len() >= 5)
                    || !scope_search.with(|q| q.trim().is_empty())
            });
            let account_info_memo = computed(move || {
                snapshot.with(|snap| {
                    snap.readiness.as_ref().and_then(|r| {
                        r.active_login.as_ref().map(|login| {
                            if r.host.is_empty() {
                                format!("@{login}")
                            } else {
                                format!("@{login} · {}", r.host)
                            }
                        })
                    })
                })
            });
            let b_all = bridge.clone();
            let b_open_folder = bridge.clone();
            let b_list = bridge;

            let all_projects_slot = dynamic(move || {
                let is_all_projects = all_projects_memo.get();
                let b_all = b_all.clone();
                menu_row(
                    locale.tr("All Projects", "全部项目", "全部專案"),
                    icons::layers(),
                    is_all_projects,
                    false,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        scope_search.set(String::new());
                        b_all.send(ForgeHubCommand::SetAllProjectsScope(true));
                    },
                )
                .into_element()
            });

            let ws_count_slot = dynamic(move || {
                text(ws_count_memo.get().to_string())
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .into_element()
            });

            let search_box_slot = dynamic(move || {
                if !show_search_memo.get() {
                    return view().size(px(0.0)).into_element();
                }
                let clear_btn_slot = dynamic(move || {
                    if scope_search.get().is_empty() {
                        view().size(px(0.0)).into_element()
                    } else {
                        icon_btn(
                            icons::x_mark(),
                            18.0,
                            11.0,
                            theme.fg_muted,
                            None,
                            false,
                            theme,
                            move || scope_search.set(String::new()),
                        )
                        .into_element()
                    }
                });
                view()
                    .w_full()
                    .h(px(30.0))
                    .mb(px(4.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.input_bg)
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::search())
                            .size(px(13.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            input()
                                .w_full()
                                .value(move || scope_search.get())
                                .placeholder(locale.tr(
                                    "Filter repositories",
                                    "搜索项目或仓库",
                                    "搜尋專案或倉庫",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| {
                                    scope_search.set(v.to_string());
                                }),
                        ),
                    )
                    .child(clear_btn_slot)
                    .into_element()
            });

            let mut menu = view()
                .w(px(308.0))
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
                    view().px(px(10.0)).pt(px(4.0)).pb(px(4.0)).child(
                        text(locale.tr("Scope", "仓库范围", "倉庫範圍"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_muted),
                    ),
                )
                .child(all_projects_slot)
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
                        .pt(px(2.0))
                        .pb(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Repositories", "项目与仓库", "專案與倉庫"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg_muted),
                        )
                        .child(ws_count_slot),
                )
                .child(search_box_slot);

            let workspaces_slot = dynamic(move || {
                let search_query = scope_search.get();
                let (
                    available_workspaces,
                    all_projects_scope,
                    workspace_id,
                    selected_option_id,
                    repo_label,
                ) = snapshot.with(|snap| {
                    let repo_label = snap
                        .repo
                        .as_ref()
                        .map(|r| format!("{}/{}", r.owner, r.name))
                        .unwrap_or_else(|| {
                            locale
                                .tr("Current Workspace", "当前工作区", "目前工作區")
                                .to_string()
                        });
                    (
                        snap.available_workspaces.clone(),
                        snap.all_projects_scope,
                        snap.workspace_id.clone(),
                        snap.selected_workspace_option_id().cloned(),
                        repo_label,
                    )
                });
                let filtered_workspaces =
                    filter_workspace_options(&available_workspaces, &search_query);

                if available_workspaces.is_empty() {
                    if workspace_id.is_some() {
                        let b_curr = b_list.clone();
                        menu_row(
                            repo_label,
                            icons::git_branch(),
                            !all_projects_scope,
                            false,
                            theme,
                            move || {
                                header_popover.set(HeaderPopover::None);
                                scope_search.set(String::new());
                                b_curr.send(ForgeHubCommand::SetAllProjectsScope(false));
                            },
                        )
                        .into_element()
                    } else {
                        view()
                            .px(px(10.0))
                            .py(px(8.0))
                            .child(
                                text(locale.tr(
                                    "No registered repositories yet",
                                    "暂无已添加的项目或仓库",
                                    "尚無已新增的專案或倉庫",
                                ))
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                            )
                            .into_element()
                    }
                } else if filtered_workspaces.is_empty() {
                    view()
                        .px(px(10.0))
                        .py(px(10.0))
                        .child(
                            text(locale.tr(
                                "No matching repositories",
                                "未找到匹配的项目或仓库",
                                "找不到相符的專案或倉庫",
                            ))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                        )
                        .into_element()
                } else {
                    let mut list = view().w_full().flex_col().gap(px(2.0));
                    for opt in filtered_workspaces {
                        let is_selected = !all_projects_scope
                            && selected_option_id.as_ref() == Some(&opt.workspace_id);
                        let title = opt
                            .repo_full_name
                            .clone()
                            .unwrap_or_else(|| opt.project_name.clone());
                        let subtitle = match opt.git_branch.as_deref().filter(|b| !b.is_empty()) {
                            Some(branch) if opt.is_worktree => {
                                format!("{branch} · worktree · {}", opt.display_path)
                            }
                            Some(branch) => format!("{branch} · {}", opt.display_path),
                            None => opt.display_path.clone(),
                        };
                        let ws_id = opt.workspace_id.clone();
                        let b_sel = b_list.clone();
                        let hover = theme.surface_hover;
                        let mut row = button()
                            .on_press(move || {
                                header_popover.set(HeaderPopover::None);
                                scope_search.set(String::new());
                                b_sel.send(ForgeHubCommand::SelectWorkspace(ws_id.clone()));
                            })
                            .w_full()
                            .px(px(10.0))
                            .py(px(6.5))
                            .rounded(px(7.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .bg(if is_selected {
                                theme.surface_subtle
                            } else {
                                rgba(0x00000000).into()
                            })
                            .transition_all()
                            .duration(100.0)
                            .ease_out()
                            .hover(move |s| s.bg(hover))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w(px(0.0))
                                    .flex_1()
                                    .child(
                                        svg(icons::git_branch())
                                            .size(px(13.5))
                                            .flex_shrink_0()
                                            .text_color(if is_selected {
                                                theme.fg
                                            } else {
                                                theme.fg_muted
                                            }),
                                    )
                                    .child(
                                        view()
                                            .flex_col()
                                            .min_w(px(0.0))
                                            .flex_1()
                                            .gap(px(1.5))
                                            .child(
                                                text(title)
                                                    .text_size(px(12.5))
                                                    .font_weight(if is_selected {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(theme.fg)
                                                    .truncate(),
                                            )
                                            .child(
                                                text(subtitle)
                                                    .text_size(px(11.0))
                                                    .text_color(theme.fg_muted)
                                                    .truncate(),
                                            ),
                                    ),
                            );
                        if is_selected {
                            row = row.child(
                                svg(icons::check())
                                    .size(px(13.5))
                                    .flex_shrink_0()
                                    .text_color(theme.fg),
                            );
                        }
                        list = list.child(row);
                    }
                    scroll()
                        .w_full()
                        .max_h(px(268.0))
                        .child(list)
                        .into_element()
                }
            });

            menu = menu.child(workspaces_slot);

            menu = menu
                .child(
                    view()
                        .my(px(4.0))
                        .h(px(1.0))
                        .w_full()
                        .bg(theme.border_subtle),
                )
                .child(menu_row(
                    locale.tr(
                        "Open Repository Folder",
                        "打开本地仓库目录",
                        "開啟本機倉庫目錄",
                    ),
                    icons::folder(),
                    false,
                    false,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        scope_search.set(String::new());
                        b_open_folder.send(ForgeHubCommand::OpenProjectFolder);
                    },
                ));

            let account_info_slot = dynamic(move || {
                let Some(acct) = account_info_memo.get() else {
                    return view().size(px(0.0)).into_element();
                };
                view()
                    .w_full()
                    .flex_col()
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
                    )
                    .into_element()
            });
            menu = menu.child(account_info_slot);

            view()
                .absolute()
                .inset(px(0.0))
                .z_index(30)
                .flex_col()
                .items_start()
                .justify_start()
                .pt(px(56.0))
                .pl(px(16.0))
                .on_press(move || {
                    header_popover.set(HeaderPopover::None);
                    scope_search.set(String::new());
                })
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

            let (has_single_repo, can_ci_runs, can_releases, busy_action) = snapshot
                .with_untracked(|snap| {
                    (
                        !snap.all_projects_scope && snap.repo.is_some(),
                        snap.capabilities.ci_runs,
                        snap.capabilities.releases,
                        snap.busy_action,
                    )
                });
            if has_single_repo && (can_ci_runs || can_releases) {
                menu = menu.child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(4.0))
                        .bg(theme.border_subtle),
                );
            }
            if has_single_repo && can_ci_runs {
                let b_wf = bridge.clone();
                menu = menu.child(menu_row(
                    locale.tr("Run Workflow", "手动触发工作流", "手動觸發工作流"),
                    icons::play_circle(),
                    false,
                    busy_action,
                    theme,
                    move || {
                        header_popover.set(HeaderPopover::None);
                        b_wf.send(ForgeHubCommand::OpenDispatchWorkflowModal);
                    },
                ));
            }
            if has_single_repo && can_releases {
                let b_rel = bridge.clone();
                menu = menu.child(menu_row(
                    locale.tr("New Release Draft", "新建发布草稿", "新建發佈草稿"),
                    icons::tag(),
                    false,
                    busy_action,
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
                .pr(px(16.0))
                .on_press(move || header_popover.set(HeaderPopover::None))
                .child(menu)
                .into_element()
        }
        HeaderPopover::None => view().into_element(),
    };

    card
}
