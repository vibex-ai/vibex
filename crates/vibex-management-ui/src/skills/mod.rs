//! Skills single-canvas workspace: discovery-first catalog & calm grouped
//! management list for installed Skills, open-canvas detail hero with 4-column
//! facts strip and asymmetric 2-column inspector, inline SKILL.md editor,
//! native import, and install review.

pub mod editor;
pub mod market;

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{ResourceDiscoveryStatus, Skill, SkillMarketSort, SkillStatus};
use vibex_nsh_ui::{
    FactItem, FilterChipItem, NshTheme, SegmentItem, accent_cta_btn, card_grid, card_grid_columns,
    centered_stage, danger_btn, empty_state, facts_strip, grouped_list_card, icons, kv_row,
    markdown_view, muted_pill, pill_filter_bar, quiet_back_btn, search_bar, search_bar_submit,
    secondary_btn, section_card, segmented_control, status_pill, tonal_tile, tonal_tooltip,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, resource_market_icon_url,
        skill_market_icon_url_for_source_uri, skill_market_search_query,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, ImportCandidateRow, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        WORKBENCH_STAGE_MAX_WIDTH, agent_enablement_matrix_card, agent_logo_cluster,
        asymmetric_detail_columns, catalog_card_skeleton, catalog_identity_tile,
        detail_hero_header, facts_agents_summary, inspector_card, inspector_note_row,
        installed_list_row, native_import_view, validation_result_banner,
    },
};

/// Local NSH Signals owned by the Skills workspace.
#[derive(Clone, Copy)]
pub struct SkillsLocalState {
    pub installed_search: Signal<String>,
    pub detail_id: Signal<Option<String>>,
    pub market_expanded_group: Signal<Option<&'static str>>,
    pub editor_nonce: Signal<u64>,
    pub draft_editing_id: Signal<Option<String>>,
    pub draft_name: Signal<String>,
    pub draft_description: Signal<String>,
    pub draft_body: Signal<String>,
    pub draft_error: Signal<Option<String>>,
    pub market_query_nonce: Signal<u64>,
    pub market_query: Signal<String>,
    pub install_nonce: Signal<u64>,
    pub install_agents: Signal<BTreeSet<String>>,
}

impl SkillsLocalState {
    pub fn init() -> Self {
        Self {
            installed_search: signal(String::new()),
            detail_id: signal(None),
            market_expanded_group: signal(None),
            editor_nonce: signal(0),
            draft_editing_id: signal(None),
            draft_name: signal(String::new()),
            draft_description: signal(String::new()),
            draft_body: signal(String::new()),
            draft_error: signal(None),
            market_query_nonce: signal(0),
            market_query: signal(String::new()),
            install_nonce: signal(0),
            install_agents: signal(BTreeSet::new()),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let skills = &snap.skills;
        if self.editor_nonce.get_untracked() != skills.editor_nonce {
            self.editor_nonce.set(skills.editor_nonce);
            self.draft_editing_id
                .set(skills.editor_init.editing_id.clone());
            self.draft_name.set(skills.editor_init.name.clone());
            self.draft_description
                .set(skills.editor_init.description.clone());
            self.draft_body.set(skills.editor_init.body.clone());
            self.draft_error.set(None);
        }

        if self.market_query_nonce.get_untracked() != skills.market_query_nonce {
            self.market_query_nonce.set(skills.market_query_nonce);
            self.market_query.set(skills.market_query_seed.clone());
            self.market_expanded_group.set(None);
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

/// Top-level single-canvas Skills workbench router.
pub fn render_skills_workbench(
    snap: ManagementSnapshot,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if snap.skills.editor_open {
        return editor::render_skill_editor(&snap, local, theme, bridge);
    }
    if snap.skills.import_open {
        return render_skills_import(&snap, theme, bridge);
    }
    if snap.skills.market_open
        && let Some(target) = snap.skills.market_install_target.clone()
    {
        return market::render_skill_install_review(
            &snap,
            target,
            local,
            workbench_width,
            theme,
            bridge,
        );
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
            return render_skill_detail(
                &snap,
                skill,
                local,
                confirm_modal,
                workbench_width,
                theme,
                bridge.clone(),
            );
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

    // Tier 1: Calm page header
    let header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            text(locale.tr("Skills", "Skills", "Skills"))
                .text_size(px(24.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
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
                        )),
                )
                .child(secondary_btn(
                    locale.tr("Add", "添加", "新增"),
                    Some(icons::plus()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
                )),
        );

    // Tier 2: Spring-sliding space switcher (Discover | Installed N) + Search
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
    let b_space = bridge.clone();
    let space_switcher = segmented_control(
        vec![
            SegmentItem::text(locale.tr("Discover", "发现", "探索")),
            SegmentItem::text(installed_label),
        ],
        active_space,
        false,
        32.0,
        false,
        theme,
        move |idx| {
            local.detail_id.set(None);
            local.market_expanded_group.set(None);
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
            .w(px(264.0))
            .flex_shrink_0()
            .child(search_bar_submit(
                local.market_query,
                locale.tr("Search Skills", "搜索 Skills", "搜尋 Skills"),
                false,
                32.0,
                theme,
                move |val| {
                    local.market_expanded_group.set(None);
                    b_change.send(ManagementCommand::SkillMarketQueryChanged {
                        query: val,
                        immediate: false,
                    });
                },
                move |val| {
                    local.market_expanded_group.set(None);
                    b_submit.send(ManagementCommand::SkillMarketQueryChanged {
                        query: val,
                        immediate: true,
                    });
                },
            ))
            .into_element()
    } else {
        view()
            .w(px(264.0))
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

    let control_bar = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(space_switcher)
        .child(search_control);

    // Tier 3: Sort / filter pills in Discover
    let sort_bar: Option<AnyElement> = in_catalog.then(|| {
        let b_sort = bridge.clone();
        let active_sort = snap.skills.market_sort;
        dynamic(move || {
            let raw = local.market_query.get();
            let trimmed_len = raw.trim().chars().count();
            if skill_market_search_query(&raw).is_some() {
                return view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .child(muted_pill(
                        locale.tr("Ranked by relevance", "按相关性排序", "依相關性排序"),
                        false,
                        theme,
                    ))
                    .into_element();
            }
            let sort_id = match active_sort {
                SkillMarketSort::Recommended => "recommended",
                SkillMarketSort::Installs => "installs",
            };
            let cb = b_sort.clone();
            let mut row = view()
                .w_full()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(10.0))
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
                        local.market_expanded_group.set(None);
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
                        "Type 2+ characters to search",
                        "至少输入 2 个字符开始搜索",
                        "至少輸入 2 個字元開始搜尋",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
            }
            row.into_element()
        })
        .into_element()
    });

    let main_body = if in_catalog {
        market::render_skills_market_content(snap, local, columns, theme, bridge)
    } else {
        render_skills_installed_list(snap, local, columns, theme, bridge)
    };

    let stage_content = view()
        .w_full()
        .pt(px(28.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(16.0))
        .child(header_row)
        .child(control_bar)
        .children(sort_bar)
        .child(view().w_full().pt(px(4.0)).child(main_body));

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
            return card_grid(skeletons, columns, 12.0).into_element();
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
                        locale.tr("Browse directory", "浏览发现", "瀏覽探索"),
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

                return empty_state(
                    icons::sparkles(),
                    locale.tr("No Skills installed", "尚未安装 Skill", "尚未安裝 Skill"),
                    Some(
                        locale
                            .tr(
                                "Browse the catalog to preview and install published Skills, import from local agents, or author your own.",
                                "可从发现页预览并安装公开 Skill、导入本地 Agent 已有技能，或手动创建自定义 SKILL.md。",
                                "可從探索頁預覽並安裝公開 Skill、匯入本地 Agent 已有技能，或手動建立自訂 SKILL.md。",
                            )
                            .to_string(),
                    ),
                    Some(cta),
                    theme,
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
            return empty_state(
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
            );
        }

        let mut rows: Vec<AnyElement> = Vec::with_capacity(filtered.len());
        for skill in filtered {
            rows.push(render_skill_installed_row(
                &snap,
                skill,
                local,
                theme,
                bridge.clone(),
            ));
        }
        grouped_list_card(rows, 68.0, theme).into_element()
    })
    .into_element()
}

fn render_skill_installed_row(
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

    let subtitle = skill
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|d| {
            format!(
                "{} · {d}",
                i18n::skill_source_kind_label(skill.source_kind, locale)
            )
        })
        .unwrap_or_else(|| {
            format!(
                "{} · {}",
                i18n::skill_source_kind_label(skill.source_kind, locale),
                i18n::skill_scope_label(skill.scope_kind, locale)
            )
        });

    let trailing_meta = (!enabled_agents.is_empty())
        .then(|| agent_logo_cluster(&enabled_agents, &snap.agents, theme));

    let icon = catalog_identity_tile(
        skill.id.as_str(),
        &skill.display_name,
        icon_uri,
        icons::sparkles(),
        40.0,
        theme,
    )
    .into_element();

    let status_el = status_pill(
        i18n::skill_status_label(skill.status, locale),
        status_tone,
        true,
        theme,
    )
    .into_element();

    let id_click = id;
    installed_list_row(
        icon,
        skill.display_name.clone(),
        subtitle,
        trailing_meta,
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
    workbench_width: f32,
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
    let inner_width =
        (workbench_width.min(DETAIL_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);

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

    let actions = vec![
        secondary_btn(
            locale.tr("Edit", "编辑", "編輯"),
            Some(icons::pencil()),
            busy,
            false,
            30.0,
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
            30.0,
            theme,
            move || b_val.send(ManagementCommand::ValidateSkill { id: id_val.clone() }),
        ),
        danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            Some(icons::trash()),
            false,
            busy,
            30.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteSkill {
                    id: id_del.clone(),
                    name: name_del.clone(),
                }));
            },
        ),
    ];

    let icon = catalog_identity_tile(
        skill.id.as_str(),
        &skill.display_name,
        icon_uri,
        icons::sparkles(),
        56.0,
        theme,
    )
    .into_element();

    let meta_line = format!(
        "{} · {}",
        i18n::skill_source_kind_label(skill.source_kind, locale),
        i18n::skill_scope_label(skill.scope_kind, locale),
    );
    let hero = detail_hero_header(
        icon,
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
        Some(meta_line),
        skill.description.clone(),
        actions,
        theme,
    );

    let facts = facts_strip(
        vec![
            FactItem::custom(
                locale.tr("Works with", "适用 Agent", "適用 Agent"),
                facts_agents_summary(&enabled_agent_ids, &snap.agents, locale, theme),
            ),
            FactItem::text(
                locale.tr("Source", "来源", "來源"),
                i18n::skill_source_kind_label(skill.source_kind, locale),
                false,
                theme,
            ),
            FactItem::text(
                locale.tr("Scope", "作用域", "作用域"),
                i18n::skill_scope_label(skill.scope_kind, locale),
                false,
                theme,
            ),
            FactItem::text(
                locale.tr("Origin", "源标识", "來源識別"),
                skill.source_uri.as_deref().unwrap_or("Local"),
                true,
                theme,
            ),
        ],
        theme,
    );

    let mut main_col = view().w_full().flex_col().gap(px(20.0));

    if let Some((val_id, msg, failed)) = &snap.skills.validation
        && val_id == &skill_id
    {
        main_col = main_col.child(validation_result_banner(msg, *failed, locale, theme));
    }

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
    if let Some(markdown) = body_text {
        let b_md = bridge.clone();
        main_col = main_col.child(section_card(
            Some(locale.tr(
                "Instructions (SKILL.md)",
                "技能说明（SKILL.md）",
                "技能說明（SKILL.md）",
            )),
            None,
            None,
            vec![
                tonal_tile(theme)
                    .max_h(px(360.0))
                    .p(px(14.0))
                    .child(scroll().w_full().max_h(px(332.0)).child(markdown_view(
                        markdown.to_string(),
                        "",
                        theme,
                        move |url| b_md.send(ManagementCommand::OpenExternalUrl { url }),
                    )))
                    .into_element(),
            ],
            theme,
        ));
    }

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
    let b_all = bridge;

    main_col = main_col.child(agent_enablement_matrix_card(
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

    let mut side_rows: Vec<AnyElement> = vec![
        inspector_note_row(
            icons::file_text(),
            theme.fg_muted,
            locale.tr("Instruction bundle", "指令集文件", "指令集檔案"),
            locale.tr(
                "Delivered as Markdown instructions to enabled agents without spawning background processes.",
                "作为 Markdown 指令集同步给已启用的 Agent，不启动额外后台进程。",
                "作為 Markdown 指令集同步給已啟用的 Agent，不啟動額外背景處理程序。",
            ),
            theme,
        ),
        kv_row(
            locale.tr("Source", "来源", "來源"),
            i18n::skill_source_kind_label(skill.source_kind, locale),
            false,
            theme,
        ),
        kv_row(
            locale.tr("Scope", "作用域", "作用域"),
            i18n::skill_scope_label(skill.scope_kind, locale),
            false,
            theme,
        ),
    ];
    if let Some(uri) = skill.source_uri.as_deref().filter(|s| !s.trim().is_empty()) {
        side_rows.push(kv_row(
            locale.tr("Origin", "源地址", "來源位址"),
            uri,
            true,
            theme,
        ));
    }

    let side_col = inspector_card(
        locale.tr("Skill info", "技能信息", "技能資訊"),
        side_rows,
        theme,
    );

    let stage = view()
        .w_full()
        .pt(px(24.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(20.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .child(quiet_back_btn(
                    locale.tr("Installed", "已安装", "已安裝"),
                    theme,
                    move || local.detail_id.set(None),
                )),
        )
        .child(hero)
        .child(facts)
        .child(asymmetric_detail_columns(
            inner_width,
            main_col.into_element(),
            side_col,
        ));

    scroll()
        .size_full()
        .min_h(px(0.0))
        .w_full()
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}
