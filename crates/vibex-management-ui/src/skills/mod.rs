//! Skills centered single-canvas workbench: Installed 1–3 column engineering
//! grid, embedded catalog view, centered detail sub-view with breadcrumb
//! navigation, inline SKILL.md editor, native import, and install review.

pub mod editor;
pub mod market;

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{ResourceDiscoveryStatus, Skill, SkillMarketSort, SkillStatus};
use vibex_nsh_ui::{
    FilterChipItem, NshTheme, UnderlineTabItem, breadcrumb_header, card_grid, card_grid_columns,
    centered_stage, clamp_card_summary, danger_btn, empty_state, filter_chip_bar, icons, kv_row,
    markdown_view, muted_pill, primary_btn, search_bar, secondary_btn, section_card, skeleton_bar,
    status_pill, text_field_interactive, tonal_tile, tonal_tooltip, workbench_card,
    workbench_underline_tabs,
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
        native_import_view, resource_mark_slot, validation_result_banner,
    },
};

/// Local NSH Signals owned by the Skills workbench.
#[derive(Clone, Copy)]
pub struct SkillsLocalState {
    pub installed_search: Signal<String>,
    pub detail_id: Signal<Option<String>>,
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

    let header_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(220.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Skills", "Skills 技能", "Skills 技能"))
                        .text_size(px(19.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Manage reusable SKILL.md instruction bundles and control per-agent availability.",
                        "管理可复用的 SKILL.md 技能指令集，并按 Agent 灵活配置启用状态。",
                        "管理可重複使用的 SKILL.md 技能指令集，並依 Agent 靈活設定啟用狀態。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                ),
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
                            None,
                            false,
                            false,
                            30.0,
                            theme,
                            move || b_import.send(ManagementCommand::OpenSkillImport),
                        )),
                )
                .child(primary_btn(
                    locale.tr("New", "新建", "新增"),
                    Some(icons::plus()),
                    false,
                    30.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
                )),
        );

    let active_tab = usize::from(in_catalog);
    let b_tabs = bridge.clone();
    let tabs = workbench_underline_tabs(
        vec![
            UnderlineTabItem::new(locale.tr("Installed", "已安装", "已安裝"))
                .with_badge(snap.skills.skills.len().to_string()),
            UnderlineTabItem::new(locale.tr("Browse Catalog", "浏览目录", "瀏覽目錄")),
        ],
        active_tab,
        theme,
        move |tab_idx| {
            local.detail_id.set(None);
            if tab_idx == 1 {
                b_tabs.send(ManagementCommand::OpenSkillMarket);
            } else {
                b_tabs.send(ManagementCommand::CloseSkillMarket);
            }
        },
    );

    let search_control: AnyElement = if in_catalog {
        let b_change = bridge.clone();
        let b_submit = bridge.clone();
        view()
            .w(px(256.0))
            .flex_shrink_0()
            .child(text_field_interactive(
                move || local.market_query.get(),
                locale.tr("Search catalog...", "搜索目录...", "搜尋目錄..."),
                false,
                false,
                false,
                None,
                false,
                false,
                theme,
                move |val| {
                    local.market_query.set(val.clone());
                    b_change.send(ManagementCommand::SkillMarketQueryChanged {
                        query: val,
                        immediate: false,
                    });
                },
                move |val| {
                    local.market_query.set(val.clone());
                    b_submit.send(ManagementCommand::SkillMarketQueryChanged {
                        query: val,
                        immediate: true,
                    });
                },
            ))
            .into_element()
    } else {
        view()
            .w(px(256.0))
            .flex_shrink_0()
            .child(search_bar(
                local.installed_search,
                locale.tr(
                    "Filter installed...",
                    "筛选已安装 Skill...",
                    "篩選已安裝 Skill...",
                ),
                false,
                32.0,
                theme,
                move |val| local.installed_search.set(val),
            ))
            .into_element()
    };

    let mut right_tools = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .pb(px(8.0))
        .child(search_control);

    if in_catalog {
        let b_sort = bridge.clone();
        let active_sort = snap.skills.market_sort;
        let sort_or_hint = dynamic(move || {
            let raw = local.market_query.get();
            let trimmed_len = raw.trim().chars().count();
            if skill_market_search_query(&raw).is_some() {
                return muted_pill(
                    locale.tr("Ranked by relevance", "按相关性排序", "依相關性排序"),
                    false,
                    theme,
                )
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
                .child(filter_chip_bar(
                    vec![
                        FilterChipItem::new(
                            "recommended",
                            locale.tr("Recommended", "推荐", "推薦"),
                        ),
                        FilterChipItem::new("installs", locale.tr("Installs", "安装量", "安裝量")),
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
                    text(locale.tr("Type 2+ chars", "至少输入 2 个字符", "至少輸入 2 個字元"))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                );
            }
            row.into_element()
        });
        right_tools = right_tools.child(sort_or_hint);
    }

    let tool_band = view()
        .w_full()
        .border_b_1()
        .border_b_color(theme.divider_border)
        .flex_row()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap(px(12.0))
        .child(tabs)
        .child(right_tools);

    let main_body = if in_catalog {
        market::render_skills_market_content(snap, local, columns, theme, bridge)
    } else {
        render_skills_installed_grid(snap, local, columns, theme, bridge)
    };

    let stage_content = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(32.0))
        .flex_col()
        .gap(px(18.0))
        .child(header_row)
        .child(tool_band)
        .child(main_body);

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

fn render_skills_installed_grid(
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
            let mut skeletons = Vec::with_capacity(3);
            for _ in 0..3 {
                skeletons.push(
                    workbench_card(theme)
                        .p(px(14.0))
                        .gap(px(12.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(skeleton_bar(Some(36.0), 36.0, theme))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(skeleton_bar(Some(140.0), 13.0, theme))
                                        .child(skeleton_bar(Some(90.0), 10.0, theme)),
                                ),
                        )
                        .child(skeleton_bar(None, 11.0, theme))
                        .into_element(),
                );
            }
            return card_grid(skeletons, columns, 14.0).into_element();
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
                    .child(primary_btn(
                        locale.tr("Browse Catalog", "浏览目录", "瀏覽目錄"),
                        None,
                        false,
                        30.0,
                        theme,
                        move || b_catalog.send(ManagementCommand::OpenSkillMarket),
                    ))
                    .child(secondary_btn(
                        locale.tr("New Skill", "新建 Skill", "新增 Skill"),
                        Some(icons::plus()),
                        false,
                        false,
                        30.0,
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
                                "可从目录预览并安装公开 Skill、导入本地 Agent 已有技能，或手动创建自定义 SKILL.md。",
                                "可從目錄預覽並安裝公開 Skill、匯入本地 Agent 已有技能，或手動建立自訂 SKILL.md。",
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

        let mut cards = Vec::with_capacity(filtered.len());
        for skill in filtered {
            cards.push(render_skill_installed_card(
                &snap,
                skill,
                local,
                theme,
                bridge.clone(),
            ));
        }
        card_grid(cards, columns, 14.0).into_element()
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

    let raw_summary = skill
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            skill
                .content_preview
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let (desc_text, desc_color) = match raw_summary {
        Some(s) => (clamp_card_summary(s, 84), theme.fg_secondary),
        None => (
            locale
                .tr(
                    "Reusable instruction bundle for coding agents",
                    "面向编码 Agent 的可复用技能指令集",
                    "面向編碼 Agent 的可重複使用技能指令集",
                )
                .to_string(),
            theme.fg_muted,
        ),
    };

    let footnote_left = format!(
        "{} · {}",
        i18n::skill_source_kind_label(skill.source_kind, locale),
        i18n::skill_scope_label(skill.scope_kind, locale),
    );
    let agent_cluster = if enabled_agents.is_empty() {
        text(locale.tr("0 agents", "未分配 Agent", "未分配 Agent"))
            .text_size(px(10.5))
            .text_color(theme.fg_muted)
            .into_element()
    } else {
        agent_logo_cluster(&enabled_agents, &snap.agents, theme)
    };

    let id_click = id;
    let card_inner = workbench_card(theme)
        .p(px(14.0))
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(resource_mark_slot(icon_uri, icons::sparkles(), 36.0, theme))
                                .child(
                                    text(skill.display_name.clone())
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(status_pill(
                            i18n::skill_status_label(skill.status, locale),
                            status_tone,
                            true,
                            theme,
                        )),
                )
                .child(
                    view().w_full().min_h(px(40.0)).pb(px(2.0)).child(
                        text(desc_text)
                            .text_size(px(12.0))
                            .line_height(px(19.0))
                            .text_color(desc_color),
                    ),
                ),
        )
        .child(
            view()
                .w_full()
                .pt(px(9.0))
                .border_t_1()
                .border_t_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(footnote_left)
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(view().flex_shrink_0().child(agent_cluster)),
        );

    button()
        .on_press(move || {
            local.detail_id.set(Some(id_click.clone()));
            bridge.send(ManagementCommand::SelectSkill {
                id: id_click.clone(),
            });
        })
        .w_full()
        .bg(rgba(0x00000000))
        .child(card_inner)
        .into_element()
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
        locale.tr("Skills", "Skills 技能", "Skills 技能"),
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

    let id_edit = skill_id.clone();
    let b_edit = bridge.clone();
    let id_val = skill_id.clone();
    let b_val = bridge.clone();
    let id_del = skill_id.clone();
    let name_del = skill.display_name.clone();

    let actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0()
        .child(secondary_btn(
            locale.tr("Edit", "编辑", "編輯"),
            None,
            busy,
            false,
            30.0,
            theme,
            move || {
                b_edit.send(ManagementCommand::OpenSkillEditor {
                    skill_id: Some(id_edit.clone()),
                })
            },
        ))
        .child(secondary_btn(
            if validating {
                locale.tr("Validating", "验证中", "驗證中")
            } else {
                locale.tr("Validate", "验证", "驗證")
            },
            None,
            busy,
            false,
            30.0,
            theme,
            move || b_val.send(ManagementCommand::ValidateSkill { id: id_val.clone() }),
        ))
        .child(danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            None,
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
        ))
        .into_element();

    let header = view()
        .w_full()
        .flex_shrink_0()
        .pt(px(20.0))
        .pb(px(12.0))
        .bg(theme.canvas_bg)
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            breadcrumb_header(
                vec![
                    format!("← {}", locale.tr("Skills", "Skills 技能", "Skills 技能")),
                    skill.display_name.clone(),
                ],
                Some(actions),
                theme,
                move |idx| {
                    if idx == 0 {
                        local.detail_id.set(None);
                    }
                },
            ),
        ));

    let identity_card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .child(resource_mark_slot(icon_uri, icons::sparkles(), 42.0, theme))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            text(skill.display_name.clone())
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(status_pill(
                            i18n::skill_status_label(skill.status, locale),
                            status_tone,
                            true,
                            theme,
                        ))
                        .child(muted_pill(
                            i18n::skill_source_kind_label(skill.source_kind, locale),
                            false,
                            theme,
                        ))
                        .child(muted_pill(
                            i18n::skill_scope_label(skill.scope_kind, locale),
                            false,
                            theme,
                        )),
                )
                .child(
                    text(
                        skill
                            .description
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| {
                                locale.tr(
                                    "Reusable instruction bundle for coding agents",
                                    "面向编码 Agent 的可复用技能指令集",
                                    "面向編碼 Agent 的可重複使用技能指令集",
                                )
                            })
                            .to_string(),
                    )
                    .text_size(px(12.5))
                    .line_height(px(18.5))
                    .text_color(theme.fg_secondary),
                ),
        );

    let mut content = view()
        .w_full()
        .pb(px(28.0))
        .flex_col()
        .gap(px(14.0))
        .child(identity_card);

    if let Some((val_id, msg, failed)) = &snap.skills.validation
        && val_id == &skill_id
    {
        content = content.child(validation_result_banner(msg, *failed, locale, theme));
    }

    let mut meta_rows: Vec<AnyElement> = vec![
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
        meta_rows.push(kv_row(
            locale.tr("Origin", "源地址", "來源位址"),
            uri,
            true,
            theme,
        ));
    }

    content = content.child(section_card(
        Some(locale.tr("Overview", "概览", "概覽")),
        None,
        None,
        meta_rows,
        theme,
    ));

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
        content = content.child(section_card(
            Some(locale.tr(
                "Instructions",
                "技能说明（SKILL.md）",
                "技能說明（SKILL.md）",
            )),
            None,
            None,
            vec![
                tonal_tile(theme)
                    .max_h(px(340.0))
                    .p(px(12.0))
                    .child(scroll().w_full().max_h(px(316.0)).child(markdown_view(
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

    content = content.child(agent_enablement_matrix_card(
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

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    content,
                )),
        )
        .into_element()
}
