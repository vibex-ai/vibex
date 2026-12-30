//! Layout customization page (`SettingsSection::Layout`) for the NSH desktop
//! Settings surface.
//!
//! Strictly enforces the 100% borderless tonal color-block design system:
//! zero hairline divider or border style calls anywhere in this module.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_desktop_model::{
    BottomTerminalSpan, RightPanelSplitPolicy, RightWorkbenchStyle,
    SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT, SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT,
    SessionContentWidthMode, SidebarHierarchyMode, SidebarLayoutStyle, SidebarModeTabOrder,
    SidebarMultiInstanceLayout, SidebarTopNavItem, WorkspaceSurfaceStyle,
};

use crate::{
    bridge::{
        SettingsBridge, SettingsCommand, SettingsLocale, SettingsSnapshot, ThemeSwatchColors,
    },
    controls::{
        SegmentItem, card_block, icon_btn, muted_pill, secondary_btn, segmented_control,
        setting_row, settings_card, slider_control, toggle_switch,
    },
    icons,
    state::SettingsUiSignals,
    theme::{SettingsTheme, mix_hsla, to_hsla, with_alpha},
};

fn pct(v: f32) -> DefiniteLength {
    relative(v / 100.0)
}

fn is_highlighted(signals: SettingsUiSignals, title: &str) -> bool {
    signals
        .highlighted_title
        .get()
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case(title))
}

fn active_swatch(snap: &SettingsSnapshot) -> ThemeSwatchColors {
    if snap.dark_mode {
        snap.active_dark_swatch
    } else {
        snap.active_light_swatch
    }
}

#[allow(clippy::too_many_arguments)]
fn render_schematic_option_card(
    title: &str,
    badge: Option<&str>,
    description: &str,
    active: bool,
    preview: AnyElement,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let card_bg = if active {
        theme.tinted_surface(theme.primary)
    } else {
        theme.nested_tile_bg()
    };
    let hover_bg = if active {
        card_bg
    } else {
        mix_hsla(card_bg, theme.fg, if theme.dark { 0.06 } else { 0.04 })
    };

    let mut title_left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_w(px(0.0))
        .flex_1()
        .child(
            text(title.to_string())
                .text_size(px(12.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active { theme.primary } else { theme.fg })
                .truncate(),
        );
    if let Some(tag) = badge {
        title_left = title_left.child(muted_pill(tag, false, theme));
    }

    button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(12.0))
        .bg(card_bg)
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(
            view()
                .w_full()
                .h(px(78.0))
                .rounded(px(8.0))
                .overflow_hidden()
                .child(preview),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(3.0))
                .px(px(2.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(title_left)
                        .children(active.then(|| {
                            svg(icons::check())
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(theme.primary)
                        })),
                )
                .child(
                    text(description.to_string())
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        )
        .into_element()
}

fn schematic_surface_preview(
    style: WorkspaceSurfaceStyle,
    frosted: bool,
    sw: ThemeSwatchColors,
    theme: SettingsTheme,
) -> AnyElement {
    let page = to_hsla(sw.background);
    let desk = if frosted {
        mix_hsla(
            to_hsla(sw.sidebar),
            theme.primary,
            if theme.dark { 0.16 } else { 0.10 },
        )
    } else {
        to_hsla(sw.sidebar)
    };
    let line = with_alpha(to_hsla(sw.muted_line), 0.42);
    let accent = to_hsla(sw.primary);

    let side = view()
        .w(pct(30.0))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .gap(px(4.0))
        .p(px(6.0))
        .bg(if style.is_tiled() {
            desk
        } else {
            with_alpha(desk, 0.0)
        })
        .child(view().w(pct(66.0)).h(px(3.5)).rounded_full().bg(line))
        .child(
            view()
                .w(pct(84.0))
                .h(px(4.0))
                .rounded_full()
                .bg(with_alpha(accent, 0.85)),
        )
        .child(view().w(pct(58.0)).h(px(3.5)).rounded_full().bg(line))
        .child(view().w(pct(72.0)).h(px(3.5)).rounded_full().bg(line));

    let main_sheet = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .rounded(if style.is_floating_sheets() {
            px(7.0)
        } else {
            px(0.0)
        })
        .bg(page)
        .p(px(7.0))
        .flex_col()
        .justify_between()
        .child(
            view()
                .flex_col()
                .gap(px(3.5))
                .child(view().w(pct(48.0)).h(px(4.0)).rounded_full().bg(line))
                .child(
                    view()
                        .w(pct(78.0))
                        .h(px(3.0))
                        .rounded_full()
                        .bg(with_alpha(line, 0.28)),
                ),
        )
        .child(view().w_full().h(px(12.0)).rounded(px(4.0)).bg(mix_hsla(
            page,
            to_hsla(sw.muted_line),
            0.12,
        )));

    if style.is_floating_sheets() {
        view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(side)
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .pt(px(6.0))
                    .pr(px(5.0))
                    .pb(px(5.0))
                    .flex_row()
                    .gap(px(4.0))
                    .child(main_sheet)
                    .child(
                        view()
                            .w(pct(30.0))
                            .h_full()
                            .rounded(px(7.0))
                            .bg(to_hsla(sw.card))
                            .p(px(5.0))
                            .flex_col()
                            .gap(px(3.0))
                            .child(view().w(pct(70.0)).h(px(3.5)).rounded_full().bg(line))
                            .child(view().w(pct(54.0)).h(px(3.0)).rounded_full().bg(line)),
                    ),
            )
            .into_element()
    } else {
        view()
            .size_full()
            .bg(mix_hsla(page, to_hsla(sw.muted_line), 0.20))
            .flex_row()
            .gap(px(1.0))
            .child(side)
            .child(main_sheet)
            .child(
                view()
                    .w(pct(26.0))
                    .h_full()
                    .bg(to_hsla(sw.card))
                    .p(px(5.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(view().w(pct(70.0)).h(px(3.5)).rounded_full().bg(line))
                    .child(view().w(pct(54.0)).h(px(3.0)).rounded_full().bg(line)),
            )
            .into_element()
    }
}

fn schematic_sidebar_preview(style: SidebarLayoutStyle, sw: ThemeSwatchColors) -> AnyElement {
    let desk = to_hsla(sw.sidebar);
    let page = to_hsla(sw.background);
    let line = with_alpha(to_hsla(sw.muted_line), 0.42);
    let accent = to_hsla(sw.primary);

    let main = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .pt(px(5.0))
        .pr(px(5.0))
        .pb(px(5.0))
        .child(
            view()
                .size_full()
                .rounded(px(6.0))
                .bg(page)
                .p(px(6.0))
                .flex_col()
                .justify_between()
                .child(view().w(pct(52.0)).h(px(3.5)).rounded_full().bg(line))
                .child(view().w_full().h(px(10.0)).rounded(px(3.5)).bg(mix_hsla(
                    page,
                    to_hsla(sw.muted_line),
                    0.12,
                ))),
        );

    match style {
        SidebarLayoutStyle::Classic => view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(
                view()
                    .w(pct(38.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(6.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(view().w(pct(74.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(62.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(68.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(54.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(
                        view()
                            .w(pct(84.0))
                            .h(px(4.0))
                            .mt(px(3.0))
                            .rounded_full()
                            .bg(accent),
                    )
                    .child(view().w(pct(64.0)).h(px(3.0)).rounded_full().bg(line)),
            )
            .child(main)
            .into_element(),
        SidebarLayoutStyle::ActivityRail => view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(
                view()
                    .w(px(15.0))
                    .h_full()
                    .flex_shrink_0()
                    .py(px(6.0))
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .bg(mix_hsla(desk, to_hsla(sw.muted_line), 0.08))
                    .child(
                        view()
                            .flex_col()
                            .items_center()
                            .gap(px(3.5))
                            .child(view().size(px(6.0)).rounded(px(2.0)).bg(accent))
                            .child(view().size(px(6.0)).rounded(px(2.0)).bg(line))
                            .child(view().size(px(6.0)).rounded(px(2.0)).bg(line))
                            .child(view().size(px(6.0)).rounded(px(2.0)).bg(line)),
                    )
                    .child(view().size(px(6.0)).rounded(px(2.0)).bg(line)),
            )
            .child(
                view()
                    .w(pct(31.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(6.0))
                    .flex_col()
                    .gap(px(3.5))
                    .child(view().w(pct(45.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(86.0)).h(px(4.0)).rounded_full().bg(accent))
                    .child(view().w(pct(68.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(76.0)).h(px(3.0)).rounded_full().bg(line)),
            )
            .child(main)
            .into_element(),
        SidebarLayoutStyle::CompactDock => view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(
                view()
                    .w(pct(38.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(6.0))
                    .flex_col()
                    .gap(px(3.5))
                    .child(
                        view()
                            .w_full()
                            .p(px(2.5))
                            .rounded(px(4.0))
                            .bg(mix_hsla(desk, to_hsla(sw.muted_line), 0.10))
                            .flex_row()
                            .justify_around()
                            .child(view().size(px(5.5)).rounded(px(2.0)).bg(accent))
                            .child(view().size(px(5.5)).rounded(px(2.0)).bg(line))
                            .child(view().size(px(5.5)).rounded(px(2.0)).bg(line))
                            .child(view().size(px(5.5)).rounded(px(2.0)).bg(line)),
                    )
                    .child(view().w(pct(86.0)).h(px(4.0)).rounded_full().bg(accent))
                    .child(view().w(pct(70.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(78.0)).h(px(3.0)).rounded_full().bg(line))
                    .child(view().w(pct(62.0)).h(px(3.0)).rounded_full().bg(line)),
            )
            .child(main)
            .into_element(),
    }
}

fn schematic_instance_preview(
    layout: SidebarMultiInstanceLayout,
    sw: ThemeSwatchColors,
) -> AnyElement {
    let desk = to_hsla(sw.sidebar);
    let page = to_hsla(sw.background);
    let line = with_alpha(to_hsla(sw.muted_line), 0.42);
    let accent = to_hsla(sw.primary);

    let side_body = match layout {
        SidebarMultiInstanceLayout::Grouped => view()
            .w(pct(42.0))
            .h_full()
            .flex_shrink_0()
            .p(px(6.0))
            .flex_col()
            .gap(px(3.0))
            .child(view().w(pct(46.0)).h(px(3.5)).rounded_full().bg(accent))
            .child(view().w(pct(78.0)).h(px(3.0)).rounded_full().bg(line))
            .child(view().w(pct(64.0)).h(px(3.0)).rounded_full().bg(line))
            .child(
                view()
                    .w(pct(52.0))
                    .h(px(3.5))
                    .mt(px(3.0))
                    .rounded_full()
                    .bg(with_alpha(accent, 0.72)),
            )
            .child(view().w(pct(74.0)).h(px(3.0)).rounded_full().bg(line)),
        SidebarMultiInstanceLayout::Tabs => view()
            .w(pct(42.0))
            .h_full()
            .flex_shrink_0()
            .p(px(6.0))
            .flex_col()
            .gap(px(3.5))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(3.0))
                    .child(view().w(pct(45.0)).h(px(7.0)).rounded(px(3.0)).bg(accent))
                    .child(
                        view()
                            .w(pct(45.0))
                            .h(px(7.0))
                            .rounded(px(3.0))
                            .bg(with_alpha(line, 0.35)),
                    ),
            )
            .child(view().w(pct(84.0)).h(px(3.5)).rounded_full().bg(line))
            .child(view().w(pct(70.0)).h(px(3.0)).rounded_full().bg(line))
            .child(view().w(pct(78.0)).h(px(3.0)).rounded_full().bg(line)),
    };

    view()
        .size_full()
        .bg(desk)
        .flex_row()
        .child(side_body)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .pt(px(5.0))
                .pr(px(5.0))
                .pb(px(5.0))
                .child(view().size_full().rounded(px(6.0)).bg(page)),
        )
        .into_element()
}

fn schematic_right_workbench_preview(
    style: RightWorkbenchStyle,
    sw: ThemeSwatchColors,
) -> AnyElement {
    let desk = to_hsla(sw.sidebar);
    let page = to_hsla(sw.background);
    let card = to_hsla(sw.card);
    let line = with_alpha(to_hsla(sw.muted_line), 0.42);
    let accent = to_hsla(sw.primary);

    match style {
        RightWorkbenchStyle::ActivityRail => view()
            .size_full()
            .bg(desk)
            .p(px(5.0))
            .flex_row()
            .gap(px(4.0))
            .child(
                view()
                    .flex_1()
                    .h_full()
                    .rounded(px(6.0))
                    .bg(page)
                    .p(px(6.0))
                    .child(view().w(pct(55.0)).h(px(3.5)).rounded_full().bg(line)),
            )
            .child(
                view()
                    .w(pct(28.0))
                    .h_full()
                    .rounded(px(6.0))
                    .bg(card)
                    .p(px(5.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(view().w(pct(75.0)).h(px(3.5)).rounded_full().bg(line))
                    .child(view().w(pct(58.0)).h(px(3.0)).rounded_full().bg(line)),
            )
            .child(
                view()
                    .w(px(13.0))
                    .h_full()
                    .flex_shrink_0()
                    .rounded(px(5.5))
                    .bg(page)
                    .py(px(4.0))
                    .flex_col()
                    .items_center()
                    .gap(px(3.5))
                    .child(view().size(px(5.5)).rounded(px(2.0)).bg(accent))
                    .child(view().size(px(5.5)).rounded(px(2.0)).bg(line))
                    .child(view().size(px(5.5)).rounded(px(2.0)).bg(line)),
            )
            .into_element(),
        RightWorkbenchStyle::UnifiedPanel => view()
            .size_full()
            .bg(desk)
            .p(px(5.0))
            .flex_row()
            .gap(px(4.0))
            .child(
                view()
                    .flex_1()
                    .h_full()
                    .rounded(px(6.0))
                    .bg(page)
                    .p(px(6.0))
                    .child(view().w(pct(55.0)).h(px(3.5)).rounded_full().bg(line)),
            )
            .child(
                view()
                    .w(pct(38.0))
                    .h_full()
                    .rounded(px(6.0))
                    .bg(card)
                    .p(px(5.0))
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .child(view().size(px(4.5)).rounded(px(1.5)).bg(accent)),
                    )
                    .child(
                        view()
                            .w(pct(76.0))
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                view()
                                    .w_full()
                                    .h(px(6.5))
                                    .rounded(px(2.5))
                                    .bg(with_alpha(accent, 0.24)),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .h(px(6.5))
                                    .rounded(px(2.5))
                                    .bg(with_alpha(line, 0.22)),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .h(px(6.5))
                                    .rounded(px(2.5))
                                    .bg(with_alpha(line, 0.22)),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .h(px(6.5))
                                    .rounded(px(2.5))
                                    .bg(with_alpha(line, 0.22)),
                            ),
                    )
                    .child(view().h(px(2.0))),
            )
            .into_element(),
    }
}

fn top_nav_item_meta(item: SidebarTopNavItem, locale: SettingsLocale) -> (ImageSrc, &'static str) {
    match item {
        SidebarTopNavItem::NewSession => (
            icons::plus(),
            locale.tr("New session", "新建会话", "新增工作階段"),
        ),
        SidebarTopNavItem::ConfigCenter => (
            icons::codicon_extensions(),
            locale.tr("Config Center", "配置中心", "設定中心"),
        ),
        SidebarTopNavItem::UsageStatistics => (
            icons::mdi_speedometer(),
            locale.tr("Usage statistics", "用量统计", "用量統計"),
        ),
        SidebarTopNavItem::RepoHub => (
            icons::git_branch(),
            locale.tr("Repo Hub", "仓库中心", "倉庫中心"),
        ),
        SidebarTopNavItem::Workflows => {
            (icons::route(), locale.tr("Workflows", "工作流", "工作流"))
        }
    }
}

pub fn render_layout_page(
    snap: &SettingsSnapshot,
    page_width: f32,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let app = &snap.appearance;
    let wb = &snap.workbench;
    let sess = &snap.session;
    let lay = &snap.layout;
    let sw = active_swatch(snap);
    let three_cols = page_width >= 540.0;
    let two_cols = page_width >= 400.0;

    // -----------------------------------------------------------------------
    // 1. Workspace visual framing & frosted backdrop
    // -----------------------------------------------------------------------
    let surf_title = locale.tr(
        "Workspace visual style",
        "主工作区视觉层次",
        "主工作區視覺層次",
    );
    let b_surf_tiled = bridge.clone();
    let b_surf_sheets = bridge.clone();
    let tiled_card = render_schematic_option_card(
        locale.tr("Tiled panes", "平铺分栏", "平鋪分欄"),
        None,
        locale.tr(
            "Edge-to-edge panes divided by 1 px hairlines for compact full-bleed density.",
            "各功能区贴合窗口边界并以细线分隔，提供紧凑完整的显示面积。",
            "各功能區貼合視窗邊緣並以細線分隔，提供緊湊完整的顯示面積。",
        ),
        app.surface_style.is_tiled(),
        schematic_surface_preview(
            WorkspaceSurfaceStyle::Tiled,
            app.sidebar_frosted_glass,
            sw,
            theme,
        ),
        theme,
        move || {
            b_surf_tiled.send(SettingsCommand::SetWorkspaceSurfaceStyle(
                WorkspaceSurfaceStyle::Tiled,
            ));
        },
    );
    let sheets_card = render_schematic_option_card(
        locale.tr(
            "Floating rounded sheets",
            "悬浮圆角纸张",
            "懸浮圓角紙張",
        ),
        Some(locale.tr("Default", "默认", "預設")),
        locale.tr(
            "Conversations, splits, and tool panels float as elevated rounded cards over the window canvas.",
            "主对话区、分屏窗格与右侧工具面板以独立圆角纸张形态悬浮于底层背景之上。",
            "主對話區、分割窗格與右側工具面板以獨立圓角紙張形態懸浮於底層背景之上。",
        ),
        app.surface_style.is_floating_sheets(),
        schematic_surface_preview(
            WorkspaceSurfaceStyle::FloatingSheets,
            app.sidebar_frosted_glass,
            sw,
            theme,
        ),
        theme,
        move || {
            b_surf_sheets.send(SettingsCommand::SetWorkspaceSurfaceStyle(
                WorkspaceSurfaceStyle::FloatingSheets,
            ));
        },
    );

    let surface_picker = if two_cols {
        view()
            .flex_row()
            .w_full()
            .gap(px(10.0))
            .child(sheets_card)
            .child(tiled_card)
            .into_element()
    } else {
        view()
            .flex_col()
            .w_full()
            .gap(px(10.0))
            .child(sheets_card)
            .child(tiled_card)
            .into_element()
    };

    let frosted = app.sidebar_frosted_glass;
    let b_frosted = bridge.clone();
    let frosted_title = locale.tr(
        "Frosted glass backdrop",
        "侧栏与底板毛玻璃效果",
        "側欄與底板毛玻璃效果",
    );
    let frosted_desc = if app.surface_style.is_floating_sheets() {
        locale.tr(
            "Render a continuous translucent frosted-glass backdrop across the left navigation, title bar, and inter-panel gutters.",
            "使左侧导航区、顶部标题栏与悬浮面板间的底层背景呈现连续通透的毛玻璃质感。",
            "使左側導覽區、頂部標題列與懸浮面板間的底層背景呈現連續通透的毛玻璃質感。",
        )
    } else {
        locale.tr(
            "Apply a translucent frosted-glass / acrylic material to the docked left sidebar.",
            "为停靠的左侧导航栏开启半透明毛玻璃 / 亚克力背景效果。",
            "為停靠的左側導覽欄開啟半透明毛玻璃 / 壓克力背景效果。",
        )
    };
    let mut surface_rows = vec![
        card_block(surface_picker, is_highlighted(signals, surf_title), theme),
        setting_row(
            frosted_title,
            Some(frosted_desc.to_string()),
            toggle_switch(frosted, false, theme, move || {
                b_frosted.send(SettingsCommand::SetSidebarFrostedGlass(!frosted));
            }),
            stacked,
            is_highlighted(signals, frosted_title),
            theme,
        ),
    ];

    if frosted {
        let frosted_op = app.sidebar_frosted_glass_opacity_percent.clamp(
            SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT,
            SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT,
        );
        let b_fop = bridge.clone();
        let frosted_op_title =
            locale.tr("Frosted tint opacity", "毛玻璃底色浓度", "毛玻璃底色濃度");
        surface_rows.push(setting_row(
            frosted_op_title,
            Some(
                locale
                    .tr(
                        "Adjust backdrop tint coverage; lower values increase translucency while cards stay high-contrast (20% – 95%).",
                        "调节底层着色比例，数值越低背景越通透，悬浮卡片始终保持清晰对比度（20% – 95%）。",
                        "調節底層著色比例，數值越低背景越通透，懸浮卡片始終保持清晰對比度（20% – 95%）。",
                    )
                    .to_string(),
            ),
            slider_control(
                f32::from(frosted_op),
                f32::from(SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT),
                f32::from(SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT),
                5.0,
                format!("{frosted_op}%"),
                false,
                theme,
                move |v| {
                    b_fop.send(SettingsCommand::SetSidebarFrostedGlassOpacityPercent(
                        v.round().clamp(
                            f32::from(SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT),
                            f32::from(SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT),
                        ) as u16,
                    ));
                },
            ),
            stacked,
            is_highlighted(signals, frosted_op_title),
            theme,
        ));
    }

    let surface_section = settings_card(
        Some(surf_title),
        Some(locale.tr(
            "Configure spatial framing of workspace panels and window backdrop translucency.",
            "设置工作区面板的空间形态与窗口背景通透材质。",
            "設定工作區面板的空間形態與視窗背景通透材質。",
        )),
        None,
        surface_rows,
        theme,
    );

    // -----------------------------------------------------------------------
    // 2. Left Navigation Architecture
    // -----------------------------------------------------------------------
    let sb_title = locale.tr("Left navigation layout", "左侧导航架构", "左側導覽架構");
    let b_sb_classic = bridge.clone();
    let b_sb_activity = bridge.clone();
    let b_sb_compact = bridge.clone();
    let classic_card = render_schematic_option_card(
        locale.tr("Classic list", "经典列表", "經典清單"),
        Some(locale.tr("Default", "默认", "預設")),
        locale.tr(
            "Global entries appear as icon-and-label rows above the directory tree.",
            "全局功能入口以图标加文字列表置于目录树上方，层级清晰直观。",
            "全域功能入口以圖示加文字清單置於目錄樹上方，層級清晰直觀。",
        ),
        lay.sidebar_layout_style == SidebarLayoutStyle::Classic,
        schematic_sidebar_preview(SidebarLayoutStyle::Classic, sw),
        theme,
        move || {
            b_sb_classic.send(SettingsCommand::SetSidebarLayoutStyle(
                SidebarLayoutStyle::Classic,
            ));
        },
    );
    let activity_card = render_schematic_option_card(
        locale.tr("Side icon bar", "侧翼图标栏", "側翼圖示欄"),
        None,
        locale.tr(
            "Dedicated narrow icon strip on the far left with an independently collapsible directory tree.",
            "在窗口最左侧固定窄幅竖向图标条，内侧项目与 Bots 目录面板支持独立收折。",
            "於視窗最左側固定窄幅直向圖示列，內側專案與 Bots 目錄面板支援獨立收摺。",
        ),
        lay.sidebar_layout_style == SidebarLayoutStyle::ActivityRail,
        schematic_sidebar_preview(SidebarLayoutStyle::ActivityRail, sw),
        theme,
        move || {
            b_sb_activity.send(SettingsCommand::SetSidebarLayoutStyle(
                SidebarLayoutStyle::ActivityRail,
            ));
        },
    );
    let compact_card = render_schematic_option_card(
        locale.tr("Compact top dock", "紧凑顶部坞", "緊湊頂部塢"),
        None,
        locale.tr(
            "Keep a single-column width and condense global entries into a horizontal top icon bar.",
            "保持单栏宽度不变，将全局入口聚合为顶部横向图标栏，留出更多纵向会话列表空间。",
            "保持單欄寬度不變，將全域入口聚合為頂部橫向圖示列，留出更多縱向工作階段清單空間。",
        ),
        lay.sidebar_layout_style == SidebarLayoutStyle::CompactDock,
        schematic_sidebar_preview(SidebarLayoutStyle::CompactDock, sw),
        theme,
        move || {
            b_sb_compact.send(SettingsCommand::SetSidebarLayoutStyle(
                SidebarLayoutStyle::CompactDock,
            ));
        },
    );

    let sidebar_picker = if three_cols {
        view()
            .flex_row()
            .w_full()
            .gap(px(10.0))
            .child(classic_card)
            .child(activity_card)
            .child(compact_card)
            .into_element()
    } else {
        view()
            .flex_col()
            .w_full()
            .gap(px(10.0))
            .child(classic_card)
            .child(activity_card)
            .child(compact_card)
            .into_element()
    };

    let bot_enabled = snap.bot_workspace_enabled;
    let mode_tab_idx = match wb.sidebar_mode_tab_order {
        SidebarModeTabOrder::ProjectsFirst => 0,
        SidebarModeTabOrder::BotsFirst => 1,
    };
    let b_mode_order = bridge.clone();
    let mode_order_title = locale.tr(
        "Projects & Bots switcher order",
        "项目与 Bots 切换顺序",
        "專案與 Bots 切換順序",
    );
    let mut sidebar_rows = vec![
        card_block(sidebar_picker, is_highlighted(signals, sb_title), theme),
        setting_row(
            mode_order_title,
            Some(
                locale
                    .tr(
                        "Specify which workspace domain leads the switcher and opens first when Bot mode is enabled.",
                        "指定启用 Bot 后切换栏与侧翼图标栏中两类空间的先后次序，首项作为启动默认视图。",
                        "指定啟用 Bot 後切換列與側翼圖示列中兩類空間的先後次序，首項作為啟動預設視圖。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Projects / Bots", "项目 / Bots", "專案 / Bots")),
                    SegmentItem::text(locale.tr("Bots / Projects", "Bots / 项目", "Bots / 專案")),
                ],
                mode_tab_idx,
                true,
                30.0,
                !bot_enabled,
                theme,
                move |idx| {
                    if !bot_enabled {
                        return;
                    }
                    let next = if idx == 0 {
                        SidebarModeTabOrder::ProjectsFirst
                    } else {
                        SidebarModeTabOrder::BotsFirst
                    };
                    b_mode_order.send(SettingsCommand::SetSidebarModeTabOrder(next));
                },
            ),
            stacked,
            is_highlighted(signals, mode_order_title),
            theme,
        ),
    ];

    if lay.sidebar_layout_style.is_activity_rail() {
        let auto_fold = lay.auto_collapse_on_stage_page;
        let b_af = bridge.clone();
        sidebar_rows.push(setting_row(
            locale.tr(
                "Auto-fold directory tree on full-page views",
                "浏览全屏功能页时自动折叠目录树",
                "瀏覽全螢幕功能頁時自動摺疊目錄樹",
            ),
            Some(
                if snap.developer.workflows_beta {
                    locale.tr(
                        "Temporarily collapse the inner directory tree while viewing Config Center, Usage, Repo Hub, or Workflows, and restore it upon returning.",
                        "进入配置中心、用量统计、仓库中心或工作流时临时收起内侧目录栏，返回对话时自动展开。",
                        "進入設定中心、用量統計、倉庫中心或工作流時臨時收起內側目錄欄，返回對話時自動展開。",
                    )
                } else {
                    locale.tr(
                        "Temporarily collapse the inner directory tree while viewing Config Center, Usage, or Repo Hub, and restore it upon returning.",
                        "进入配置中心、用量统计或仓库中心时临时收起内侧目录栏，返回对话时自动展开。",
                        "進入設定中心、用量統計或倉庫中心時臨時收起內側目錄欄，返回對話時自動展開。",
                    )
                }
                .to_string(),
            ),
            toggle_switch(auto_fold, false, theme, move || {
                b_af.send(SettingsCommand::SetSidebarAutoCollapseOnStage(!auto_fold));
            }),
            stacked,
            false,
            theme,
        ));
    }

    let sidebar_section = settings_card(
        Some(sb_title),
        Some(locale.tr(
            "Manage how global entries, Projects, and Bots are structured on the left side of the window.",
            "管理全局功能入口与项目 / Bots 目录树在窗口左侧的排布结构。",
            "管理全域功能入口與專案 / Bots 目錄樹在視窗左側的排佈結構。",
        )),
        None,
        sidebar_rows,
        theme,
    );

    // -----------------------------------------------------------------------
    // 3. Multi-instance view
    // -----------------------------------------------------------------------
    let inst_title = locale.tr("Multi-instance view", "多实例视图", "多實例視圖");
    let inst_sub = if lay.paired_instance_count == 0 {
        locale
            .tr(
                "Determines how projects and sessions are organized across hosts once remote SSH, WSL, or cloud instances are paired.",
                "关联 SSH、WSL 或远端运行实例并切换至跨实例范围后，按所选视图组织项目与会话。",
                "關聯 SSH、WSL 或遠端執行實例並切換至跨實例範圍後，依所選視圖組織專案與工作階段。",
            )
            .to_string()
    } else {
        locale.tr_fmt(
            "Select how projects and sessions across {count} paired remote instances are presented in aggregated scope.",
            "当前已接入 {count} 个远端实例，选择跨实例聚合范围下的目录呈现形式。",
            "目前已接入 {count} 個遠端實例，選擇跨實例聚合範圍下的目錄呈現形式。",
            &[("count", lay.paired_instance_count.to_string())],
        )
    };
    let b_inst_tab = bridge.clone();
    let b_inst_grp = bridge.clone();
    let tab_card = render_schematic_option_card(
        locale.tr("Horizontal instance tabs", "横向实例标签栏", "橫向實例分頁列"),
        Some(locale.tr("Default", "默认", "預設")),
        locale.tr(
            "Switch active hosts via a horizontal tab strip above a focused single-instance directory tree.",
            "在目录上方提供横向滚动的实例切换标签条，下方完整呈现当前选中实例的项目树。",
            "於目錄上方提供橫向捲動的實例切換分頁列，下方完整呈現目前選中實例的專案樹。",
        ),
        lay.multi_instance_layout.is_tabs(),
        schematic_instance_preview(SidebarMultiInstanceLayout::Tabs, sw),
        theme,
        move || {
            b_inst_tab.send(SettingsCommand::SetSidebarMultiInstanceLayout(
                SidebarMultiInstanceLayout::Tabs,
            ));
        },
    );
    let grp_card = render_schematic_option_card(
        locale.tr("Grouped instance sections", "按实例分组树", "依實例分組樹"),
        None,
        locale.tr(
            "Stack local and remote hosts vertically as collapsible sections in one unified tree.",
            "将本机与各远端实例纵向排列为可折叠分组，同屏总览所有主机的项目与会话。",
            "將本機與各遠端實例縱向排列為可摺疊分組，同屏總覽所有主機的專案與工作階段。",
        ),
        lay.multi_instance_layout.is_grouped(),
        schematic_instance_preview(SidebarMultiInstanceLayout::Grouped, sw),
        theme,
        move || {
            b_inst_grp.send(SettingsCommand::SetSidebarMultiInstanceLayout(
                SidebarMultiInstanceLayout::Grouped,
            ));
        },
    );
    let inst_picker = if two_cols {
        view()
            .flex_row()
            .w_full()
            .gap(px(10.0))
            .child(tab_card)
            .child(grp_card)
            .into_element()
    } else {
        view()
            .flex_col()
            .w_full()
            .gap(px(10.0))
            .child(tab_card)
            .child(grp_card)
            .into_element()
    };
    let inst_section = settings_card(
        Some(inst_title),
        Some(&inst_sub),
        None,
        vec![card_block(
            inst_picker,
            is_highlighted(signals, inst_title),
            theme,
        )],
        theme,
    );

    // -----------------------------------------------------------------------
    // 4. Directory Tree Interaction & Metadata
    // -----------------------------------------------------------------------
    let hover_peek = lay.hover_peek_enabled;
    let b_peek = bridge.clone();
    let peek_title = locale.tr(
        "Edge-hover quick peek",
        "折叠状态下边缘悬停速览",
        "摺疊狀態下邊緣懸停速覽",
    );
    let peek_row = setting_row(
        peek_title,
        Some(
            locale
                .tr(
                    "Open a temporary floating directory drawer when hovering the sidebar toggle or side icon bar while collapsed.",
                    "左侧栏折叠后，指针移至左上角展开按钮或侧翼图标栏时弹出浮动预览面板。",
                    "左側欄摺疊後，指標移至左上角展開按鈕或側翼圖示列時彈出浮動預覽面板。",
                )
                .to_string(),
        ),
        toggle_switch(hover_peek, false, theme, move || {
            b_peek.send(SettingsCommand::SetSidebarHoverPeekEnabled(!hover_peek));
        }),
        stacked,
        is_highlighted(signals, peek_title),
        theme,
    );

    let auto_follow = lay.auto_follow_active_session;
    let b_follow = bridge.clone();
    let follow_title = locale.tr(
        "Sync directory scroll to focused session",
        "切换焦点会话时同步定位目录",
        "切換焦點工作階段時同步定位目錄",
    );
    let follow_row = setting_row(
        follow_title,
        Some(
            locale
                .tr(
                    "Expand parent folders and scroll the active session into view whenever conversation focus changes.",
                    "激活不同会话或分屏窗格时，自动展开所属项目并将对应条目滚动至可视范围。",
                    "啟用不同工作階段或分割窗格時，自動展開所屬專案並將對應項目捲動至可視範圍。",
                )
                .to_string(),
        ),
        toggle_switch(auto_follow, false, theme, move || {
            b_follow.send(SettingsCommand::SetSidebarAutoFollowSession(!auto_follow));
        }),
        stacked,
        is_highlighted(signals, follow_title),
        theme,
    );

    let show_time = lay.show_session_activity_time;
    let b_time = bridge.clone();
    let time_title = locale.tr(
        "Show relative timestamps on idle sessions",
        "显示空闲会话相对时间",
        "顯示閒置工作階段相對時間",
    );
    let time_row = setting_row(
        time_title,
        Some(
            locale
                .tr(
                    "Append elapsed time since the latest turn on non-running session entries.",
                    "在非执行态的会话条目尾部展示最近一次交互的相对时长。",
                    "於非執行態的工作階段項目尾部顯示最近一次互動的相對時長。",
                )
                .to_string(),
        ),
        toggle_switch(show_time, false, theme, move || {
            b_time.send(SettingsCommand::SetSidebarShowActivityTime(!show_time));
        }),
        stacked,
        is_highlighted(signals, time_title),
        theme,
    );

    let show_git = wb.show_git_change_count;
    let b_git = bridge.clone();
    let git_title = locale.tr(
        "Show Git change count",
        "显示 Git 变更计数",
        "顯示 Git 變更計數",
    );
    let git_row = setting_row(
        git_title,
        Some(
            locale
                .tr(
                    "Annotate project entries and Git inspector triggers with uncommitted file counts.",
                    "在项目条目与 Git 检查器入口旁标注当前未提交的改动文件数量。",
                    "於專案項目與 Git 檢查器入口旁標註目前未提交的變更檔案數量。",
                )
                .to_string(),
        ),
        toggle_switch(show_git, false, theme, move || {
            b_git.send(SettingsCommand::SetShowGitChangeCount(!show_git));
        }),
        stacked,
        is_highlighted(signals, git_title),
        theme,
    );

    let hier_idx = match snap.sidebar_hierarchy {
        SidebarHierarchyMode::Compact => 0,
        SidebarHierarchyMode::Detailed => 1,
    };
    let b_hier = bridge.clone();
    let hier_title = locale.tr("Sidebar hierarchy", "侧栏层级样式", "側邊欄層級樣式");
    let hier_row = setting_row(
        hier_title,
        Some(
            locale
                .tr(
                    "Session view lists conversations directly under each project; Workspace view includes Git worktree rows.",
                    "会话视图在项目下直接平铺会话；工作区视图额外展示 Git Worktree 分支层级。",
                    "會話視圖於專案下直接平鋪工作階段；工作區視圖額外顯示 Git Worktree 分支層級。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Session view", "会话视图", "會話視圖")),
                SegmentItem::text(locale.tr("Workspace view", "工作区视图", "工作區視圖")),
            ],
            hier_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    SidebarHierarchyMode::Compact
                } else {
                    SidebarHierarchyMode::Detailed
                };
                b_hier.send(SettingsCommand::SetSidebarHierarchy(mode));
            },
        ),
        stacked,
        is_highlighted(signals, hier_title),
        theme,
    );

    let behavior_section = settings_card(
        Some(locale.tr(
            "Directory tree interaction & metadata",
            "目录树交互与显示项",
            "目錄樹互動與顯示項",
        )),
        None,
        None,
        vec![peek_row, follow_row, time_row, git_row, hier_row],
        theme,
    );

    // -----------------------------------------------------------------------
    // 5. Global Navigation Entries & Order
    // -----------------------------------------------------------------------
    let nav_heading = locale.tr(
        "Global navigation entries & order",
        "全局功能入口与顺序",
        "全域功能入口與順序",
    );
    let nav_desc = locale.tr(
        "Toggle visibility or adjust the sequence of left-hand global entries; hidden views remain reachable via Command Palette (Ctrl+K / ⌘K).",
        "开启或隐藏左侧全局功能入口并调整排列顺序；已隐藏的功能仍可通过命令面板（Ctrl+K / ⌘K）随时调用。",
        "開啟或隱藏左側全域功能入口並調整排列順序；已隱藏的功能仍可透過指令面板（Ctrl+K / ⌘K）隨時呼叫。",
    );

    let ordered_nav: Vec<SidebarTopNavItem> =
        SidebarTopNavItem::normalize_order(&lay.top_nav_order)
            .into_iter()
            .filter(|item| *item != SidebarTopNavItem::Workflows || snap.developer.workflows_beta)
            .collect();
    let nav_len = ordered_nav.len();
    let mut nav_rows = Vec::with_capacity(nav_len);
    for (idx, item) in ordered_nav.into_iter().enumerate() {
        let (icon_src, item_name) = top_nav_item_meta(item, locale);
        let is_visible = !lay.top_nav_hidden.contains(&item);
        let b_up = bridge.clone();
        let b_down = bridge.clone();
        let b_vis = bridge.clone();

        let row_el = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .min_w(px(0.0))
                    .flex_1()
                    .child(
                        svg(icons::grip_vertical())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(with_alpha(theme.fg_muted, 0.55)),
                    )
                    .child(
                        svg(icon_src)
                            .size(px(15.0))
                            .flex_shrink_0()
                            .text_color(if is_visible { theme.fg } else { theme.fg_muted }),
                    )
                    .child(
                        text(item_name)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_visible { theme.fg } else { theme.fg_muted })
                            .truncate(),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(icon_btn(
                        icons::arrow_up(),
                        26.0,
                        13.0,
                        theme.fg_muted,
                        idx == 0,
                        theme,
                        move || {
                            b_up.send(SettingsCommand::MoveSidebarTopNavItem {
                                item,
                                move_up: true,
                            });
                        },
                    ))
                    .child(icon_btn(
                        icons::arrow_down(),
                        26.0,
                        13.0,
                        theme.fg_muted,
                        idx + 1 >= nav_len,
                        theme,
                        move || {
                            b_down.send(SettingsCommand::MoveSidebarTopNavItem {
                                item,
                                move_up: false,
                            });
                        },
                    ))
                    .child(toggle_switch(is_visible, false, theme, move || {
                        b_vis.send(SettingsCommand::SetSidebarTopNavItemVisible {
                            item,
                            visible: !is_visible,
                        });
                    })),
            )
            .into_element();
        nav_rows.push(row_el);
    }

    let b_reset_nav = bridge.clone();
    let reset_nav_btn = secondary_btn(
        locale.tr("Reset entries", "重置入口与顺序", "重設入口與順序"),
        Some(icons::rotate_ccw()),
        !lay.top_nav_customized,
        true,
        28.0,
        theme,
        move || b_reset_nav.send(SettingsCommand::ResetSidebarTopNavOrder),
    );
    let nav_section = settings_card(
        Some(nav_heading),
        Some(nav_desc),
        Some(reset_nav_btn),
        vec![card_block(
            view()
                .flex_col()
                .w_full()
                .gap(px(2.0))
                .children(nav_rows)
                .into_element(),
            is_highlighted(signals, nav_heading),
            theme,
        )],
        theme,
    );

    // -----------------------------------------------------------------------
    // 6. Right Workbench & Integrated Panel
    // -----------------------------------------------------------------------
    let rw_title = locale.tr(
        "Right workbench & integrated panel",
        "右侧工作台与集成面板",
        "右側工作台與整合面板",
    );
    let b_rw_rail = bridge.clone();
    let b_rw_panel = bridge.clone();
    let rw_rail_card = render_schematic_option_card(
        locale.tr("Docked right icon rail", "固定右侧图标栏", "固定右側圖示欄"),
        Some(locale.tr("Default", "默认", "預設")),
        locale.tr(
            "Dedicated vertical tool strip on the right edge that toggles editor and inspector columns.",
            "窗口右侧常驻独立工具图标条，按需展开代码编辑器与文件 / Git 检查器分栏。",
            "視窗右側常駐獨立工具圖示列，依需求展開程式碼編輯器與檔案 / Git 檢查器分欄。",
        ),
        lay.right_workbench_style == RightWorkbenchStyle::ActivityRail,
        schematic_right_workbench_preview(RightWorkbenchStyle::ActivityRail, sw),
        theme,
        move || {
            b_rw_rail.send(SettingsCommand::SetRightWorkbenchStyle(
                RightWorkbenchStyle::ActivityRail,
            ));
        },
    );
    let rw_panel_card = render_schematic_option_card(
        locale.tr(
            "Integrated workbench panel",
            "一体化集成面板",
            "一體化整合面板",
        ),
        None,
        locale.tr(
            "Omit the fixed right icon strip; list all workbench tools on the initial view and open each tool as an on-demand tab.",
            "隐藏右侧常驻图标条，初始展示全部右侧工具入口列表，按需点击打开对应标签页。",
            "隱藏右側常駐圖示列，初始顯示全部右側工具入口清單，依需求點擊開啟對應分頁。",
        ),
        lay.right_workbench_style == RightWorkbenchStyle::UnifiedPanel,
        schematic_right_workbench_preview(RightWorkbenchStyle::UnifiedPanel, sw),
        theme,
        move || {
            b_rw_panel.send(SettingsCommand::SetRightWorkbenchStyle(
                RightWorkbenchStyle::UnifiedPanel,
            ));
        },
    );
    let rw_picker = if two_cols {
        view()
            .flex_row()
            .w_full()
            .gap(px(10.0))
            .child(rw_rail_card)
            .child(rw_panel_card)
            .into_element()
    } else {
        view()
            .flex_col()
            .w_full()
            .gap(px(10.0))
            .child(rw_rail_card)
            .child(rw_panel_card)
            .into_element()
    };

    let mut rw_rows = vec![card_block(
        rw_picker,
        is_highlighted(signals, rw_title),
        theme,
    )];

    if lay.right_workbench_style.is_unified_panel() {
        let pinned = lay.right_unified_pin_file_tree;
        let b_pin = bridge.clone();
        rw_rows.push(setting_row(
            locale.tr(
                "Pin file tree split inside integrated panel",
                "在集成面板内并排固定文件树",
                "於整合面板內並排固定檔案樹",
            ),
            Some(
                locale
                    .tr(
                        "Keep the workspace directory tree docked alongside editor tabs inside the integrated right panel (also toggleable from the panel header).",
                        "在一体化面板内部左侧常驻工作区文件目录栏，也可通过面板右上角图钉按钮即时切换。",
                        "於一體化面板內部左側常駐工作區檔案目錄欄，亦可透過面板右上角圖釘按鈕即時切換。",
                    )
                    .to_string(),
            ),
            toggle_switch(pinned, false, theme, move || {
                b_pin.send(SettingsCommand::SetRightUnifiedPinFileTree(!pinned));
            }),
            stacked,
            false,
            theme,
        ));
    } else {
        let split_idx = match lay.right_panel_split_policy {
            RightPanelSplitPolicy::SideBySide => 0,
            RightPanelSplitPolicy::SingleColumn => 1,
        };
        let b_split = bridge.clone();
        rw_rows.push(setting_row(
            locale.tr(
                "Editor & inspector split policy",
                "编辑器与检查器分栏策略",
                "編輯器與檢查器分欄策略",
            ),
            Some(
                locale
                    .tr(
                        "Choose whether the editor and Files/Git inspector dock side by side or share a single right column.",
                        "选择代码编辑器与文件 / Git 检查器同时打开时并排停靠，或共享单栏切换显示。",
                        "選擇程式碼編輯器與檔案 / Git 檢查器同時開啟時並排停靠，或共享單欄切換顯示。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Side by side", "双栏并排", "雙欄並排")),
                    SegmentItem::text(locale.tr("Single column", "单栏切换", "單欄切換")),
                ],
                split_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let next = if idx == 0 {
                        RightPanelSplitPolicy::SideBySide
                    } else {
                        RightPanelSplitPolicy::SingleColumn
                    };
                    b_split.send(SettingsCommand::SetRightPanelSplitPolicy(next));
                },
            ),
            stacked,
            false,
            theme,
        ));
    }

    if !lay.right_tools.is_empty() {
        let tools_len = lay.right_tools.len();
        for (idx, tool) in lay.right_tools.iter().enumerate() {
            let id_up = tool.id.clone();
            let id_down = tool.id.clone();
            let id_vis = tool.id.clone();
            let is_vis = tool.visible;
            let b_tup = bridge.clone();
            let b_tdown = bridge.clone();
            let b_tvis = bridge.clone();

            let mut label_row = view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    svg(icons::grip_vertical())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(with_alpha(theme.fg_muted, 0.55)),
                )
                .child(
                    text(tool.label.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_vis { theme.fg } else { theme.fg_muted })
                        .truncate(),
                );
            if let Some(plugin) = &tool.plugin_name {
                label_row = label_row.child(muted_pill(plugin, false, theme));
            }

            rw_rows.push(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(label_row)
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(icon_btn(
                                icons::arrow_up(),
                                26.0,
                                13.0,
                                theme.fg_muted,
                                idx == 0,
                                theme,
                                move || {
                                    b_tup.send(SettingsCommand::MoveRightWorkbenchTool {
                                        id: id_up.clone(),
                                        move_up: true,
                                    });
                                },
                            ))
                            .child(icon_btn(
                                icons::arrow_down(),
                                26.0,
                                13.0,
                                theme.fg_muted,
                                idx + 1 >= tools_len,
                                theme,
                                move || {
                                    b_tdown.send(SettingsCommand::MoveRightWorkbenchTool {
                                        id: id_down.clone(),
                                        move_up: false,
                                    });
                                },
                            ))
                            .child(toggle_switch(is_vis, false, theme, move || {
                                b_tvis.send(SettingsCommand::SetRightWorkbenchToolVisible {
                                    id: id_vis.clone(),
                                    visible: !is_vis,
                                });
                            })),
                    )
                    .into_element(),
            );
        }
    }

    let b_reset_rw = bridge.clone();
    let reset_rw_btn = secondary_btn(
        locale.tr("Restore tools", "恢复默认工具", "還原預設工具"),
        Some(icons::rotate_ccw()),
        !lay.right_tools_customized,
        true,
        28.0,
        theme,
        move || b_reset_rw.send(SettingsCommand::ResetRightWorkbenchTools),
    );
    let rw_section = settings_card(
        Some(rw_title),
        Some(locale.tr(
            "Define how the editor, file tree, Git inspector, subagents, and device previews are organized on the right.",
            "定义代码编辑器、文件树、Git 检查器、子 Agent 与设备预览在窗口右侧的组织形态及工具顺序。",
            "定義程式碼編輯器、檔案樹、Git 檢查器、子 Agent 與裝置預覽於視窗右側的組織形態及工具順序。",
        )),
        Some(reset_rw_btn),
        rw_rows,
        theme,
    );

    // -----------------------------------------------------------------------
    // 7. Top Bar Controls, Reading Width & Panel Sizing
    // -----------------------------------------------------------------------
    let show_hist = wb.topbar_show_history_buttons;
    let b_hist = bridge.clone();
    let hist_title = locale.tr(
        "Show Back & Forward in top bar",
        "顶栏显示历史后退 / 前进按钮",
        "頂欄顯示歷史後退 / 前進按鈕",
    );
    let hist_row = setting_row(
        hist_title,
        Some(
            locale
                .tr(
                    "Disable to keep the top-left corner compact; keyboard and mouse navigation shortcuts stay active.",
                    "关闭后精简顶栏左侧按钮区域，仍可使用键盘快捷键或鼠标侧键跳转历史记录。",
                    "關閉後精簡頂欄左側按鈕區域，仍可使用鍵盤快捷鍵或滑鼠側鍵跳轉歷史記錄。",
                )
                .to_string(),
        ),
        toggle_switch(show_hist, false, theme, move || {
            b_hist.send(SettingsCommand::SetTopbarShowHistoryButtons(!show_hist));
        }),
        stacked,
        is_highlighted(signals, hist_title),
        theme,
    );

    let show_caps = wb.topbar_show_capability_pills;
    let b_caps = bridge.clone();
    let caps_row = setting_row(
        locale.tr(
            "Show session capability pills in top bar",
            "顶栏显示会话能力状态徽标",
            "頂欄顯示工作階段能力狀態徽標",
        ),
        Some(
            locale
                .tr(
                    "Display active browser, computer, and mobile device badges beside the conversation title.",
                    "在当前会话标题旁展示已挂载的浏览器、电脑操作与移动设备实时状态胶囊。",
                    "於目前工作階段標題旁顯示已掛載的瀏覽器、電腦操作與行動裝置即時狀態膠囊。",
                )
                .to_string(),
        ),
        toggle_switch(show_caps, false, theme, move || {
            b_caps.send(SettingsCommand::SetTopbarShowCapabilityPills(!show_caps));
        }),
        stacked,
        false,
        theme,
    );

    let term_span_idx = match wb.bottom_terminal_span {
        BottomTerminalSpan::FullWorkspace => 0,
        BottomTerminalSpan::ConversationOnly => 1,
    };
    let b_tspan = bridge.clone();
    let tspan_title = locale.tr(
        "Bottom terminal span",
        "底部终端停靠跨度",
        "底部終端機停靠跨度",
    );
    let tspan_row = setting_row(
        tspan_title,
        Some(
            locale
                .tr(
                    "Span the bottom terminal across the full workspace or dock it strictly beneath the conversation column so right panels remain full-height.",
                    "设置底部终端面板横跨整个主工作区，或仅停靠于对话列下方以保持右侧面板完整高度。",
                    "設定底部終端機面板橫跨整個主工作區，或僅停靠於對話欄下方以保持右側面板完整高度。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Full workspace", "横跨工作区", "橫跨工作區")),
                SegmentItem::text(locale.tr("Under conversation", "仅对话列下方", "僅對話欄下方")),
            ],
            term_span_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let next = if idx == 0 {
                    BottomTerminalSpan::FullWorkspace
                } else {
                    BottomTerminalSpan::ConversationOnly
                };
                b_tspan.send(SettingsCommand::SetBottomTerminalSpan(next));
            },
        ),
        stacked,
        is_highlighted(signals, tspan_title),
        theme,
    );

    let width_idx = match sess.content_width {
        SessionContentWidthMode::Narrow => 0,
        SessionContentWidthMode::Standard => 1,
        SessionContentWidthMode::Full => 2,
    };
    let b_width = bridge.clone();
    let width_title = locale.tr(
        "Session content width",
        "会话内容阅读宽度",
        "工作階段內容閱讀寬度",
    );
    let width_row = setting_row(
        width_title,
        Some(
            locale
                .tr(
                    "Maximum reading column width for messages and composer inside conversations.",
                    "设置主对话区内消息流与输入框的最大版心宽度。",
                    "設定主對話區內訊息流與輸入框的最大版心寬度。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Narrow", "窄幅", "窄幅")),
                SegmentItem::text(locale.tr("Standard", "标准", "標準")),
                SegmentItem::text(locale.tr("Full", "全宽", "全寬")),
            ],
            width_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = match idx {
                    0 => SessionContentWidthMode::Narrow,
                    2 => SessionContentWidthMode::Full,
                    _ => SessionContentWidthMode::Standard,
                };
                b_width.send(SettingsCommand::SetSessionContentWidth(mode));
            },
        ),
        stacked,
        is_highlighted(signals, width_title),
        theme,
    );

    let turn_rail = sess.turn_preview_rail;
    let b_trail = bridge.clone();
    let trail_title = locale.tr("Turn preview rail", "轮次预览导轨", "輪次預覽導軌");
    let trail_row = setting_row(
        trail_title,
        Some(
            locale
                .tr(
                    "Display a compact turn index along the conversation edge for quick navigation.",
                    "在对话侧边展示轮次索引导轨，便于长会话快速定位与跳转。",
                    "於對話側邊顯示輪次索引導軌，便於長工作階段快速定位與跳轉。",
                )
                .to_string(),
        ),
        toggle_switch(turn_rail, false, theme, move || {
            b_trail.send(SettingsCommand::SetTurnPreviewRail(!turn_rail));
        }),
        stacked,
        is_highlighted(signals, trail_title),
        theme,
    );

    let remember = wb.remember_layout;
    let b_rem = bridge.clone();
    let rem_title = locale.tr(
        "Remember panel sizes",
        "跨重启保留面板尺寸",
        "跨重啟保留面板尺寸",
    );
    let rem_row = setting_row(
        rem_title,
        Some(
            locale
                .tr(
                    "Restore custom sidebar and right workbench widths and open states across restarts.",
                    "退出重开后自动恢复左侧栏与右侧工作台的自定义宽度及展开状态。",
                    "結束重開後自動還原左側欄與右側工作台的自訂寬度及展開狀態。",
                )
                .to_string(),
        ),
        toggle_switch(remember, false, theme, move || {
            b_rem.send(SettingsCommand::SetRememberLayout(!remember));
        }),
        stacked,
        is_highlighted(signals, rem_title),
        theme,
    );

    let b_reset_all = bridge;
    let reset_all_row = setting_row(
        locale.tr(
            "Reset panel proportions",
            "恢复默认面板比例",
            "還原預設面板比例",
        ),
        Some(
            locale
                .tr(
                    "Reset all docked sidebar and workbench panel widths and visibility flags to defaults.",
                    "将所有停靠侧栏与工作台面板的宽度及开关状态重置为初始默认值。",
                    "將所有停靠側欄與工作台面板的寬度及開關狀態重設為初始預設值。",
                )
                .to_string(),
        ),
        secondary_btn(
            locale.tr("Reset layout", "重置面板尺寸", "重設面板尺寸"),
            Some(icons::rotate_ccw()),
            false,
            true,
            30.0,
            theme,
            move || b_reset_all.send(SettingsCommand::ResetWorkbenchLayout),
        ),
        stacked,
        false,
        theme,
    );

    let canvas_section = settings_card(
        Some(locale.tr(
            "Top bar controls, reading width & panel sizing",
            "顶栏控件、阅读宽度与面板尺寸",
            "頂欄控制項、閱讀寬度與面板尺寸",
        )),
        None,
        None,
        vec![
            hist_row,
            caps_row,
            tspan_row,
            width_row,
            trail_row,
            rem_row,
            reset_all_row,
        ],
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(surface_section)
        .child(sidebar_section)
        .child(inst_section)
        .child(behavior_section)
        .child(nav_section)
        .child(rw_section)
        .child(canvas_section)
        .into_element()
}
