//! Gateway Routing tab: GPU live route stage (`RouteStageCanvas`), Trace/Story
//! narrative panel with Replay / Back to live, and searchable / filterable
//! Request Records table with local day range selector, Load older, and Clear.
//!
//! Three-tier surface hierarchy with 1px soft hairlines — strictly zero
//! price/cost/quota or remaining-% displays.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_nsh_ui::{
    DropdownOption, FilterChipItem, NshLocale, NshTheme, danger_btn, filter_chip_bar, ghost_btn,
    icons, muted_pill, search_bar, secondary_btn, section_card, select_dropdown, status_pill,
    tonal_tile, with_alpha,
};

use crate::{
    bridge::{
        GatewayLiveRequestView, ManagementBridge, ManagementCommand, ManagementSnapshot,
        RouteRequestOutcomeFilter, format_compact_tokens,
    },
    overlays::ConfirmModalState,
    providers::{ProvidersLocalState, route_stage_canvas::render_route_stage_canvas},
};

/// Render the Gateway `Routing` tab (Route Map + Story + Request Records).
pub fn render_gateway_routing_tab(
    snap: &ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let gw = &snap.providers_section.gateway_detail;
    let live = &snap.gateway_live;

    let pinned_request = live
        .pinned_request_id
        .as_deref()
        .and_then(|id| live.requests.iter().find(|r| r.id == id));

    // ── 1. Top Route Map Card ────────────────────────────────────────────
    let mode_badge = if pinned_request.is_some() {
        status_pill(
            locale.tr("Picked", "已选中", "已選取"),
            theme.primary,
            true,
            theme,
        )
    } else {
        status_pill(
            locale.tr("Live", "实时", "即時"),
            if live.inflight_count > 0 {
                theme.success
            } else {
                theme.fg_muted
            },
            true,
            theme,
        )
    };

    let latest_failure_id = live
        .requests
        .iter()
        .find(|r| !r.succeeded)
        .map(|r| r.id.clone());

    let b_fail = bridge.clone();
    let fail_id_for_btn = latest_failure_id.clone();

    let mut stats_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(mode_badge)
        .child(
            text(locale.tr_fmt(
                "{total} requests · {rerouted} rerouted",
                "{total} 条请求 · {rerouted} 次故障转移",
                "{total} 筆請求 · {rerouted} 次容錯移轉",
                &[
                    ("total", live.total_requests.to_string()),
                    ("rerouted", live.rerouted_requests.to_string()),
                ],
            ))
            .text_size(px(11.5))
            .tabular_nums()
            .text_color(theme.fg_muted),
        );

    if live.failed_requests > 0 {
        let label = locale.tr_fmt(
            "{failed} failed",
            "{failed} 次失败",
            "{failed} 次失敗",
            &[("failed", live.failed_requests.to_string())],
        );
        if let Some(fail_id) = fail_id_for_btn {
            stats_row = stats_row.child(
                button()
                    .on_press(move || {
                        b_fail.send(ManagementCommand::PinGatewayRequest {
                            request_id: Some(fail_id.clone()),
                        });
                    })
                    .px(px(8.0))
                    .h(px(22.0))
                    .rounded_full()
                    .bg(theme.status_pill_bg(theme.danger))
                    .hover(|s| s.bg(with_alpha(theme.danger, 0.24)))
                    .flex_row()
                    .items_center()
                    .child(
                        text(label)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(theme.danger),
                    ),
            );
        } else {
            stats_row = stats_row.child(status_pill(label, theme.danger, false, theme));
        }
    }

    let stage = render_route_stage_canvas(
        live,
        local,
        gw.display_name.clone(),
        gw.state_label.clone(),
        gw.state_tone,
        pinned_request,
        locale,
        theme,
    );

    let story = render_route_story_panel(
        pinned_request.or_else(|| live.requests.first()),
        pinned_request.is_some(),
        locale,
        theme,
        bridge.clone(),
    );

    let map_card = section_card(
        Some(locale.tr("Route map", "实时路由图", "即時路由圖")),
        Some(locale.tr(
            "Watch requests travel from Agents through the Gateway to Providers, or pick any record below to replay its walk.",
            "实时查看请求如何经由网关路由至各供应商，或点击下方任意记录回放其完整路径。",
            "即時查看請求如何經由閘道路由至各供應商，或點擊下方任意記錄重播其完整路徑。",
        )),
        Some(stats_row.into_element()),
        vec![
            view()
                .w_full()
                .p(px(8.0))
                .flex_col()
                .gap(px(10.0))
                .child(stage)
                .child(story)
                .into_element(),
        ],
        theme,
    );

    // ── 2. Bottom Request Records Card ───────────────────────────────────
    let query = local.routes_search.get().trim().to_lowercase();
    let outcome_filter = local.routes_outcome_filter.get();

    let filtered: Vec<&GatewayLiveRequestView> = live
        .requests
        .iter()
        .filter(|req| {
            let outcome_ok = match outcome_filter {
                RouteRequestOutcomeFilter::All => true,
                RouteRequestOutcomeFilter::Succeeded => req.succeeded && req.failover_count == 0,
                RouteRequestOutcomeFilter::Failover => req.succeeded && req.failover_count > 0,
                RouteRequestOutcomeFilter::Failed => !req.succeeded,
            };
            if !outcome_ok {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            req.agent_label.to_lowercase().contains(&query)
                || req.requested_model_label.to_lowercase().contains(&query)
                || req.answered_provider_name.to_lowercase().contains(&query)
                || req.answered_model_id.to_lowercase().contains(&query)
                || req
                    .route_group_label
                    .as_deref()
                    .is_some_and(|g| g.to_lowercase().contains(&query))
        })
        .collect();

    // Day range dropdown (`Live` + 7 local days)
    let active_day_label = live
        .day_options
        .iter()
        .find(|d| d.key == live.active_day_key)
        .map(|d| d.label.clone())
        .unwrap_or_else(|| locale.tr("Live", "实时", "即時").to_string());

    let day_options: Vec<DropdownOption> = live
        .day_options
        .iter()
        .map(|d| DropdownOption::new(d.key.clone(), d.label.clone()))
        .collect();

    let b_day = bridge.clone();
    let day_dropdown = select_dropdown(
        "gateway-route-day-range",
        active_day_label,
        &live.active_day_key,
        day_options,
        false,
        busy,
        136.0,
        local.open_dropdown,
        local.dropdown_search,
        locale,
        theme,
        move |day_key| {
            b_day.send(ManagementCommand::SelectGatewayRequestDay { day_key });
        },
    );

    let outcome_chips = filter_chip_bar(
        vec![
            FilterChipItem::new("all", locale.tr("All", "全部", "全部")),
            FilterChipItem::new("ok", locale.tr("OK", "成功", "成功")),
            FilterChipItem::new("failover", locale.tr("Failover", "故障转移", "容錯移轉")),
            FilterChipItem::new("failed", locale.tr("Failed", "失败", "失敗")),
        ],
        match outcome_filter {
            RouteRequestOutcomeFilter::All => "all",
            RouteRequestOutcomeFilter::Succeeded => "ok",
            RouteRequestOutcomeFilter::Failover => "failover",
            RouteRequestOutcomeFilter::Failed => "failed",
        },
        theme,
        move |id| {
            let next = match id.as_str() {
                "ok" => RouteRequestOutcomeFilter::Succeeded,
                "failover" => RouteRequestOutcomeFilter::Failover,
                "failed" => RouteRequestOutcomeFilter::Failed,
                _ => RouteRequestOutcomeFilter::All,
            };
            local.routes_outcome_filter.set(next);
        },
    );

    let toolbar = view()
        .w_full()
        .p(px(8.0))
        .flex_row()
        .items_center()
        .flex_wrap()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(day_dropdown)
                .child(outcome_chips),
        )
        .child(view().w(px(220.0)).child(search_bar(
            local.routes_search,
            locale.tr(
                "Search Provider, model, or Agent",
                "搜索供应商、模型或 Agent",
                "搜尋供應商、模型或 Agent",
            ),
            true,
            30.0,
            theme,
            |_| {},
        )));

    // 4-column header: Time | Agent · model asked | Answered by | Time · tokens · cache · speed
    let table_head = view()
        .w_full()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .bg(theme.surface_elevated)
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            text(locale.tr("Time", "时间", "時間"))
                .w(px(72.0))
                .flex_shrink_0()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        )
        .child(
            text(locale.tr(
                "Agent · model asked",
                "Agent · 请求模型",
                "Agent · 請求模型",
            ))
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        )
        .child(
            text(locale.tr("Answered by", "响应来源", "回應來源"))
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        )
        .child(
            text(locale.tr(
                "Time · tokens · cache · speed",
                "耗时 · Token · 缓存 · 速率",
                "耗時 · Token · 快取 · 速率",
            ))
            .w(px(210.0))
            .flex_shrink_0()
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        );

    let mut rows_col = view().w_full().flex_col().gap(px(4.0));

    // In-flight live rows at top when viewing Live range
    if live.active_day_key == "live"
        && query.is_empty()
        && outcome_filter == RouteRequestOutcomeFilter::All
    {
        for flight in &live.inflight {
            rows_col = rows_col.child(
                tonal_tile(theme)
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(view().w(px(72.0)).flex_shrink_0().child(status_pill(
                        locale.tr("Live", "进行中", "進行中"),
                        theme.success,
                        true,
                        theme,
                    )))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(flight.agent_label.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(flight.requested_model_label.clone())
                                    .text_size(px(11.5))
                                    .font_family("monospace")
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(
                        text(flight.provider_name.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    )
                    .child(
                        text(locale.tr("Waiting", "等待响应", "等待回應"))
                            .w(px(210.0))
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        }
    }

    if filtered.is_empty() && live.inflight.is_empty() {
        let empty_msg = if live.requests.is_empty() {
            locale.tr(
                "No request in this range. Choose Live or another day above.",
                "该时间范围内没有请求，请选择实时或其他日期。",
                "該時間範圍內沒有請求，請選擇即時或其他日期。",
            )
        } else {
            locale.tr(
                "No request matches. Clear the search or the filter.",
                "没有匹配的请求，请清除搜索或筛选。",
                "沒有符合的請求，請清除搜尋或篩選。",
            )
        };
        rows_col = rows_col.child(
            view()
                .w_full()
                .py(px(22.0))
                .flex_row()
                .justify_center()
                .child(
                    text(empty_msg)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );
    } else {
        for req in &filtered {
            let is_pinned = live.pinned_request_id.as_deref() == Some(req.id.as_str());
            let b_pin = bridge.clone();
            let req_id = req.id.clone();

            let row_bg = if is_pinned {
                theme.tinted_surface(theme.primary)
            } else {
                theme.surface_tile
            };

            let status_color = if !req.succeeded {
                theme.danger
            } else if req.failover_count > 0 {
                theme.warning
            } else {
                theme.success
            };

            let mut metric_parts: Vec<String> = Vec::new();
            if let Some(ms) = req.latency_ms {
                metric_parts.push(format!("{ms} ms"));
            }
            if req.total_tokens > 0 {
                metric_parts.push(format!("{} tok", format_compact_tokens(req.total_tokens)));
            }
            if req.cached_tokens > 0 {
                metric_parts.push(format!(
                    "{} cache",
                    format_compact_tokens(req.cached_tokens)
                ));
            }
            if let Some(tps) = req.tokens_per_sec {
                metric_parts.push(format!("{tps} t/s"));
            }
            let metrics_text = if metric_parts.is_empty() {
                "—".to_string()
            } else {
                metric_parts.join(" · ")
            };

            let answered_text = if req.succeeded {
                format!("{} · {}", req.answered_provider_name, req.answered_model_id)
            } else if let Some(status) = req.status {
                format!("HTTP {status} · {}", req.answered_provider_name)
            } else {
                req.answered_provider_name.clone()
            };

            rows_col = rows_col.child(
                button()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(row_bg)
                    .hover(move |s| {
                        s.bg(if is_pinned {
                            with_alpha(theme.primary, 0.22)
                        } else {
                            theme.surface_hover
                        })
                    })
                    .on_press(move || {
                        b_pin.send(ManagementCommand::PinGatewayRequest {
                            request_id: if is_pinned {
                                None
                            } else {
                                Some(req_id.clone())
                            },
                        });
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        view()
                            .w(px(72.0))
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(status_color),
                            )
                            .child(
                                text(req.time_label.clone())
                                    .text_size(px(11.5))
                                    .tabular_nums()
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(req.agent_label.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(req.requested_model_label.clone())
                                    .text_size(px(11.5))
                                    .font_family("monospace")
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(answered_text)
                                    .text_size(px(12.0))
                                    .text_color(if req.succeeded {
                                        theme.fg_secondary
                                    } else {
                                        theme.danger
                                    })
                                    .truncate(),
                            )
                            .when(req.failover_count > 0, |el| {
                                el.child(status_pill(
                                    format!("+{}", req.failover_count),
                                    theme.warning,
                                    false,
                                    theme,
                                ))
                            }),
                    )
                    .child(
                        text(metrics_text)
                            .w(px(210.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .tabular_nums()
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }
    }

    // Footer: 7-day privacy copy + Load older + Clear (only when unfiltered per spec)
    let is_filtered = !query.is_empty() || outcome_filter != RouteRequestOutcomeFilter::All;
    let b_older = bridge.clone();
    let table_footer = view()
        .w_full()
        .px(px(8.0))
        .pt(px(6.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Kept locally for 7 days. Prompts and responses are never stored here.",
                "仅在本地保留 7 天；此处绝不保存提示词与回复内容。",
                "僅在本機保留 7 天；此處絕不儲存提示詞與回覆內容。",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .when(live.has_more_older, |el| {
                    el.child(secondary_btn(
                        locale.tr("Load older", "加载更早记录", "載入更早記錄"),
                        None,
                        live.loading_requests || busy,
                        true,
                        26.0,
                        theme,
                        move || {
                            b_older.send(ManagementCommand::LoadOlderGatewayRequests);
                        },
                    ))
                })
                .when(!is_filtered, |el| {
                    el.child(danger_btn(
                        locale.tr("Clear", "清空记录", "清空記錄"),
                        Some(icons::trash()),
                        false,
                        busy || live.requests.is_empty(),
                        26.0,
                        theme,
                        move || {
                            confirm_modal.set(Some(ConfirmModalState::ClearGatewayRequests));
                        },
                    ))
                }),
        );

    let shown_badge = muted_pill(
        locale.tr_fmt(
            "{shown} shown",
            "显示 {shown} 条",
            "顯示 {shown} 筆",
            &[("shown", filtered.len().to_string())],
        ),
        true,
        theme,
    );

    let records_card = section_card(
        Some(locale.tr("Request records", "请求记录", "請求記錄")),
        None,
        Some(shown_badge.into_element()),
        vec![
            toolbar.into_element(),
            view()
                .w_full()
                .px(px(8.0))
                .flex_col()
                .gap(px(4.0))
                .child(table_head)
                .child(rows_col)
                .into_element(),
            table_footer.into_element(),
        ],
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(map_card)
        .child(records_card)
        .into_element()
}

/// Trace/Story narrative panel directly beneath the Route Stage Canvas.
fn render_route_story_panel(
    req: Option<&GatewayLiveRequestView>,
    is_pinned: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(req) = req else {
        return tonal_tile(theme)
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .child(
                text(locale.tr(
                    "Send a request from any Agent using a route group to see its route trace here.",
                    "当任意 Agent 通过路由组发起请求时，这里将展示完整的路由轨迹。",
                    "當任意 Agent 透過路由組發起請求時，這裡將顯示完整的路由軌跡。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element();
    };

    let b_replay = bridge.clone();
    let req_id_replay = req.id.clone();
    let b_live = bridge;

    let headline = locale.tr_fmt(
        "{agent} asked for {model}",
        "{agent} 请求了 {model}",
        "{agent} 請求了 {model}",
        &[
            ("agent", req.agent_label.clone()),
            ("model", req.requested_model_label.clone()),
        ],
    );

    let mut actions = view().flex_row().items_center().gap(px(6.0));
    actions = actions.child(secondary_btn(
        locale.tr("Replay", "回放", "重播"),
        Some(icons::play()),
        false,
        true,
        26.0,
        theme,
        move || {
            b_replay.send(ManagementCommand::ReplayGatewayRequest {
                request_id: req_id_replay.clone(),
            });
        },
    ));
    if is_pinned {
        actions = actions.child(ghost_btn(
            locale.tr("Back to live", "返回实时", "返回即時"),
            None,
            false,
            false,
            26.0,
            theme,
            move || {
                b_live.send(ManagementCommand::PinGatewayRequest { request_id: None });
            },
        ));
    }

    let mut attempt_chips = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));
    for (idx, att) in req.attempts.iter().enumerate() {
        if idx > 0 {
            attempt_chips =
                attempt_chips.child(text("→").text_size(px(11.5)).text_color(theme.fg_muted));
        }
        let color = if att.succeeded {
            theme.success
        } else {
            theme.danger
        };
        let mut lbl = format!("{} · {}", att.provider_name, att.model_id);
        if let Some(tag) = att.failure_tag.as_deref() {
            lbl.push_str(&format!(" ({tag})"));
        } else if let Some(ms) = att.latency_ms {
            lbl.push_str(&format!(" ({ms} ms)"));
        }
        attempt_chips = attempt_chips.child(status_pill(lbl, color, true, theme));
    }

    let mut panel = tonal_tile(theme)
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            text(headline)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .children(
                            req.route_group_label
                                .clone()
                                .map(|rg| muted_pill(rg, false, theme)),
                        ),
                )
                .child(actions),
        )
        .when(!req.attempts.is_empty(), |el| el.child(attempt_chips));

    if let Some(err) = req
        .error_message
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        panel = panel.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(7.0))
                .bg(theme.status_pill_bg(theme.danger))
                .child(
                    text(err.to_string())
                        .text_size(px(11.5))
                        .font_family("monospace")
                        .text_color(theme.danger),
                ),
        );
    }

    panel.into_element()
}
