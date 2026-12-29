//! Guided post-pairing bottom sheet for Android notifications, Fluid Cloud /
//! Live Updates promotion, and unrestricted background sync.
//!
//! Presents a compact preview of the live status pill, an auto-updating
//! permission checklist (driven by `LiveUpdatesSystemStatus` refreshed on
//! Activity resume), a single primary button that advances through remaining
//! missing permissions in order, and a 10-second local test preview with
//! OEM-specific troubleshooting hints.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use super::{action, sheet, surface};
use crate::{
    copy,
    screens::settings::{LiveUpdatesSystemStatus, NotificationPermissionStep},
    theme,
};

fn icon(svg_text: &'static str) -> ImageSrc {
    ImageSrc::svg_markup(svg_text)
}

/// Reactive host state and callbacks driving [`notification_setup_sheet`].
#[derive(Clone)]
pub struct NotificationSetupSheetHost {
    pub open: Signal<bool>,
    pub live_updates_enabled: Signal<bool>,
    pub system_status: Signal<LiveUpdatesSystemStatus>,
    /// Countdown seconds remaining for the 10-second local test preview (`0` when idle).
    pub test_remaining_secs: Signal<u8>,
    pub on_request_notifications: Rc<dyn Fn()>,
    pub on_open_promotion_settings: Rc<dyn Fn()>,
    pub on_open_battery_settings: Rc<dyn Fn()>,
    pub on_send_test: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
}

/// Bottom sheet guiding first-time or unconfigured Android users through system
/// notification, Fluid Cloud / Live Updates, and background keepalive setup.
pub fn notification_setup_sheet(host: NotificationSetupSheetHost) -> impl IntoElement {
    let open = host.open;
    let troubleshoot_open = signal(false);
    effect(move || {
        if !open.get() {
            troubleshoot_open.set(false);
        }
    });

    let on_close = host.on_close.clone();
    sheet::bottom_sheet(
        move || open.get(),
        move || on_close(),
        dynamic(move || {
            if !open.get() {
                return view().into_element();
            }
            sheet_content(host.clone(), troubleshoot_open).into_element()
        }),
    )
}

fn sheet_content(
    host: NotificationSetupSheetHost,
    troubleshoot_open: Signal<bool>,
) -> impl IntoElement {
    let sys = host.system_status;
    let live_enabled = host.live_updates_enabled;
    let test_secs = host.test_remaining_secs;
    let on_close_header = host.on_close.clone();
    let on_close_secondary = host.on_close.clone();
    let on_close_done = host.on_close.clone();
    let on_req_notif_row = host.on_request_notifications.clone();
    let on_req_notif_cta = host.on_request_notifications.clone();
    let on_open_promo_row = host.on_open_promotion_settings.clone();
    let on_open_promo_cta = host.on_open_promotion_settings.clone();
    let on_open_battery_row = host.on_open_battery_settings.clone();
    let on_open_battery_cta = host.on_open_battery_settings.clone();
    let on_send_test_inline = host.on_send_test.clone();
    let on_send_test_footer = host.on_send_test.clone();

    let header_title = move || {
        sys.with(|s| {
            if s.supports_promoted && s.is_oplus_family() {
                copy::text(
                    "Fluid Cloud & live alerts",
                    "开启流体云与实时提醒",
                    "開啟流體雲與即時提醒",
                )
            } else if s.supports_promoted {
                copy::text(
                    "Live updates & alerts",
                    "开启实时状态与通知提醒",
                    "開啟即時狀態與通知提醒",
                )
            } else {
                copy::text(
                    "Notifications & background sync",
                    "开启通知与后台实时同步",
                    "開啟通知與背景即時同步",
                )
            }
        })
    };

    let header_subtitle = move || {
        sys.with(|s| {
            if s.supports_promoted {
                copy::text(
                    "Stay updated on running Agents, approvals, and lock screen progress while away",
                    "切后台或锁屏也能实时看到 Agent 进度、快捷审批与完成提醒",
                    "切至背景或鎖定畫面也能即時查看 Agent 進度、快速核准與完成提醒",
                )
            } else {
                copy::text(
                    "Receive approvals, replies, and live lock screen status while Vibex runs in background",
                    "后台运行时及时收到审批请求、任务完成与锁屏实时状态卡片",
                    "背景執行時及時收到核准請求、任務完成與鎖定畫面即時狀態卡片",
                )
            }
        })
    };

    view()
        .test_id("notification-setup-sheet")
        .w_full()
        .flex_col()
        // Header
        .child(
            view()
                .w_full()
                .min_h(px(sheet::SHEET_HEADER_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .pl(px(theme::SPACING_XL))
                .pr(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .child(
                    view()
                        .size(px(32.0))
                        .flex_shrink_0()
                        .rounded(px(9.0))
                        .bg(move || theme::primary().opacity(0.14))
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icon(include_str!("../../assets/icons/activity.svg")))
                                .size(px(17.0))
                                .text_color(theme::primary),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(header_title)
                                .text_size(px(theme::font_heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(header_subtitle)
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                )
                .child(
                    button()
                        .size(px(32.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .hit_slop(px(6.0))
                        .active(|style| style.opacity(0.6))
                        .accessibility_label(copy::text("Close", "关闭", "關閉"))
                        .on_press(move || on_close_header())
                        .child(
                            svg(icon(include_str!("../../assets/icons/x.svg")))
                                .size(px(14.0))
                                .text_color(theme::text_secondary),
                        ),
                ),
        )
        // Scrollable preview + checklist + test/troubleshooting
        .child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .max_h(move || {
                    let h = (window().height.0 * 0.58).clamp(240.0, 480.0);
                    Length::from(px(h))
                })
                .child(
                    sheet::sheet_body()
                        .child(live_capsule_preview(sys))
                        .child(checklist_card(
                            sys,
                            on_req_notif_row,
                            on_open_promo_row,
                            on_open_battery_row,
                        ))
                        .child(test_and_troubleshoot_card(
                            sys,
                            test_secs,
                            troubleshoot_open,
                            on_send_test_inline,
                        )),
                ),
        )
        // Pinned footer with dynamic primary CTA
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .flex_col()
                .gap(px(theme::SPACING_XS))
                .border_t_1()
                .border_color(theme::border_subtle)
                .pl_safe_area_plus(px(theme::SPACING_MD))
                .pr_safe_area_plus(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_MD))
                .pb_safe_area_plus(px(theme::SPACING_MD))
                .child(dynamic(move || {
                    let status = sys.get();
                    let live_on = live_enabled.get();
                    let next_step = status.next_missing_action(live_on);
                    let remaining = test_secs.get();
                    match next_step {
                        Some(step) => {
                            let cta_label = match step {
                                NotificationPermissionStep::SystemNotifications => copy::text(
                                    "Allow notifications",
                                    "开启系统通知权限",
                                    "開啟系統通知權限",
                                ),
                                NotificationPermissionStep::PromotedLiveUpdates => {
                                    if status.is_oplus_family() {
                                        copy::text(
                                            "Enable Fluid Cloud",
                                            "去开启系统流体云权限",
                                            "去開啟系統流體雲權限",
                                        )
                                    } else {
                                        copy::text(
                                            "Enable live updates",
                                            "去开启系统实时更新权限",
                                            "去開啟系統即時更新權限",
                                        )
                                    }
                                }
                                NotificationPermissionStep::BackgroundSync => copy::text(
                                    "Allow background sync",
                                    "开启后台实时同步",
                                    "開啟背景即時同步",
                                ),
                            };
                            let on_notif = on_req_notif_cta.clone();
                            let on_promo = on_open_promo_cta.clone();
                            let on_bat = on_open_battery_cta.clone();
                            let on_later = on_close_secondary.clone();
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(
                                    action::solid(cta_label, move || match step {
                                        NotificationPermissionStep::SystemNotifications => {
                                            on_notif()
                                        }
                                        NotificationPermissionStep::PromotedLiveUpdates => {
                                            on_promo()
                                        }
                                        NotificationPermissionStep::BackgroundSync => on_bat(),
                                    })
                                    .test_id("notification-setup-primary-cta")
                                    .w_full(),
                                )
                                .child(
                                    button()
                                        .test_id("notification-setup-later")
                                        .w_full()
                                        .min_h(px(36.0))
                                        .rounded(px(theme::RADIUS_CONTROL))
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.opacity(0.65))
                                        .on_press(move || on_later())
                                        .child(
                                            text(copy::text("Later", "稍后设置", "稍後設定"))
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_secondary),
                                        ),
                                )
                                .into_element()
                        }
                        None => {
                            let on_done = on_close_done.clone();
                            let on_test = on_send_test_footer.clone();
                            let test_btn_label = if remaining > 0 {
                                match copy::language() {
                                    copy::Language::SimplifiedChinese => {
                                        format!("测试效果展示中（剩余 {remaining} 秒）")
                                    }
                                    copy::Language::TraditionalChinese => {
                                        format!("測試效果顯示中（剩餘 {remaining} 秒）")
                                    }
                                    _ => format!("Preview active ({remaining}s left)"),
                                }
                            } else {
                                copy::text(
                                    "Send 10s test preview",
                                    "发送 10 秒测试效果",
                                    "傳送 10 秒測試效果",
                                )
                                .to_owned()
                            };
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(
                                    action::solid(
                                        copy::text("Done", "完成", "完成"),
                                        move || on_done(),
                                    )
                                    .test_id("notification-setup-done")
                                    .w_full(),
                                )
                                .child(
                                    button()
                                        .test_id("notification-setup-footer-test")
                                        .w_full()
                                        .min_h(px(36.0))
                                        .rounded(px(theme::RADIUS_CONTROL))
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.opacity(0.65))
                                        .on_press(move || on_test())
                                        .child(
                                            text(test_btn_label)
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::primary),
                                        ),
                                )
                                .into_element()
                        }
                    }
                })),
        )
}

/// Compact visual preview showing what Fluid Cloud / Live Updates look like once enabled.
fn live_capsule_preview(sys: Signal<LiveUpdatesSystemStatus>) -> impl IntoElement {
    sheet::sheet_card()
        .p(px(theme::SPACING_MD))
        .flex_col()
        .gap(px(theme::SPACING_SM))
        .child(
            // Simulated top status pill
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    view()
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded_full()
                        .bg(theme::foreground)
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icon(include_str!("../../assets/icons/vibex-mark.svg")))
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme::background),
                        )
                        .child(
                            text(copy::text(
                                "Agent running",
                                "Agent 运行中",
                                "Agent 執行中",
                            ))
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::background),
                        )
                        .child(surface::status_dot(theme::accent_success))
                        .child(
                            text("01:24")
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::background),
                        ),
                ),
        )
        .child(
            // Simulated expanded lock-screen quick approval strip
            view()
                .w_full()
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(copy::text(
                                "Approval ready on lock screen",
                                "锁屏快捷审批与实时进度",
                                "鎖定畫面快速核准與即時進度",
                            ))
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                sys.with(|s| {
                                    if s.supports_promoted {
                                        copy::text(
                                            "Live status card & lock screen details are on by default",
                                            "应用内实时状态卡片与锁屏详情已默认开启，补齐下方系统权限即可生效",
                                            "應用內即時狀態卡片與鎖定畫面詳情已預設開啟，補齊下方系統權限即可生效",
                                        )
                                    } else {
                                        copy::text(
                                            "Live status card & lock screen details are on by default",
                                            "应用内实时状态卡片与锁屏详情已默认开启，开启权限后锁屏与通知栏立即可见",
                                            "應用內即時狀態卡片與鎖定畫面詳情已預設開啟，開啟權限後鎖定畫面與通知列立即可見",
                                        )
                                    }
                                })
                            })
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_secondary),
                        ),
                ),
        )
}

fn checklist_card(
    sys: Signal<LiveUpdatesSystemStatus>,
    on_request_notifications: Rc<dyn Fn()>,
    on_open_promotion_settings: Rc<dyn Fn()>,
    on_open_battery_settings: Rc<dyn Fn()>,
) -> impl IntoElement {
    dynamic(move || {
        let status = sys.get();
        let show_promoted = status.supports_promoted;
        let is_oplus = status.is_oplus_family();

        let notif_done = status.notifications_granted;
        let promo_done = status.promoted_granted;
        let battery_done = status.battery_unrestricted;

        let on_notif = on_request_notifications.clone();
        let on_promo = on_open_promotion_settings.clone();
        let on_bat = on_open_battery_settings.clone();

        let mut rows: Vec<AnyElement> = vec![
            checklist_row(
                "notification-setup-step-notifications",
                1,
                copy::text("System notifications", "系统通知权限", "系統通知權限"),
                if notif_done {
                    copy::text(
                        "Enabled · alerts and approvals can arrive",
                        "已开启，可正常接收审批与任务完成提醒",
                        "已開啟，可正常接收核准與任務完成提醒",
                    )
                } else {
                    copy::text(
                        "Required to receive approvals, replies, and completion alerts",
                        "必选：用于接收审批请求、回复提示与任务完成提醒",
                        "必選：用於接收核准請求、回覆提示與任務完成提醒",
                    )
                },
                notif_done,
                false,
                on_notif,
            )
            .into_element(),
        ];

        if show_promoted {
            rows.push(
                view()
                    .w_full()
                    .h(px(1.0))
                    .bg(theme::border_subtle)
                    .into_element(),
            );
            let promo_title = match status.oem_brand.as_str() {
                "color_os" | "realme_ui" => {
                    copy::text("Fluid Cloud permission", "系统流体云权限", "系統流體雲權限")
                }
                "oxygen_os" => {
                    copy::text("Live Alerts permission", "系统流体云权限", "系統流體雲權限")
                }
                _ => copy::text(
                    "System live updates permission",
                    "系统实时更新权限",
                    "系統即時更新權限",
                ),
            };
            let promo_detail = if promo_done {
                copy::text(
                    "Enabled · status pill and lock screen card active",
                    "已开启顶部胶囊与锁屏实时状态展示",
                    "已開啟頂部膠囊與鎖定畫面即時狀態顯示",
                )
            } else if !notif_done {
                copy::text(
                    "Complete notifications first, then enable live capsule promotion",
                    "先开启上方系统通知，再在系统页打开顶部胶囊授权",
                    "先開啟上方系統通知，再在系統頁開啟頂部膠囊授權",
                )
            } else if is_oplus {
                copy::text(
                    "Enable Fluid Cloud / Live Updates on the next screen for the top pill",
                    "在下一页打开「流体云 / 实时更新」开关以在顶部胶囊显示",
                    "在下一頁開啟「流體雲 / 即時更新」開關以在頂部膠囊顯示",
                )
            } else {
                copy::text(
                    "Allow promoted live updates on the next screen for the status bar pill",
                    "在下一页开启实时更新授权以在状态栏顶部胶囊显示",
                    "在下一頁開啟即時更新授權以在狀態列頂部膠囊顯示",
                )
            };
            rows.push(
                checklist_row(
                    "notification-setup-step-promoted",
                    2,
                    promo_title,
                    promo_detail,
                    promo_done,
                    !notif_done,
                    on_promo,
                )
                .into_element(),
            );
        }

        rows.push(
            view()
                .w_full()
                .h(px(1.0))
                .bg(theme::border_subtle)
                .into_element(),
        );
        let step_num = if show_promoted { 3 } else { 2 };
        let battery_detail = if battery_done {
            if is_oplus {
                copy::text(
                    "Unrestricted · tap if background sync pauses to check full background activity",
                    "已忽略电池优化 · 如息屏后仍停更，点此检查「允许完全后台行为」",
                    "已忽略電池最佳化 · 如息屏後仍停更，點此檢查「允許完全背景行為」",
                )
            } else {
                copy::text(
                    "Enabled · background live updates stay synced",
                    "已允许后台无限制实时同步",
                    "已允許背景無限制即時同步",
                )
            }
        } else if is_oplus {
            copy::text(
                "Allow unrestricted battery so the system does not freeze Fluid Cloud sync",
                "防止系统后台冻结导致流体云与灵动岛数据滞后，建议设为无限制",
                "防止系統背景凍結導致即時膠囊資料延遲，建議設為無限制",
            )
        } else {
            copy::text(
                "Disable battery optimization so live cards stay synced in background",
                "忽略电池优化限制，避免切后台断连导致状态卡片不更新",
                "忽略電池最佳化限制，避免切至背景斷線導致狀態卡片不更新",
            )
        };
        rows.push(
            checklist_row(
                "notification-setup-step-battery",
                step_num,
                copy::text("Background real-time sync", "后台实时同步", "背景即時同步"),
                battery_detail,
                battery_done,
                false,
                on_bat,
            )
            .into_element(),
        );

        sheet::sheet_card().flex_col().children(rows)
    })
}

fn checklist_row(
    test_id: &'static str,
    step_num: u8,
    title: &'static str,
    detail: &'static str,
    done: bool,
    secondary_muted: bool,
    on_press: Rc<dyn Fn()>,
) -> impl IntoElement {
    let badge_bg = move || {
        if done {
            theme::accent_success().opacity(0.16)
        } else if secondary_muted {
            theme::fill()
        } else {
            theme::primary().opacity(0.14)
        }
    };
    let badge_fg = move || {
        if done {
            theme::accent_success()
        } else if secondary_muted {
            theme::text_muted()
        } else {
            theme::primary()
        }
    };

    button()
        .test_id(test_id)
        .w_full()
        .min_h(px(62.0))
        .px(px(theme::SPACING_MD))
        .py(px(theme::SPACING_SM))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .active(|style| style.opacity(0.75))
        .on_press(move || on_press())
        .child(
            view()
                .size(px(26.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(badge_bg)
                .items_center()
                .justify_center()
                .child(if done {
                    svg(icon(include_str!("../../assets/icons/check.svg")))
                        .size(px(14.0))
                        .text_color(badge_fg)
                        .into_element()
                } else {
                    text(step_num.to_string())
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(badge_fg)
                        .into_element()
                }),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(title)
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(
                    text(detail)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_secondary),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .px(px(9.0))
                .py(px(4.0))
                .rounded_full()
                .bg(move || {
                    if done {
                        theme::accent_success().opacity(0.14)
                    } else if secondary_muted {
                        theme::fill()
                    } else {
                        theme::primary().opacity(0.14)
                    }
                })
                .child(
                    text(if done {
                        copy::text("Enabled", "已开启", "已開啟")
                    } else {
                        copy::text("Enable", "去开启", "去開啟")
                    })
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || {
                        if done {
                            theme::accent_success()
                        } else if secondary_muted {
                            theme::text_secondary()
                        } else {
                            theme::primary()
                        }
                    }),
                ),
        )
}

fn test_and_troubleshoot_card(
    sys: Signal<LiveUpdatesSystemStatus>,
    test_secs: Signal<u8>,
    troubleshoot_open: Signal<bool>,
    on_send_test: Rc<dyn Fn()>,
) -> impl IntoElement {
    dynamic(move || {
        let status = sys.get();
        if !status.notifications_granted {
            return view().into_element();
        }
        let remaining = test_secs.get();
        let expanded = troubleshoot_open.get();
        let is_oplus = status.is_oplus_family();
        let supports_promoted = status.supports_promoted;
        let on_test = on_send_test.clone();

        let test_label = if remaining > 0 {
            match copy::language() {
                copy::Language::SimplifiedChinese => {
                    format!("测试胶囊与通知展示中（{remaining}s）")
                }
                copy::Language::TraditionalChinese => {
                    format!("測試膠囊與通知顯示中（{remaining}s）")
                }
                _ => format!("Test preview running ({remaining}s)"),
            }
        } else {
            copy::text(
                "Send 10s test capsule & notification",
                "发送 10 秒测试胶囊与通知",
                "傳送 10 秒測試膠囊與通知",
            )
            .to_owned()
        };

        let mut card = sheet::sheet_card()
            .p(px(theme::SPACING_MD))
            .flex_col()
            .gap(px(theme::SPACING_SM))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        text(copy::text(
                            "Verify it works right now",
                            "立即验证生效状态",
                            "立即驗證生效狀態",
                        ))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                    )
                    .child(
                        action::tonal(test_label, move || on_test())
                            .test_id("notification-setup-test-btn")
                            .h(px(34.0))
                            .px(px(theme::SPACING_MD)),
                    ),
            )
            .child(
                button()
                    .test_id("notification-setup-troubleshoot-toggle")
                    .w_full()
                    .min_h(px(32.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .active(|style| style.opacity(0.65))
                    .on_press(move || troubleshoot_open.update(|open| *open = !*open))
                    .child(
                        svg(icon(if expanded {
                            include_str!("../../assets/icons/chevron-down.svg")
                        } else {
                            include_str!("../../assets/icons/chevron-right.svg")
                        }))
                        .size(px(14.0))
                        .text_color(theme::text_secondary),
                    )
                    .child(
                        text(copy::text(
                            "Not seeing the status pill or notification?",
                            "没看到顶部胶囊或通知？查看排障指引",
                            "沒看到頂部膠囊或通知？查看排障指引",
                        ))
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_secondary),
                    ),
            );

        if expanded {
            let tip_1 = if supports_promoted && is_oplus {
                copy::text(
                    "1. Open System Settings -> Notifications & status bar -> Fluid Cloud and turn on Vibex.",
                    "1. 检查「系统设置 → 通知与状态栏 → 流体云」中已开启 Vibex。",
                    "1. 檢查「系統設定 → 通知與狀態列 → 流體雲」中已開啟 Vibex。",
                )
            } else if supports_promoted {
                copy::text(
                    "1. Open System Settings -> App notifications -> Live updates and allow promoted ongoing alerts.",
                    "1. 检查「系统设置 → 应用通知 → 实时更新」中已允许 Vibex 置顶展示。",
                    "1. 檢查「系統設定 → 應用通知 → 即時更新」中已允許 Vibex 置頂顯示。",
                )
            } else {
                copy::text(
                    "1. Swipe down the notification shade or lock the screen to inspect the live status card.",
                    "1. 下拉通知栏或锁屏查看实时状态卡片（Android 16+ 支持状态栏顶部胶囊）。",
                    "1. 下拉通知列或鎖定螢幕查看即時狀態卡片（Android 16+ 支援狀態列頂部膠囊）。",
                )
            };
            let tip_2 = if is_oplus {
                copy::text(
                    "2. In App Battery usage, enable Allow background activity so sleep does not pause updates.",
                    "2. 在应用耗电管理中开启「允许完全后台行为」，防止息屏后系统冻结连接。",
                    "2. 在應用耗電管理中開啟「允許完全背景行為」，防止息屏後系統凍結連線。",
                )
            } else {
                copy::text(
                    "2. Check Do Not Disturb and lock screen notification visibility in system settings.",
                    "2. 检查系统是否开启了勿扰模式，或隐藏了锁屏通知内容。",
                    "2. 檢查系統是否開啟了勿擾模式，或隱藏了鎖定畫面通知內容。",
                )
            };
            card = card.child(
                view()
                    .test_id("notification-setup-troubleshoot-body")
                    .w_full()
                    .px(px(theme::SPACING_SM))
                    .py(px(theme::SPACING_SM))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .bg(theme::fill)
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(tip_1)
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_secondary),
                    )
                    .child(
                        text(tip_2)
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_secondary),
                    ),
            );
        }

        card.into_element()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    #[component]
    fn OnboardingHarness() -> impl IntoElement {
        let open = signal(true);
        let live_enabled = signal(true);
        let status = signal(LiveUpdatesSystemStatus {
            sdk_int: 36,
            supports_promoted: true,
            notifications_granted: false,
            promoted_granted: false,
            battery_unrestricted: false,
            oem_brand: "color_os".to_owned(),
            rom_badge: "ColorOS 16".to_owned(),
        });
        let test_secs = signal(0u8);
        let notif_clicks = signal(0u32);
        let promo_clicks = signal(0u32);
        let battery_clicks = signal(0u32);
        let test_clicks = signal(0u32);

        let host = NotificationSetupSheetHost {
            open,
            live_updates_enabled: live_enabled,
            system_status: status,
            test_remaining_secs: test_secs,
            on_request_notifications: Rc::new(move || {
                notif_clicks.update(|n| *n += 1);
                status.update(|s| s.notifications_granted = true);
            }),
            on_open_promotion_settings: Rc::new(move || {
                promo_clicks.update(|n| *n += 1);
                status.update(|s| s.promoted_granted = true);
            }),
            on_open_battery_settings: Rc::new(move || {
                battery_clicks.update(|n| *n += 1);
                status.update(|s| s.battery_unrestricted = true);
            }),
            on_send_test: Rc::new(move || {
                test_clicks.update(|n| *n += 1);
                test_secs.set(10);
            }),
            on_close: Rc::new(move || open.set(false)),
        };

        view()
            .size_full()
            .child(notification_setup_sheet(host))
            .child(text(move || {
                format!(
                    "counts={},{},{},{}",
                    notif_clicks.get(),
                    promo_clicks.get(),
                    battery_clicks.get(),
                    test_clicks.get()
                )
            }))
    }

    #[test]
    fn onboarding_sheet_advances_through_all_three_steps_and_enables_test_preview() {
        let mut cfg = EngineConfig::new(Root::of::<OnboardingHarness>());
        cfg.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(cfg).unwrap();

        app.wait_for("id:notification-setup-sheet").unwrap();
        app.wait_for("text:Allow notifications").unwrap();
        app.press("id:notification-setup-primary-cta").unwrap();

        app.wait_for("text:Enable Fluid Cloud").unwrap();
        app.press("id:notification-setup-primary-cta").unwrap();

        app.wait_for("text:Allow background sync").unwrap();
        app.press("id:notification-setup-primary-cta").unwrap();

        app.wait_for("id:notification-setup-done").unwrap();
        app.press("id:notification-setup-footer-test").unwrap();
        app.wait_for("counts=1,1,1,1").unwrap();
        app.wait_for("text:Preview active (10s left)").unwrap();

        app.press("id:notification-setup-troubleshoot-toggle")
            .unwrap();
        app.wait_for("id:notification-setup-troubleshoot-body")
            .unwrap();
    }
}
