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
    format::usage_content_state,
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
    let signals = UsageUiSignals {
        open_filter: signal(None),
        filter_search: signal(String::new()),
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

    let b_content = bridge.clone();
    let content_body = dynamic(move || {
        let snap = snapshot.get();
        let theme = UsageTheme::from_snapshot(&snap);
        let locale = snap.locale;
        let vw = viewport_width.get();

        let status = status_banner(
            snap.error.as_ref(),
            snap.statistics.is_some(),
            locale,
            theme,
            b_content.clone(),
        );
        let state = usage_content_state(
            snap.statistics.as_ref().map(|s| s.totals.requests),
            snap.loading,
            snap.error.is_some(),
        );
        let quotas_card =
            render_subscription_quotas_card(&snap, vw, signals, theme, b_content.clone());

        let mut stack = view().flex_col().w_full().gap(px(16.0));
        if let Some(banner) = status {
            stack = stack.child(banner);
        }

        match state {
            UsageContentState::Ready => {
                let stats = snap
                    .statistics
                    .as_ref()
                    .expect("ready usage state requires statistics");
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
                    .child(render_toolbar(&snap, signals, theme, b_content.clone()))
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
                    stats,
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
                stack = stack.child(render_toolbar(&snap, signals, theme, b_content.clone()));
                if let Some(q) = quotas_card {
                    stack = stack.child(q);
                }
                stack = stack.child(empty_usage_state(locale, theme));
            }
            UsageContentState::Unavailable => {
                stack = stack.child(render_toolbar(&snap, signals, theme, b_content.clone()));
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

        // Click-outside backdrop when a filter dropdown is open
        let open_filter_sig = signals.open_filter;
        let filter_search_sig = signals.filter_search;
        let mut inner = view().relative().w_full().max_w(px(1240.0)).child(stack);

        if signals.open_filter.get().is_some() {
            inner = inner.child(view().absolute().inset(px(0.0)).z_index(20).on_press(
                move |_: &PressEvent| {
                    open_filter_sig.set(None);
                    filter_search_sig.set(String::new());
                },
            ));
        }

        let mut wrapper = view()
            .flex_col()
            .items_center()
            .w_full()
            .p(px(16.0))
            .pb(px(28.0))
            .child(inner);

        if let Some(family) = snap
            .appearance
            .ui_font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
        {
            wrapper = wrapper.font_family(SharedString::from(family.to_string()));
        }

        wrapper.into_element()
    });

    view()
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(move || theme_memo.get().canvas_bg)
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (viewport_width.get_untracked() - w).abs() > 1.0 {
                viewport_width.set(w);
            }
        })
        .child(scroll().size_full().child(content_body))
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
