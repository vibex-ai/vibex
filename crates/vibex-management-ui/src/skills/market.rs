//! Skills discovery catalog (curated Official / Community sections on browse,
//! 1–3 column zero-overlap cards, in-flow pagination & load-more) and
//! open-canvas detail / install review page (hero, 4-column facts strip,
//! asymmetric 2-column SKILL.md preview & publisher inspector, and 3-card
//! related recommendations strip).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::SkillMarketEntry;
use vibex_nsh_ui::{
    FactItem, NshLocale, NshTheme, accent_cta_btn, callout_banner, card_grid, card_grid_columns,
    centered_stage, clamp_card_summary, empty_state, facts_strip, format_bytes,
    format_compact_number, ghost_btn, icons, markdown_view, outline_action_btn, pagination_bar,
    quiet_back_btn, secondary_btn, section_card, section_heading, see_all_btn, skeleton_bar,
    tonal_tile, tonal_tooltip, workbench_card,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot,
        SKILL_BUNDLE_VISIBLE_ROWS, market_page_slice, skill_market_repo_url,
        skill_market_search_query,
    },
    shared::{
        DETAIL_STAGE_MAX_WIDTH, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        agent_enablement_matrix_card, asymmetric_detail_columns, card_summary_text,
        catalog_card_frame, catalog_card_skeleton, catalog_identity_tile, detail_hero_header,
        facts_agents_summary, inspector_card, inspector_note_row, quiet_installed_indicator,
    },
    skills::SkillsLocalState,
};

const SKILL_PREVIEW_LIMIT: usize = 6;

/// Embedded Skills discovery catalog rendered inside the centered `1024px` stage.
pub fn render_skills_market_content(
    snap: &ManagementSnapshot,
    local: SkillsLocalState,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let skills = &snap.skills;

    let mut body_col = view().w_full().flex_col().gap(px(24.0));

    if let Some(err) = &skills.market_error {
        body_col = body_col.child(callout_banner(
            icons::alert_triangle(),
            err.clone(),
            theme.danger,
            None,
            theme,
        ));
    }

    let page_entries =
        market_page_slice(&skills.market_entries, skills.market_page, MARKET_PAGE_SIZE);

    if skills.market_loading && skills.market_entries.is_empty() {
        let skeletons: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
        body_col = body_col.child(card_grid(skeletons, columns, 12.0));
        return body_col.into_element();
    }

    if page_entries.is_empty() {
        body_col = body_col.child(empty_state(
            icons::sparkles(),
            locale.tr(
                "No Skills found",
                "未找到匹配的 Skill",
                "未找到符合的 Skill",
            ),
            Some(
                locale
                    .tr(
                        "Try another search query or switch back to browse mode.",
                        "请尝试更换搜索关键词或清空搜索浏览推荐列表。",
                        "請嘗試更換搜尋關鍵字或清空搜尋瀏覽推薦列表。",
                    )
                    .to_string(),
            ),
            None,
            theme,
        ));
        return body_col.into_element();
    }

    let is_browsing_first_page = skills.market_page == 1
        && skill_market_search_query(&local.market_query.get_untracked()).is_none();

    let snap_for_body = snap.clone();
    let bridge_for_body = bridge.clone();
    let catalog_view = dynamic(move || {
        let expanded = local.market_expanded_group.get();
        let page = market_page_slice(
            &snap_for_body.skills.market_entries,
            snap_for_body.skills.market_page,
            MARKET_PAGE_SIZE,
        );

        let official: Vec<&SkillMarketEntry> = page.iter().filter(|e| e.official).collect();
        let community: Vec<&SkillMarketEntry> = page.iter().filter(|e| !e.official).collect();

        if !is_browsing_first_page || official.is_empty() || community.is_empty() {
            let cards = build_skill_cards(
                page.iter().collect::<Vec<_>>(),
                &snap_for_body,
                locale,
                theme,
                bridge_for_body.clone(),
            );
            return card_grid(cards, columns, 12.0).into_element();
        }

        if let Some(group_key) = expanded {
            let (title, list) = if group_key == "official" {
                (
                    locale.tr("Official & Featured", "精选与官方", "精選與官方"),
                    official,
                )
            } else {
                (
                    locale.tr("Community Skills", "社区技能", "社群技能"),
                    community,
                )
            };
            let count_str = list.len().to_string();
            let cards =
                build_skill_cards(list, &snap_for_body, locale, theme, bridge_for_body.clone());
            return view()
                .w_full()
                .flex_col()
                .gap(px(14.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .child(quiet_back_btn(
                            locale.tr("Discover", "发现", "探索"),
                            theme,
                            move || local.market_expanded_group.set(None),
                        )),
                )
                .child(section_heading(title, Some(count_str), None, None, theme))
                .child(card_grid(cards, columns, 12.0))
                .into_element();
        }

        let mut sections = view().w_full().flex_col().gap(px(28.0));

        let off_total = official.len();
        let off_more = (off_total > SKILL_PREVIEW_LIMIT).then(|| {
            see_all_btn(
                locale.tr("See all", "查看全部", "查看全部"),
                theme,
                move || {
                    local.market_expanded_group.set(Some("official"));
                },
            )
        });
        let off_cards = build_skill_cards(
            official.into_iter().take(SKILL_PREVIEW_LIMIT).collect(),
            &snap_for_body,
            locale,
            theme,
            bridge_for_body.clone(),
        );
        sections = sections.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(12.0))
                .child(section_heading(
                    locale.tr("Featured & Official", "精选与官方", "精選與官方"),
                    Some(off_total.to_string()),
                    Some(
                        locale
                            .tr(
                                "Curated instruction bundles maintained by verified publishers",
                                "由官方及认证团队维护的精选技能包",
                                "由官方及認證團隊維護的精選技能包",
                            )
                            .to_string(),
                    ),
                    off_more,
                    theme,
                ))
                .child(card_grid(off_cards, columns, 12.0)),
        );

        let comm_total = community.len();
        let comm_more = (comm_total > SKILL_PREVIEW_LIMIT).then(|| {
            see_all_btn(
                locale.tr("See all", "查看全部", "查看全部"),
                theme,
                move || {
                    local.market_expanded_group.set(Some("community"));
                },
            )
        });
        let comm_cards = build_skill_cards(
            community.into_iter().take(SKILL_PREVIEW_LIMIT).collect(),
            &snap_for_body,
            locale,
            theme,
            bridge_for_body.clone(),
        );
        sections = sections.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(12.0))
                .child(section_heading(
                    locale.tr("Community Skills", "社区热门", "社群熱門"),
                    Some(comm_total.to_string()),
                    None,
                    comm_more,
                    theme,
                ))
                .child(card_grid(comm_cards, columns, 12.0)),
        );

        sections.into_element()
    });

    body_col = body_col.child(catalog_view);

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
                move |page| {
                    local.market_expanded_group.set(None);
                    b_page.send(ManagementCommand::SetSkillMarketPage { page });
                },
            )));

        let browsing = skill_market_search_query(&local.market_query.get_untracked()).is_none();
        if browsing && skills.market_next_cursor.is_some() {
            let b_more = bridge.clone();
            pager_row = pager_row.child(secondary_btn(
                if skills.market_loading_more {
                    locale.tr("Loading", "加载中", "載入中")
                } else {
                    locale.tr("Load more", "加载更多", "載入更多")
                },
                None,
                skills.market_loading_more || skills.market_loading,
                false,
                30.0,
                theme,
                move || b_more.send(ManagementCommand::LoadMoreSkillMarket),
            ));
        }

        body_col = body_col.child(pager_row);
    }

    // Quiet bottom authoring escape hatch
    let b_new = bridge.clone();
    let b_imp = bridge;
    let footer_cta = view()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .rounded(px(11.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            text(locale.tr(
                "Author your own workflow instructions or import from local agents.",
                "想沉淀自己的工作流规范？可手动创建 SKILL.md 或导入本地技能。",
                "想沉澱自己的工作流規範？可手動建立 SKILL.md 或匯入本機技能。",
            ))
            .text_size(px(12.5))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(ghost_btn(
                    locale.tr("Import local", "导入本地技能", "匯入本機技能"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_imp.send(ManagementCommand::OpenSkillImport),
                ))
                .child(secondary_btn(
                    locale.tr("Create Skill", "新建 Skill", "新增 Skill"),
                    Some(icons::plus()),
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenSkillEditor { skill_id: None }),
                )),
        );

    body_col.child(footer_cta).into_element()
}

fn build_skill_cards(
    entries: Vec<&SkillMarketEntry>,
    snap: &ManagementSnapshot,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> Vec<AnyElement> {
    let skills = &snap.skills;
    entries
        .into_iter()
        .map(|entry| {
            let origin = format!("market:{}", entry.id);
            let installed = skills
                .skills
                .iter()
                .any(|s| s.source_uri.as_deref() == Some(origin.as_str()));
            let summary = match entry.summary.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(text) => SkillSummaryState::Loaded(text),
                None => match skills.market_summaries.get(&entry.id) {
                    Some(s) if !s.trim().is_empty() => SkillSummaryState::Loaded(s.as_str()),
                    Some(_) => SkillSummaryState::Empty,
                    None => SkillSummaryState::Loading,
                },
            };
            let icon_uri = entry
                .icon_url
                .as_deref()
                .and_then(|u| snap.market_icons.get(u))
                .map(String::as_str);

            render_skill_market_card(
                entry,
                summary,
                installed,
                icon_uri,
                locale,
                theme,
                bridge.clone(),
            )
        })
        .collect()
}

enum SkillSummaryState<'a> {
    Loaded(&'a str),
    Loading,
    Empty,
}

fn render_skill_market_card(
    entry: &SkillMarketEntry,
    summary: SkillSummaryState<'_>,
    installed: bool,
    icon_uri: Option<&str>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let id_open = entry.id.clone();
    let b_open = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;

    // Single trust signal: official entries display a crisp verified glyph beside the title;
    // community entries show compact install count in the subtitle.
    let title_badge = entry.official.then(|| {
        let tip = locale.tr("Official publisher", "官方认证发布者", "官方認證發布者");
        view()
            .tooltip(tonal_tooltip(tip, theme))
            .child(
                svg(icons::check_circle())
                    .size(px(13.5))
                    .flex_shrink_0()
                    .text_color(theme.info),
            )
            .into_element()
    });

    let subtitle = if entry.official || entry.installs == 0 {
        format!("{} · Skill", entry.source)
    } else {
        format!(
            "{} · {}",
            entry.source,
            locale.tr_fmt(
                "{n} installs",
                "{n} 安装",
                "{n} 安裝",
                &[("n", format_compact_number(entry.installs))],
            )
        )
    };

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
        SkillSummaryState::Loaded(s) => card_summary_text(s, false, theme),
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

    let icon = catalog_identity_tile(
        &entry.id,
        &entry.name,
        icon_uri,
        icons::sparkles(),
        40.0,
        theme,
    )
    .into_element();

    catalog_card_frame(
        icon,
        entry.name.clone(),
        title_badge,
        subtitle,
        action_btn,
        desc_el,
        theme,
        move || {
            b_open.send(ManagementCommand::BeginSkillMarketInstall {
                entry_id: id_open.clone(),
            })
        },
    )
}

/// Open-canvas (`1024px` stage) Skill Catalog Detail & Install Review page.
pub fn render_skill_install_review(
    snap: &ManagementSnapshot,
    target: SkillMarketEntry,
    local: SkillsLocalState,
    workbench_width: f32,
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
    let inner_width =
        (workbench_width.min(DETAIL_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(inner_width);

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

    let b_confirm = bridge.clone();
    let install_cta = accent_cta_btn(
        install_label,
        None,
        install_disabled,
        32.0,
        theme,
        move || {
            let enable_agent_ids: Vec<String> =
                local.install_agents.get_untracked().into_iter().collect();
            b_confirm.send(ManagementCommand::ConfirmSkillMarketInstall { enable_agent_ids });
        },
    );

    let title_badge = target.official.then(|| {
        svg(icons::check_circle())
            .size(px(16.0))
            .flex_shrink_0()
            .text_color(theme.info)
            .into_element()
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

    let hero = detail_hero_header(
        catalog_identity_tile(
            &target.id,
            &target.name,
            icon_uri,
            icons::sparkles(),
            56.0,
            theme,
        )
        .into_element(),
        target.name.clone(),
        title_badge,
        Some(meta_line),
        summary,
        vec![install_cta],
        theme,
    );

    // 4-Column Metadata Facts Strip
    let agents_for_fact = snap.agents.clone();
    let agents_fact_value = dynamic(move || {
        let selected: Vec<String> = local.install_agents.get().into_iter().collect();
        facts_agents_summary(&selected, &agents_for_fact, locale, theme)
    });

    let installs_fact = if target.installs > 0 {
        format_compact_number(target.installs)
    } else {
        "—".to_string()
    };
    let size_fact = skills
        .market_document
        .as_ref()
        .map(|doc| {
            if doc.files.is_empty() {
                format_bytes(doc.bytes)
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
        .unwrap_or_else(|| {
            if skills.market_preview_loading {
                locale.tr("Loading", "读取中", "讀取中").to_string()
            } else {
                "—".to_string()
            }
        });

    let facts = facts_strip(
        vec![
            FactItem::custom(
                locale.tr("Works with", "适用于", "適用於"),
                agents_fact_value,
            ),
            FactItem::text(
                locale.tr("Repository", "来源仓库", "來源儲存庫"),
                target.source.clone(),
                true,
                theme,
            ),
            FactItem::text(
                locale.tr("Installs", "安装量", "安裝量"),
                installs_fact,
                false,
                theme,
            ),
            FactItem::text(
                locale.tr("Bundle size", "包体大小", "套件大小"),
                size_fact,
                false,
                theme,
            ),
        ],
        theme,
    );

    // Left main column: SKILL.md preview + bundled files + Agent enablement matrix
    let mut main_col = view().w_full().flex_col().gap(px(20.0));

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
                .max_h(px(380.0))
                .p(px(14.0))
                .child(scroll().w_full().max_h(px(352.0)).child(markdown_view(
                    doc.body.clone(),
                    "",
                    theme,
                    move |url| b_md.send(ManagementCommand::OpenExternalUrl { url }),
                )))
                .into_element(),
        );
        items
    } else {
        let retry_id = target.id.clone();
        let b_retry = bridge.clone();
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

    main_col = main_col.child(section_card(
        Some(locale.tr(
            "Instructions (SKILL.md)",
            "技能说明（SKILL.md）",
            "技能說明（SKILL.md）",
        )),
        None,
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
                            .text_size(px(12.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(format_bytes(file.bytes))
                            .text_size(px(11.0))
                            .tabular_nums()
                            .text_color(theme.fg_muted),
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
        main_col = main_col.child(section_card(
            Some(locale.tr("Bundled files", "附带文件", "附帶檔案")),
            None,
            None,
            bundle_items,
            theme,
        ));
    }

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
    main_col = main_col.child(matrix_slot);

    // Right inspector column: "Before you install" + "Publisher"
    let mut prereq_rows: Vec<AnyElement> = vec![
        inspector_note_row(
            icons::check_circle(),
            theme.success,
            locale.tr("No credentials needed", "无需额外密钥", "無需額外金鑰"),
            locale.tr(
                "Skills are pure text instruction bundles and do not require sign-in or API tokens.",
                "Skill 为纯文本指令集，无需登录账号或配置 API 密钥。",
                "Skill 為純文字指令集，無需登入帳號或設定 API 金鑰。",
            ),
            theme,
        ),
        inspector_note_row(
            icons::folder(),
            theme.fg_muted,
            locale.tr("Stored locally by Vibex", "由 Vibex 本地托管", "由 Vibex 本機託管"),
            locale.tr(
                "Unpacked into Vibex's local Skill library and synced only to selected agents.",
                "解包至 Vibex 本地技能库，仅同步给勾选启用的 Agent。",
                "解包至 Vibex 本機技能庫，僅同步給勾選啟用的 Agent。",
            ),
            theme,
        ),
    ];
    if let Some(doc) = &skills.market_document
        && !doc.skipped_files.is_empty()
    {
        prereq_rows.push(inspector_note_row(
            icons::alert_triangle(),
            theme.warning,
            locale.tr("Some files skipped", "部分文件已跳过", "部分檔案已略過"),
            locale.tr(
                "Non-text or oversized files from the repository were excluded by safety limits.",
                "出于安全限制，仓库中的非文本或超大文件已被自动排除。",
                "出於安全限制，儲存庫中的非文字或超大檔案已被自動排除。",
            ),
            theme,
        ));
    }

    let mut pub_rows: Vec<AnyElement> = vec![
        view()
            .w_full()
            .py(px(6.0))
            .flex_col()
            .gap(px(2.0))
            .child(
                text(target.source.clone())
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(
                text(target.id.clone())
                    .text_size(px(11.0))
                    .font_family(SharedString::from("monospace"))
                    .text_color(theme.fg_muted)
                    .truncate(),
            )
            .into_element(),
    ];

    if let Some(u) = skill_market_repo_url(&target) {
        let tip = u.clone();
        let b_link = bridge.clone();
        pub_rows.push(
            view()
                .w_full()
                .pt(px(6.0))
                .tooltip(tonal_tooltip(tip, theme))
                .child(ghost_btn(
                    locale.tr("Source code", "源代码", "原始碼"),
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

    let side_col = view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(inspector_card(
            locale.tr("Before you install", "安装前须知", "安裝前須知"),
            prereq_rows,
            theme,
        ))
        .child(inspector_card(
            locale.tr("Publisher", "发布者", "發布者"),
            pub_rows,
            theme,
        ));

    // Related items strip (up to 3 peer skills)
    let related = pick_related_skill_entries(&skills.market_entries, &target);
    let related_section = (!related.is_empty()).then(|| {
        let cards = build_skill_cards(related, snap, locale, theme, bridge.clone());
        view()
            .w_full()
            .pt(px(12.0))
            .flex_col()
            .gap(px(12.0))
            .child(section_heading(
                locale.tr("More Skills", "同类推荐", "同類推薦"),
                None,
                None,
                None,
                theme,
            ))
            .child(card_grid(cards, columns, 12.0))
    });

    let b_back = bridge;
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
                    locale.tr("Discover", "发现", "探索"),
                    theme,
                    move || b_back.send(ManagementCommand::CancelSkillMarketInstall),
                )),
        )
        .child(hero)
        .child(facts)
        .child(asymmetric_detail_columns(
            inner_width,
            main_col.into_element(),
            side_col.into_element(),
        ))
        .children(related_section);

    let _ = (workbench_card, button);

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

fn pick_related_skill_entries<'a>(
    entries: &'a [SkillMarketEntry],
    target: &SkillMarketEntry,
) -> Vec<&'a SkillMarketEntry> {
    let mut peers: Vec<(u8, &'a SkillMarketEntry)> = entries
        .iter()
        .filter(|e| e.id != target.id)
        .map(|e| {
            let mut score = 0u8;
            if e.source == target.source {
                score += 3;
            }
            if e.official == target.official {
                score += 1;
            }
            (score, e)
        })
        .collect();
    peers.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.installs.cmp(&a.1.installs)));
    peers.into_iter().take(3).map(|(_, e)| e).collect()
}
