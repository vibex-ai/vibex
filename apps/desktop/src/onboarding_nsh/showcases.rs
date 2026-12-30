//! Rich interactive right-hand showcase previews for each of the five NSH
//! Onboarding steps, featuring live themed mini-interfaces, hardware-accelerated
//! NSH `canvas(...)` illustrations, and a 60+ Agent ecosystem marquee.

use std::f32::consts::TAU;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec, PlaybackDirection},
    canvas::LineCap,
    prelude::*,
};
use vibex_core::USER_VISIBLE_AGENT_IDS;
use vibex_desktop_model::{CloseBehavior, NetworkProxyMode, ThemeMode as ModelThemeMode};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, ghost_btn, icons, mix_hsla, muted_pill, segmented_control,
    with_alpha,
};

use super::{
    OnboardingCapabilityId, OnboardingHistorySnapshot, OnboardingLaunchTarget, OnboardingNshBridge,
    OnboardingNshCommand, OnboardingNshSnapshot, OnboardingNshStep, OnboardingUiSignals,
    WelcomeShowcaseTab, sw_color,
};
use crate::onboarding::OnboardingAgentStatus;

const WELCOME_STAGE_HEIGHT: f32 = 258.0;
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

/// Renders the right-hand contrast showcase pane paired with the current step.
pub(crate) fn render_showcase_pane(
    snap: &OnboardingNshSnapshot,
    width: f32,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    showcase_motion: Motion,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let pane_bg = mix_hsla(
        theme.canvas_bg,
        theme.surface_card,
        if theme.dark { 0.86 } else { 0.94 },
    );

    let step_accent = match snap.step {
        OnboardingNshStep::Welcome => theme.theme_accent(),
        OnboardingNshStep::Appearance => sw_color(snap.active_palette.sidebar_primary),
        OnboardingNshStep::Agents => theme.info,
        OnboardingNshStep::Capabilities => theme.chart_color(1),
        OnboardingNshStep::Launchpad => theme.success,
    };

    let glow = with_alpha(step_accent, if theme.dark { 0.12 } else { 0.075 });
    let dot_col = with_alpha(theme.fg_muted, if theme.dark { 0.10 } else { 0.085 });
    let pane_w = width;

    let ambient = canvas(move || {
        let mut p = Painter::new();
        for (r, mul) in [(220.0, 0.35), (140.0, 0.55), (75.0, 0.85)] {
            p = p
                .fill_color(with_alpha(glow, glow.a * mul))
                .begin_path()
                .arc(pane_w * 0.82, 70.0, r, 0.0, TAU)
                .fill();
        }
        p = p.fill_color(dot_col);
        let spacing = 22.0_f32;
        let mut y = 14.0;
        while y < 680.0 {
            let mut x = 14.0;
            while x < pane_w {
                p = p.begin_path().arc(x, y, 0.85, 0.0, TAU).fill();
                x += spacing;
            }
            y += spacing;
        }
        p
    })
    .absolute()
    .inset_0()
    .pointer_events(PointerEvents::None);

    let inner = match snap.step {
        OnboardingNshStep::Welcome => render_welcome_showcase(snap, pane_bg, theme, bridge),
        OnboardingNshStep::Appearance => render_appearance_showcase(snap, theme),
        OnboardingNshStep::Agents => render_agents_showcase(snap, ui, theme),
        OnboardingNshStep::Capabilities => render_capabilities_showcase(snap, ui, theme),
        OnboardingNshStep::Launchpad => render_launchpad_showcase(snap, theme, bridge),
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
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let active = snap.welcome_tab;

    let preview = match active {
        WelcomeShowcaseTab::Workbench => render_mini_workbench_stage(snap, theme),
        WelcomeShowcaseTab::BotSpace => render_mini_bot_space_stage(locale, theme),
        WelcomeShowcaseTab::Mobile => render_mini_mobile_stage(locale, theme),
        WelcomeShowcaseTab::Tui => render_mini_tui_stage(locale, theme),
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
                        .font_family(SharedString::from("monospace"))
                        .text_color(with_alpha(theme.fg_muted, 0.78)),
                ),
        )
        .child(render_agent_marquee_strip(pane_bg, false, theme));

    view()
        .size_full()
        .flex_col()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_1()
                .flex_col()
                .justify_center()
                .gap(px(12.0))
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

fn render_mini_workbench_stage(snap: &OnboardingNshSnapshot, theme: NshTheme) -> AnyElement {
    let locale = snap.locale;
    let sw = &snap.active_palette;
    let bg = sw_color(sw.background);
    let sidebar = sw_color(sw.sidebar);
    let sidebar_accent = sw_color(sw.sidebar_accent);
    let card = sw_color(sw.card);
    let border = sw_color(sw.border);
    let primary = sw_color(sw.primary);
    let primary_fg = sw_color(sw.primary_fg);
    let fg = sw_color(sw.fg);
    let muted_fg = sw_color(sw.muted_fg);
    let accent = theme.theme_accent();

    view()
        .w_full()
        .h_full()
        .rounded(px(13.0))
        .bg(bg)
        .border_1()
        .border_color(with_alpha(border, if theme.dark { 0.78 } else { 0.92 }))
        .shadow_md()
        .overflow_hidden()
        .flex_row()
        .child(
            // Left full-height sidebar with Projects | Bots pill
            view()
                .w(px(86.0))
                .h_full()
                .flex_shrink_0()
                .bg(sidebar)
                .border_r_1()
                .border_color(with_alpha(border, 0.65))
                .p(px(7.0))
                .flex_col()
                .gap(px(7.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .child(
                            view()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.36)),
                        )
                        .child(
                            view()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.26)),
                        )
                        .child(
                            view()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(with_alpha(muted_fg, 0.18)),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(17.0))
                        .p(px(2.0))
                        .rounded(px(5.5))
                        .bg(with_alpha(fg, if theme.dark { 0.08 } else { 0.06 }))
                        .flex_row()
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_1()
                                .h_full()
                                .rounded(px(4.0))
                                .bg(bg)
                                .items_center()
                                .justify_center()
                                .child(bar(65.0, 2.5, with_alpha(fg, 0.75))),
                        )
                        .child(
                            view()
                                .flex_1()
                                .h_full()
                                .items_center()
                                .justify_center()
                                .child(bar(55.0, 2.5, with_alpha(muted_fg, 0.45))),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(5.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(sidebar_accent)
                        .flex_row()
                        .items_center()
                        .gap(px(4.5))
                        .child(view().size(px(5.5)).rounded_full().bg(theme.success))
                        .child(bar(74.0, 3.0, with_alpha(fg, 0.72))),
                )
                .child(bar(78.0, 2.8, with_alpha(muted_fg, 0.34)))
                .child(bar(60.0, 2.8, with_alpha(muted_fg, 0.28)))
                .child(bar(84.0, 2.8, with_alpha(muted_fg, 0.24)))
                .child(view().flex_1())
                .child(
                    view()
                        .w_full()
                        .h(px(16.0))
                        .rounded(px(5.0))
                        .bg(with_alpha(card, 0.85))
                        .px(px(5.0))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(view().size(px(5.0)).rounded_full().bg(accent))
                        .child(bar(62.0, 2.5, with_alpha(muted_fg, 0.48))),
                ),
        )
        .child(
            // Center session timeline + composer
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_col()
                .justify_between()
                .p(px(9.0))
                .gap(px(7.0))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            view().w_full().flex_row().justify_end().child(
                                view()
                                    .w(pct(70.0))
                                    .p(px(6.5))
                                    .rounded(px(8.0))
                                    .bg(sidebar_accent)
                                    .child(bar(84.0, 3.0, with_alpha(fg, 0.65))),
                            ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    svg(icons::check_circle())
                                        .size(px(10.0))
                                        .text_color(theme.success),
                                )
                                .child(
                                    text(locale.tr("Worked for 12s", "工作了 12s", "工作了 12s"))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(muted_fg),
                                ),
                        )
                        .child(
                            // Diff preview card
                            view()
                                .w_full()
                                .rounded(px(8.0))
                                .bg(card)
                                .border_1()
                                .border_color(with_alpha(border, 0.72))
                                .p(px(7.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            text("auth_guard.rs")
                                                .text_size(px(9.0))
                                                .font_family(SharedString::from("monospace"))
                                                .text_color(with_alpha(fg, 0.80)),
                                        )
                                        .child(
                                            text("+18  -4")
                                                .text_size(px(8.5))
                                                .font_family(SharedString::from("monospace"))
                                                .text_color(theme.success),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .px(px(5.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(with_alpha(theme.danger, 0.14))
                                        .child(bar(58.0, 2.5, with_alpha(theme.danger, 0.75))),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .px(px(5.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(with_alpha(theme.success, 0.15))
                                        .child(bar(78.0, 2.5, with_alpha(theme.success, 0.85))),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .px(px(5.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(with_alpha(theme.success, 0.15))
                                        .child(bar(64.0, 2.5, with_alpha(theme.success, 0.78))),
                                ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(8.5))
                        .bg(card)
                        .border_1()
                        .border_color(with_alpha(border, 0.82))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(icons::agent_brand_logo("claude", false, 11.0, fg, muted_fg))
                                .child(bar(48.0, 3.0, with_alpha(muted_fg, 0.42))),
                        )
                        .child(
                            view()
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(primary)
                                .child(
                                    text(locale.tr("Send", "发送", "傳送"))
                                        .text_size(px(8.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(primary_fg),
                                ),
                        ),
                ),
        )
        .child(
            // Right compact Files / Git / Terminal rail
            view()
                .w(px(74.0))
                .h_full()
                .flex_shrink_0()
                .bg(sidebar)
                .border_l_1()
                .border_color(with_alpha(border, 0.65))
                .p(px(7.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(svg(icons::folder()).size(px(9.5)).text_color(accent))
                        .child(svg(icons::git_branch()).size(px(9.5)).text_color(muted_fg))
                        .child(svg(icons::terminal()).size(px(9.5)).text_color(muted_fg)),
                )
                .child(bar(84.0, 2.5, with_alpha(fg, 0.50)))
                .child(
                    view()
                        .pl(px(6.0))
                        .child(bar(78.0, 2.5, with_alpha(accent, 0.72))),
                )
                .child(
                    view()
                        .pl(px(6.0))
                        .child(bar(64.0, 2.5, with_alpha(muted_fg, 0.36))),
                )
                .child(
                    view()
                        .pl(px(6.0))
                        .child(bar(70.0, 2.5, with_alpha(muted_fg, 0.30))),
                )
                .child(view().flex_1())
                .child(
                    view()
                        .w_full()
                        .h(px(46.0))
                        .rounded(px(6.0))
                        .bg(bg)
                        .border_1()
                        .border_color(with_alpha(border, 0.6))
                        .p(px(5.0))
                        .flex_col()
                        .gap(px(3.5))
                        .child(bar(56.0, 2.2, with_alpha(theme.success, 0.75)))
                        .child(bar(80.0, 2.2, with_alpha(muted_fg, 0.42)))
                        .child(bar(44.0, 2.2, with_alpha(muted_fg, 0.32))),
                ),
        )
        .into_element()
}

fn render_mini_bot_space_stage(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let accent = theme.theme_accent();
    let bot_c1 = theme.info;
    let bot_c2 = theme.chart_color(1);
    let bot_c3 = theme.success;

    view()
        .w_full()
        .h_full()
        .rounded(px(13.0))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .flex_row()
        .child(
            // Bot roster column
            view()
                .w(px(96.0))
                .h_full()
                .flex_shrink_0()
                .bg(theme.sidebar_bg)
                .border_r_1()
                .border_color(theme.divider_border)
                .p(px(8.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr("Bot Team", "Bot 团队", "Bot 團隊"))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                )
                .child(render_mini_bot_row(
                    locale.tr("Architect", "架构师", "架構師"),
                    bot_c1,
                    true,
                    theme,
                ))
                .child(render_mini_bot_row(
                    locale.tr("Reviewer", "审查官", "審查官"),
                    bot_c2,
                    false,
                    theme,
                ))
                .child(render_mini_bot_row(
                    locale.tr("Ops Bot", "运维助手", "維運助手"),
                    bot_c3,
                    false,
                    theme,
                ))
                .child(view().flex_1())
                .child(
                    view()
                        .w_full()
                        .px(px(6.0))
                        .py(px(4.5))
                        .rounded(px(6.0))
                        .bg(theme.status_pill_bg(theme.info))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(view().size(px(5.0)).rounded_full().bg(theme.info))
                        .child(
                            text(locale.tr("Peer Link", "Bot 互联", "Bot 互聯"))
                                .text_size(px(9.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.info),
                        ),
                ),
        )
        .child(
            // Center Bot thread + Live Stage card
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .p(px(10.0))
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
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(svg(icons::bot()).size(px(11.5)).text_color(bot_c1))
                                .child(
                                    text(locale.tr("Live Stage", "实时舞台", "即時舞台"))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap(px(4.0))
                                .child(muted_pill(
                                    locale.tr("Browser", "浏览器", "瀏覽器"),
                                    false,
                                    theme,
                                ))
                                .child(muted_pill(
                                    locale.tr("Workflow", "工作流", "工作流"),
                                    false,
                                    theme,
                                )),
                        ),
                )
                .child(
                    // Mini DAG collaboration card
                    view()
                        .w_full()
                        .flex_1()
                        .rounded(px(10.0))
                        .bg(theme.card_surface)
                        .border_1()
                        .border_color(theme.card_border)
                        .p(px(9.0))
                        .flex_col()
                        .justify_between()
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    view()
                                        .px(px(6.5))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(theme.status_pill_bg(bot_c2))
                                        .child(
                                            text("@Reviewer")
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bot_c2),
                                        ),
                                )
                                .child(
                                    text(locale.tr(
                                        "Verifying PR #42",
                                        "正在验证 PR #42",
                                        "正在驗證 PR #42",
                                    ))
                                    .text_size(px(10.0))
                                    .text_color(theme.fg_secondary)
                                    .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(mini_pipeline_node("Claude", theme.success, theme))
                                .child(view().w(px(14.0)).h(px(1.5)).bg(theme.success))
                                .child(mini_pipeline_node("Codex", accent, theme))
                                .child(view().w(px(14.0)).h(px(1.5)).bg(theme.divider_border))
                                .child(mini_pipeline_node("QA", theme.fg_muted, theme)),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(bar(56.0, 3.0, with_alpha(theme.fg_muted, 0.42)))
                                .child(
                                    text(locale.tr("2/3 steps", "2/3 步骤", "2/3 步驟"))
                                        .text_size(px(9.5))
                                        .tabular_nums()
                                        .text_color(theme.success),
                                ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(6.5))
                        .rounded(px(8.0))
                        .bg(theme.tile_surface)
                        .border_1()
                        .border_color(theme.tile_border)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr(
                                "Needs you · Approve deploy",
                                "待确认 · 审批部署操作",
                                "待確認 · 審批部署操作",
                            ))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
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
                                        .text_size(px(9.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(vibex_nsh_ui::contrast_fg(theme.primary)),
                                ),
                        ),
                ),
        )
        .into_element()
}

fn render_mini_bot_row(name: &'static str, color: Hsla, active: bool, theme: NshTheme) -> View {
    view()
        .w_full()
        .px(px(6.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(if active {
            theme.card_surface
        } else {
            with_alpha(theme.canvas_bg, 0.0)
        })
        .flex_row()
        .items_center()
        .gap(px(5.5))
        .child(
            view()
                .size(px(16.0))
                .rounded_full()
                .bg(theme.status_pill_bg(color))
                .items_center()
                .justify_center()
                .child(view().size(px(6.0)).rounded_full().bg(color)),
        )
        .child(
            text(name)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(10.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { theme.fg } else { theme.fg_secondary })
                .truncate(),
        )
}

fn mini_pipeline_node(label: &'static str, dot_color: Hsla, theme: NshTheme) -> View {
    view()
        .flex_1()
        .px(px(6.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(with_alpha(dot_color, 0.35))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .child(view().size(px(5.5)).rounded_full().bg(dot_color))
        .child(
            text(label)
                .text_size(px(9.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        )
}

fn render_mini_mobile_stage(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let accent = theme.theme_accent();

    view()
        .w(px(186.0))
        .h_full()
        .rounded(px(26.0))
        .bg(theme.canvas_bg)
        .border_2()
        .border_color(with_alpha(theme.fg, if theme.dark { 0.16 } else { 0.18 }))
        .shadow_lg()
        .p(px(10.0))
        .flex_col()
        .justify_between()
        .child(
            // Dynamic pill notch + encrypted header
            view()
                .w_full()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .w(px(44.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(with_alpha(theme.fg, 0.18)),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text("Vibex Mobile")
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(theme.status_pill_bg(theme.success))
                                .child(
                                    text("E2EE")
                                        .text_size(px(8.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.success),
                                ),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(7.0))
                .child(
                    view()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(10.0))
                        .bg(theme.card_surface)
                        .flex_col()
                        .gap(px(4.5))
                        .child(bar(78.0, 3.0, with_alpha(theme.fg, 0.65)))
                        .child(bar(60.0, 2.8, with_alpha(theme.fg_muted, 0.45))),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(10.0))
                        .bg(theme.status_pill_bg(accent))
                        .border_1()
                        .border_color(with_alpha(accent, 0.32))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("Run cargo test?", "允许执行测试？", "允許執行測試？"))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .gap(px(5.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .h(px(20.0))
                                        .rounded(px(6.0))
                                        .bg(theme.primary)
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(locale.tr("Allow", "允许", "允許"))
                                                .text_size(px(9.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(vibex_nsh_ui::contrast_fg(
                                                    theme.primary,
                                                )),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .h(px(20.0))
                                        .rounded(px(6.0))
                                        .bg(theme.tile_surface)
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(locale.tr("Deny", "拒绝", "拒絕"))
                                                .text_size(px(9.0))
                                                .text_color(theme.fg_secondary),
                                        ),
                                ),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(24.0))
                .px(px(8.0))
                .rounded_full()
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(bar(52.0, 2.8, with_alpha(theme.fg_muted, 0.38)))
                .child(
                    view()
                        .size(px(15.0))
                        .rounded_full()
                        .bg(accent)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::arrow_up())
                                .size(px(9.0))
                                .text_color(vibex_nsh_ui::contrast_fg(accent)),
                        ),
                ),
        )
        .into_element()
}

fn render_mini_tui_stage(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let mono = SharedString::from("monospace");
    let term_bg = if theme.dark {
        mix_hsla(theme.canvas_bg, theme.fg, 0.015)
    } else {
        mix_hsla(theme.canvas_bg, theme.fg, 0.03)
    };

    view()
        .w_full()
        .h_full()
        .rounded(px(13.0))
        .bg(term_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .flex_col()
        .justify_between()
        .child(
            view()
                .w_full()
                .px(px(11.0))
                .py(px(8.0))
                .bg(theme.card_surface)
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("vibex-tui · ssh://dev-box")
                        .text_size(px(10.0))
                        .font_family(mono.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text("14 ms")
                        .text_size(px(9.5))
                        .font_family(mono.clone())
                        .text_color(theme.success),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_1()
                .p(px(11.0))
                .flex_col()
                .gap(px(6.5))
                .child(
                    text("> refactor auth middleware & run tests")
                        .text_size(px(10.0))
                        .font_family(mono.clone())
                        .text_color(theme.theme_accent()),
                )
                .child(
                    text("● read  src/auth/session.rs")
                        .text_size(px(9.5))
                        .font_family(mono.clone())
                        .text_color(theme.fg_muted),
                )
                .child(
                    text("● edit  src/auth/guard.rs (+24 -6)")
                        .text_size(px(9.5))
                        .font_family(mono.clone())
                        .text_color(theme.success),
                )
                .child(
                    text("● exec  cargo test -p auth")
                        .text_size(px(9.5))
                        .font_family(mono.clone())
                        .text_color(theme.warning),
                )
                .child(
                    text("✓ 14 passed in 0.42s")
                        .text_size(px(10.0))
                        .font_family(mono.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.success),
                ),
        )
        .child(
            view()
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .bg(theme.card_surface)
                .border_t_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("NORMAL", "就绪", "就緒"))
                        .text_size(px(9.5))
                        .font_family(mono.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.theme_accent()),
                )
                .child(
                    text("Ctrl+K Cmd · Tab Agent · Esc Cancel")
                        .text_size(px(9.0))
                        .font_family(mono)
                        .text_color(theme.fg_muted),
                ),
        )
        .into_element()
}

/// Smooth continuous UI-thread Agent logo marquee across bundled `vibex-brands`.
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

    // Crisp left/right edge fade curtains matching host surface.
    view()
        .relative()
        .w_full()
        .overflow_hidden()
        .py(px(1.0))
        .child(rows)
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .left(px(0.0))
                .w(px(16.0))
                .bg(with_alpha(fade_bg, 0.72))
                .pointer_events(PointerEvents::None),
        )
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .right(px(0.0))
                .w(px(16.0))
                .bg(with_alpha(fade_bg, 0.72))
                .pointer_events(PointerEvents::None),
        )
        .into_element()
}

// ============================================================================
// Step 2 Showcase: Live Themed Workbench Studio + Palette Specimen
// ============================================================================

fn render_appearance_showcase(snap: &OnboardingNshSnapshot, theme: NshTheme) -> AnyElement {
    let locale = snap.locale;
    let sw = &snap.active_palette;
    let bg = sw_color(sw.background);
    let sidebar = sw_color(sw.sidebar);
    let sidebar_accent = sw_color(sw.sidebar_accent);
    let sidebar_primary = sw_color(sw.sidebar_primary);
    let card = sw_color(sw.card);
    let muted = sw_color(sw.muted);
    let border = sw_color(sw.border);
    let primary = sw_color(sw.primary);
    let primary_fg = sw_color(sw.primary_fg);
    let fg = sw_color(sw.fg);
    let muted_fg = sw_color(sw.muted_fg);

    let sidebar_display_bg = if snap.sidebar_frosted_glass {
        mix_hsla(
            sidebar,
            sidebar_primary,
            if theme.dark { 0.14 } else { 0.08 },
        )
    } else {
        sidebar
    };

    let mode_badge = match snap.theme_mode {
        ModelThemeMode::System => locale.tr("System", "跟随系统", "跟隨系統"),
        ModelThemeMode::Light => locale.tr("Light", "浅色", "淺色"),
        ModelThemeMode::Dark => locale.tr("Dark", "深色", "深色"),
    };
    let close_badge = match snap.close_behavior {
        CloseBehavior::RunInBackground => locale.tr("Tray background", "后台常驻", "背景常駐"),
        CloseBehavior::Quit => locale.tr("Quit on close", "关闭退出", "關閉結束"),
    };

    let studio =
        view()
            .w_full()
            .rounded(px(14.0))
            .bg(bg)
            .border_1()
            .border_color(with_alpha(border, if theme.dark { 0.78 } else { 0.92 }))
            .shadow_md()
            .overflow_hidden()
            .flex_col()
            .child(
                view()
                    .w_full()
                    .h(px(28.0))
                    .px(px(10.0))
                    .bg(sidebar_display_bg)
                    .border_b_1()
                    .border_color(with_alpha(border, 0.65))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.5))
                            .child(
                                view()
                                    .size(px(6.5))
                                    .rounded_full()
                                    .bg(with_alpha(muted_fg, 0.34)),
                            )
                            .child(
                                view()
                                    .size(px(6.5))
                                    .rounded_full()
                                    .bg(with_alpha(muted_fg, 0.25)),
                            )
                            .child(
                                view()
                                    .size(px(6.5))
                                    .rounded_full()
                                    .bg(with_alpha(muted_fg, 0.18)),
                            ),
                    )
                    .child(
                        view()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(bg)
                            .border_1()
                            .border_color(with_alpha(border, 0.55))
                            .child(
                                text(sw.name.clone())
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(with_alpha(fg, 0.88)),
                            ),
                    )
                    .child(view().w(px(24.0))),
            )
            .child(
                view()
                    .w_full()
                    .h(px(258.0))
                    .flex_row()
                    .child(
                        view()
                            .w(px(88.0))
                            .h_full()
                            .flex_shrink_0()
                            .p(px(9.0))
                            .gap(px(7.0))
                            .bg(sidebar_display_bg)
                            .border_r_1()
                            .border_color(with_alpha(border, 0.70))
                            .flex_col()
                            .child(
                                view()
                                    .w_full()
                                    .h(px(18.0))
                                    .px(px(6.0))
                                    .rounded(px(5.5))
                                    .bg(sidebar_accent)
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(view().size(px(6.0)).rounded_full().bg(sidebar_primary))
                                    .child(bar(74.0, 3.0, with_alpha(fg, 0.68))),
                            )
                            .child(bar(78.0, 3.0, with_alpha(muted_fg, 0.36)))
                            .child(bar(62.0, 3.0, with_alpha(muted_fg, 0.30)))
                            .child(bar(84.0, 3.0, with_alpha(muted_fg, 0.26)))
                            .child(view().flex_1())
                            .children(snap.sidebar_frosted_glass.then(|| {
                                view()
                                    .w_full()
                                    .px(px(5.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(with_alpha(sidebar_primary, 0.16))
                                    .items_center()
                                    .child(
                                        text(locale.tr("Frosted", "毛玻璃", "毛玻璃"))
                                            .text_size(px(8.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(sidebar_primary),
                                    )
                            })),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .flex_col()
                            .justify_between()
                            .p(px(11.0))
                            .gap(px(8.0))
                            .child(
                                view()
                                    .w_full()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        view().w_full().flex_row().justify_end().child(
                                            view()
                                                .w(pct(64.0))
                                                .p(px(7.0))
                                                .rounded(px(8.0))
                                                .bg(sidebar_accent)
                                                .child(bar(82.0, 3.5, with_alpha(fg, 0.62))),
                                        ),
                                    )
                                    .child(
                                        view()
                                            .w_full()
                                            .flex_col()
                                            .gap(px(7.0))
                                            .p(px(10.0))
                                            .rounded(px(10.0))
                                            .bg(card)
                                            .border_1()
                                            .border_color(with_alpha(border, 0.75))
                                            .child(bar(74.0, 3.5, with_alpha(fg, 0.64)))
                                            .child(bar(90.0, 3.0, with_alpha(muted_fg, 0.45)))
                                            .child(
                                                view()
                                                    .w_full()
                                                    .flex_col()
                                                    .gap(px(4.5))
                                                    .p(px(8.0))
                                                    .rounded(px(7.0))
                                                    .bg(muted)
                                                    .border_1()
                                                    .border_color(with_alpha(border, 0.55))
                                                    .child(
                                                        view()
                                                            .w_full()
                                                            .flex_row()
                                                            .gap(px(5.0))
                                                            .child(bar(24.0, 3.0, primary))
                                                            .child(bar(
                                                                44.0,
                                                                3.0,
                                                                with_alpha(fg, 0.55),
                                                            )),
                                                    )
                                                    .child(
                                                        view()
                                                            .w_full()
                                                            .pl(px(10.0))
                                                            .flex_row()
                                                            .gap(px(5.0))
                                                            .child(bar(32.0, 3.0, sidebar_primary))
                                                            .child(bar(
                                                                38.0,
                                                                3.0,
                                                                with_alpha(muted_fg, 0.50),
                                                            )),
                                                    )
                                                    .child(view().w_full().pl(px(10.0)).child(
                                                        bar(54.0, 3.0, with_alpha(fg, 0.42)),
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px(px(9.0))
                                    .py(px(6.5))
                                    .rounded(px(9.0))
                                    .bg(card)
                                    .border_1()
                                    .border_color(with_alpha(border, 0.85))
                                    .child(bar(50.0, 3.5, with_alpha(muted_fg, 0.38)))
                                    .child(
                                        view()
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_full()
                                            .bg(primary)
                                            .child(
                                                text(locale.tr("Run", "发送", "傳送"))
                                                    .text_size(px(9.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(primary_fg),
                                            ),
                                    ),
                            ),
                    ),
            );

    let tokens = [bg, sidebar, card, muted, sidebar_primary];
    let mut dots = view().flex_row().items_center().gap(px(6.0));
    for col in tokens {
        dots = dots.child(
            view()
                .size(px(15.0))
                .rounded_full()
                .bg(col)
                .border_1()
                .border_color(theme.card_border),
        );
    }

    let specimen = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .p(px(14.0))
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
                    text(close_badge)
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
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

// ============================================================================
// Step 3 Showcase: Agent Readiness Ring, Constellation, Runtime & Gateway
// ============================================================================

fn render_readiness_ring(ready: usize, total: usize, theme: NshTheme) -> AnyElement {
    let ratio = if total == 0 {
        0.0
    } else {
        (ready as f32 / total as f32).clamp(0.0, 1.0)
    };
    let track = with_alpha(theme.fg_muted, 0.20);
    let fill = if ready > 0 {
        theme.success
    } else {
        theme.theme_accent()
    };

    view()
        .relative()
        .size(px(52.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            canvas(move || {
                let mut p = Painter::new();
                let c = 26.0;
                let r = 21.0;
                p = p
                    .stroke_color(track)
                    .line_width(px(4.0))
                    .begin_path()
                    .arc(c, c, r, 0.0, TAU)
                    .stroke();
                if ratio > 0.005 {
                    let start = -std::f32::consts::FRAC_PI_2;
                    p = p
                        .stroke_color(fill)
                        .line_width(px(4.2))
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
        .child(svg(icons::cpu()).size(px(17.0)).text_color(if ready > 0 {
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

    // 3x2 constellation grid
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
                        with_alpha(theme.success, 0.42)
                    } else if is_installing {
                        with_alpha(accent, 0.42)
                    } else {
                        theme.card_border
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
                                    .then(|| view().size(px(5.5)).rounded_full().bg(theme.success)),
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

    view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .rounded(px(14.0))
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
                                                .text_size(px(28.0))
                                                .line_height(px(32.0))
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
                                                .text_size(px(13.0))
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
                .p(px(14.0))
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
                                .child(svg(icons::layers()).size(px(13.5)).text_color(theme.fg_muted))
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
                                .child(svg(icons::plug()).size(px(13.5)).text_color(theme.fg_muted))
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
            // Unified Providers & Local Model Gateway explainer
            view()
                .w_full()
                .p(px(13.0))
                .rounded(px(13.0))
                .bg(theme.status_pill_bg(accent))
                .border_1()
                .border_color(with_alpha(accent, if theme.dark { 0.28 } else { 0.20 }))
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .flex_shrink_0()
                        .bg(theme.tile_surface)
                        .items_center()
                        .justify_center()
                        .child(svg(icons::route()).size(px(14.0)).text_color(accent)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            text(locale.tr(
                                "Shared Providers & Model Gateway",
                                "共享供应商与本地模型网关",
                                "共用供應商與本機模型閘道",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Configure API providers once in Config Center and route models across all Agents & Helper AI.",
                                "在配置中心配置一次 API 供应商，即可通过本地网关统一路由至所有 Agent 与辅助 AI。",
                                "在設定中心設定一次 API 供應商，即可透過本機閘道統一路由至所有 Agent 與輔助 AI。",
                            ))
                            .text_size(px(11.0))
                            .line_height(px(15.5))
                            .text_color(theme.fg_secondary),
                        ),
                ),
        )
        .into_element()
}

// ============================================================================
// Step 4 Showcase: Interactive Live Capability Stage
// ============================================================================

fn render_capabilities_showcase(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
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
                render_cap_bot_dag_preview(locale, theme),
                bot_on,
                locale.tr(
                    "Autonomous Bot teams & DAG workflows",
                    "多 Agent 编排与自主 Bot 协作",
                    "多 Agent 編排與自主 Bot 協作",
                ),
                locale.tr(
                    "Chain Claude, Codex, and custom Bots in visual flowcharts, link peer Bots over LAN/Relay, and automate routines.",
                    "用可视化流程图串联不同 Agent 审查迭代，支持 Bot 互联、云端助手与定时自动化例程。",
                    "用視覺化流程圖串聯不同 Agent 審查迭代，支援 Bot 互聯、雲端助手與定時自動化排程。",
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
            .gap(px(14.0))
            .child(stage_card)
            .child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(13.0))
                    .bg(theme.tile_surface)
                    .border_1()
                    .border_color(theme.card_border)
                    .flex_col()
                    .gap(px(6.0))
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
                            .text_size(px(11.5))
                            .line_height(px(17.0))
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
        .gap(px(14.0))
        .child(stage)
        .child(ecosystem_pills)
        .into_element()
}

fn render_cap_bot_dag_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let edge_ok = with_alpha(theme.success, 0.78);
    let edge_loop = with_alpha(theme.warning, 0.85);
    let dot_col = with_alpha(theme.fg_muted, 0.20);

    let dag_canvas = canvas(move || {
        let mut p = Painter::new();
        p = p.fill_color(dot_col);
        let mut y = 14.0;
        while y < 220.0 {
            let mut x = 14.0;
            while x < 340.0 {
                p = p.begin_path().arc(x, y, 0.9, 0.0, TAU).fill();
                x += 20.0;
            }
            y += 20.0;
        }
        // Forward smooth Bezier edge 1 -> 2
        p = p
            .stroke_color(edge_ok)
            .line_width(px(2.0))
            .line_cap(LineCap::Round)
            .begin_path()
            .move_to(118.0, 56.0)
            .bezier_curve_to(
                point(px(118.0), px(82.0)),
                point(px(172.0), px(72.0)),
                point(px(172.0), px(96.0)),
            )
            .stroke();
        // Forward edge 2 -> 3
        p = p
            .stroke_color(edge_ok)
            .line_width(px(2.0))
            .begin_path()
            .move_to(172.0, 140.0)
            .bezier_curve_to(
                point(px(172.0), px(162.0)),
                point(px(138.0), px(158.0)),
                point(px(138.0), px(176.0)),
            )
            .stroke();
        // Loopback arc on right gutter
        p = p
            .stroke_color(edge_loop)
            .line_width(px(1.7))
            .begin_path()
            .move_to(216.0, 194.0)
            .bezier_curve_to(
                point(px(292.0), px(194.0)),
                point(px(292.0), px(116.0)),
                point(px(244.0), px(116.0)),
            )
            .stroke();
        p
    })
    .absolute()
    .inset_0();

    view()
        .relative()
        .w_full()
        .h(px(228.0))
        .rounded(px(14.0))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .child(dag_canvas)
        .child(
            view()
                .absolute()
                .top(px(16.0))
                .left(px(32.0))
                .w(px(170.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(with_alpha(theme.success, 0.45))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(icons::agent_brand_logo(
                    "claude",
                    false,
                    15.0,
                    theme.fg,
                    theme.fg_muted,
                ))
                .child(
                    text(locale.tr("1. Plan Architecture", "1. 架构规划", "1. 架構規劃"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .absolute()
                .top(px(96.0))
                .left(px(88.0))
                .w(px(164.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(with_alpha(theme.info, 0.48))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(icons::agent_brand_logo(
                    "codex",
                    false,
                    15.0,
                    theme.fg,
                    theme.fg_muted,
                ))
                .child(
                    text(locale.tr("2. Implement Patch", "2. 编码实现", "2. 編碼實作"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .absolute()
                .top(px(172.0))
                .left(px(46.0))
                .w(px(172.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(with_alpha(theme.warning, 0.50))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icons::shield_check())
                        .size(px(14.0))
                        .text_color(theme.warning),
                )
                .child(
                    text(locale.tr("3. Review & Loop", "3. 自动审查回路", "3. 自動審查迴路"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                ),
        )
        .into_element()
}

fn render_cap_computer_browser_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let accent = theme.theme_accent();

    view()
        .w_full()
        .h(px(228.0))
        .rounded(px(14.0))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .flex_col()
        .child(
            // Embedded browser address bar
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .bg(theme.card_surface)
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(svg(icons::globe()).size(px(12.5)).text_color(accent))
                .child(
                    view()
                        .flex_1()
                        .px(px(8.0))
                        .py(px(3.5))
                        .rounded(px(6.0))
                        .bg(theme.canvas_bg)
                        .border_1()
                        .border_color(theme.tile_border)
                        .child(
                            text("http://localhost:3000/dashboard")
                                .text_size(px(10.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .relative()
                .w_full()
                .flex_1()
                .p(px(12.0))
                .flex_col()
                .justify_between()
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(7.0))
                        .child(bar(48.0, 5.0, with_alpha(theme.fg, 0.25)))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .h(px(46.0))
                                        .rounded(px(8.0))
                                        .bg(theme.card_surface)
                                        .p(px(7.0))
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(bar(55.0, 3.0, with_alpha(accent, 0.55)))
                                        .child(bar(80.0, 3.0, with_alpha(theme.fg_muted, 0.30))),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .h(px(46.0))
                                        .rounded(px(8.0))
                                        .bg(theme.card_surface)
                                        .p(px(7.0))
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(bar(48.0, 3.0, with_alpha(theme.success, 0.60)))
                                        .child(bar(74.0, 3.0, with_alpha(theme.fg_muted, 0.30))),
                                ),
                        ),
                )
                .child(
                    // Human-in-the-loop approval overlay pill
                    view()
                        .w_full()
                        .p(px(11.0))
                        .rounded(px(11.0))
                        .bg(theme.tile_surface)
                        .border_1()
                        .border_color(with_alpha(theme.warning, 0.48))
                        .shadow_sm()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(icons::shield_check())
                                        .size(px(13.5))
                                        .text_color(theme.warning),
                                )
                                .child(
                                    text(locale.tr(
                                        "Approve desktop click on \"Run Suite\"?",
                                        "允许点击桌面按钮「运行测试」？",
                                        "允許點擊桌面按鈕「執行測試」？",
                                    ))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(11.0))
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
                                    .text_size(px(10.0))
                                    .text_color(theme.fg_muted),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .px(px(9.0))
                                                .py(px(3.5))
                                                .rounded(px(6.0))
                                                .bg(theme.card_surface)
                                                .child(
                                                    text(locale.tr("Deny", "拒绝", "拒絕"))
                                                        .text_size(px(10.0))
                                                        .text_color(theme.fg_secondary),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .px(px(9.0))
                                                .py(px(3.5))
                                                .rounded(px(6.0))
                                                .bg(theme.primary)
                                                .child(
                                                    text(locale.tr("Allow", "允许", "允許"))
                                                        .text_size(px(10.0))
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

fn render_cap_voice_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let wave_color = theme.chart_color(1);
    let wave_soft = with_alpha(wave_color, 0.35);

    let waveform = canvas(move || {
        let mut p = Painter::new();
        let heights: [f32; 23] = [
            10.0, 16.0, 24.0, 14.0, 32.0, 44.0, 28.0, 52.0, 38.0, 22.0, 48.0, 58.0, 40.0, 26.0,
            46.0, 30.0, 18.0, 34.0, 22.0, 14.0, 20.0, 12.0, 8.0,
        ];
        let mid_y = 36.0_f32;
        for (i, h) in heights.iter().enumerate() {
            let x = 14.0 + i as f32 * 12.5;
            let col = if (5..=15).contains(&i) {
                wave_color
            } else {
                wave_soft
            };
            p = p
                .stroke_color(col)
                .line_width(px(4.5))
                .line_cap(LineCap::Round)
                .begin_path()
                .move_to(x, mid_y - h * 0.5)
                .line_to(x, mid_y + h * 0.5)
                .stroke();
        }
        p
    })
    .w(px(304.0))
    .h(px(72.0));

    view()
        .w_full()
        .h(px(228.0))
        .rounded(px(14.0))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .p(px(16.0))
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
                        .bg(theme.status_pill_bg(wave_color))
                        .child(svg(icons::mic()).size(px(11.5)).text_color(wave_color))
                        .child(
                            text(locale.tr("Listening", "正在收音转写", "正在收音轉寫"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(wave_color),
                        ),
                )
                .child(muted_pill("Whisper · Local", false, theme)),
        )
        .child(waveform)
        .child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .child(
                    text(locale.tr(
                        "“Create a new branch, add rate limiting to the API gateway, and run the integration suite.”",
                        "“帮我开一个新分支，给模型网关加上限流保护，并把集成测试跑一遍。”",
                        "「幫我開一個新分支，給模型閘道加上限流保護，並把整合測試跑一遍。」",
                    ))
                    .text_size(px(11.0))
                    .line_height(px(16.5))
                    .text_color(theme.fg_secondary),
                ),
        )
        .into_element()
}

fn render_cap_worktree_preview(locale: NshLocale, theme: NshTheme) -> AnyElement {
    let c_main = theme.fg_muted;
    let c1 = theme.info;
    let c2 = theme.success;
    let c3 = theme.chart_color(1);

    let branch_canvas = canvas(move || {
        let mut p = Painter::new();
        // Main vertical trunk
        p = p
            .stroke_color(with_alpha(c_main, 0.55))
            .line_width(px(2.4))
            .line_cap(LineCap::Round)
            .begin_path()
            .move_to(34.0, 26.0)
            .line_to(34.0, 200.0)
            .stroke();

        // Three forked worktree branches
        for (y, col) in [(54.0, c1), (114.0, c2), (174.0, c3)] {
            p = p
                .stroke_color(col)
                .line_width(px(2.2))
                .begin_path()
                .move_to(34.0, y - 16.0)
                .bezier_curve_to(
                    point(px(34.0), px(y)),
                    point(px(58.0), px(y)),
                    point(px(86.0), px(y)),
                )
                .stroke();
            p = p
                .fill_color(col)
                .begin_path()
                .arc(34.0, y - 16.0, 4.0, 0.0, TAU)
                .fill();
        }
        p
    })
    .absolute()
    .inset_0();

    let worktree_card =
        |top: f32, branch: &'static str, agent: &'static str, badge: &'static str, color: Hsla| {
            view()
                .absolute()
                .top(px(top))
                .left(px(86.0))
                .right(px(16.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(with_alpha(color, 0.44))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(icons::agent_brand_logo(
                            agent,
                            false,
                            14.0,
                            theme.fg,
                            theme.fg_muted,
                        ))
                        .child(
                            text(branch)
                                .text_size(px(10.5))
                                .font_family(SharedString::from("monospace"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    view()
                        .px(px(6.5))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(theme.status_pill_bg(color))
                        .child(
                            text(badge)
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color),
                        ),
                )
        };

    view()
        .relative()
        .w_full()
        .h(px(228.0))
        .rounded(px(14.0))
        .bg(theme.canvas_bg)
        .border_1()
        .border_color(theme.card_border)
        .shadow_md()
        .overflow_hidden()
        .child(branch_canvas)
        .child(
            view().absolute().top(px(12.0)).left(px(46.0)).child(
                text("main")
                    .text_size(px(10.0))
                    .font_family(SharedString::from("monospace"))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg_muted),
            ),
        )
        .child(worktree_card(
            36.0,
            "feat/oauth-pkce",
            "claude",
            locale.tr("Coding", "编码中", "編碼中"),
            c1,
        ))
        .child(worktree_card(
            96.0,
            "fix/query-cache",
            "codex",
            locale.tr("Testing", "测试中", "測試中"),
            c2,
        ))
        .child(worktree_card(
            156.0,
            "ui/theme-tokens",
            "gemini",
            locale.tr("Ready", "已完成", "已完成"),
            c3,
        ))
        .into_element()
}

// ============================================================================
// Step 5 Showcase: Interactive Launchpad Configuration Summary
// ============================================================================

fn render_launchpad_showcase(
    snap: &OnboardingNshSnapshot,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let accent = theme.theme_accent();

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
        enabled_caps.push(locale.tr("Bot Space", "Bot 空间", "Bot 空間"));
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

    let b_app = bridge.clone();
    let b_agents = bridge.clone();
    let b_caps = bridge.clone();

    let summary_card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(14.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.card_border)
        .shadow_sm()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Your setup", "你的配置一览", "你的設定一覽"))
                        .text_size(px(13.0))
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
            locale.tr("Appearance", "主题外观", "主題外觀"),
            snap.active_palette.name.clone(),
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
                .py(px(9.5))
                .rounded(px(10.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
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

    if snap.launch_target != OnboardingLaunchTarget::Workbench {
        has_queued = true;
        queued = queued.child(queued_action_pill(
            match snap.launch_target {
                OnboardingLaunchTarget::BotSpace => icons::bot(),
                OnboardingLaunchTarget::ConfigCenter => icons::codicon_extensions(),
                OnboardingLaunchTarget::Workbench => icons::monitor(),
            },
            snap.launch_target.label(locale).to_string(),
            accent,
            theme,
        ));
    }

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

    let mut col = view().w_full().flex_col().gap(px(12.0)).child(summary_card);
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
        .text_size(px(11.5))
        .line_height(px(17.0))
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
        .py(px(9.5))
        .rounded(px(10.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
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
                        .text_size(px(12.0))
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
        .border_color(with_alpha(accent, 0.28))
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
