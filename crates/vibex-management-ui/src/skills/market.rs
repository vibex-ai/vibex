//! Skill Market catalog grid, browse sort / search mode, local pager + Load more,
//! and full SKILL.md Markdown preview install review.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{SkillMarketEntry, SkillMarketSort};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, breadcrumb_header, callout_banner, empty_state,
    filter_chip_bar, format_bytes, format_compact_number, ghost_btn, icons, markdown_view,
    mix_hsla, muted_pill, pagination_bar, primary_btn, secondary_btn, section_card, skeleton_bar,
    status_badge, text_field_interactive, tonal_tile, tonal_tooltip,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot,
        SKILL_BUNDLE_VISIBLE_ROWS, market_page_slice, skill_market_repo_url,
        skill_market_search_query,
    },
    shared::{MatrixAgentRow, agent_enablement_matrix_card, resource_mark_slot},
    skills::SkillsLocalState,
};

/// Top-level Skills Market router (catalog grid vs install review).
pub fn render_skills_market(
    snap: ManagementSnapshot,
    local: SkillsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if let Some(target) = snap.skills.market_install_target.clone() {
        return render_skill_install_review(&snap, target, local, theme, bridge);
    }
    render_skills_market_catalog(&snap, local, theme, bridge)
}

fn render_skills_market_catalog(
    snap: &ManagementSnapshot,
    local: SkillsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let skills = &snap.skills;

    let b_change = bridge.clone();
    let b_submit = bridge.clone();
    let search_input = text_field_interactive(
        move || local.market_query.get(),
        locale.tr(
            "Search published Skills",
            "搜索公开 Skill",
            "搜尋公開 Skill",
        ),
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
    );

    let b_sort = bridge.clone();
    let active_sort = skills.market_sort;
    let sort_or_hint = dynamic(move || {
        let raw = local.market_query.get();
        let trimmed_len = raw.trim().chars().count();
        if skill_market_search_query(&raw).is_some() {
            return view()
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
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(filter_chip_bar(
                vec![
                    FilterChipItem::new("recommended", locale.tr("Recommended", "推荐", "推薦")),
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
                text(locale.tr(
                    "Type 2 or more characters to search.",
                    "请输入至少 2 个字符进行搜索。",
                    "請輸入至少 2 個字元進行搜尋。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        }
        row.into_element()
    });

    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(locale.tr("Skill market", "Skill 市场", "Skill 市集"))
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Browse published Skills. The full text is previewed before install.",
                        "浏览公开 Skill 目录。安装前可完整预览 SKILL.md 与附带文件。",
                        "瀏覽公開 Skill 目錄。安裝前可完整預覽 SKILL.md 與附帶檔案。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(view().flex_1().min_w(px(220.0)).child(search_input))
                .child(sort_or_hint),
        );

    let mut body_col = view()
        .w_full()
        .px(px(24.0))
        .pb(px(18.0))
        .flex_col()
        .gap(px(12.0));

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
        let mut skel = view().w_full().flex_col().gap(px(10.0));
        for _ in 0..4 {
            skel = skel.child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_card)
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(skeleton_bar(Some(38.0), 38.0, theme))
                    .child(
                        view()
                            .flex_1()
                            .flex_col()
                            .gap(px(6.0))
                            .child(skeleton_bar(Some(180.0), 13.0, theme))
                            .child(skeleton_bar(None, 11.0, theme)),
                    ),
            );
        }
        body_col = body_col.child(skel);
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
        let mut grid = view().w_full().flex_row().flex_wrap().gap(px(10.0));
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

            grid = grid.child(render_skill_market_card(
                entry,
                summary,
                installed,
                icon_uri,
                locale,
                theme,
                bridge.clone(),
            ));
        }
        body_col = body_col.child(grid);
    }

    let total_pages = skills
        .market_entries
        .len()
        .div_ceil(MARKET_PAGE_SIZE)
        .max(1);
    let b_page = bridge.clone();
    let mut footer = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .py(px(10.0))
        .bg(theme.surface_card)
        .flex_row()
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
        footer = footer.child(secondary_btn(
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

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body_col))
        .child(footer)
        .into_element()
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
    let hover_bg = mix_hsla(
        theme.surface_card,
        theme.fg,
        if theme.dark { 0.06 } else { 0.035 },
    );

    let mut title_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            text(entry.name.clone())
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if installed {
        title_row = title_row.child(status_badge(
            locale.tr("Installed", "已安装", "已安裝"),
            theme.success,
        ));
    }
    if entry.official {
        title_row = title_row.child(status_badge(
            locale.tr("Official", "官方", "官方"),
            theme.info,
        ));
    }

    let meta = if entry.installs > 0 {
        format!(
            "{} · {}",
            entry.source,
            locale.tr_fmt(
                "{n} installs",
                "{n} 次安装",
                "{n} 次安裝",
                &[("n", format_compact_number(entry.installs))],
            )
        )
    } else {
        entry.source.clone()
    };

    let desc_el = match summary {
        SkillSummaryState::Loaded(s) => view()
            .w_full()
            .max_h(px(35.0))
            .overflow_hidden()
            .child(
                text(s.to_string())
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(theme.fg_secondary),
            )
            .into_element(),
        SkillSummaryState::Loading => view()
            .w_full()
            .h(px(35.0))
            .flex_col()
            .justify_center()
            .gap(px(5.0))
            .child(skeleton_bar(Some(210.0), 11.0, theme))
            .child(skeleton_bar(Some(140.0), 11.0, theme))
            .into_element(),
        SkillSummaryState::Empty => view()
            .w_full()
            .max_h(px(35.0))
            .overflow_hidden()
            .child(
                text(locale.tr(
                    "No description published",
                    "发布者未提供简介",
                    "發布者未提供簡介",
                ))
                .text_size(px(12.0))
                .line_height(px(17.5))
                .text_color(theme.fg_muted),
            )
            .into_element(),
    };

    let mut card_body = view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .child(resource_mark_slot(icon_uri, icons::sparkles(), 36.0, theme))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(title_row)
                        .child(
                            text(meta)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(desc_el);

    if !entry.slug.trim().is_empty() {
        card_body = card_body.child(
            view()
                .w_full()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .bg(theme.nested_tile_bg())
                .child(
                    text(entry.slug.clone())
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    }

    let mut links = view().flex_row().items_center().gap(px(4.0));
    if let Some(repo_url) = skill_market_repo_url(entry) {
        let u = repo_url.clone();
        let b_link = bridge.clone();
        links = links.child(
            view()
                .tooltip(tonal_tooltip(repo_url, theme))
                .child(ghost_btn(
                    locale.tr("Repository", "仓库", "儲存庫"),
                    None,
                    false,
                    false,
                    28.0,
                    theme,
                    move || b_link.send(ManagementCommand::OpenExternalUrl { url: u.clone() }),
                )),
        );
    }

    let id_card = entry.id.clone();
    let b_card = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;
    let install_label = if installed {
        locale.tr("Reinstall", "重新安装", "重新安裝")
    } else {
        locale.tr("Install", "安装", "安裝")
    };

    view()
        .flex_1()
        .min_w(px(280.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .p(px(14.0))
        .flex_col()
        .justify_between()
        .gap(px(10.0))
        .child(
            button()
                .on_press(move || {
                    b_card.send(ManagementCommand::BeginSkillMarketInstall {
                        entry_id: id_card.clone(),
                    })
                })
                .w_full()
                .rounded(px(8.0))
                .bg(rgba(0x00000000))
                .transition_colors()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .child(card_body),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(links)
                .child(secondary_btn(
                    install_label,
                    None,
                    false,
                    false,
                    28.0,
                    theme,
                    move || {
                        b_btn.send(ManagementCommand::BeginSkillMarketInstall {
                            entry_id: id_btn.clone(),
                        })
                    },
                )),
        )
        .into_element()
}

fn render_skill_install_review(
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
        ghost_btn(
            locale.tr("Repository", "仓库", "儲存庫"),
            None,
            false,
            false,
            28.0,
            theme,
            move || b_link.send(ManagementCommand::OpenExternalUrl { url: u.clone() }),
        )
    });

    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .child(breadcrumb_header(
            vec![
                locale
                    .tr("Skill market", "Skill 市场", "Skill 市集")
                    .to_string(),
                target.name.clone(),
            ],
            repo_action,
            theme,
            move |idx| {
                if idx == 0 {
                    b_back.send(ManagementCommand::CancelSkillMarketInstall);
                }
            },
        ));

    let mut body = view()
        .w_full()
        .px(px(24.0))
        .pb(px(24.0))
        .flex_col()
        .gap(px(14.0));

    // Identity summary card
    let mut badges = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(muted_pill(target.source.clone(), true, theme));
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
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(theme.surface_card)
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(resource_mark_slot(icon_uri, icons::sparkles(), 40.0, theme))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(target.name.clone())
                            .text_size(px(15.0))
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
        .px(px(24.0))
        .py(px(12.0))
        .bg(theme.surface_card)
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
                b_confirm.send(ManagementCommand::ConfirmSkillMarketInstall { enable_agent_ids });
            },
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body))
        .child(footer)
        .into_element()
}
