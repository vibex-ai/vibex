//! High-craft interactive right-hand showcase previews for each of the five
//! NSH Onboarding steps:
//! 1. Welcome — Authentic 4-surface live stage (`Workbench`, `Vibex Bot` with
//!    interactive 3D volumetric avatars, `Mobile`, `TUI`) + smooth-fade 60+
//!    Agent marquee.
//! 2. Appearance & Layout — Live-morphing Vibex Desktop studio reacting in
//!    real time to theme palette, color mode, Floating Sheets vs Tiled, left
//!    navigation architecture, right workbench style, and frosted glass.
//! 3. Agents — Readiness progress ring, 3x2 live Agent constellation, runtime
//!    & proxy summary, and Shared Providers -> Model Gateway architecture.
//! 4. Capabilities — Interactive 3D volumetric Bot Troupe stage (drag to spin
//!    in 3D, click to pet) plus authentic Computer Use, Voice Input, and
//!    Parallel Git Worktrees previews.
//! 5. Launchpad — Destination preview header + clickable jump-back summary.

use std::f32::consts::TAU;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec, PlaybackDirection},
    canvas::{CanvasGradient, LineCap},
    prelude::*,
};
use vibex_bot_ui::avatar::{
    AvatarLiveClock, bot_avatar_live, bot_avatar_live_passive, bot_group_avatar,
};
use vibex_core::{BotAvatarColor, BotExpressionState, USER_VISIBLE_AGENT_IDS};
use vibex_desktop_model::{
    CloseBehavior, NetworkProxyMode, RightWorkbenchStyle, SidebarLayoutStyle,
    ThemeMode as ModelThemeMode,
};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, ghost_btn, icons, mix_hsla, muted_pill, segmented_control,
    with_alpha,
};

use super::{
    OnboardingCapabilityId, OnboardingHistorySnapshot, OnboardingLaunchTarget, OnboardingNshBridge,
    OnboardingNshCommand, OnboardingNshSnapshot, OnboardingNshStep, OnboardingUiSignals,
    WelcomeShowcaseTab, demo_bot_avatar, scale_alpha, sw_color,
};
use crate::onboarding::OnboardingAgentStatus;

const WELCOME_STAGE_HEIGHT: f32 = 264.0;
const ECOSYSTEM_FALLBACK_IDS: &[&str] =
    &["claude", "codex", "gemini", "opencode", "qwen", "cursor"];

fn pct(v: f32) -> DefiniteLength {
    relative(v / 100.0)
}

fn bar(width_pct: f32, height: f32, color: Hsla) -> View {
    view()
        .w(pct(width_pct))
        .h(px(height))
        .rounded_full()
        .bg(color)
}

fn mono_font() -> SharedString {
    SharedString::from("monospace")
}

/// Renders the right-hand showcase pane paired with the current onboarding step.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_showcase_pane(
    snap: &OnboardingNshSnapshot,
    width: f32,
    ui: OnboardingUiSignals,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
    showcase_motion: Motion,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let pane_bg = mix_hsla(
        theme.canvas_bg,
        theme.surface_card,
        if theme.dark { 0.78 } else { 0.90 },
    );

    // Subtle smooth diagonal top-left illumination (zero circular spots or dots).
    let accent = theme.theme_accent();
    let wash_top = with_alpha(accent, if theme.dark { 0.055 } else { 0.036 });
    let wash_clear = with_alpha(accent, 0.0);
    let pane_w = width;

    let ambient = canvas(move || {
        let mut p = Painter::new();
        let w = pane_w.max(240.0);
        let h = 680.0_f32;
        let grad = CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(w * 0.85), px(420.0)))
            .add_color_stop(percentage(0.0), wash_top)
            .add_color_stop(percentage(1.0), wash_clear);

        p = p
            .begin_path()
            .rect(Bounds::new(point(px(0.0), px(0.0)), size(px(w), px(h))))
            .fill_style(grad)
            .fill();
        p
    })
    .absolute()
    .inset_0()
    .pointer_events(PointerEvents::None);

    let inner = match snap.step {
        OnboardingNshStep::Welcome => {
            render_welcome_showcase(snap, pane_bg, avatar_clock, theme, bridge)
        }
        OnboardingNshStep::Appearance => render_appearance_showcase(snap, theme),
        OnboardingNshStep::Agents => render_agents_showcase(snap, ui, theme),
        OnboardingNshStep::Capabilities => {
            render_capabilities_showcase(snap, ui, avatar_clock, theme)
        }
        OnboardingNshStep::Launchpad => {
            render_launchpad_showcase(snap, avatar_clock, theme, bridge)
        }
    };

    view()
        .relative()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .bg(pane_bg)
        .border_l_1()
        .border_color(theme.divider_border)
        .overflow_hidden()
        .child(ambient)
        .child(
            view()
                .relative()
                .size_full()
                .flex_col()
                .justify_center()
                .p(px(22.0))
                .bind_motion(&showcase_motion)
                .child(inner),
        )
        .into_element()
}

// ============================================================================
// Step 1 Showcase: 4-Surface Interactive Stage + 60+ Agent Marquee
// ============================================================================

fn render_welcome_showcase(
    snap: &OnboardingNshSnapshot,
    pane_bg: Hsla,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let active = snap.welcome_tab;

    let preview = match active {
        WelcomeShowcaseTab::Workbench => render_mini_workbench_stage(snap, theme),
        WelcomeShowcaseTab::BotSpace => render_mini_bot_space_stage(locale, avatar_clock, theme),
        WelcomeShowcaseTab::Mobile => render_mini_mobile_stage(snap, theme),
        WelcomeShowcaseTab::Tui => render_mini_tui_stage(snap, theme),
    };

    let b_switch = bridge;
    let switcher = segmented_control(
        WelcomeShowcaseTab::ALL
            .into_iter()
            .map(|tab| SegmentItem::with_icon(tab.label(locale), tab.icon()))
            .collect(),
        active.index(),
        true,
        30.0,
        false,
        theme,
        move |idx| {
            b_switch.send(OnboardingNshCommand::SelectWelcomeTab(
                WelcomeShowcaseTab::from_index(idx),
            ));
        },
    );

    let caption = view()
        .w_full()
        .min_h(px(62.0))
        .flex_col()
        .gap(px(4.5))
        .px(px(2.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(active.headline(locale))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(muted_pill(active.platform_badge(), false, theme)),
        )
        .child(
            text(active.summary(locale))
                .w_full()
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(theme.fg_muted),
        );

    let ecosystem = view()
        .w_full()
        .flex_col()
        .gap(px(7.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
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
                .child(
                    text("ACP · CLI · Gateway")
                        .text_size(px(10.0))
                        .font_family(mono_font())
                        .text_color(with_alpha(theme.fg_muted, 0.72)),
                ),
        )
        .child(render_agent_marquee_strip(pane_bg, false, theme));

    view()
        .size_full()
        .flex_col()
        .justify_between()
        .gap(px(11.0))
        .child(
            view()
                .w_full()
                .flex_1()
                .flex_col()
                .justify_center()
                .gap(px(11.0))
                .child(
                    view()
                        .w_full()
                        .h(px(WELCOME_STAGE_HEIGHT))
                        .items_center()
                        .justify_center()
                        .child(preview),
                )
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .items_center()
                        .gap(px(9.0))
                        .child(switcher)
                        .child(caption),
                ),
        )
        .child(view().w_full().h(px(1.0)).bg(theme.divider_border))
        .child(ecosystem)
        .into_element()
}

/// Authentic miniature Vibex Desktop workbench mirroring the real sidebar,
/// floating-sheet/tiled framing, session title bar, turn fold + step rail,
/// 2-row composer, and right Git/Terminal panel.
fn render_mini_workbench_stage(snap: &OnboardingNshSnapshot, theme: NshTheme) -> AnyElement {
    let locale = snap.locale;
    let sw = &snap.active_palette;
    let bg = sw_color(sw.background);
    let sidebar = sw_color(sw.sidebar);
    let sidebar_accent = sw_color(sw.sidebar_accent);
    let composer_bg = sw_color(sw.composer_surface);
    let border = sw_color(sw.border);
    let hairline = scale_alpha(border, 0.90);
    let soft_line = scale_alpha(border, 0.65);
    let primary = sw_color(sw.primary);
    let primary_fg = sw_color(sw.primary_fg);
    let fg = sw_color(sw.fg);
    let muted_fg = sw_color(sw.muted_fg);
    let accent = sw_color(sw.sidebar_primary);
    let floating = snap.surface_style.is_floating_sheets();

    let desk_bg = if snap.sidebar_frosted_glass {
        mix_hsla(sidebar, accent, if theme.dark { 0.10 } else { 0.06 })
    } else {
        sidebar
    };

    let worked_label = locale.tr("Worked for 12s", "工作了 12s", "工作了 12s");

    let mut left_sidebar = view()
        .w(px(94.0))
        .h_full()
        .flex_shrink_0()
        .bg(if floating {
            with_alpha(desk_bg, 0.0)
        } else {
            desk_bg
        })
        .flex_col();
    if !floating {
        left_sidebar = left_sidebar.border_r_1().border_color(soft_line);
    }
    let left_sidebar = left_sidebar
        .child(
            // Traffic dots + collapse icon
            view()
                .w_full()
                .h(px(22.0))
                .px(px(7.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .child(
                            view()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.34)),
                        )
                        .child(
                            view()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.24)),
                        )
                        .child(
                            view()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.18)),
                        ),
                )
                .child(
                    svg(icons::panel_left())
                        .size(px(8.5))
                        .text_color(with_alpha(muted_fg, 0.72)),
                ),
        )
        .child(
            // Projects | Bots switcher pill
            view().w_full().px(px(6.0)).pb(px(5.0)).child(
                view()
                    .w_full()
                    .h(px(16.0))
                    .p(px(1.5))
                    .rounded(px(5.0))
                    .bg(with_alpha(fg, if theme.dark { 0.07 } else { 0.055 }))
                    .flex_row()
                    .gap(px(1.5))
                    .child(
                        view()
                            .flex_1()
                            .h_full()
                            .rounded(px(3.8))
                            .bg(bg)
                            .items_center()
                            .justify_center()
                            .child(
                                text(locale.tr("Projects", "项目", "專案"))
                                    .text_size(px(7.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .child(text("Bots").text_size(px(7.0)).text_color(muted_fg)),
                    ),
            ),
        )
        .child(
            // Global nav rows
            view()
                .w_full()
                .px(px(6.0))
                .flex_col()
                .gap(px(1.5))
                .child(mini_nav_row(
                    icons::plus(),
                    locale.tr("New session", "新建会话", "新增工作階段"),
                    with_alpha(fg, 0.85),
                    muted_fg,
                ))
                .child(mini_nav_row(
                    icons::codicon_extensions(),
                    locale.tr("Config", "配置中心", "設定中心"),
                    muted_fg,
                    muted_fg,
                ))
                .child(mini_nav_row(
                    icons::mdi_speedometer(),
                    locale.tr("Usage", "用量统计", "用量統計"),
                    muted_fg,
                    muted_fg,
                )),
        )
        .child(view().mx(px(7.0)).my(px(4.5)).h(px(1.0)).bg(soft_line))
        .child(
            // Project folder + active Agent sessions
            view()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .px(px(6.0))
                .flex_col()
                .gap(px(2.5))
                .child(
                    view()
                        .w_full()
                        .px(px(3.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.5))
                                .child(svg(icons::folder()).size(px(8.0)).text_color(muted_fg))
                                .child(
                                    text("vibex")
                                        .text_size(px(7.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(with_alpha(fg, 0.90)),
                                ),
                        )
                        .child(
                            text("main")
                                .text_size(px(6.5))
                                .font_family(mono_font())
                                .text_color(with_alpha(muted_fg, 0.65)),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(4.5))
                        .py(px(3.5))
                        .rounded(px(5.0))
                        .bg(sidebar_accent)
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(icons::agent_brand_logo("claude", false, 8.5, fg, muted_fg))
                        .child(
                            text(locale.tr("Fix auth", "修复鉴权", "修復驗證"))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(7.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .truncate(),
                        )
                        .child(view().size(px(4.0)).rounded_full().bg(accent)),
                )
                .child(mini_session_row(
                    "codex",
                    locale.tr("API cache", "接口缓存", "介面快取"),
                    fg,
                    muted_fg,
                ))
                .child(mini_session_row(
                    "gemini",
                    locale.tr("UI tokens", "主题变量", "主題變數"),
                    fg,
                    muted_fg,
                )),
        );

    let mut center_sheet = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .rounded(if floating { px(8.5) } else { px(0.0) })
        .bg(bg)
        .overflow_hidden()
        .flex_col();
    if floating {
        center_sheet = center_sheet.border_1().border_color(hairline);
    }
    let center_sheet = center_sheet
        .child(
            // Session title bar
            view()
                .w_full()
                .h(px(23.0))
                .px(px(8.0))
                .border_b_1()
                .border_color(soft_line)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .min_w(px(0.0))
                        .child(
                            text(locale.tr("Fix auth guard", "修复鉴权守卫", "修復驗證守衛"))
                                .text_size(px(8.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .truncate(),
                        )
                        .child(
                            text("feat/auth")
                                .text_size(px(6.5))
                                .font_family(mono_font())
                                .text_color(with_alpha(muted_fg, 0.72)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.5))
                        .flex_shrink_0()
                        .child(svg(icons::search()).size(px(8.0)).text_color(muted_fg))
                        .child(svg(icons::smartphone()).size(px(8.0)).text_color(muted_fg))
                        .child(svg(icons::settings_2()).size(px(8.0)).text_color(muted_fg)),
                ),
        )
        .child(
            // Unboxed conversation timeline + 2-row composer
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .px(px(8.5))
                .py(px(7.0))
                .flex_col()
                .justify_between()
                .gap(px(5.0))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.5))
                        .child(
                            view().w_full().flex_row().justify_end().child(
                                view()
                                    .max_w(pct(84.0))
                                    .px(px(7.0))
                                    .py(px(4.5))
                                    .rounded(px(7.5))
                                    .bg(sidebar_accent)
                                    .child(
                                        text(locale.tr(
                                            "Fix OAuth token refresh",
                                            "修复 OAuth 令牌刷新竞争",
                                            "修復 OAuth 權杖重新整理競爭",
                                        ))
                                        .text_size(px(7.5))
                                        .text_color(with_alpha(fg, 0.90))
                                        .truncate(),
                                    ),
                            ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(3.5))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(3.5))
                                        .child(icons::agent_brand_logo(
                                            "claude", false, 8.5, muted_fg, muted_fg,
                                        ))
                                        .child(
                                            text(worked_label)
                                                .text_size(px(7.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(muted_fg),
                                        )
                                        .child(
                                            svg(icons::chevron_down())
                                                .size(px(7.5))
                                                .text_color(with_alpha(muted_fg, 0.65)),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .ml(px(3.5))
                                        .pl(px(5.5))
                                        .border_l_1()
                                        .border_color(hairline)
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            text("read src/auth.rs")
                                                .text_size(px(7.0))
                                                .font_family(mono_font())
                                                .text_color(muted_fg)
                                                .truncate(),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(3.5))
                                                .child(
                                                    text("edit auth.rs")
                                                        .text_size(px(7.0))
                                                        .font_family(mono_font())
                                                        .text_color(muted_fg),
                                                )
                                                .child(
                                                    text("+48")
                                                        .text_size(px(7.0))
                                                        .font_family(mono_font())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.success),
                                                )
                                                .child(
                                                    text("-12")
                                                        .text_size(px(7.0))
                                                        .font_family(mono_font())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.danger),
                                                ),
                                        )
                                        .child(
                                            text("cargo test · 14 passed")
                                                .text_size(px(7.0))
                                                .font_family(mono_font())
                                                .text_color(theme.success)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    text(locale.tr(
                                        "Added single-flight refresh lock and verified all 14 tests.",
                                        "已补充单飞刷新锁与退避重试，14 项用例全部通过。",
                                        "已補充單飛重新整理鎖與退避重試，14 項測試全數通過。",
                                    ))
                                    .pt(px(2.0))
                                    .text_size(px(7.5))
                                    .line_height(px(11.0))
                                    .text_color(with_alpha(fg, 0.82)),
                                ),
                        ),
                )
                .child(
                    // Authentic 2-row composer
                    view()
                        .w_full()
                        .px(px(7.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .bg(composer_bg)
                        .border_1()
                        .border_color(hairline)
                        .flex_col()
                        .gap(px(4.5))
                        .child(
                            text(locale.tr(
                                "Ask follow-up or @file",
                                "继续提问，或输入 @ 引用文件",
                                "繼續提問，或輸入 @ 引用檔案",
                            ))
                            .text_size(px(7.0))
                            .text_color(with_alpha(muted_fg, 0.62))
                            .truncate(),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(3.5))
                                        .child(icons::agent_brand_logo(
                                            "claude", false, 8.0, fg, muted_fg,
                                        ))
                                        .child(
                                            text("Sonnet")
                                                .text_size(px(7.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(muted_fg),
                                        ),
                                )
                                .child(
                                    view()
                                        .size(px(14.5))
                                        .rounded(px(4.5))
                                        .bg(primary)
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg(icons::arrow_up())
                                                .size(px(8.0))
                                                .text_color(primary_fg),
                                        ),
                                ),
                        ),
                ),
        );

    let mut right_panel = view()
        .w(px(76.0))
        .h_full()
        .flex_shrink_0()
        .rounded(if floating { px(8.5) } else { px(0.0) })
        .bg(if floating {
            bg
        } else {
            mix_hsla(bg, sidebar, 0.45)
        })
        .overflow_hidden()
        .flex_col();
    if floating {
        right_panel = right_panel.border_1().border_color(hairline);
    } else {
        right_panel = right_panel.border_l_1().border_color(soft_line);
    }
    let right_panel = right_panel
        .child(
            view()
                .w_full()
                .h(px(23.0))
                .px(px(5.0))
                .border_b_1()
                .border_color(soft_line)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(svg(icons::file_text()).size(px(8.0)).text_color(muted_fg))
                .child(
                    view()
                        .px(px(3.5))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(accent, if theme.dark { 0.18 } else { 0.12 }))
                        .child(svg(icons::git_branch()).size(px(8.0)).text_color(accent)),
                )
                .child(
                    svg(icons::square_terminal())
                        .size(px(8.0))
                        .text_color(muted_fg),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .p(px(5.5))
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text("auth.rs")
                                .text_size(px(7.0))
                                .font_family(mono_font())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .truncate(),
                        )
                        .child(
                            text("+48")
                                .text_size(px(6.5))
                                .font_family(mono_font())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.success),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(4.0))
                        .rounded(px(4.5))
                        .bg(mix_hsla(bg, sidebar, 0.55))
                        .border_1()
                        .border_color(soft_line)
                        .flex_col()
                        .gap(px(2.5))
                        .child(bar(74.0, 2.0, with_alpha(muted_fg, 0.30)))
                        .child(
                            view()
                                .w_full()
                                .px(px(2.5))
                                .py(px(1.5))
                                .rounded(px(2.0))
                                .bg(with_alpha(theme.success, 0.16))
                                .child(bar(86.0, 2.0, with_alpha(theme.success, 0.78))),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(2.5))
                                .py(px(1.5))
                                .rounded(px(2.0))
                                .bg(with_alpha(theme.success, 0.16))
                                .child(bar(64.0, 2.0, with_alpha(theme.success, 0.72))),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(2.5))
                                .py(px(1.5))
                                .rounded(px(2.0))
                                .bg(with_alpha(theme.danger, 0.15))
                                .child(bar(70.0, 2.0, with_alpha(theme.danger, 0.74))),
                        ),
                )
                .child(
                    text("mod.rs")
                        .text_size(px(7.0))
                        .font_family(mono_font())
                        .text_color(muted_fg),
                ),
        )
        .child(
            view()
                .w_full()
                .px(px(5.5))
                .py(px(4.5))
                .border_t_1()
                .border_color(soft_line)
                .bg(mix_hsla(bg, sidebar, 0.35))
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(
                    text("$")
                        .text_size(px(7.0))
                        .font_family(mono_font())
                        .text_color(muted_fg),
                )
                .child(
                    text("test ✓")
                        .text_size(px(7.0))
                        .font_family(mono_font())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                ),
        );

    let main_area = if floating {
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .pt(px(5.0))
            .pr(px(5.0))
            .pb(px(5.0))
            .flex_row()
            .gap(px(4.5))
            .child(center_sheet)
            .child(right_panel)
    } else {
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex_row()
            .child(center_sheet)
            .child(right_panel)
    };

    view()
        .w_full()
        .h_full()
        .rounded(px(12.5))
        .bg(if floating { desk_bg } else { bg })
        .border_1()
        .border_color(hairline)
        .shadow_md()
        .overflow_hidden()
        .flex_row()
        .child(left_sidebar)
        .child(main_area)
        .into_element()
}

fn mini_nav_row(
    icon: nsh_core::element::ImageSrc,
    label: &'static str,
    fg: Hsla,
    icon_fg: Hsla,
) -> View {
    view()
        .w_full()
        .px(px(3.5))
        .py(px(2.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(svg(icon).size(px(7.5)).flex_shrink_0().text_color(icon_fg))
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(7.0))
                .text_color(fg)
                .truncate(),
        )
}

fn mini_session_row(agent_id: &str, label: &'static str, fg: Hsla, muted_fg: Hsla) -> View {
    view()
        .w_full()
        .px(px(4.5))
        .py(px(3.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(icons::agent_brand_logo(
            agent_id,
            false,
            8.0,
            with_alpha(fg, 0.72),
            muted_fg,
        ))
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(7.2))
                .text_color(muted_fg)
                .truncate(),
        )
}

/// Authentic miniature Vibex Bot Space showcasing live 30fps volumetric 3D Bot
/// companions, overlapping 3D group room avatar, interactive draggable 3D hero,
/// background Coding Worker handoff, and `Needs you` approval.
fn render_mini_bot_space_stage(
    locale: NshLocale,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
) -> AnyElement {
    let kiko = demo_bot_avatar("preset-orb", Some(BotAvatarColor::Coral));
    let milo = demo_bot_avatar("preset-kitty", Some(BotAvatarColor::Amber));
    let kip = demo_bot_avatar("preset-capsule", Some(BotAvatarColor::Emerald));
    let group_members = vec![
        (kiko.clone(), BotExpressionState::Working),
        (milo.clone(), BotExpressionState::Idle),
        (kip.clone(), BotExpressionState::Celebration),
    ];

    let hairline = theme.card_border;

    let bot_sidebar = view()
        .w(px(98.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.sidebar_bg)
        .border_r_1()
        .border_color(theme.divider_border)
        .p(px(7.5))
        .flex_col()
        .gap(px(5.0))
        .child(
            view()
                .w_full()
                .px(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("Vibex Bots")
                        .text_size(px(8.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                )
                .child(svg(icons::plus()).size(px(9.0)).text_color(theme.fg_muted)),
        )
        .child(render_mini_3d_bot_row(
            "welcome-sb-kiko",
            locale.tr("Orb · Lead", "圆宝 · 助手", "圓寶 · 助手"),
            &kiko,
            BotExpressionState::Working,
            theme.success,
            true,
            avatar_clock,
            theme,
        ))
        .child(render_mini_3d_bot_row(
            "welcome-sb-milo",
            locale.tr("Kitty · QA", "橘子 · 审查", "橘子 · 審查"),
            &milo,
            BotExpressionState::Idle,
            theme.warning,
            false,
            avatar_clock,
            theme,
        ))
        .child(render_mini_3d_bot_row(
            "welcome-sb-kip",
            locale.tr("Kip · Ops", "胶囊 · 例程", "膠囊 · 排程"),
            &kip,
            BotExpressionState::Celebration,
            theme.info,
            false,
            avatar_clock,
            theme,
        ))
        .child(view().w_full().h(px(1.0)).bg(theme.divider_border))
        .child(
            // Real 3D overlapping group room row
            view()
                .w_full()
                .px(px(4.5))
                .py(px(4.0))
                .rounded(px(6.5))
                .flex_row()
                .items_center()
                .gap(px(5.5))
                .child(bot_group_avatar(
                    &group_members,
                    20.0,
                    theme.sidebar_bg,
                    theme.dark,
                ))
                .child(
                    text(locale.tr("Arch Room", "架构评审群", "架構評審群"))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(8.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        )
        .child(view().flex_1())
        .child(
            view()
                .w_full()
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(theme.status_pill_bg(theme.info))
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .child(view().size(px(4.5)).rounded_full().bg(theme.info))
                .child(
                    text(locale.tr("Peer Link · 2", "Bot 互联 · 2", "Bot 互聯 · 2"))
                        .text_size(px(8.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.info)
                        .truncate(),
                ),
        );

    let bot_main = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .flex_col()
        .justify_between()
        .child(
            // Calm Bot Space header (zero IDE chrome)
            view()
                .w_full()
                .h(px(28.0))
                .px(px(10.0))
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.5))
                        .child(
                            text(locale.tr("Orb", "圆宝", "圓寶"))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .px(px(5.5))
                                .py(px(1.5))
                                .rounded_full()
                                .bg(theme.status_pill_bg(theme.success))
                                .child(
                                    text(locale.tr("Working", "工作中", "工作中"))
                                        .text_size(px(7.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.success),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(svg(icons::globe()).size(px(9.5)).text_color(theme.fg_muted))
                        .child(
                            svg(icons::panel_right())
                                .size(px(9.5))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(
            // Hero 3D volumetric Bot companion + natural chat + Coding Worker handoff
            view()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .px(px(10.0))
                .py(px(8.0))
                .flex_col()
                .justify_between()
                .gap(px(7.0))
                .child(
                    // Interactive draggable 3D volumetric Bot centerpiece + reply bubble
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .size(px(62.0))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .child(bot_avatar_live(
                                    "welcome-bot-hero-kiko",
                                    &kiko,
                                    BotExpressionState::Working,
                                    60.0,
                                    theme.dark,
                                    true,
                                    avatar_clock,
                                )),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .p(px(8.0))
                                .rounded(px(10.0))
                                .bg(theme.card_surface)
                                .border_1()
                                .border_color(hairline)
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    text(locale.tr(
                                        "Reviewed PR #42 and asked Codex to patch 2 edge cases.",
                                        "已审完 PR #42，并委派 Codex 在后台修好了 2 处边界问题。",
                                        "已審完 PR #42，並委派 Codex 在背景修好 2 處邊界問題。",
                                    ))
                                    .text_size(px(8.5))
                                    .line_height(px(12.5))
                                    .text_color(theme.fg),
                                )
                                .child(
                                    text(locale.tr(
                                        "Drag my 3D avatar to spin",
                                        "可拖拽我的 3D 形象旋转互动",
                                        "可拖曳我的 3D 形象旋轉互動",
                                    ))
                                    .text_size(px(7.2))
                                    .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(
                    // Background Coding Worker handoff + Needs You decision strip
                    view()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(9.0))
                        .bg(theme.tile_surface)
                        .border_1()
                        .border_color(hairline)
                        .flex_col()
                        .gap(px(5.5))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.5))
                                        .child(icons::agent_brand_logo(
                                            "codex",
                                            false,
                                            10.0,
                                            theme.fg,
                                            theme.fg_muted,
                                        ))
                                        .child(
                                            text(locale.tr(
                                                "Code Worker · auth.rs",
                                                "后台编码 · auth.rs",
                                                "背景編碼 · auth.rs",
                                            ))
                                            .text_size(px(8.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                        ),
                                )
                                .child(
                                    text("+48  -12")
                                        .text_size(px(7.5))
                                        .font_family(mono_font())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.success),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    text(locale.tr(
                                        "Needs you · Approve deploy",
                                        "需要你 · 允许合并部署",
                                        "需要你 · 允許合併部署",
                                    ))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(8.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                                )
                                .child(
                                    view()
                                        .px(px(7.5))
                                        .py(px(2.5))
                                        .rounded_full()
                                        .bg(theme.primary)
                                        .child(
                                            text(locale.tr("Approve", "允许", "允許"))
                                                .text_size(px(8.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(vibex_nsh_ui::contrast_fg(
                                                    theme.primary,
                                                )),
                                        ),
                                ),
                        ),
                )
                .child(
                    // Clean Bot composer strip
                    view()
                        .w_full()
                        .h(px(24.0))
                        .px(px(8.5))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(hairline)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr(
                                "Chat with Orb or @mention a Bot",
                                "和圆宝聊聊，或 @ 唤起其他 Bot",
                                "和圓寶聊聊，或 @ 喚起其他 Bot",
                            ))
                            .text_size(px(7.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        )
                        .child(
                            view()
                                .size(px(15.0))
                                .rounded_full()
                                .bg(theme.primary)
                                .items_center()
                                .justify_center()
                                .child(
                                    svg(icons::arrow_up())
                                        .size(px(8.0))
                                        .text_color(vibex_nsh_ui::contrast_fg(theme.primary)),
                                ),
                        ),
                ),
        );

    view()
        .w_full()
        .h_full()
        .rounded(px(12.5))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(hairline)
        .shadow_md()
        .overflow_hidden()
        .flex_row()
        .child(bot_sidebar)
        .child(bot_main)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_mini_3d_bot_row(
    seed_key: &str,
    name: &'static str,
    avatar: &vibex_core::BotAvatar,
    expression: BotExpressionState,
    dot_color: Hsla,
    active: bool,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
) -> View {
    view()
        .w_full()
        .px(px(4.5))
        .py(px(3.5))
        .rounded(px(6.5))
        .bg(if active {
            theme.card_surface
        } else {
            with_alpha(theme.canvas_bg, 0.0)
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(bot_avatar_live_passive(
            seed_key,
            avatar,
            expression,
            20.0,
            theme.dark,
            false,
            avatar_clock,
        ))
        .child(
            text(name)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(8.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { theme.fg } else { theme.fg_secondary })
                .truncate(),
        )
        .children(active.then(|| view().size(px(4.5)).rounded_full().bg(dot_color)))
}

/// Authentic miniature Vibex Mobile mirroring `crates/vibex-mobile-ui`
/// (Dynamic Island status bar, floating 3-control header, unboxed turn rail,
/// approval card, and 2-row prompt card).
fn render_mini_mobile_stage(snap: &OnboardingNshSnapshot, theme: NshTheme) -> AnyElement {
    let locale = snap.locale;
    let sw = &snap.active_palette;
    let bg = sw_color(sw.background);
    let card = sw_color(sw.card);
    let muted = sw_color(sw.muted);
    let sidebar_accent = sw_color(sw.sidebar_accent);
    let border = sw_color(sw.border);
    let hairline = scale_alpha(border, 0.95);
    let bezel_border = with_alpha(sw_color(sw.fg), if theme.dark { 0.14 } else { 0.16 });
    let primary = sw_color(sw.primary);
    let primary_fg = sw_color(sw.primary_fg);
    let fg = sw_color(sw.fg);
    let muted_fg = sw_color(sw.muted_fg);
    let accent = sw_color(sw.sidebar_primary);

    let worked_label = locale.tr("Worked for 12s", "工作了 12s", "工作了 12s");

    view()
        .w(px(174.0))
        .h_full()
        .rounded(px(24.0))
        .bg(bg)
        .border_1()
        .border_color(bezel_border)
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .child(
            // Status bar + Dynamic Island pill
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(12.0))
                .pt(px(6.0))
                .pb(px(3.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("9:41")
                        .text_size(px(8.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(with_alpha(fg, 0.80)),
                )
                .child(
                    view()
                        .w(px(38.0))
                        .h(px(8.5))
                        .rounded_full()
                        .bg(with_alpha(fg, if theme.dark { 0.16 } else { 0.18 })),
                )
                .child(
                    view()
                        .flex_row()
                        .items_end()
                        .gap(px(1.5))
                        .child(
                            view()
                                .w(px(2.0))
                                .h(px(3.5))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.65)),
                        )
                        .child(
                            view()
                                .w(px(2.0))
                                .h(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.78)),
                        )
                        .child(
                            view()
                                .w(px(2.0))
                                .h(px(6.5))
                                .rounded_full()
                                .bg(with_alpha(fg, 0.78)),
                        ),
                ),
        )
        .child(
            // Floating 3-control mobile header
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(8.0))
                .py(px(3.5))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    view()
                        .size(px(20.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(card)
                        .border_1()
                        .border_color(hairline)
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .child(
                            view()
                                .w(px(7.5))
                                .h(px(1.1))
                                .rounded_full()
                                .bg(with_alpha(fg, 0.80)),
                        )
                        .child(
                            view()
                                .w(px(7.5))
                                .h(px(1.1))
                                .rounded_full()
                                .bg(with_alpha(fg, 0.80)),
                        )
                        .child(
                            view()
                                .w(px(7.5))
                                .h(px(1.1))
                                .rounded_full()
                                .bg(with_alpha(fg, 0.80)),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(20.0))
                        .px(px(7.0))
                        .rounded_full()
                        .bg(card)
                        .border_1()
                        .border_color(hairline)
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(3.5))
                        .child(
                            view()
                                .size(px(4.5))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(theme.success),
                        )
                        .child(
                            text(locale.tr("Fix auth", "修复鉴权", "修復驗證"))
                                .min_w(px(0.0))
                                .text_size(px(8.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .truncate(),
                        )
                        .child(
                            svg(icons::chevron_down())
                                .size(px(7.5))
                                .flex_shrink_0()
                                .text_color(muted_fg),
                        ),
                )
                .child(
                    view()
                        .relative()
                        .size(px(20.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(card)
                        .border_1()
                        .border_color(hairline)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::panel_right())
                                .size(px(9.0))
                                .text_color(with_alpha(fg, 0.82)),
                        )
                        .child(
                            view()
                                .absolute()
                                .top(px(1.5))
                                .right(px(1.5))
                                .size(px(4.5))
                                .rounded_full()
                                .bg(theme.success),
                        ),
                ),
        )
        .child(
            // Conversation transcript + approval card + 2-row prompt card
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .px(px(8.5))
                .pt(px(5.0))
                .pb(px(5.0))
                .flex_col()
                .justify_between()
                .gap(px(5.0))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(5.5))
                        .child(
                            view().w_full().flex_row().justify_end().child(
                                view()
                                    .max_w(pct(82.0))
                                    .px(px(7.0))
                                    .py(px(4.5))
                                    .rounded(px(9.0))
                                    .bg(sidebar_accent)
                                    .child(
                                        text(locale.tr(
                                            "Run auth tests",
                                            "跑一遍鉴权测试",
                                            "跑一遍驗證測試",
                                        ))
                                        .text_size(px(7.5))
                                        .text_color(with_alpha(fg, 0.90))
                                        .truncate(),
                                    ),
                            ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(3.5))
                                        .child(icons::agent_brand_logo(
                                            "claude", false, 8.5, muted_fg, muted_fg,
                                        ))
                                        .child(
                                            text(worked_label)
                                                .text_size(px(7.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(muted_fg),
                                        ),
                                )
                                .child(
                                    view()
                                        .ml(px(3.5))
                                        .pl(px(5.0))
                                        .border_l_1()
                                        .border_color(hairline)
                                        .flex_row()
                                        .items_center()
                                        .gap(px(3.5))
                                        .child(
                                            text("edit auth.rs")
                                                .text_size(px(7.2))
                                                .font_family(mono_font())
                                                .text_color(muted_fg),
                                        )
                                        .child(
                                            text("+48")
                                                .text_size(px(7.2))
                                                .font_family(mono_font())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.success),
                                        )
                                        .child(
                                            text("-12")
                                                .text_size(px(7.2))
                                                .font_family(mono_font())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.danger),
                                        ),
                                ),
                        )
                        .child(
                            // Permission approval card
                            view()
                                .w_full()
                                .p(px(7.0))
                                .rounded(px(9.0))
                                .bg(card)
                                .border_1()
                                .border_color(with_alpha(
                                    accent,
                                    if theme.dark { 0.34 } else { 0.28 },
                                ))
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            svg(icons::square_terminal())
                                                .size(px(8.5))
                                                .text_color(accent),
                                        )
                                        .child(
                                            text("cargo test -p auth")
                                                .text_size(px(7.5))
                                                .font_family(mono_font())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(fg)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .gap(px(4.5))
                                        .child(
                                            view()
                                                .flex_1()
                                                .py(px(3.0))
                                                .rounded(px(5.0))
                                                .bg(primary)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(locale.tr("Allow", "允许", "允許"))
                                                        .text_size(px(7.8))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(primary_fg),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .py(px(3.0))
                                                .rounded(px(5.0))
                                                .bg(muted)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(locale.tr("Deny", "拒绝", "拒絕"))
                                                        .text_size(px(7.8))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(muted_fg),
                                                ),
                                        ),
                                ),
                        ),
                )
                .child(
                    // Two-row mobile prompt card + home indicator
                    view()
                        .w_full()
                        .flex_col()
                        .items_center()
                        .gap(px(4.5))
                        .child(
                            view()
                                .w_full()
                                .px(px(7.0))
                                .py(px(5.0))
                                .rounded(px(11.0))
                                .bg(card)
                                .border_1()
                                .border_color(hairline)
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(locale.tr("Message", "输入消息", "輸入訊息"))
                                        .text_size(px(7.0))
                                        .text_color(with_alpha(muted_fg, 0.58)),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    view()
                                                        .size(px(13.5))
                                                        .rounded_full()
                                                        .bg(muted)
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            svg(icons::plus())
                                                                .size(px(7.5))
                                                                .text_color(muted_fg),
                                                        ),
                                                )
                                                .child(icons::agent_brand_logo(
                                                    "claude", false, 8.0, fg, muted_fg,
                                                ))
                                                .child(
                                                    text("Sonnet")
                                                        .text_size(px(7.2))
                                                        .text_color(muted_fg),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    svg(icons::mic())
                                                        .size(px(8.0))
                                                        .text_color(muted_fg),
                                                )
                                                .child(
                                                    view()
                                                        .size(px(15.0))
                                                        .rounded_full()
                                                        .bg(primary)
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            svg(icons::arrow_up())
                                                                .size(px(8.0))
                                                                .text_color(primary_fg),
                                                        ),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .w(px(44.0))
                                .h(px(2.5))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.34)),
                        ),
                ),
        )
        .into_element()
}

/// Authentic miniature Vibex TUI mirroring `crates/vibex-tui` (status band,
/// borderless transcript with `┃` left-accented prompt & composer, turn fold
/// divider, right turn-rail gutter, and live keybinding strip).
fn render_mini_tui_stage(snap: &OnboardingNshSnapshot, theme: NshTheme) -> AnyElement {
    let locale = snap.locale;
    let sw = &snap.active_palette;
    let bg = sw_color(sw.background);
    let sidebar = sw_color(sw.sidebar);
    let card = sw_color(sw.card);
    let hairline = scale_alpha(sw_color(sw.border), 0.90);
    let soft_line = scale_alpha(sw_color(sw.border), 0.65);
    let fg = sw_color(sw.fg);
    let muted_fg = sw_color(sw.muted_fg);
    let accent = sw_color(sw.sidebar_primary);
    let mono = mono_font();
    let worked_label = locale.tr("Worked for 12s", "工作了 12s", "工作了 12s");

    let key_hint = |chord: &'static str, label: &'static str| {
        view()
            .flex_row()
            .items_center()
            .gap(px(2.5))
            .child(
                text(chord)
                    .text_size(px(7.5))
                    .font_family(mono.clone())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(with_alpha(fg, 0.86)),
            )
            .child(
                text(label)
                    .text_size(px(7.5))
                    .font_family(mono.clone())
                    .text_color(muted_fg),
            )
    };

    view()
        .w_full()
        .h_full()
        .rounded(px(12.5))
        .bg(bg)
        .border_1()
        .border_color(hairline)
        .shadow_md()
        .overflow_hidden()
        .flex_col()
        .child(
            // Minimal terminal window bar
            view()
                .w_full()
                .h(px(22.0))
                .px(px(9.0))
                .bg(sidebar)
                .border_b_1()
                .border_color(soft_line)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .child(
                            view()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.34)),
                        )
                        .child(
                            view()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.24)),
                        )
                        .child(
                            view()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.18)),
                        ),
                )
                .child(
                    text("vibex-tui · ssh://dev-box")
                        .text_size(px(8.0))
                        .font_family(mono.clone())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted_fg),
                )
                .child(
                    text("14 ms")
                        .text_size(px(7.5))
                        .font_family(mono.clone())
                        .text_color(theme.success),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .px(px(11.0))
                .py(px(8.5))
                .flex_col()
                .justify_between()
                .gap(px(6.0))
                .child(
                    // Band 1: Status band
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text("~/code/vibex")
                                .text_size(px(8.5))
                                .font_family(mono.clone())
                                .text_color(accent),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    text(locale.tr("Local mode", "本地模式", "本機模式"))
                                        .text_size(px(8.0))
                                        .font_family(mono.clone())
                                        .text_color(with_alpha(muted_fg, 0.78)),
                                )
                                .child(
                                    text("│")
                                        .text_size(px(8.0))
                                        .font_family(mono.clone())
                                        .text_color(with_alpha(muted_fg, 0.35)),
                                )
                                .child(
                                    text(locale.tr("Sessions", "会话", "工作階段"))
                                        .text_size(px(8.0))
                                        .font_family(mono.clone())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.success),
                                )
                                .child(
                                    text("^S")
                                        .text_size(px(7.5))
                                        .font_family(mono.clone())
                                        .text_color(with_alpha(muted_fg, 0.55)),
                                ),
                        ),
                )
                .child(
                    // Band 2: Full-width borderless transcript + right turn-rail gutter
                    view()
                        .w_full()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(5.5))
                                .child(
                                    view()
                                        .w_full()
                                        .px(px(7.0))
                                        .py(px(4.5))
                                        .bg(card)
                                        .border_l_1()
                                        .border_color(theme.success)
                                        .child(
                                            text("> fix auth middleware & run tests")
                                                .text_size(px(8.5))
                                                .font_family(mono.clone())
                                                .text_color(fg)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.5))
                                        .child(
                                            text("▾")
                                                .text_size(px(8.5))
                                                .font_family(mono.clone())
                                                .text_color(muted_fg),
                                        )
                                        .child(icons::agent_brand_logo(
                                            "claude", false, 8.5, fg, muted_fg,
                                        ))
                                        .child(
                                            text(worked_label)
                                                .text_size(px(8.0))
                                                .font_family(mono.clone())
                                                .text_color(muted_fg),
                                        )
                                        .child(view().flex_1().h(px(1.0)).bg(soft_line)),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .pl(px(6.0))
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(
                                                    text("✓")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .text_color(theme.success),
                                                )
                                                .child(
                                                    text("read src/auth.rs")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .text_color(muted_fg),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(
                                                    text("✓")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .text_color(theme.success),
                                                )
                                                .child(
                                                    text("edit src/auth.rs")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .text_color(muted_fg),
                                                )
                                                .child(
                                                    text("+48")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.success),
                                                )
                                                .child(
                                                    text("-12")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.danger),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(
                                                    text("✓")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .text_color(theme.success),
                                                )
                                                .child(
                                                    text("cargo test · 14 passed in 0.42s")
                                                        .text_size(px(8.0))
                                                        .font_family(mono.clone())
                                                        .text_color(with_alpha(fg, 0.85))
                                                        .truncate(),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            // Right transcript turn-rail gutter
                            view()
                                .w(px(3.0))
                                .h_full()
                                .flex_shrink_0()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(4.0))
                                .child(
                                    view()
                                        .w(px(2.0))
                                        .h(px(10.0))
                                        .rounded_full()
                                        .bg(with_alpha(muted_fg, 0.24)),
                                )
                                .child(
                                    view()
                                        .w(px(2.0))
                                        .h(px(18.0))
                                        .rounded_full()
                                        .bg(with_alpha(accent, 0.72)),
                                )
                                .child(
                                    view()
                                        .w(px(2.0))
                                        .h(px(8.0))
                                        .rounded_full()
                                        .bg(with_alpha(muted_fg, 0.20)),
                                ),
                        ),
                )
                .child(
                    // Band 3 & 4: Composer writing surface (`┃ ❯`) + key bar
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            view()
                                .w_full()
                                .px(px(7.0))
                                .py(px(5.0))
                                .bg(card)
                                .border_l_1()
                                .border_color(theme.success)
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    text("❯")
                                        .text_size(px(9.0))
                                        .font_family(mono.clone())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.success),
                                )
                                .child(view().w(px(4.5)).h(px(9.5)).bg(with_alpha(fg, 0.75)))
                                .child(
                                    text("@file  /cmd  $skill")
                                        .text_size(px(8.0))
                                        .font_family(mono.clone())
                                        .text_color(with_alpha(muted_fg, 0.55)),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(key_hint("^K", locale.tr("Cmd", "命令", "指令")))
                                .child(key_hint("Tab", "Agent"))
                                .child(key_hint("^S", locale.tr("Sessions", "会话", "工作階段")))
                                .child(key_hint("Esc", locale.tr("Cancel", "取消", "取消"))),
                        ),
                ),
        )
        .into_element()
}

/// Smooth continuous UI-thread Agent logo marquee across bundled `vibex-brands`
/// with true `CanvasGradient::linear` edge dissolve veils.
pub(crate) fn render_agent_marquee_strip(
    fade_bg: Hsla,
    compact: bool,
    theme: NshTheme,
) -> AnyElement {
    let ids: Vec<&str> = USER_VISIBLE_AGENT_IDS.iter().copied().take(24).collect();
    let tile_size = if compact { 26.0 } else { 28.0 };
    let gap = 7.0;
    let slot_w = tile_size + gap;
    let set_width = ids.len() as f32 * slot_w;
    let total_h = if compact {
        tile_size + 2.0
    } else {
        tile_size * 2.0 + 8.0
    };

    let make_row = |offset: usize, reverse: bool, duration_ms: f32| {
        let rotated: Vec<&str> = ids
            .iter()
            .cycle()
            .skip(offset)
            .take(ids.len())
            .copied()
            .collect();
        let mut track = view()
            .flex_row()
            .items_center()
            .gap(px(gap))
            .w(px(set_width * 2.0))
            .h(px(tile_size));

        for id in rotated.iter().chain(rotated.iter()) {
            track = track.child(
                view()
                    .size(px(tile_size))
                    .rounded(px(7.5))
                    .flex_shrink_0()
                    .bg(theme.tile_surface)
                    .border_1()
                    .border_color(theme.tile_border)
                    .items_center()
                    .justify_center()
                    .child(icons::agent_brand_logo(
                        id,
                        false,
                        if compact { 14.0 } else { 15.0 },
                        theme.fg,
                        theme.fg_muted,
                    )),
            );
        }

        if !reduce_motion() {
            let (from_x, to_x) = if reverse {
                (-set_width, 0.0)
            } else {
                (0.0, -set_width)
            };
            let marquee_motion = motion().entering(
                MotionSpec::new(
                    KeyframeTiming::new(duration_ms)
                        .easing(Easing::Linear)
                        .infinite()
                        .direction(PlaybackDirection::Normal),
                )
                .values(MotionChannel::TranslateX, [from_x, to_x]),
            );
            track = track.bind_motion(&marquee_motion);
        }

        view()
            .w_full()
            .h(px(tile_size))
            .overflow_hidden()
            .child(track)
    };

    let mut rows = view()
        .w_full()
        .flex_col()
        .gap(px(6.0))
        .child(make_row(0, false, 36_000.0));
    if !compact {
        rows = rows.child(make_row(11, true, 42_000.0));
    }

    let fade_w = 28.0_f32;
    let left_fade = canvas(move || {
        let grad = CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(fade_w), px(0.0)))
            .add_color_stop(percentage(0.0), fade_bg)
            .add_color_stop(percentage(1.0), with_alpha(fade_bg, 0.0));
        Painter::new()
            .begin_path()
            .rect(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(fade_w), px(total_h)),
            ))
            .fill_style(grad)
            .fill()
    })
    .absolute()
    .top(px(0.0))
    .bottom(px(0.0))
    .left(px(0.0))
    .w(px(fade_w))
    .pointer_events(PointerEvents::None);

    let right_fade = canvas(move || {
        let grad = CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(fade_w), px(0.0)))
            .add_color_stop(percentage(0.0), with_alpha(fade_bg, 0.0))
            .add_color_stop(percentage(1.0), fade_bg);
        Painter::new()
            .begin_path()
            .rect(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(fade_w), px(total_h)),
            ))
            .fill_style(grad)
            .fill()
    })
    .absolute()
    .top(px(0.0))
    .bottom(px(0.0))
    .right(px(0.0))
    .w(px(fade_w))
    .pointer_events(PointerEvents::None);

    view()
        .relative()
        .w_full()
        .overflow_hidden()
        .py(px(1.0))
        .child(rows)
        .child(left_fade)
        .child(right_fade)
        .into_element()
}

// ============================================================================
// Step 2 Showcase: Live-Morphing Theme & Layout Studio + Specimen Card
// ============================================================================

fn render_appearance_showcase(snap: &OnboardingNshSnapshot, theme: NshTheme) -> AnyElement {
    let locale = snap.locale;
    let sw = &snap.active_palette;
    let bg = sw_color(sw.background);
    let sidebar = sw_color(sw.sidebar);
    let sidebar_accent = sw_color(sw.sidebar_accent);
    let sidebar_primary = sw_color(sw.sidebar_primary);
    let card = sw_color(sw.card);
    let composer_bg = sw_color(sw.composer_surface);
    let muted = sw_color(sw.muted);
    let border = sw_color(sw.border);
    // Preserve authentic subtle translucent hairlines (never clobber alpha to 0.80+).
    let frame_border = scale_alpha(border, 1.05);
    let hairline = scale_alpha(border, 0.85);
    let soft_line = scale_alpha(border, 0.60);
    let primary = sw_color(sw.primary);
    let primary_fg = sw_color(sw.primary_fg);
    let fg = sw_color(sw.fg);
    let muted_fg = sw_color(sw.muted_fg);

    let floating = snap.surface_style.is_floating_sheets();
    let desk_bg = if snap.sidebar_frosted_glass {
        mix_hsla(
            sidebar,
            sidebar_primary,
            if theme.dark { 0.12 } else { 0.075 },
        )
    } else {
        sidebar
    };

    let mode_badge = match snap.theme_mode {
        ModelThemeMode::System => locale.tr("System", "跟随系统", "跟隨系統"),
        ModelThemeMode::Light => locale.tr("Light", "浅色", "淺色"),
        ModelThemeMode::Dark => locale.tr("Dark", "深色", "深色"),
    };
    let surface_tag = if floating {
        locale.tr("Floating sheets", "悬浮纸张", "懸浮紙張")
    } else {
        locale.tr("Tiled", "平铺分栏", "平鋪分欄")
    };
    let sidebar_tag = match snap.sidebar_layout_style {
        SidebarLayoutStyle::Classic => locale.tr("Classic", "经典列表", "經典清單"),
        SidebarLayoutStyle::ActivityRail => locale.tr("Icon bar", "侧翼图标栏", "側翼圖示欄"),
        SidebarLayoutStyle::CompactDock => locale.tr("Top dock", "顶部坞", "頂部塢"),
    };
    let close_badge = match snap.close_behavior {
        CloseBehavior::RunInBackground => locale.tr("Tray background", "后台常驻", "背景常駐"),
        CloseBehavior::Quit => locale.tr("Quit on close", "关闭退出", "關閉結束"),
    };

    let traffic_dots = view()
        .flex_row()
        .items_center()
        .gap(px(3.5))
        .child(
            view()
                .size(px(5.0))
                .rounded_full()
                .bg(with_alpha(muted_fg, 0.34)),
        )
        .child(
            view()
                .size(px(5.0))
                .rounded_full()
                .bg(with_alpha(muted_fg, 0.24)),
        )
        .child(
            view()
                .size(px(5.0))
                .rounded_full()
                .bg(with_alpha(muted_fg, 0.18)),
        );

    // Live-morphing left navigation architecture (Classic / ActivityRail / CompactDock)
    let left_nav: AnyElement = match snap.sidebar_layout_style {
        SidebarLayoutStyle::Classic => {
            let mut col = view()
                .w(px(86.0))
                .h_full()
                .flex_shrink_0()
                .bg(if floating {
                    with_alpha(desk_bg, 0.0)
                } else {
                    desk_bg
                })
                .p(px(7.0))
                .flex_col()
                .gap(px(5.5));
            if !floating {
                col = col.border_r_1().border_color(soft_line);
            }
            col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(traffic_dots)
                    .child(
                        svg(icons::panel_left())
                            .size(px(8.0))
                            .text_color(with_alpha(muted_fg, 0.7)),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(2.0))
                    .child(mini_nav_row(
                        icons::plus(),
                        locale.tr("New session", "新建会话", "新增工作階段"),
                        with_alpha(fg, 0.85),
                        muted_fg,
                    ))
                    .child(mini_nav_row(
                        icons::codicon_extensions(),
                        locale.tr("Config", "配置中心", "設定中心"),
                        muted_fg,
                        muted_fg,
                    ))
                    .child(mini_nav_row(
                        icons::mdi_speedometer(),
                        locale.tr("Usage", "用量统计", "用量統計"),
                        muted_fg,
                        muted_fg,
                    )),
            )
            .child(view().w_full().h(px(1.0)).bg(soft_line))
            .child(render_studio_session_list(
                locale,
                sidebar_accent,
                sidebar_primary,
                fg,
                muted_fg,
            ))
            .child(view().flex_1())
            .children(render_frosted_chip(
                snap.sidebar_frosted_glass,
                locale,
                sidebar_primary,
            ))
            .into_element()
        }

        SidebarLayoutStyle::ActivityRail => {
            let mut row = view().h_full().flex_shrink_0().flex_row();
            if !floating {
                row = row.border_r_1().border_color(soft_line);
            }
            row.child(
                // Dedicated narrow far-left vertical icon bar
                view()
                    .w(px(24.0))
                    .h_full()
                    .flex_shrink_0()
                    .bg(mix_hsla(desk_bg, fg, if theme.dark { 0.04 } else { 0.03 }))
                    .border_r_1()
                    .border_color(soft_line)
                    .py(px(7.0))
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_col()
                            .items_center()
                            .gap(px(6.5))
                            .child(
                                view()
                                    .size(px(15.0))
                                    .rounded(px(4.5))
                                    .bg(with_alpha(sidebar_primary, 0.20))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        svg(icons::folder())
                                            .size(px(8.5))
                                            .text_color(sidebar_primary),
                                    ),
                            )
                            .child(svg(icons::bot()).size(px(8.5)).text_color(muted_fg))
                            .child(
                                svg(icons::codicon_extensions())
                                    .size(px(8.5))
                                    .text_color(muted_fg),
                            )
                            .child(
                                svg(icons::mdi_speedometer())
                                    .size(px(8.5))
                                    .text_color(muted_fg),
                            ),
                    )
                    .child(svg(icons::settings_2()).size(px(8.5)).text_color(muted_fg)),
            )
            .child(
                // Collapsible inner project directory column
                view()
                    .w(px(68.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(6.5))
                    .flex_col()
                    .gap(px(5.5))
                    .child(traffic_dots)
                    .child(render_studio_session_list(
                        locale,
                        sidebar_accent,
                        sidebar_primary,
                        fg,
                        muted_fg,
                    ))
                    .child(view().flex_1())
                    .children(render_frosted_chip(
                        snap.sidebar_frosted_glass,
                        locale,
                        sidebar_primary,
                    )),
            )
            .into_element()
        }

        SidebarLayoutStyle::CompactDock => {
            let mut col = view()
                .w(px(86.0))
                .h_full()
                .flex_shrink_0()
                .bg(if floating {
                    with_alpha(desk_bg, 0.0)
                } else {
                    desk_bg
                })
                .p(px(7.0))
                .flex_col()
                .gap(px(6.0));
            if !floating {
                col = col.border_r_1().border_color(soft_line);
            }
            col.child(traffic_dots)
                .child(
                    // Horizontal top icon dock bar
                    view()
                        .w_full()
                        .p(px(3.0))
                        .rounded(px(6.0))
                        .bg(with_alpha(fg, if theme.dark { 0.07 } else { 0.05 }))
                        .flex_row()
                        .items_center()
                        .justify_around()
                        .child(
                            view()
                                .size(px(14.0))
                                .rounded(px(4.0))
                                .bg(with_alpha(sidebar_primary, 0.22))
                                .items_center()
                                .justify_center()
                                .child(
                                    svg(icons::plus()).size(px(8.0)).text_color(sidebar_primary),
                                ),
                        )
                        .child(
                            svg(icons::codicon_extensions())
                                .size(px(8.0))
                                .text_color(muted_fg),
                        )
                        .child(
                            svg(icons::mdi_speedometer())
                                .size(px(8.0))
                                .text_color(muted_fg),
                        )
                        .child(svg(icons::git_branch()).size(px(8.0)).text_color(muted_fg)),
                )
                .child(render_studio_session_list(
                    locale,
                    sidebar_accent,
                    sidebar_primary,
                    fg,
                    muted_fg,
                ))
                .child(view().flex_1())
                .children(render_frosted_chip(
                    snap.sidebar_frosted_glass,
                    locale,
                    sidebar_primary,
                ))
                .into_element()
        }
    };

    // Main conversation sheet with real authentic Vibex content (zero crude grey bars)
    let mut center_pane = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .rounded(if floating { px(9.0) } else { px(0.0) })
        .bg(bg)
        .overflow_hidden()
        .flex_col();
    if floating {
        center_pane = center_pane.border_1().border_color(hairline);
    }
    let center_pane = center_pane
        .child(
            // Clean session header strip
            view()
                .w_full()
                .h(px(24.0))
                .px(px(9.0))
                .border_b_1()
                .border_color(soft_line)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Fix auth guard", "修复鉴权守卫", "修復驗證守衛"))
                        .text_size(px(8.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .truncate(),
                )
                .child(
                    view()
                        .px(px(5.5))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(with_alpha(fg, if theme.dark { 0.06 } else { 0.045 }))
                        .child(
                            text(sw.name.clone())
                                .text_size(px(7.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(muted_fg)
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .p(px(9.0))
                .flex_col()
                .justify_between()
                .gap(px(7.0))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            // User prompt bubble
                            view().w_full().flex_row().justify_end().child(
                                view()
                                    .max_w(pct(84.0))
                                    .px(px(7.5))
                                    .py(px(4.5))
                                    .rounded(px(8.0))
                                    .bg(sidebar_accent)
                                    .child(
                                        text(locale.tr(
                                            "Add retry backoff to refresh",
                                            "给令牌刷新加上退避重试",
                                            "為權杖重新整理加上退避重試",
                                        ))
                                        .text_size(px(7.8))
                                        .text_color(with_alpha(fg, 0.90))
                                        .truncate(),
                                    ),
                            ),
                        )
                        .child(
                            // Turn fold + syntax-tinted code patch card
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(icons::agent_brand_logo(
                                            "claude", false, 8.5, muted_fg, muted_fg,
                                        ))
                                        .child(
                                            text(locale.tr(
                                                "Worked for 8s",
                                                "工作了 8s",
                                                "工作了 8s",
                                            ))
                                            .text_size(px(7.8))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(muted_fg),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .p(px(7.5))
                                        .rounded(px(8.0))
                                        .bg(card)
                                        .border_1()
                                        .border_color(hairline)
                                        .flex_col()
                                        .gap(px(4.5))
                                        .child(
                                            view()
                                                .w_full()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    text("src/auth/refresh.rs")
                                                        .text_size(px(7.5))
                                                        .font_family(mono_font())
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(with_alpha(fg, 0.85))
                                                        .truncate(),
                                                )
                                                .child(
                                                    text("+18 -4")
                                                        .text_size(px(7.0))
                                                        .font_family(mono_font())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.success),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .w_full()
                                                .p(px(6.0))
                                                .rounded(px(5.5))
                                                .bg(muted)
                                                .flex_col()
                                                .gap(px(2.5))
                                                .child(
                                                    view()
                                                        .flex_row()
                                                        .gap(px(4.0))
                                                        .child(
                                                            text("pub async fn")
                                                                .text_size(px(7.0))
                                                                .font_family(mono_font())
                                                                .text_color(sidebar_primary),
                                                        )
                                                        .child(
                                                            text("refresh_token()")
                                                                .text_size(px(7.0))
                                                                .font_family(mono_font())
                                                                .text_color(with_alpha(fg, 0.85)),
                                                        ),
                                                )
                                                .child(
                                                    view()
                                                        .w_full()
                                                        .px(px(4.0))
                                                        .py(px(1.5))
                                                        .rounded(px(3.0))
                                                        .bg(with_alpha(theme.success, 0.14))
                                                        .child(
                                                            text(
                                                                "+  retry_backoff(3, &req).await?",
                                                            )
                                                            .text_size(px(7.0))
                                                            .font_family(mono_font())
                                                            .text_color(theme.success)
                                                            .truncate(),
                                                        ),
                                                )
                                                .child(
                                                    text("   Ok(session.rotate())")
                                                        .text_size(px(7.0))
                                                        .font_family(mono_font())
                                                        .text_color(muted_fg),
                                                ),
                                        ),
                                ),
                        ),
                )
                .child(
                    // Authentic composer input with subtle hairline border
                    view()
                        .w_full()
                        .px(px(7.5))
                        .py(px(5.5))
                        .rounded(px(8.0))
                        .bg(composer_bg)
                        .border_1()
                        .border_color(hairline)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(icons::agent_brand_logo("claude", false, 8.5, fg, muted_fg))
                                .child(text("Sonnet").text_size(px(7.5)).text_color(muted_fg)),
                        )
                        .child(
                            view()
                                .px(px(7.5))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(primary)
                                .child(
                                    text(locale.tr("Send", "发送", "傳送"))
                                        .text_size(px(8.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(primary_fg),
                                ),
                        ),
                ),
        );

    // Live-morphing right workbench area (Docked icon rail vs Integrated tabbed panel)
    let right_workbench: AnyElement = match snap.right_workbench_style {
        RightWorkbenchStyle::ActivityRail => {
            let mut rail = view()
                .w(px(22.0))
                .h_full()
                .flex_shrink_0()
                .rounded(if floating { px(8.5) } else { px(0.0) })
                .bg(if floating { bg } else { desk_bg })
                .py(px(7.0))
                .flex_col()
                .items_center()
                .gap(px(6.0));
            if floating {
                rail = rail.border_1().border_color(hairline);
            } else {
                rail = rail.border_l_1().border_color(soft_line);
            }
            rail.child(
                view()
                    .size(px(14.5))
                    .rounded(px(4.0))
                    .bg(with_alpha(sidebar_primary, 0.20))
                    .items_center()
                    .justify_center()
                    .child(
                        svg(icons::git_branch())
                            .size(px(8.0))
                            .text_color(sidebar_primary),
                    ),
            )
            .child(svg(icons::file_text()).size(px(8.0)).text_color(muted_fg))
            .child(svg(icons::globe()).size(px(8.0)).text_color(muted_fg))
            .child(
                svg(icons::square_terminal())
                    .size(px(8.0))
                    .text_color(muted_fg),
            )
            .into_element()
        }

        RightWorkbenchStyle::UnifiedPanel => {
            let mut panel = view()
                .w(px(68.0))
                .h_full()
                .flex_shrink_0()
                .rounded(if floating { px(9.0) } else { px(0.0) })
                .bg(card)
                .overflow_hidden()
                .flex_col();
            if floating {
                panel = panel.border_1().border_color(hairline);
            } else {
                panel = panel.border_l_1().border_color(soft_line);
            }
            panel
                .child(
                    view()
                        .w_full()
                        .h(px(24.0))
                        .px(px(5.0))
                        .border_b_1()
                        .border_color(soft_line)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .px(px(4.5))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(with_alpha(sidebar_primary, 0.16))
                                .flex_row()
                                .items_center()
                                .gap(px(2.5))
                                .child(
                                    svg(icons::git_branch())
                                        .size(px(7.0))
                                        .text_color(sidebar_primary),
                                )
                                .child(
                                    text("Git")
                                        .text_size(px(7.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(sidebar_primary),
                                ),
                        )
                        .child(svg(icons::plus()).size(px(7.5)).text_color(muted_fg)),
                )
                .child(
                    view()
                        .w_full()
                        .flex_1()
                        .p(px(5.5))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text("refresh.rs")
                                .text_size(px(7.0))
                                .font_family(mono_font())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .truncate(),
                        )
                        .child(
                            text("+18  -4")
                                .text_size(px(6.8))
                                .font_family(mono_font())
                                .text_color(theme.success),
                        )
                        .child(
                            view()
                                .w_full()
                                .mt(px(2.0))
                                .flex_col()
                                .gap(px(2.5))
                                .child(bar(84.0, 2.2, with_alpha(theme.success, 0.58)))
                                .child(bar(66.0, 2.2, with_alpha(muted_fg, 0.30)))
                                .child(bar(72.0, 2.2, with_alpha(theme.danger, 0.50))),
                        ),
                )
                .into_element()
        }
    };

    let main_shell = if floating {
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .pt(px(5.5))
            .pr(px(5.5))
            .pb(px(5.5))
            .flex_row()
            .gap(px(4.5))
            .child(center_pane)
            .child(right_workbench)
    } else {
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex_row()
            .child(center_pane)
            .child(right_workbench)
    };

    let studio = view()
        .w_full()
        .h(px(286.0))
        .rounded(px(13.5))
        .bg(if floating { desk_bg } else { bg })
        .border_1()
        .border_color(frame_border)
        .shadow_md()
        .overflow_hidden()
        .flex_row()
        .child(left_nav)
        .child(main_shell);

    let tokens = [bg, sidebar, card, muted, sidebar_primary];
    let mut dots = view().flex_row().items_center().gap(px(6.0));
    for col in tokens {
        dots = dots.child(
            view()
                .size(px(14.5))
                .rounded_full()
                .bg(col)
                .border_1()
                .border_color(theme.card_border),
        );
    }

    let specimen = view()
        .w_full()
        .flex_col()
        .gap(px(9.0))
        .p(px(13.0))
        .rounded(px(12.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.card_border)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(sw.name.clone())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(4.5))
                        .px(px(8.0))
                        .py(px(2.5))
                        .rounded_full()
                        .bg(theme.status_pill_bg(theme.theme_accent()))
                        .child(
                            svg(if theme.dark {
                                icons::moon()
                            } else {
                                icons::sun()
                            })
                            .size(px(10.5))
                            .text_color(theme.theme_accent()),
                        )
                        .child(
                            text(mode_badge)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.theme_accent()),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(dots)
                .child(
                    text(format!("{surface_tag} · {sidebar_tag} · {close_badge}"))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(studio)
        .child(specimen)
        .into_element()
}

fn render_studio_session_list(
    locale: NshLocale,
    sidebar_accent: Hsla,
    sidebar_primary: Hsla,
    fg: Hsla,
    muted_fg: Hsla,
) -> View {
    view()
        .w_full()
        .flex_col()
        .gap(px(3.0))
        .child(
            view()
                .w_full()
                .px(px(3.0))
                .flex_row()
                .items_center()
                .gap(px(3.5))
                .child(svg(icons::folder()).size(px(7.5)).text_color(muted_fg))
                .child(
                    text("vibex")
                        .text_size(px(7.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(with_alpha(fg, 0.88)),
                ),
        )
        .child(
            view()
                .w_full()
                .px(px(4.5))
                .py(px(3.5))
                .rounded(px(5.0))
                .bg(sidebar_accent)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(view().size(px(4.5)).rounded_full().bg(sidebar_primary))
                .child(
                    text(locale.tr("Fix auth", "修复鉴权", "修復驗證"))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(7.2))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .truncate(),
                ),
        )
        .child(mini_session_row(
            "codex",
            locale.tr("API cache", "接口缓存", "介面快取"),
            fg,
            muted_fg,
        ))
        .child(mini_session_row(
            "gemini",
            locale.tr("UI tokens", "主题变量", "主題變數"),
            fg,
            muted_fg,
        ))
}

fn render_frosted_chip(enabled: bool, locale: NshLocale, accent: Hsla) -> Option<View> {
    enabled.then(|| {
        view()
            .w_full()
            .px(px(4.5))
            .py(px(2.5))
            .rounded(px(5.0))
            .bg(with_alpha(accent, 0.14))
            .items_center()
            .child(
                text(locale.tr("Frosted", "毛玻璃", "毛玻璃"))
                    .text_size(px(7.8))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent),
            )
    })
}

// ============================================================================
// Step 3 Showcase: Agent Readiness Ring, Constellation, Runtime & Gateway
// ============================================================================

fn render_readiness_ring(ready: usize, total: usize, theme: NshTheme) -> AnyElement {
    let ratio = if total == 0 {
        0.0
    } else {
        (ready as f32 / total as f32).clamp(0.0, 1.0)
    };
    let track = with_alpha(theme.fg_muted, 0.18);
    let fill = if ready > 0 {
        theme.success
    } else {
        theme.theme_accent()
    };

    view()
        .relative()
        .size(px(50.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            canvas(move || {
                let mut p = Painter::new();
                let c = 25.0;
                let r = 20.0;
                p = p
                    .stroke_color(track)
                    .line_width(px(3.6))
                    .begin_path()
                    .arc(c, c, r, 0.0, TAU)
                    .stroke();
                if ratio > 0.005 {
                    let start = -std::f32::consts::FRAC_PI_2;
                    p = p
                        .stroke_color(fill)
                        .line_width(px(3.8))
                        .line_cap(LineCap::Round)
                        .begin_path()
                        .arc(c, c, r, start, start + TAU * ratio)
                        .stroke();
                }
                p
            })
            .absolute()
            .inset_0(),
        )
        .child(svg(icons::cpu()).size(px(16.0)).text_color(if ready > 0 {
            theme.success
        } else {
            theme.theme_accent()
        }))
        .into_element()
}

fn render_agents_showcase(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    theme: NshTheme,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();
    let total = snap.total_agent_count.max(ECOSYSTEM_FALLBACK_IDS.len());
    let ready = snap.ready_agent_count;

    // 3x2 constellation grid with refined quiet hairlines
    let mut tiles: Vec<AnyElement> = if snap.agents.is_empty() {
        ECOSYSTEM_FALLBACK_IDS
            .iter()
            .map(|id| {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .items_center()
                    .gap(px(5.0))
                    .py(px(10.0))
                    .px(px(6.0))
                    .rounded(px(10.0))
                    .bg(theme.card_surface)
                    .child(icons::agent_brand_logo(
                        id,
                        false,
                        18.0,
                        with_alpha(theme.fg, 0.55),
                        theme.fg_muted,
                    ))
                    .child(
                        text(*id)
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .into_element()
            })
            .collect()
    } else {
        snap.agents
            .iter()
            .take(6)
            .map(|agent| {
                let is_ready = matches!(
                    agent.status,
                    OnboardingAgentStatus::Ready | OnboardingAgentStatus::Installed
                );
                let is_installing = agent.status == OnboardingAgentStatus::Installing;
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .items_center()
                    .gap(px(5.0))
                    .py(px(10.0))
                    .px(px(6.0))
                    .rounded(px(10.0))
                    .bg(if is_ready {
                        theme.canvas_bg
                    } else if is_installing {
                        theme.status_pill_bg(accent)
                    } else {
                        theme.card_surface
                    })
                    .border_1()
                    .border_color(if is_ready {
                        with_alpha(theme.success, 0.28)
                    } else if is_installing {
                        with_alpha(accent, 0.32)
                    } else {
                        theme.tile_border
                    })
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(icons::agent_brand_logo(
                                &agent.id,
                                false,
                                17.0,
                                if is_ready || is_installing {
                                    theme.fg
                                } else {
                                    with_alpha(theme.fg, 0.45)
                                },
                                theme.fg_muted,
                            ))
                            .children(
                                is_ready
                                    .then(|| view().size(px(5.0)).rounded_full().bg(theme.success)),
                            ),
                    )
                    .child(
                        text(agent.label.clone())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_ready || is_installing {
                                theme.fg
                            } else {
                                theme.fg_muted
                            })
                            .truncate(),
                    )
                    .into_element()
            })
            .collect()
    };

    let mut constellation = view().w_full().flex_col().gap(px(7.0));
    while !tiles.is_empty() {
        let take = tiles.len().min(3);
        let chunk: Vec<AnyElement> = tiles.drain(..take).collect();
        let missing = 3 - chunk.len();
        let mut row = view().w_full().flex_row().items_stretch().gap(px(7.0));
        for t in chunk {
            row = row.child(t);
        }
        for _ in 0..missing {
            row = row.child(view().flex_1().min_w(px(0.0)));
        }
        constellation = constellation.child(row);
    }

    let proxy_label = match snap.network_proxy.mode {
        NetworkProxyMode::System => locale.tr("System", "跟随系统", "跟隨系統"),
        NetworkProxyMode::Direct => locale.tr("Direct", "直连", "直連"),
        NetworkProxyMode::Custom => locale.tr("Custom", "自定义", "自訂"),
    };
    let proxy_for_edit = snap.network_proxy.clone();

    let provider_chip = |label: &'static str| {
        view()
            .px(px(6.5))
            .py(px(2.5))
            .rounded(px(5.5))
            .bg(theme.card_surface)
            .border_1()
            .border_color(theme.tile_border)
            .child(
                text(label)
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            )
    };

    view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(12.0))
                .p(px(15.0))
                .rounded(px(13.5))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.card_border)
                .shadow_sm()
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(4.0))
                                        .child(
                                            text(format!("{ready}"))
                                                .text_size(px(27.0))
                                                .line_height(px(31.0))
                                                .font_weight(FontWeight::BOLD)
                                                .tabular_nums()
                                                .text_color(if ready > 0 {
                                                    theme.fg
                                                } else {
                                                    theme.fg_muted
                                                }),
                                        )
                                        .child(
                                            text(format!("/ {total}"))
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .tabular_nums()
                                                .text_color(theme.fg_muted),
                                        ),
                                )
                                .child(
                                    text(locale.tr(
                                        "Agents detected & ready",
                                        "本机已就绪的编程 Agent",
                                        "本機已就緒的程式 Agent",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted),
                                ),
                        )
                        .child(render_readiness_ring(ready, total, theme)),
                )
                .child(constellation),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(9.0))
                .p(px(13.0))
                .rounded(px(13.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.card_border)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(icons::layers())
                                        .size(px(13.0))
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(locale.tr("Runtime", "运行环境", "執行環境"))
                                        .text_size(px(12.0))
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(
                            text(if snap.is_local_authority {
                                locale.tr("Local CLI & ACP", "本地 CLI / ACP", "本機 CLI / ACP")
                            } else {
                                locale.tr("Remote runtime", "远端主机", "遠端主機")
                            })
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        ),
                )
                .child(view().w_full().h(px(1.0)).bg(theme.divider_border))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(icons::plug())
                                        .size(px(13.0))
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(locale.tr("Network proxy", "网络代理", "網路代理"))
                                        .text_size(px(12.0))
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(proxy_label)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg),
                                )
                                .child(ghost_btn(
                                    locale.tr("Edit", "修改", "修改"),
                                    None,
                                    false,
                                    false,
                                    24.0,
                                    theme,
                                    move || ui.open_proxy_modal(&proxy_for_edit),
                                )),
                        ),
                ),
        )
        .child(
            // Visual Shared Providers -> Model Gateway -> 60+ Agents routing card
            view()
                .w_full()
                .p(px(13.0))
                .rounded(px(13.0))
                .bg(theme.tile_surface)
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
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.5))
                                .child(svg(icons::route()).size(px(13.0)).text_color(accent))
                                .child(
                                    text(locale.tr(
                                        "Shared Providers & Model Gateway",
                                        "共享供应商与本地模型网关",
                                        "共用供應商與本機模型閘道",
                                    ))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                                ),
                        )
                        .child(muted_pill("1x Config", false, theme)),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(5.0))
                        .child(provider_chip("Anthropic"))
                        .child(provider_chip("OpenAI"))
                        .child(provider_chip("Ollama"))
                        .child(
                            svg(icons::chevron_right())
                                .size(px(11.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            view()
                                .px(px(7.5))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .bg(theme.status_pill_bg(accent))
                                .child(
                                    text(locale.tr("All Agents", "全部 Agent", "全部 Agent"))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(accent),
                                ),
                        ),
                )
                .child(
                    text(locale.tr(
                        "Configure API keys once in Config Center to route models across every Agent & Helper AI.",
                        "在配置中心配置一次供应商密钥，即可通过本地网关统一路由至所有 Agent 与辅助 AI。",
                        "在設定中心設定一次供應商金鑰，即可透過本機閘道統一路由至所有 Agent 與輔助 AI。",
                    ))
                    .text_size(px(10.8))
                    .line_height(px(15.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .into_element()
}

// ============================================================================
// Step 4 Showcase: Flagship 3D Bot Stage + Polished Capability Previews
// ============================================================================

fn render_capabilities_showcase(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
) -> AnyElement {
    let locale = snap.locale;
    let bot_on = snap.bot_space_enabled;
    let comp_on = snap.computer_use_enabled;
    let speech_on = snap.speech_enabled;
    let wt_on = snap.worktree_default_enabled;

    let stage = dynamic(move || {
        let cap = ui.selected_capability.get();
        let (stage_card, status_on, caption_title, caption_body) = match cap {
            OnboardingCapabilityId::BotSpace => (
                render_cap_bot_3d_stage(locale, ui, avatar_clock, theme),
                bot_on,
                locale.tr(
                    "Living 3D companions, zero IDE clutter",
                    "灵动立体 3D 伙伴，告别冰冷命令行",
                    "靈動立體 3D 夥伴，告別冰冷命令列",
                ),
                locale.tr(
                    "Adopt personalized 3D Bots with long-term memory and routines. Chat naturally while they dispatch coding workers, collaborate in group rooms, or open Live Stage.",
                    "领养拥有专属人格与长期记忆的 3D AI 伙伴：日常自然对话即可在后台驱动编码 Worker、多 Bot 群聊协作、定时巡检，并按需拉起浏览器与桌面实时舞台。",
                    "領養擁有專屬人格與長期記憶的 3D AI 夥伴：日常自然對話即可於背景驅動編碼 Worker、多 Bot 群聊協作、定時巡檢，並依需求開啟瀏覽器與桌面即時舞台。",
                ),
            ),
            OnboardingCapabilityId::ComputerUse => (
                render_cap_computer_browser_preview(locale, theme),
                comp_on,
                locale.tr(
                    "Visual web & desktop automation",
                    "可视化的浏览器与桌面操控",
                    "視覺化的瀏覽器與桌面操控",
                ),
                locale.tr(
                    "Agents browse live apps inside the CDP panel and ask your explicit approval before clicking native desktop UI.",
                    "Agent 可在内置浏览器调试网页，执行桌面点击/输入前均经人工审批确认，随时一键急停。",
                    "Agent 可在內建瀏覽器除錯網頁，執行桌面點擊/輸入前均經人工審批確認，隨時一鍵急停。",
                ),
            ),
            OnboardingCapabilityId::VoiceInput => (
                render_cap_voice_preview(locale, theme),
                speech_on,
                locale.tr(
                    "Hands-free prompt dictation",
                    "高效自然语音输入",
                    "高效自然語音輸入",
                ),
                locale.tr(
                    "Speak architectural ideas directly into the composer using offline local models or your preferred STT endpoint.",
                    "直接口述复杂需求并实时转写至输入框，支持离线本地模型保护隐私或接入云端语音接口。",
                    "直接口述複雜需求並即時轉寫至輸入框，支援離線本機模型保護隱私或接入雲端語音介面。",
                ),
            ),
            OnboardingCapabilityId::Worktrees => (
                render_cap_worktree_preview(locale, theme),
                wt_on,
                locale.tr(
                    "Conflict-free parallel branches",
                    "零冲突并行分支工作区",
                    "零衝突並行分支工作區",
                ),
                locale.tr(
                    "Each Agent session gets an isolated Git worktree off your repo so multiple features progress simultaneously.",
                    "每个并发会话自动拥有独立 Git Worktree，互不覆盖未提交修改，随时一键合并或清理。",
                    "每個並發工作階段自動擁有獨立 Git Worktree，互不覆蓋未提交修改，隨時一鍵合併或清理。",
                ),
            ),
        };

        view()
            .w_full()
            .flex_col()
            .gap(px(13.0))
            .child(stage_card)
            .child(
                view()
                    .w_full()
                    .p(px(13.5))
                    .rounded(px(13.0))
                    .bg(theme.tile_surface)
                    .border_1()
                    .border_color(theme.card_border)
                    .flex_col()
                    .gap(px(5.5))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(caption_title)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                view()
                                    .px(px(7.5))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(if status_on {
                                        theme.status_pill_bg(theme.success)
                                    } else {
                                        theme.segmented_track(true)
                                    })
                                    .child(
                                        text(if status_on {
                                            locale.tr("Enabled", "已开启", "已開啟")
                                        } else {
                                            locale.tr("Off", "未开启", "未開啟")
                                        })
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(
                                            if status_on {
                                                theme.success
                                            } else {
                                                theme.fg_muted
                                            },
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        text(caption_body)
                            .w_full()
                            .text_size(px(11.2))
                            .line_height(px(16.5))
                            .text_color(theme.fg_muted),
                    ),
            )
            .into_element()
    });

    let ecosystem_pills = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .gap(px(6.0))
        .child(muted_pill(
            locale.tr("Embedded Browser", "内置浏览器", "內建瀏覽器"),
            false,
            theme,
        ))
        .child(muted_pill("MCP & Skills", false, theme))
        .child(muted_pill(
            locale.tr("Plugin Market", "插件市场", "外掛市場"),
            false,
            theme,
        ))
        .child(muted_pill(
            locale.tr("Repo Hub", "仓库中心", "倉庫中心"),
            false,
            theme,
        ));

    view()
        .w_full()
        .flex_col()
        .gap(px(13.0))
        .child(stage)
        .child(ecosystem_pills)
        .into_element()
}

/// Flagship interactive 3D volumetric Vibex Bot showcase stage:
/// - Centered 88px live 3D Bot hero (click to jump/cheer, drag to spin 360°)
/// - Flanked by 2 animated wing companions
/// - Clickable companion switcher pills + concrete Vibex Bot capability strip
fn render_cap_bot_3d_stage(
    locale: NshLocale,
    ui: OnboardingUiSignals,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
) -> AnyElement {
    let accent = theme.theme_accent();

    struct BotShowcaseEntry {
        preset_id: &'static str,
        color: BotAvatarColor,
        expression: BotExpressionState,
        left_preset: &'static str,
        left_color: BotAvatarColor,
        right_preset: &'static str,
        right_color: BotAvatarColor,
        pill_en: &'static str,
        pill_zh_cn: &'static str,
        pill_zh_tw: &'static str,
        role_en: &'static str,
        role_zh_cn: &'static str,
        role_zh_tw: &'static str,
    }

    const ROSTER: [BotShowcaseEntry; 3] = [
        BotShowcaseEntry {
            preset_id: "preset-orb",
            color: BotAvatarColor::Coral,
            expression: BotExpressionState::Idle,
            left_preset: "preset-kitty",
            left_color: BotAvatarColor::Amber,
            right_preset: "preset-cloud",
            right_color: BotAvatarColor::Sky,
            pill_en: "Orb",
            pill_zh_cn: "圆宝",
            pill_zh_tw: "圓寶",
            role_en: "Personal Lead · Memory & Workers",
            role_zh_cn: "首席伙伴 · 长期记忆与后台编码",
            role_zh_tw: "首席夥伴 · 長期記憶與背景編碼",
        },
        BotShowcaseEntry {
            preset_id: "preset-kitty",
            color: BotAvatarColor::Amber,
            expression: BotExpressionState::Working,
            left_preset: "preset-capsule",
            left_color: BotAvatarColor::Emerald,
            right_preset: "preset-sprout",
            right_color: BotAvatarColor::Teal,
            pill_en: "Kitty",
            pill_zh_cn: "橘子",
            pill_zh_tw: "橘子",
            role_en: "Code Reviewer · PR & Group Rooms",
            role_zh_cn: "细节审查 · PR 把关与群聊协同",
            role_zh_tw: "細節審查 · PR 把關與群聊協同",
        },
        BotShowcaseEntry {
            preset_id: "preset-cloud",
            color: BotAvatarColor::Sky,
            expression: BotExpressionState::Working,
            left_preset: "preset-orb",
            left_color: BotAvatarColor::Coral,
            right_preset: "preset-puppy",
            right_color: BotAvatarColor::Monochrome,
            pill_en: "Cloud",
            pill_zh_cn: "云朵",
            pill_zh_tw: "雲朵",
            role_en: "Ops Routine · Schedules & Peer Link",
            role_zh_cn: "静默运维 · 定时巡检与跨端互联",
            role_zh_tw: "靜默維運 · 定時巡檢與跨端互聯",
        },
    ];

    let troupe_body = dynamic(move || {
        let idx = ui.bot_showcase_preset.get() % ROSTER.len();
        let entry = &ROSTER[idx];

        let hero_bot = demo_bot_avatar(entry.preset_id, Some(entry.color));
        let left_bot = demo_bot_avatar(entry.left_preset, Some(entry.left_color));
        let right_bot = demo_bot_avatar(entry.right_preset, Some(entry.right_color));

        let mut pills_row = view()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0));
        for (i, item) in ROSTER.iter().enumerate() {
            let selected = i == idx;
            let pill_label = locale.tr(item.pill_en, item.pill_zh_cn, item.pill_zh_tw);
            pills_row = pills_row.child(
                button()
                    .on_press(move || {
                        ui.bot_showcase_preset.set(i);
                        avatar_clock.trigger_cheering();
                    })
                    .px(px(9.0))
                    .py(px(3.5))
                    .rounded_full()
                    .bg(if selected {
                        theme.status_pill_bg(accent)
                    } else {
                        theme.card_surface
                    })
                    .border_1()
                    .border_color(if selected {
                        with_alpha(accent, if theme.dark { 0.36 } else { 0.28 })
                    } else {
                        theme.tile_border
                    })
                    .transition_colors()
                    .duration(120.0)
                    .hover(move |s| s.bg(theme.card_hover_bg))
                    .child(
                        text(pill_label)
                            .text_size(px(10.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if selected { accent } else { theme.fg_secondary }),
                    ),
            );
        }

        view()
            .w_full()
            .flex_1()
            .flex_col()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                // 3-Bot volumetric 3D parade stage (frameless, crisp, interactive)
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(18.0))
                    .pt(px(6.0))
                    .child(view().opacity(0.76).child(bot_avatar_live_passive(
                        &format!("cap-bot-left-{idx}"),
                        &left_bot,
                        BotExpressionState::Idle,
                        48.0,
                        theme.dark,
                        false,
                        avatar_clock,
                    )))
                    .child(bot_avatar_live(
                        &format!("cap-bot-hero-{idx}"),
                        &hero_bot,
                        entry.expression,
                        92.0,
                        theme.dark,
                        entry.expression == BotExpressionState::Working,
                        avatar_clock,
                    ))
                    .child(view().opacity(0.76).child(bot_avatar_live_passive(
                        &format!("cap-bot-right-{idx}"),
                        &right_bot,
                        BotExpressionState::Working,
                        48.0,
                        theme.dark,
                        false,
                        avatar_clock,
                    ))),
            )
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr(entry.role_en, entry.role_zh_cn, entry.role_zh_tw))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(pills_row),
            )
            .into_element()
    });

    let cap_chip = |icon: nsh_core::element::ImageSrc, label: &'static str| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .px(px(6.0))
            .py(px(5.0))
            .rounded(px(7.5))
            .bg(theme.card_surface)
            .border_1()
            .border_color(theme.tile_border)
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.5))
            .child(svg(icon).size(px(10.5)).flex_shrink_0().text_color(accent))
            .child(
                text(label)
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary)
                    .truncate(),
            )
    };

    view()
        .w_full()
        .h(px(252.0))
        .rounded(px(13.5))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .p(px(13.0))
        .flex_col()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr(
                        "15 3D Bot silhouettes",
                        "15 款立体 3D Bot 形象",
                        "15 款立體 3D Bot 形象",
                    ))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr(
                        "Drag to spin · Click to pet",
                        "拖拽 360° 旋转 · 点击互动",
                        "拖曳 360° 旋轉 · 點擊互動",
                    ))
                    .text_size(px(9.8))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(troupe_body)
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(6.0))
                .child(cap_chip(
                    icons::sparkles(),
                    locale.tr("Memory", "长期记忆", "長期記憶"),
                ))
                .child(cap_chip(
                    icons::terminal(),
                    locale.tr("Workers", "后台编码", "背景編碼"),
                ))
                .child(cap_chip(
                    icons::network(),
                    locale.tr("Rooms & Link", "群聊互联", "群聊互聯"),
                )),
        )
        .into_element()
}

/// Authentic Embedded CDP Browser + Target-Anchored Computer Use Approval Stage.
fn render_cap_computer_browser_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let accent = theme.theme_accent();

    view()
        .w_full()
        .h(px(244.0))
        .rounded(px(13.5))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .flex_col()
        .child(
            // Browser address chrome
            view()
                .w_full()
                .px(px(10.0))
                .py(px(7.5))
                .bg(theme.card_surface)
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(svg(icons::globe()).size(px(12.0)).text_color(accent))
                .child(
                    view()
                        .flex_1()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(theme.canvas_bg)
                        .border_1()
                        .border_color(theme.tile_border)
                        .child(
                            text("http://localhost:3000/dashboard")
                                .text_size(px(9.5))
                                .font_family(mono_font())
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .px(px(5.5))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(theme.status_pill_bg(theme.success))
                        .child(
                            text("CDP")
                                .text_size(px(8.5))
                                .font_family(mono_font())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.success),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_1()
                .p(px(11.0))
                .flex_col()
                .justify_between()
                .gap(px(9.0))
                .child(
                    // Realistic mini web app preview with highlighted click target
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(locale.tr(
                                        "Release Readiness",
                                        "发布验证面板",
                                        "發佈驗證面板",
                                    ))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    // Highlighted target button about to be clicked
                                    view()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(theme.status_pill_bg(theme.warning))
                                        .border_1()
                                        .border_color(with_alpha(theme.warning, 0.55))
                                        .child(
                                            text(locale.tr("Run Suite", "运行测试", "執行測試"))
                                                .text_size(px(9.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.warning),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .gap(px(7.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .p(px(7.5))
                                        .rounded(px(8.0))
                                        .bg(theme.card_surface)
                                        .border_1()
                                        .border_color(theme.tile_border)
                                        .flex_col()
                                        .gap(px(2.5))
                                        .child(
                                            text("API p95")
                                                .text_size(px(8.5))
                                                .text_color(theme.fg_muted),
                                        )
                                        .child(
                                            text("42 ms")
                                                .text_size(px(11.5))
                                                .font_family(mono_font())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(accent),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .p(px(7.5))
                                        .rounded(px(8.0))
                                        .bg(theme.card_surface)
                                        .border_1()
                                        .border_color(theme.tile_border)
                                        .flex_col()
                                        .gap(px(2.5))
                                        .child(
                                            text(locale.tr("Checks", "测试通过", "測試通過"))
                                                .text_size(px(8.5))
                                                .text_color(theme.fg_muted),
                                        )
                                        .child(
                                            text("18 / 18")
                                                .text_size(px(11.5))
                                                .font_family(mono_font())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.success),
                                        ),
                                ),
                        ),
                )
                .child(
                    // Human-in-the-loop approval overlay
                    view()
                        .w_full()
                        .p(px(10.5))
                        .rounded(px(10.5))
                        .bg(theme.tile_surface)
                        .border_1()
                        .border_color(with_alpha(theme.warning, 0.36))
                        .shadow_sm()
                        .flex_col()
                        .gap(px(7.5))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(icons::shield_check())
                                        .size(px(13.0))
                                        .text_color(theme.warning),
                                )
                                .child(
                                    text(locale.tr(
                                        "Allow clicking \"Run Suite\"?",
                                        "允许点击桌面按钮「运行测试」？",
                                        "允許點擊桌面按鈕「執行測試」？",
                                    ))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(10.8))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(locale.tr(
                                        "Esc · Emergency stop",
                                        "Esc · 一键急停",
                                        "Esc · 一鍵急停",
                                    ))
                                    .text_size(px(9.8))
                                    .text_color(theme.fg_muted),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(5.5))
                                        .child(
                                            view()
                                                .px(px(8.5))
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .bg(theme.card_surface)
                                                .child(
                                                    text(locale.tr("Deny", "拒绝", "拒絕"))
                                                        .text_size(px(9.8))
                                                        .text_color(theme.fg_secondary),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .px(px(8.5))
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .bg(theme.primary)
                                                .child(
                                                    text(locale.tr("Allow", "允许", "允許"))
                                                        .text_size(px(9.8))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(vibex_nsh_ui::contrast_fg(
                                                            theme.primary,
                                                        )),
                                                ),
                                        ),
                                ),
                        ),
                ),
        )
        .into_element()
}

/// Authentic Composer Voice Dictation preview with gradient waveform and live
/// composer transcript surface.
fn render_cap_voice_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let wave_primary = theme.chart_color(1);
    let wave_accent = theme.theme_accent();
    let wave_soft = with_alpha(wave_primary, 0.30);

    let waveform = canvas(move || {
        let mut p = Painter::new();
        let heights: [f32; 25] = [
            8.0, 14.0, 22.0, 16.0, 30.0, 42.0, 26.0, 50.0, 38.0, 24.0, 46.0, 56.0, 44.0, 34.0,
            48.0, 28.0, 20.0, 36.0, 24.0, 16.0, 22.0, 14.0, 10.0, 12.0, 8.0,
        ];
        let mid_y = 34.0_f32;
        let grad = CanvasGradient::linear(point(px(40.0), px(0.0)), point(px(260.0), px(0.0)))
            .add_color_stop(percentage(0.0), wave_primary)
            .add_color_stop(percentage(1.0), wave_accent);

        for (i, h) in heights.iter().enumerate() {
            let x = 10.0 + i as f32 * 11.8;
            p = p
                .line_width(px(4.2))
                .line_cap(LineCap::Round)
                .begin_path()
                .move_to(x, mid_y - h * 0.5)
                .line_to(x, mid_y + h * 0.5);
            if (5..=17).contains(&i) {
                p = p.stroke_style(grad.clone()).stroke();
            } else {
                p = p.stroke_color(wave_soft).stroke();
            }
        }
        p
    })
    .w(px(302.0))
    .h(px(68.0));

    view()
        .w_full()
        .h(px(244.0))
        .rounded(px(13.5))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .p(px(14.0))
        .flex_col()
        .justify_between()
        .items_center()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(8.5))
                        .py(px(3.5))
                        .rounded_full()
                        .bg(theme.status_pill_bg(wave_primary))
                        .child(svg(icons::mic()).size(px(11.0)).text_color(wave_primary))
                        .child(
                            text(locale.tr("Listening · 0:06", "正在收音 · 0:06", "正在收音 · 0:06"))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(wave_primary),
                        ),
                )
                .child(muted_pill("Whisper · Local", false, theme)),
        )
        .child(waveform)
        .child(
            // Authentic miniature composer receiving live transcription
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(10.5))
                .bg(theme.input_bg)
                .border_1()
                .border_color(theme.card_border)
                .flex_col()
                .gap(px(7.0))
                .child(
                    text(locale.tr(
                        "“Create a worktree, add rate limiting to the model gateway, and run the integration suite.”",
                        "“开一个新分支，给模型网关加上限流保护，并把集成测试跑一遍。”",
                        "「開一個新分支，給模型閘道加上限流保護，並把整合測試跑一遍。」",
                    ))
                    .text_size(px(10.8))
                    .line_height(px(15.5))
                    .text_color(theme.fg),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(icons::agent_brand_logo(
                                    "claude",
                                    false,
                                    11.0,
                                    theme.fg,
                                    theme.fg_muted,
                                ))
                                .child(
                                    text("Claude Sonnet")
                                        .text_size(px(9.5))
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(
                            view()
                                .px(px(8.0))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(theme.primary)
                                .child(
                                    text(locale.tr("Send", "发送", "傳送"))
                                        .text_size(px(9.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(vibex_nsh_ui::contrast_fg(theme.primary)),
                                ),
                        ),
                ),
        )
        .into_element()
}

/// Precisely aligned Parallel Git Worktrees stage with repo header, clean
/// Bezier branch curves, diff stats, and live Agent badges.
fn render_cap_worktree_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let c_main = theme.fg_muted;
    let c1 = theme.info;
    let c2 = theme.success;
    let c3 = theme.chart_color(1);

    let branch_canvas = canvas(move || {
        let mut p = Painter::new();
        // Vertical trunk aligned under repo header
        p = p
            .stroke_color(with_alpha(c_main, 0.42))
            .line_width(px(2.0))
            .line_cap(LineCap::Round)
            .begin_path()
            .move_to(28.0, 42.0)
            .line_to(28.0, 206.0)
            .stroke();

        // Smooth forks aligned precisely to the 3 worktree row centers
        for (y, col) in [(76.0, c1), (138.0, c2), (200.0, c3)] {
            p = p
                .stroke_color(with_alpha(col, 0.80))
                .line_width(px(1.9))
                .begin_path()
                .move_to(28.0, y - 18.0)
                .bezier_curve_to(
                    point(px(28.0), px(y)),
                    point(px(46.0), px(y)),
                    point(px(64.0), px(y)),
                )
                .stroke();
            p = p
                .fill_color(col)
                .begin_path()
                .arc(28.0, y - 18.0, 3.4, 0.0, TAU)
                .fill();
        }
        p
    })
    .absolute()
    .inset_0();

    let worktree_card = |top: f32,
                         branch: &'static str,
                         agent: &'static str,
                         diff: &'static str,
                         badge: &'static str,
                         color: Hsla| {
        view()
            .absolute()
            .top(px(top))
            .left(px(64.0))
            .right(px(14.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(9.5))
            .bg(theme.tile_surface)
            .border_1()
            .border_color(theme.card_border)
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
                    .gap(px(7.5))
                    .child(icons::agent_brand_logo(
                        agent,
                        false,
                        14.0,
                        theme.fg,
                        theme.fg_muted,
                    ))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(1.5))
                            .child(
                                text(branch)
                                    .text_size(px(10.2))
                                    .font_family(mono_font())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(diff)
                                    .text_size(px(9.0))
                                    .font_family(mono_font())
                                    .text_color(theme.fg_muted),
                            ),
                    ),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .px(px(6.5))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(theme.status_pill_bg(color))
                    .child(
                        text(badge)
                            .text_size(px(9.2))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color),
                    ),
            )
    };

    view()
        .relative()
        .w_full()
        .h(px(244.0))
        .rounded(px(13.5))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .child(branch_canvas)
        .child(
            // Top repository header strip
            view()
                .w_full()
                .h(px(36.0))
                .px(px(12.0))
                .bg(theme.card_surface)
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::git_branch())
                                .size(px(11.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text("vibex · main")
                                .text_size(px(10.5))
                                .font_family(mono_font())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(muted_pill(
                    locale.tr("3 isolated worktrees", "3 个独立工作区", "3 個獨立工作區"),
                    false,
                    theme,
                )),
        )
        .child(worktree_card(
            54.0,
            "feat/oauth-pkce",
            "claude",
            "+48 -12 · auth.rs",
            locale.tr("Coding", "编码中", "編碼中"),
            c1,
        ))
        .child(worktree_card(
            116.0,
            "fix/query-cache",
            "codex",
            "+19 -4 · cache.rs",
            locale.tr("Testing", "测试中", "測試中"),
            c2,
        ))
        .child(worktree_card(
            178.0,
            "ui/theme-tokens",
            "gemini",
            "✓ 14 passed",
            locale.tr("Ready", "已就绪", "已就緒"),
            c3,
        ))
        .into_element()
}

// ============================================================================
// Step 5 Showcase: Destination Hero + Interactive Launchpad Summary
// ============================================================================

fn render_launchpad_showcase(
    snap: &OnboardingNshSnapshot,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

    let surface_tag = if snap.surface_style.is_floating_sheets() {
        locale.tr("Floating sheets", "悬浮纸张", "懸浮紙張")
    } else {
        locale.tr("Tiled", "平铺分栏", "平鋪分欄")
    };
    let appearance_val = format!("{} · {surface_tag}", snap.active_palette.name);

    let agents_val = if snap.ready_agent_count > 0 {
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

    let mut enabled_caps: Vec<&str> = Vec::new();
    if snap.bot_space_enabled {
        enabled_caps.push("Vibex Bot");
    }
    if snap.computer_use_enabled {
        enabled_caps.push(locale.tr("Computer", "电脑操控", "電腦操控"));
    }
    if snap.speech_enabled {
        enabled_caps.push(locale.tr("Voice", "语音", "語音"));
    }
    if snap.worktree_default_enabled {
        enabled_caps.push("Worktree");
    }
    let caps_val = if enabled_caps.is_empty() {
        locale.tr("Standard", "默认精简", "預設精簡").to_string()
    } else {
        enabled_caps.join(" · ")
    };

    let workspace_val = snap.selected_workspace_name.clone().unwrap_or_else(|| {
        locale
            .tr("Blank workbench", "空白工作台", "空白工作台")
            .to_string()
    });

    let import_count = match &snap.history {
        OnboardingHistorySnapshot::Ready {
            selected_sessions, ..
        } => *selected_sessions,
        _ => 0,
    };

    // Destination readiness hero banner (live 3D Bot when Bot Space is chosen)
    let hero_leading: AnyElement = match snap.launch_target {
        OnboardingLaunchTarget::BotSpace => {
            let bot = demo_bot_avatar("preset-orb", Some(BotAvatarColor::Coral));
            view()
                .size(px(42.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(bot_avatar_live_passive(
                    "launchpad-bot-emblem",
                    &bot,
                    BotExpressionState::Idle,
                    40.0,
                    theme.dark,
                    false,
                    avatar_clock,
                ))
                .into_element()
        }
        OnboardingLaunchTarget::Workbench => view()
            .size(px(38.0))
            .rounded(px(10.0))
            .flex_shrink_0()
            .bg(theme.status_pill_bg(accent))
            .items_center()
            .justify_center()
            .child(svg(icons::monitor()).size(px(18.0)).text_color(accent))
            .into_element(),
        OnboardingLaunchTarget::ConfigCenter => view()
            .size(px(38.0))
            .rounded(px(10.0))
            .flex_shrink_0()
            .bg(theme.status_pill_bg(accent))
            .items_center()
            .justify_center()
            .child(
                svg(icons::codicon_extensions())
                    .size(px(18.0))
                    .text_color(accent),
            )
            .into_element(),
    };

    let (hero_title, hero_sub) = match snap.launch_target {
        OnboardingLaunchTarget::Workbench => (
            locale.tr(
                "Entering Projects Workbench",
                "即将进入项目工作台",
                "即將進入專案工作台",
            ),
            locale.tr(
                "Multi-agent timeline, Git changes & terminal ready",
                "多 Agent 对话流、Git 变更与终端已就绪",
                "多 Agent 對話流、Git 變更與終端已就緒",
            ),
        ),
        OnboardingLaunchTarget::BotSpace => (
            locale.tr(
                "Entering Vibex Bot Space",
                "即将进入 Vibex Bot 空间",
                "即將進入 Vibex Bot 空間",
            ),
            locale.tr(
                "Adopt your first 3D AI companion right away",
                "立即领养你的第一位立体 3D AI 伙伴",
                "立即領養你的第一位立體 3D AI 夥伴",
            ),
        ),
        OnboardingLaunchTarget::ConfigCenter => (
            locale.tr(
                "Opening Config Center",
                "即将进入供应商与插件中心",
                "即將進入供應商與外掛中心",
            ),
            locale.tr(
                "Configure shared providers, MCP servers & plugins",
                "一站式配置共享模型供应商、MCP 与插件市场",
                "一站式設定共用模型供應商、MCP 與外掛市場",
            ),
        ),
    };

    let destination_banner = view()
        .w_full()
        .p(px(13.0))
        .rounded(px(13.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(hero_leading)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.5))
                .child(
                    text(hero_title)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(hero_sub)
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    let b_app = bridge.clone();
    let b_agents = bridge.clone();
    let b_caps = bridge;

    let summary_card = view()
        .w_full()
        .p(px(14.5))
        .rounded(px(13.5))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.card_border)
        .shadow_sm()
        .flex_col()
        .gap(px(8.5))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Your setup", "你的配置一览", "你的設定一覽"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Click any row to edit",
                        "点击任意项可返回调整",
                        "點擊任意項可返回調整",
                    ))
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(summary_jump_row(
            locale.tr("Theme & layout", "外观与布局", "外觀與佈局"),
            appearance_val,
            view()
                .w(px(15.0))
                .h(px(11.0))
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
                )
                .into_element(),
            theme,
            move || b_app.send(OnboardingNshCommand::SetStep(OnboardingNshStep::Appearance)),
        ))
        .child(summary_jump_row(
            locale.tr("Coding Agents", "编程 Agent", "程式 Agent"),
            agents_val,
            view()
                .size(px(7.0))
                .rounded_full()
                .bg(if snap.ready_agent_count > 0 {
                    theme.success
                } else {
                    with_alpha(theme.fg_muted, 0.45)
                })
                .into_element(),
            theme,
            move || b_agents.send(OnboardingNshCommand::SetStep(OnboardingNshStep::Agents)),
        ))
        .child(summary_jump_row(
            locale.tr("Capabilities", "进阶能力", "進階能力"),
            caps_val,
            svg(icons::sparkles())
                .size(px(13.0))
                .text_color(accent)
                .into_element(),
            theme,
            move || {
                b_caps.send(OnboardingNshCommand::SetStep(
                    OnboardingNshStep::Capabilities,
                ))
            },
        ))
        .child(
            view()
                .w_full()
                .px(px(11.0))
                .py(px(9.0))
                .rounded(px(9.5))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.tile_border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::folder())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("Workspace", "工作区", "工作區"))
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    text(workspace_val)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );

    let mut queued = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    let mut has_queued = false;

    if import_count > 0 {
        has_queued = true;
        let label = locale.tr_fmt(
            "Import {count}",
            "导入 {count} 条历史",
            "匯入 {count} 筆歷史",
            &[("count", import_count.to_string())],
        );
        queued = queued.child(queued_action_pill(icons::import(), label, accent, theme));
    }

    if snap.open_pairing_after_finish {
        has_queued = true;
        queued = queued.child(queued_action_pill(
            icons::smartphone(),
            locale
                .tr("Open QR pairing", "打开扫码配对", "開啟掃碼配對")
                .to_string(),
            accent,
            theme,
        ));
    }

    let mut col = view()
        .w_full()
        .flex_col()
        .gap(px(11.0))
        .child(destination_banner)
        .child(summary_card);
    if has_queued {
        col = col.child(queued);
    }
    col = col.child(
        text(locale.tr(
            "Everything stays editable anytime in Settings or Config Center.",
            "所有偏好之后都可以随时在设置与配置中心中修改。",
            "所有偏好之後都可以隨時於設定與設定中心中修改。",
        ))
        .w_full()
        .text_size(px(11.2))
        .line_height(px(16.5))
        .text_color(theme.fg_muted),
    );

    col.into_element()
}

fn summary_jump_row(
    label: &'static str,
    value: String,
    leading: AnyElement,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .on_press(on_press)
        .w_full()
        .px(px(11.0))
        .py(px(9.0))
        .rounded(px(9.5))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.tile_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(theme.card_hover_bg))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(leading)
                .child(text(label).text_size(px(12.0)).text_color(theme.fg_muted)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(5.0))
                .child(
                    text(value)
                        .text_size(px(11.8))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                ),
        )
        .into_element()
}

fn queued_action_pill(
    icon: nsh_core::element::ImageSrc,
    label: String,
    accent: Hsla,
    theme: NshTheme,
) -> View {
    view()
        .px(px(9.0))
        .py(px(4.0))
        .rounded_full()
        .bg(theme.status_pill_bg(accent))
        .border_1()
        .border_color(with_alpha(accent, 0.24))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(svg(icon).size(px(11.5)).text_color(accent))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent),
        )
}
