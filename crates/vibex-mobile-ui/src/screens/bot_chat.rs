//! Compact Bot header banner rendered inside the mobile session screen when
//! chatting with a persistent Vibex Bot. Touch-first, static at rest, zero
//! hover dependencies.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    copy,
    screens::needs_you_inbox::needs_you_pill,
    theme,
    ui::{action, surface},
};

/// One compact Bot row rendered inside the mobile sidebar drawer's `Bots` section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotSidebarRowView {
    pub bot_id: String,
    pub name: String,
    pub avatar_svg: Option<String>,
    pub expression_label: String,
    pub active_workers: usize,
    pub needs_you_count: usize,
    pub is_paused: bool,
    pub active: bool,
}

/// Idempotent inline interactive offer card shown inside mobile Bot chat (`P2-T03`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotOfferCardView {
    pub offer_id: String,
    pub title: String,
    pub description: String,
    pub action_label: String,
    pub accepted: bool,
}

/// Compact summary for the active Bot chat banner on mobile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotChatBannerView {
    pub bot_id: String,
    pub bot_name: String,
    pub expression_label: String,
    pub is_paused: bool,
    pub authority_host_label: String,
    pub is_headless_server: bool,
    pub avatar_svg: Option<String>,
    pub active_worker_count: usize,
    pub needs_you_count: usize,
    pub first_look_summary: Option<String>,
    pub quota_resume_caption: Option<String>,
    pub offers: Vec<BotOfferCardView>,
}

pub type BotPauseCallback = Rc<dyn Fn(&str, bool)>;
pub type BotOfferAcceptCallback = Rc<dyn Fn(&str, &str)>;

/// Host callbacks and reactive state for the mobile Bot chat banner.
#[derive(Clone)]
pub struct BotChatBannerHost {
    pub banner: Signal<Option<BotChatBannerView>>,
    pub busy: Signal<bool>,
    pub on_start_fresh: Rc<dyn Fn(&str)>,
    pub on_toggle_pause: BotPauseCallback,
    pub on_open_activity: Rc<dyn Fn(&str)>,
    pub on_open_needs_you: Rc<dyn Fn()>,
    pub on_accept_offer: BotOfferAcceptCallback,
}

pub fn bot_chat_banner(host: BotChatBannerHost) -> impl IntoElement {
    let banner = host.banner;
    let busy = host.busy;
    when(
        move || banner.with(Option::is_some),
        move || {
            let on_fresh = host.on_start_fresh.clone();
            let on_pause = host.on_toggle_pause.clone();
            let on_activity = host.on_open_activity.clone();
            let on_needs_you = host.on_open_needs_you.clone();

            view()
                .w_full()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .bg(theme::block_surface)
                .border_b(px(1.0))
                .border_color(theme::border_subtle)
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(when(
                            move || {
                                banner.with(|b| {
                                    b.as_ref().and_then(|v| v.avatar_svg.as_ref()).is_some()
                                })
                            },
                            move || {
                                let svg = banner.with(|b| {
                                    b.as_ref()
                                        .and_then(|v| v.avatar_svg.clone())
                                        .unwrap_or_default()
                                });
                                image(ImageSrc::svg_markup(&svg))
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(7.0))
                            },
                        ))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(move || {
                                                banner.with(|b| {
                                                    b.as_ref()
                                                        .map(|v| v.bot_name.clone())
                                                        .unwrap_or_default()
                                                })
                                            })
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::foreground),
                                        )
                                        .child(surface::badge(
                                            move || {
                                                SharedString::from(banner.with(|b| {
                                                    b.as_ref()
                                                        .map(|v| v.expression_label.clone())
                                                        .unwrap_or_default()
                                                }))
                                            },
                                            theme::text_secondary,
                                        )),
                                )
                                .child(
                                    text(move || {
                                        banner.with(|b| {
                                            let Some(v) = b.as_ref() else {
                                                return String::new();
                                            };
                                            if let Some(caption) = &v.quota_resume_caption {
                                                return caption.clone();
                                            }
                                            let host_kind = if v.is_headless_server {
                                                copy::text("Always-on Home", "常驻主机", "常駐主機")
                                            } else {
                                                copy::text("Desktop Home", "桌面主机", "桌面主機")
                                            };
                                            if v.active_worker_count == 1 {
                                                copy::fill(
                                                    "{host_kind} · {host} · {count} worker",
                                                    "{host_kind} · {host} · {count} 个工作代理",
                                                    "{host_kind} · {host} · {count} 個工作代理",
                                                    &[
                                                        ("host_kind", host_kind.to_string()),
                                                        ("host", v.authority_host_label.clone()),
                                                        ("count", "1".to_string()),
                                                    ],
                                                )
                                            } else if v.active_worker_count > 1 {
                                                copy::fill(
                                                    "{host_kind} · {host} · {count} workers",
                                                    "{host_kind} · {host} · {count} 个工作代理",
                                                    "{host_kind} · {host} · {count} 個工作代理",
                                                    &[
                                                        ("host_kind", host_kind.to_string()),
                                                        ("host", v.authority_host_label.clone()),
                                                        (
                                                            "count",
                                                            v.active_worker_count.to_string(),
                                                        ),
                                                    ],
                                                )
                                            } else {
                                                format!("{host_kind} · {}", v.authority_host_label)
                                            }
                                        })
                                    })
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted),
                                ),
                        ),
                )
                .child(when(
                    move || {
                        banner.with(|b| {
                            b.as_ref()
                                .and_then(|v| v.first_look_summary.as_ref())
                                .is_some()
                        })
                    },
                    move || {
                        text(move || {
                            banner.with(|b| {
                                b.as_ref()
                                    .and_then(|v| v.first_look_summary.clone())
                                    .unwrap_or_default()
                            })
                        })
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_secondary)
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            action::tonal(copy::text("Activity", "动态", "動態"), move || {
                                if let Some(id) =
                                    banner.with(|b| b.as_ref().map(|v| v.bot_id.clone()))
                                {
                                    on_activity(&id);
                                }
                            })
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        )
                        .child(
                            action::tonal(
                                copy::text("Start fresh", "新开对话", "新開對話"),
                                move || {
                                    if let Some(id) =
                                        banner.with(|b| b.as_ref().map(|v| v.bot_id.clone()))
                                    {
                                        on_fresh(&id);
                                    }
                                },
                            )
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        )
                        .child(
                            action::tonal(
                                copy::text("Pause / Resume", "暂停 / 恢复", "暫停 / 恢復"),
                                move || {
                                    if let Some((id, paused)) = banner.with(|b| {
                                        b.as_ref().map(|v| (v.bot_id.clone(), v.is_paused))
                                    }) {
                                        on_pause(&id, !paused);
                                    }
                                },
                            )
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        )
                        .child(when(
                            move || {
                                banner.with(|b| b.as_ref().is_some_and(|v| v.needs_you_count > 0))
                            },
                            move || {
                                let on_needs_you = on_needs_you.clone();
                                action::solid(
                                    copy::text("Needs you", "待你确认", "待你確認"),
                                    move || on_needs_you(),
                                )
                                .h(px(theme::SEGMENT_HEIGHT))
                            },
                        )),
                )
                .child(when(
                    move || banner.with(|b| b.as_ref().is_some_and(|v| !v.offers.is_empty())),
                    {
                        let on_accept_offer = host.on_accept_offer.clone();
                        move || {
                            let on_accept_offer = on_accept_offer.clone();
                            view().gap(px(theme::SPACING_XS)).child(each(
                                move || {
                                    banner.with(|b| {
                                        b.as_ref().map(|v| v.offers.clone()).unwrap_or_default()
                                    })
                                },
                                |offer| offer.offer_id.clone(),
                                move |offer, _| {
                                    let on_accept = on_accept_offer.clone();
                                    let oid = offer.with(|o| o.offer_id.clone());
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_SM))
                                        .p(px(theme::SPACING_SM))
                                        .rounded(px(8.0))
                                        .bg(theme::background)
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .child(
                                                    text(move || offer.with(|o| o.title.clone()))
                                                        .truncate()
                                                        .text_size(px(theme::font_caption()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(move || {
                                                        offer.with(|o| o.description.clone())
                                                    })
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_muted),
                                                ),
                                        )
                                        .child(when(
                                            move || offer.with(|o| o.accepted),
                                            move || {
                                                surface::badge(
                                                    move || {
                                                        SharedString::from(
                                                            offer.with(|o| o.action_label.clone()),
                                                        )
                                                    },
                                                    theme::text_secondary,
                                                )
                                            },
                                        ))
                                        .child(when(move || offer.with(|o| !o.accepted), {
                                            let oid = oid.clone();
                                            let on_accept = on_accept.clone();
                                            move || {
                                                let oid = oid.clone();
                                                let on_accept = on_accept.clone();
                                                let label = offer.with(|o| o.action_label.clone());
                                                action::solid(
                                                    SharedString::from(label),
                                                    move || {
                                                        if let Some(bot_id) = banner.with(|b| {
                                                            b.as_ref().map(|v| v.bot_id.clone())
                                                        }) {
                                                            on_accept(&bot_id, &oid);
                                                        }
                                                    },
                                                )
                                                .h(px(theme::SEGMENT_HEIGHT))
                                                .disabled(move || busy.get())
                                            }
                                        }))
                                },
                            ))
                        }
                    },
                ))
        },
    )
}

/// Compact `Bots` section rendered above `Projects` inside the mobile sidebar
/// drawer. Hidden completely when the user has not created any Bots yet.
pub fn bot_sidebar_section(
    bots: Signal<Vec<BotSidebarRowView>>,
    needs_you_count: Signal<usize>,
    on_select_bot: Rc<dyn Fn(&str)>,
    on_open_activity: Rc<dyn Fn(&str)>,
    on_open_needs_you: Rc<dyn Fn()>,
) -> impl IntoElement {
    when(
        move || bots.with(|items| !items.is_empty()),
        move || {
            let on_select_bot = on_select_bot.clone();
            let on_open_activity = on_open_activity.clone();
            let on_open_needs_you = on_open_needs_you.clone();
            view()
                .w_full()
                .flex_shrink_0()
                .flex_col()
                .pb(px(theme::SPACING_XS))
                .child(
                    view()
                        .w_full()
                        .pl(px(theme::SPACING_XL + theme::SPACING_XS))
                        .pr(px(theme::SIDEBAR_LIST_PADDING))
                        .pt(px(theme::SPACING_XS))
                        .pb(px(2.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(copy::text("Bots", "机器人", "機器人"))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::sidebar_text_muted),
                        )
                        .child(needs_you_pill(needs_you_count, on_open_needs_you)),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(theme::SIDEBAR_LIST_PADDING))
                        .flex_col()
                        .gap(px(2.0))
                        .child(each(
                            move || bots.get(),
                            |row| row.bot_id.clone(),
                            move |row, _| {
                                let bot_id = row.with_untracked(|r| r.bot_id.clone());
                                let select_id = bot_id.clone();
                                let activity_id = bot_id.clone();
                                let on_select = on_select_bot.clone();
                                let on_activity = on_open_activity.clone();

                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_XS))
                                    .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                    .bg(move || {
                                        if row.with(|r| r.active) {
                                            theme::sidebar_selected_bg()
                                        } else {
                                            theme::primary().opacity(0.0)
                                        }
                                    })
                                    .child(
                                        button()
                                            .test_id(&format!("mobile-sidebar-bot-{bot_id}"))
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .min_h(px(40.0))
                                            .px(px(theme::SPACING_SM))
                                            .py(px(6.0))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(theme::SPACING_SM))
                                            .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || on_select(&select_id))
                                            .child(dynamic(move || {
                                                let svg_markup =
                                                    row.with(|r| r.avatar_svg.clone());
                                                if let Some(markup) = svg_markup {
                                                    image(ImageSrc::svg_markup(&markup))
                                                        .w(px(24.0))
                                                        .h(px(24.0))
                                                        .rounded(px(6.0))
                                                        .flex_shrink_0()
                                                        .into_element()
                                                } else {
                                                    svg(include_str!(
                                                        "../../assets/icons/bot.svg"
                                                    ))
                                                    .w(px(18.0))
                                                    .h(px(18.0))
                                                    .flex_shrink_0()
                                                    .text_color(theme::sidebar_text_secondary)
                                                    .into_element()
                                                }
                                            }))
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .flex_col()
                                                    .gap(px(1.0))
                                                    .child(
                                                        text(move || row.with(|r| r.name.clone()))
                                                            .truncate()
                                                            .text_size(px(theme::font_detail()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme::foreground),
                                                    )
                                                    .child(
                                                        text(move || {
                                                            row.with(|r| {
                                                                if r.needs_you_count > 0 {
                                                                    copy::fill(
                                                                        "Needs you · {count}",
                                                                        "待你处理 · {count}",
                                                                        "待你處理 · {count}",
                                                                        &[(
                                                                            "count",
                                                                            r.needs_you_count
                                                                                .to_string(),
                                                                        )],
                                                                    )
                                                                } else if r.is_paused {
                                                                    copy::text(
                                                                        "Paused",
                                                                        "已暂停",
                                                                        "已暫停",
                                                                    )
                                                                    .to_owned()
                                                                } else if r.active_workers == 1 {
                                                                    copy::fill(
                                                                        "Working · {count} worker",
                                                                        "工作中 · {count} 个工作代理",
                                                                        "工作中 · {count} 個工作代理",
                                                                        &[(
                                                                            "count",
                                                                            "1".to_owned(),
                                                                        )],
                                                                    )
                                                                } else if r.active_workers > 1 {
                                                                    copy::fill(
                                                                        "Working · {count} workers",
                                                                        "工作中 · {count} 个工作代理",
                                                                        "工作中 · {count} 個工作代理",
                                                                        &[(
                                                                            "count",
                                                                            r.active_workers
                                                                                .to_string(),
                                                                        )],
                                                                    )
                                                                } else {
                                                                    r.expression_label.clone()
                                                                }
                                                            })
                                                        })
                                                        .truncate()
                                                        .text_size(px(theme::font_caption()))
                                                        .text_color(move || {
                                                            if row.with(|r| r.needs_you_count > 0) {
                                                                theme::accent_yellow()
                                                            } else {
                                                                theme::sidebar_text_muted()
                                                            }
                                                        }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        button()
                                            .accessibility_label(copy::text(
                                                "Bot activity",
                                                "Bot 动态",
                                                "Bot 動態",
                                            ))
                                            .w(px(32.0))
                                            .h(px(32.0))
                                            .flex_shrink_0()
                                            .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                            .items_center()
                                            .justify_center()
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || on_activity(&activity_id))
                                            .child(
                                                svg(include_str!(
                                                    "../../assets/icons/activity.svg"
                                                ))
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .text_color(theme::sidebar_text_muted),
                                            ),
                                    )
                            },
                        )),
                )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_chat_banner_view_keeps_compact_status_and_offers() {
        let view = BotChatBannerView {
            bot_id: "bot-1".to_string(),
            bot_name: "Nova".to_string(),
            expression_label: "Working".to_string(),
            is_paused: false,
            authority_host_label: "mac-mini".to_string(),
            is_headless_server: true,
            avatar_svg: None,
            active_worker_count: 2,
            needs_you_count: 1,
            first_look_summary: Some("First Look: 2/3 checks verified".to_string()),
            quota_resume_caption: Some("Quota paused · Resumes at 14:30".to_string()),
            offers: vec![BotOfferCardView {
                offer_id: "authorize_project:proj_1".to_string(),
                title: "Authorize access to vibex".to_string(),
                description: "Allow this Bot to delegate worktree workers.".to_string(),
                action_label: "Authorize project".to_string(),
                accepted: false,
            }],
        };
        assert!(view.is_headless_server);
        assert_eq!(view.active_worker_count, 2);
        assert_eq!(view.offers.len(), 1);
        assert!(!view.offers[0].accepted);
    }
}
