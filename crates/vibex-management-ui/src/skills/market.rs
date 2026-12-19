//! Skills catalog grid (1–3 equal-width engineering cards, in-flow pagination
//! with load-more support) and centered install review workbench (full SKILL.md
//! Markdown preview, bundled files, repository link, agent enablement matrix).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::SkillMarketEntry;
use vibex_nsh_ui::{
    NshLocale, NshTheme, breadcrumb_header, callout_banner, card_grid, centered_stage,
    clamp_card_summary, empty_state, format_bytes, format_compact_number, ghost_btn, icons,
    markdown_view, muted_pill, outline_action_btn, pagination_bar, primary_btn, secondary_btn,
    section_card, skeleton_bar, status_badge, tonal_tile, tonal_tooltip, workbench_card,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot,
        SKILL_BUNDLE_VISIBLE_ROWS, market_page_slice, skill_market_repo_url,
        skill_market_search_query,
    },
    shared::{
        DETAIL_STAGE_MAX_WIDTH, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        agent_enablement_matrix_card, installed_capsule_btn, resource_mark_slot,
    },
    skills::SkillsLocalState,
};

/// Embedded Skills catalog body rendered inside the centered 1120px workbench
/// scroll stream (strictly 1–3 columns + in-flow pagination bar).
pub fn render_skills_market_content(
    snap: &ManagementSnapshot,
    local: SkillsLocalState,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let skills = &snap.skills;

    let mut body_col = view().w_full().flex_col().gap(px(14.0));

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
        let mut skeleton_cards = Vec::with_capacity(6);
        for _ in 0..6 {
            skeleton_cards.push(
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
                                    .child(skeleton_bar(Some(88.0), 10.0, theme)),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(6.0))
                            .child(skeleton_bar(None, 11.0, theme))
                            .child(skeleton_bar(Some(180.0), 11.0, theme)),
                    )
                    .into_element(),
            );
        }
        body_col = body_col.child(card_grid(skeleton_cards, columns, 14.0));
    } else if page_entries.is_empty() {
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
    } else {
        let mut cards = Vec::with_capacity(page_entries.len());
        for entry in page_entries {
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

            cards.push(render_skill_market_card(
                entry,
                summary,
                installed,
                icon_uri,
                locale,
                theme,
                bridge.clone(),
            ));
        }
        body_col = body_col.child(card_grid(cards, columns, 14.0));
    }

    // In-flow pagination directly below the card grid (eliminates bottom black void).
    if !skills.market_entries.is_empty() || skills.market_page > 1 {
        let total_pages = skills
            .market_entries
            .len()
            .div_ceil(MARKET_PAGE_SIZE)
            .max(1);
        let b_page = bridge.clone();
        let mut pager_row = view()
            .w_full()
            .mt(px(8.0))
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

        let browsing = skill_market_search_query(&local.market_query.get_untracked()).is_none();
        if browsing && skills.market_next_cursor.is_some() {
            let b_more = bridge;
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

    body_col.into_element()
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
    let id_head = entry.id.clone();
    let b_head = bridge.clone();
    let id_body = entry.id.clone();
    let b_body = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;

    // Header left (clickable): 36px hairline icon tile + single-line truncated title
    // + at most one compact Official badge.
    let mut name_row = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(entry.name.clone())
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if entry.official {
        name_row = name_row.child(status_badge(
            locale.tr("Official", "官方", "官方"),
            theme.info,
        ));
    }

    let head_trigger = button()
        .on_press(move || {
            b_head.send(ManagementCommand::BeginSkillMarketInstall {
                entry_id: id_head.clone(),
            })
        })
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .bg(rgba(0x00000000))
        .child(resource_mark_slot(icon_uri, icons::sparkles(), 36.0, theme))
        .child(name_row);

    // Header right (sibling action button — never bubbles into card click).
    let action_btn = if installed {
        installed_capsule_btn(
            locale.tr("Installed", "已安装", "已安裝"),
            26.0,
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

    let header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(head_trigger)
        .child(action_btn);

    // Middle: 2-line description with generous line-height & zero vertical clipping.
    let desc_el: AnyElement = match summary {
        SkillSummaryState::Loaded(s) => view()
            .w_full()
            .min_h(px(40.0))
            .pb(px(2.0))
            .child(
                text(clamp_card_summary(s, 84))
                    .text_size(px(12.0))
                    .line_height(px(19.0))
                    .text_color(theme.fg_secondary),
            )
            .into_element(),
        SkillSummaryState::Loading => view()
            .w_full()
            .min_h(px(40.0))
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .child(skeleton_bar(Some(210.0), 11.0, theme))
            .child(skeleton_bar(Some(140.0), 11.0, theme))
            .into_element(),
        SkillSummaryState::Empty => view()
            .w_full()
            .min_h(px(40.0))
            .pb(px(2.0))
            .child(
                text(locale.tr(
                    "No description published. Click to preview SKILL.md.",
                    "发布者未提供简介，点击预览完整 SKILL.md。",
                    "發布者未提供簡介，點擊預覽完整 SKILL.md。",
                ))
                .text_size(px(12.0))
                .line_height(px(19.0))
                .text_color(theme.fg_muted),
            )
            .into_element(),
    };

    let middle_trigger = button()
        .on_press(move || {
            b_body.send(ManagementCommand::BeginSkillMarketInstall {
                entry_id: id_body.clone(),
            })
        })
        .w_full()
        .bg(rgba(0x00000000))
        .flex_col()
        .items_start()
        .child(desc_el);

    // Bottom: restrained 11px single-line engineering footnote.
    let mut footnote = view()
        .w_full()
        .pt(px(9.0))
        .border_t_1()
        .border_t_color(theme.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(entry.source.clone())
                .text_size(px(11.0))
                .font_family(SharedString::from("monospace"))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if entry.installs > 0 {
        footnote = footnote.child(
            text(locale.tr_fmt(
                "{n} installs",
                "{n} 次安装",
                "{n} 次安裝",
                &[("n", format_compact_number(entry.installs))],
            ))
            .text_size(px(11.0))
            .tabular_nums()
            .text_color(theme.fg_muted)
            .flex_shrink_0(),
        );
    }

    workbench_card(theme)
        .p(px(14.0))
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(header_row)
                .child(middle_trigger),
        )
        .child(footnote)
        .into_element()
}

/// Centered (`max-w: 920px`) Skill Install Review page with breadcrumb back
/// navigation, Repository link, full `SKILL.md` Markdown preview, bundled files
/// list, and Agent enablement matrix.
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

    let b_back = bridge.clone();
    let repo_action = skill_market_repo_url(&target).map(|u| {
        let b_link = bridge.clone();
        let tip = u.clone();
        view()
            .tooltip(tonal_tooltip(tip, theme))
            .child(ghost_btn(
                locale.tr("Repository", "仓库", "儲存庫"),
                Some(icons::external_link()),
                false,
                false,
                28.0,
                theme,
                move || b_link.send(ManagementCommand::OpenExternalUrl { url: u.clone() }),
            ))
            .into_element()
    });

    let header = view()
        .w_full()
        .flex_shrink_0()
        .pt(px(20.0))
        .pb(px(12.0))
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            breadcrumb_header(
                vec![
                    format!("← {}", locale.tr("Skills", "Skills 技能", "Skills 技能")),
                    locale
                        .tr("Browse Catalog", "浏览目录", "瀏覽目錄")
                        .to_string(),
                    target.name.clone(),
                ],
                repo_action,
                theme,
                move |idx| {
                    if idx == 0 {
                        b_back.send(ManagementCommand::CloseSkillMarket);
                    } else if idx == 1 {
                        b_back.send(ManagementCommand::CancelSkillMarketInstall);
                    }
                },
            ),
        ));

    let mut body = view().w_full().pb(px(28.0)).flex_col().gap(px(14.0));

    // Identity summary card
    let mut badges = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(muted_pill(target.source.clone(), true, theme));
    if !target.slug.trim().is_empty() {
        badges = badges.child(muted_pill(target.slug.clone(), true, theme));
    }
    if target.official {
        badges = badges.child(status_badge(
            locale.tr("Official", "官方", "官方"),
            theme.info,
        ));
    }
    if target.installs > 0 {
        badges = badges.child(muted_pill(
            locale.tr_fmt(
                "{n} installs",
                "{n} 次安装",
                "{n} 次安裝",
                &[("n", format_compact_number(target.installs))],
            ),
            false,
            theme,
        ));
    }

    body = body.child(
        view()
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
                        text(target.name.clone())
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(badges),
            ),
    );

    // SKILL.md document preview section
    let too_large = skills
        .market_document
        .as_ref()
        .is_some_and(|doc| doc.too_large);
    let doc_children: Vec<AnyElement> = if skills.market_preview_loading {
        vec![
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(skeleton_bar(Some(220.0), 14.0, theme))
                .child(skeleton_bar(None, 12.0, theme))
                .child(skeleton_bar(None, 12.0, theme))
                .child(skeleton_bar(Some(300.0), 12.0, theme))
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
                .max_h(px(360.0))
                .p(px(12.0))
                .child(scroll().w_full().max_h(px(336.0)).child(markdown_view(
                    doc.body.clone(),
                    "",
                    theme,
                    move |url| b_md.send(ManagementCommand::OpenExternalUrl { url }),
                )))
                .into_element(),
        );
        items.push(
            text(locale.tr_fmt(
                "Manifest size: {bytes}",
                "文档大小：{bytes}",
                "文件大小：{bytes}",
                &[("bytes", format_bytes(doc.bytes))],
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted)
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
                true,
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

    body = body.child(section_card(
        Some(locale.tr("Skill body", "Skill 正文预览", "Skill 正文預覽")),
        None,
        None,
        doc_children,
        theme,
    ));

    // Bundle files section
    if let Some(doc) = &skills.market_document
        && (!doc.files.is_empty() || !doc.skipped_files.is_empty())
    {
        let mut bundle_items: Vec<AnyElement> = Vec::new();
        for file in doc.files.iter().take(SKILL_BUNDLE_VISIBLE_ROWS) {
            bundle_items.push(
                tonal_tile(theme)
                    .px(px(10.0))
                    .py(px(7.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(file.path.clone())
                            .text_size(px(11.5))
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
        body = body.child(section_card(
            Some(locale.tr("Bundled files", "附带文件", "附帶檔案")),
            None,
            None,
            bundle_items,
            theme,
        ));
    }

    // Reactive agent enablement matrix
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
    body = body.child(matrix_slot);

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

    let b_cancel = bridge.clone();
    let b_confirm = bridge;
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .py(px(12.0))
        .bg(theme.card_surface)
        .border_t_1()
        .border_t_color(theme.divider_border)
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    busy,
                    false,
                    32.0,
                    theme,
                    move || b_cancel.send(ManagementCommand::CancelSkillMarketInstall),
                ))
                .child(primary_btn(
                    install_label,
                    None,
                    install_disabled,
                    32.0,
                    theme,
                    move || {
                        let enable_agent_ids: Vec<String> =
                            local.install_agents.get_untracked().into_iter().collect();
                        b_confirm.send(ManagementCommand::ConfirmSkillMarketInstall {
                            enable_agent_ids,
                        });
                    },
                )),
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
                    body,
                )),
        )
        .child(footer)
        .into_element()
}
