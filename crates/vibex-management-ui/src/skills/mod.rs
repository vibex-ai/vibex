//! Unified full-canvas Skills workspace: compact header + single-row filter/
//! search dock, 3-column precision workbench cards for both catalog discovery
//! and installed Skills, sticky breadcrumb detail views with framed identity
//! plates, inline SKILL.md editor, native import, and install review.

pub mod editor;
pub mod market;

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{ResourceDiscoveryStatus, Skill, SkillMarketSort, SkillStatus};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, SegmentItem, accent_cta_btn, bind_card_grid_reveal_slot,
    card_grid, card_grid_columns, centered_stage, danger_btn, empty_state, icons, markdown_view,
    muted_pill, pill_filter_bar, search_bar, search_bar_submit, secondary_btn, section_card,
    segmented_control, status_pill, tonal_tile, tonal_tooltip, workbench_breadcrumb_bar,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, SkillEditorDraftInit,
        format_epoch_ms_date, format_skill_content_summary, resource_market_icon_url,
        skill_draft_differs_from, skill_installed_repo_url, skill_market_icon_url_for_source_uri,
        skill_market_search_query, user_facing_tags,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, DetailSpecItem, ImportCandidateRow, MatrixAgentRow,
        STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH, agent_enablement_matrix_card,
        agent_logo_cluster, card_footer_meta_text, catalog_card_frame, catalog_card_skeleton,
        detail_identity_plate, facts_agents_summary, native_import_view, resource_mark_slot,
        reveal_block, toolbar_divider, workbench_section_header, workbench_toolbar_dock,
    },
};

/// Coarse route mode for the Skills workspace so overview search bars stay
/// stably mounted across catalog search & summary streaming updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillsRouteMode {
    Catalog,
    Installed,
    Editor,
    Import,
    InstallReview,
}

/// Local NSH Signals owned by the Skills workspace.
#[derive(Clone, Copy)]
pub struct SkillsLocalState {
    pub route_mode: Signal<SkillsRouteMode>,
    pub installed_search: Signal<String>,
    pub detail_id: Signal<Option<String>>,
    pub editor_nonce: Signal<u64>,
    pub draft_baseline: Signal<SkillEditorDraftInit>,
    pub draft_editing_id: Signal<Option<String>>,
    pub draft_name: Signal<String>,
    pub draft_description: Signal<String>,
    pub draft_body: Signal<String>,
    pub draft_error: Signal<Option<String>>,
    pub dirty: Signal<bool>,
    /// Authoritative host dirty flag mirrored from `SkillsSlice::dirty`.
    pub host_dirty: Signal<bool>,
    /// Last processed `SkillsSlice::pending_discard_nonce`.
    pub pending_discard_nonce: Signal<u64>,
    pub market_query_nonce: Signal<u64>,
    pub market_query: Signal<String>,
    pub install_nonce: Signal<u64>,
    pub install_agents: Signal<BTreeSet<String>>,
}

impl SkillsLocalState {
    pub fn init() -> Self {
        Self {
            route_mode: signal(SkillsRouteMode::Catalog),
            installed_search: signal(String::new()),
            detail_id: signal(None),
            editor_nonce: signal(0),
            draft_baseline: signal(SkillEditorDraftInit::default()),
            draft_editing_id: signal(None),
            draft_name: signal(String::new()),
            draft_description: signal(String::new()),
            draft_body: signal(String::new()),
            draft_error: signal(None),
            dirty: signal(false),
            host_dirty: signal(false),
            pending_discard_nonce: signal(0),
            market_query_nonce: signal(0),
            market_query: signal(String::new()),
            install_nonce: signal(0),
            install_agents: signal(BTreeSet::new()),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.route_mode.get() == SkillsRouteMode::Editor
            && (self.dirty.get() || self.host_dirty.get())
    }

    pub fn is_dirty_untracked(&self) -> bool {
        self.route_mode.get_untracked() == SkillsRouteMode::Editor
            && (self.dirty.get_untracked() || self.host_dirty.get_untracked())
    }

    pub fn current_draft(&self) -> SkillEditorDraftInit {
        SkillEditorDraftInit {
            editing_id: self.draft_editing_id.get_untracked(),
            name: self.draft_name.get_untracked(),
            description: self.draft_description.get_untracked(),
            body: self.draft_body.get_untracked(),
        }
    }

    pub fn sync_dirty(&self, bridge: &Arc<ManagementBridge>) {
        let baseline = self.draft_baseline.get_untracked();
        let current = self.current_draft();
        let next = skill_draft_differs_from(&baseline, &current);
        if self.dirty.get_untracked() != next || self.host_dirty.get_untracked() != next {
            self.dirty.set(next);
            self.host_dirty.set(next);
            bridge.send(ManagementCommand::SetSkillDirty { dirty: next });
        }
    }

    pub fn discard_draft(&self) {
        self.dirty.set(false);
        self.host_dirty.set(false);
    }

    pub fn active_editor_name(&self, snap: &ManagementSnapshot) -> Option<String> {
        let editing_id = self.draft_editing_id.get_untracked();
        let saved_name = editing_id.as_deref().and_then(|id| {
            snap.skills
                .skills
                .iter()
                .find(|s| s.id.as_str() == id)
                .map(|s| s.display_name.trim().to_string())
                .filter(|name| !name.is_empty())
        });
        let draft_name = {
            let current = self.draft_name.get_untracked();
            let trimmed = current.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        saved_name.or(draft_name)
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let skills = &snap.skills;
        let next_mode = if skills.editor_open {
            SkillsRouteMode::Editor
        } else if skills.import_open {
            SkillsRouteMode::Import
        } else if skills.market_open && skills.market_install_target.is_some() {
            SkillsRouteMode::InstallReview
        } else if skills.market_open {
            SkillsRouteMode::Catalog
        } else {
            SkillsRouteMode::Installed
        };
        if self.route_mode.get_untracked() != next_mode {
            self.route_mode.set(next_mode);
        }
        if !skills.editor_open {
            if self.dirty.get_untracked() {
                self.dirty.set(false);
            }
            if self.host_dirty.get_untracked() {
                self.host_dirty.set(false);
            }
        } else if self.host_dirty.get_untracked() != skills.dirty {
            self.host_dirty.set(skills.dirty);
        }
        if self.editor_nonce.get_untracked() != skills.editor_nonce {
            self.editor_nonce.set(skills.editor_nonce);
            self.draft_baseline.set(skills.editor_init.clone());
            self.draft_editing_id
                .set(skills.editor_init.editing_id.clone());
            self.draft_name.set(skills.editor_init.name.clone());
            self.draft_description
                .set(skills.editor_init.description.clone());
            self.draft_body.set(skills.editor_init.body.clone());
            self.draft_error.set(None);
            self.dirty.set(false);
        }

        if self.market_query_nonce.get_untracked() != skills.market_query_nonce {
            self.market_query_nonce.set(skills.market_query_nonce);
            self.market_query.set(skills.market_query_seed.clone());
        }

        if self.install_nonce.get_untracked() != skills.market_install_nonce {
            self.install_nonce.set(skills.market_install_nonce);
            self.install_agents
                .set(skills.market_install_agents.clone());
        }
    }
}

/// Filter installed Skills by case-insensitive search query.
pub fn filter_skills<'a>(skills: &'a [Skill], query: &str) -> Vec<&'a Skill> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return skills.iter().collect();
    }
    skills
        .iter()
        .filter(|s| {
            s.display_name.to_lowercase().contains(&q)
                || s.id.as_str().to_lowercase().contains(&q)
                || format!("{:?}", s.source_kind).to_lowercase().contains(&q)
                || format!("{:?}", s.scope_kind).to_lowercase().contains(&q)
                || s.tags.iter().any(|t| t.to_lowercase().contains(&q))
                || s.description
                    .as_deref()
                    .is_some_and(|d| d.to_lowercase().contains(&q))
                || s.source_uri
                    .as_deref()
                    .is_some_and(|u| u.to_lowercase().contains(&q))
                || s.content_preview
                    .as_deref()
                    .is_some_and(|p| p.to_lowercase().contains(&q))
        })
        .collect()
}

/// Live-snapshot Skills workbench router keeping overview search controls
/// stably mounted across catalog loading and summary streaming updates.
#[allow(clippy::too_many_arguments)]
pub fn render_skills_workbench_live(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    root_width: Signal<f32>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    dynamic(move || {
        let mode = local.route_mode.get();
        let detail_id = local.detail_id.get();

        match mode {
            SkillsRouteMode::Editor => {
                return bind_card_grid_reveal_slot(
                    view().size_full().child(editor::render_skill_editor_live(
                        snap_sig,
                        local,
                        confirm_modal,
                        locale,
                        theme,
                        bridge.clone(),
                    )),
                    0,
                )
                .into_element();
            }
            SkillsRouteMode::Import | SkillsRouteMode::InstallReview => {
                let b = bridge.clone();
                return bind_card_grid_reveal_slot(
                    view().size_full().child(dynamic(move || {
                        let snap = snap_sig.get();
                        let w = root_width.get();
                        render_skills_workbench(snap, local, confirm_modal, w, theme, b.clone())
                    })),
                    0,
                )
                .into_element();
            }
            SkillsRouteMode::Installed if detail_id.is_some() => {
                let b = bridge.clone();
                return bind_card_grid_reveal_slot(
                    view().size_full().child(dynamic(move || {
                        let snap = snap_sig.get();
                        let w = root_width.get();
                        render_skills_workbench(snap, local, confirm_modal, w, theme, b.clone())
                    })),
                    0,
                )
                .into_element();
            }
            SkillsRouteMode::Catalog | SkillsRouteMode::Installed => {}
        }

        let in_catalog = mode == SkillsRouteMode::Catalog;
        let b_import = bridge.clone();
        let b_new = bridge.clone();

        let header_slot = dynamic(move || {
            let snap = snap_sig.get();
            let installed_count = snap.skills.skills.len();
            let summary = Some(if installed_count > 0 {
                locale.tr_fmt(
                    "{n} installed · reusable SKILL.md bundles",
                    "已安装 {n} 个 · 可复用 SKILL.md 指令包",
                    "已安裝 {n} 個 · 可重複使用 SKILL.md 指令包",
                    &[("n", installed_count.to_string())],
                )
            } else {
                locale
                    .tr(
                        "Reusable SKILL.md instruction bundles synced across Agents",
                        "跨 Agent 复用的 SKILL.md 能力与指令集",
                        "跨 Agent 重複使用的 SKILL.md 能力與指令集",
                    )
                    .to_string()
            });
            let bi = b_import.clone();
            let bn = b_new.clone();
            workbench_section_header(
                locale.tr("Skills", "Skills", "Skills"),
                summary,
                vec![
                    view()
                        .tooltip(tonal_tooltip(
                            locale.tr("Import existing Skills", "导入现有 Skill", "匯入現有 Skill"),
                            theme,
                        ))
                        .child(secondary_btn(
                            locale.tr("Import", "导入", "匯入"),
                            Some(icons::import()),
                            false,
                            false,
                            30.0,
                            theme,
                            move || bi.send(ManagementCommand::OpenSkillImport),
                        ))
                        .into_element(),
                    accent_cta_btn(
                        locale.tr("New Skill", "新建 Skill", "新增 Skill"),
                        Some(icons::plus()),
                        false,
                        30.0,
                        theme,
                        move || bn.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
                    ),
                ],
                theme,
            )
            .into_element()
        });

        let b_space = bridge.clone();
        let b_sort = bridge.clone();
        let left_controls = dynamic(move || {
            let snap = snap_sig.get();
            let installed_count = snap.skills.skills.len();
            let installed_label = if installed_count > 0 {
                format!(
                    "{} {}",
                    locale.tr("Installed", "已安装", "已安裝"),
                    installed_count
                )
            } else {
                locale.tr("Installed", "已安装", "已安裝").to_string()
            };
            let active_space = if in_catalog { 0 } else { 1 };
            let bs = b_space.clone();
            let space_switcher = segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Catalog", "目录", "目錄")),
                    SegmentItem::text(installed_label),
                ],
                active_space,
                false,
                32.0,
                false,
                theme,
                move |idx| {
                    local.detail_id.set(None);
                    if idx == 0 {
                        bs.send(ManagementCommand::OpenSkillMarket);
                    } else {
                        bs.send(ManagementCommand::CloseSkillMarket);
                    }
                },
            );

            if !in_catalog {
                return space_switcher;
            }

            let raw = local.market_query.get();
            let trimmed_len = raw.trim().chars().count();
            let sort_inline: AnyElement = if skill_market_search_query(&raw).is_some() {
                muted_pill(locale.tr("Relevance", "按相关性", "依相關性"), false, theme)
                    .into_element()
            } else {
                let sort_id = match snap.skills.market_sort {
                    SkillMarketSort::Recommended => "recommended",
                    SkillMarketSort::Installs => "installs",
                };
                let cb = b_sort.clone();
                let mut row = view()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(pill_filter_bar(
                        vec![
                            FilterChipItem::new(
                                "recommended",
                                locale.tr("Recommended", "推荐", "推薦"),
                            ),
                            FilterChipItem::new(
                                "installs",
                                locale.tr("Most installed", "最多安装", "最多安裝"),
                            ),
                        ],
                        sort_id,
                        theme,
                        move |id| {
                            let next = if id == "installs" {
                                SkillMarketSort::Installs
                            } else {
                                SkillMarketSort::Recommended
                            };
                            cb.send(ManagementCommand::SetSkillMarketSort { sort: next });
                        },
                    ));
                if trimmed_len == 1 {
                    row = row.child(
                        text(locale.tr(
                            "Type at least 2 characters",
                            "至少输入 2 个字符搜索",
                            "至少輸入 2 個字元搜尋",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    );
                }
                row.into_element()
            };

            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(space_switcher)
                .child(toolbar_divider(theme))
                .child(sort_inline)
                .into_element()
        })
        .into_element();

        // Stably mounted search control — never unmounted during catalog searches.
        let search_control: AnyElement = if in_catalog {
            let b_change = bridge.clone();
            let b_submit = bridge.clone();
            view()
                .w(px(252.0))
                .flex_shrink_0()
                .child(search_bar_submit(
                    local.market_query,
                    locale.tr(
                        "Search Skills catalog",
                        "搜索 Skills 目录",
                        "搜尋 Skills 目錄",
                    ),
                    false,
                    32.0,
                    theme,
                    move |val| {
                        b_change.send(ManagementCommand::SkillMarketQueryChanged {
                            query: val,
                            immediate: false,
                        });
                    },
                    move |val| {
                        b_submit.send(ManagementCommand::SkillMarketQueryChanged {
                            query: val,
                            immediate: true,
                        });
                    },
                ))
                .into_element()
        } else {
            view()
                .w(px(252.0))
                .flex_shrink_0()
                .child(search_bar(
                    local.installed_search,
                    locale.tr("Filter installed", "筛选已安装", "篩選已安裝"),
                    false,
                    32.0,
                    theme,
                    move |val| local.installed_search.set(val),
                ))
                .into_element()
        };

        let toolbar_dock = workbench_toolbar_dock(left_controls, search_control);

        let b_body = bridge.clone();
        let main_body = dynamic(move || {
            let snap = snap_sig.get();
            let width = root_width.get();
            let grid_inner_width =
                (width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
            let columns = card_grid_columns(grid_inner_width);
            if in_catalog {
                market::render_skills_market_content(&snap, columns, theme, b_body.clone())
            } else {
                render_skills_installed_list(&snap, local, columns, theme, b_body.clone())
            }
        });

        let stage_content = view()
            .w_full()
            .pt(px(22.0))
            .pb(px(48.0))
            .flex_col()
            .gap(px(16.0))
            .child(header_slot)
            .child(toolbar_dock)
            .child(view().w_full().pt(px(2.0)).child(main_body));

        scroll()
            .size_full()
            .min_h(px(0.0))
            .child(centered_stage(
                WORKBENCH_STAGE_MAX_WIDTH,
                STAGE_HORIZONTAL_PADDING,
                stage_content,
            ))
            .into_element()
    })
    .into_element()
}

/// Top-level single-canvas Skills workbench router.
pub fn render_skills_workbench(
    snap: Arc<ManagementSnapshot>,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if snap.skills.editor_open {
        return editor::render_skill_editor(&snap, local, confirm_modal, theme, bridge);
    }
    if snap.skills.import_open {
        return render_skills_import(&snap, theme, bridge);
    }
    if snap.skills.market_open
        && let Some(target) = snap.skills.market_install_target.clone()
    {
        return market::render_skill_install_review(&snap, target, local, theme, bridge);
    }

    dynamic(move || {
        if !snap.skills.market_open
            && let Some(detail_id) = local.detail_id.get()
            && let Some(skill) = snap
                .skills
                .skills
                .iter()
                .find(|s| s.id.as_str() == detail_id.as_str())
        {
            return render_skill_detail(&snap, skill, local, confirm_modal, theme, bridge.clone());
        }
        render_skills_canvas(&snap, local, workbench_width, theme, bridge.clone())
    })
    .into_element()
}

fn render_skills_canvas(
    snap: &ManagementSnapshot,
    local: SkillsLocalState,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let in_catalog = snap.skills.market_open;
    let grid_inner_width =
        (workbench_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(grid_inner_width);

    let b_import = bridge.clone();
    let b_new = bridge.clone();

    let installed_count = snap.skills.skills.len();
    let summary = Some(if installed_count > 0 {
        locale.tr_fmt(
            "{n} installed · reusable SKILL.md bundles",
            "已安装 {n} 个 · 可复用 SKILL.md 指令包",
            "已安裝 {n} 個 · 可重複使用 SKILL.md 指令包",
            &[("n", installed_count.to_string())],
        )
    } else {
        locale
            .tr(
                "Reusable SKILL.md instruction bundles synced across Agents",
                "跨 Agent 复用的 SKILL.md 能力与指令集",
                "跨 Agent 重複使用的 SKILL.md 能力與指令集",
            )
            .to_string()
    });

    let header_row = workbench_section_header(
        locale.tr("Skills", "Skills", "Skills"),
        summary,
        vec![
            view()
                .tooltip(tonal_tooltip(
                    locale.tr("Import existing Skills", "导入现有 Skill", "匯入現有 Skill"),
                    theme,
                ))
                .child(secondary_btn(
                    locale.tr("Import", "导入", "匯入"),
                    Some(icons::import()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_import.send(ManagementCommand::OpenSkillImport),
                ))
                .into_element(),
            accent_cta_btn(
                locale.tr("New Skill", "新建 Skill", "新增 Skill"),
                Some(icons::plus()),
                false,
                30.0,
                theme,
                move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
            ),
        ],
        theme,
    );

    let installed_label = if installed_count > 0 {
        format!(
            "{} {}",
            locale.tr("Installed", "已安装", "已安裝"),
            installed_count
        )
    } else {
        locale.tr("Installed", "已安装", "已安裝").to_string()
    };
    let active_space = if in_catalog { 0 } else { 1 };
    let b_space = bridge.clone();
    let space_switcher = segmented_control(
        vec![
            SegmentItem::text(locale.tr("Catalog", "目录", "目錄")),
            SegmentItem::text(installed_label),
        ],
        active_space,
        false,
        32.0,
        false,
        theme,
        move |idx| {
            local.detail_id.set(None);
            if idx == 0 {
                b_space.send(ManagementCommand::OpenSkillMarket);
            } else {
                b_space.send(ManagementCommand::CloseSkillMarket);
            }
        },
    );

    let search_control: AnyElement = if in_catalog {
        let b_change = bridge.clone();
        let b_submit = bridge.clone();
        view()
            .w(px(252.0))
            .flex_shrink_0()
            .child(search_bar_submit(
                local.market_query,
                locale.tr(
                    "Search Skills catalog",
                    "搜索 Skills 目录",
                    "搜尋 Skills 目錄",
                ),
                false,
                32.0,
                theme,
                move |val| {
                    b_change.send(ManagementCommand::SkillMarketQueryChanged {
                        query: val,
                        immediate: false,
                    });
                },
                move |val| {
                    b_submit.send(ManagementCommand::SkillMarketQueryChanged {
                        query: val,
                        immediate: true,
                    });
                },
            ))
            .into_element()
    } else {
        view()
            .w(px(252.0))
            .flex_shrink_0()
            .child(search_bar(
                local.installed_search,
                locale.tr("Filter installed", "筛选已安装", "篩選已安裝"),
                false,
                32.0,
                theme,
                move |val| local.installed_search.set(val),
            ))
            .into_element()
    };

    let left_controls: AnyElement = if in_catalog {
        let b_sort = bridge.clone();
        let active_sort = snap.skills.market_sort;
        let sort_inline = dynamic(move || {
            let raw = local.market_query.get();
            let trimmed_len = raw.trim().chars().count();
            if skill_market_search_query(&raw).is_some() {
                return muted_pill(locale.tr("Relevance", "按相关性", "依相關性"), false, theme)
                    .into_element();
            }
            let sort_id = match active_sort {
                SkillMarketSort::Recommended => "recommended",
                SkillMarketSort::Installs => "installs",
            };
            let cb = b_sort.clone();
            let mut row = view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(pill_filter_bar(
                    vec![
                        FilterChipItem::new(
                            "recommended",
                            locale.tr("Recommended", "推荐", "推薦"),
                        ),
                        FilterChipItem::new(
                            "installs",
                            locale.tr("Most installed", "最多安装", "最多安裝"),
                        ),
                    ],
                    sort_id,
                    theme,
                    move |id| {
                        let next = if id == "installs" {
                            SkillMarketSort::Installs
                        } else {
                            SkillMarketSort::Recommended
                        };
                        cb.send(ManagementCommand::SetSkillMarketSort { sort: next });
                    },
                ));
            if trimmed_len == 1 {
                row = row.child(
                    text(locale.tr(
                        "Type 2+ chars to search",
                        "至少输入 2 个字符搜索",
                        "至少輸入 2 個字元搜尋",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
            }
            row.into_element()
        });

        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(space_switcher)
            .child(toolbar_divider(theme))
            .child(sort_inline)
            .into_element()
    } else {
        space_switcher
    };

    let toolbar_dock = workbench_toolbar_dock(left_controls, search_control);

    let main_body = if in_catalog {
        market::render_skills_market_content(snap, columns, theme, bridge)
    } else {
        render_skills_installed_list(snap, local, columns, theme, bridge)
    };

    let stage_content = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(16.0))
        .child(header_row)
        .child(toolbar_dock)
        .child(view().w_full().pt(px(2.0)).child(main_body));

    scroll()
        .size_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage_content,
        ))
        .into_element()
}

fn render_skills_installed_list(
    snap: &ManagementSnapshot,
    local: SkillsLocalState,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let snap = snap.clone();

    dynamic(move || {
        let query = local.installed_search.get();
        let skills = &snap.skills;

        if skills.loading && skills.skills.is_empty() {
            let skeletons: Vec<AnyElement> =
                (0..3).map(|_| catalog_card_skeleton(theme)).collect();
            return card_grid(skeletons, columns, 16.0).into_element();
        }

        let filtered = filter_skills(&skills.skills, &query);
        if filtered.is_empty() {
            if skills.skills.is_empty() {
                let b_catalog = bridge.clone();
                let b_new = bridge.clone();
                let cta = view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(accent_cta_btn(
                        locale.tr("Browse catalog", "浏览目录", "瀏覽目錄"),
                        None,
                        false,
                        32.0,
                        theme,
                        move || b_catalog.send(ManagementCommand::OpenSkillMarket),
                    ))
                    .child(secondary_btn(
                        locale.tr("New Skill", "新建 Skill", "新增 Skill"),
                        Some(icons::plus()),
                        false,
                        false,
                        32.0,
                        theme,
                        move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
                    ))
                    .into_element();

                return reveal_block(
                    empty_state(
                        icons::sparkles(),
                        locale.tr("No Skills installed", "尚未安装 Skill", "尚未安裝 Skill"),
                        Some(
                            locale
                                .tr(
                                    "Browse the catalog to preview and install published Skills, import from local agents, or author your own.",
                                    "可从目录预览并安装公开 Skill、导入本地 Agent 已有技能，或手动创建自定义 SKILL.md。",
                                    "可從目錄預覽並安裝公開 Skill、匯入本機 Agent 已有技能，或手動建立自訂 SKILL.md。",
                                )
                                .to_string(),
                        ),
                        Some(cta),
                        theme,
                    ),
                    2,
                );
            }

            let clear_cta = secondary_btn(
                locale.tr("Clear filter", "清除筛选", "清除篩選"),
                None,
                false,
                false,
                30.0,
                theme,
                move || local.installed_search.set(String::new()),
            );
            return reveal_block(
                empty_state(
                    icons::sparkles(),
                    locale.tr(
                        "No matching Skills",
                        "未找到匹配的 Skill",
                        "未找到符合的 Skill",
                    ),
                    Some(
                        locale
                            .tr(
                                "Try another search query or clear the current filter.",
                                "请尝试其他搜索词或清除当前筛选。",
                                "請嘗試其他搜尋詞或清除目前篩選。",
                            )
                            .to_string(),
                    ),
                    Some(clear_cta),
                    theme,
                ),
                2,
            );
        }

        let cards: Vec<AnyElement> = filtered
            .iter()
            .map(|skill| render_skill_installed_card(&snap, skill, local, theme, bridge.clone()))
            .collect();
        card_grid(cards, columns, 16.0).into_element()
    })
    .into_element()
}

fn render_skill_installed_card(
    snap: &ManagementSnapshot,
    skill: &Skill,
    local: SkillsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let id = skill.id.as_str().to_string();
    let enabled_agents: Vec<String> = skill
        .agent_matrix
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.agent_id.as_str().to_string())
        .collect();

    let icon_uri = resource_market_icon_url(&skill.tags)
        .and_then(|url| snap.market_icons.get(url))
        .or_else(|| {
            skill
                .source_uri
                .as_deref()
                .and_then(skill_market_icon_url_for_source_uri)
                .and_then(|url| snap.market_icons.get(&url))
        })
        .map(String::as_str);

    let status_tone = match skill.status {
        SkillStatus::Enabled => theme.success,
        SkillStatus::Disabled => theme.fg_muted,
    };

    let mut body = view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(40.0))
        .flex_col()
        .gap(px(6.0));
    if let Some(desc) = skill
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body = body.child(
            text(desc.to_string())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .text_color(theme.fg_secondary)
                .truncate(),
        );
    }
    if !enabled_agents.is_empty() {
        body = body.child(agent_logo_cluster(&enabled_agents, &snap.agents, theme));
    } else {
        body = body.child(
            text(locale.tr("No agents enabled", "未分配给 Agent", "未分配給 Agent"))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    let footer_meta = card_footer_meta_text(
        format!(
            "{} · {}",
            i18n::skill_source_kind_label(skill.source_kind, locale),
            i18n::skill_scope_label(skill.scope_kind, locale),
        ),
        false,
        None,
        theme,
    );

    let status_el = status_pill(
        i18n::skill_status_label(skill.status, locale),
        status_tone,
        true,
        theme,
    )
    .into_element();

    let icon = resource_mark_slot(icon_uri, icons::sparkles(), 36.0, theme).into_element();
    let id_click = id;
    catalog_card_frame(
        icon,
        skill.display_name.clone(),
        None,
        None,
        None,
        body.into_element(),
        footer_meta,
        status_el,
        theme,
        move || {
            local.detail_id.set(Some(id_click.clone()));
            bridge.send(ManagementCommand::SelectSkill {
                id: id_click.clone(),
            });
        },
    )
}

fn render_skills_import(
    snap: &ManagementSnapshot,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let discovering = snap.skills.busy_action.as_deref() == Some("discover");
    let busy_import = snap
        .skills
        .busy_action
        .as_deref()
        .is_some_and(|a| a == "import" || a.starts_with("import:"));
    let rows: Vec<ImportCandidateRow> = snap
        .skills
        .discovery
        .as_ref()
        .map(|resp| {
            resp.discoveries
                .iter()
                .map(|d| {
                    let detail = d.description.clone().or_else(|| {
                        d.diagnostics
                            .first()
                            .map(|m| format!("{}: {}", m.key, m.value))
                    });
                    ImportCandidateRow {
                        discovery_id: d.discovery_id.clone(),
                        display_name: d.display_name.clone(),
                        source_agent: d.source_agent_id.as_str().to_string(),
                        source_path: d.source_path.clone(),
                        status: d.status,
                        detail,
                        can_import: d.status == ResourceDiscoveryStatus::Importable,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let b_back = bridge.clone();
    let b_detect = bridge.clone();
    let b_import = bridge;

    native_import_view(
        locale.tr("Skills", "Skills", "Skills"),
        locale.tr("Import existing Skills", "导入现有 Skill", "匯入現有 Skill"),
        locale.tr(
            "Bring Skills already installed in local agents into Vibex.",
            "将本地其他 Agent 已安装的 Skill 导入 Vibex 统一管理。",
            "將本地其他 Agent 已安裝的 Skill 匯入 Vibex 統一管理。",
        ),
        discovering,
        busy_import,
        rows,
        locale,
        theme,
        move || b_back.send(ManagementCommand::CloseSkillImport),
        move || b_detect.send(ManagementCommand::DiscoverSkills),
        move |discovery_id| b_import.send(ManagementCommand::ImportSkillDiscovery { discovery_id }),
    )
}

fn render_skill_detail(
    snap: &ManagementSnapshot,
    skill: &Skill,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let skill_id = skill.id.as_str().to_string();
    let busy = snap.skills.busy_action.is_some();
    let validating =
        snap.skills.busy_action.as_deref() == Some(format!("validate:{skill_id}").as_str());
    let status_tone = match skill.status {
        SkillStatus::Enabled => theme.success,
        SkillStatus::Disabled => theme.fg_muted,
    };

    let icon_uri = resource_market_icon_url(&skill.tags)
        .and_then(|url| snap.market_icons.get(url))
        .or_else(|| {
            skill
                .source_uri
                .as_deref()
                .and_then(skill_market_icon_url_for_source_uri)
                .and_then(|url| snap.market_icons.get(&url))
        })
        .map(String::as_str);

    let enabled_agent_ids: Vec<String> = skill
        .agent_matrix
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.agent_id.as_str().to_string())
        .collect();

    let id_edit = skill_id.clone();
    let b_edit = bridge.clone();
    let id_val = skill_id.clone();
    let b_val = bridge.clone();
    let id_del = skill_id.clone();
    let name_del = skill.display_name.clone();

    let mut bar_actions: Vec<AnyElement> = Vec::new();
    if let Some(repo_url) = skill_installed_repo_url(skill.source_uri.as_deref()) {
        let tip = repo_url.clone();
        let b_repo = bridge.clone();
        bar_actions.push(
            view()
                .tooltip(tonal_tooltip(tip, theme))
                .child(secondary_btn(
                    locale.tr("Repository", "源码仓库", "原始碼倉庫"),
                    Some(icons::external_link()),
                    false,
                    false,
                    28.0,
                    theme,
                    move || {
                        b_repo.send(ManagementCommand::OpenExternalUrl {
                            url: repo_url.clone(),
                        })
                    },
                ))
                .into_element(),
        );
    }
    bar_actions.extend([
        secondary_btn(
            locale.tr("Edit", "编辑", "編輯"),
            Some(icons::pencil()),
            busy,
            false,
            28.0,
            theme,
            move || {
                b_edit.send(ManagementCommand::OpenSkillEditor {
                    skill_id: Some(id_edit.clone()),
                })
            },
        ),
        secondary_btn(
            if validating {
                locale.tr("Validating", "验证中", "驗證中")
            } else {
                locale.tr("Validate", "验证", "驗證")
            },
            Some(icons::activity()),
            busy,
            false,
            28.0,
            theme,
            move || b_val.send(ManagementCommand::ValidateSkill { id: id_val.clone() }),
        ),
        danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            Some(icons::trash()),
            false,
            busy,
            28.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteSkill {
                    id: id_del.clone(),
                    name: name_del.clone(),
                }));
            },
        ),
    ]);

    let bar = workbench_breadcrumb_bar(
        locale.tr("Skills", "Skills", "Skills"),
        skill.display_name.clone(),
        Some(
            status_pill(
                i18n::skill_status_label(skill.status, locale),
                status_tone,
                true,
                theme,
            )
            .into_element(),
        ),
        bar_actions,
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || local.detail_id.set(None),
    );

    let body_text = skill
        .body
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            skill
                .content_preview
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        });

    let origin_fact = skill
        .source_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_prefix("market:").unwrap_or(s))
        .unwrap_or_else(|| locale.tr("Local", "本地", "本機"));

    let mut specs = vec![
        DetailSpecItem::custom(
            locale.tr("Agents", "启用 Agent", "啟用 Agent"),
            facts_agents_summary(&enabled_agent_ids, &snap.agents, locale, theme),
        ),
        DetailSpecItem::text(
            locale.tr("Source", "来源", "來源"),
            i18n::skill_source_kind_label(skill.source_kind, locale),
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Scope", "作用域", "作用域"),
            i18n::skill_scope_label(skill.scope_kind, locale),
            false,
            theme,
        ),
    ];

    if let Some(content_summary) =
        body_text.and_then(|content| format_skill_content_summary(content, locale))
    {
        specs.push(DetailSpecItem::text(
            locale.tr("Content", "文档体量", "文件體量"),
            content_summary,
            false,
            theme,
        ));
    }

    specs.push(DetailSpecItem::text(
        locale.tr("Origin", "源标识", "來源識別"),
        origin_fact,
        true,
        theme,
    ));

    if let Some(updated) = format_epoch_ms_date(skill.updated_at_ms) {
        specs.push(DetailSpecItem::text(
            locale.tr("Updated", "更新日期", "更新日期"),
            updated,
            false,
            theme,
        ));
    }

    let tags = user_facing_tags(&skill.tags);
    if !tags.is_empty() {
        specs.push(DetailSpecItem::text(
            locale.tr("Tags", "标签", "標籤"),
            tags.join(" · "),
            false,
            theme,
        ));
    }

    let identity_plate = detail_identity_plate(
        resource_mark_slot(icon_uri, icons::sparkles(), 48.0, theme).into_element(),
        skill.display_name.clone(),
        None,
        Some(format!(
            "{} · {}",
            i18n::skill_source_kind_label(skill.source_kind, locale),
            i18n::skill_scope_label(skill.scope_kind, locale),
        )),
        skill.description.clone(),
        specs,
        theme,
    );

    let mut stage = view()
        .w_full()
        .pt(px(20.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(18.0))
        .child(identity_plate);

    let matrix_rows: Vec<MatrixAgentRow> = snap
        .agents
        .iter()
        .filter(|a| a.added)
        .map(|agent| {
            let entry = skill
                .agent_matrix
                .iter()
                .find(|m| m.agent_id.as_str() == agent.id);
            MatrixAgentRow {
                agent_id: agent.id.clone(),
                display_name: agent.display_name.clone(),
                brand_identity: agent.brand_identity.clone(),
                enabled: entry.is_some_and(|e| e.enabled),
                source_kind: entry.map(|e| e.source_kind),
            }
        })
        .collect();

    let id_one = skill_id.clone();
    let b_one = bridge.clone();
    let id_all = skill_id;
    let b_all = bridge.clone();

    stage = stage.child(agent_enablement_matrix_card(
        matrix_rows,
        busy,
        locale,
        theme,
        move |agent_id, enabled| {
            b_one.send(ManagementCommand::SetSkillAgentEnabled {
                id: id_one.clone(),
                agent_id,
                enabled,
            });
        },
        move |enabled| {
            b_all.send(ManagementCommand::SetSkillAllAgentsEnabled {
                id: id_all.clone(),
                enabled,
            });
        },
    ));

    if let Some(markdown) = body_text {
        let b_md = bridge;
        stage = stage.child(section_card(
            Some(locale.tr(
                "Instructions (SKILL.md)",
                "技能说明（SKILL.md）",
                "技能說明（SKILL.md）",
            )),
            Some(locale.tr(
                "Delivered as Markdown instructions to enabled agents without spawning background processes.",
                "作为 Markdown 指令集同步给已启用的 Agent，不启动额外后台进程。",
                "作為 Markdown 指令集同步給已啟用的 Agent，不啟動額外背景處理程序。",
            )),
            None,
            vec![
                tonal_tile(theme)
                    .w_full()
                    .min_h(px(320.0))
                    .p(px(18.0))
                    .child(markdown_view(
                        markdown.to_string(),
                        "",
                        theme,
                        move |url| b_md.send(ManagementCommand::OpenExternalUrl { url }),
                    ))
                    .into_element(),
            ],
            theme,
        ));
    }

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .w_full()
        .child(bar)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    stage,
                )),
        )
        .into_element()
}
