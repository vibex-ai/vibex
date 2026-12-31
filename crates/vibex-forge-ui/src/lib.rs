//! Native Shell (`nsh`) Repo Hub UI crate for Vibex.
//!
//! Embedded directly inside `apps/desktop` via `nsh_platform_gpui::AppView`
//! using a typed bidirectional [`ForgeHubBridge`]. Owns zero runtime or GPUI
//! dependencies and renders a calm, Apple / Linear-grade master–detail workbench.

pub mod bot_avatar;
pub mod branches;
pub mod bridge;
pub mod ci_release;
pub mod controls;
pub mod diff_syntax;
pub mod header;
pub mod icons;
pub mod issue_detail;
pub mod master_list;
pub mod overlays;
pub mod pr_detail;
pub mod steward;
pub mod theme;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use vibex_ui::RepoHubTab;

pub use crate::bridge::{
    CiStatusFilter, CreateComposerMode, DEFAULT_LIST_PANE_WIDTH, ForgeHubAppearance,
    ForgeHubBridge, ForgeHubCommand, ForgeHubLocale, ForgeHubSnapshot, ForgeHubThemePalette,
    ForgeHubWorkspaceOption, ForgeStewardBotOption, MAX_LIST_PANE_WIDTH, MIN_DETAIL_PANE_WIDTH,
    MIN_LIST_PANE_WIDTH, PendingForkPreviewConfirmation, PendingMergeConfirmation, PrQuickFilter,
    PrSubTab, PtrEqArc, ThemeRgba, clamp_list_pane_width,
};
pub use crate::header::{HeaderLayoutTier, filter_workspace_options, resolve_header_layout_tier};

use crate::{
    branches::BranchesSignals,
    ci_release::{CiDetailSignals, ProjectsBoardSignals, ReleaseDetailSignals},
    controls::{empty_state, icon_btn, primary_btn, secondary_btn},
    header::{HeaderPopover, render_header, render_header_popover_overlay},
    issue_detail::IssueDetailSignals,
    master_list::CiListFilterSignals,
    pr_detail::PrDetailSignals,
    steward::StewardDraftSignals,
    theme::ForgeTheme,
};

fn use_bridge_snapshot() -> (Arc<ForgeHubBridge>, Signal<Arc<ForgeHubSnapshot>>) {
    let bridge: Arc<ForgeHubBridge> = engine_context::<Arc<ForgeHubBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| ForgeHubBridge::new(ForgeHubSnapshot::default()).0);

    let snapshot = signal(bridge.latest_snapshot());

    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    (bridge, snapshot)
}

/// Root NSH component mounted inside the desktop Repo Hub stage (`forge-hub-shell`).
#[component]
pub fn ForgeHubRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();
    let header_motion = motion();
    let body_motion = motion();
    let header_spec = || {
        use nsh_core::animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec};
        MotionSpec::new(KeyframeTiming::new(200.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
            .values(MotionChannel::Opacity, [0.0, 1.0])
    };
    let body_spec = || {
        use nsh_core::animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec};
        MotionSpec::new(
            KeyframeTiming::new(240.0)
                .delay(18.0)
                .easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
        )
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [12.0, 0.0])
    };
    let park_pair = move || {
        if reduce_motion() {
            header_motion.reset();
            body_motion.reset();
            return;
        }
        header_motion.stop();
        for (ch, start) in header_spec().start_values() {
            header_motion.value(ch).set(start);
        }
        body_motion.stop();
        for (ch, start) in body_spec().start_values() {
            body_motion.value(ch).set(start);
        }
    };
    let play_pair = move || {
        if reduce_motion() {
            header_motion.reset();
            body_motion.reset();
            return;
        }
        let h = header_spec();
        header_motion.stop();
        for (ch, start) in h.start_values() {
            header_motion.value(ch).set(start);
        }
        let _ = header_motion.play(h);

        let b = body_spec();
        body_motion.stop();
        for (ch, start) in b.start_values() {
            body_motion.value(ch).set(start);
        }
        let _ = body_motion.play(b);
    };

    let (initial_enter_seq, initial_visible) =
        snapshot.with_untracked(|snap| (snap.enter_seq, snap.page_visible));
    if !initial_visible || initial_enter_seq > 0 {
        park_pair();
    }
    let last_enter_seq = stored(0_u64);
    let was_visible = stored(initial_visible);
    effect(move || {
        let (enter_seq, page_visible) = snapshot.with(|snap| (snap.enter_seq, snap.page_visible));
        let bumped = enter_seq > 0
            && last_enter_seq.with(|slot| {
                if *slot == enter_seq {
                    false
                } else {
                    *slot = enter_seq;
                    true
                }
            });
        let prev_visible = was_visible.with(|slot| {
            let prev = *slot;
            *slot = page_visible;
            prev
        });
        if !page_visible {
            park_pair();
        } else if bumped {
            play_pair();
        } else if !prev_visible {
            header_motion.reset();
            body_motion.reset();
        }
    });

    // Tune Markdown typography rhythm for PR/Issue bodies and comments.
    provide_context(
        nsh_base::TextViewParts::new()
            .part(nsh_base::TextViewPart::Root, |s| {
                s.line_height(px(21.5)).gap(px(8.0))
            })
            .part(nsh_base::TextViewPart::Paragraph, |s| {
                s.line_height(px(21.5))
            })
            .part(nsh_base::TextViewPart::List, |s| s.gap(px(4.0)))
            .part(nsh_base::TextViewPart::ListItem, |s| {
                s.line_height(px(21.5))
            })
            .part(nsh_base::TextViewPart::Code, move |s| {
                let app = snapshot.with(|snap| snap.appearance.clone());
                let mut s = s.text_size(px(app.code_font_base_px()));
                if let Some(family) = app
                    .code_font_family
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    s = s.font_family(SharedString::from(family.to_string()));
                }
                s
            })
            .part(nsh_base::TextViewPart::CodeBlockCode, move |s| {
                let app = snapshot.with(|snap| snap.appearance.clone());
                let code_px = app.code_font_base_px();
                let mut s = s.text_size(px(code_px)).line_height(px(code_px * 1.5));
                if let Some(family) = app
                    .code_font_family
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    s = s.font_family(SharedString::from(family.to_string()));
                }
                s
            }),
    );

    let stage_size = signal((1120.0_f32, 720.0_f32));
    let initial_list_width = snapshot.with_untracked(|snap| snap.list_pane_width);
    let list_width = signal(initial_list_width);
    let list_resizing = signal(false);
    let last_host_list_width = stored(initial_list_width);

    let header_popover = signal(HeaderPopover::None);
    let scope_search = signal(String::new());
    let search_draft = signal(String::new());
    let quick_filter_open = signal(false);
    let ci_filters = CiListFilterSignals::new();
    let ci_signals = CiDetailSignals::new();
    let release_signals = ReleaseDetailSignals::new();
    let projects_signals = ProjectsBoardSignals::new();
    let pr_signals = PrDetailSignals::new();
    let issue_signals = IssueDetailSignals::new();
    let steward_signals = StewardDraftSignals::new();
    let branches_signals = BranchesSignals::new();
    let create_title_draft = signal(String::new());
    let create_body_draft = signal(String::new());
    let dispatch_workflow_id = signal(String::new());
    let dispatch_git_ref = signal("main".to_string());
    let dispatch_inputs_draft = signal(String::new());
    let release_tag_draft = signal(String::new());
    let release_target_draft = signal(String::new());
    let release_title_draft = signal(String::new());
    let release_notes_draft = signal(String::new());
    let release_prerelease_draft = signal(false);
    let github_app_host_draft = signal("github.com".to_string());
    let github_app_id_draft = signal(String::new());
    let github_app_pem_path_draft = signal(String::new());
    let github_app_pem_draft = signal(String::new());

    let last_workspace_id = stored(Option::<vibex_core::WorkspaceId>::None);
    let last_pr = stored(Option::<u64>::None);
    let last_issue = stored(Option::<u64>::None);
    let last_ci_run = stored(Option::<u64>::None);
    let last_release_tag = stored(Option::<String>::None);
    let last_board_id = stored(Option::<String>::None);
    let last_create_mode = stored(CreateComposerMode::None);
    let last_dispatch_open = stored(false);
    let last_release_draft_open = stored(false);
    let last_github_app_modal_open = stored(false);
    let last_drafted_pr_rev = stored(0_u64);
    let last_steward_sync = stored((
        Option::<String>::None,
        Option::<vibex_core::RepoStewardBinding>::None,
    ));

    let theme_memo = computed(move || snapshot.with(|snap| ForgeTheme::from_snapshot(snap)));
    let header_tier_memo = computed(move || {
        let stage_w = stage_size.get().0;
        snapshot.with(|snap| {
            let tab_count = vibex_ui::visible_repo_hub_tabs_for_workspace(
                &snap.capabilities,
                snap.repo.is_some(),
                snap.is_git_repo,
                snap.all_projects_scope,
            )
            .len();
            header::resolve_header_layout_tier(stage_w, tab_count, snap.steward_binding.is_some())
        })
    });
    let show_inspector_memo = computed(move || {
        let stage_w = stage_size.get().0;
        let clamped_list_w = clamp_list_pane_width(list_width.get(), stage_w);
        (stage_w - clamped_list_w) >= 820.0
    });

    // Reset transient per-PR, per-Issue, per-CI-run, per-release, and per-board
    // state when selection changes, and prefill PR template when Create PR modal opens.
    effect(move || {
        let snap_ref = snapshot.get();
        let sel_pr = snap_ref.selected_pr_number;
        let sel_issue = snap_ref.selected_issue_number;
        let sel_ci = snap_ref.selected_ci_run_id;
        let sel_rel = snap_ref.selected_release_tag.clone();
        let sel_board = snap_ref.selected_board_id.clone();
        let create_mode = snap_ref.create_mode;
        let pr_template = snap_ref.conventions.pr_template.clone();
        let drafted_proposal = snap_ref.drafted_pr_proposal.clone();
        let steward_key = (
            snap_ref.repo.as_ref().map(|r| r.repo_key()),
            snap_ref.steward_binding.clone(),
        );

        let prev_ws =
            last_workspace_id.with(|slot| std::mem::replace(slot, snap_ref.workspace_id.clone()));
        if prev_ws != snap_ref.workspace_id {
            branches_signals.reset_for_workspace();
        }
        let host_list_width = snap_ref.list_pane_width;
        let prev_host_list_width =
            last_host_list_width.with(|slot| std::mem::replace(slot, host_list_width));
        if (prev_host_list_width - host_list_width).abs() > 0.5 && !list_resizing.get_untracked() {
            list_width.set(host_list_width);
        }
        let prev_pr = last_pr.with(|slot| std::mem::replace(slot, sel_pr));
        if prev_pr != sel_pr {
            pr_signals.reset_for_pr();
        }
        let prev_issue = last_issue.with(|slot| std::mem::replace(slot, sel_issue));
        if prev_issue != sel_issue {
            issue_signals.reset_for_issue();
        }
        let prev_ci = last_ci_run.with(|slot| std::mem::replace(slot, sel_ci));
        if prev_ci != sel_ci {
            ci_signals.reset_for_run();
        }
        let prev_rel = last_release_tag.with(|slot| std::mem::replace(slot, sel_rel.clone()));
        if prev_rel != sel_rel {
            release_signals.reset_for_release();
        }
        let prev_board = last_board_id.with(|slot| std::mem::replace(slot, sel_board.clone()));
        if prev_board != sel_board {
            projects_signals.reset_for_board();
        }
        let prev_mode = last_create_mode.with(|slot| std::mem::replace(slot, create_mode));
        if prev_mode != create_mode && create_mode != CreateComposerMode::None {
            create_title_draft.set(String::new());
            create_body_draft.set(if create_mode == CreateComposerMode::CreatePr {
                pr_template.unwrap_or_default()
            } else {
                String::new()
            });
        }
        if create_mode == CreateComposerMode::CreatePr
            && let Some((rev, title, body)) = drafted_proposal
        {
            let prev_rev = last_drafted_pr_rev.with(|slot| std::mem::replace(slot, rev));
            if prev_rev != rev {
                create_title_draft.set(title);
                create_body_draft.set(body);
            }
        }
        let prev_steward =
            last_steward_sync.with(|slot| std::mem::replace(slot, steward_key.clone()));
        if prev_steward != steward_key
            || (steward_signals.selected_bot_id.get_untracked().is_none()
                && !snap_ref.steward_bots.is_empty())
        {
            steward_signals.sync_from_snapshot(&snap_ref);
        }
        let dispatch_open = snap_ref.dispatch_workflow_open;
        let prev_dispatch_open =
            last_dispatch_open.with(|slot| std::mem::replace(slot, dispatch_open));
        if dispatch_open && !prev_dispatch_open {
            let default_wf = snap_ref
                .ci_workflows
                .first()
                .map(|w| w.id.to_string())
                .unwrap_or_default();
            dispatch_workflow_id.set(default_wf);
            let default_ref = snap_ref
                .selected_ci_run_id
                .and_then(|id| snap_ref.ci_runs.iter().find(|r| r.run_id == id))
                .map(|r| r.head_branch.clone())
                .filter(|b| !b.trim().is_empty())
                .unwrap_or_else(|| "main".to_string());
            dispatch_git_ref.set(default_ref);
            dispatch_inputs_draft.set(String::new());
        }
        let release_draft_open = snap_ref.create_release_draft_open;
        let prev_release_draft_open =
            last_release_draft_open.with(|slot| std::mem::replace(slot, release_draft_open));
        if release_draft_open && !prev_release_draft_open {
            release_tag_draft.set(String::new());
            release_target_draft.set(String::new());
            release_title_draft.set(String::new());
            release_notes_draft.set(String::new());
            release_prerelease_draft.set(false);
        }
        let github_app_open = snap_ref.github_app_modal_open;
        let prev_github_app_open =
            last_github_app_modal_open.with(|slot| std::mem::replace(slot, github_app_open));
        if github_app_open && !prev_github_app_open {
            let default_host = snap_ref
                .repo
                .as_ref()
                .map(|r| r.host.clone())
                .filter(|h| !h.trim().is_empty())
                .unwrap_or_else(|| "github.com".to_string());
            github_app_host_draft.set(default_host);
            github_app_id_draft.set(String::new());
            github_app_pem_path_draft.set(String::new());
            github_app_pem_draft.set(String::new());
        }
    });

    let b_main = bridge.clone();
    let b_overlays = bridge.clone();
    let b_toast = bridge;

    let main_shell = dynamic(move || {
        let snap = snapshot.get();
        let theme = ForgeTheme::from_snapshot(&snap);
        let locale = snap.locale;
        let show_inspector = show_inspector_memo.get();
        controls::set_active_avatar_host(
            snap.capabilities.kind,
            snap.repo
                .as_ref()
                .map(|r| r.host.as_str())
                .or_else(|| snap.readiness.as_ref().map(|r| r.host.as_str())),
        );

        let header_el = render_header(
            &snap,
            theme,
            b_main.clone(),
            header_popover,
            header_tier_memo.get(),
        );

        let body_el: AnyElement = if snap.workspace_id.is_none() {
            let b_open_folder = b_main.clone();
            let has_workspaces = !snap.available_workspaces.is_empty();
            let mut actions = view()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(8.0));
            if has_workspaces {
                actions = actions.child(primary_btn(
                    locale.tr("Select Repository", "选择仓库", "選擇倉庫"),
                    Some(icons::git_branch()),
                    false,
                    theme,
                    move || header_popover.set(HeaderPopover::Scope),
                ));
                actions = actions.child(secondary_btn(
                    locale.tr(
                        "Open Repository Folder",
                        "打开本地仓库目录",
                        "開啟本機倉庫目錄",
                    ),
                    Some(icons::folder()),
                    false,
                    theme,
                    move || b_open_folder.send(ForgeHubCommand::OpenProjectFolder),
                ));
            } else {
                actions = actions.child(primary_btn(
                    locale.tr(
                        "Open Repository Folder",
                        "打开本地仓库目录",
                        "開啟本機倉庫目錄",
                    ),
                    Some(icons::folder()),
                    false,
                    theme,
                    move || b_open_folder.send(ForgeHubCommand::OpenProjectFolder),
                ));
            }
            view()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(32.0))
                .child(
                    view()
                        .max_w(px(380.0))
                        .flex_col()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .size(px(44.0))
                                .rounded(px(12.0))
                                .bg(theme.surface_subtle)
                                .items_center()
                                .justify_center()
                                .child(
                                    svg(icons::git_branch())
                                        .size(px(20.0))
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(
                            text(locale.tr(
                                "No Repository Selected",
                                "未选择仓库",
                                "未選擇倉庫",
                            ))
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Choose a configured repository from the switcher or open a local Git folder to browse pull requests, issues, CI runs, and releases.",
                                "在顶部切换器中选择已有项目，或打开一个本地 Git 目录，无需创建会话即可浏览 PR、议题、CI 与发布版本。",
                                "在頂部切換器中選擇已有專案，或開啟一個本機 Git 目錄，無須建立會話即可瀏覽 PR、議題、CI 與發佈版本。",
                            ))
                            .text_size(px(12.5))
                            .line_height(px(19.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(actions),
                )
                .into_element()
        } else if snap.active_tab == RepoHubTab::Branches {
            branches::render_branches_workspace(&snap, theme, b_main.clone(), branches_signals)
        } else if let Some(readiness) = snap.readiness.as_ref()
            && !readiness.is_ready()
        {
            overlays::render_readiness_setup(readiness, &snap, theme, b_main.clone()).into_element()
        } else if snap.active_tab == RepoHubTab::Automation {
            steward::render_steward_console(&snap, theme, b_main.clone(), steward_signals)
        } else {
            let detail_el: AnyElement = match snap.active_tab {
                RepoHubTab::ChangeRequests => {
                    let matched_detail = snap.selected_pr_detail.as_ref().filter(|d| {
                        snap.selected_pr_number
                            .is_none_or(|num| d.summary.number == num)
                    });
                    match matched_detail {
                        Some(detail) => pr_detail::render_pr_detail(
                            detail,
                            &snap,
                            theme,
                            b_main.clone(),
                            pr_signals,
                            show_inspector,
                        )
                        .into_element(),
                        None if snap.detail_loading || (snap.loading && snap.prs.is_empty()) => {
                            let summary = snap
                                .selected_pr_number
                                .and_then(|num| snap.prs.iter().find(|p| p.number == num));
                            pr_detail::render_pr_detail_skeleton(summary, &snap, theme)
                                .into_element()
                        }
                        None => empty_state(
                            icons::git_pull_request(),
                            locale.tr(
                                "Select a Pull Request",
                                "选择一个 Pull Request",
                                "選擇一個 Pull Request",
                            ),
                            locale.tr(
                                "Inspect checks, changed files, review threads, and agent-assisted fixes.",
                                "查看检查状态、变更文件、评审讨论，或一键交给 Agent 修复。",
                                "檢視檢查狀態、變更檔案、評審討論，或一鍵交給 Agent 修復。",
                            ),
                            theme,
                        )
                        .into_element(),
                    }
                }
                RepoHubTab::Issues => {
                    let matched_detail = snap.selected_issue_detail.as_ref().filter(|d| {
                        snap.selected_issue_number
                            .is_none_or(|num| d.summary.number == num)
                    });
                    match matched_detail {
                        Some(detail) => issue_detail::render_issue_detail(
                            detail,
                            &snap,
                            theme,
                            b_main.clone(),
                            issue_signals,
                            show_inspector,
                        )
                        .into_element(),
                        None if snap.detail_loading || (snap.loading && snap.issues.is_empty()) => {
                            let summary = snap
                                .selected_issue_number
                                .and_then(|num| snap.issues.iter().find(|i| i.number == num));
                            issue_detail::render_issue_detail_skeleton(summary, &snap, theme)
                                .into_element()
                        }
                        None => empty_state(
                            icons::circle_dot(),
                            locale.tr("Select an Issue", "选择一个 Issue", "選擇一個 Issue"),
                            locale.tr(
                                "Read full context, discuss updates, or hand off directly to an Agent or Bot.",
                                "查看完整上下文与讨论记录，或直接交给 Agent / Bot 跟进处理。",
                                "檢視完整上下文與討論紀錄，或直接交給 Agent / Bot 跟進處理。",
                            ),
                            theme,
                        )
                        .into_element(),
                    }
                }
                RepoHubTab::CiRuns => {
                    ci_release::render_ci_detail(&snap, theme, b_main.clone(), ci_signals)
                }
                RepoHubTab::Releases => {
                    ci_release::render_release_detail(&snap, theme, b_main.clone(), release_signals)
                }
                RepoHubTab::Projects => ci_release::render_projects_detail(
                    &snap,
                    theme,
                    b_main.clone(),
                    projects_signals,
                ),
                RepoHubTab::Branches => branches::render_branches_workspace(
                    &snap,
                    theme,
                    b_main.clone(),
                    branches_signals,
                ),
                RepoHubTab::Automation => {
                    steward::render_steward_console(&snap, theme, b_main.clone(), steward_signals)
                }
            };

            let list_pane = view()
                .relative()
                .h_full()
                .flex_shrink_0()
                .w(move || px(clamp_list_pane_width(list_width.get(), stage_size.get().0)))
                .border_r(px(1.0))
                .border_color(theme.border_subtle)
                .child(master_list::render_master_list(
                    &snap,
                    theme,
                    b_main.clone(),
                    search_draft,
                    quick_filter_open,
                    ci_filters,
                ))
                .child(render_split_handle(
                    list_width,
                    list_resizing,
                    stage_size,
                    theme_memo,
                    b_main.clone(),
                ));

            view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .flex_row()
                .child(list_pane)
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .h_full()
                        .child(detail_el),
                )
                .into_element()
        };

        view()
            .size_full()
            .flex_col()
            .bg(theme.canvas_bg)
            .child(view().w_full().bind_motion(&header_motion).child(header_el))
            .child(
                view()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex_col()
                    .bind_motion(&body_motion)
                    .child(body_el),
            )
            .into_element()
    });

    // Floating popovers & modal dialogs.
    // Each overlay is isolated in its own `dynamic` slot keyed ONLY on its own
    // open identity + theme/locale so typing in modal/popover inputs or
    // receiving background snapshot refreshes never tears down the overlay
    // shell, replays entrance motion, or drops text input focus.
    let locale_memo = computed(move || snapshot.with(|snap| snap.locale));
    let create_mode_memo = computed(move || snapshot.with(|snap| snap.create_mode));
    let merge_modal_key_memo =
        computed(move || snapshot.with(|snap| snap.pending_merge.as_ref().map(|m| m.pr_number)));
    let fork_preview_key_memo = computed(move || {
        snapshot.with(|snap| snap.pending_fork_preview.as_ref().map(|g| g.pr_number))
    });
    let dispatch_open_memo = computed(move || snapshot.with(|snap| snap.dispatch_workflow_open));
    let release_draft_open_memo =
        computed(move || snapshot.with(|snap| snap.create_release_draft_open));
    let github_app_open_memo = computed(move || snapshot.with(|snap| snap.github_app_modal_open));

    let b_popover = b_overlays.clone();
    let popover_layer = dynamic(move || {
        let active = header_popover.get();
        if active == HeaderPopover::None {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        render_header_popover_overlay(
            active,
            snapshot,
            locale,
            theme,
            b_popover.clone(),
            header_popover,
            scope_search,
        )
    });

    let b_create = b_overlays.clone();
    let create_modal_layer = dynamic(move || {
        let mode = create_mode_memo.get();
        if mode == CreateComposerMode::None {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        overlays::render_create_modal(
            mode,
            snapshot,
            locale,
            theme,
            b_create.clone(),
            create_title_draft,
            create_body_draft,
        )
    });

    let b_merge = b_overlays.clone();
    let merge_modal_layer = dynamic(move || {
        if merge_modal_key_memo.get().is_none() {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        overlays::render_merge_modal(snapshot, locale, theme, b_merge.clone())
    });

    let b_fork = b_overlays.clone();
    let fork_preview_modal_layer = dynamic(move || {
        if fork_preview_key_memo.get().is_none() {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        overlays::render_fork_preview_modal(snapshot, locale, theme, b_fork.clone())
    });

    let b_dispatch = b_overlays.clone();
    let dispatch_workflow_modal_layer = dynamic(move || {
        if !dispatch_open_memo.get() {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        overlays::render_dispatch_workflow_modal(
            snapshot,
            locale,
            theme,
            b_dispatch.clone(),
            dispatch_workflow_id,
            dispatch_git_ref,
            dispatch_inputs_draft,
        )
    });

    let b_release = b_overlays.clone();
    let release_draft_modal_layer = dynamic(move || {
        if !release_draft_open_memo.get() {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        overlays::render_create_release_draft_modal(
            snapshot,
            locale,
            theme,
            b_release.clone(),
            release_tag_draft,
            release_target_draft,
            release_title_draft,
            release_notes_draft,
            release_prerelease_draft,
        )
    });

    let b_github_app = b_overlays;
    let github_app_modal_layer = dynamic(move || {
        if !github_app_open_memo.get() {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_memo.get();
        let locale = locale_memo.get();
        overlays::render_github_app_modal(
            snapshot,
            locale,
            theme,
            b_github_app.clone(),
            github_app_host_draft,
            github_app_id_draft,
            github_app_pem_path_draft,
            github_app_pem_draft,
        )
    });

    let overlay_layer = view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::BoxNone)
        .child(popover_layer)
        .child(create_modal_layer)
        .child(merge_modal_layer)
        .child(fork_preview_modal_layer)
        .child(dispatch_workflow_modal_layer)
        .child(release_draft_modal_layer)
        .child(github_app_modal_layer);

    // Non-layout-shifting floating toast pill for notices & errors
    let toast_layer = dynamic(move || {
        let snap = snapshot.get();
        let theme = ForgeTheme::from_snapshot(&snap);
        let (raw_msg, is_err) = if let Some(err) = snap.error_message.as_ref() {
            // Suppress redundant floating toast when the Projects V2 scope card
            // is already explaining the missing `read:project` permission inline.
            if snap.active_tab == RepoHubTab::Projects
                && snap.project_boards.is_empty()
                && ci_release::is_missing_project_scope_error(err)
            {
                return view().into_element();
            }
            (err.as_str(), true)
        } else if let Some(notice) = snap.notice_message.as_ref() {
            (notice.as_str(), false)
        } else {
            return view().into_element();
        };

        let msg = compact_toast_message(raw_msg, 220);
        let b_dismiss = b_toast.clone();
        let border_color = if is_err {
            theme::with_alpha(theme.danger, if theme.dark { 0.45 } else { 0.35 })
        } else {
            theme.border
        };
        let indicator_color = if is_err { theme.danger } else { theme.success };

        view()
            .absolute()
            .bottom(px(18.0))
            .right(px(20.0))
            .z_index(50)
            .max_w(px(420.0))
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(11.0))
            .bg(theme.surface_elevated)
            .border(px(1.0))
            .border_color(border_color)
            .shadow_lg()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .child(
                view()
                    .mt(px(5.0))
                    .size(px(7.5))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(indicator_color),
            )
            .child(
                text(msg)
                    .flex_1()
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                12.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_dismiss.send(ForgeHubCommand::DismissBanner),
            ))
            .into_element()
    });

    view()
        .relative()
        .size_full()
        .on_layout(move |bounds: &Bounds<Points>| {
            stage_size.set((bounds.size.width.0, bounds.size.height.0));
        })
        .child(main_shell)
        .child(when(
            move || list_resizing.get(),
            move || {
                view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(40)
                    .cursor(Cursor::ColResize)
            },
        ))
        .child(overlay_layer)
        .child(toast_layer)
}

/// Tactile col-resize handle on the right edge of the master list pane.
/// Double-clicking resets the list pane width to [`DEFAULT_LIST_PANE_WIDTH`].
fn render_split_handle(
    list_width: Signal<f32>,
    list_resizing: Signal<bool>,
    stage_size: Signal<(f32, f32)>,
    theme_memo: Memo<ForgeTheme>,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let hovered = signal(false);
    let drag_start = stored(Option::<(f32, f32)>::None);
    let last_tap_ms = stored(Option::<f64>::None);
    let b_release = bridge;

    view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .right(px(-4.5))
        .w(px(9.0))
        .z_index(12)
        .cursor(Cursor::ColResize)
        .items_center()
        .justify_center()
        .on_mouse_enter(move |_ev: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_ev: &MouseEvent| hovered.set(false))
        .claim_touches(TouchClaim::on_start())
        .keep_touches(true)
        .on_responder_grant(move |ev: &ResponderEvent| {
            let stage_w = stage_size.get_untracked().0;
            let start_w = clamp_list_pane_width(list_width.get_untracked(), stage_w);
            drag_start.with(|slot| *slot = Some((ev.page.x.0, start_w)));
            list_resizing.set(true);
        })
        .on_responder_move(move |ev: &ResponderEvent| {
            let Some((start_x, start_w)) = drag_start.with(|slot| *slot) else {
                return;
            };
            let delta = ev.page.x.0 - start_x;
            let stage_w = stage_size.get_untracked().0;
            list_width.set(clamp_list_pane_width(start_w + delta, stage_w));
        })
        .on_responder_release(move |ev: &ResponderEvent| {
            let start = drag_start.with(|slot| slot.take());
            list_resizing.set(false);
            let Some((start_x, start_w)) = start else {
                return;
            };
            let moved = (ev.page.x.0 - start_x).abs();
            let stage_w = stage_size.get_untracked().0;
            if moved < 3.0 {
                let is_double_click = last_tap_ms.with(|slot| {
                    let hit = slot.is_some_and(|prev| ev.timestamp - prev <= 350.0);
                    *slot = if hit { None } else { Some(ev.timestamp) };
                    hit
                });
                if is_double_click {
                    let reset_w = clamp_list_pane_width(DEFAULT_LIST_PANE_WIDTH, stage_w);
                    list_width.set(reset_w);
                    b_release.send(ForgeHubCommand::SetListPaneWidth(DEFAULT_LIST_PANE_WIDTH));
                }
                return;
            }
            last_tap_ms.with(|slot| *slot = None);
            let final_w = clamp_list_pane_width(start_w + (ev.page.x.0 - start_x), stage_w);
            list_width.set(final_w);
            b_release.send(ForgeHubCommand::SetListPaneWidth(final_w));
        })
        .on_responder_terminate(move |_ev: &ResponderEvent| {
            drag_start.with(|slot| *slot = None);
            list_resizing.set(false);
        })
        .child(view().w(px(2.0)).h_full().bg(move || {
            let theme = theme_memo.get();
            if list_resizing.get() || hovered.get() {
                theme.border_strong
            } else {
                rgba(0x00000000).into()
            }
        }))
}

/// Collapses multi-line / repeated CLI stderr messages into a single bounded
/// toast string so floating error pills stay compact and readable.
fn compact_toast_message(raw: &str, max_chars: usize) -> String {
    let mut unique_lines: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !unique_lines.contains(&trimmed) {
            unique_lines.push(trimmed);
        }
        if unique_lines.len() >= 2 {
            break;
        }
    }
    let joined = if unique_lines.is_empty() {
        raw.trim().to_string()
    } else {
        unique_lines.join(" ")
    };
    let count = joined.chars().count();
    if count <= max_chars {
        return joined;
    }
    let cut: String = joined.chars().take(max_chars).collect();
    if let Some(pos) = cut.rfind(|c: char| c.is_whitespace() || matches!(c, '.' | '。' | ';' | ','))
        && pos > max_chars / 2
    {
        return cut[..pos].trim_end().to_string();
    }
    cut.trim_end().to_string()
}

#[cfg(test)]
fn has_active_modal(snap: &ForgeHubSnapshot) -> bool {
    snap.create_mode != CreateComposerMode::None
        || snap.pending_merge.is_some()
        || snap.pending_fork_preview.is_some()
        || snap.dispatch_workflow_open
        || snap.create_release_draft_open
        || snap.github_app_modal_open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_active_modal_tracks_github_app_and_other_modals() {
        let mut snap = ForgeHubSnapshot::default();
        assert!(!has_active_modal(&snap));

        snap.github_app_modal_open = true;
        assert!(has_active_modal(&snap));

        snap.github_app_modal_open = false;
        snap.dispatch_workflow_open = true;
        assert!(has_active_modal(&snap));

        snap.dispatch_workflow_open = false;
        snap.create_release_draft_open = true;
        assert!(has_active_modal(&snap));
    }

    #[test]
    fn clamp_list_pane_width_enforces_bounds_and_detail_minimum() {
        assert_eq!(clamp_list_pane_width(120.0, 1200.0), MIN_LIST_PANE_WIDTH);
        assert_eq!(clamp_list_pane_width(900.0, 1200.0), MAX_LIST_PANE_WIDTH);
        assert_eq!(clamp_list_pane_width(340.0, 1200.0), 340.0);
        // Narrow window (760px) reserves 420px for detail pane -> 340px max list width.
        assert_eq!(clamp_list_pane_width(420.0, 760.0), 340.0);
        assert_eq!(
            clamp_list_pane_width(f32::NAN, 1200.0),
            DEFAULT_LIST_PANE_WIDTH
        );
    }

    #[test]
    fn bridge_pushes_snapshots_and_delivers_commands() {
        let (bridge, mut rx) = ForgeHubBridge::new(ForgeHubSnapshot::default());
        let mut sub = bridge.subscribe_snapshots();

        let next = ForgeHubSnapshot {
            revision: 42,
            loading: true,
            ..Default::default()
        };
        bridge.push_snapshot(next.clone());

        assert_eq!(bridge.latest_snapshot().revision, 42);
        assert!(bridge.latest_snapshot().loading);
        assert_eq!(sub.try_recv().ok().map(|s| s.revision), Some(42));

        bridge.send(ForgeHubCommand::Refresh);
        assert!(matches!(rx.try_recv().ok(), Some(ForgeHubCommand::Refresh)));
    }

    #[test]
    fn projects_scope_error_detection_and_toast_clamping() {
        assert!(ci_release::is_missing_project_scope_error(
            "GitHub token is missing required scope (read:project)."
        ));
        assert!(ci_release::is_missing_project_scope_error(
            "Your token has not been granted the required scopes to execute this query."
        ));
        assert!(!ci_release::is_missing_project_scope_error(
            "network timeout connecting to api.github.com"
        ));

        let repeated = "line one error\nline one error\nline two error\nline three error";
        let compact = compact_toast_message(repeated, 220);
        assert_eq!(compact, "line one error line two error");
        assert!(compact_toast_message(&"a ".repeat(200), 80).chars().count() <= 80);
    }

    #[test]
    fn header_layout_tier_adapts_before_controls_can_collide() {
        assert_eq!(
            resolve_header_layout_tier(800.0, 6, false),
            HeaderLayoutTier::Compact
        );
        // Default desktop stage width (~1020-1120px) uses Medium flow layout
        // instead of symmetric centering so Steward capsule never overlaps Automation.
        assert_eq!(
            resolve_header_layout_tier(1040.0, 6, false),
            HeaderLayoutTier::Medium
        );
        assert_eq!(
            resolve_header_layout_tier(1180.0, 6, true),
            HeaderLayoutTier::Medium
        );
        assert_eq!(
            resolve_header_layout_tier(1280.0, 6, false),
            HeaderLayoutTier::Wide
        );
        // With a bound steward (wider right capsule), Wide requires extra headroom.
        assert_eq!(
            resolve_header_layout_tier(1320.0, 6, true),
            HeaderLayoutTier::Medium
        );
        assert_eq!(
            resolve_header_layout_tier(1450.0, 6, true),
            HeaderLayoutTier::Wide
        );
        assert_eq!(
            resolve_header_layout_tier(f32::NAN, 6, false),
            HeaderLayoutTier::Medium
        );
    }

    #[test]
    fn filter_workspace_options_matches_repo_project_path_and_branch() {
        let ws1 = vibex_core::WorkspaceId::new();
        let ws2 = vibex_core::WorkspaceId::new();
        let workspaces = vec![
            ForgeHubWorkspaceOption {
                workspace_id: ws1.clone(),
                project_name: "vibex".to_string(),
                display_path: "~/code/vibex".to_string(),
                repo_full_name: Some("PeatBoy/vibex".to_string()),
                git_branch: Some("feat/repo-hub".to_string()),
                is_worktree: false,
            },
            ForgeHubWorkspaceOption {
                workspace_id: ws2.clone(),
                project_name: "local-notes".to_string(),
                display_path: "~/work/notes".to_string(),
                repo_full_name: None,
                git_branch: Some("main".to_string()),
                is_worktree: false,
            },
        ];

        assert_eq!(filter_workspace_options(&workspaces, "").len(), 2);
        assert_eq!(
            filter_workspace_options(&workspaces, "peatboy")
                .into_iter()
                .map(|w| w.workspace_id.as_str())
                .collect::<Vec<_>>(),
            vec![ws1.as_str()]
        );
        assert_eq!(
            filter_workspace_options(&workspaces, "notes")
                .into_iter()
                .map(|w| w.workspace_id.as_str())
                .collect::<Vec<_>>(),
            vec![ws2.as_str()]
        );
        assert_eq!(
            filter_workspace_options(&workspaces, "repo-hub")
                .into_iter()
                .map(|w| w.workspace_id.as_str())
                .collect::<Vec<_>>(),
            vec![ws1.as_str()]
        );
        assert!(filter_workspace_options(&workspaces, "nonexistent").is_empty());
    }

    #[test]
    fn snapshot_selected_workspace_option_id_maps_active_worktree_to_canonical_option() {
        let canonical_ws = vibex_core::WorkspaceId::parse("workspace_canonical").unwrap();
        let worktree_ws = vibex_core::WorkspaceId::parse("workspace_worktree").unwrap();

        let direct_snap = ForgeHubSnapshot {
            workspace_id: Some(canonical_ws.clone()),
            ..Default::default()
        };
        assert_eq!(
            direct_snap.selected_workspace_option_id(),
            Some(&canonical_ws)
        );

        let worktree_snap = ForgeHubSnapshot {
            workspace_id: Some(worktree_ws.clone()),
            active_workspace_option_id: Some(canonical_ws.clone()),
            available_workspaces: vec![ForgeHubWorkspaceOption {
                workspace_id: canonical_ws.clone(),
                project_name: "vibex".to_string(),
                display_path: "~/code/vibex".to_string(),
                repo_full_name: Some("vibex-ai/vibex".to_string()),
                git_branch: Some("main".to_string()),
                is_worktree: false,
            }]
            .into(),
            ..Default::default()
        };
        assert_eq!(worktree_snap.workspace_id.as_ref(), Some(&worktree_ws));
        assert_eq!(
            worktree_snap.selected_workspace_option_id(),
            Some(&canonical_ws)
        );
        assert!(
            worktree_snap
                .available_workspaces
                .iter()
                .any(|opt| Some(&opt.workspace_id) == worktree_snap.selected_workspace_option_id())
        );
    }

    #[test]
    fn github_app_modal_does_not_remount_inputs_when_typing_deleting_or_refreshing() {
        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };

        #[derive(Default)]
        struct FixedTextEngine;

        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 8.0),
                    height: Points(18.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn GithubAppModalHarness() -> impl IntoElement {
            let initial = Arc::new(ForgeHubSnapshot {
                github_app_modal_open: true,
                ..Default::default()
            });
            let (bridge, _rx) = ForgeHubBridge::new(Arc::clone(&initial));
            let snapshot = signal(initial);
            let host_draft = signal("github.com".to_string());
            let app_id_draft = signal(String::new());
            let pem_path_draft = signal(String::new());
            let pem_draft = signal(String::new());

            let modal_open = computed(move || snapshot.with(|s| s.github_app_modal_open));
            let theme = ForgeTheme::from_snapshot(&ForgeHubSnapshot::default());
            view()
                .w_full()
                .h_full()
                .child(
                    // Hidden trigger to simulate background ForgeHubSnapshot ticks on the engine thread.
                    button().size(px(1.0)).on_press(move || {
                        snapshot.update(|snap| {
                            let next = Arc::make_mut(snap);
                            next.revision += 1;
                            next.loading = !next.loading;
                        });
                    }),
                )
                .child(dynamic(move || {
                    if !modal_open.get() {
                        return view().into_element();
                    }
                    overlays::render_github_app_modal(
                        snapshot,
                        ForgeHubLocale::En,
                        theme,
                        bridge.clone(),
                        host_draft,
                        app_id_draft,
                        pem_path_draft,
                        pem_draft,
                    )
                }))
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(1024.0),
                height: Points(768.0),
            },
        );
        let root = Root::new::<GithubAppModalHarness>(|| ());
        core.mount_root(&root);

        let initial_batch = core.commit().expect("initial mount batch");
        let mut initial_input_ids: Vec<NodeId> = Vec::new();
        let mut tick_trigger_id: Option<NodeId> = None;
        for item in &initial_batch.items {
            match item {
                MountItem::Create {
                    id,
                    kind: ViewKind::Input,
                } => initial_input_ids.push(*id),
                MountItem::Events { id, events }
                    if tick_trigger_id.is_none() && events.contains(EventKind::Press) =>
                {
                    tick_trigger_id = Some(*id);
                }
                _ => {}
            }
        }
        assert_eq!(
            initial_input_ids.len(),
            4,
            "GitHub App modal should mount 4 text inputs (host, app_id, pem_path, pem)"
        );
        let host_input = initial_input_ids[0];
        let app_id_input = initial_input_ids[1];
        let pem_path_input = initial_input_ids[2];
        let pem_input = initial_input_ids[3];
        let tick_trigger = tick_trigger_id.expect("background refresh trigger mounted");

        let assert_inputs_stable = |core: &mut Core<FixedTextEngine>, step: &str| {
            if let Some(batch) = core.commit() {
                for item in &batch.items {
                    assert!(
                        !matches!(
                            item,
                            MountItem::Create {
                                kind: ViewKind::Input,
                                ..
                            }
                        ),
                        "step `{step}` recreated a TextInput node (would cause flicker & drop focus)"
                    );
                    if let MountItem::Delete { id } = item {
                        assert!(
                            !initial_input_ids.contains(id),
                            "step `{step}` deleted an existing TextInput node"
                        );
                    }
                }
            }
        };

        let mut edit_count = 0u32;
        let mut type_into = |core: &mut Core<FixedTextEngine>, target: NodeId, text: &str| {
            edit_count += 1;
            assert!(
                core.component_event(
                    target,
                    EventKind::ChangeText,
                    &EventPayload::Text {
                        text: text.into(),
                        count: edit_count,
                    },
                ),
                "ChangeText event must be handled by mounted input"
            );
        };

        // Typing into App ID and PEM fields
        type_into(&mut core, app_id_input, "1");
        assert_inputs_stable(&mut core, "type app_id=1");
        type_into(&mut core, app_id_input, "123456");
        assert_inputs_stable(&mut core, "type app_id=123456");
        type_into(&mut core, pem_input, "-----BEGIN RSA PRIVATE KEY-----\nabc");
        assert_inputs_stable(&mut core, "paste pem");

        // Typing & backspacing while submit eligibility stays unchanged must not create/delete any node.
        type_into(&mut core, app_id_input, "1234567");
        if let Some(batch) = core.commit() {
            assert!(
                !batch
                    .items
                    .iter()
                    .any(|i| matches!(i, MountItem::Create { .. } | MountItem::Delete { .. })),
                "steady-state typing must not create or delete any views"
            );
        }
        type_into(&mut core, app_id_input, "123456");
        if let Some(batch) = core.commit() {
            assert!(
                !batch
                    .items
                    .iter()
                    .any(|i| matches!(i, MountItem::Create { .. } | MountItem::Delete { .. })),
                "steady-state backspace must not create or delete any views"
            );
        }

        // Deleting back to empty and changing host/path
        type_into(&mut core, app_id_input, "");
        assert_inputs_stable(&mut core, "clear app_id");
        type_into(&mut core, host_input, "ghe.example.com");
        assert_inputs_stable(&mut core, "edit host");
        type_into(&mut core, pem_path_input, "~/Downloads/app.private-key.pem");
        assert_inputs_stable(&mut core, "edit pem_path");

        // Background snapshot refresh while modal remains open
        assert!(core.component_event(tick_trigger, EventKind::Press, &EventPayload::None));
        assert_inputs_stable(&mut core, "background snapshot tick");
    }

    #[test]
    fn scope_popover_reactively_updates_count_list_and_search_without_remounting_input() {
        use std::collections::HashMap;

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };

        #[derive(Default)]
        struct FixedTextEngine;

        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 8.0),
                    height: Points(18.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        fn make_ws(slug: &str) -> ForgeHubWorkspaceOption {
            ForgeHubWorkspaceOption {
                workspace_id: vibex_core::WorkspaceId::parse(format!("workspace_{slug}"))
                    .expect("workspace id"),
                project_name: slug.to_string(),
                display_path: format!("~/code/{slug}"),
                repo_full_name: Some(format!("org/{slug}")),
                git_branch: Some("main".to_string()),
                is_worktree: false,
            }
        }

        #[component]
        fn ScopePopoverHarness() -> impl IntoElement {
            let initial = Arc::new(ForgeHubSnapshot {
                workspace_id: Some(
                    vibex_core::WorkspaceId::parse("workspace_alpha").expect("workspace id"),
                ),
                available_workspaces: vec![make_ws("alpha"), make_ws("beta")].into(),
                ..Default::default()
            });
            let (bridge, _rx) = ForgeHubBridge::new(Arc::clone(&initial));
            let snapshot = signal(initial);
            let header_popover = signal(HeaderPopover::Scope);
            let scope_search = signal(String::new());
            let step = signal(0usize);
            let theme = ForgeTheme::from_snapshot(&ForgeHubSnapshot::default());

            view()
                .w_full()
                .h_full()
                .child(
                    // Hidden trigger advancing available_workspaces: 2 -> 3 -> 5 -> 6.
                    button().size(px(1.0)).on_press(move || {
                        let next_step = step.get_untracked() + 1;
                        step.set(next_step);
                        let next_list = match next_step {
                            1 => vec![make_ws("alpha"), make_ws("beta"), make_ws("gamma")],
                            2 => vec![
                                make_ws("alpha"),
                                make_ws("beta"),
                                make_ws("gamma"),
                                make_ws("delta"),
                                make_ws("epsilon"),
                            ],
                            _ => vec![
                                make_ws("alpha"),
                                make_ws("beta"),
                                make_ws("gamma"),
                                make_ws("delta"),
                                make_ws("epsilon"),
                                make_ws("zeta"),
                            ],
                        };
                        snapshot.update(|snap| {
                            let next = Arc::make_mut(snap);
                            next.revision += 1;
                            next.available_workspaces = next_list.into();
                        });
                    }),
                )
                .child(dynamic(move || {
                    let active = header_popover.get();
                    header::render_header_popover_overlay(
                        active,
                        snapshot,
                        ForgeHubLocale::En,
                        theme,
                        bridge.clone(),
                        header_popover,
                        scope_search,
                    )
                }))
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(1024.0),
                height: Points(768.0),
            },
        );
        let root = Root::new::<ScopePopoverHarness>(|| ());
        core.mount_root(&root);

        let mut mounted_texts: HashMap<NodeId, String> = HashMap::new();
        let mut mounted_inputs: Vec<NodeId> = Vec::new();
        let mut grow_trigger_id: Option<NodeId> = None;

        let apply_batch = |batch: Option<nsh_core::MountBatch>,
                           mounted_texts: &mut HashMap<NodeId, String>,
                           mounted_inputs: &mut Vec<NodeId>,
                           grow_trigger_id: &mut Option<NodeId>|
         -> (Vec<NodeId>, Vec<NodeId>) {
            let mut created_inputs = Vec::new();
            let mut deleted_inputs = Vec::new();
            if let Some(batch) = batch {
                for item in &batch.items {
                    match item {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => {
                            mounted_inputs.push(*id);
                            created_inputs.push(*id);
                        }
                        MountItem::Text { id, text, .. } => {
                            mounted_texts.insert(*id, text.text.clone());
                        }
                        MountItem::Delete { id } => {
                            mounted_texts.remove(id);
                            if let Some(pos) = mounted_inputs.iter().position(|x| x == id) {
                                mounted_inputs.remove(pos);
                                deleted_inputs.push(*id);
                            }
                        }
                        MountItem::Events { id, events }
                            if grow_trigger_id.is_none() && events.contains(EventKind::Press) =>
                        {
                            *grow_trigger_id = Some(*id);
                        }
                        _ => {}
                    }
                }
            }
            (created_inputs, deleted_inputs)
        };

        let has_text = |texts: &HashMap<NodeId, String>, needle: &str| {
            texts.values().any(|value| value == needle)
        };

        // Initial mount: 2 repositories, no search box yet.
        let initial_batch = core.commit();
        apply_batch(
            initial_batch,
            &mut mounted_texts,
            &mut mounted_inputs,
            &mut grow_trigger_id,
        );
        let grow_trigger = grow_trigger_id.expect("grow trigger mounted");
        assert!(has_text(&mounted_texts, "2"));
        assert!(has_text(&mounted_texts, "org/alpha"));
        assert!(has_text(&mounted_texts, "org/beta"));
        assert!(mounted_inputs.is_empty());

        // Step 1: grow 2 -> 3 while popover is open; count badge & list update reactively.
        assert!(core.component_event(grow_trigger, EventKind::Press, &EventPayload::None));
        apply_batch(
            core.commit(),
            &mut mounted_texts,
            &mut mounted_inputs,
            &mut grow_trigger_id,
        );
        assert!(has_text(&mounted_texts, "3"));
        assert!(!has_text(&mounted_texts, "2"));
        assert!(has_text(&mounted_texts, "org/gamma"));
        assert!(mounted_inputs.is_empty());

        // Step 2: grow 3 -> 5; count badge updates to 5 and search input appears reactively.
        assert!(core.component_event(grow_trigger, EventKind::Press, &EventPayload::None));
        let (created_inputs, deleted_inputs) = apply_batch(
            core.commit(),
            &mut mounted_texts,
            &mut mounted_inputs,
            &mut grow_trigger_id,
        );
        assert!(has_text(&mounted_texts, "5"));
        assert!(has_text(&mounted_texts, "org/delta"));
        assert!(has_text(&mounted_texts, "org/epsilon"));
        assert_eq!(created_inputs.len(), 1);
        assert!(deleted_inputs.is_empty());
        let search_input = created_inputs[0];

        // Step 3: typing into the search input must not recreate or delete the input node.
        for (idx, query) in ["a", "al", "alpha"].iter().enumerate() {
            assert!(core.component_event(
                search_input,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: (*query).into(),
                    count: (idx + 1) as u32,
                },
            ));
            let (created, deleted) = apply_batch(
                core.commit(),
                &mut mounted_texts,
                &mut mounted_inputs,
                &mut grow_trigger_id,
            );
            assert!(
                created.is_empty() && deleted.is_empty(),
                "typing `{query}` must not remount the search input"
            );
        }
        assert!(has_text(&mounted_texts, "org/alpha"));
        assert!(!has_text(&mounted_texts, "org/beta"));

        // Step 4: background workspace growth (5 -> 6) updates the count badge to 6 while
        // keeping the mounted search input intact (no focus loss).
        assert!(core.component_event(grow_trigger, EventKind::Press, &EventPayload::None));
        let (created, deleted) = apply_batch(
            core.commit(),
            &mut mounted_texts,
            &mut mounted_inputs,
            &mut grow_trigger_id,
        );
        assert!(has_text(&mounted_texts, "6"));
        assert!(
            created.is_empty() && deleted.is_empty(),
            "background workspace refresh must not remount the search input"
        );
        assert_eq!(mounted_inputs, vec![search_input]);
    }
}
