//! Operator Access settings page.
//!
//! Manages the runtime's local/headless Operator Access surface (listener
//! configuration, service principals, one-time token issuance/rotation,
//! revocation, and recent audit log) over [`vibex_backend::ManagementBackend`]
//! so it works identically against both local and remote runtimes.

use chrono::{Local, TimeZone};
use gpui::{
    Anchor, AnyElement, App, ClipboardItem, Context, Entity, Hsla, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _,
    Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    notification::NotificationType,
    switch::Switch,
    v_flex,
};
use vibex_backend::{BackendError, MutationRequest};
use vibex_core::{
    DEFAULT_OPERATOR_HOST, DEFAULT_OPERATOR_PORT, DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE,
    OperatorApprovalDecision, OperatorApprovalPolicy, OperatorAuditListRequest,
    OperatorAuditOutcome, OperatorAuditRecord, OperatorConfig, OperatorIssueTokenRequest,
    OperatorIssuedToken, OperatorPreset, OperatorPrincipal, OperatorPrincipalId,
    OperatorPrincipalStatus, OperatorRotateTokenRequest, OperatorStatusSnapshot,
};

use crate::app::{SETTINGS_PAGE_PADDING_X, VibexWorkbench};
use crate::hint_layer::{self, hint_notification};
use crate::locale;
use crate::theme;

/// One hint family for this page so newer feedback replaces older cards.
struct OperatorAccessHint;

struct PendingHint {
    tone: NotificationType,
    message: SharedString,
    copy_text: Option<SharedString>,
}

struct IssuedSecretBanner {
    display_name: String,
    principal_id: String,
    secret: String,
    rotated: bool,
}

struct OperatorReloadSnapshot {
    status: OperatorStatusSnapshot,
    principals: Vec<OperatorPrincipal>,
    audit: Vec<OperatorAuditRecord>,
}

pub struct OperatorAccessView {
    workbench: WeakEntity<VibexWorkbench>,
    // Listener configuration form state
    enabled: bool,
    public_mode: bool,
    listen_host_input: Entity<InputState>,
    listen_port_input: Entity<InputState>,
    allowed_hosts_input: Entity<InputState>,
    allowed_origins_input: Entity<InputState>,
    default_rate_limit_input: Entity<InputState>,
    // Issue token form state
    token_name_input: Entity<InputState>,
    token_preset: OperatorPreset,
    token_ttl_days_input: Entity<InputState>,
    token_workspaces_input: Entity<InputState>,
    token_agents_input: Entity<InputState>,
    token_approval_default: OperatorApprovalDecision,
    token_rate_limit_input: Entity<InputState>,
    // Live backend state
    status: Option<OperatorStatusSnapshot>,
    principals: Vec<OperatorPrincipal>,
    audit: Vec<OperatorAuditRecord>,
    last_issued: Option<IssuedSecretBanner>,
    pending_revoke: Option<OperatorPrincipalId>,
    pending_config_sync: Option<OperatorConfig>,
    pending_hint: Option<PendingHint>,
    loading: bool,
    loaded: bool,
    busy: bool,
    task: Option<gpui::Task<()>>,
}

impl OperatorAccessView {
    pub fn new(
        workbench: WeakEntity<VibexWorkbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let listen_host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(DEFAULT_OPERATOR_HOST)
                .placeholder(DEFAULT_OPERATOR_HOST)
        });
        let listen_port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(DEFAULT_OPERATOR_PORT.to_string())
                .placeholder(DEFAULT_OPERATOR_PORT.to_string())
        });
        let allowed_hosts_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("operator.example.com, 100.64.0.10:8766")
        });
        let allowed_origins_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Empty rejects browser Origin headers",
                "留空将拒绝所有浏览器 Origin 头",
                "留空將拒絕所有瀏覽器 Origin 標頭",
            ))
        });
        let default_rate_limit_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE.to_string())
                .placeholder(DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE.to_string())
        });

        let token_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "e.g. OpenClaw CI Operator",
                "例如 OpenClaw CI 操作员",
                "例如 OpenClaw CI 操作員",
            ))
        });
        let token_ttl_days_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("30")
                .placeholder("30")
        });
        let token_workspaces_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "/path/to/repo1, /path/to/repo2 (empty = all)",
                "/path/to/repo1, /path/to/repo2（留空表示全部）",
                "/path/to/repo1, /path/to/repo2（留空表示全部）",
            ))
        });
        let token_agents_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "codex, claude-code (empty = all)",
                "codex, claude-code（留空表示全部）",
                "codex, claude-code（留空表示全部）",
            ))
        });
        let token_rate_limit_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Inherit default",
                "继承默认值",
                "繼承預設值",
            ))
        });

        Self {
            workbench,
            enabled: false,
            public_mode: false,
            listen_host_input,
            listen_port_input,
            allowed_hosts_input,
            allowed_origins_input,
            default_rate_limit_input,
            token_name_input,
            token_preset: OperatorPreset::Operator,
            token_ttl_days_input,
            token_workspaces_input,
            token_agents_input,
            token_approval_default: OperatorApprovalDecision::Escalate,
            token_rate_limit_input,
            status: None,
            principals: Vec::new(),
            audit: Vec::new(),
            last_issued: None,
            pending_revoke: None,
            pending_config_sync: None,
            pending_hint: None,
            loading: false,
            loaded: false,
            busy: false,
            task: None,
        }
    }

    fn backend(&self, cx: &App) -> Option<vibex_backend::BackendFacade> {
        self.workbench
            .read_with(cx, |workbench, _| workbench.backend_facade())
            .ok()
            .flatten()
    }

    pub fn reload_public(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    fn hint(&mut self, tone: NotificationType, message: impl Into<SharedString>) {
        self.pending_hint = Some(PendingHint {
            tone,
            message: message.into(),
            copy_text: None,
        });
    }

    fn hint_with_copy(
        &mut self,
        tone: NotificationType,
        message: impl Into<SharedString>,
        copy_text: impl Into<SharedString>,
    ) {
        self.pending_hint = Some(PendingHint {
            tone,
            message: message.into(),
            copy_text: Some(copy_text.into()),
        });
    }

    fn present_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_hint.take() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            let hint = hint_notification(pending.tone, pending.message)
                .id::<OperatorAccessHint>()
                .autohide(!matches!(pending.tone, NotificationType::Error));
            let hint = match pending.copy_text {
                Some(copy_text) => hint.copy_text(copy_text),
                None => hint,
            };
            hint_layer::push(window, hint, cx);
        });
    }

    fn apply_pending_config_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.pending_config_sync.take() else {
            return;
        };
        self.enabled = config.enabled;
        self.public_mode = config.public_mode;
        self.listen_host_input.update(cx, |input, cx| {
            input.set_value(config.listen_host.clone(), window, cx);
        });
        self.listen_port_input.update(cx, |input, cx| {
            input.set_value(config.listen_port.to_string(), window, cx);
        });
        self.allowed_hosts_input.update(cx, |input, cx| {
            input.set_value(config.allowed_hosts.join(", "), window, cx);
        });
        self.allowed_origins_input.update(cx, |input, cx| {
            input.set_value(config.allowed_origins.join(", "), window, cx);
        });
        self.default_rate_limit_input.update(cx, |input, cx| {
            input.set_value(config.rate_limit_per_minute.to_string(), window, cx);
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let Some(backend) = self.backend(cx) else {
            self.loading = false;
            self.loaded = true;
            self.hint(
                NotificationType::Error,
                locale::text(
                    "The runtime has no active backend.",
                    "当前运行时没有活动后端。",
                    "目前執行階段沒有作用中的後端。",
                ),
            );
            cx.notify();
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let status = backend
                .management()
                .operator_status()
                .await
                .map_err(backend_error)?;
            let principals = backend
                .management()
                .list_operator_principals()
                .await
                .map_err(backend_error)?;
            let audit = backend
                .management()
                .list_operator_audit(OperatorAuditListRequest {
                    principal_id: None,
                    limit: Some(50),
                })
                .await
                .map_err(backend_error)?;
            Ok::<OperatorReloadSnapshot, String>(OperatorReloadSnapshot {
                status,
                principals,
                audit,
            })
        });
        self.task = Some(cx.spawn(
            async move |weak: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = match runner.await {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                };
                let _ = weak.update(cx, |this, cx| {
                    this.loading = false;
                    this.loaded = true;
                    match result {
                        Ok(snapshot) => {
                            this.pending_config_sync = Some(snapshot.status.config.clone());
                            this.status = Some(snapshot.status);
                            this.principals = snapshot.principals;
                            this.audit = snapshot.audit;
                        }
                        Err(error) => this.hint(NotificationType::Error, error),
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn save_config(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let listen_host = self.listen_host_input.read(cx).value().trim().to_string();
        if listen_host.is_empty() {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Listen host must not be empty.",
                    "监听地址不能为空。",
                    "監聽位址不能為空。",
                ),
            );
            cx.notify();
            return;
        }
        let Ok(listen_port) = self
            .listen_port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
        else {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Listen port must be a number between 0 and 65535.",
                    "监听端口必须是 0 到 65535 之间的数字。",
                    "監聽連接埠必須是 0 到 65535 之間的數字。",
                ),
            );
            cx.notify();
            return;
        };
        let Ok(rate_limit_per_minute) = self
            .default_rate_limit_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
        else {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Default rate limit must be a positive integer.",
                    "默认速率限制必须是正整数。",
                    "預設速率限制必須是正整數。",
                ),
            );
            cx.notify();
            return;
        };
        let allowed_hosts = parse_csv(self.allowed_hosts_input.read(cx).value().as_ref());
        let allowed_origins = parse_csv(self.allowed_origins_input.read(cx).value().as_ref());

        let base = self
            .status
            .as_ref()
            .map(|status| status.config.clone())
            .unwrap_or_default();
        let next = OperatorConfig {
            enabled: self.enabled,
            listen_host,
            listen_port,
            public_mode: self.public_mode,
            allowed_hosts,
            allowed_origins,
            rate_limit_per_minute,
            ..base
        };
        if let Err(error) = next.validate() {
            self.hint(
                NotificationType::Error,
                format!("{}: {}", error.code, error.message),
            );
            cx.notify();
            return;
        }

        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.busy = true;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .update_operator_config(MutationRequest::new(next))
                .await
                .map_err(backend_error)
        });
        self.task = Some(cx.spawn(
            async move |weak: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = match runner.await {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                };
                let _ = weak.update(cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(status) => {
                            this.pending_config_sync = Some(status.config.clone());
                            this.status = Some(status);
                            this.hint(
                                NotificationType::Success,
                                locale::text(
                                    "Operator Access configuration saved.",
                                    "操作员访问配置已保存。",
                                    "操作員存取設定已儲存。",
                                ),
                            );
                        }
                        Err(error) => this.hint(NotificationType::Error, error),
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn issue_token(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let display_name = self.token_name_input.read(cx).value().trim().to_string();
        if display_name.is_empty() {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Enter a display name for the operator principal.",
                    "请为操作员主体输入显示名称。",
                    "請為操作員主體輸入顯示名稱。",
                ),
            );
            cx.notify();
            return;
        }
        let Some(ttl_days) = self
            .token_ttl_days_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|days| *days > 0)
        else {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "TTL days must be a positive integer.",
                    "有效天数必须是正整数。",
                    "有效天數必須是正整數。",
                ),
            );
            cx.notify();
            return;
        };
        let rate_raw = self
            .token_rate_limit_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let rate_limit_per_minute = if rate_raw.is_empty() {
            None
        } else {
            match rate_raw.parse::<u32>().ok().filter(|v| *v > 0) {
                Some(value) => Some(value),
                None => {
                    self.hint(
                        NotificationType::Error,
                        locale::text(
                            "Rate limit override must be a positive integer or empty.",
                            "速率限制覆盖值必须是正整数或留空。",
                            "速率限制覆蓋值必須是正整數或留空。",
                        ),
                    );
                    cx.notify();
                    return;
                }
            }
        };

        let workspace_allowlist = parse_csv(self.token_workspaces_input.read(cx).value().as_ref());
        let agent_allowlist = parse_csv(self.token_agents_input.read(cx).value().as_ref());
        let approval_policy = Some(OperatorApprovalPolicy {
            rules: Vec::new(),
            default_decision: self.token_approval_default,
            elicitation_decision: self.token_approval_default,
        });

        let request = OperatorIssueTokenRequest {
            display_name,
            preset: self.token_preset,
            extra_scopes: Vec::new(),
            ttl_days,
            workspace_allowlist,
            agent_allowlist,
            approval_policy,
            rate_limit_per_minute,
            webhook_url: None,
            webhook_secret: None,
        };
        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.busy = true;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .issue_operator_token(MutationRequest::new(request))
                .await
                .map_err(backend_error)
        });
        self.task = Some(cx.spawn(
            async move |weak: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = match runner.await {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                };
                let _ = weak.update(cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(issued) => this.handle_issued_secret(issued, false, cx),
                        Err(error) => this.hint(NotificationType::Error, error),
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn rotate_token(&mut self, principal_id: OperatorPrincipalId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.busy = true;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .rotate_operator_token(MutationRequest::new(OperatorRotateTokenRequest {
                    principal_id,
                    overlap_seconds: 300,
                    extend_ttl_days: None,
                }))
                .await
                .map_err(backend_error)
        });
        self.task = Some(cx.spawn(
            async move |weak: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = match runner.await {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                };
                let _ = weak.update(cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(issued) => this.handle_issued_secret(issued, true, cx),
                        Err(error) => this.hint(NotificationType::Error, error),
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn handle_issued_secret(
        &mut self,
        issued: OperatorIssuedToken,
        rotated: bool,
        cx: &mut Context<Self>,
    ) {
        let message = if rotated {
            locale::text(
                "Token rotated (previous token remains valid for 5 minutes). Copy the new secret now; it will not be shown again.",
                "令牌已轮换（旧令牌将在 5 分钟宽限期内继续有效）。请立即复制新密钥，此后将不再显示。",
                "權杖已輪換（舊權杖將在 5 分鐘寬限期內繼續有效）。請立即複製新密鑰，此後將不再顯示。",
            )
        } else {
            locale::text(
                "Operator token issued. Copy the secret now; it will not be shown again.",
                "操作员令牌已签发。请立即复制密钥，此后将不再显示。",
                "操作員權杖已簽發。請立即複製密鑰，此後將不再顯示。",
            )
        };
        self.hint_with_copy(NotificationType::Success, message, issued.secret.clone());
        self.last_issued = Some(IssuedSecretBanner {
            display_name: issued.principal.display_name.clone(),
            principal_id: issued.principal.principal_id.to_string(),
            secret: issued.secret,
            rotated,
        });
        self.loaded = false;
        self.loading = false;
        self.reload(cx);
    }

    fn revoke_principal(&mut self, principal_id: OperatorPrincipalId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.busy = true;
        self.pending_revoke = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .revoke_operator_principal(MutationRequest::new(principal_id))
                .await
                .map_err(backend_error)
        });
        self.task = Some(cx.spawn(
            async move |weak: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = match runner.await {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                };
                let _ = weak.update(cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(principal) => {
                            this.hint(
                                NotificationType::Success,
                                format!(
                                    "{}: {}",
                                    locale::text("Revoked principal", "已撤销主体", "已撤銷主體"),
                                    principal.display_name
                                ),
                            );
                            this.loaded = false;
                            this.loading = false;
                            this.reload(cx);
                        }
                        Err(error) => this.hint(NotificationType::Error, error),
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn status_badge(&self, cx: &App) -> AnyElement {
        let (color, label) = match &self.status {
            Some(status) if status.running => (
                cx.theme().success,
                locale::text("Running", "运行中", "執行中"),
            ),
            Some(status) if status.config.enabled => (
                cx.theme().warning,
                locale::text("Stopped", "已停止", "已停止"),
            ),
            _ => (
                cx.theme().muted_foreground,
                locale::text("Disabled", "未启用", "未啟用"),
            ),
        };
        h_flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(color.opacity(0.14))
            .child(div().flex_none().size(px(7.0)).rounded_full().bg(color))
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(color)
                    .child(label),
            )
            .into_any_element()
    }

    fn render_secret_banner(
        &self,
        banner: &IssuedSecretBanner,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = cx.theme().warning;
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let secret_copy = banner.secret.clone();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .p_4()
            .rounded(px(10.0))
            .border_1()
            .border_color(accent.opacity(0.45))
            .bg(accent.opacity(0.08))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(foreground)
                            .child(if banner.rotated {
                                locale::text(
                                    "New rotated secret (shown once)",
                                    "轮换后的新密钥（仅显示一次）",
                                    "輪換後的新密鑰（僅顯示一次）",
                                )
                            } else {
                                locale::text(
                                    "One-time operator secret (shown once)",
                                    "一次性操作员密钥（仅显示一次）",
                                    "一次性操作員密鑰（僅顯示一次）",
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                Button::new("operator-secret-copy")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Copy)
                                    .label(locale::text("Copy secret", "复制密钥", "複製密鑰"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            secret_copy.clone(),
                                        ));
                                    }),
                            )
                            .child(
                                Button::new("operator-secret-dismiss")
                                    .xsmall()
                                    .ghost()
                                    .label(locale::text("Dismiss", "关闭", "關閉"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.last_issued = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{} ({})", banner.display_name, banner.principal_id)),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .bg(cx.theme().background)
                    .text_xs()
                    .font_semibold()
                    .text_color(foreground)
                    .whitespace_normal()
                    .child(banner.secret.clone()),
            )
            .into_any_element()
    }

    fn render_listener_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;

        let active_count = self
            .status
            .as_ref()
            .map(|status| status.active_principals)
            .unwrap_or(0);
        let endpoint = self
            .status
            .as_ref()
            .and_then(|status| status.endpoint.clone());

        let mut rows = vec![
            h_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .items_center()
                .justify_between()
                .child(row_text(
                    locale::text("Listener status", "监听状态", "監聽狀態"),
                    Some(format!(
                        "{}: {active_count}",
                        locale::text("Active principals", "活跃主体数", "活躍主體數")
                    )),
                    cx,
                ))
                .child(self.status_badge(cx))
                .into_any_element(),
        ];

        if let Some(endpoint) = endpoint {
            let mcp_url = format!("{endpoint}/operator/mcp");
            let endpoint_copy = endpoint.clone();
            let mcp_copy = mcp_url.clone();
            rows.push(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .py_3()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child(locale::text(
                                "Bound endpoint & Streamable HTTP MCP",
                                "监听地址与 Streamable HTTP MCP",
                                "監聽位址與 Streamable HTTP MCP",
                            )))
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(foreground)
                                    .whitespace_normal()
                                    .child(endpoint),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(mcp_url),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                Button::new("operator-copy-endpoint")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Copy)
                                    .label(locale::text("Endpoint", "复制地址", "複製位址"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            endpoint_copy.clone(),
                                        ));
                                    }),
                            )
                            .child(
                                Button::new("operator-copy-mcp")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Copy)
                                    .label(locale::text("MCP URL", "复制 MCP", "複製 MCP"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            mcp_copy.clone(),
                                        ));
                                    }),
                            ),
                    )
                    .into_any_element(),
            );
        }

        rows.push(
            h_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .items_center()
                .justify_between()
                .child(row_text(
                    locale::text(
                        "Enable Operator Access",
                        "启用操作员访问",
                        "啟用操作員存取",
                    ),
                    Some(
                        locale::text(
                            "Disabled by default. Exposes authenticated MCP and JSON tool endpoints.",
                            "默认关闭。启用后将提供带认证的 MCP 与 JSON 工具端点。",
                            "預設關閉。啟用後將提供帶驗證的 MCP 與 JSON 工具端點。",
                        )
                        .to_string(),
                    ),
                    cx,
                ))
                .child(
                    Switch::new("operator-enabled-switch")
                        .small()
                        .checked(self.enabled)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.enabled = *checked;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        );

        rows.push(
            h_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .items_start()
                .child(field(
                    locale::text("Listen host", "监听主机", "監聽主機"),
                    Input::new(&self.listen_host_input)
                        .small()
                        .w_full()
                        .into_any_element(),
                    cx,
                ))
                .child(
                    div().w(px(120.0)).flex_none().child(field(
                        locale::text("Port", "端口", "連接埠"),
                        Input::new(&self.listen_port_input)
                            .small()
                            .w_full()
                            .into_any_element(),
                        cx,
                    )),
                )
                .child(
                    div().w(px(140.0)).flex_none().child(field(
                        locale::text("Rate limit / min", "默认限流/分", "預設限流/分"),
                        Input::new(&self.default_rate_limit_input)
                            .small()
                            .w_full()
                            .into_any_element(),
                        cx,
                    )),
                )
                .into_any_element(),
        );

        rows.push(
            h_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .items_center()
                .justify_between()
                .child(row_text(
                    locale::text(
                        "Allow non-loopback bind (public mode)",
                        "允许非回环地址绑定（公网模式）",
                        "允許非回環位址綁定（公網模式）",
                    ),
                    Some(
                        locale::text(
                            "Required for non-loopback hosts behind TLS or a tailnet; also requires Allowed Hosts.",
                            "绑定非回环地址时必须开启并放在 TLS 或内网代理之后，同时必须填写允许的 Host。",
                            "綁定非回環位址時必須開啟並置於 TLS 或內網代理之後，同時必須填寫允許的 Host。",
                        )
                        .to_string(),
                    ),
                    cx,
                ))
                .child(
                    Switch::new("operator-public-mode-switch")
                        .small()
                        .checked(self.public_mode)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.public_mode = *checked;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        );

        rows.push(
            v_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .child(field(
                    locale::text(
                        "Allowed Host headers (comma-separated)",
                        "允许的 Host 头（逗号分隔）",
                        "允許的 Host 標頭（逗號分隔）",
                    ),
                    Input::new(&self.allowed_hosts_input)
                        .small()
                        .w_full()
                        .into_any_element(),
                    cx,
                ))
                .child(field(
                    locale::text(
                        "Allowed browser Origins (comma-separated)",
                        "允许的浏览器 Origin（逗号分隔）",
                        "允許的瀏覽器 Origin（逗號分隔）",
                    ),
                    Input::new(&self.allowed_origins_input)
                        .small()
                        .w_full()
                        .into_any_element(),
                    cx,
                ))
                .child(
                    h_flex().w_full().justify_end().child(
                        Button::new("operator-config-save")
                            .small()
                            .primary()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .label(locale::text("Save configuration", "保存配置", "儲存設定"))
                            .on_click(cx.listener(|this, _, _, cx| this.save_config(cx))),
                    ),
                )
                .into_any_element(),
        );

        section(
            locale::text("Listener & security", "监听与安全", "監聽與安全"),
            Some(
                locale::text(
                    "Changes apply immediately to the running listener without restarting Vibex.",
                    "保存后会立即应用到当前运行中的监听器，无需重启 Vibex。",
                    "儲存後會立即套用到目前執行中的監聽器，無需重啟 Vibex。",
                )
                .to_string(),
            ),
            panel(rows, is_dark, border),
            cx,
        )
    }

    fn render_issue_token_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;

        let preset_buttons = [
            (
                OperatorPreset::Observer,
                "observer",
                locale::text("Observer", "只读观察者", "唯讀觀察者"),
            ),
            (
                OperatorPreset::Operator,
                "operator",
                locale::text("Operator", "操作员", "操作員"),
            ),
            (
                OperatorPreset::Approver,
                "approver",
                locale::text("Approver", "审批员", "審批員"),
            ),
            (
                OperatorPreset::Admin,
                "admin",
                locale::text("Admin", "管理员", "管理員"),
            ),
        ];

        let decision_buttons = [
            (
                OperatorApprovalDecision::Escalate,
                "escalate",
                locale::text("Escalate", "转交人工", "轉交人工"),
            ),
            (
                OperatorApprovalDecision::Allow,
                "allow",
                locale::text("Allow", "允许", "允許"),
            ),
            (
                OperatorApprovalDecision::Deny,
                "deny",
                locale::text("Deny", "拒绝", "拒絕"),
            ),
        ];

        let form =
            v_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .items_start()
                        .child(field(
                            locale::text("Display name", "显示名称", "顯示名稱"),
                            Input::new(&self.token_name_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        ))
                        .child(
                            div().w(px(110.0)).flex_none().child(field(
                                locale::text("TTL (days)", "有效期（天）", "有效期（天）"),
                                Input::new(&self.token_ttl_days_input)
                                    .small()
                                    .w_full()
                                    .into_any_element(),
                                cx,
                            )),
                        )
                        .child(
                            div().w(px(130.0)).flex_none().child(field(
                                locale::text("Rate limit / min", "限流/分钟", "限流/分鐘"),
                                Input::new(&self.token_rate_limit_input)
                                    .small()
                                    .w_full()
                                    .into_any_element(),
                                cx,
                            )),
                        ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(locale::text(
                            "Scope preset",
                            "权限预设",
                            "權限預設",
                        )))
                        .child(h_flex().flex_wrap().gap_2().children(
                            preset_buttons.into_iter().map(|(preset, id, label)| {
                                let selected = self.token_preset == preset;
                                Button::new(SharedString::from(format!("operator-preset-{id}")))
                                    .xsmall()
                                    .outline()
                                    .selected(selected)
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.token_preset = preset;
                                        cx.notify();
                                    }))
                            }),
                        )),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(locale::text(
                            "Default approval policy decision",
                            "默认审批策略决策",
                            "預設審批策略決策",
                        )))
                        .child(h_flex().flex_wrap().gap_2().children(
                            decision_buttons.into_iter().map(|(decision, id, label)| {
                                let selected = self.token_approval_default == decision;
                                Button::new(SharedString::from(format!("operator-decision-{id}")))
                                    .xsmall()
                                    .outline()
                                    .selected(selected)
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.token_approval_default = decision;
                                        cx.notify();
                                    }))
                            }),
                        )),
                )
                .child(field(
                    locale::text(
                        "Workspace allowlist (comma-separated)",
                        "工作区白名单（逗号分隔）",
                        "工作區白名單（逗號分隔）",
                    ),
                    Input::new(&self.token_workspaces_input)
                        .small()
                        .w_full()
                        .into_any_element(),
                    cx,
                ))
                .child(field(
                    locale::text(
                        "Agent allowlist (comma-separated)",
                        "Agent 白名单（逗号分隔）",
                        "Agent 白名單（逗號分隔）",
                    ),
                    Input::new(&self.token_agents_input)
                        .small()
                        .w_full()
                        .into_any_element(),
                    cx,
                ))
                .child(
                    h_flex().w_full().justify_end().child(
                        Button::new("operator-issue-token")
                            .small()
                            .primary()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .label(locale::text("Issue token", "签发令牌", "簽發權杖"))
                            .on_click(cx.listener(|this, _, _, cx| this.issue_token(cx))),
                    ),
                )
                .into_any_element();

        section(
            locale::text("Issue operator token", "签发操作员令牌", "簽發操作員權杖"),
            Some(
                locale::text(
                    "Tokens are hashed with SHA-256 in vibex.db. High-risk scopes (files.write, sessions.delete) require explicit CLI grants.",
                    "令牌在 vibex.db 中以 SHA-256 哈希保存。高风险权限（files.write、sessions.delete）需通过 CLI 显式授予。",
                    "權杖在 vibex.db 中以 SHA-256 雜湊保存。高風險權限（files.write、sessions.delete）需透過 CLI 明確授予。",
                )
                .to_string(),
            ),
            panel(vec![form], is_dark, border),
            cx,
        )
    }

    fn render_principals_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let danger = cx.theme().danger;

        let mut rows = Vec::new();
        if self.principals.is_empty() {
            rows.push(
                h_flex()
                    .w_full()
                    .py_3()
                    .child(div().text_xs().text_color(muted).child(locale::text(
                        "No operator principals issued yet.",
                        "尚未签发任何操作员主体。",
                        "尚未簽發任何操作員主體。",
                    )))
                    .into_any_element(),
            );
        } else {
            for principal in &self.principals {
                let principal_id = principal.principal_id.clone();
                let id_key = principal.principal_id.to_string();
                let is_active = principal.status == OperatorPrincipalStatus::Active;
                let confirming_revoke = self.pending_revoke.as_ref() == Some(&principal_id);
                let status_color = if is_active { success } else { muted };
                let status_label = if is_active {
                    locale::text("Active", "有效", "有效")
                } else {
                    locale::text("Revoked", "已撤销", "已撤銷")
                };

                let ws_summary = if principal.workspace_allowlist.is_empty() {
                    locale::text("all workspaces", "全部工作区", "全部工作區").to_string()
                } else {
                    format!(
                        "{} {}",
                        principal.workspace_allowlist.len(),
                        locale::text("workspaces", "个工作区", "個工作區")
                    )
                };
                let agent_summary = if principal.agent_allowlist.is_empty() {
                    locale::text("all agents", "全部 Agent", "全部 Agent").to_string()
                } else {
                    format!(
                        "{} {}",
                        principal.agent_allowlist.len(),
                        locale::text("agents", "个 Agent", "個 Agent")
                    )
                };
                let meta = format!(
                    "{} · {} scopes · {ws_summary} · {agent_summary} · expires {}",
                    principal.principal_id,
                    principal.scopes.len(),
                    format_timestamp(principal.expires_at_ms),
                );

                let actions = if !is_active {
                    h_flex().flex_none().into_any_element()
                } else if confirming_revoke {
                    let confirm_id = principal_id.clone();
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!(
                                "operator-revoke-cancel-{id_key}"
                            )))
                            .xsmall()
                            .ghost()
                            .label(locale::text("Cancel", "取消", "取消"))
                            .on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.pending_revoke = None;
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "operator-revoke-confirm-{id_key}"
                            )))
                            .xsmall()
                            .danger()
                            .disabled(self.busy)
                            .label(locale::text("Confirm revoke", "确认撤销", "確認撤銷"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.revoke_principal(confirm_id.clone(), cx);
                                },
                            )),
                        )
                        .into_any_element()
                } else {
                    let rotate_id = principal_id.clone();
                    let revoke_id = principal_id.clone();
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!("operator-rotate-{id_key}")))
                                .xsmall()
                                .outline()
                                .disabled(self.busy)
                                .label(locale::text("Rotate", "轮换", "輪換"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rotate_token(rotate_id.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("operator-revoke-{id_key}")))
                                .xsmall()
                                .ghost()
                                .text_color(danger)
                                .disabled(self.busy)
                                .label(locale::text("Revoke", "撤销", "撤銷"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pending_revoke = Some(revoke_id.clone());
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                };

                rows.push(
                    h_flex()
                        .id(SharedString::from(format!("operator-principal-{id_key}")))
                        .w_full()
                        .min_w_0()
                        .py_3()
                        .gap_3()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .child(principal.display_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(status_color.opacity(0.14))
                                                .text_xs()
                                                .text_color(status_color)
                                                .child(status_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .whitespace_normal()
                                        .child(meta),
                                ),
                        )
                        .child(actions)
                        .into_any_element(),
                );
            }
        }

        section(
            locale::text("Service principals", "服务主体", "服務主體"),
            Some(format!(
                "{} ({})",
                locale::text(
                    "Rotating keeps the old token valid for 5 minutes; revoking disconnects live SSE streams immediately.",
                    "轮换令牌会为旧令牌保留 5 分钟宽限期；撤销主体会立即断开活跃的 SSE 流。",
                    "輪換權杖會為舊權杖保留 5 分鐘寬限期；撤銷主體會立即斷開活躍的 SSE 串流。",
                ),
                self.principals.len()
            )),
            panel(rows, is_dark, border),
            cx,
        )
    }

    fn render_audit_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let warning = cx.theme().warning;
        let danger = cx.theme().danger;

        let mut rows = Vec::new();
        if self.audit.is_empty() {
            rows.push(
                h_flex()
                    .w_full()
                    .py_3()
                    .child(div().text_xs().text_color(muted).child(locale::text(
                        "No operator tool calls recorded yet.",
                        "尚未记录任何操作员工具调用。",
                        "尚未記錄任何操作員工具呼叫。",
                    )))
                    .into_any_element(),
            );
        } else {
            for record in &self.audit {
                let (color, label) = match record.outcome {
                    OperatorAuditOutcome::Ok => (success, "ok"),
                    OperatorAuditOutcome::Denied => (warning, "denied"),
                    OperatorAuditOutcome::Error => (danger, "error"),
                };
                let principal = record
                    .principal_id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "unauthenticated".to_string());
                let error_suffix = record
                    .error_code
                    .as_deref()
                    .map(|code| format!(" · {code}"))
                    .unwrap_or_default();
                let detail = format!(
                    "{principal} · {} ms{error_suffix} · {}",
                    record.duration_ms,
                    format_timestamp(record.created_at_ms),
                );
                rows.push(
                    h_flex()
                        .id(SharedString::from(format!(
                            "operator-audit-{}",
                            record.audit_id
                        )))
                        .w_full()
                        .min_w_0()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .flex_none()
                                .px_2()
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(color.opacity(0.14))
                                .text_xs()
                                .font_semibold()
                                .text_color(color)
                                .child(label),
                        )
                        .child(row_text(record.tool_name.clone(), Some(detail), cx))
                        .into_any_element(),
                );
            }
        }

        section(
            locale::text("Recent audit log", "最近审计日志", "最近稽核日誌"),
            Some(format!(
                "{} ({})",
                locale::text(
                    "Latest operator tool calls persisted in vibex.db.",
                    "保存在 vibex.db 中的最新操作员工具调用记录。",
                    "儲存在 vibex.db 中的最新操作員工具呼叫記錄。",
                ),
                self.audit.len()
            )),
            panel(rows, is_dark, border),
            cx,
        )
    }
}

impl Render for OperatorAccessView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.loaded && !self.loading {
            self.reload(cx);
        }
        self.apply_pending_config_sync(window, cx);
        self.present_hint(window, cx);

        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        let header = h_flex()
            .w_full()
            .min_w_0()
            .justify_between()
            .flex_wrap()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .text_color(foreground)
                            .child(locale::text(
                                "Operator access",
                                "操作员访问",
                                "操作員存取",
                            )),
                    )
                    .child(div().text_xs().whitespace_normal().text_color(muted).child(
                        locale::text(
                            "Allow external orchestrators and MCP clients to drive Vibex with scoped tokens, approval policies, and audit logs.",
                            "允许外部编排器和 MCP 客户端使用作用域令牌、审批策略与审计日志控制 Vibex。",
                            "允許外部編排器與 MCP 用戶端使用作用域權杖、審批策略與稽核日誌控制 Vibex。",
                        ),
                    )),
            )
            .child(
                Button::new("operator-access-refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .label(locale::text("Refresh", "刷新", "重新整理"))
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            );

        v_flex()
            .id("operator-access-page")
            .w_full()
            .min_w_0()
            .gap_6()
            .px(px(SETTINGS_PAGE_PADDING_X))
            .py_8()
            .text_color(foreground)
            .child(header)
            .when_some(self.last_issued.as_ref(), |this, banner| {
                this.child(self.render_secret_banner(banner, cx))
            })
            .child(self.render_listener_section(cx))
            .child(self.render_issue_token_section(cx))
            .child(self.render_principals_section(cx))
            .child(self.render_audit_section(cx))
    }
}

fn panel(rows: Vec<AnyElement>, is_dark: bool, border: Hsla) -> AnyElement {
    let mut separated = Vec::with_capacity(rows.len().saturating_mul(2));
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            separated.push(
                div()
                    .flex_none()
                    .h(px(1.0))
                    .bg(border.opacity(0.5))
                    .into_any_element(),
            );
        }
        separated.push(row);
    }
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(px(10.0))
        .bg(theme::module_surface(is_dark))
        .px_4()
        .py_1()
        .children(separated)
        .into_any_element()
}

fn section(
    title: &'static str,
    description: Option<String>,
    body: AnyElement,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(div().text_sm().font_semibold().child(title))
                .when_some(description, |this, description| {
                    this.child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .text_color(muted)
                            .child(description),
                    )
                }),
        )
        .child(body)
        .into_any_element()
}

fn row_text(title: impl IntoElement, description: Option<String>, cx: &App) -> AnyElement {
    let foreground = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(foreground)
                .whitespace_normal()
                .child(title),
        )
        .when_some(description, |this, description| {
            this.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(description),
            )
        })
        .into_any_element()
}

fn field(label: &'static str, input: AnyElement, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(div().text_xs().text_color(muted).child(label))
        .child(input)
        .into_any_element()
}

fn parse_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

fn format_timestamp(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| ms.to_string())
}

fn backend_error(error: BackendError) -> String {
    format!("{}: {}", error.code, error.message)
}
