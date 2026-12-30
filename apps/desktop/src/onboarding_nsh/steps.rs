//! Five interactive left-pane steps for the NSH Desktop Onboarding experience:
//! 1. Welcome — Brand identity, interactive 2x2 capability pillars, language.
//! 2. Appearance — Visual color-scheme cards, 36-theme palette studio, window
//!    close behavior, and sidebar frosted glass.
//! 3. Agents — Detection, one-click managed installs with live progress bars,
//!    searchable 60+ Agent catalog, and inline Network Proxy modal trigger.
//! 4. Capabilities — Opt-in modern Vibex superpowers synced to live previews.
//! 5. Launchpad — Project folder, CLI history import, starting surface, mobile
//!    QR pairing toggle, and narrow-viewport setup summary.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec, PlaybackDirection},
    element::{ImageSrc, overlay},
    geometry::{Point, Points},
    overlay::{Align, Placement},
    prelude::*,
};
use vibex_bot_ui::avatar::{AvatarLiveClock, bot_avatar_live_passive};
use vibex_core::{BotAvatarColor, BotExpressionState};
use vibex_desktop_model::{
    CloseBehavior, NetworkProxyMode, RightWorkbenchStyle, SidebarLayoutStyle,
    ThemeMode as ModelThemeMode, WorkspaceSurfaceStyle,
};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, ghost_btn, icon_btn, icons, mix_hsla, muted_pill,
    outline_action_btn, popover_enter_motion_spec, search_bar, segmented_control, status_pill,
    toggle_switch, with_alpha,
};

use super::{
    NshStageMetrics, OnboardingAgentRowSnapshot, OnboardingCapabilityId, OnboardingHistorySnapshot,
    OnboardingLaunchTarget, OnboardingNshBridge, OnboardingNshCommand, OnboardingNshSnapshot,
    OnboardingNshStep, OnboardingThemeSwatch, OnboardingUiSignals, WelcomeShowcaseTab,
    demo_bot_avatar, scale_alpha, showcases, sw_color,
};
use crate::onboarding::OnboardingAgentStatus;

const PALETTE_COLLAPSED_ROWS: usize = 2;

fn pct(v: f32) -> DefiniteLength {
    relative(v / 100.0)
}

fn render_step_heading(
    eyebrow: &'static str,
    title: &'static str,
    lead: &'static str,
    theme: NshTheme,
) -> View {
    view()
        .w_full()
        .flex_col()
        .gap(px(5.0))
        .child(
            text(eyebrow)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.theme_accent()),
        )
        .child(
            text(title)
                .text_size(px(23.0))
                .line_height(px(29.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.fg),
        )
        .child(
            text(lead)
                .w_full()
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(theme.fg_muted),
        )
}

// ============================================================================
// Step 1: Welcome
// ============================================================================

pub(crate) fn render_welcome_step(
    snap: &OnboardingNshSnapshot,
    metrics: NshStageMetrics,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

    // Brand lockup mirroring desktop startup wordmark + version pill.
    let scale = 28.0_f32 / 42.0_f32;
    let mut version_text = text(format!("v{}", snap.version))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .tabular_nums()
        .text_color(accent);
    if let Some(code_font) = snap.appearance.code_font_shared() {
        version_text = version_text.font_family(code_font);
    } else {
        version_text = version_text.font_family(SharedString::from("monospace"));
    }

    let wordmark = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(1.5))
                .child(
                    view()
                        .mt(px(2.0 * scale))
                        .relative()
                        .top(px(-5.0 * scale))
                        .child(
                            svg(icons::vibex_mark())
                                .w(px(46.0 * scale))
                                .h(px(45.0 * scale))
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    text("ibex")
                        .text_size(px(28.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .px(px(8.5))
                .py(px(3.0))
                .rounded_full()
                .bg(theme.status_pill_bg(accent))
                .border_1()
                .border_color(with_alpha(accent, if theme.dark { 0.28 } else { 0.20 }))
                .child(version_text),
        );

    let pillars: [(WelcomeShowcaseTab, ImageSrc, &str, &str); 4] = [
        (
            WelcomeShowcaseTab::Workbench,
            icons::sparkles(),
            locale.tr(
                "Multi-Agent Workbench",
                "多 Agent 编程工作台",
                "多 Agent 程式工作台",
            ),
            locale.tr(
                "60+ Agents, Worktrees, inline Git diffs & terminal",
                "60+ Agent、Worktree 分支、Git 变更与内置终端",
                "60+ Agent、Worktree 分支、Git 變更與內建終端",
            ),
        ),
        (
            WelcomeShowcaseTab::BotSpace,
            icons::bot(),
            locale.tr(
                "Vibex Bot Space",
                "Vibex Bot 伙伴空间",
                "Vibex Bot 夥伴空間",
            ),
            locale.tr(
                "3D AI companions with memory, coding workers & rooms",
                "3D 专属 AI 伙伴、长期记忆、后台编排编码与群聊互联",
                "3D 專屬 AI 夥伴、長期記憶、背景編排編碼與群聊互聯",
            ),
        ),
        (
            WelcomeShowcaseTab::Mobile,
            icons::smartphone(),
            locale.tr(
                "Mobile & Phone Control",
                "移动端与跨端协同",
                "行動端與跨端協同",
            ),
            locale.tr(
                "E2EE QR pairing, live approvals & virtual phone screen",
                "扫码加密直连、随时审批操作与虚拟手机控制",
                "掃碼加密直連、隨時審批操作與虛擬手機控制",
            ),
        ),
        (
            WelcomeShowcaseTab::Tui,
            icons::route(),
            locale.tr(
                "Gateway, Plugins & TUI",
                "网关、插件与 TUI",
                "閘道、外掛與 TUI",
            ),
            locale.tr(
                "Shared Providers, MCP/Skills, Plugins & SSH/TUI",
                "共享供应商与模型网关、插件市场、SSH 与 TUI",
                "共用供應商與模型閘道、外掛市場、SSH 與 TUI",
            ),
        ),
    ];

    let two_cols = metrics.content_width >= 370.0;
    let cols = if two_cols { 2 } else { 1 };
    let mut grid = view().w_full().flex_col().gap(px(9.0));

    for chunk in pillars.chunks(cols) {
        let mut row = view().w_full().flex_row().items_stretch().gap(px(9.0));
        for (tab, icon, title, subtitle) in chunk {
            let tab = *tab;
            let active = metrics.show_showcase && snap.welcome_tab == tab;
            let b_click = bridge.clone();
            let b_enter = bridge.clone();
            let b_leave = bridge.clone();

            let card_bg = if active {
                mix_hsla(
                    theme.card_surface,
                    accent,
                    if theme.dark { 0.14 } else { 0.085 },
                )
            } else {
                theme.card_surface
            };
            let card_hover = if active { card_bg } else { theme.card_hover_bg };
            let card_border = if active {
                with_alpha(accent, if theme.dark { 0.48 } else { 0.36 })
            } else {
                theme.card_border
            };
            let icon_bg = if active {
                theme.status_pill_bg(accent)
            } else {
                theme.tile_surface
            };
            let icon_fg = if active { accent } else { theme.fg_secondary };

            let leading_visual: AnyElement = if tab == WelcomeShowcaseTab::BotSpace {
                let bot = demo_bot_avatar("preset-orb", Some(BotAvatarColor::Coral));
                view()
                    .size(px(28.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .child(bot_avatar_live_passive(
                        "onboarding-welcome-pillar-bot",
                        &bot,
                        BotExpressionState::Idle,
                        28.0,
                        theme.dark,
                        false,
                        avatar_clock,
                    ))
                    .into_element()
            } else {
                view()
                    .size(px(26.0))
                    .rounded(px(7.5))
                    .flex_shrink_0()
                    .bg(icon_bg)
                    .border_1()
                    .border_color(if active {
                        with_alpha(accent, 0.24)
                    } else {
                        theme.tile_border
                    })
                    .items_center()
                    .justify_center()
                    .child(svg(icon.clone()).size(px(13.5)).text_color(icon_fg))
                    .into_element()
            };

            let card = button()
                .on_press(move || b_click.send(OnboardingNshCommand::SelectWelcomeTab(tab)))
                .on_mouse_enter(move |_: &MouseEvent| {
                    b_enter.send(OnboardingNshCommand::HoverWelcomeTab { tab, hovered: true });
                })
                .on_mouse_leave(move |_: &MouseEvent| {
                    b_leave.send(OnboardingNshCommand::HoverWelcomeTab {
                        tab,
                        hovered: false,
                    });
                })
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(7.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(card_bg)
                .border_1()
                .border_color(card_border)
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(card_hover))
                .active(|s| s.scale(0.985))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(leading_visual)
                        .child(
                            text(*title)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(
                    text(*subtitle)
                        .w_full()
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(theme.fg_muted),
                );

            row = row.child(card);
        }
        for _ in chunk.len()..cols {
            row = row.child(view().flex_1().min_w(px(0.0)));
        }
        grid = grid.child(row);
    }

    let mut col = view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(wordmark)
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            text(locale.tr(
                                "Welcome to Vibex",
                                "欢迎使用 Vibex",
                                "歡迎使用 Vibex",
                            ))
                            .text_size(px(25.0))
                            .line_height(px(31.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "A local-first native workbench built for multi-agent coding, autonomous Bot teams, and seamless cross-device control.",
                                "本地优先的原生 AI 编程与 Bot 协作工作台，一屏驾驭多 Agent 编程、自动化工作流与跨端协同。",
                                "本地優先的原生 AI 程式與 Bot 協作工作台，一屏駕馭多 Agent 程式、自動化工作流與跨端協同。",
                            ))
                            .w_full()
                            .text_size(px(13.0))
                            .line_height(px(19.5))
                            .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(grid);

    if !metrics.show_showcase {
        col = col.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(
                    text(locale.tr(
                        "60+ Agents supported",
                        "支持 60+ 编程 Agent",
                        "支援 60+ 程式 Agent",
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(showcases::render_agent_marquee_strip(
                    theme.canvas_bg,
                    true,
                    theme,
                )),
        );
    }

    col.into_element()
}

// ============================================================================
// Step 2: Appearance & Window
// ============================================================================

fn render_mini_mode_face(sw: &OnboardingThemeSwatch) -> View {
    let bg = sw_color(sw.background);
    let sidebar = sw_color(sw.sidebar);
    let sidebar_accent = sw_color(sw.sidebar_accent);
    let card = sw_color(sw.card);
    let primary = sw_color(sw.primary);
    let line = with_alpha(sw_color(sw.muted_fg), 0.44);
    let line_soft = with_alpha(sw_color(sw.muted_fg), 0.26);

    view()
        .size_full()
        .flex_row()
        .bg(bg)
        .overflow_hidden()
        .child(
            view()
                .w(px(30.0))
                .h_full()
                .flex_shrink_0()
                .flex_col()
                .gap(px(3.5))
                .p(px(5.0))
                .bg(sidebar)
                .child(
                    view()
                        .w_full()
                        .h(px(5.0))
                        .rounded(px(2.0))
                        .bg(sidebar_accent),
                )
                .child(view().w(pct(84.0)).h(px(2.5)).rounded_full().bg(line))
                .child(view().w(pct(66.0)).h(px(2.5)).rounded_full().bg(line_soft))
                .child(view().w(pct(76.0)).h(px(2.5)).rounded_full().bg(line_soft)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_col()
                .justify_between()
                .p(px(5.5))
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_1()
                        .rounded(px(4.0))
                        .bg(card)
                        .p(px(4.5))
                        .flex_col()
                        .gap(px(3.0))
                        .child(view().w(pct(72.0)).h(px(2.5)).rounded_full().bg(line))
                        .child(view().w(pct(50.0)).h(px(2.5)).rounded_full().bg(line_soft)),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(12.0))
                        .rounded(px(3.5))
                        .bg(card)
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(view().w(pct(52.0)).h(px(2.5)).rounded_full().bg(line_soft))
                        .child(view().w(px(12.0)).h(px(5.0)).rounded_full().bg(primary)),
                ),
        )
}

fn render_color_scheme_card(
    label: &'static str,
    mode: ModelThemeMode,
    active: bool,
    light_sw: &OnboardingThemeSwatch,
    dark_sw: &OnboardingThemeSwatch,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let accent = theme.theme_accent();
    let preview = match mode {
        ModelThemeMode::Light => render_mini_mode_face(light_sw),
        ModelThemeMode::Dark => render_mini_mode_face(dark_sw),
        ModelThemeMode::System => view()
            .size_full()
            .flex_row()
            .overflow_hidden()
            .child(
                view()
                    .w(pct(50.0))
                    .h_full()
                    .overflow_hidden()
                    .child(render_mini_mode_face(light_sw)),
            )
            .child(
                view()
                    .w(pct(50.0))
                    .h_full()
                    .overflow_hidden()
                    .child(render_mini_mode_face(dark_sw)),
            ),
    };

    let bg = if active {
        mix_hsla(
            theme.card_surface,
            accent,
            if theme.dark { 0.14 } else { 0.085 },
        )
    } else {
        theme.card_surface
    };
    let hover = if active { bg } else { theme.card_hover_bg };
    let border = if active { accent } else { theme.card_border };

    button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(6.0))
        .p(px(6.5))
        .rounded(px(11.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.98))
        .child(
            view()
                .w_full()
                .h(px(52.0))
                .rounded(px(6.5))
                .overflow_hidden()
                .border_1()
                .border_color(theme.tile_border)
                .child(preview),
        )
        .child(
            view()
                .w_full()
                .px(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(label)
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { theme.fg } else { theme.fg_secondary }),
                )
                .children(active.then(|| {
                    svg(icons::check())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(accent)
                })),
        )
        .into_element()
}

fn render_mini_surface_schematic(
    style: WorkspaceSurfaceStyle,
    frosted: bool,
    sw: &OnboardingThemeSwatch,
    theme: NshTheme,
) -> AnyElement {
    let page = sw_color(sw.background);
    let desk = if frosted {
        mix_hsla(
            sw_color(sw.sidebar),
            sw_color(sw.sidebar_primary),
            if theme.dark { 0.16 } else { 0.10 },
        )
    } else {
        sw_color(sw.sidebar)
    };
    let card = sw_color(sw.card);
    let line = with_alpha(sw_color(sw.muted_fg), 0.42);
    let line_soft = with_alpha(sw_color(sw.muted_fg), 0.24);
    let accent = sw_color(sw.sidebar_primary);
    let hairline = scale_alpha(sw_color(sw.border), 0.9);

    let side = view()
        .w(pct(30.0))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .gap(px(3.0))
        .p(px(5.0))
        .bg(if style.is_tiled() {
            desk
        } else {
            with_alpha(desk, 0.0)
        })
        .child(view().w(pct(64.0)).h(px(2.5)).rounded_full().bg(line))
        .child(
            view()
                .w(pct(84.0))
                .h(px(3.0))
                .rounded_full()
                .bg(with_alpha(accent, 0.85)),
        )
        .child(view().w(pct(56.0)).h(px(2.5)).rounded_full().bg(line_soft));

    let main_sheet = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .rounded(if style.is_floating_sheets() {
            px(5.5)
        } else {
            px(0.0)
        })
        .bg(page)
        .border_1()
        .border_color(if style.is_floating_sheets() {
            hairline
        } else {
            with_alpha(page, 0.0)
        })
        .p(px(5.0))
        .flex_col()
        .justify_between()
        .child(
            view()
                .flex_col()
                .gap(px(2.5))
                .child(view().w(pct(52.0)).h(px(2.5)).rounded_full().bg(line))
                .child(view().w(pct(76.0)).h(px(2.0)).rounded_full().bg(line_soft)),
        )
        .child(
            view()
                .w_full()
                .h(px(8.0))
                .rounded(px(3.0))
                .bg(sw_color(sw.composer_surface)),
        );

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
                    .pt(px(4.5))
                    .pr(px(4.5))
                    .pb(px(4.5))
                    .flex_row()
                    .gap(px(3.5))
                    .child(main_sheet)
                    .child(
                        view()
                            .w(pct(28.0))
                            .h_full()
                            .rounded(px(5.5))
                            .bg(card)
                            .border_1()
                            .border_color(hairline)
                            .p(px(4.0))
                            .flex_col()
                            .gap(px(2.5))
                            .child(view().w(pct(72.0)).h(px(2.5)).rounded_full().bg(line))
                            .child(view().w(pct(54.0)).h(px(2.0)).rounded_full().bg(line_soft)),
                    ),
            )
            .into_element()
    } else {
        view()
            .size_full()
            .bg(hairline)
            .flex_row()
            .gap(px(1.0))
            .child(side)
            .child(main_sheet)
            .child(
                view()
                    .w(pct(26.0))
                    .h_full()
                    .bg(card)
                    .p(px(4.0))
                    .flex_col()
                    .gap(px(2.5))
                    .child(view().w(pct(72.0)).h(px(2.5)).rounded_full().bg(line))
                    .child(view().w(pct(54.0)).h(px(2.0)).rounded_full().bg(line_soft)),
            )
            .into_element()
    }
}

fn render_mini_sidebar_schematic(
    style: SidebarLayoutStyle,
    sw: &OnboardingThemeSwatch,
) -> AnyElement {
    let desk = sw_color(sw.sidebar);
    let page = sw_color(sw.background);
    let line = with_alpha(sw_color(sw.muted_fg), 0.42);
    let line_soft = with_alpha(sw_color(sw.muted_fg), 0.24);
    let accent = sw_color(sw.sidebar_primary);
    let hairline = scale_alpha(sw_color(sw.border), 0.85);

    let main = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .pt(px(4.0))
        .pr(px(4.0))
        .pb(px(4.0))
        .child(
            view()
                .size_full()
                .rounded(px(4.5))
                .bg(page)
                .border_1()
                .border_color(hairline)
                .p(px(4.5))
                .flex_col()
                .justify_between()
                .child(view().w(pct(58.0)).h(px(2.5)).rounded_full().bg(line))
                .child(
                    view()
                        .w_full()
                        .h(px(7.0))
                        .rounded(px(2.5))
                        .bg(sw_color(sw.composer_surface)),
                ),
        );

    match style {
        SidebarLayoutStyle::Classic => view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(
                view()
                    .w(pct(42.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(4.5))
                    .flex_col()
                    .gap(px(2.5))
                    .child(view().w(pct(70.0)).h(px(2.2)).rounded_full().bg(line_soft))
                    .child(view().w(pct(60.0)).h(px(2.2)).rounded_full().bg(line_soft))
                    .child(
                        view()
                            .w(pct(86.0))
                            .h(px(3.0))
                            .mt(px(2.0))
                            .rounded_full()
                            .bg(accent),
                    )
                    .child(view().w(pct(64.0)).h(px(2.2)).rounded_full().bg(line)),
            )
            .child(main)
            .into_element(),
        SidebarLayoutStyle::ActivityRail => view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(
                view()
                    .w(px(12.0))
                    .h_full()
                    .flex_shrink_0()
                    .py(px(4.5))
                    .flex_col()
                    .items_center()
                    .gap(px(3.0))
                    .bg(mix_hsla(desk, sw_color(sw.fg), 0.05))
                    .child(view().size(px(4.5)).rounded(px(1.5)).bg(accent))
                    .child(view().size(px(4.5)).rounded(px(1.5)).bg(line))
                    .child(view().size(px(4.5)).rounded(px(1.5)).bg(line_soft)),
            )
            .child(
                view()
                    .w(pct(32.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(4.5))
                    .flex_col()
                    .gap(px(2.5))
                    .child(view().w(pct(54.0)).h(px(2.2)).rounded_full().bg(line_soft))
                    .child(view().w(pct(86.0)).h(px(3.0)).rounded_full().bg(accent))
                    .child(view().w(pct(68.0)).h(px(2.2)).rounded_full().bg(line)),
            )
            .child(main)
            .into_element(),
        SidebarLayoutStyle::CompactDock => view()
            .size_full()
            .bg(desk)
            .flex_row()
            .child(
                view()
                    .w(pct(42.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(4.5))
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        view()
                            .w_full()
                            .p(px(2.0))
                            .rounded(px(3.0))
                            .bg(mix_hsla(desk, sw_color(sw.fg), 0.07))
                            .flex_row()
                            .justify_around()
                            .child(view().size(px(4.0)).rounded(px(1.2)).bg(accent))
                            .child(view().size(px(4.0)).rounded(px(1.2)).bg(line))
                            .child(view().size(px(4.0)).rounded(px(1.2)).bg(line_soft)),
                    )
                    .child(view().w(pct(86.0)).h(px(3.0)).rounded_full().bg(accent))
                    .child(view().w(pct(68.0)).h(px(2.2)).rounded_full().bg(line))
                    .child(view().w(pct(76.0)).h(px(2.2)).rounded_full().bg(line_soft)),
            )
            .child(main)
            .into_element(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_layout_choice_card(
    title: &'static str,
    subtitle: Option<&'static str>,
    active: bool,
    preview_height: f32,
    preview: AnyElement,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let accent = theme.theme_accent();
    let bg = if active {
        mix_hsla(
            theme.card_surface,
            accent,
            if theme.dark { 0.13 } else { 0.08 },
        )
    } else {
        theme.card_surface
    };
    let hover = if active { bg } else { theme.card_hover_bg };
    let border = if active { accent } else { theme.card_border };

    let mut label_col = view().w_full().px(px(1.5)).flex_col().gap(px(2.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .child(
                text(title)
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active { theme.fg } else { theme.fg_secondary })
                    .truncate(),
            )
            .children(active.then(|| {
                svg(icons::check())
                    .size(px(11.5))
                    .flex_shrink_0()
                    .text_color(accent)
            })),
    );

    if let Some(sub) = subtitle {
        label_col = label_col.child(
            text(sub)
                .w_full()
                .text_size(px(10.5))
                .line_height(px(14.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(6.0))
        .p(px(6.5))
        .rounded(px(10.5))
        .bg(bg)
        .border_1()
        .border_color(border)
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.985))
        .child(
            view()
                .w_full()
                .h(px(preview_height))
                .rounded(px(6.0))
                .overflow_hidden()
                .border_1()
                .border_color(theme.tile_border)
                .child(preview),
        )
        .child(label_col)
        .into_element()
}

pub(crate) fn render_appearance_step(
    snap: &OnboardingNshSnapshot,
    metrics: NshStageMetrics,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

    // 1. Visual Color Scheme Cards
    let b_sys = bridge.clone();
    let b_light = bridge.clone();
    let b_dark = bridge.clone();
    let mode_cards = view()
        .w_full()
        .flex_row()
        .gap(px(9.0))
        .child(render_color_scheme_card(
            locale.tr("System", "跟随系统", "跟隨系統"),
            ModelThemeMode::System,
            snap.theme_mode == ModelThemeMode::System,
            &snap.active_light_swatch,
            &snap.active_dark_swatch,
            theme,
            move || b_sys.send(OnboardingNshCommand::SetThemeMode(ModelThemeMode::System)),
        ))
        .child(render_color_scheme_card(
            locale.tr("Light", "浅色", "淺色"),
            ModelThemeMode::Light,
            snap.theme_mode == ModelThemeMode::Light,
            &snap.active_light_swatch,
            &snap.active_dark_swatch,
            theme,
            move || b_light.send(OnboardingNshCommand::SetThemeMode(ModelThemeMode::Light)),
        ))
        .child(render_color_scheme_card(
            locale.tr("Dark", "深色", "深色"),
            ModelThemeMode::Dark,
            snap.theme_mode == ModelThemeMode::Dark,
            &snap.active_light_swatch,
            &snap.active_dark_swatch,
            theme,
            move || b_dark.send(OnboardingNshCommand::SetThemeMode(ModelThemeMode::Dark)),
        ));

    // 2. Palette Studio
    let is_dark = theme.dark;
    let palette_heading = if is_dark {
        locale.tr("Dark palette", "深色配色", "深色配色")
    } else {
        locale.tr("Light palette", "浅色配色", "淺色配色")
    };
    let opposite_picker = render_opposite_palette_picker(snap, ui, theme, bridge.clone());
    let palette_grid =
        render_palette_gallery(snap, metrics.content_width, ui, theme, bridge.clone());

    // 3. Core Workspace Layout (Visual framing + Left Nav + Right Workbench + Frosted Glass)
    let side_by_side = metrics.content_width >= 380.0;
    let sw = &snap.active_palette;

    let b_surf_sheets = bridge.clone();
    let b_surf_tiled = bridge.clone();
    let surface_cards = view()
        .w_full()
        .flex_row()
        .gap(px(8.0))
        .child(render_layout_choice_card(
            locale.tr("Floating sheets", "悬浮圆角纸张", "懸浮圓角紙張"),
            Some(locale.tr(
                "Elevated cards over continuous canvas",
                "独立圆角纸张悬浮于通透底板之上",
                "獨立圓角紙張懸浮於通透底板之上",
            )),
            snap.surface_style.is_floating_sheets(),
            44.0,
            render_mini_surface_schematic(
                WorkspaceSurfaceStyle::FloatingSheets,
                snap.sidebar_frosted_glass,
                sw,
                theme,
            ),
            theme,
            move || {
                b_surf_sheets.send(OnboardingNshCommand::SetWorkspaceSurfaceStyle(
                    WorkspaceSurfaceStyle::FloatingSheets,
                ));
            },
        ))
        .child(render_layout_choice_card(
            locale.tr("Tiled panes", "平铺分栏", "平鋪分欄"),
            Some(locale.tr(
                "Edge-to-edge full-bleed split panes",
                "贴合窗口边界并以细线紧凑分隔",
                "貼合視窗邊緣並以細線緊湊分隔",
            )),
            snap.surface_style.is_tiled(),
            44.0,
            render_mini_surface_schematic(
                WorkspaceSurfaceStyle::Tiled,
                snap.sidebar_frosted_glass,
                sw,
                theme,
            ),
            theme,
            move || {
                b_surf_tiled.send(OnboardingNshCommand::SetWorkspaceSurfaceStyle(
                    WorkspaceSurfaceStyle::Tiled,
                ));
            },
        ));

    let b_sb_classic = bridge.clone();
    let b_sb_rail = bridge.clone();
    let b_sb_dock = bridge.clone();
    let sidebar_cards = view()
        .w_full()
        .flex_row()
        .gap(px(8.0))
        .child(render_layout_choice_card(
            locale.tr("Classic list", "经典列表", "經典清單"),
            None,
            snap.sidebar_layout_style == SidebarLayoutStyle::Classic,
            38.0,
            render_mini_sidebar_schematic(SidebarLayoutStyle::Classic, sw),
            theme,
            move || {
                b_sb_classic.send(OnboardingNshCommand::SetSidebarLayoutStyle(
                    SidebarLayoutStyle::Classic,
                ));
            },
        ))
        .child(render_layout_choice_card(
            locale.tr("Side icon bar", "侧翼图标栏", "側翼圖示欄"),
            None,
            snap.sidebar_layout_style == SidebarLayoutStyle::ActivityRail,
            38.0,
            render_mini_sidebar_schematic(SidebarLayoutStyle::ActivityRail, sw),
            theme,
            move || {
                b_sb_rail.send(OnboardingNshCommand::SetSidebarLayoutStyle(
                    SidebarLayoutStyle::ActivityRail,
                ));
            },
        ))
        .child(render_layout_choice_card(
            locale.tr("Compact dock", "紧凑顶部坞", "緊湊頂部塢"),
            None,
            snap.sidebar_layout_style == SidebarLayoutStyle::CompactDock,
            38.0,
            render_mini_sidebar_schematic(SidebarLayoutStyle::CompactDock, sw),
            theme,
            move || {
                b_sb_dock.send(OnboardingNshCommand::SetSidebarLayoutStyle(
                    SidebarLayoutStyle::CompactDock,
                ));
            },
        ));

    let right_style_idx = match snap.right_workbench_style {
        RightWorkbenchStyle::ActivityRail => 0,
        RightWorkbenchStyle::UnifiedPanel => 1,
    };
    let b_rw = bridge.clone();
    let right_workbench_row = view()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(10.5))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(1.5))
                .child(
                    text(locale.tr("Right workbench", "右侧工作台", "右側工作台"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Docked right icon strip or integrated tabbed panel",
                        "固定右侧图标条，或隐藏图标条改用一体化集成面板",
                        "固定右側圖示列，或隱藏圖示列改用一體化整合面板",
                    ))
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
                ),
        )
        .child(view().flex_shrink_0().child(segmented_control(
            vec![
                SegmentItem::text(locale.tr("Icon rail", "图标栏", "圖示欄")),
                SegmentItem::text(locale.tr("Integrated", "集成面板", "整合面板")),
            ],
            right_style_idx,
            false,
            28.0,
            false,
            theme,
            move |idx| {
                let style = if idx == 0 {
                    RightWorkbenchStyle::ActivityRail
                } else {
                    RightWorkbenchStyle::UnifiedPanel
                };
                b_rw.send(OnboardingNshCommand::SetRightWorkbenchStyle(style));
            },
        )));

    let frosted = snap.sidebar_frosted_glass;
    let b_frosted = bridge.clone();
    let frosted_desc = if snap.surface_style.is_floating_sheets() {
        locale.tr(
            "Continuous translucent frosted glass across sidebar & gutters",
            "为左侧导航、标题栏与悬浮纸张底板开启连续毛玻璃质感",
            "為左側導覽、標題列與懸浮紙張底板開啟連續毛玻璃質感",
        )
    } else {
        locale.tr(
            "Translucent frosted material on the left sidebar",
            "为停靠的左侧导航栏启用半透明毛玻璃效果",
            "為停靠的左側導覽欄啟用半透明毛玻璃效果",
        )
    };
    let frosted_row = view()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(10.5))
        .bg(if frosted {
            mix_hsla(
                theme.card_surface,
                accent,
                if theme.dark { 0.10 } else { 0.06 },
            )
        } else {
            theme.card_surface
        })
        .border_1()
        .border_color(if frosted {
            with_alpha(accent, if theme.dark { 0.34 } else { 0.26 })
        } else {
            theme.card_border
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .child(
                    view()
                        .size(px(25.0))
                        .rounded(px(6.5))
                        .flex_shrink_0()
                        .bg(if frosted {
                            theme.status_pill_bg(accent)
                        } else {
                            theme.tile_surface
                        })
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::panel_left())
                                .size(px(12.5))
                                .text_color(if frosted { accent } else { theme.fg_muted }),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            text(locale.tr(
                                "Frosted glass backdrop",
                                "毛玻璃通透底板",
                                "毛玻璃通透底板",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(frosted_desc)
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(toggle_switch(frosted, false, theme, move || {
            b_frosted.send(OnboardingNshCommand::SetSidebarFrostedGlass(!frosted));
        }));

    // 4. Window Close Behavior
    let b_bg_close = bridge.clone();
    let b_quit_close = bridge;
    let bg_card = render_close_behavior_tile(
        icons::monitor(),
        snap.close_behavior == CloseBehavior::RunInBackground,
        locale.tr("Run in background", "后台常驻托盘", "背景常駐系統匣"),
        locale.tr(
            "Keep Agents, routines & mobile pairing live",
            "保持 Agent、定时任务与移动端随时在线",
            "保持 Agent、排程任務與行動端隨時在線",
        ),
        side_by_side,
        theme,
        move || {
            b_bg_close.send(OnboardingNshCommand::SetCloseBehavior(
                CloseBehavior::RunInBackground,
            ));
        },
    );
    let quit_card = render_close_behavior_tile(
        icons::power(),
        snap.close_behavior == CloseBehavior::Quit,
        locale.tr("Quit completely", "直接退出应用", "直接結束應用程式"),
        locale.tr(
            "Exit Vibex when closing the main window",
            "关闭主窗口时完全退出 Vibex",
            "關閉主視窗時完全結束 Vibex",
        ),
        side_by_side,
        theme,
        move || {
            b_quit_close.send(OnboardingNshCommand::SetCloseBehavior(CloseBehavior::Quit));
        },
    );

    let close_group: AnyElement = if side_by_side {
        view()
            .w_full()
            .flex_row()
            .items_stretch()
            .gap(px(8.0))
            .child(bg_card)
            .child(quit_card)
            .into_element()
    } else {
        view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(bg_card)
            .child(quit_card)
            .into_element()
    };

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(render_step_heading(
            locale.tr("APPEARANCE & LAYOUT", "外观与布局", "外觀與佈局"),
            locale.tr(
                "Style your theme & layout",
                "定制主题与工作区布局",
                "自訂主題與工作區佈局",
            ),
            locale.tr(
                "Pick your color mode, palette, and workspace layout. Every choice updates live.",
                "选择明暗模式、配色方案与核心布局结构，右侧工作台将实时呈现变化。",
                "選擇明暗模式、配色方案與核心佈局結構，右側工作台將即時呈現變化。",
            ),
            theme,
        ))
        .child(mode_cards)
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(palette_heading)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(opposite_picker),
                )
                .child(palette_grid),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Workspace layout", "工作区布局", "工作區佈局"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Editable anytime in Settings → Layout",
                                "后续可在 设置 → 布局 细调",
                                "後續可在 設定 → 佈局 微調",
                            ))
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(surface_cards)
                .child(sidebar_cards)
                .child(right_workbench_row)
                .child(frosted_row),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(
                    text(locale.tr("When closing the window", "关闭窗口时", "關閉視窗時"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(close_group),
        )
        .into_element()
}

fn render_opposite_palette_picker(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    const DROPDOWN_ID: &str = "onboarding-opposite-palette";
    let locale = snap.locale;
    let opposite_is_dark = !theme.dark;
    let prefix = if opposite_is_dark {
        locale.tr("Dark", "深色", "深色")
    } else {
        locale.tr("Light", "浅色", "淺色")
    };
    let current = &snap.opposite_palette;
    let trigger_ref = element_ref();

    let trigger = button()
        .element_ref(&trigger_ref)
        .on_press(move || {
            if ui.open_dropdown.get_untracked().as_deref() == Some(DROPDOWN_ID) {
                ui.open_dropdown.set(None);
            } else {
                ui.open_dropdown.set(Some(DROPDOWN_ID.to_string()));
            }
        })
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.5))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .gap(px(5.5))
        .transition_colors()
        .duration(110.0)
        .hover(move |s| s.bg(theme.card_hover_bg))
        .child(
            view()
                .w(px(14.0))
                .h(px(10.0))
                .rounded(px(3.0))
                .overflow_hidden()
                .border_1()
                .border_color(sw_color(current.border))
                .flex_row()
                .child(view().flex_1().h_full().bg(sw_color(current.background)))
                .child(
                    view()
                        .w(px(4.5))
                        .h_full()
                        .bg(sw_color(current.sidebar_primary)),
                ),
        )
        .child(
            text(format!("{prefix}: {}", current.name))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        )
        .child(
            svg(icons::chevron_down())
                .size(px(11.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );

    let options = snap.opposite_palettes.clone();
    let selected_id = current.id.clone();
    let popover_layer = dynamic(move || {
        if ui.open_dropdown.get().as_deref() != Some(DROPDOWN_ID) {
            return view().size(px(0.0)).into_element();
        }
        let enter_motion = motion().entering(popover_enter_motion_spec());
        let mut list = view().flex_col().w_full().gap(px(2.0));
        for sw in &options {
            let active = sw.id == selected_id;
            let theme_id = sw.id.clone();
            let b_pick = bridge.clone();
            let mut row = button()
                .on_press(move || {
                    ui.open_dropdown.set(None);
                    b_pick.send(OnboardingNshCommand::SetThemeVariant {
                        is_dark: opposite_is_dark,
                        theme_id: theme_id.clone(),
                    });
                })
                .w_full()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.5))
                .bg(if active {
                    theme.surface_active
                } else {
                    with_alpha(theme.canvas_bg, 0.0)
                })
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .transition_colors()
                .duration(100.0)
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    view()
                        .w(px(16.0))
                        .h(px(11.0))
                        .rounded(px(3.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(sw_color(sw.border))
                        .flex_row()
                        .child(view().w(px(5.0)).h_full().bg(sw_color(sw.background)))
                        .child(view().flex_1().h_full().bg(sw_color(sw.card)))
                        .child(view().w(px(4.0)).h_full().bg(sw_color(sw.sidebar_primary))),
                )
                .child(
                    text(sw.name.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(theme.fg)
                        .truncate(),
                );
            if active {
                row = row.child(
                    svg(icons::check())
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(theme.theme_accent()),
                );
            }
            list = list.child(row);
        }

        let panel = view()
            .w(px(208.0))
            .rounded(px(11.0))
            .bg(theme.shell_bg())
            .border_1()
            .border_color(theme.card_border)
            .shadow_lg()
            .p(px(5.0))
            .bind_motion(&enter_motion)
            .on_press(|_: &PressEvent| {})
            .child(scroll().w_full().max_h(px(240.0)).child(list));

        overlay()
            .anchor(&trigger_ref)
            .placement(Placement::Bottom)
            .align(Align::End)
            .offset(px(5.0))
            .margin(px(12.0))
            .on_press_outside(move |_: &Point<Points>| ui.open_dropdown.set(None))
            .on_cancel(move || ui.open_dropdown.set(None))
            .child(panel)
            .into_element()
    });

    view()
        .flex_shrink_0()
        .child(trigger)
        .child(popover_layer)
        .into_element()
}

fn render_palette_gallery(
    snap: &OnboardingNshSnapshot,
    content_width: f32,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let is_dark = theme.dark;
    let accent = theme.theme_accent();
    let cols: usize = if content_width >= 400.0 { 3 } else { 2 };
    let collapsed_limit = cols * PALETTE_COLLAPSED_ROWS;
    let all = snap.active_palettes.clone();
    let selected_id = snap.active_palette.id.clone();

    dynamic(move || {
        let expanded = ui.show_all_palettes.get();
        let query = if expanded {
            ui.palette_search.get().trim().to_lowercase()
        } else {
            String::new()
        };

        let filtered: Vec<&OnboardingThemeSwatch> = if expanded {
            all.iter()
                .filter(|sw| {
                    query.is_empty()
                        || sw.name.to_lowercase().contains(&query)
                        || sw.id.to_lowercase().contains(&query)
                })
                .collect()
        } else if all.len() <= collapsed_limit {
            all.iter().collect()
        } else {
            match all.iter().position(|sw| sw.id == selected_id) {
                Some(pos) if pos >= collapsed_limit => {
                    let mut v: Vec<&OnboardingThemeSwatch> =
                        all[..collapsed_limit.saturating_sub(1)].iter().collect();
                    v.push(&all[pos]);
                    v
                }
                _ => all[..collapsed_limit].iter().collect(),
            }
        };

        let has_more = all.len() > collapsed_limit;
        let hidden_count = all.len().saturating_sub(collapsed_limit);

        let mut container = view().w_full().flex_col().gap(px(7.0));
        if expanded && all.len() > 8 {
            container = container.child(search_bar(
                ui.palette_search,
                locale.tr("Filter themes", "搜索配色方案", "搜尋配色方案"),
                false,
                30.0,
                theme,
                |_| {},
            ));
        }

        for chunk in filtered.chunks(cols) {
            let mut row = view().w_full().flex_row().items_stretch().gap(px(7.0));
            for sw in chunk {
                let selected = sw.id == selected_id;
                let theme_id = sw.id.clone();
                let b_pick = bridge.clone();
                let tile_bg = if selected {
                    mix_hsla(
                        theme.card_surface,
                        accent,
                        if theme.dark { 0.16 } else { 0.09 },
                    )
                } else {
                    theme.card_surface
                };
                let tile_hover = if selected {
                    tile_bg
                } else {
                    theme.card_hover_bg
                };

                let mut tile = button()
                    .on_press(move || {
                        b_pick.send(OnboardingNshCommand::SetThemeVariant {
                            is_dark,
                            theme_id: theme_id.clone(),
                        });
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .px(px(9.0))
                    .py(px(7.5))
                    .rounded(px(9.0))
                    .bg(tile_bg)
                    .border_1()
                    .border_color(if selected { accent } else { theme.card_border })
                    .transition_all()
                    .duration(120.0)
                    .ease_out()
                    .hover(move |s| s.bg(tile_hover))
                    .active(|s| s.scale(0.98))
                    .child(
                        view()
                            .w(px(20.0))
                            .h(px(13.0))
                            .flex_shrink_0()
                            .rounded(px(3.5))
                            .overflow_hidden()
                            .border_1()
                            .border_color(sw_color(sw.border))
                            .flex_row()
                            .child(view().w(px(6.0)).h_full().bg(sw_color(sw.background)))
                            .child(view().flex_1().h_full().bg(sw_color(sw.card)))
                            .child(view().w(px(4.5)).h_full().bg(sw_color(sw.sidebar_primary))),
                    )
                    .child(
                        text(sw.name.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if selected {
                                theme.fg
                            } else {
                                theme.fg_secondary
                            })
                            .truncate(),
                    );
                if selected {
                    tile = tile.child(
                        svg(icons::check())
                            .size(px(11.0))
                            .flex_shrink_0()
                            .text_color(accent),
                    );
                }
                row = row.child(tile);
            }
            for _ in chunk.len()..cols {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            container = container.child(row);
        }

        if has_more {
            let toggle_label = if expanded {
                locale
                    .tr("Show fewer palettes", "收起更多配色", "收合更多配色")
                    .to_string()
            } else {
                locale.tr_fmt(
                    "Show {count} more palettes",
                    "展开其余 {count} 套配色",
                    "展開其餘 {count} 套配色",
                    &[("count", hidden_count.to_string())],
                )
            };
            container =
                container.child(view().w_full().flex_row().justify_center().child(ghost_btn(
                    toggle_label,
                    Some(if expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    }),
                    false,
                    false,
                    26.0,
                    theme,
                    move || {
                        let next = !ui.show_all_palettes.get_untracked();
                        ui.show_all_palettes.set(next);
                        if !next {
                            ui.palette_search.set(String::new());
                        }
                    },
                )));
        }

        container.into_element()
    })
    .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_close_behavior_tile(
    icon: ImageSrc,
    selected: bool,
    title: &'static str,
    description: &'static str,
    flex_fill: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let accent = theme.theme_accent();
    let bg = if selected {
        mix_hsla(
            theme.card_surface,
            accent,
            if theme.dark { 0.13 } else { 0.08 },
        )
    } else {
        theme.card_surface
    };
    let hover = if selected { bg } else { theme.card_hover_bg };

    let mut card = button()
        .on_press(on_press)
        .flex_col()
        .gap(px(5.0))
        .p(px(11.0))
        .rounded(px(11.0))
        .bg(bg)
        .border_1()
        .border_color(if selected { accent } else { theme.card_border })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.985))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(7.5))
                        .child(
                            view()
                                .size(px(23.0))
                                .rounded(px(6.5))
                                .flex_shrink_0()
                                .bg(if selected {
                                    theme.status_pill_bg(accent)
                                } else {
                                    theme.tile_surface
                                })
                                .items_center()
                                .justify_center()
                                .child(svg(icon).size(px(12.5)).text_color(if selected {
                                    accent
                                } else {
                                    theme.fg_muted
                                })),
                        )
                        .child(
                            text(title)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .children(selected.then(|| {
                    svg(icons::check())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(accent)
                })),
        )
        .child(
            text(description)
                .w_full()
                .text_size(px(11.0))
                .line_height(px(15.5))
                .text_color(theme.fg_muted),
        );

    if flex_fill {
        card = card.flex_1().min_w(px(0.0));
    } else {
        card = card.w_full();
    }

    card.into_element()
}

// ============================================================================
// Step 3: Coding Agents
// ============================================================================

pub(crate) fn render_agents_step(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

    let status_chip: AnyElement = if snap.ready_agent_count > 0 {
        let label = locale.tr_fmt(
            "{count} ready",
            "{count} 个已就绪",
            "{count} 個已就緒",
            &[("count", snap.ready_agent_count.to_string())],
        );
        status_pill(label, theme.success, true, theme).into_element()
    } else {
        muted_pill(
            locale.tr("Optional setup", "可稍后配置", "可稍後設定"),
            false,
            theme,
        )
        .into_element()
    };

    let proxy_state = snap.network_proxy.clone();
    let custom_proxy = proxy_state.mode == NetworkProxyMode::Custom;
    let proxy_label = if custom_proxy {
        locale.tr("Proxy (Custom)", "代理（自定义）", "代理（自訂）")
    } else {
        locale.tr("Proxy", "代理", "代理")
    };

    let refreshing = snap.refreshing_agents;
    let b_refresh = bridge.clone();
    let mut refresh_glyph = svg(icons::refresh())
        .size(px(12.5))
        .flex_shrink_0()
        .text_color(theme.fg_secondary);
    if refreshing && !reduce_motion() {
        refresh_glyph =
            refresh_glyph.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1000.0));
    }

    let refresh_btn = button()
        .disabled(refreshing)
        .on_press(move || b_refresh.send(OnboardingNshCommand::RefreshAgents))
        .h(px(26.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .opacity(if refreshing { 0.55 } else { 1.0 })
        .transition_colors()
        .duration(110.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .child(refresh_glyph)
        .child(
            text(if refreshing {
                locale.tr("Checking", "检测中", "偵測中")
            } else {
                locale.tr("Refresh", "刷新", "重新整理")
            })
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_secondary),
        );

    let toolbar = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(status_chip)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(ghost_btn(
                    proxy_label,
                    Some(icons::plug()),
                    custom_proxy,
                    false,
                    26.0,
                    theme,
                    move || ui.open_proxy_modal(&proxy_state),
                ))
                .child(refresh_btn),
        );

    let agents = snap.agents.clone();
    let agents_list = dynamic(move || {
        if agents.is_empty() {
            let mut spin = svg(icons::refresh())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(accent);
            if !reduce_motion() {
                spin = spin.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1100.0));
            }
            return view()
                .w_full()
                .py(px(26.0))
                .px(px(16.0))
                .rounded(px(12.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(9.0))
                .child(spin)
                .child(
                    text(locale.tr(
                        "Detecting installed Agents",
                        "正在检测本机已安装的 Agent",
                        "正在偵測本機已安裝的 Agent",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        }

        let show_all = ui.show_all_agents.get();
        let query = if show_all {
            ui.agent_search.get().trim().to_lowercase()
        } else {
            String::new()
        };

        let secondary_count = agents.iter().filter(|a| !a.is_primary).count();
        let visible: Vec<&OnboardingAgentRowSnapshot> = agents
            .iter()
            .filter(|a| {
                if !show_all {
                    a.is_primary
                } else if query.is_empty() {
                    true
                } else {
                    a.label.to_lowercase().contains(&query) || a.id.to_lowercase().contains(&query)
                }
            })
            .collect();

        let mut list = view().w_full().flex_col().gap(px(8.0));

        if show_all && secondary_count > 3 {
            list = list.child(search_bar(
                ui.agent_search,
                locale.tr(
                    "Search 60+ Agents (Gemini, Cursor, OpenCode)",
                    "搜索 60+ Agent（如 Gemini、Cursor、OpenCode）",
                    "搜尋 60+ Agent（如 Gemini、Cursor、OpenCode）",
                ),
                false,
                32.0,
                theme,
                |_| {},
            ));
        }

        if visible.is_empty() {
            list = list.child(
                view()
                    .w_full()
                    .py(px(20.0))
                    .rounded(px(11.0))
                    .bg(theme.card_surface)
                    .items_center()
                    .justify_center()
                    .child(
                        text(locale.tr(
                            "No matching Agents found",
                            "未找到匹配的 Agent",
                            "找不到相符的 Agent",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            );
        } else {
            for agent in visible {
                list = list.child(render_agent_card(agent, locale, theme, bridge.clone()));
            }
        }

        if secondary_count > 0 {
            let toggle_label = if show_all {
                locale.tr("Show fewer", "收起更多", "收合更多").to_string()
            } else {
                locale.tr_fmt(
                    "Show {count} more Agents",
                    "展开更多 Agent（{count}）",
                    "展開更多 Agent（{count}）",
                    &[("count", secondary_count.to_string())],
                )
            };
            list = list.child(view().w_full().flex_row().justify_center().child(ghost_btn(
                toggle_label,
                Some(if show_all {
                    icons::chevron_up()
                } else {
                    icons::chevron_down()
                }),
                false,
                false,
                28.0,
                theme,
                move || {
                    let next = !ui.show_all_agents.get_untracked();
                    ui.show_all_agents.set(next);
                    if !next {
                        ui.agent_search.set(String::new());
                    }
                },
            )));
        }

        list.into_element()
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(render_step_heading(
            locale.tr("CODING AGENTS", "编程 AGENT", "程式 AGENT"),
            locale.tr("Connect your Agents", "连接你的编程 Agent", "連線你的程式 Agent"),
            locale.tr(
                "Vibex detects local CLIs automatically. Install or sign in now, or skip and configure later in Config Center.",
                "Vibex 会自动检测本机已安装的 CLI。可一键安装或配置，也可以跳过并在配置中心随时添加。",
                "Vibex 會自動偵測本機已安裝的 CLI。可一鍵安裝或設定，也可以略過並在設定中心隨時新增。",
            ),
            theme,
        ))
        .child(toolbar)
        .child(agents_list)
        .into_element()
}

fn render_agent_card(
    agent: &OnboardingAgentRowSnapshot,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let accent = theme.theme_accent();
    let is_installing = agent.status == OnboardingAgentStatus::Installing;
    let is_failed = agent.error.is_some() || agent.status == OnboardingAgentStatus::Failed;

    let subtitle = if let Some(err) = agent.error.as_deref() {
        err.to_string()
    } else if is_installing {
        agent.progress_stage.clone().unwrap_or_else(|| {
            locale
                .tr(
                    "Installing managed runtime",
                    "正在安装托管运行时",
                    "正在安裝託管執行環境",
                )
                .to_string()
        })
    } else if let Some(version) = agent.installed_version.as_deref() {
        if agent.status == OnboardingAgentStatus::Ready {
            format!("v{}", version.trim_start_matches('v'))
        } else {
            format!(
                "v{} · {}",
                version.trim_start_matches('v'),
                locale.tr("Sign in to use", "需登录或配置", "需登入或設定")
            )
        }
    } else {
        match agent.status {
            OnboardingAgentStatus::Ready => {
                locale.tr("Ready to use", "已就绪", "已就緒").to_string()
            }
            OnboardingAgentStatus::Installed => locale
                .tr(
                    "Installed · Needs sign-in",
                    "已安装 · 待配置",
                    "已安裝 · 待設定",
                )
                .to_string(),
            OnboardingAgentStatus::Installable => locale
                .tr(
                    "One-click managed install",
                    "支持一键托管安装",
                    "支援一鍵託管安裝",
                )
                .to_string(),
            OnboardingAgentStatus::Failed => locale
                .tr(
                    "Install failed · Retry",
                    "安装失败 · 可重试",
                    "安裝失敗 · 可重試",
                )
                .to_string(),
            OnboardingAgentStatus::ExternalMissing => locale
                .tr("Not installed locally", "尚未安装", "尚未安裝")
                .to_string(),
            OnboardingAgentStatus::Installing => {
                locale.tr("Installing", "安装中", "安裝中").to_string()
            }
        }
    };

    let trailing: AnyElement = match agent.status {
        OnboardingAgentStatus::Ready => status_pill(
            locale.tr("Ready", "就绪", "就緒"),
            theme.success,
            true,
            theme,
        )
        .into_element(),
        OnboardingAgentStatus::Installed => {
            let id = agent.id.clone();
            outline_action_btn(
                locale.tr("Configure", "去配置", "去設定"),
                None,
                false,
                27.0,
                theme,
                move || bridge.send(OnboardingNshCommand::ConfigureAgent(id.clone())),
            )
        }
        OnboardingAgentStatus::Installing => {
            let pct_label = agent
                .progress_percent
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| locale.tr("Installing", "安装中", "安裝中").to_string());
            let mut spin = svg(icons::refresh())
                .size(px(11.5))
                .flex_shrink_0()
                .text_color(accent);
            if !reduce_motion() {
                spin = spin.animation(KeyframeAnimation::new(Keyframes::Spin).duration(950.0));
            }
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(9.0))
                .py(px(3.5))
                .rounded_full()
                .bg(theme.status_pill_bg(accent))
                .child(spin)
                .child(
                    text(pct_label)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(accent),
                )
                .into_element()
        }
        OnboardingAgentStatus::Installable | OnboardingAgentStatus::Failed => {
            if agent.can_local_install {
                let id = agent.id.clone();
                let label = if agent.status == OnboardingAgentStatus::Failed {
                    locale.tr("Retry", "重试", "重試")
                } else {
                    locale.tr("Install", "安装", "安裝")
                };
                outline_action_btn(
                    label,
                    Some(icons::download()),
                    false,
                    27.0,
                    theme,
                    move || {
                        bridge.send(OnboardingNshCommand::InstallManagedAgent(id.clone()));
                    },
                )
            } else {
                render_agent_guide_action(agent, locale, theme, bridge)
            }
        }
        OnboardingAgentStatus::ExternalMissing => {
            render_agent_guide_action(agent, locale, theme, bridge)
        }
    };

    let card_border = match agent.status {
        OnboardingAgentStatus::Ready => {
            with_alpha(theme.success, if theme.dark { 0.34 } else { 0.40 })
        }
        OnboardingAgentStatus::Installing => {
            with_alpha(accent, if theme.dark { 0.38 } else { 0.32 })
        }
        OnboardingAgentStatus::Failed => with_alpha(theme.danger, 0.45),
        _ => theme.card_border,
    };

    let top_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(
            view()
                .size(px(34.0))
                .rounded(px(9.0))
                .flex_shrink_0()
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .items_center()
                .justify_center()
                .child(icons::agent_brand_logo(
                    &agent.id,
                    false,
                    18.0,
                    theme.fg,
                    theme.fg_muted,
                )),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(agent.label.clone())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .text_size(px(11.5))
                        .text_color(if is_failed {
                            theme.danger
                        } else {
                            theme.fg_muted
                        })
                        .truncate(),
                ),
        )
        .child(trailing);

    let mut card = view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(card_border)
        .transition_colors()
        .duration(130.0)
        .hover(move |s| s.bg(theme.card_hover_bg))
        .child(top_row);

    if is_installing {
        let track_bg = theme.segmented_track(true);
        let fill: AnyElement = if let Some(percent) = agent.progress_percent {
            let clamped = percent.min(100) as f32;
            view()
                .h_full()
                .w(pct(clamped.max(4.0)))
                .rounded_full()
                .bg(accent)
                .into_element()
        } else {
            let mut sweep = view().w(px(96.0)).h_full().rounded_full().bg(accent);
            if !reduce_motion() {
                let sweep_motion = motion().entering(
                    MotionSpec::new(
                        KeyframeTiming::new(1250.0)
                            .easing(Easing::Bezier(0.4, 0.0, 0.2, 1.0))
                            .infinite()
                            .direction(PlaybackDirection::Normal),
                    )
                    .values(MotionChannel::TranslateX, [-96.0, 420.0]),
                );
                sweep = sweep.bind_motion(&sweep_motion);
            }
            sweep.into_element()
        };

        card = card.child(
            view()
                .w_full()
                .h(px(4.0))
                .rounded_full()
                .overflow_hidden()
                .bg(track_bg)
                .child(fill),
        );
    }

    card.into_element()
}

fn render_agent_guide_action(
    agent: &OnboardingAgentRowSnapshot,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    if let Some(url) = agent.install_url.clone() {
        ghost_btn(
            locale.tr("Guide", "指南", "指南"),
            Some(icons::external_link()),
            false,
            false,
            26.0,
            theme,
            move || bridge.send(OnboardingNshCommand::OpenExternalUrl(url.clone())),
        )
    } else {
        text(locale.tr("Not found", "未检测到", "未偵測到"))
            .text_size(px(11.5))
            .text_color(theme.fg_muted)
            .into_element()
    }
}

// ============================================================================
// Step 4: Capabilities & Superpowers (NEW!)
// ============================================================================

pub(crate) fn render_capabilities_step(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

    let bot_enabled = snap.bot_space_enabled;
    let computer_enabled = snap.computer_use_enabled;
    let speech_enabled = snap.speech_enabled;
    let worktree_enabled = snap.worktree_default_enabled;

    let cards_block = dynamic(move || {
        let selected = ui.selected_capability.get();
        let b1 = bridge.clone();
        let b2 = bridge.clone();
        let b3 = bridge.clone();
        let b4 = bridge.clone();

        let bot_hero = demo_bot_avatar("preset-kitty", Some(BotAvatarColor::Amber));
        let bot_leading = view()
            .size(px(36.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(bot_avatar_live_passive(
                "onboarding-cap-bot-card",
                &bot_hero,
                BotExpressionState::Working,
                34.0,
                theme.dark,
                false,
                avatar_clock,
            ))
            .into_element();

        view()
            .w_full()
            .flex_col()
            .gap(px(9.0))
            .child(render_capability_card(
                OnboardingCapabilityId::BotSpace,
                selected == OnboardingCapabilityId::BotSpace,
                Some(bot_leading),
                icons::bot(),
                locale.tr("Vibex Bot Space", "Vibex Bot 空间", "Vibex Bot 空間"),
                locale.tr("Signature", "旗舰特性", "旗艦特性"),
                theme.info,
                locale.tr(
                    "Adopt expressive 3D AI companions with persistent memory—chat naturally to delegate coding workers, group rooms, routines & Live Stage.",
                    "领养具备立体 3D 形象与长期记忆的专属 AI 伙伴，自然对话即可委派后台编码、多 Bot 群聊、定时例程与实时舞台。",
                    "領養具備立體 3D 形象與長期記憶的專屬 AI 夥伴，自然對話即可委派背景編碼、多 Bot 群聊、定時排程與即時舞台。",
                ),
                bot_enabled,
                ui,
                theme,
                move || b1.send(OnboardingNshCommand::SetBotSpaceEnabled(!bot_enabled)),
            ))
            .child(render_capability_card(
                OnboardingCapabilityId::ComputerUse,
                selected == OnboardingCapabilityId::ComputerUse,
                None,
                icons::monitor(),
                locale.tr(
                    "Computer Use & Browser",
                    "电脑操控与内置浏览器",
                    "電腦操控與內建瀏覽器",
                ),
                locale.tr("Approval gated", "审批护航", "審批護航"),
                theme.warning,
                locale.tr(
                    "Built-in CDP Browser is always ready; enable Computer Use for approval-gated desktop control.",
                    "内置 CDP 浏览器开箱即用；开启后可授权 Agent 在人工审批护航下操作桌面应用。",
                    "內建 CDP 瀏覽器開箱即用；開啟後可授權 Agent 在人工審批護航下操作桌面應用。",
                ),
                computer_enabled,
                ui,
                theme,
                move || b2.send(OnboardingNshCommand::SetComputerUseEnabled(!computer_enabled)),
            ))
            .child(render_capability_card(
                OnboardingCapabilityId::VoiceInput,
                selected == OnboardingCapabilityId::VoiceInput,
                None,
                icons::mic(),
                locale.tr("Voice Input", "语音输入", "語音輸入"),
                locale.tr("Local / Cloud", "本地 / 云端", "本機 / 雲端"),
                theme.chart_color(1),
                locale.tr(
                    "Dictate prompts right in the composer with offline Whisper models or cloud STT providers.",
                    "在输入框一键语音输入，支持离线本地语音模型或云端语音转写服务。",
                    "在輸入框一鍵語音輸入，支援離線本機語音模型或雲端語音轉寫服務。",
                ),
                speech_enabled,
                ui,
                theme,
                move || b3.send(OnboardingNshCommand::SetSpeechEnabled(!speech_enabled)),
            ))
            .child(render_capability_card(
                OnboardingCapabilityId::Worktrees,
                selected == OnboardingCapabilityId::Worktrees,
                None,
                icons::git_branch(),
                locale.tr(
                    "Parallel Git Worktrees",
                    "默认并行 Worktree 隔离",
                    "預設並行 Worktree 隔離",
                ),
                locale.tr("Git isolation", "分支隔离", "分支隔離"),
                theme.success,
                locale.tr(
                    "Launch new coding sessions in isolated Git worktrees so parallel Agents never collide.",
                    "新建编程会话默认使用独立 Git Worktree，多 Agent 同时改代码互不冲突。",
                    "新增程式工作階段預設使用獨立 Git Worktree，多 Agent 同時改碼互不衝突。",
                ),
                worktree_enabled,
                ui,
                theme,
                move || b4.send(OnboardingNshCommand::SetWorktreeDefault(!worktree_enabled)),
            ))
            .into_element()
    });

    let ecosystem_note = view()
        .w_full()
        .px(px(12.0))
        .py(px(9.5))
        .rounded(px(10.0))
        .bg(theme.status_pill_bg(accent))
        .border_1()
        .border_color(with_alpha(accent, if theme.dark { 0.24 } else { 0.18 }))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icons::sparkles())
                .size(px(13.5))
                .flex_shrink_0()
                .text_color(accent),
        )
        .child(
            text(locale.tr(
                "Embedded Browser, Repo Hub (PR/CI), MCP, Skills & Plugin Marketplace are built-in and ready out of the box.",
                "内置浏览器、仓库中心 (PR/CI)、MCP、Skills 与插件市场已默认内置，进入工作台即可使用。",
                "內建瀏覽器、倉庫中心 (PR/CI)、MCP、Skills 與外掛市場已預設內建，進入工作台即可使用。",
            ))
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(11.0))
            .line_height(px(16.0))
            .text_color(theme.fg_secondary),
        );

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(render_step_heading(
            locale.tr("CAPABILITIES", "核心能力", "核心能力"),
            locale.tr(
                "Tailor your workbench",
                "按需开启进阶能力",
                "按需開啟進階能力",
            ),
            locale.tr(
                "Vibex goes far beyond chat. Click any card to preview it live and toggle what you want ready on day one.",
                "Vibex 不止于对话。点击卡片实时预览，自由开关想要首日就绪的进阶能力。",
                "Vibex 不止於對話。點擊卡片即時預覽，自由開關想要首日就緒的進階能力。",
            ),
            theme,
        ))
        .child(cards_block)
        .child(ecosystem_note)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_capability_card(
    id: OnboardingCapabilityId,
    selected: bool,
    custom_leading: Option<AnyElement>,
    icon: ImageSrc,
    title: &'static str,
    badge: &'static str,
    badge_color: Hsla,
    description: &'static str,
    enabled: bool,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
    let accent = theme.theme_accent();
    let card_bg = if selected {
        mix_hsla(
            theme.card_surface,
            accent,
            if theme.dark { 0.12 } else { 0.07 },
        )
    } else {
        theme.card_surface
    };
    let card_hover = if selected {
        card_bg
    } else {
        theme.card_hover_bg
    };
    let border = if selected {
        with_alpha(accent, if theme.dark { 0.40 } else { 0.30 })
    } else {
        theme.card_border
    };

    let leading = custom_leading.unwrap_or_else(|| {
        view()
            .size(px(34.0))
            .rounded(px(9.0))
            .flex_shrink_0()
            .bg(if enabled || selected {
                theme.status_pill_bg(badge_color)
            } else {
                theme.tile_surface
            })
            .border_1()
            .border_color(if enabled || selected {
                with_alpha(badge_color, 0.24)
            } else {
                theme.tile_border
            })
            .items_center()
            .justify_center()
            .child(svg(icon).size(px(16.0)).text_color(if enabled || selected {
                badge_color
            } else {
                theme.fg_muted
            }))
            .into_element()
    });

    view()
        .w_full()
        .px(px(12.0))
        .py(px(10.5))
        .rounded(px(12.0))
        .bg(card_bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(card_hover))
        .on_press(move |_: &PressEvent| ui.selected_capability.set(id))
        .on_mouse_enter(move |_: &MouseEvent| ui.selected_capability.set(id))
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(leading)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            text(title)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .px(px(6.5))
                                .py(px(1.5))
                                .rounded_full()
                                .bg(theme.status_pill_bg(badge_color))
                                .child(
                                    text(badge)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(badge_color),
                                ),
                        ),
                )
                .child(
                    text(description)
                        .w_full()
                        .text_size(px(11.0))
                        .line_height(px(15.5))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .on_press(|_: &PressEvent| {})
                .child(toggle_switch(enabled, false, theme, on_toggle)),
        )
        .into_element()
}

// ============================================================================
// Step 5: Launchpad (Workspace, History, Starting Surface, Mobile Pairing)
// ============================================================================

pub(crate) fn render_launchpad_step(
    snap: &OnboardingNshSnapshot,
    metrics: NshStageMetrics,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

    // 1. Project folder card
    let has_path = snap.selected_workspace_path.is_some();
    let folder_title = snap.selected_workspace_name.clone().unwrap_or_else(|| {
        locale
            .tr(
                "Project folder (optional)",
                "项目目录（可选）",
                "專案目錄（可選）",
            )
            .to_string()
    });
    let folder_sub = snap.selected_workspace_path.clone().unwrap_or_else(|| {
        locale
            .tr(
                "Skip to start directly with a clean workbench",
                "留空将直接进入空白工作台",
                "留空將直接進入空白工作台",
            )
            .to_string()
    });

    let b_clear = bridge.clone();
    let b_pick = bridge.clone();
    let mut folder_actions = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0));
    if has_path {
        folder_actions = folder_actions.child(icon_btn(
            icons::x_mark(),
            26.0,
            13.0,
            theme.fg_muted,
            false,
            theme,
            move || b_clear.send(OnboardingNshCommand::ClearWorkspaceFolder),
        ));
    }
    folder_actions = folder_actions.child(outline_action_btn(
        if has_path {
            locale.tr("Change", "更换", "更換")
        } else {
            locale.tr("Choose", "选择", "選擇")
        },
        None,
        false,
        28.0,
        theme,
        move || b_pick.send(OnboardingNshCommand::ChooseWorkspaceFolder),
    ));

    let folder_card = view()
        .w_full()
        .p(px(13.0))
        .rounded(px(12.0))
        .bg(if has_path {
            mix_hsla(
                theme.card_surface,
                accent,
                if theme.dark { 0.13 } else { 0.075 },
            )
        } else {
            theme.card_surface
        })
        .border_1()
        .border_color(if has_path {
            with_alpha(accent, if theme.dark { 0.48 } else { 0.38 })
        } else {
            theme.card_border
        })
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(
            view()
                .size(px(36.0))
                .rounded(px(9.0))
                .flex_shrink_0()
                .bg(if has_path {
                    theme.status_pill_bg(accent)
                } else {
                    theme.tile_surface
                })
                .border_1()
                .border_color(if has_path {
                    with_alpha(accent, 0.30)
                } else {
                    theme.tile_border
                })
                .items_center()
                .justify_center()
                .child(svg(icons::folder()).size(px(16.5)).text_color(if has_path {
                    accent
                } else {
                    theme.fg_secondary
                })),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(folder_title)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(folder_sub)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .child(folder_actions);

    // 2. Local CLI history import card (optional)
    let history_card = render_history_card(&snap.history, locale, theme, bridge.clone());

    // 3. Starting destination selector
    let b_target = bridge.clone();
    let launch_target_card = view()
        .w_full()
        .p(px(13.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_col()
        .gap(px(9.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Starting surface", "启程入口", "啟程入口"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Where to land right after setup",
                        "完成引导后立即进入的界面",
                        "完成引導後立即進入的介面",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(segmented_control(
            vec![
                SegmentItem::with_icon(
                    OnboardingLaunchTarget::Workbench.label(locale),
                    icons::monitor(),
                ),
                SegmentItem::with_icon(
                    OnboardingLaunchTarget::BotSpace.label(locale),
                    icons::bot(),
                ),
                SegmentItem::with_icon(
                    OnboardingLaunchTarget::ConfigCenter.label(locale),
                    icons::codicon_extensions(),
                ),
            ],
            snap.launch_target.index(),
            true,
            32.0,
            false,
            theme,
            move |idx| {
                b_target.send(OnboardingNshCommand::SetLaunchTarget(
                    OnboardingLaunchTarget::from_index(idx),
                ));
            },
        ));

    // 4. Mobile pairing toggle card
    let pairing = snap.open_pairing_after_finish;
    let b_pair = bridge.clone();
    let pairing_card = view()
        .w_full()
        .p(px(13.0))
        .rounded(px(12.0))
        .bg(if pairing {
            mix_hsla(
                theme.card_surface,
                accent,
                if theme.dark { 0.13 } else { 0.075 },
            )
        } else {
            theme.card_surface
        })
        .border_1()
        .border_color(if pairing {
            with_alpha(accent, if theme.dark { 0.48 } else { 0.38 })
        } else {
            theme.card_border
        })
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(
            view()
                .size(px(36.0))
                .rounded(px(9.0))
                .flex_shrink_0()
                .bg(if pairing {
                    theme.status_pill_bg(accent)
                } else {
                    theme.tile_surface
                })
                .border_1()
                .border_color(if pairing {
                    with_alpha(accent, 0.30)
                } else {
                    theme.tile_border
                })
                .items_center()
                .justify_center()
                .child(
                    svg(icons::smartphone())
                        .size(px(16.5))
                        .text_color(if pairing { accent } else { theme.fg_secondary }),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(locale.tr(
                        "Pair Vibex Mobile after setup",
                        "完成后配对 Vibex 移动端",
                        "完成後配對 Vibex 行動端",
                    ))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Open E2E QR pairing right after entering the workbench",
                        "进入工作台后自动打开端到端加密二维码配对",
                        "進入工作台後自動開啟端對端加密 QR 配對",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(toggle_switch(pairing, false, theme, move || {
            b_pair.send(OnboardingNshCommand::SetOpenPairingAfterFinish(!pairing));
        }));

    let mut cards = view().w_full().flex_col().gap(px(10.0)).child(folder_card);
    if let Some(hc) = history_card {
        cards = cards.child(hc);
    }
    cards = cards.child(launch_target_card).child(pairing_card);

    let mut root = view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(render_step_heading(
            locale.tr("LAUNCHPAD", "工作区与启程", "工作區與啟程"),
            locale.tr("Ready to launch", "准备就绪，立即启程", "準備就緒，立即啟程"),
            locale.tr(
                "Pick a project folder to open right away, import existing CLI sessions, or jump straight into your workspace.",
                "可选一个项目目录立即打开、导入本机历史会话，或直接进入工作台开始协作。",
                "可選一個專案目錄立即開啟、匯入本機歷史會話，或直接進入工作台開始協作。",
            ),
            theme,
        ))
        .child(cards);

    if !metrics.show_showcase {
        root = root.child(render_compact_summary_chips(snap, theme, bridge));
    }

    root.into_element()
}

fn render_history_card(
    history: &OnboardingHistorySnapshot,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> Option<AnyElement> {
    let accent = theme.theme_accent();
    match history {
        OnboardingHistorySnapshot::Hidden => None,
        OnboardingHistorySnapshot::Scanning => {
            let mut spin = svg(icons::refresh())
                .size(px(13.5))
                .flex_shrink_0()
                .text_color(accent);
            if !reduce_motion() {
                spin = spin.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1050.0));
            }
            Some(
                view()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(theme.card_surface)
                    .border_1()
                    .border_color(theme.card_border)
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .child(spin)
                    .child(
                        text(locale.tr(
                            "Scanning local CLI history",
                            "正在扫描本机 CLI 历史会话",
                            "正在掃描本機 CLI 歷史會話",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                    )
                    .into_element(),
            )
        }
        OnboardingHistorySnapshot::Ready {
            total_new, folders, ..
        } => {
            if folders.is_empty() {
                return None;
            }
            let title = locale.tr_fmt(
                "Import local history ({count} found)",
                "导入本机历史（发现 {count} 条）",
                "匯入本機歷史（發現 {count} 筆）",
                &[("count", total_new.to_string())],
            );
            let b_review = bridge.clone();
            let mut folder_list = view().w_full().flex_col().gap(px(6.0));
            for folder in folders {
                let checked = folder.selected;
                let root = folder.workspace_root.clone();
                let b_toggle = bridge.clone();
                let count_label = match locale {
                    NshLocale::ZhCn => format!("{} 条", folder.new_count),
                    NshLocale::ZhTw => format!("{} 筆", folder.new_count),
                    NshLocale::Ja => format!("{} 件", folder.new_count),
                    NshLocale::Ko => format!("{}개", folder.new_count),
                    _ => format!("{}", folder.new_count),
                };

                folder_list = folder_list.child(
                    button()
                        .on_press(move || {
                            b_toggle.send(OnboardingNshCommand::ToggleHistoryFolder(root.clone()));
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(if checked {
                            mix_hsla(
                                theme.tile_surface,
                                accent,
                                if theme.dark { 0.16 } else { 0.09 },
                            )
                        } else {
                            theme.tile_surface
                        })
                        .border_1()
                        .border_color(if checked {
                            with_alpha(accent, 0.42)
                        } else {
                            theme.tile_border
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .size(px(16.0))
                                .rounded(px(4.5))
                                .flex_shrink_0()
                                .bg(if checked {
                                    accent
                                } else {
                                    theme.segmented_track(true)
                                })
                                .items_center()
                                .justify_center()
                                .children(checked.then(|| {
                                    svg(icons::check())
                                        .size(px(10.5))
                                        .text_color(vibex_nsh_ui::contrast_fg(accent))
                                })),
                        )
                        .child(
                            text(folder.display_name.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(count_label)
                                .text_size(px(11.0))
                                .tabular_nums()
                                .text_color(theme.fg_muted),
                        ),
                );
            }

            Some(
                view()
                    .w_full()
                    .p(px(13.0))
                    .rounded(px(12.0))
                    .bg(theme.card_surface)
                    .border_1()
                    .border_color(theme.card_border)
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        svg(icons::import())
                                            .size(px(14.5))
                                            .flex_shrink_0()
                                            .text_color(accent),
                                    )
                                    .child(
                                        text(title)
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    ),
                            )
                            .child(ghost_btn(
                                locale.tr("Review all", "查看全部", "檢視全部"),
                                None,
                                false,
                                false,
                                24.0,
                                theme,
                                move || {
                                    b_review.send(OnboardingNshCommand::OpenHistoryReviewDialog)
                                },
                            )),
                    )
                    .child(folder_list)
                    .into_element(),
            )
        }
    }
}

fn render_compact_summary_chips(
    snap: &OnboardingNshSnapshot,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let b_app = bridge.clone();
    let b_agents = bridge;
    let ready_label = if snap.ready_agent_count > 0 {
        locale.tr_fmt(
            "{count} ready",
            "{count} 个已就绪",
            "{count} 個已就緒",
            &[("count", snap.ready_agent_count.to_string())],
        )
    } else {
        locale
            .tr("Configure later", "稍后配置", "稍後設定")
            .to_string()
    };

    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            button()
                .on_press(move || {
                    b_app.send(OnboardingNshCommand::SetStep(OnboardingNshStep::Appearance));
                })
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .hover(move |s| s.bg(theme.card_hover_bg))
                .child(
                    view()
                        .w(px(14.0))
                        .h(px(10.0))
                        .rounded(px(3.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(sw_color(snap.active_palette.border))
                        .flex_row()
                        .child(
                            view()
                                .flex_1()
                                .h_full()
                                .bg(sw_color(snap.active_palette.background)),
                        )
                        .child(
                            view()
                                .w(px(4.5))
                                .h_full()
                                .bg(sw_color(snap.active_palette.sidebar_primary)),
                        ),
                )
                .child(
                    text(snap.active_palette.name.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                ),
        )
        .child(
            button()
                .on_press(move || {
                    b_agents.send(OnboardingNshCommand::SetStep(OnboardingNshStep::Agents));
                })
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .hover(move |s| s.bg(theme.card_hover_bg))
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(if snap.ready_agent_count > 0 {
                            theme.success
                        } else {
                            with_alpha(theme.fg_muted, 0.45)
                        }),
                )
                .child(
                    text(ready_label)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                ),
        )
        .into_element()
}
