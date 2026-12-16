//! Native Shell (`nsh`) Usage Statistics UI crate for Vibex.
//!
//! Embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` using a typed
//! bidirectional [`UsageBridge`]. Owns zero GPUI or runtime dependencies, renders
//! all charts through GPU-accelerated `nsh` Canvas painters, and keeps transient
//! presentation state (hover tooltips, chart modes, popovers, table search)
//! strictly local to NSH signals.

pub mod bridge;
pub mod charts;
pub mod controls;
pub mod format;
pub mod icons;
pub mod sections;
pub mod theme;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use vibex_core::AgentUsageTrendMetric;

pub use crate::bridge::{
    ThemeRgba, USAGE_RANGES, UsageAppearance, UsageBridge, UsageCommand, UsageContentState,
    UsageFilterKind, UsageHeatmapMetric, UsageLocale, UsageModelMetric, UsageRankedTab,
    UsageSnapshot, UsageThemePalette, UsageTrendView,
};

use crate::{
    charts::render_weekday_hour_heatmap,
    controls::{centered_message, empty_usage_state, loading_skeleton_dashboard, status_banner},
    format::{month_first_day, resolve_today_date, usage_content_state},
    sections::{
        UsageUiSignals, render_dimensions_table_card, render_insights_grid,
        render_subscription_quotas_card, render_summary_grid, render_toolbar, render_trend_card,
    },
    theme::UsageTheme,
};

fn use_bridge_snapshot() -> (Arc<UsageBridge>, Signal<UsageSnapshot>) {
    let bridge: Arc<UsageBridge> = engine_context::<Arc<UsageBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| UsageBridge::new(UsageSnapshot::default()).0);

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

/// Root NSH component mounted inside the desktop Usage Statistics stage (`#usage-shell`).
#[component]
pub fn UsageDashboardRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();

    let viewport_width = signal(1160.0_f32);
    let initial_month = month_first_day(resolve_today_date(
        snapshot.with_untracked(|snap| snap.now_ms),
    ));
    let signals = UsageUiSignals {
        open_filter: signal(None),
        filter_search: signal(String::new()),
        custom_range_open: signal(false),
        custom_range_month: signal(initial_month),
        custom_draft_start: signal(None),
        custom_draft_end: signal(None),
        custom_start_text: signal(String::new()),
        custom_end_text: signal(String::new()),
        trend_view: signal(UsageTrendView::Bars),
        enabled_trend_metrics: signal(vec![
            AgentUsageTrendMetric::InputTokens,
            AgentUsageTrendMetric::OutputTokens,
            AgentUsageTrendMetric::CachedTokens,
        ]),
        heatmap_metric: signal(UsageHeatmapMetric::Tokens),
        model_metric: signal(UsageModelMetric::TotalTokens),
        ranked_tab: signal(UsageRankedTab::Models),
        show_quotas: signal(false),
        quotas_show_all: signal(false),
        table_search: signal(String::new()),
        trend_hover: signal(None),
        trend_width: signal(960.0_f32),
        heatmap_hover: signal(None),
        heatmap_width: signal(960.0_f32),
        model_hover: signal(None),
        model_highlight_cat: signal(None),
        model_width: signal(960.0_f32),
        donut_hover: signal(None),
        weekday_hover: signal(None),
        weekday_width: signal(960.0_f32),
    };

    let theme_memo = computed(move || snapshot.with(UsageTheme::from_snapshot));
    let show_toolbar = computed(move || {
        snapshot.with(|snap| {
            usage_content_state(
                snap.statistics.as_ref().map(|s| s.totals.requests),
                snap.loading,
                snap.error.is_some(),
            ) != UsageContentState::Loading
        })
    });
    let ui_font_memo = computed(move || {
        snapshot.with(|snap| {
            snap.appearance
                .ui_font_family
                .as_deref()
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_string)
        })
    });

    let b_banner = bridge.clone();
    let status_banner_slot = dynamic(move || {
        let banner = snapshot.with(|snap| {
            let theme = UsageTheme::from_snapshot(snap);
            status_banner(
                snap.error.as_ref(),
                snap.statistics.is_some(),
                snap.locale,
                theme,
                b_banner.clone(),
            )
        });
        match banner {
            Some(b) => b.mb(px(16.0)).into_element(),
            None => view().h(px(0.0)).into_element(),
        }
    });

    let b_toolbar = bridge.clone();
    let toolbar_slot = dynamic(move || {
        if !show_toolbar.get() {
            return view().h(px(0.0)).into_element();
        }
        render_toolbar(snapshot, signals, b_toolbar.clone())
            .mb(px(16.0))
            .into_element()
    });

    let b_content = bridge;
    let body_slot = dynamic(move || {
        let snap = snapshot.get();
        let theme = UsageTheme::from_snapshot(&snap);
        let locale = snap.locale;
        let vw = viewport_width.get();

        let state = usage_content_state(
            snap.statistics.as_ref().map(|s| s.totals.requests),
            snap.loading,
            snap.error.is_some(),
        );
        let quotas_card =
            render_subscription_quotas_card(&snap, vw, signals, theme, b_content.clone());

        let mut stack = view().flex_col().w_full().gap(px(16.0));

        match state {
            UsageContentState::Ready => {
                let stats_arc = snap
                    .statistics
                    .as_ref()
                    .expect("ready usage state requires statistics")
                    .clone();
                let stats = stats_arc.as_ref();
                let weekday_heatmap = stats.breakdowns.as_ref().and_then(|bd| {
                    render_weekday_hour_heatmap(
                        bd,
                        signals.weekday_hover,
                        signals.weekday_width,
                        locale,
                        theme,
                    )
                });

                stack = stack
                    .child(render_summary_grid(
                        &stats.totals,
                        &stats.trend_buckets,
                        vw,
                        locale,
                        theme,
                    ))
                    .child(render_trend_card(stats, vw, signals, locale, theme))
                    .child(render_insights_grid(
                        &snap,
                        stats,
                        vw,
                        signals,
                        theme,
                        b_content.clone(),
                    ));
                if let Some(q) = quotas_card {
                    stack = stack.child(q);
                }
                if let Some(wh) = weekday_heatmap {
                    stack = stack.child(wh);
                }
                stack = stack.child(render_dimensions_table_card(
                    &snap,
                    stats_arc,
                    signals.table_search,
                    theme,
                    b_content.clone(),
                ));
            }
            UsageContentState::Loading => {
                stack = stack.child(loading_skeleton_dashboard(vw, theme));
                if let Some(q) = quotas_card {
                    stack = stack.child(q);
                }
            }
            UsageContentState::Empty => {
                if let Some(q) = quotas_card {
                    stack = stack.child(q);
                }
                stack = stack.child(empty_usage_state(locale, theme));
            }
            UsageContentState::Unavailable => {
                if let Some(q) = quotas_card {
                    stack = stack.child(q);
                }
                stack = stack.child(centered_message(
                    locale.tr(
                        "Usage data is not available",
                        "用量数据当前不可用",
                        "用量資料目前不可用",
                    ),
                    180.0,
                    theme,
                ));
            }
        }

        stack.into_element()
    });

    let inner = view()
        .relative()
        .flex_col()
        .w_full()
        .max_w(px(1240.0))
        .child(status_banner_slot)
        .child(toolbar_slot)
        .child(body_slot);

    let mut wrapper = view()
        .flex_col()
        .items_center()
        .w_full()
        .p(px(16.0))
        .pb(px(28.0))
        .child(inner);

    if ui_font_memo.get_untracked().is_some() {
        wrapper =
            wrapper.font_family(move || SharedString::from(ui_font_memo.get().unwrap_or_default()));
    }

    // Non-pressable focusable root wrapper: pointer-downs outside a text input
    // move focus here and natively blur focused fields without intercepting keys.
    view()
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .focusable(true)
        .bg(move || theme_memo.get().canvas_bg)
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (viewport_width.get_untracked() - w).abs() > 1.0 {
                viewport_width.set(w);
            }
        })
        .child(scroll().size_full().child(wrapper))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::AgentUsageRange;

    #[test]
    fn bridge_pushes_snapshots_and_delivers_commands() {
        let (bridge, mut rx) = UsageBridge::new(UsageSnapshot::default());
        let mut sub = bridge.subscribe_snapshots();

        let next = UsageSnapshot {
            revision: 7,
            loading: true,
            ..Default::default()
        };
        bridge.push_snapshot(next);

        assert_eq!(bridge.latest_snapshot().revision, 7);
        assert!(bridge.latest_snapshot().loading);
        assert_eq!(sub.try_recv().ok().map(|s| s.revision), Some(7));

        bridge.send(UsageCommand::ChooseRange(AgentUsageRange::Last30Days));
        assert_eq!(
            rx.try_recv().ok(),
            Some(UsageCommand::ChooseRange(AgentUsageRange::Last30Days))
        );

        bridge.send(UsageCommand::ChooseCustomRange {
            start_date: "2026-03-01".to_string(),
            end_date: "2026-03-15".to_string(),
        });
        assert_eq!(
            rx.try_recv().ok(),
            Some(UsageCommand::ChooseCustomRange {
                start_date: "2026-03-01".to_string(),
                end_date: "2026-03-15".to_string(),
            })
        );
    }

    #[test]
    fn status_banner_ignores_stale_flag_without_error() {
        let source = include_str!("controls.rs");
        let fn_body = source
            .split_once("pub fn status_banner(")
            .and_then(|(_, tail)| tail.split_once("\npub fn centered_message("))
            .map(|(body, _)| body)
            .expect("status_banner should remain inspectable");
        assert!(!fn_body.contains("stale"));
        assert!(!fn_body.contains("Refreshing after new usage was committed"));
    }

    #[test]
    fn filter_dropdown_uses_root_overlay_and_reactive_search_inputs() {
        let lib_src = include_str!("lib.rs");
        let prod_lib = lib_src
            .split_once("#[cfg(test)]")
            .map(|(head, _)| head)
            .unwrap_or(lib_src);
        let controls_src = include_str!("controls.rs");
        let sections_src = include_str!("sections.rs");

        // Regression guard: an inline z_index backdrop sibling over `stack`
        // steals every click intended for the dropdown popover and search input.
        assert!(
            !prod_lib.contains(".z_index("),
            "UsageDashboardRoot must not mount an inline z_index backdrop over the dashboard stack"
        );
        assert!(
            controls_src.contains("overlay()") && controls_src.contains(".on_press_outside("),
            "Filter dropdown popovers must mount in NSH's root overlay layer"
        );
        assert!(
            controls_src.contains(".value(move || search_signal.get())"),
            "Dropdown filter search input must bind a reactive value closure to avoid losing focus"
        );
        assert!(
            controls_src.contains(".value(move || start_text.get())")
                && controls_src.contains(".value(move || end_text.get())"),
            "Custom range popover date inputs must bind reactive value closures to avoid losing focus"
        );
        assert!(
            sections_src.contains(".value(move || table_search.get())"),
            "Dimensions table search input must bind a reactive value closure to avoid losing focus"
        );
    }

    #[test]
    fn borderless_color_block_design_has_no_ui_borders() {
        let forbidden = [
            ".border(",
            ".border_t(",
            ".border_b(",
            ".border_l(",
            ".border_r(",
            ".border_color(",
        ];
        for (name, source) in [
            ("controls.rs", include_str!("controls.rs")),
            ("sections.rs", include_str!("sections.rs")),
            ("charts.rs", include_str!("charts.rs")),
        ] {
            for pat in forbidden {
                assert!(
                    !source.contains(pat),
                    "Usage UI module `{name}` should follow borderless color-block design, found `{pat}`"
                );
            }
        }
    }
}
