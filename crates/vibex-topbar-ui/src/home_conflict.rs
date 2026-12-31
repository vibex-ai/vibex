//! Native Shell (`nsh`) Remote Vibex Home Conflict dialog.
//!
//! Shown when switching to or provisioning an SSH remote runtime whose target
//! `VIBEX_HOME` is currently held by another Vibex instance (for example, a
//! remote Desktop app or TUI). Strictly follows the borderless tonal
//! color-block design system, supports live theme/font/locale changes, and
//! informs the user that their chosen connection mode will be remembered for
//! future connections (editable anytime in Remote Instances).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures_util::StreamExt;
use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    controls::{icon_btn, primary_btn, secondary_btn, status_pill, tonal_card},
    icons,
    theme::{
        TopbarAppearance, TopbarLocale, TopbarTheme, TopbarThemePalette, apply_ui_font, with_alpha,
    },
};

/// Immutable snapshot pushed from the desktop host to [`SshHomeConflictRoot`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SshHomeConflictSnapshot {
    pub revision: u64,
    pub locale: TopbarLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<TopbarThemePalette>,
    pub appearance: TopbarAppearance,
    /// Display name of the remote process holding the directory (e.g. "Vibex Desktop").
    pub owner_label: String,
    /// Optional version string already prefixed with `" v..."` or empty.
    pub version_suffix: String,
    /// Remote `VIBEX_HOME` directory path being contested.
    pub home_path: String,
    /// Whether live activity metrics were inspected from the remote host.
    pub controllable: bool,
    pub active_turns: usize,
    pub active_terminals: usize,
    pub connected_clients: usize,
    pub can_attach: bool,
    pub can_yield: bool,
    pub upgrade_required: bool,
}

/// User actions emitted from [`SshHomeConflictRoot`] to the desktop host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshHomeConflictCommand {
    /// Attach directly to the running remote host and remember `Attach`.
    Attach,
    /// Cooperatively take over as `vibex-server` and remember `TakeOver`.
    TakeOver,
    /// Trigger an SSH runtime upgrade when the remote server is too old.
    UpgradeRuntime,
    /// Copy the remote home directory path to the system clipboard.
    CopyHomePath(String),
    /// Dismiss the dialog without connecting.
    Close,
}

/// Shared host ↔ NSH bridge for [`SshHomeConflictRoot`].
pub struct SshHomeConflictBridge {
    latest: Mutex<SshHomeConflictSnapshot>,
    subscribers: Mutex<Vec<UnboundedSender<SshHomeConflictSnapshot>>>,
    command_tx: UnboundedSender<SshHomeConflictCommand>,
    reduced_motion: AtomicBool,
}

impl SshHomeConflictBridge {
    pub fn new(
        initial: SshHomeConflictSnapshot,
    ) -> (Arc<Self>, UnboundedReceiver<SshHomeConflictCommand>) {
        let (command_tx, command_rx) = mpsc::unbounded();
        let reduced = initial.appearance.reduced_motion;
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            subscribers: Mutex::new(Vec::new()),
            command_tx,
            reduced_motion: AtomicBool::new(reduced),
        });
        (bridge, command_rx)
    }

    pub fn latest_snapshot(&self) -> SshHomeConflictSnapshot {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: SshHomeConflictSnapshot) {
        self.reduced_motion
            .store(snapshot.appearance.reduced_motion, Ordering::Relaxed);
        *self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot.clone();
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<SshHomeConflictSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    pub fn send(&self, cmd: SshHomeConflictCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }
}

fn use_conflict_bridge() -> (Arc<SshHomeConflictBridge>, Signal<SshHomeConflictSnapshot>) {
    let bridge: Arc<SshHomeConflictBridge> = engine_context::<Arc<SshHomeConflictBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| SshHomeConflictBridge::new(SshHomeConflictSnapshot::default()).0);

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

/// Root NSH component for the SSH remote home conflict dialog.
#[component]
pub fn SshHomeConflictRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_conflict_bridge();
    let copied = signal(false);

    let b_esc = bridge.clone();
    on_key("Escape", move |_| {
        b_esc.send(SshHomeConflictCommand::Close);
    });

    let b_render = bridge.clone();
    dynamic(move || {
        let snap = snapshot.get();
        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
        let is_copied = copied.get();
        let root = render_conflict_dialog(&snap, theme, is_copied, copied, b_render.clone());
        apply_ui_font(root, &snap.appearance).into_element()
    })
}

fn render_conflict_dialog(
    snap: &SshHomeConflictSnapshot,
    theme: TopbarTheme,
    is_copied: bool,
    copied_sig: Signal<bool>,
    bridge: Arc<SshHomeConflictBridge>,
) -> View {
    let locale = snap.locale;
    let has_active_work =
        snap.active_turns > 0 || snap.active_terminals > 0 || snap.connected_clients > 0;
    let accent_icon_color =
        if snap.upgrade_required || (!snap.can_attach && !snap.can_yield) || has_active_work {
            theme.warning
        } else {
            theme.primary
        };

    // Header
    let b_close = bridge.clone();
    let owner_sentence = locale.tr_fmt(
        "{owner}{version} is currently using this Vibex home directory on the remote host.",
        "{owner}{version} 正在远端主机上使用此 Vibex 数据目录。",
        "{owner}{version} 正在遠端主機上使用此 Vibex 資料目錄。",
        &[
            ("owner", snap.owner_label.clone()),
            ("version", snap.version_suffix.clone()),
        ],
    );

    let header = view()
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(12.0))
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_start()
                .gap(px(12.0))
                .child(
                    view()
                        .size(px(36.0))
                        .rounded(px(10.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .bg(theme.status_pill_bg(accent_icon_color))
                        .child(
                            svg(icons::alert_triangle())
                                .size(px(18.0))
                                .text_color(accent_icon_color),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(locale.tr(
                                "Remote Vibex home is in use",
                                "远端 Vibex 目录正在使用中",
                                "遠端 Vibex 目錄正在使用中",
                            ))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(owner_sentence)
                                .text_size(px(12.5))
                                .text_color(theme.fg_secondary),
                        ),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            28.0,
            15.0,
            theme.fg_muted,
            Some(theme.card_bg()),
            false,
            theme,
            move || b_close.send(SshHomeConflictCommand::Close),
        ));

    // Scrollable middle content
    let mut body = view()
        .flex_col()
        .w_full()
        .px(px(20.0))
        .pb(px(14.0))
        .gap(px(12.0));

    // Recessed monospace home directory path block
    if !snap.home_path.is_empty() {
        let path_copy = snap.home_path.clone();
        let b_copy = bridge.clone();
        let mut path_txt = text(snap.home_path.clone())
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(12.0))
            .text_color(theme.fg)
            .truncate();
        if let Some(cf) = snap.appearance.code_font_shared() {
            path_txt = path_txt.font_family(cf);
        }

        body = body.child(
            tonal_card(theme)
                .px(px(12.0))
                .py(px(9.0))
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
                        .gap(px(8.0))
                        .child(
                            svg(icons::terminal())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        )
                        .child(path_txt),
                )
                .child(icon_btn(
                    if is_copied {
                        icons::check()
                    } else {
                        icons::copy()
                    },
                    26.0,
                    13.5,
                    if is_copied {
                        theme.success
                    } else {
                        theme.fg_muted
                    },
                    Some(theme.tile_bg()),
                    false,
                    theme,
                    move || {
                        copied_sig.set(true);
                        b_copy.send(SshHomeConflictCommand::CopyHomePath(path_copy.clone()));
                    },
                )),
        );
    }

    // Live activity KPI strip
    if snap.controllable {
        body = body.child(
            view()
                .flex_row()
                .w_full()
                .gap(px(8.0))
                .child(metric_tile(
                    locale.tr("Running Agents", "运行中 Agent", "執行中 Agent"),
                    snap.active_turns,
                    if snap.active_turns > 0 {
                        theme.warning
                    } else {
                        theme.fg_secondary
                    },
                    theme,
                ))
                .child(metric_tile(
                    locale.tr("Active terminals", "活跃终端", "活躍終端"),
                    snap.active_terminals,
                    if snap.active_terminals > 0 {
                        theme.primary
                    } else {
                        theme.fg_secondary
                    },
                    theme,
                ))
                .child(metric_tile(
                    locale.tr("Connected clients", "已连客户端", "已連用戶端"),
                    snap.connected_clients,
                    if snap.connected_clients > 0 {
                        theme.primary
                    } else {
                        theme.fg_secondary
                    },
                    theme,
                )),
        );
    }

    // Mode comparison cards or warning guidance
    if snap.upgrade_required || (!snap.can_attach && !snap.can_yield) {
        let guidance = if snap.upgrade_required {
            locale.tr(
                "The installed remote vibex-server is too old to attach to or take over an active home. Update the SSH runtime first, then reconnect.",
                "远端已安装的 vibex-server 版本过旧，暂不支持直接附着或接管正在使用中的目录。请先更新 SSH 运行时，完成后再重新连接。",
                "遠端已安裝的 vibex-server 版本過舊，暫不支援直接附著或接管正在使用中的目錄。請先更新 SSH 執行階段，完成後再重新連線。",
            )
        } else {
            locale.tr(
                "Could not inspect the active remote host to attach or take over automatically. Update the SSH runtime or close the remote Vibex instance, then try again.",
                "无法探测远端占用该目录的 Vibex 实例，暂不能自动附着或接管。请先更新 SSH 运行时，或关闭远端正在运行的 Vibex 实例后重试。",
                "無法探測遠端佔用該目錄的 Vibex 執行個體，暫時無法自動附著或接管。請先更新 SSH 執行階段，或關閉遠端正在執行的 Vibex 執行個體後重試。",
            )
        };
        body = body.child(
            view()
                .w_full()
                .rounded(px(12.0))
                .p(px(12.0))
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .bg(with_alpha(
                    theme.warning,
                    if theme.dark { 0.14 } else { 0.10 },
                ))
                .child(
                    svg(icons::alert_triangle())
                        .size(px(15.0))
                        .flex_shrink_0()
                        .text_color(theme.warning),
                )
                .child(
                    text(guidance)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg),
                ),
        );
    } else {
        let mut options_col = view().flex_col().w_full().gap(px(8.0));

        if snap.can_attach {
            let b_attach = bridge.clone();
            options_col = options_col.child(mode_option_card(
                icons::link(),
                locale.tr(
                    "Attach without interrupting",
                    "直接附着使用",
                    "直接附著使用",
                ),
                locale.tr(
                    "Share the running remote host immediately without interrupting active sessions or terminals.",
                    "在不打断现有会话与终端的情况下立即共享远端连接。",
                    "在不中斷現有工作階段與終端的情況下立即共用遠端連線。",
                ),
                has_active_work.then(|| locale.tr("Recommended", "推荐", "推薦")),
                true,
                theme,
                move || b_attach.send(SshHomeConflictCommand::Attach),
            ));
        }

        if snap.can_yield {
            let b_takeover = bridge.clone();
            options_col = options_col.child(mode_option_card(
                icons::server(),
                locale.tr(
                    "Take over as background server",
                    "接管为后台服务",
                    "接管為背景服務",
                ),
                locale.tr(
                    "Gracefully release the lock and switch this home to a standalone background server (remote Desktop or TUI re-attaches automatically).",
                    "优雅让出目录锁并切换为独立后台服务（远端桌面端或 TUI 会自动转为本地客户端附着）。",
                    "優雅讓出目錄鎖並切換為獨立背景服務（遠端桌面端或 TUI 會自動轉為本機用戶端附著）。",
                ),
                None,
                false,
                theme,
                move || b_takeover.send(SshHomeConflictCommand::TakeOver),
            ));
        }

        body = body.child(options_col);

        // Remember-choice notice
        body = body.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .bg(theme.card_bg())
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(icons::info())
                        .size(px(13.5))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    text(locale.tr(
                        "Your choice will be saved for this instance and reused automatically. You can change it anytime in Remote Instances.",
                        "本次选择将为该实例自动记住，下次连接将直接使用该方式；你可随时在「远程实例」详情中修改。",
                        "本次選擇將為此執行個體自動記住，下次連線將直接使用該方式；你可隨時在「遠端執行個體」詳情中修改。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                ),
        );
    }

    // Footer action bar
    let b_cancel = bridge.clone();
    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    actions = actions.child(secondary_btn(
        locale.tr("Cancel", "取消", "取消"),
        None,
        false,
        false,
        32.0,
        theme,
        move || b_cancel.send(SshHomeConflictCommand::Close),
    ));

    if snap.upgrade_required {
        let b_up = bridge.clone();
        actions = actions.child(primary_btn(
            locale.tr("Update runtime", "更新运行时", "更新執行階段"),
            Some(icons::download()),
            false,
            32.0,
            theme,
            move || b_up.send(SshHomeConflictCommand::UpgradeRuntime),
        ));
    }
    if snap.can_yield {
        let b_takeover = bridge.clone();
        actions = actions.child(secondary_btn(
            locale.tr(
                "Take over as background server",
                "接管为后台服务",
                "接管為背景服務",
            ),
            None,
            false,
            false,
            32.0,
            theme,
            move || b_takeover.send(SshHomeConflictCommand::TakeOver),
        ));
    }
    if snap.can_attach {
        let b_attach = bridge.clone();
        actions = actions.child(primary_btn(
            locale.tr(
                "Attach without interrupting",
                "直接附着使用",
                "直接附著使用",
            ),
            None,
            false,
            32.0,
            theme,
            move || b_attach.send(SshHomeConflictCommand::Attach),
        ));
    }

    let footer = view()
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_end()
        .px(px(20.0))
        .py(px(13.0))
        .bg(theme.footer_bg())
        .child(actions);

    view()
        .w_full()
        .h_full()
        .flex_col()
        .overflow_hidden()
        .bg(theme.shell_bg())
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .smooth_wheel(true)
                .child(body),
        )
        .child(footer)
}

fn metric_tile(label: &str, value: usize, value_color: Hsla, theme: TopbarTheme) -> View {
    tonal_card(theme)
        .flex_1()
        .min_w(px(0.0))
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(2.0))
        .child(
            text(value.to_string())
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .tabular_nums()
                .text_color(value_color),
        )
        .child(
            text(label.to_string())
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        )
}

#[allow(clippy::too_many_arguments)]
fn mode_option_card(
    icon: ImageSrc,
    title: &str,
    description: &str,
    badge: Option<&str>,
    emphasized: bool,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let base_bg = if emphasized {
        theme.selected_row_bg()
    } else {
        theme.card_bg()
    };
    let hover_bg = if emphasized {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.16 })
    } else {
        theme.hover_row_bg()
    };
    let icon_color = if emphasized {
        theme.primary
    } else {
        theme.fg_secondary
    };
    let icon_bg = if emphasized {
        theme.status_pill_bg(theme.primary)
    } else {
        theme.tile_bg()
    };

    let mut heading = view()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .w_full()
        .child(
            text(title.to_string())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(badge_text) = badge {
        heading = heading.child(status_pill(badge_text, theme.primary, false, theme));
    }

    button()
        .on_press(on_press)
        .w_full()
        .rounded(px(12.0))
        .p(px(12.0))
        .flex_row()
        .items_start()
        .gap(px(11.0))
        .bg(base_bg)
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.opacity(0.88))
        .child(
            view()
                .size(px(30.0))
                .rounded(px(8.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .bg(icon_bg)
                .child(svg(icon).size(px(15.0)).text_color(icon_color)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(heading)
                .child(
                    text(description.to_string())
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                ),
        )
        .child(
            view().flex_shrink_0().pt(px(6.0)).child(
                svg(icons::chevron_right())
                    .size(px(14.0))
                    .text_color(theme.fg_muted),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_home_conflict_bridge_recovers_from_poisoned_mutexes() {
        let initial = SshHomeConflictSnapshot {
            revision: 1,
            owner_label: "Vibex Desktop".to_string(),
            ..Default::default()
        };
        let (bridge, _cmd_rx) = SshHomeConflictBridge::new(initial.clone());

        let poison_latest = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_latest.latest.lock().unwrap();
            panic!("poison latest");
        })
        .join();
        assert!(bridge.latest.lock().is_err());

        let poison_subs = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_subs.subscribers.lock().unwrap();
            panic!("poison subscribers");
        })
        .join();
        assert!(bridge.subscribers.lock().is_err());

        assert_eq!(bridge.latest_snapshot(), initial);

        let mut rx = bridge.subscribe_snapshots();
        assert_eq!(rx.try_recv().unwrap(), initial);

        let updated = SshHomeConflictSnapshot {
            revision: 2,
            owner_label: "vibex-server".to_string(),
            ..Default::default()
        };
        bridge.push_snapshot(updated.clone());
        assert_eq!(bridge.latest_snapshot(), updated);
        assert_eq!(rx.try_recv().unwrap(), updated);
    }
}
