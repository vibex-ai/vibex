//! Shared Native Shell (`nsh`) design system and UI component library for Vibex
//! surfaces (`vibex-nsh-ui`).
//!
//! # Architectural Boundaries
//! - Zero GPUI, zero `nsh-platform-gpui`, zero `vibex-desktop-runtime`, and
//!   zero desktop-only OS dependencies so both desktop embedded NSH surfaces and
//!   future native mobile NSH screens can share this foundation cleanly.
//! - Three-tier surface hierarchy (canvas ground → card surface → icon tile)
//!   paired with restrained 1px hairline strokes and centered workbench stage
//!   primitives across light and dark modes.

pub mod bridge;
pub mod controls;
pub mod format;
pub mod icons;
pub mod locale;
pub mod motion;
pub mod theme;
pub mod workbench;

pub use bridge::{NshBridge, use_bridge_snapshot};
pub use controls::{
    DropdownOption, FactItem, FilterChipItem, HoverHighlightState, SegmentItem,
    SegmentedSlideState, SortDirection, TableColumn, UnderlineTabItem, accent_cta_btn,
    agent_capsule, anchored_menu_overlay, attach_one_shot_reveal, begin_page_render,
    bind_card_grid_reveal_slot, bottom_sheet_drawer, brand_mark_slot, breadcrumb_header,
    callout_banner, card_block, card_grid, card_grid_columns, card_grid_from, centered_stage,
    clamp_card_summary, clear_pending_segment_slide, danger_btn, empty_state, facts_strip,
    filter_chip_bar, ghost_btn, grouped_list_card, icon_btn, icon_tile, inline_confirm_strip,
    keycap, kv_row, markdown_view, markdown_view_with_image_press, modal_dialog,
    modal_dialog_custom, multi_select_chips, multiline_field, muted_pill, nav_rail_item,
    number_stepper, outline_action_btn, pagination_bar, pill_filter_bar, primary_btn,
    quiet_back_btn, reorder_controls, search_bar, search_bar_submit, secondary_btn, secret_field,
    section_card, section_heading, see_all_btn, segment_labels_fingerprint, segmented_control,
    select_dropdown, setting_row, side_drawer, skeleton_bar, slider_control, sortable_table_header,
    spinning_icon_btn, status_badge, status_pill, text_field, text_field_interactive,
    toggle_switch, tonal_card, tonal_tile, tonal_tooltip, underline_tabs, workbench_breadcrumb_bar,
    workbench_card, workbench_underline_tabs,
};
pub use format::{
    format_bytes, format_compact_number, format_duration_ms, format_latency_ms,
    format_relative_time,
};
pub use locale::NshLocale;
pub use motion::{
    CardGridReveal, HOVER_HIGHLIGHT_FADE_MS, HOVER_HIGHLIGHT_MOVE_MS,
    HOVER_HIGHLIGHT_SPRING_RESPONSE_MS, STAGGERED_REVEAL_SLOTS, STAGGERED_REVEAL_STEP_MS,
    StaggeredReveal, bottom_sheet_enter_motion_spec, hover_highlight_spring,
    hover_highlight_transition, modal_card_motion_spec, modal_scrim_motion_spec,
    page_chrome_fade_motion_spec, page_enter_motion_spec, page_reveal_motion_spec,
    park_motion_at_start, play_motion_from_start, popover_enter_motion_spec,
    segmented_thumb_motion_spec, side_drawer_enter_motion_spec, staggered_rise_motion_spec,
};
pub use theme::{
    NshTheme, NshThemePalette, NshUiAppearance, ThemeRgba, apply_ui_font, contrast_fg, mix_hsla,
    to_hsla, with_alpha,
};
pub use workbench::{
    COMPACT_BREAKPOINT, FLOATING_BOTTOM_CLEARANCE, FLOATING_EDGE_INSET, LEFT_ISLAND_W, PtrEqArc,
    RIGHT_ISLAND_W, SpatialWorkbenchTheme, WORKBENCH_STATUS_BAR_H, WORKBENCH_SUBHEADER_H,
    WORKBENCH_TOOLBAR_H, ai_pod_button, bottom_floating_dock_frame, floating_island_frame,
    floating_pod_shell, pod_icon_btn, pod_icon_btn_with_tip, pod_monogram_btn, pod_text_btn,
    popover_card_shell, popover_item_btn, spatial_top_bar, sub_well, zoom_stepper_well,
};

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::prelude::{Rgba, rgb};

    #[test]
    fn three_tier_surfaces_and_hairline_borders_separate_clearly_in_dark_and_light() {
        let luminance = |c: nsh_core::prelude::Hsla| -> f32 {
            let r: Rgba = c.into();
            0.2126 * r.r + 0.7152 * r.g + 0.0722 * r.b
        };

        let dark = NshTheme::for_mode(true);
        assert!(
            luminance(dark.card_surface) > luminance(dark.canvas_bg) + 0.015,
            "dark card surface must lift distinctly above canvas ground"
        );
        assert!(
            luminance(dark.tile_surface) > luminance(dark.card_surface) + 0.015,
            "dark tile surface must lift distinctly above card surface"
        );
        assert!(dark.card_border.a > 0.03 && dark.card_border.a <= 0.12);
        assert!(dark.card_hover_border.a > dark.card_border.a);
        assert!(dark.tile_border.a >= dark.card_border.a);

        let light = NshTheme::for_mode(false);
        assert!(
            luminance(light.tile_surface) < luminance(light.card_surface) - 0.01,
            "light tile surface must separate cleanly from card surface"
        );
        assert!(light.card_border.a > 0.04 && light.card_border.a <= 0.14);
        assert!(light.card_hover_border.a > light.card_border.a);
        assert!(light.divider_border.a > 0.04 && light.divider_border.a <= 0.14);
    }

    #[test]
    fn card_grid_columns_caps_strictly_between_one_and_three() {
        assert_eq!(card_grid_columns(360.0), 1);
        assert_eq!(card_grid_columns(639.0), 1);
        assert_eq!(card_grid_columns(640.0), 2);
        assert_eq!(card_grid_columns(939.0), 2);
        assert_eq!(card_grid_columns(940.0), 3);
        assert_eq!(card_grid_columns(1120.0), 3);
        assert_eq!(card_grid_columns(2560.0), 3);
        assert_eq!(card_grid_columns(3840.0), 3);
    }

    #[test]
    fn clamp_card_summary_collapses_whitespace_and_respects_visual_budget() {
        assert_eq!(clamp_card_summary("  hello\n   world  ", 40), "hello world");
        let long_en = "Provides repository inspection, pull request diff review, issue triage, and automated CI log diagnostics across local and remote git workspaces.";
        let clamped_en = clamp_card_summary(long_en, 84);
        assert!(clamped_en.ends_with('…'));
        assert!(clamped_en.len() < long_en.len());

        let long_zh = "为开发工作台提供完整的代码仓库检索、提交记录分析、自动化构建日志排查与多智能体协同配置能力，支持本地与远端实例无缝切换。";
        let clamped_zh = clamp_card_summary(long_zh, 64);
        assert!(clamped_zh.ends_with('…'));
        assert!(clamped_zh.chars().count() <= 33);
    }

    #[test]
    fn locale_covers_all_ten_shipped_languages() {
        assert_eq!(NshLocale::ALL.len(), 10);
        for loc in NshLocale::ALL {
            assert_eq!(NshLocale::from_shared(loc.shared()), loc);
            assert!(!loc.bcp47().is_empty());
            assert!(loc.to_nsh_locale().is_some());
            assert!(!loc.tr("Cancel", "取消", "取消").is_empty());
        }
        assert_eq!(
            NshLocale::En.tr_fmt(
                "Page {cur} / {total}",
                "第 {cur} / {total} 页",
                "第 {cur} / {total} 頁",
                &[("cur", "2".into()), ("total", "5".into())],
            ),
            "Page 2 / 5"
        );
        assert_eq!(
            NshLocale::ZhCn.tr_fmt(
                "Page {cur} / {total}",
                "第 {cur} / {total} 页",
                "第 {cur} / {total} 頁",
                &[("cur", "2".into()), ("total", "5".into())],
            ),
            "第 2 / 5 页"
        );
    }

    #[test]
    fn theme_rgba_packing_and_srgb_math_are_consistent() {
        let packed = ThemeRgba::from_rgba8(0x25, 0x63, 0xEB, 0xCC);
        assert_eq!(packed.0, 0x2563_EBCC);
        assert_eq!(
            (packed.r(), packed.g(), packed.b(), packed.a()),
            (0x25, 0x63, 0xEB, 0xCC)
        );

        let black = rgb(0x000000).into();
        let white = rgb(0xFFFFFF).into();
        let mid: Rgba = mix_hsla(black, white, 0.5).into();
        assert!((mid.r - 0.5).abs() < 0.02);
        assert!((mid.g - 0.5).abs() < 0.02);
        assert!((mid.b - 0.5).abs() < 0.02);

        let on_dark: Rgba = contrast_fg(black).into();
        let on_light: Rgba = contrast_fg(white).into();
        assert!(on_dark.r > 0.9);
        assert!(on_light.r < 0.1);

        let dark_theme = NshTheme::for_mode(true);
        let light_theme = NshTheme::for_mode(false);
        assert!(dark_theme.dark);
        assert!(!light_theme.dark);
        assert_eq!(dark_theme.chart_color(0), dark_theme.chart_color(6));
    }

    #[test]
    fn appearance_clamps_scales_and_trims_font_families() {
        let mut ap = NshUiAppearance {
            interface_font_size_px: 28,
            window_scale_percent: 250,
            ui_font_family: Some("  Inter  ".to_string()),
            code_font_family: Some("   ".to_string()),
            ..NshUiAppearance::default()
        };
        assert!((ap.ui_scale() - 2.0).abs() < 1e-4);
        assert!((ap.font_scale() - (22.0 / 14.0)).abs() < 1e-4);
        assert_eq!(ap.ui_font_shared().as_deref(), Some("Inter"));
        assert_eq!(ap.code_font_shared(), None);

        ap.window_scale_percent = 50;
        ap.interface_font_size_px = 6;
        assert!((ap.ui_scale() - 0.75).abs() < 1e-4);
        assert!((ap.font_scale() - (11.0 / 14.0)).abs() < 1e-4);
    }

    #[test]
    fn generic_nsh_bridge_dirty_gates_snapshots_and_routes_commands() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct DummySnap {
            rev: u64,
            title: String,
        }

        let initial = DummySnap {
            rev: 1,
            title: "init".into(),
        };
        let (bridge, mut cmd_rx) = NshBridge::<DummySnap, &'static str>::new(initial.clone());
        assert_eq!(bridge.latest_snapshot(), initial);
        assert!(!bridge.has_subscribers());

        let mut sub_rx = bridge.subscribe_snapshots();
        assert!(bridge.has_subscribers());

        // Identical snapshot must be dirty-gated out.
        assert!(!bridge.push_snapshot_if_changed(initial.clone()));
        assert!(sub_rx.try_recv().is_err());

        // Distinct snapshot broadcasts and updates latest.
        let updated = DummySnap {
            rev: 2,
            title: "next".into(),
        };
        assert!(bridge.push_snapshot_if_changed(updated.clone()));
        assert_eq!(bridge.latest_snapshot(), updated);
        assert_eq!(sub_rx.try_recv().ok(), Some(updated));

        // Reduced motion flag toggles atomically.
        assert!(!bridge.reduced_motion());
        bridge.set_reduced_motion(true);
        assert!(bridge.reduced_motion());

        // Commands flow through unbounded channel.
        bridge.send("save");
        assert_eq!(cmd_rx.try_recv().ok(), Some("save"));
    }

    #[test]
    fn formatting_helpers_cover_boundaries() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");

        assert_eq!(format_duration_ms(45), "45 ms");
        assert_eq!(format_duration_ms(1_500), "1.5 s");
        assert_eq!(format_duration_ms(125_000), "2m 05s");
        assert_eq!(format_duration_ms(3_900_000), "1h 05m");

        assert_eq!(format_latency_ms(0), "< 1 ms");
        assert_eq!(format_latency_ms(42), "42 ms");
        assert_eq!(format_latency_ms(1_250), "1.25 s");

        assert_eq!(format_relative_time(10, NshLocale::En), "just now");
        assert_eq!(format_relative_time(120, NshLocale::En), "2m ago");
        assert_eq!(format_relative_time(7_200, NshLocale::ZhCn), "2 小时前");

        assert_eq!(format_compact_number(950), "950");
        assert_eq!(format_compact_number(1_250), "1.2K");
        assert_eq!(format_compact_number(2_500_000), "2.5M");
    }

    #[test]
    fn sort_direction_toggles_cleanly() {
        assert_eq!(SortDirection::Asc.toggle(), SortDirection::Desc);
        assert_eq!(SortDirection::Desc.toggle(), SortDirection::Asc);
    }

    #[test]
    fn theme_accent_and_capsule_tokens_distinguish_enabled_state_across_themes() {
        let chroma = |c: nsh_core::prelude::Hsla| -> f32 {
            let r: Rgba = c.into();
            r.r.max(r.g).max(r.b) - r.r.min(r.g).min(r.b)
        };
        let rel_lum = |c: nsh_core::prelude::Hsla| -> f32 {
            let r: Rgba = c.into();
            let lin = |ch: f32| {
                if ch <= 0.04045 {
                    ch / 12.92
                } else {
                    ((ch + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(r.r) + 0.7152 * lin(r.g) + 0.0722 * lin(r.b)
        };
        let contrast = |a: nsh_core::prelude::Hsla, b: nsh_core::prelude::Hsla| -> f32 {
            let la = rel_lum(a);
            let lb = rel_lum(b);
            let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
            (hi + 0.05) / (lo + 0.05)
        };

        // Built-in neutral light/dark palettes keep `primary` achromatic and carry accent on `info`.
        let neutral_light = NshTheme::from_palette(NshThemePalette {
            primary: ThemeRgba::from_rgb8(0x23, 0x23, 0x28),
            ..NshThemePalette::default_for_mode(false)
        });
        let neutral_dark = NshTheme::from_palette(NshThemePalette {
            primary: ThemeRgba::from_rgb8(0xE4, 0xE4, 0xE7),
            ..NshThemePalette::default_for_mode(true)
        });
        for theme in [neutral_light, neutral_dark] {
            assert_eq!(theme.theme_accent(), theme.info);
            assert!(
                chroma(theme.capsule_active_bg()) > chroma(theme.capsule_inactive_bg()) + 0.05,
                "enabled capsule fill must carry noticeably more chroma than disabled fill"
            );
            assert!(
                chroma(theme.capsule_active_fg()) > 0.25,
                "enabled capsule foreground must retain chromatic identity"
            );
            assert!(
                contrast(theme.capsule_active_fg(), theme.capsule_active_bg()) >= 4.5,
                "enabled capsule foreground must meet WCAG AA contrast on its active fill"
            );
            assert!(theme.capsule_active_border().a > theme.control_border.a);
        }

        // Custom/plugin chromatic themes keep their own `primary` accent.
        let teal_light = NshTheme::from_palette(NshThemePalette {
            primary: ThemeRgba::from_rgb8(0x0F, 0x76, 0x6E),
            ..NshThemePalette::default_for_mode(false)
        });
        let mint_dark = NshTheme::from_palette(NshThemePalette {
            primary: ThemeRgba::from_rgb8(0x2D, 0xD4, 0xBF),
            ..NshThemePalette::default_for_mode(true)
        });
        for theme in [teal_light, mint_dark] {
            assert_eq!(theme.theme_accent(), theme.primary);
            assert!(
                chroma(theme.capsule_active_bg()) > chroma(theme.capsule_inactive_bg()) + 0.05,
                "chromatic custom theme must tint enabled capsule fill with primary"
            );
            assert_ne!(theme.capsule_active_bg(), theme.capsule_inactive_bg());
        }
    }
}
