//! The between-runtime page: connecting, or an unreachable runtime.
//!
//! The GPUI client shows this page whenever the phone has a credential but no
//! live connection: a wordmark, a status dot, and — once the connection is
//! lost — the way back (retry, switch, disconnect). The `nsh` client has the
//! same page so a failed connection never leaves the reader on a blank
//! conversation with a red line at the bottom.

use std::rc::Rc;

use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    copy, theme,
    ui::{action, brand},
    update,
};

/// Where the phone stands with the runtime it is trying to reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// The transport is being opened, or reopened after a drop.
    Connecting,
    /// The runtime answers.
    Online,
    /// The runtime did not answer; the page offers its ways back.
    Offline,
}

impl ConnectionState {
    /// The colour of the status dot.
    fn dot(self) -> Hsla {
        match self {
            Self::Connecting => theme::color_token("warning"),
            Self::Online => theme::color_token("chart-1"),
            Self::Offline => theme::accent_red(),
        }
    }
}

/// What the connecting page may do, and the state it shows.
#[derive(Clone)]
pub struct ConnectingHost {
    pub state: Signal<ConnectionState>,
    /// Why the last attempt failed, when it did.
    pub error: Signal<Option<SharedString>>,
    pub on_retry: Rc<dyn Fn()>,
    pub on_switch_runtime: Rc<dyn Fn()>,
    pub on_disconnect: Rc<dyn Fn()>,
    /// Opens the settings sheet over the page.
    pub on_open_settings: Rc<dyn Fn()>,
}

/// The page.
pub fn connecting(host: ConnectingHost) -> impl IntoElement {
    let state = host.state;
    let error = host.error;
    let on_retry = host.on_retry.clone();
    let on_switch = host.on_switch_runtime.clone();
    let on_disconnect = host.on_disconnect.clone();
    let on_open_settings = host.on_open_settings.clone();

    view()
        .flex_1()
        .relative()
        .items_center()
        .justify_center()
        .bg(theme::block_page_adaptive())
        .pl_safe_area_plus(px(theme::SPACING_XL))
        .pr_safe_area_plus(px(theme::SPACING_XL))
        .pt_safe_area()
        .pb_safe_area()
        .gap(px(theme::SPACING_MD))
        .child(brand::wordmark())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded(px(4.0))
                        .bg(move || state.get().dot()),
                )
                .child(
                    text(move || match state.get() {
                        ConnectionState::Connecting => copy::text(
                            "Connecting to desktop...",
                            "正在连接桌面端…",
                            "正在連線桌面版…",
                        ),
                        ConnectionState::Online => copy::text("Connected", "已连接", "已連線"),
                        ConnectionState::Offline => {
                            copy::text("Desktop is unavailable", "桌面端不可用", "桌面版無法使用")
                        }
                    })
                    .text_size(px(theme::font_detail()))
                    .text_color(theme::text_secondary),
                ),
        )
        .child(when(
            move || error.get().is_some(),
            move || {
                text(move || error.get().unwrap_or_default())
                    .max_w(px(320.0))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::accent_red)
            },
        ))
        .child(
            view()
                .w(px(300.0))
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .pt(px(theme::SPACING_SM))
                .child(when(move || state.get() != ConnectionState::Connecting, {
                    let on_retry = on_retry.clone();
                    move || {
                        let on_retry = on_retry.clone();
                        action::primary(
                            copy::text("Retry", "重试", "重試"),
                            icon(include_str!("../../assets/icons/refresh.svg")),
                            move || on_retry(),
                        )
                        .w_full()
                    }
                }))
                .child({
                    let on_switch = on_switch.clone();
                    // Page-level alternatives take the filled block, not an
                    // outline: these buttons sit directly on the page, and the
                    // pairing page's own entries are the same shape. An
                    // outlined row here reads as a card the page does not have.
                    action::block(
                        copy::text("Switch runtime", "切换运行时", "切換執行環境"),
                        icon(include_str!("../../assets/icons/refresh.svg")),
                        move || on_switch(),
                    )
                    .w_full()
                })
                .child({
                    let on_disconnect = on_disconnect.clone();
                    action::block(
                        copy::text("Disconnect", "断开连接", "中斷連線"),
                        icon(include_str!("../../assets/icons/plug-zap.svg")),
                        move || on_disconnect(),
                    )
                    .w_full()
                }),
        )
        .child(
            view()
                .absolute()
                .top_0()
                .right(move || px(safe_area().right.0 + 8.0))
                .pt_safe_area()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(update::floating_button())
                        .child(action::floating_icon(
                            icon(include_str!("../../assets/icons/settings.svg")),
                            copy::text("Settings", "设置", "設定"),
                            move || on_open_settings(),
                        )),
                ),
        )
}

/// An SVG from this crate's assets, drawn inline.
fn icon(markup: &'static str) -> ImageSrc {
    ImageSrc::svg_markup(markup)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use nsh_core::prelude::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    use super::{ConnectingHost, ConnectionState, connecting};
    use crate::update::{self, Availability};

    #[component]
    fn ConnectingWithUpdate() -> impl IntoElement {
        let state = signal(ConnectionState::Connecting);
        let settings_opens = signal(0u32);
        let installed = signal(None::<SharedString>);
        update::status().set(Availability::Available {
            version: "9.9.9".to_owned(),
            download: Some("https://example.com/vibex-9.9.9.apk".to_owned()),
        });
        spawn(async move {
            loop {
                timer(std::time::Duration::from_millis(20)).await;
                if let Some(url) = update::take_install() {
                    installed.set(Some(url.into()));
                    break;
                }
            }
        });
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let host = ConnectingHost {
            state,
            error: signal(None),
            on_retry: noop.clone(),
            on_switch_runtime: Rc::new(move || state.set(ConnectionState::Offline)),
            on_disconnect: noop,
            on_open_settings: Rc::new(move || settings_opens.update(|count| *count += 1)),
        };
        view()
            .size_full()
            .child(connecting(host))
            .child(text(move || {
                format!("settings-opens={}", settings_opens.get())
            }))
            .child(when(
                move || installed.get().is_some(),
                move || text(move || installed.get().unwrap_or_default()),
            ))
    }

    #[test]
    fn connecting_page_exposes_top_right_update_and_settings_controls() {
        let config = EngineConfig::new(Root::of::<ConnectingWithUpdate>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Connecting to desktop...").unwrap();
        app.wait_for("role:button[Install update]").unwrap();
        app.wait_for("role:button[Settings]").unwrap();

        let update_bounds = app
            .screen()
            .layout("role:button[Install update]")
            .unwrap()
            .expect("update button on connecting page")
            .bounds;
        let settings_bounds = app
            .screen()
            .layout("role:button[Settings]")
            .unwrap()
            .expect("settings button on connecting page")
            .bounds;
        let switch_bounds = app
            .screen()
            .layout("role:button[Switch runtime]")
            .unwrap()
            .expect("switch runtime button on connecting page")
            .bounds;
        assert!(
            update_bounds.origin.x.0 + update_bounds.size.width.0 <= settings_bounds.origin.x.0,
            "update button must sit to the left of Settings: update={update_bounds:?}, settings={settings_bounds:?}"
        );
        assert!(
            (update_bounds.origin.y.0 - settings_bounds.origin.y.0).abs() < 1.0,
            "update button must align vertically with Settings: update={update_bounds:?}, settings={settings_bounds:?}"
        );
        assert!(
            settings_bounds.origin.y.0 + settings_bounds.size.height.0 <= switch_bounds.origin.y.0,
            "top-right controls must not overlap page actions: settings={settings_bounds:?}, switch={switch_bounds:?}"
        );

        // Settings must work while still connecting.
        app.press("role:button[Settings]").unwrap();
        app.wait_for("settings-opens=1").unwrap();

        // Transition to Offline and confirm Settings stays accessible.
        app.press("role:button[Switch runtime]").unwrap();
        app.wait_for("Desktop is unavailable").unwrap();
        app.press("role:button[Settings]").unwrap();
        app.wait_for("settings-opens=2").unwrap();

        // Tapping the floating update button queues the install URL.
        app.press("role:button[Install update]").unwrap();
        app.wait_for("text:https://example.com/vibex-9.9.9.apk")
            .unwrap();
    }
}
