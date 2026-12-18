//! Skills management workspace: Master sidebar, Sticky Identity detail
//! workbench, inline SKILL.md editor, native import, and Skill market.

pub mod editor;
pub mod market;

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{ResourceDiscoveryStatus, Skill, SkillStatus};
use vibex_nsh_ui::{
    NshTheme, danger_btn, empty_state, ghost_btn, icons, kv_row, markdown_view, muted_pill,
    primary_btn, search_bar, secondary_btn, section_card, status_pill, tonal_tile, tonal_tooltip,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, resource_market_icon_url,
        skill_market_icon_url_for_source_uri,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        ImportCandidateRow, MatrixAgentRow, agent_enablement_matrix_card, market_entry_button,
        native_import_view, resource_mark_slot, resource_sidebar_row, resource_sidebar_skeleton,
        validation_result_banner,
    },
};

/// Local NSH Signals owned by the Skills workspace.
#[derive(Clone, Copy)]
pub struct SkillsLocalState {
    pub sidebar_search: Signal<String>,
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
            sidebar_search: signal(String::new()),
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

/// Filter installed Skills by case-insensitive sidebar search query.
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

/// Master sidebar for the Skills section.
pub fn render_skills_sidebar(
    snap: ManagementSnapshot,
    local: SkillsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let b_new = bridge.clone();
    let b_import = bridge.clone();
    let b_market = bridge.clone();

    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(locale.tr("Skill management", "Skill 管理", "Skill 管理"))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(
                    view()
                        .tooltip(tonal_tooltip(
                            locale.tr("Import existing Skills", "导入现有 Skill", "匯入現有 Skill"),
                            theme,
                        ))
                        .child(ghost_btn(
                            locale.tr("Import", "导入", "匯入"),
                            None,
                            false,
                            false,
                            28.0,
                            theme,
                            move || b_import.send(ManagementCommand::OpenSkillImport),
                        )),
                )
                .child(primary_btn(
                    locale.tr("New", "新建", "新增"),
                    None,
                    false,
                    28.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
                )),
        );

    let market_btn = market_entry_button(
        locale.tr("Browse Skill market", "浏览 Skill 市场", "瀏覽 Skill 市集"),
        snap.skills.market_open,
        theme,
        move || b_market.send(ManagementCommand::OpenSkillMarket),
    );

    let search = search_bar(
        local.sidebar_search,
        locale.tr("Search Skills", "搜索 Skill", "搜尋 Skill"),
        false,
        32.0,
        theme,
        move |val| local.sidebar_search.set(val),
    );

    let list = dynamic(move || {
        let query = local.sidebar_search.get();
        let skills = &snap.skills;
        if skills.loading && skills.skills.is_empty() {
            return resource_sidebar_skeleton(5, theme);
        }
        let filtered = filter_skills(&skills.skills, &query);
        if filtered.is_empty() {
            let desc = if query.trim().is_empty() {
                locale.tr(
                    "Create a Skill, import from local agents, or browse the Skill market.",
                    "可新建 Skill、从本地 Agent 导入或浏览 Skill 市场安装。",
                    "可新增 Skill、從本地 Agent 匯入或瀏覽 Skill 市集安裝。",
                )
            } else {
                locale.tr(
                    "No Skills match the current filter.",
                    "没有匹配当前搜索词的 Skill。",
                    "沒有符合目前搜尋詞的 Skill。",
                )
            };
            return empty_state(
                icons::sparkles(),
                locale.tr("No Skills yet", "暂无 Skill", "暫無 Skill"),
                Some(desc.to_string()),
                None,
                theme,
            );
        }

        let mut col = view().w_full().flex_col().gap(px(6.0));
        for skill in filtered {
            let id = skill.id.as_str().to_string();
            let is_selected = !skills.market_open
                && !skills.import_open
                && !skills.editor_open
                && skills.selected_id.as_deref() == Some(id.as_str());
            let enabled_agents: Vec<String> = skill
                .agent_matrix
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.agent_id.as_str().to_string())
                .collect();
            let subtitle = format!(
                "{} · {}",
                i18n::skill_source_kind_label(skill.source_kind, locale),
                i18n::skill_scope_label(skill.scope_kind, locale),
            );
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
            let b_sel = bridge.clone();
            let id_click = id.clone();

            col = col.child(resource_sidebar_row(
                skill.display_name.clone(),
                subtitle,
                icon_uri,
                icons::sparkles(),
                skill.status == SkillStatus::Enabled,
                is_selected,
                &enabled_agents,
                &snap.agents,
                theme,
                move || {
                    b_sel.send(ManagementCommand::SelectSkill {
                        id: id_click.clone(),
                    })
                },
            ));
        }
        col.into_element()
    });

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .bg(theme.surface_card)
        .p(px(14.0))
        .gap(px(10.0))
        .child(header)
        .child(market_btn)
        .child(search)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(list))
        .into_element()
}

/// Detail workbench for the Skills section.
pub fn render_skills_detail(
    snap: ManagementSnapshot,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if snap.skills.editor_open {
        return editor::render_skill_editor(&snap, local, theme, bridge);
    }
    if snap.skills.import_open {
        return render_skills_import(&snap, theme, bridge);
    }
    if snap.skills.market_open {
        return market::render_skills_market(snap, local, theme, bridge);
    }
    render_skill_detail(&snap, confirm_modal, theme, bridge)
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

    let b_detect = bridge.clone();
    let b_import = bridge;

    native_import_view(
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
        move || b_detect.send(ManagementCommand::DiscoverSkills),
        move |discovery_id| b_import.send(ManagementCommand::ImportSkillDiscovery { discovery_id }),
    )
}

fn render_skill_detail(
    snap: &ManagementSnapshot,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let selected = snap
        .skills
        .selected_id
        .as_deref()
        .and_then(|id| snap.skills.skills.iter().find(|s| s.id.as_str() == id));

    let Some(skill) = selected else {
        let b_new = bridge.clone();
        let b_mkt = bridge;
        let cta = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(primary_btn(
                locale.tr("Browse Skill market", "浏览 Skill 市场", "瀏覽 Skill 市集"),
                None,
                false,
                30.0,
                theme,
                move || b_mkt.send(ManagementCommand::OpenSkillMarket),
            ))
            .child(secondary_btn(
                locale.tr("New Skill", "新建 Skill", "新增 Skill"),
                None,
                false,
                false,
                30.0,
                theme,
                move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
            ))
            .into_element();

        return view()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(28.0))
            .child(empty_state(
                icons::sparkles(),
                locale.tr("Select a Skill", "选择一个 Skill", "選擇一個 Skill"),
                Some(
                    locale
                        .tr(
                            "Inspect Skill instructions, validate manifests, or manage per-agent enablement.",
                            "在此查看 Skill 指令说明、验证完整性，并按 Agent 控制启用状态。",
                            "在此檢視 Skill 指令說明、驗證完整性，並按 Agent 控制啟用狀態。",
                        )
                        .to_string(),
                ),
                Some(cta),
                theme,
            ))
            .into_element();
    };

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

    let sticky_header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(14.0))
        .bg(theme.canvas_bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(resource_mark_slot(icon_uri, icons::sparkles(), 42.0, theme))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(
                                    text(skill.display_name.clone())
                                        .text_size(px(17.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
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
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        ),
                ),
        )
        .child(
            view()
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
                )),
        );

    let mut content = view()
        .w_full()
        .px(px(24.0))
        .pb(px(24.0))
        .flex_col()
        .gap(px(14.0));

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
        .child(sticky_header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(content))
        .into_element()
}
