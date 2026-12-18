//! Dedicated GPUI modal overlay hosting `TerminalSurface` for interactive
//! Agent CLI authentication sessions launched from the NSH Config Center.
//!
//! Keeps PTY rendering (`TerminalSurface`, backed by either
//! `LocalTerminalTransport` or remote `RemoteTerminalTransport`) cleanly
//! isolated from NSH `vibex-management-ui`, while returning keyboard focus to
//! the embedded NSH `AppView` whenever the modal is hidden or closed.

use gpui::{
    AnyElement, Context, Focusable as _, InteractiveElement as _, IntoElement as _, MouseDownEvent,
    ParentElement as _, Styled as _, Window, div, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};

use super::{
    AgentAuthTerminalState, ManagementCenter, management_locale_text, management_status_badge,
};

impl ManagementCenter {
    /// Restore keyboard focus to the embedded NSH Config Center `AppView`.
    pub(super) fn focus_nsh_surface(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.nsh.host.as_ref().map(|host| host.view.clone()) {
            view.focus_handle(cx).focus(window, cx);
        }
    }

    /// Hide the interactive CLI authentication terminal modal without
    /// terminating the running PTY session, returning focus to NSH.
    pub(super) fn hide_auth_terminal_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nsh.auth_terminal_modal_open = false;
        self.focus_nsh_surface(window, cx);
        cx.notify();
    }

    /// Render the floating GPUI `TerminalSurface` modal overlay when an
    /// interactive Agent CLI sign-in terminal is active and visible.
    pub(super) fn render_auth_terminal_modal_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.nsh.auth_terminal_modal_open || self.agent_auth_terminal.is_none() {
            return None;
        }
        self.ensure_agent_auth_terminal_surface(window, cx);

        let terminal_status = match self.agent_auth_terminal_state {
            Some(AgentAuthTerminalState::Running) => {
                management_locale_text("Sign-in in progress", "正在登录", "正在登入")
            }
            Some(AgentAuthTerminalState::Succeeded) => {
                management_locale_text("Sign-in completed", "登录已完成", "登入已完成")
            }
            Some(AgentAuthTerminalState::Failed) => {
                management_locale_text("Sign-in failed", "登录失败", "登入失敗")
            }
            None => management_locale_text("Sign-in terminal", "登录终端", "登入終端"),
        };

        let is_running = self.agent_auth_terminal_state == Some(AgentAuthTerminalState::Running);
        let close_label = if is_running {
            management_locale_text("Stop sign-in", "终止登录", "終止登入")
        } else {
            management_locale_text("Close", "关闭", "關閉")
        };

        let agent_label = self
            .selected_agent_id
            .as_deref()
            .map(|id| self.agent_label_or_id(id))
            .unwrap_or_else(|| management_locale_text("Agent", "Agent", "Agent").to_string());

        let terminal_body: AnyElement =
            if let Some((_, terminal)) = self.agent_auth_terminal_surface.as_ref() {
                div()
                    .w_full()
                    .h(px(400.0))
                    .min_h(px(260.0))
                    .overflow_hidden()
                    .rounded(px(8.0))
                    .bg(cx.theme().background)
                    .child(terminal.clone())
                    .into_any_element()
            } else {
                h_flex()
                    .w_full()
                    .h(px(300.0))
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .rounded(px(8.0))
                    .bg(cx.theme().secondary.opacity(0.35))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(management_locale_text(
                                "Connecting to Agent authentication terminal",
                                "正在连接 Agent 认证终端",
                                "正在連線至 Agent 驗證終端",
                            )),
                    )
                    .into_any_element()
            };

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::default()
                                    .path("icons/vibex/file-terminal.svg")
                                    .size(px(16.0))
                                    .text_color(cx.theme().foreground),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(format!(
                                        "{agent_label} · {}",
                                        management_locale_text(
                                            "Sign-in terminal",
                                            "登录终端",
                                            "登入終端",
                                        )
                                    )),
                            )
                            .child(management_status_badge(terminal_status.to_string(), cx)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(management_locale_text(
                                "Complete interactive CLI authentication below. Closing stops the session and refreshes credentials.",
                                "在下方终端完成交互式 CLI 认证。关闭将结束本次会话并刷新登录凭证。",
                                "在下方終端完成互動式 CLI 驗證。關閉將結束本次工作階段並重新整理憑證。",
                            )),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("agent-auth-terminal-modal-hide")
                            .small()
                            .secondary()
                            .label(management_locale_text("Hide", "隐藏", "隱藏"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.hide_auth_terminal_modal(window, cx);
                            })),
                    )
                    .child(
                        Button::new("agent-auth-terminal-modal-close")
                            .small()
                            .danger()
                            .icon(IconName::Close)
                            .label(close_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.nsh.auth_terminal_modal_open = false;
                                this.close_agent_auth_terminal(cx);
                                this.focus_nsh_surface(window, cx);
                            })),
                    ),
            );

        let modal_card = v_flex()
            .id("agent-auth-terminal-modal-card")
            .w(px(760.0))
            .max_w(px(920.0))
            .p_4()
            .gap_3()
            .rounded(px(12.0))
            .bg(cx.theme().popover)
            .shadow_lg()
            .on_mouse_down(gpui::MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .child(header)
            .child(terminal_body);

        let backdrop = div()
            .id("agent-auth-terminal-modal-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .bg(gpui::black().opacity(0.45))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.hide_auth_terminal_modal(window, cx);
                }),
            )
            .child(modal_card);

        Some(backdrop.into_any_element())
    }
}
