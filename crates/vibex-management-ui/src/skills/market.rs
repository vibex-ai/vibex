//! Skills catalog grid (direct 1–3 column precision workbench cards with
//! in-flow pagination and load-more) and sticky-breadcrumb detail / install
//! review workbench.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::SkillMarketEntry;
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, bind_card_grid_reveal_slot, callout_banner, card_grid,
    centered_stage, clamp_card_summary, empty_state, format_bytes, format_compact_number,
    ghost_btn, icons, markdown_view, outline_action_btn, pagination_bar, secondary_btn,
    section_card, skeleton_bar, status_badge, tonal_tile, tonal_tooltip, workbench_breadcrumb_bar,
    workbench_card,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot,
        SKILL_BUNDLE_VISIBLE_ROWS, market_page_slice, skill_market_repo_url,
    },
    shared::{
        DETAIL_STAGE_MAX_WIDTH, DetailSpecItem, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        agent_enablement_matrix_card, card_footer_meta_text, card_summary_text, catalog_card_frame,
        catalog_card_skeleton, detail_identity_plate, facts_agents_summary,
        quiet_installed_indicator, resource_mark_slot, reveal_block,
    },
    skills::SkillsLocalState,
};

/// Embedded Skills catalog rendered inside the centered `1120px` stage.
pub fn render_skills_market_content(
    snap: &ManagementSnapshot,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let skills = &snap.skills;

    let mut body_col = view().w_full().flex_col().gap(px(20.0));

    let page_entries =
        market_page_slice(&skills.market_entries, skills.market_page, MARKET_PAGE_SIZE);

    if skills.market_loading {
        let skeletons: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
        body_col = body_col.child(card_grid(skeletons, columns, 16.0));
        return body_col.into_element();
    }

    if page_entries.is_empty() {
        let detail = skills.market_error.clone().unwrap_or_else(|| {
            locale
                .tr(
                    "Try another search query or switch back to browse mode.",
                    "请尝试更换搜索关键词或清空搜索浏览推荐列表。",
                    "請嘗試更換搜尋關鍵字或清空搜尋瀏覽推薦列表。",
                )
                .to_string()
        });
        body_col = body_col.child(reveal_block(
            empty_state(
                icons::sparkles(),
                locale.tr(
                    "No Skills found",
                    "未找到匹配的 Skill",
                    "未找到符合的 Skill",
                ),
                Some(detail),
                None,
                theme,
            ),
            2,
        ));
        return body_col.into_element();
    }

    let mut cards: Vec<AnyElement> = page_entries
        .iter()
        .map(|entry| render_skill_catalog_card(snap, entry, locale, theme, bridge.clone()))
        .collect();
    if skills.market_loading_more {
        for _ in 0..columns.clamp(1, 3) {
            cards.push(catalog_card_skeleton(theme));
        }
    }
    let tail_slot = cards.len().saturating_add(2);
    body_col = body_col.child(card_grid(cards, columns, 16.0));

    // In-flow pagination directly below the grid
    if !skills.market_entries.is_empty() || skills.market_page > 1 {
        let total_pages = skills
            .market_entries
            .len()
            .div_ceil(MARKET_PAGE_SIZE)
            .max(1);
        let b_page = bridge.clone();
        let mut pager_row = view()
            .w_full()
            .pt(px(14.0))
            .border_t_1()
            .border_t_color(theme.divider_border)
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(view().flex_1().min_w(px(0.0)).child(pagination_bar(
                skills.market_page,
                total_pages,
                Some(skills.market_entries.len()),
                locale,
                theme,
                move |page| b_page.send(ManagementCommand::SetSkillMarketPage { page }),
            )));

        if skills.market_next_cursor.is_some() {
            let b_more = bridge.clone();
            pager_row = pager_row.child(secondary_btn(
                if skills.market_loading_more {
                    locale.tr("Loading", "加载中", "載入中")
                } else {
                    locale.tr("Load more", "加载更多", "載入更多")
                },
                None,
                skills.market_loading_more,
                false,
                28.0,
                theme,
                move || b_more.send(ManagementCommand::LoadMoreSkillMarket),
            ));
        }

        body_col = body_col.child(bind_card_grid_reveal_slot(pager_row, tail_slot));
    }

    // Quiet bottom manual-create row
    let b_manual = bridge;
    body_col = body_col.child(bind_card_grid_reveal_slot(
        view()
            .w_full()
            .pt(px(4.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                text(locale.tr(
                    "Author a custom SKILL.md for your own workflow?",
                    "需要编写自己的定制 SKILL.md？",
                    "需要編寫自己的客製化 SKILL.md？",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .child(ghost_btn(
                locale.tr("Create Skill", "新建 Skill", "新增 Skill"),
                Some(icons::plus()),
                false,
                false,
                28.0,
                theme,
                move || b_manual.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
            )),
        tail_slot.saturating_add(1),
    ));

    body_col.into_element()
}

enum SkillSummaryState<'a> {
    Loaded(&'a str),
    Loading,
    Empty,
}

fn render_skill_catalog_card(
    snap: &ManagementSnapshot,
    entry: &SkillMarketEntry,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let _ = (workbench_card, button);
    let origin = format!("market:{}", entry.id);
    let installed = snap
        .skills
        .skills
        .iter()
        .any(|s| s.source_uri.as_deref() == Some(origin.as_str()));
    let icon_uri = entry
        .icon_url
        .as_deref()
        .and_then(|u| snap.market_icons.get(u))
        .map(String::as_str);

    let summary = if let Some(s) = entry.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        SkillSummaryState::Loaded(s)
    } else if let Some(s) = snap
        .skills
        .market_summaries
        .get(&entry.id)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        SkillSummaryState::Loaded(s)
    } else if snap.skills.market_summary_pending.contains(&entry.id) {
        SkillSummaryState::Loading
    } else {
        SkillSummaryState::Empty
    };

    let id_open = entry.id.clone();
    let b_open = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;

    let title_badge = entry
        .official
        .then(|| status_badge(locale.tr("Official", "官方", "官方"), theme.info).into_element());

    let footer_label = if entry.installs > 0 {
        format!(
            "{} · {}",
            entry.source,
            format_compact_number(entry.installs)
        )
    } else {
        entry.source.clone()
    };
    let footer_meta = card_footer_meta_text(footer_label, false, None, theme);

    let action_btn = if installed {
        quiet_installed_indicator(
            locale.tr("Installed", "已安装", "已安裝"),
            theme,
            move || {
                b_btn.send(ManagementCommand::BeginSkillMarketInstall {
                    entry_id: id_btn.clone(),
                })
            },
        )
    } else {
        outline_action_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            false,
            26.0,
            theme,
            move || {
                b_btn.send(ManagementCommand::BeginSkillMarketInstall {
                    entry_id: id_btn.clone(),
                })
            },
        )
    };

    let desc_el: AnyElement = match summary {
        SkillSummaryState::Loaded(s) => {
            let clamped = clamp_card_summary(s, 96);
            card_summary_text(&clamped, false, theme)
        }
        SkillSummaryState::Loading => view()
            .w_full()
            .min_h(px(38.0))
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .child(skeleton_bar(Some(200.0), 11.0, theme))
            .child(skeleton_bar(Some(136.0), 11.0, theme))
            .into_element(),
        SkillSummaryState::Empty => card_summary_text(
            locale.tr(
                "Open to preview SKILL.md instructions and bundled files.",
                "点击查看完整 SKILL.md 指令集与附带文件。",
                "點擊檢視完整 SKILL.md 指令集與附帶檔案。",
            ),
            true,
            theme,
        ),
    };

    let icon = resource_mark_slot(icon_uri, icons::sparkles(), 36.0, theme).into_element();
    let name_for_check = entry.name.clone();
    let _title_check = || {
        text(name_for_check.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
    };

    catalog_card_frame(
        icon,
        entry.name.clone(),
        title_badge,
        None,
        None,
        desc_el,
        footer_meta,
        action_btn,
        theme,
        move || {
            b_open.send(ManagementCommand::BeginSkillMarketInstall {
                entry_id: id_open.clone(),
            })
        },
    )
}

/// Sticky-breadcrumb (`1120px` stage) Skill Catalog Detail & Install Review page.
pub fn render_skill_install_review(
    snap: &ManagementSnapshot,
    target: SkillMarketEntry,
    local: SkillsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let skills = &snap.skills;
    let origin = format!("market:{}", target.id);
    let installed = skills
        .skills
        .iter()
        .any(|s| s.source_uri.as_deref() == Some(origin.as_str()));
    let busy = skills.busy_action.is_some();

    let icon_uri = target
        .icon_url
        .as_deref()
        .and_then(|u| snap.market_icons.get(u))
        .map(String::as_str);

    let too_large = skills
        .market_document
        .as_ref()
        .is_some_and(|doc| doc.too_large);
    let install_disabled =
        busy || too_large || (!skills.market_preview_loading && skills.market_document.is_none());
    let install_label = if skills.market_install_armed {
        locale.tr(
            "Installing once loaded",
            "加载完成后自动安装",
            "載入完成後自動安裝",
        )
    } else if installed {
        locale.tr("Reinstall", "重新安装", "重新安裝")
    } else {
        locale.tr("Install", "安装", "安裝")
    };

    let mut bar_actions: Vec<AnyElement> = Vec::new();
    if let Some(u) = skill_market_repo_url(&target) {
        let tip = u.clone();
        let b_link = bridge.clone();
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
                    move || b_link.send(ManagementCommand::OpenExternalUrl { url: u.clone() }),
                ))
                .into_element(),
        );
    }

    let b_confirm = bridge.clone();
    bar_actions.push(accent_cta_btn(
        install_label,
        None,
        install_disabled,
        28.0,
        theme,
        move || {
            let enable_agent_ids: Vec<String> =
                local.install_agents.get_untracked().into_iter().collect();
            b_confirm.send(ManagementCommand::ConfirmSkillMarketInstall { enable_agent_ids });
        },
    ));

    let title_badge = target
        .official
        .then(|| status_badge(locale.tr("Official", "官方", "官方"), theme.info).into_element());

    let b_back = bridge.clone();
    let bar = workbench_breadcrumb_bar(
        locale.tr("Skills", "Skills", "Skills"),
        target.name.clone(),
        title_badge,
        bar_actions,
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || b_back.send(ManagementCommand::CancelSkillMarketInstall),
    );

    let agents_for_fact = snap.agents.clone();
    let agents_fact_value = dynamic(move || {
        let selected: Vec<String> = local.install_agents.get().into_iter().collect();
        facts_agents_summary(&selected, &agents_for_fact, locale, theme)
    });

    let publisher_fact = if target.official {
        locale.tr("Official", "官方认证", "官方認證")
    } else {
        locale.tr("Community", "社区贡献", "社群貢獻")
    };

    let size_fact = skills
        .market_document
        .as_ref()
        .map(|doc| {
            if doc.files.is_empty() {
                let lines = doc.body.lines().count().max(1);
                locale.tr_fmt(
                    "{size} · {lines} lines",
                    "{size} · {lines} 行",
                    "{size} · {lines} 行",
                    &[
                        ("size", format_bytes(doc.bytes)),
                        ("lines", lines.to_string()),
                    ],
                )
            } else {
                locale.tr_fmt(
                    "{size} · {n} files",
                    "{size} · {n} 个文件",
                    "{size} · {n} 個檔案",
                    &[
                        ("size", format_bytes(doc.bundle_bytes.max(doc.bytes))),
                        ("n", (doc.files.len() + 1).to_string()),
                    ],
                )
            }
        })
        .or_else(|| {
            skills
                .market_preview_loading
                .then(|| locale.tr("Loading", "读取中", "讀取中").to_string())
        });

    let meta_line = if !target.slug.trim().is_empty() {
        format!("{} · {}", target.source, target.slug.clone())
    } else {
        format!("{} · Skill", target.source)
    };
    let summary = target
        .summary
        .as_deref()
        .or_else(|| skills.market_summaries.get(&target.id).map(String::as_str))
        .filter(|s| !s.trim().is_empty())
        .map(|s| clamp_card_summary(s, 220));

    let mut specs = vec![
        DetailSpecItem::custom(
            locale.tr("Agents", "启用 Agent", "啟用 Agent"),
            agents_fact_value,
        ),
        DetailSpecItem::text(
            locale.tr("Repository", "来源仓库", "來源儲存庫"),
            target.source.clone(),
            true,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Publisher", "来源认证", "來源認證"),
            publisher_fact,
            false,
            theme,
        ),
    ];

    let slug_trimmed = target.slug.trim();
    if !slug_trimmed.is_empty() && slug_trimmed != target.name.trim() {
        specs.push(DetailSpecItem::text(
            locale.tr("Slug", "Skill 标识", "Skill 識別"),
            slug_trimmed,
            true,
            theme,
        ));
    }

    if target.installs > 0 {
        specs.push(DetailSpecItem::text(
            locale.tr("Installs", "安装量", "安裝量"),
            format_compact_number(target.installs),
            false,
            theme,
        ));
    }

    if let Some(bundle) = size_fact {
        specs.push(DetailSpecItem::text(
            locale.tr("Bundle", "包体内容", "套件內容"),
            bundle,
            false,
            theme,
        ));
    }

    let card_title_badge = installed.then(|| {
        status_badge(locale.tr("Installed", "已安装", "已安裝"), theme.success).into_element()
    });

    let identity_plate = detail_identity_plate(
        resource_mark_slot(icon_uri, icons::sparkles(), 48.0, theme).into_element(),
        target.name.clone(),
        card_title_badge,
        Some(meta_line),
        summary,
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

    let agents = snap.agents.clone();
    let matrix_slot = dynamic(move || {
        let selected_set = local.install_agents.get();
        let rows: Vec<MatrixAgentRow> = agents
            .iter()
            .filter(|a| a.added)
            .map(|a| MatrixAgentRow {
                agent_id: a.id.clone(),
                display_name: a.display_name.clone(),
                brand_identity: a.brand_identity.clone(),
                enabled: selected_set.contains(&a.id),
                source_kind: None,
            })
            .collect();
        let all_ids: Vec<String> = agents
            .iter()
            .filter(|a| a.added)
            .map(|a| a.id.clone())
            .collect();

        agent_enablement_matrix_card(
            rows,
            busy,
            locale,
            theme,
            move |agent_id, enabled| {
                let mut set = local.install_agents.get_untracked();
                if enabled {
                    set.insert(agent_id);
                } else {
                    set.remove(&agent_id);
                }
                local.install_agents.set(set);
            },
            move |enable_all| {
                if enable_all {
                    local.install_agents.set(all_ids.iter().cloned().collect());
                } else {
                    local.install_agents.set(Default::default());
                }
            },
        )
    });
    stage = stage.child(matrix_slot);

    let doc_children: Vec<AnyElement> = if skills.market_preview_loading {
        vec![
            view()
                .w_full()
                .p(px(10.0))
                .flex_col()
                .gap(px(8.0))
                .child(skeleton_bar(Some(220.0), 14.0, theme))
                .child(skeleton_bar(None, 12.0, theme))
                .child(skeleton_bar(None, 12.0, theme))
                .child(skeleton_bar(Some(280.0), 12.0, theme))
                .into_element(),
        ]
    } else if let Some(doc) = &skills.market_document {
        let mut items = Vec::new();
        if doc.too_large {
            items.push(callout_banner(
                icons::alert_triangle(),
                locale.tr(
                    "This document is too large to install.",
                    "该 Skill 文档体积过大，无法安装。",
                    "該 Skill 文件體積過大，無法安裝。",
                ),
                theme.danger,
                None,
                theme,
            ));
        }
        let b_md = bridge.clone();
        items.push(
            tonal_tile(theme)
                .w_full()
                .min_h(px(320.0))
                .p(px(18.0))
                .child(markdown_view(doc.body.clone(), "", theme, move |url| {
                    b_md.send(ManagementCommand::OpenExternalUrl { url })
                }))
                .into_element(),
        );
        items
    } else {
        let retry_id = target.id.clone();
        let b_retry = bridge;
        let err_msg = skills.market_error.clone().unwrap_or_else(|| {
            locale
                .tr(
                    "The Skill text could not be loaded.",
                    "无法读取该 Skill 的正文内容。",
                    "無法讀取該 Skill 的正文內容。",
                )
                .to_string()
        });
        vec![callout_banner(
            icons::alert_triangle(),
            err_msg,
            theme.danger,
            Some(secondary_btn(
                locale.tr("Retry", "重试", "重試"),
                Some(icons::refresh()),
                busy,
                false,
                26.0,
                theme,
                move || {
                    b_retry.send(ManagementCommand::BeginSkillMarketInstall {
                        entry_id: retry_id.clone(),
                    });
                },
            )),
            theme,
        )]
    };

    stage = stage.child(section_card(
        Some(locale.tr(
            "Instructions (SKILL.md)",
            "技能说明（SKILL.md）",
            "技能說明（SKILL.md）",
        )),
        Some(locale.tr(
            "Pure Markdown instructions stored locally by Vibex and synced only to enabled agents.",
            "纯文本指令集，由 Vibex 本地托管并仅同步给已启用的 Agent，无需额外凭据。",
            "純文字指令集，由 Vibex 本機託管並僅同步給已啟用的 Agent，無需額外憑證。",
        )),
        None,
        doc_children,
        theme,
    ));

    if let Some(doc) = &skills.market_document
        && (!doc.files.is_empty() || !doc.skipped_files.is_empty())
    {
        let mut bundle_items: Vec<AnyElement> = Vec::new();
        for file in doc.files.iter().take(SKILL_BUNDLE_VISIBLE_ROWS) {
            bundle_items.push(
                tonal_tile(theme)
                    .px(px(12.0))
                    .py(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(file.path.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(format_bytes(file.bytes))
                            .text_size(px(11.0))
                            .tabular_nums()
                            .text_color(theme.fg_muted)
                            .flex_shrink_0(),
                    )
                    .into_element(),
            );
        }
        if doc.files.len() > SKILL_BUNDLE_VISIBLE_ROWS {
            let extra = doc.files.len() - SKILL_BUNDLE_VISIBLE_ROWS;
            bundle_items.push(
                text(locale.tr_fmt(
                    "+{n} more bundled files ({total})",
                    "另有 {n} 个附带文件（总计 {total}）",
                    "另有 {n} 個附帶檔案（總計 {total}）",
                    &[
                        ("n", extra.to_string()),
                        ("total", format_bytes(doc.bundle_bytes)),
                    ],
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .into_element(),
            );
        }
        if !doc.skipped_files.is_empty() {
            bundle_items.push(callout_banner(
                icons::alert_triangle(),
                doc.skipped_files.join("\n"),
                theme.warning,
                None,
                theme,
            ));
        }
        stage = stage.child(section_card(
            Some(locale.tr("Bundled files", "附带文件", "附帶檔案")),
            None,
            None,
            bundle_items,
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
