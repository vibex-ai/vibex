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

use nsh_core::prelude::*;
use vibex_core::AgentUsageTrendMetric;
use vibex_nsh_ui::StaggeredReveal;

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
    vibex_nsh_ui::use_bridge_snapshot()
}

/// Root NSH component mounted inside the desktop Usage Statistics stage (`#usage-shell`).
#[component]
pub fn UsageDashboardRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();
    let reveal = StaggeredReveal::new();
    let last_enter_seq = stored(0_u64);
    let last_content_state = stored(snapshot.with_untracked(|snap| {
        usage_content_state(
            snap.statistics.as_ref().map(|s| s.totals.requests),
            snap.loading,
            snap.error.is_some(),
        )
    }));

    effect(move || {
        let (enter_seq, state) = snapshot.with(|snap| {
            (
                snap.enter_seq,
                usage_content_state(
                    snap.statistics.as_ref().map(|s| s.totals.requests),
                    snap.loading,
                    snap.error.is_some(),
                ),
            )
        });
        let enter_bumped = enter_seq > 0
            && last_enter_seq.with(|slot| {
                if *slot == enter_seq {
                    false
                } else {
                    *slot = enter_seq;
                    true
                }
            });
        let arrived_from_loading = last_content_state.with(|slot| {
            let prev = *slot;
            *slot = state;
            prev == UsageContentState::Loading && state == UsageContentState::Ready
        });
        if enter_bumped || arrived_from_loading {
            reveal.play();
        }
    });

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
            .bind_motion(&reveal.slot_clamped(0))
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
        let mut next_slot = 1_usize;
        let mut push_staggered = |stack: View, child: AnyElement| {
            let slot_motion = reveal.slot_clamped(next_slot);
            next_slot = next_slot.saturating_add(1);
            stack.child(view().w_full().bind_motion(&slot_motion).child(child))
        };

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

                stack = push_staggered(
                    stack,
                    render_summary_grid(&stats.totals, &stats.trend_buckets, vw, locale, theme)
                        .into_element(),
                );
                stack = push_staggered(
                    stack,
                    render_trend_card(stats, vw, signals, locale, theme).into_element(),
                );
                stack = push_staggered(
                    stack,
                    render_insights_grid(&snap, stats, vw, signals, theme, b_content.clone())
                        .into_element(),
                );
                if let Some(q) = quotas_card {
                    stack = push_staggered(stack, q.into_element());
                }
                if let Some(wh) = weekday_heatmap {
                    stack = push_staggered(stack, wh.into_element());
                }
                stack = push_staggered(
                    stack,
                    render_dimensions_table_card(
                        &snap,
                        stats_arc,
                        signals.table_search,
                        theme,
                        b_content.clone(),
                    )
                    .into_element(),
                );
            }
            UsageContentState::Loading => {
                stack = push_staggered(stack, loading_skeleton_dashboard(vw, theme).into_element());
                if let Some(q) = quotas_card {
                    stack = push_staggered(stack, q.into_element());
                }
            }
            UsageContentState::Empty => {
                if let Some(q) = quotas_card {
                    stack = push_staggered(stack, q.into_element());
                }
                stack = push_staggered(stack, empty_usage_state(locale, theme).into_element());
            }
            UsageContentState::Unavailable => {
                if let Some(q) = quotas_card {
                    stack = push_staggered(stack, q.into_element());
                }
                stack = push_staggered(
                    stack,
                    centered_message(
                        locale.tr(
                            "Usage data is not available",
                            "用量数据当前不可用",
                            "用量資料目前不可用",
                        ),
                        180.0,
                        theme,
                    )
                    .into_element(),
                );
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
