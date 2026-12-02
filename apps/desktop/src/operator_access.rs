//! External Control (Operator Access) settings page.
//!
//! Manages the runtime's local/headless External Control surface (quick-start
//! snippets, listener & security configuration, role presets with transparent
//! 17-scope permission matrices, viewable/copyable access tokens, inline
//! principal editing, revocation & deletion of revoked principals, and audit
//! log) over [`vibex_backend::ManagementBackend`] so it works identically
//! against both local and remote runtimes.

use std::collections::{BTreeSet, HashMap};

use chrono::{Local, TimeZone};
use gpui::{
    Anchor, AnyElement, App, ClipboardItem, Context, Entity, Hsla, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _,
    Theme,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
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
    OperatorPrincipalStatus, OperatorRotateTokenRequest, OperatorScope, OperatorStatusSnapshot,
    OperatorUpdatePrincipalRequest,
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
    principal_id: OperatorPrincipalId,
    secret: String,
    rotated: bool,
}

struct OperatorReloadSnapshot {
    status: OperatorStatusSnapshot,
    principals: Vec<OperatorPrincipal>,
    audit: Vec<OperatorAuditRecord>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectSnippetTab {
    McpHttp,
    HttpCurl,
    McpStdio,
}

struct PrincipalEditDraft {
    principal_id: OperatorPrincipalId,
    display_name: String,
    scopes: BTreeSet<OperatorScope>,
    workspace_allowlist: String,
    agent_allowlist: String,
    rate_limit: String,
    approval_default: OperatorApprovalDecision,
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
    token_scopes: BTreeSet<OperatorScope>,
    token_scopes_expanded: bool,
    token_ttl_days_input: Entity<InputState>,
    token_workspaces_input: Entity<InputState>,
    token_agents_input: Entity<InputState>,
    token_approval_default: OperatorApprovalDecision,
    token_rate_limit_input: Entity<InputState>,
    // Inline principal edit state
    editing_principal_id: Option<OperatorPrincipalId>,
    edit_name_input: Entity<InputState>,
    edit_scopes: BTreeSet<OperatorScope>,
    edit_workspaces_input: Entity<InputState>,
    edit_agents_input: Entity<InputState>,
    edit_rate_limit_input: Entity<InputState>,
    edit_approval_default: OperatorApprovalDecision,
    pending_edit_sync: Option<PrincipalEditDraft>,
    // Quick start / UX state
    guide_expanded: bool,
    guide_user_toggled: bool,
    snippet_tab: ConnectSnippetTab,
    // Viewable secrets (fetched on demand via reveal_operator_token_secret)
    revealed_secrets: HashMap<OperatorPrincipalId, String>,
    revealing_principal: Option<OperatorPrincipalId>,
    // Live backend state
    status: Option<OperatorStatusSnapshot>,
    principals: Vec<OperatorPrincipal>,
    audit: Vec<OperatorAuditRecord>,
    last_issued: Option<IssuedSecretBanner>,
    pending_revoke: Option<OperatorPrincipalId>,
    pending_delete: Option<OperatorPrincipalId>,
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
        let allowed_hosts_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("100.64.0.10, 127.0.0.1, localhost"));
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
                "e.g. Claude Desktop, OpenClaw CI Bot",
                "例如 Claude Desktop、OpenClaw 编排脚本",
                "例如 Claude Desktop、OpenClaw 編排腳本",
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

        let edit_name_input = cx.new(|cx| InputState::new(window, cx));
        let edit_workspaces_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Empty = all workspaces",
                "留空表示全部工作区",
                "留空表示全部工作區",
            ))
        });
        let edit_agents_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Empty = all agents",
                "留空表示全部 Agent",
                "留空表示全部 Agent",
            ))
        });
        let edit_rate_limit_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Inherit default",
                "继承默认值",
                "繼承預設值",
            ))
        });

        let default_scopes: BTreeSet<OperatorScope> =
            OperatorPreset::Operator.scopes().into_iter().collect();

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
            token_scopes: default_scopes,
            token_scopes_expanded: true,
            token_ttl_days_input,
            token_workspaces_input,
            token_agents_input,
            token_approval_default: OperatorApprovalDecision::Escalate,
            token_rate_limit_input,
            editing_principal_id: None,
            edit_name_input,
            edit_scopes: BTreeSet::new(),
            edit_workspaces_input,
            edit_agents_input,
            edit_rate_limit_input,
            edit_approval_default: OperatorApprovalDecision::Escalate,
            pending_edit_sync: None,
            guide_expanded: true,
            guide_user_toggled: false,
            snippet_tab: ConnectSnippetTab::McpHttp,
            revealed_secrets: HashMap::new(),
            revealing_principal: None,
            status: None,
            principals: Vec::new(),
            audit: Vec::new(),
            last_issued: None,
            pending_revoke: None,
            pending_delete: None,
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

    fn copy_with_feedback(&mut self, text: String, label: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.hint(NotificationType::Success, label);
        cx.notify();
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

    fn apply_pending_edit_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.pending_edit_sync.take() else {
            return;
        };
        self.editing_principal_id = Some(draft.principal_id);
        self.edit_scopes = draft.scopes;
        self.edit_approval_default = draft.approval_default;
        self.edit_name_input.update(cx, |input, cx| {
            input.set_value(draft.display_name, window, cx);
        });
        self.edit_workspaces_input.update(cx, |input, cx| {
            input.set_value(draft.workspace_allowlist, window, cx);
        });
        self.edit_agents_input.update(cx, |input, cx| {
            input.set_value(draft.agent_allowlist, window, cx);
        });
        self.edit_rate_limit_input.update(cx, |input, cx| {
            input.set_value(draft.rate_limit, window, cx);
        });
    }

    fn is_config_dirty(&self, cx: &App) -> bool {
        let Some(saved) = self.status.as_ref().map(|status| &status.config) else {
            return false;
        };
        let host = self.listen_host_input.read(cx).value().trim().to_string();
        let port_raw = self.listen_port_input.read(cx).value().trim().to_string();
        let rate_raw = self
            .default_rate_limit_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let allowed_hosts = parse_csv(self.allowed_hosts_input.read(cx).value().as_ref());
        let allowed_origins = parse_csv(self.allowed_origins_input.read(cx).value().as_ref());

        self.enabled != saved.enabled
            || self.public_mode != saved.public_mode
            || host != saved.listen_host
            || port_raw != saved.listen_port.to_string()
            || rate_raw != saved.rate_limit_per_minute.to_string()
            || allowed_hosts != saved.allowed_hosts
            || allowed_origins != saved.allowed_origins
    }

    fn reset_config_form(&mut self, cx: &mut Context<Self>) {
        if let Some(config) = self.status.as_ref().map(|status| status.config.clone()) {
            self.pending_config_sync = Some(config);
            cx.notify();
        }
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
                            if !this.guide_user_toggled {
                                let ready = snapshot.status.running
                                    && snapshot.status.active_principals > 0;
                                this.guide_expanded = !ready;
                            }
                            this.pending_config_sync = Some(snapshot.status.config.clone());
                            // Drop cached secrets for principals that are no longer active.
                            let active_ids: BTreeSet<OperatorPrincipalId> = snapshot
                                .principals
                                .iter()
                                .filter(|p| p.status == OperatorPrincipalStatus::Active)
                                .map(|p| p.principal_id.clone())
                                .collect();
                            this.revealed_secrets
                                .retain(|pid, _| active_ids.contains(pid));
                            if let Some(ref edit_id) = this.editing_principal_id
                                && !active_ids.contains(edit_id)
                            {
                                this.editing_principal_id = None;
                            }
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
                    "监听主机不能为空。",
                    "監聽主機不能為空。",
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
                                    "External control configuration saved and applied.",
                                    "外部控制配置已保存并立即生效。",
                                    "外部控制設定已儲存並立即生效。",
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
                    "Enter a display name for the access token.",
                    "请为访问令牌输入显示名称。",
                    "請為存取權杖輸入顯示名稱。",
                ),
            );
            cx.notify();
            return;
        }
        if self.token_scopes.is_empty() {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Select at least one permission scope.",
                    "请至少勾选一项权限。",
                    "請至少勾選一項權限。",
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

        let selected_preset = matched_preset(&self.token_scopes);
        let custom_scopes = if selected_preset.is_some() {
            None
        } else {
            Some(self.token_scopes.iter().copied().collect())
        };

        let request = OperatorIssueTokenRequest {
            display_name,
            preset: selected_preset.unwrap_or(OperatorPreset::Operator),
            extra_scopes: Vec::new(),
            custom_scopes,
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

    fn begin_edit_principal(&mut self, principal: &OperatorPrincipal, cx: &mut Context<Self>) {
        self.pending_revoke = None;
        self.pending_delete = None;
        let approval_default = principal
            .approval_policy
            .as_ref()
            .map(|p| p.default_decision)
            .unwrap_or(OperatorApprovalDecision::Escalate);
        self.pending_edit_sync = Some(PrincipalEditDraft {
            principal_id: principal.principal_id.clone(),
            display_name: principal.display_name.clone(),
            scopes: principal.scopes.iter().copied().collect(),
            workspace_allowlist: principal.workspace_allowlist.join(", "),
            agent_allowlist: principal.agent_allowlist.join(", "),
            rate_limit: principal
                .rate_limit_per_minute
                .map(|v| v.to_string())
                .unwrap_or_default(),
            approval_default,
        });
        cx.notify();
    }

    fn save_principal_edit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(principal_id) = self.editing_principal_id.clone() else {
            return;
        };
        let display_name = self.edit_name_input.read(cx).value().trim().to_string();
        if display_name.is_empty() {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Display name must not be empty.",
                    "显示名称不能为空。",
                    "顯示名稱不能為空。",
                ),
            );
            cx.notify();
            return;
        }
        if self.edit_scopes.is_empty() {
            self.hint(
                NotificationType::Error,
                locale::text(
                    "Select at least one permission scope.",
                    "请至少保留一项权限。",
                    "請至少保留一項權限。",
                ),
            );
            cx.notify();
            return;
        }
        let rate_raw = self
            .edit_rate_limit_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let (rate_limit_per_minute, clear_rate_limit) = if rate_raw.is_empty() {
            (None, true)
        } else {
            match rate_raw.parse::<u32>().ok().filter(|v| *v > 0) {
                Some(value) => (Some(value), false),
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

        let existing_rules = self
            .principals
            .iter()
            .find(|p| p.principal_id == principal_id)
            .and_then(|p| p.approval_policy.as_ref())
            .map(|policy| policy.rules.clone())
            .unwrap_or_default();

        let request = OperatorUpdatePrincipalRequest {
            principal_id,
            display_name: Some(display_name),
            scopes: Some(self.edit_scopes.iter().copied().collect()),
            workspace_allowlist: Some(parse_csv(
                self.edit_workspaces_input.read(cx).value().as_ref(),
            )),
            agent_allowlist: Some(parse_csv(self.edit_agents_input.read(cx).value().as_ref())),
            approval_policy: Some(OperatorApprovalPolicy {
                rules: existing_rules,
                default_decision: self.edit_approval_default,
                elicitation_decision: self.edit_approval_default,
            }),
            clear_approval_policy: false,
            rate_limit_per_minute,
            clear_rate_limit,
            webhook_url: None,
            clear_webhook: false,
            webhook_secret: None,
        };
        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.busy = true;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .update_operator_principal(MutationRequest::new(request))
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
                        Ok(updated) => {
                            this.editing_principal_id = None;
                            this.hint(
                                NotificationType::Success,
                                format!(
                                    "{}: {}",
                                    locale::text(
                                        "Updated permissions for",
                                        "已更新权限配置",
                                        "已更新權限設定",
                                    ),
                                    updated.display_name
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

    fn reveal_or_copy_secret(
        &mut self,
        principal_id: OperatorPrincipalId,
        copy_immediately: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.revealed_secrets.get(&principal_id).cloned() {
            if copy_immediately {
                self.copy_with_feedback(
                    existing,
                    locale::text("Token copied.", "已复制访问令牌。", "已複製存取權杖。"),
                    cx,
                );
            } else {
                self.revealed_secrets.remove(&principal_id);
                cx.notify();
            }
            return;
        }
        if self.revealing_principal.is_some() {
            return;
        }
        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.revealing_principal = Some(principal_id.clone());
        let pid = principal_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .reveal_operator_token_secret(pid)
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
                    this.revealing_principal = None;
                    match result {
                        Ok(token) => {
                            if copy_immediately {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    token.secret.clone(),
                                ));
                                this.hint(
                                    NotificationType::Success,
                                    locale::text(
                                        "Token copied.",
                                        "已复制访问令牌。",
                                        "已複製存取權杖。",
                                    ),
                                );
                            }
                            this.revealed_secrets.insert(principal_id, token.secret);
                        }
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
                "Token rotated (previous token stays valid for 5 minutes). You can view or copy it anytime below.",
                "令牌已轮换（旧令牌将在 5 分钟宽限期内继续有效）。后续可随时在下方查看或复制。",
                "權杖已輪換（舊權杖將在 5 分鐘寬限期內繼續有效）。後續可隨時在下方檢視或複製。",
            )
        } else {
            locale::text(
                "Access token issued. You can view, copy, or edit its permissions anytime below.",
                "访问令牌已签发。后续可随时在下方查看、复制或修改权限配置。",
                "存取權杖已簽發。後續可隨時在下方檢視、複製或修改權限設定。",
            )
        };
        self.hint_with_copy(NotificationType::Success, message, issued.secret.clone());
        self.revealed_secrets
            .insert(issued.principal.principal_id.clone(), issued.secret.clone());
        self.last_issued = Some(IssuedSecretBanner {
            display_name: issued.principal.display_name.clone(),
            principal_id: issued.principal.principal_id.clone(),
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
                            this.revealed_secrets.remove(&principal.principal_id);
                            if this.editing_principal_id.as_ref() == Some(&principal.principal_id) {
                                this.editing_principal_id = None;
                            }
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

    fn delete_principal(&mut self, principal_id: OperatorPrincipalId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(backend) = self.backend(cx) else {
            return;
        };
        self.busy = true;
        self.pending_delete = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .delete_operator_principal(MutationRequest::new(principal_id))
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
                            if this
                                .last_issued
                                .as_ref()
                                .is_some_and(|b| b.principal_id == principal.principal_id)
                            {
                                this.last_issued = None;
                            }
                            this.hint(
                                NotificationType::Success,
                                format!(
                                    "{}: {}",
                                    locale::text(
                                        "Deleted revoked principal",
                                        "已删除撤销的主体",
                                        "已刪除撤銷的主體",
                                    ),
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

    fn active_endpoint_base(&self) -> String {
        if let Some(endpoint) = self
            .status
            .as_ref()
            .and_then(|status| status.endpoint.as_ref())
        {
            return endpoint.clone();
        }
        let cfg = self
            .status
            .as_ref()
            .map(|s| &s.config)
            .cloned()
            .unwrap_or_default();
        let host = if cfg.listen_host == "0.0.0.0" || cfg.listen_host == "::" {
            cfg.allowed_hosts
                .first()
                .cloned()
                .unwrap_or_else(|| DEFAULT_OPERATOR_HOST.to_string())
        } else {
            cfg.listen_host
        };
        format!("http://{host}:{}", cfg.listen_port)
    }

    fn snippet_token_placeholder(&self) -> String {
        if let Some(banner) = &self.last_issued {
            return banner.secret.clone();
        }
        if let Some(secret) = self.revealed_secrets.values().next() {
            return secret.clone();
        }
        "<VIBEX_OPERATOR_TOKEN>".to_string()
    }

    fn build_connect_snippet(&self, tab: ConnectSnippetTab) -> String {
        let base = self.active_endpoint_base();
        let token = self.snippet_token_placeholder();
        match tab {
            ConnectSnippetTab::McpHttp => format!(
                "{{\n  \"mcpServers\": {{\n    \"vibex\": {{\n      \"type\": \"streamable-http\",\n      \"url\": \"{base}/operator/mcp\",\n      \"headers\": {{\n        \"Authorization\": \"Bearer {token}\"\n      }}\n    }}\n  }}\n}}"
            ),
            ConnectSnippetTab::HttpCurl => format!(
                "# 1) List available tools for this token\ncurl -H \"Authorization: Bearer {token}\" \\\n  {base}/operator/v1/tools\n\n# 2) List sessions\ncurl -X POST {base}/operator/v1/tools/vibex_list_sessions \\\n  -H \"Authorization: Bearer {token}\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{}}'"
            ),
            ConnectSnippetTab::McpStdio => format!(
                "VIBEX_OPERATOR_TOKEN=\"{token}\" \\\nvibex-server operator mcp-stdio --endpoint {base}"
            ),
        }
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

    fn render_quick_start_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let accent = cx.theme().primary;

        let is_running = self.status.as_ref().is_some_and(|s| s.running);
        let has_active_token = self
            .status
            .as_ref()
            .is_some_and(|s| s.active_principals > 0);

        let toggle_icon = if self.guide_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let header_row = h_flex()
            .w_full()
            .min_w_0()
            .py_3()
            .gap_3()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("operator-guide-toggle")
                            .xsmall()
                            .ghost()
                            .icon(toggle_icon)
                            .label(locale::text(
                                "Quick start & connection snippets",
                                "快速上手与接入示例",
                                "快速上手與接入範例",
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.guide_user_toggled = true;
                                this.guide_expanded = !this.guide_expanded;
                                cx.notify();
                            })),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        if is_running && has_active_token {
                            locale::text(
                                "Ready to connect",
                                "已就绪，可直接复制配置接入",
                                "已就緒，可直接複製設定接入",
                            )
                        } else {
                            locale::text(
                                "3 steps to connect MCP clients or scripts",
                                "3 步完成 MCP 客户端或脚本接入",
                                "3 步完成 MCP 用戶端或腳本接入",
                            )
                        },
                    )),
            )
            .into_any_element();

        let mut rows = vec![header_row];

        if self.guide_expanded {
            let step_badge =
                |done: bool, num: &'static str, title: &'static str, desc: &'static str| {
                    let badge_bg = if done {
                        success.opacity(0.16)
                    } else {
                        accent.opacity(0.14)
                    };
                    let badge_fg = if done { success } else { accent };
                    h_flex()
                        .w_full()
                        .h_full()
                        .min_w_0()
                        .items_start()
                        .gap_2()
                        .p_3()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(border.opacity(0.55))
                        .bg(cx.theme().background.opacity(0.6))
                        .child(
                            h_flex()
                                .flex_none()
                                .size(px(20.0))
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(badge_bg)
                                .text_xs()
                                .font_semibold()
                                .text_color(badge_fg)
                                .child(if done { "✓" } else { num }),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(foreground)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .whitespace_normal()
                                        .text_color(muted)
                                        .child(desc),
                                ),
                        )
                };

            let steps = div()
                .grid()
                .grid_cols(3)
                .w_full()
                .min_w_0()
                .items_stretch()
                .gap_3()
                .child(step_badge(
                    is_running,
                    "1",
                    locale::text("Enable & save listener", "1. 启用并保存监听", "1. 啟用並儲存監聽"),
                    locale::text(
                        "Turn on External control below and click Save configuration. For Tailscale/LAN, set host to 0.0.0.0, enable public mode, and add your IP/hostname to Allowed Hosts.",
                        "在下方打开「启用外部控制」并点击「保存配置」。若需通过 Tailscale/局域网访问，将主机设为 0.0.0.0、开启公网模式并填写允许的 Host。",
                        "在下方開啟「啟用外部控制」並點擊「儲存設定」。若需透過 Tailscale/區域網路存取，將主機設為 0.0.0.0、開啟公網模式並填寫允許的 Host。",
                    ),
                ))
                .child(step_badge(
                    has_active_token,
                    "2",
                    locale::text("Issue a scoped token", "2. 签发访问令牌", "2. 簽發存取權杖"),
                    locale::text(
                        "Pick a role preset or customize exact permissions below. Tokens stay viewable and editable in the principals list.",
                        "在下方选择角色预设或自定义权限并签发令牌。令牌支持随时查看、复制和在线调整权限。",
                        "在下方選擇角色預設或自訂權限並簽發權杖。權杖支援隨時檢視、複製與線上調整權限。",
                    ),
                ))
                .child(step_badge(
                    false,
                    "3",
                    locale::text("Connect your client", "3. 复制配置接入", "3. 複製設定接入"),
                    locale::text(
                        "Paste the MCP config into Claude Desktop / Cursor / OpenClaw, or run the curl command. Supports reading images & attachments via vibex_read_timeline_attachment.",
                        "将下方 MCP 配置粘贴到 Claude Desktop / Cursor / 编排器，或直接用 curl 调用。支持通过 vibex_read_timeline_attachment 读取图片和附件。",
                        "將下方 MCP 設定貼上到 Claude Desktop / Cursor / 編排器，或直接用 curl 呼叫。支援透過 vibex_read_timeline_attachment 讀取圖片與附件。",
                    ),
                ));

            let tabs = [
                (
                    ConnectSnippetTab::McpHttp,
                    "mcp-http",
                    locale::text(
                        "MCP (Streamable HTTP)",
                        "MCP（Streamable HTTP）",
                        "MCP（Streamable HTTP）",
                    ),
                ),
                (
                    ConnectSnippetTab::HttpCurl,
                    "http-curl",
                    locale::text("HTTP API (curl)", "HTTP API（curl）", "HTTP API（curl）"),
                ),
                (
                    ConnectSnippetTab::McpStdio,
                    "mcp-stdio",
                    locale::text(
                        "MCP (stdio CLI)",
                        "MCP（stdio 命令行）",
                        "MCP（stdio 命令列）",
                    ),
                ),
            ];

            let snippet = self.build_connect_snippet(self.snippet_tab);
            let snippet_copy = snippet.clone();

            let snippet_box = v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(h_flex().flex_wrap().gap_2().children(tabs.into_iter().map(
                            |(tab, id, label)| {
                                Button::new(SharedString::from(format!("operator-snippet-{id}")))
                                    .xsmall()
                                    .outline()
                                    .selected(self.snippet_tab == tab)
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.snippet_tab = tab;
                                        cx.notify();
                                    }))
                            },
                        )))
                        .child(
                            Button::new("operator-snippet-copy")
                                .xsmall()
                                .outline()
                                .icon(IconName::Copy)
                                .label(locale::text("Copy snippet", "复制示例", "複製範例"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_with_feedback(
                                        snippet_copy.clone(),
                                        locale::text(
                                            "Connection snippet copied.",
                                            "已复制接入示例。",
                                            "已複製接入範例。",
                                        ),
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p_3()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(border.opacity(0.6))
                        .bg(cx.theme().background)
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(foreground)
                        .whitespace_normal()
                        .child(snippet),
                )
                .child(div().text_xs().text_color(muted).child(
                    if self.last_issued.is_some() || !self.revealed_secrets.is_empty() {
                        locale::text(
                            "The snippet above is pre-filled with your active endpoint and revealed token.",
                            "上方示例已自动填入当前监听地址与已展开的访问令牌。",
                            "上方範例已自動填入目前監聽位址與已展開的存取權杖。",
                        )
                    } else {
                        locale::text(
                            "Tip: click View on any active principal below to auto-fill its real token into these snippets.",
                            "提示：在下方任意有效主体上点击「查看」后，上方示例会自动填入真实令牌。",
                            "提示：在下方任意有效主體上點擊「檢視」後，上方範例會自動填入真實權杖。",
                        )
                    },
                ));

            rows.push(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .py_3()
                    .gap_3()
                    .child(steps)
                    .child(snippet_box)
                    .into_any_element(),
            );
        }

        panel(rows, is_dark, border)
    }

    fn render_secret_banner(
        &self,
        banner: &IssuedSecretBanner,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = cx.theme().success;
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let secret_copy = banner.secret.clone();
        let mcp_json = self.build_connect_snippet(ConnectSnippetTab::McpHttp);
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
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(foreground)
                            .child(if banner.rotated {
                                locale::text(
                                    "New rotated access token",
                                    "已生成新的轮换令牌",
                                    "已產生新的輪換權杖",
                                )
                            } else {
                                locale::text(
                                    "New access token ready",
                                    "新访问令牌已就绪",
                                    "新存取權杖已就緒",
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
                                    .label(locale::text("Copy token", "复制令牌", "複製權杖"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_with_feedback(
                                            secret_copy.clone(),
                                            locale::text(
                                                "Token copied.",
                                                "已复制访问令牌。",
                                                "已複製存取權杖。",
                                            ),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("operator-secret-copy-mcp")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Copy)
                                    .label(locale::text(
                                        "Copy MCP JSON",
                                        "复制 MCP 配置",
                                        "複製 MCP 設定",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_with_feedback(
                                            mcp_json.clone(),
                                            locale::text(
                                                "MCP configuration copied.",
                                                "已复制 MCP 配置。",
                                                "已複製 MCP 設定。",
                                            ),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("operator-secret-dismiss")
                                    .xsmall()
                                    .ghost()
                                    .label(locale::text("Dismiss", "收起", "收合"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.last_issued = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(format!(
                "{} · {}",
                banner.display_name,
                locale::text(
                    "Saved locally — you can view or copy it anytime from the Service Principals list below.",
                    "已保存在本地数据库，之后随时可在下方「服务主体」列表中查看、复制或调整权限。",
                    "已儲存在本機資料庫，之後隨時可在下方「服務主體」清單中檢視、複製或調整權限。",
                )
            )))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .bg(cx.theme().background)
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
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
        let warning = cx.theme().warning;

        let dirty = self.is_config_dirty(cx);
        let active_count = self
            .status
            .as_ref()
            .map(|status| status.active_principals)
            .unwrap_or(0);
        let endpoint = self
            .status
            .as_ref()
            .and_then(|status| status.endpoint.clone());

        let host_input_val = self.listen_host_input.read(cx).value().trim().to_string();
        let is_non_loopback_input = !host_input_val.is_empty()
            && !matches!(
                host_input_val.to_ascii_lowercase().as_str(),
                "127.0.0.1" | "::1" | "localhost"
            );
        let allowed_hosts_empty =
            parse_csv(self.allowed_hosts_input.read(cx).value().as_ref()).is_empty();

        let mut rows = vec![
            h_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .items_center()
                .justify_between()
                .child(row_text(
                    locale::text("Live listener status", "当前运行状态", "目前執行狀態"),
                    Some(format!(
                        "{}: {active_count}",
                        locale::text("Active principals", "有效主体数", "有效主體數")
                    )),
                    cx,
                ))
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .when(dirty, |this| {
                            this.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(warning.opacity(0.14))
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(warning)
                                    .child(locale::text(
                                        "Unsaved changes",
                                        "有未保存修改",
                                        "有未儲存變更",
                                    )),
                            )
                        })
                        .child(self.status_badge(cx)),
                )
                .into_any_element(),
        ];

        if let Some(endpoint) = endpoint {
            let mcp_url = format!("{endpoint}/operator/mcp");
            let endpoint_copy = endpoint.clone();
            let mcp_copy = mcp_url.clone();
            let saved_is_wildcard = self
                .status
                .as_ref()
                .is_some_and(|s| s.config.listen_host == "0.0.0.0" || s.config.listen_host == "::");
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
                                "Active endpoint & Streamable HTTP MCP",
                                "当前生效的监听地址与 Streamable HTTP MCP",
                                "目前生效的監聽位址與 Streamable HTTP MCP",
                            )))
                            .child(
                                div()
                                    .text_sm()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_semibold()
                                    .text_color(foreground)
                                    .whitespace_normal()
                                    .child(endpoint),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(mcp_url),
                            )
                            .when(saved_is_wildcard, |this| {
                                this.child(div().text_xs().text_color(muted).child(locale::text(
                                    "Listening on all interfaces — reachable from any IP/hostname listed in Allowed Hosts.",
                                    "已监听所有网卡，可通过「允许的 Host」中列出的本机/Tailscale/局域网地址访问。",
                                    "已監聽所有網卡，可透過「允許的 Host」中列出的本機/Tailscale/區域網路位址存取。",
                                )))
                            }),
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
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_with_feedback(
                                            endpoint_copy.clone(),
                                            locale::text(
                                                "Endpoint URL copied.",
                                                "已复制监听地址。",
                                                "已複製監聽位址。",
                                            ),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("operator-copy-mcp")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Copy)
                                    .label(locale::text("MCP URL", "复制 MCP", "複製 MCP"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_with_feedback(
                                            mcp_copy.clone(),
                                            locale::text(
                                                "MCP URL copied.",
                                                "已复制 MCP 地址。",
                                                "已複製 MCP 位址。",
                                            ),
                                            cx,
                                        );
                                    })),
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
                    locale::text("Enable external control", "启用外部控制", "啟用外部控制"),
                    Some(
                        locale::text(
                            "Disabled by default. Exposes authenticated HTTP API and MCP endpoints after saving.",
                            "默认关闭。开启并保存后即提供带认证的 HTTP API 与 MCP 端点。",
                            "預設關閉。開啟並儲存後即提供帶驗證的 HTTP API 與 MCP 端點。",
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
                        "Allow non-loopback bind (public / tailnet mode)",
                        "允许非回环地址绑定（局域网 / Tailscale / 公网模式）",
                        "允許非回環位址綁定（區域網路 / Tailscale / 公網模式）",
                    ),
                    Some(
                        locale::text(
                            "Required when Listen host is not 127.0.0.1 / ::1 / localhost. Also fill in Allowed Hosts below.",
                            "当监听主机不是 127.0.0.1 / ::1 / localhost 时必须开启，并同时填写下方「允许的 Host」。",
                            "當監聽主機不是 127.0.0.1 / ::1 / localhost 時必須開啟，並同時填寫下方「允許的 Host」。",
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

        let needs_public_warning =
            is_non_loopback_input && (!self.public_mode || allowed_hosts_empty);

        rows.push(
            v_flex()
                .w_full()
                .min_w_0()
                .py_3()
                .gap_3()
                .when(needs_public_warning, |this| {
                    this.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_start()
                            .gap_2()
                            .p_3()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(warning.opacity(0.45))
                            .bg(warning.opacity(0.08))
                            .child(div().text_xs().font_semibold().text_color(warning).child("!"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .whitespace_normal()
                                    .text_color(foreground)
                                    .child(locale::text(
                                        "Non-loopback host detected: turn on \"Allow non-loopback bind\" above and list allowed Host headers (e.g. your Tailscale IP, 127.0.0.1, localhost), then click Save configuration.",
                                        "检测到非回环监听主机：请先开启上方「允许非回环地址绑定」并填写允许的 Host 头（例如 Tailscale IP、127.0.0.1、localhost），再点击「保存配置」。",
                                        "偵測到非回環監聽主機：請先開啟上方「允許非回環位址綁定」並填寫允許的 Host 標頭（例如 Tailscale IP、127.0.0.1、localhost），再點擊「儲存設定」。",
                                    )),
                            ),
                    )
                })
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
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().text_color(muted).child(if dirty {
                            locale::text(
                                "Edits take effect only after clicking Save configuration.",
                                "表单修改需点击右侧「保存配置」后才会生效。",
                                "表單變更需點擊右側「儲存設定」後才會生效。",
                            )
                        } else {
                            locale::text(
                                "Configuration is in sync with the running listener.",
                                "当前表单与运行中的监听配置一致。",
                                "目前表單與執行中的監聽設定一致。",
                            )
                        }))
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_2()
                                .when(dirty, |this| {
                                    this.child(
                                        Button::new("operator-config-reset")
                                            .small()
                                            .ghost()
                                            .disabled(self.busy)
                                            .label(locale::text("Reset", "还原", "還原"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.reset_config_form(cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("operator-config-save")
                                        .small()
                                        .primary()
                                        .loading(self.busy)
                                        .disabled(self.busy)
                                        .label(locale::text(
                                            "Save configuration",
                                            "保存配置",
                                            "儲存設定",
                                        ))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.save_config(cx)),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        );

        section(
            locale::text("Listener & security", "监听与安全", "監聽與安全"),
            Some(
                locale::text(
                    "Changes apply immediately to the running listener upon saving, without restarting Vibex.",
                    "保存后会立即应用到当前运行中的监听器，无需重启 Vibex。",
                    "儲存後會立即套用到目前執行中的監聽器，無需重啟 Vibex。",
                )
                .to_string(),
            ),
            panel(rows, is_dark, border),
            cx,
        )
    }

    fn render_scope_matrix(
        &self,
        id_prefix: &'static str,
        selected: &BTreeSet<OperatorScope>,
        is_edit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border = cx.theme().border;
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;

        let groups = scope_groups();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .children(groups.into_iter().map(|group| {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .p_3()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(border.opacity(0.5))
                    .bg(cx.theme().background.opacity(0.5))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(foreground)
                            .child(group.title),
                    )
                    .child(v_flex().w_full().min_w_0().gap_2().children(
                        group.items.into_iter().map(|info| {
                            let scope = info.scope;
                            let checked = selected.contains(&scope);
                            let scope_id =
                                SharedString::from(format!("{id_prefix}-scope-{}", scope.as_str()));
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_start()
                                .gap_2()
                                .child(
                                    Checkbox::new(scope_id)
                                        .small()
                                        .checked(checked)
                                        .disabled(self.busy)
                                        .on_click(cx.listener(
                                            move |this, next_checked: &bool, _, cx| {
                                                if is_edit {
                                                    if *next_checked {
                                                        this.edit_scopes.insert(scope);
                                                        if scope == OperatorScope::ApprovalsResolve
                                                            && this.edit_approval_default
                                                                == OperatorApprovalDecision::Escalate
                                                        {
                                                            this.edit_approval_default =
                                                                OperatorApprovalDecision::Allow;
                                                        }
                                                    } else {
                                                        this.edit_scopes.remove(&scope);
                                                    }
                                                } else if *next_checked {
                                                    this.token_scopes.insert(scope);
                                                    if scope == OperatorScope::ApprovalsResolve
                                                        && this.token_approval_default
                                                            == OperatorApprovalDecision::Escalate
                                                    {
                                                        this.token_approval_default =
                                                            OperatorApprovalDecision::Allow;
                                                    }
                                                } else {
                                                    this.token_scopes.remove(&scope);
                                                }
                                                cx.notify();
                                            },
                                        )),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            h_flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_medium()
                                                        .text_color(foreground)
                                                        .child(info.title),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_family(
                                                            cx.theme().mono_font_family.clone(),
                                                        )
                                                        .text_color(muted)
                                                        .child(scope.as_str()),
                                                )
                                                .when(info.high_risk, |this| {
                                                    this.child(
                                                        div()
                                                            .px_1()
                                                            .rounded(px(4.0))
                                                            .bg(warning.opacity(0.16))
                                                            .text_xs()
                                                            .font_semibold()
                                                            .text_color(warning)
                                                            .child(locale::text(
                                                                "High risk",
                                                                "高风险",
                                                                "高風險",
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .whitespace_normal()
                                                .text_color(muted)
                                                .child(info.description),
                                        ),
                                )
                        }),
                    ))
            }))
            .into_any_element()
    }

    fn render_role_preset_selector(
        &self,
        id_prefix: &'static str,
        selected_scopes: &BTreeSet<OperatorScope>,
        is_edit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let border = cx.theme().border;
        let current_preset = matched_preset(selected_scopes);

        let presets = [
            OperatorPreset::Observer,
            OperatorPreset::Operator,
            OperatorPreset::Approver,
            OperatorPreset::Admin,
        ];

        let summary_text = match current_preset {
            Some(preset) => format!(
                "{}（{} / {}）：{}",
                preset_label(preset),
                selected_scopes.len(),
                OperatorScope::ALL.len(),
                preset_description(preset),
            ),
            None => format!(
                "{}（{} / {}）：{}",
                locale::text("Custom permissions", "自定义权限", "自訂權限"),
                selected_scopes.len(),
                OperatorScope::ALL.len(),
                locale::text(
                    "Tailored scope selection — click any role preset above to reset, or toggle individual permissions below.",
                    "已按需自定义勾选权限——点击上方任意角色预设可快速套用，或在下方继续精细勾选。",
                    "已依需求自訂勾選權限——點擊上方任意角色預設可快速套用，或在下方繼續精細勾選。",
                ),
            ),
        };

        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(locale::text(
                "Role presets (click to apply preset permissions)",
                "角色预设（点击快速套用，下方可查看并微调每项权限）",
                "角色預設（點擊快速套用，下方可檢視並微調每項權限）",
            )))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(presets.into_iter().map(|preset| {
                        let selected = current_preset == Some(preset);
                        let count = preset.scopes().len();
                        Button::new(SharedString::from(format!(
                            "{id_prefix}-preset-{}",
                            preset_key(preset)
                        )))
                        .xsmall()
                        .outline()
                        .selected(selected)
                        .label(format!("{} ({count})", preset_label(preset)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next_set: BTreeSet<OperatorScope> =
                                preset.scopes().into_iter().collect();
                            let next_decision = default_approval_decision_for_preset(preset);
                            if is_edit {
                                this.edit_scopes = next_set;
                                this.edit_approval_default = next_decision;
                            } else {
                                this.token_scopes = next_set;
                                this.token_approval_default = next_decision;
                            }
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(border.opacity(0.5))
                    .bg(cx.theme().background.opacity(0.6))
                    .text_xs()
                    .whitespace_normal()
                    .text_color(foreground)
                    .child(summary_text),
            )
            .into_any_element()
    }

    fn render_approval_decision_selector(
        &self,
        id_prefix: &'static str,
        current: OperatorApprovalDecision,
        is_edit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let decisions = [
            OperatorApprovalDecision::Allow,
            OperatorApprovalDecision::Escalate,
            OperatorApprovalDecision::Deny,
        ];
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(locale::text(
                "External approval authority (when this principal calls resolve_permission / resolve_elicitation)",
                "外部审批裁决策略（此主体调用审批/提问接口时的默认权限）",
                "外部審批裁決策略（此主體呼叫審批/提問介面時的預設權限）",
            )))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(decisions.into_iter().map(|decision| {
                        Button::new(SharedString::from(format!(
                            "{id_prefix}-decision-{}",
                            decision_key(decision)
                        )))
                        .xsmall()
                        .outline()
                        .selected(current == decision)
                        .label(decision_label(decision))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if is_edit {
                                this.edit_approval_default = decision;
                            } else {
                                this.token_approval_default = decision;
                            }
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(muted)
                    .child(decision_description(current)),
            )
            .into_any_element()
    }

    fn render_issue_token_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;

        let toggle_icon = if self.token_scopes_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let form = v_flex()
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
            .child(self.render_role_preset_selector("issue", &self.token_scopes, false, cx))
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("operator-issue-scopes-toggle")
                                    .xsmall()
                                    .ghost()
                                    .icon(toggle_icon)
                                    .label(format!(
                                        "{} ({}/{})",
                                        locale::text(
                                            "Detailed permission matrix",
                                            "权限明细与自定义勾选",
                                            "權限明細與自訂勾選",
                                        ),
                                        self.token_scopes.len(),
                                        OperatorScope::ALL.len(),
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.token_scopes_expanded = !this.token_scopes_expanded;
                                        cx.notify();
                                    })),
                            )
                            .child(div().text_xs().text_color(muted).child(locale::text(
                                "You can also modify these permissions after issuance",
                                "签发后也可随时修改权限",
                                "簽發後也可隨時修改權限",
                            ))),
                    )
                    .when(self.token_scopes_expanded, |this| {
                        this.child(self.render_scope_matrix("issue", &self.token_scopes, false, cx))
                    }),
            )
            .child(self.render_approval_decision_selector(
                "issue",
                self.token_approval_default,
                false,
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .items_start()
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
                    )),
            )
            .child(
                h_flex().w_full().justify_end().child(
                    Button::new("operator-issue-token")
                        .small()
                        .primary()
                        .loading(self.busy)
                        .disabled(self.busy)
                        .label(locale::text("Issue token", "签发访问令牌", "簽發存取權杖"))
                        .on_click(cx.listener(|this, _, _, cx| this.issue_token(cx))),
                ),
            )
            .into_any_element();

        section(
            locale::text("Issue access token", "签发访问令牌", "簽發存取權杖"),
            Some(
                locale::text(
                    "Each token belongs to a service principal with explicit permissions, workspace/agent allowlists, and rate limits. Issued tokens can be viewed, copied, and edited later.",
                    "每个令牌对应一个服务主体，可精确配置权限、工作区/Agent 白名单与限流；签发后仍支持查看、复制和修改权限。",
                    "每個權杖對應一個服務主體，可精確設定權限、工作區/Agent 白名單與限流；簽發後仍支援檢視、複製與修改權限。",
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
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let warning = cx.theme().warning;
        let danger = cx.theme().danger;
        let primary = cx.theme().primary;

        let mut rows = Vec::new();
        if self.principals.is_empty() {
            rows.push(
                h_flex()
                    .w_full()
                    .py_3()
                    .child(div().text_xs().text_color(muted).child(locale::text(
                        "No access tokens issued yet. Create one in the section above.",
                        "尚未签发任何访问令牌。可在上方表单中创建一个。",
                        "尚未簽發任何存取權杖。可在上方表單中建立一個。",
                    )))
                    .into_any_element(),
            );
        } else {
            for principal in &self.principals {
                let principal_id = principal.principal_id.clone();
                let id_key = principal.principal_id.to_string();
                let is_active = principal.status == OperatorPrincipalStatus::Active;
                let confirming_revoke = self.pending_revoke.as_ref() == Some(&principal_id);
                let confirming_delete = self.pending_delete.as_ref() == Some(&principal_id);
                let is_editing = self.editing_principal_id.as_ref() == Some(&principal_id);
                let revealed_secret = self.revealed_secrets.get(&principal_id).cloned();
                let is_revealing = self.revealing_principal.as_ref() == Some(&principal_id);

                let status_color = if is_active { success } else { muted };
                let status_label = if is_active {
                    locale::text("Active", "有效", "有效")
                } else {
                    locale::text("Revoked", "已撤销", "已撤銷")
                };

                let scope_set: BTreeSet<OperatorScope> = principal.scopes.iter().copied().collect();
                let role_badge = match matched_preset(&scope_set) {
                    Some(preset) => format!(
                        "{} · {} {}",
                        preset_label(preset),
                        principal.scopes.len(),
                        locale::text("scopes", "项权限", "項權限")
                    ),
                    None => format!(
                        "{} · {} {}",
                        locale::text("Custom", "自定义", "自訂"),
                        principal.scopes.len(),
                        locale::text("scopes", "项权限", "項權限")
                    ),
                };

                let ws_summary = if principal.workspace_allowlist.is_empty() {
                    locale::text("All workspaces", "全部工作区", "全部工作區").to_string()
                } else {
                    principal.workspace_allowlist.join(", ")
                };
                let agent_summary = if principal.agent_allowlist.is_empty() {
                    locale::text("All agents", "全部 Agent", "全部 Agent").to_string()
                } else {
                    principal.agent_allowlist.join(", ")
                };
                let approval_summary = decision_label(
                    principal
                        .approval_policy
                        .as_ref()
                        .map(|p| p.default_decision)
                        .unwrap_or(OperatorApprovalDecision::Escalate),
                );
                let rate_summary = principal
                    .rate_limit_per_minute
                    .map(|v| format!("{v}/min"))
                    .unwrap_or_else(|| {
                        locale::text("default rate", "默认限流", "預設限流").to_string()
                    });

                let meta = format!(
                    "{ws_summary} · {agent_summary} · {approval_summary} · {rate_summary} · {} {}",
                    locale::text("expires", "有效期至", "有效期至"),
                    format_timestamp(principal.expires_at_ms),
                );

                // Action buttons row (top-right of principal card)
                let actions = if !is_active {
                    if confirming_delete {
                        let confirm_id = principal_id.clone();
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "operator-delete-cancel-{id_key}"
                                )))
                                .xsmall()
                                .ghost()
                                .label(locale::text("Cancel", "取消", "取消"))
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.pending_delete = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "operator-delete-confirm-{id_key}"
                                )))
                                .xsmall()
                                .danger()
                                .disabled(self.busy)
                                .label(locale::text("Confirm delete", "确认删除", "確認刪除"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.delete_principal(confirm_id.clone(), cx);
                                    },
                                )),
                            )
                            .into_any_element()
                    } else {
                        let delete_id = principal_id.clone();
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "operator-delete-{id_key}"
                                )))
                                .xsmall()
                                .ghost()
                                .text_color(danger)
                                .disabled(self.busy)
                                .label(locale::text("Delete", "删除", "刪除"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.pending_revoke = None;
                                        this.pending_delete = Some(delete_id.clone());
                                        cx.notify();
                                    },
                                )),
                            )
                            .into_any_element()
                    }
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
                    let edit_snapshot = principal.clone();
                    let rotate_id = principal_id.clone();
                    let revoke_id = principal_id.clone();
                    h_flex()
                        .flex_none()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!("operator-edit-{id_key}")))
                                .xsmall()
                                .outline()
                                .selected(is_editing)
                                .icon(IconName::Settings2)
                                .disabled(self.busy)
                                .label(if is_editing {
                                    locale::text("Close editor", "收起编辑", "收合編輯")
                                } else {
                                    locale::text("Edit permissions", "编辑权限", "編輯權限")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.editing_principal_id.as_ref()
                                        == Some(&edit_snapshot.principal_id)
                                    {
                                        this.editing_principal_id = None;
                                        cx.notify();
                                    } else {
                                        this.begin_edit_principal(&edit_snapshot, cx);
                                    }
                                })),
                        )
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
                                    this.pending_delete = None;
                                    this.pending_revoke = Some(revoke_id.clone());
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                };

                // Token viewer strip for active principals
                let token_strip = if is_active {
                    let pid_view = principal_id.clone();
                    let pid_copy = principal_id.clone();
                    let has_stored_secret =
                        principal.can_reveal_secret || revealed_secret.is_some();

                    if has_stored_secret {
                        let displayed_value = revealed_secret
                            .clone()
                            .or_else(|| principal.token_preview.clone())
                            .unwrap_or_else(|| "vbx_op_••••••".to_string());
                        let is_shown = revealed_secret.is_some();
                        Some(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border.opacity(0.5))
                                .bg(cx.theme().background.opacity(0.75))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(if is_shown { foreground } else { muted })
                                        .whitespace_normal()
                                        .child(displayed_value),
                                )
                                .child(
                                    h_flex()
                                        .flex_none()
                                        .gap_2()
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "operator-reveal-{id_key}"
                                            )))
                                            .xsmall()
                                            .ghost()
                                            .loading(is_revealing)
                                            .icon(if is_shown {
                                                IconName::EyeOff
                                            } else {
                                                IconName::Eye
                                            })
                                            .label(if is_shown {
                                                locale::text("Hide", "隐藏", "隱藏")
                                            } else {
                                                locale::text("View", "查看", "檢視")
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.reveal_or_copy_secret(
                                                    pid_view.clone(),
                                                    false,
                                                    cx,
                                                );
                                            })),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "operator-copy-token-{id_key}"
                                            )))
                                            .xsmall()
                                            .outline()
                                            .loading(is_revealing)
                                            .icon(IconName::Copy)
                                            .label(locale::text("Copy", "复制", "複製"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.reveal_or_copy_secret(
                                                    pid_copy.clone(),
                                                    true,
                                                    cx,
                                                );
                                            })),
                                        ),
                                )
                                .into_any_element(),
                        )
                    } else {
                        Some(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border.opacity(0.4))
                                .bg(cx.theme().background.opacity(0.45))
                                .child(div().text_xs().text_color(muted).whitespace_normal().child(
                                    locale::text(
                                        "Legacy hash-only token — click Rotate once to generate a viewable token.",
                                        "此为旧版仅存哈希的令牌，无法回看；点击「轮换」一次即可生成支持随时查看的新令牌。",
                                        "此為舊版僅存雜湊的權杖，無法回看；點擊「輪換」一次即可產生支援隨時檢視的新權杖。",
                                    ),
                                ))
                                .into_any_element(),
                        )
                    }
                } else {
                    None
                };

                // Compact readable scope chips
                let scope_chips =
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_1()
                        .children(principal.scopes.iter().map(|scope| {
                            let high_risk = matches!(
                                scope,
                                OperatorScope::FilesWrite
                                    | OperatorScope::GitWrite
                                    | OperatorScope::ProvidersManage
                                    | OperatorScope::AgentsManage
                                    | OperatorScope::OperatorAdmin
                                    | OperatorScope::RemoteManage
                                    | OperatorScope::TerminalsManage
                                    | OperatorScope::ImManage
                                    | OperatorScope::ProjectsManage
                                    | OperatorScope::ResourcesManage
                                    | OperatorScope::SystemManage
                                    | OperatorScope::SessionsDelete
                            );
                            let chip_bg = if high_risk {
                                warning.opacity(0.14)
                            } else {
                                border.opacity(0.28)
                            };
                            let chip_fg = if high_risk { warning } else { muted };
                            div()
                                .px_2()
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(chip_bg)
                                .text_xs()
                                .text_color(chip_fg)
                                .child(scope_short_label(*scope))
                        }));

                // Inline permission & configuration editor
                let inline_editor = if is_active && is_editing {
                    Some(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .mt_2()
                            .p_3()
                            .gap_3()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(primary.opacity(0.4))
                            .bg(cx.theme().background.opacity(0.65))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(foreground)
                                    .child(locale::text(
                                        "Edit principal permissions & limits",
                                        "编辑服务主体权限与限流配置",
                                        "編輯服務主體權限與限流設定",
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_3()
                                    .items_start()
                                    .child(field(
                                        locale::text("Display name", "显示名称", "顯示名稱"),
                                        Input::new(&self.edit_name_input)
                                            .small()
                                            .w_full()
                                            .into_any_element(),
                                        cx,
                                    ))
                                    .child(
                                        div().w(px(140.0)).flex_none().child(field(
                                            locale::text(
                                                "Rate limit / min",
                                                "限流/分钟",
                                                "限流/分鐘",
                                            ),
                                            Input::new(&self.edit_rate_limit_input)
                                                .small()
                                                .w_full()
                                                .into_any_element(),
                                            cx,
                                        )),
                                    ),
                            )
                            .child(self.render_role_preset_selector(
                                "edit",
                                &self.edit_scopes,
                                true,
                                cx,
                            ))
                            .child(self.render_scope_matrix("edit", &self.edit_scopes, true, cx))
                            .child(self.render_approval_decision_selector(
                                "edit",
                                self.edit_approval_default,
                                true,
                                cx,
                            ))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_3()
                                    .items_start()
                                    .child(field(
                                        locale::text(
                                            "Workspace allowlist",
                                            "工作区白名单",
                                            "工作區白名單",
                                        ),
                                        Input::new(&self.edit_workspaces_input)
                                            .small()
                                            .w_full()
                                            .into_any_element(),
                                        cx,
                                    ))
                                    .child(field(
                                        locale::text(
                                            "Agent allowlist",
                                            "Agent 白名单",
                                            "Agent 白名單",
                                        ),
                                        Input::new(&self.edit_agents_input)
                                            .small()
                                            .w_full()
                                            .into_any_element(),
                                        cx,
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "operator-edit-cancel-{id_key}"
                                        )))
                                        .small()
                                        .ghost()
                                        .label(locale::text("Cancel", "取消", "取消"))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.editing_principal_id = None;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "operator-edit-save-{id_key}"
                                        )))
                                        .small()
                                        .primary()
                                        .loading(self.busy)
                                        .disabled(self.busy)
                                        .label(locale::text("Save changes", "保存更改", "儲存變更"))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.save_principal_edit(cx);
                                            }),
                                        ),
                                    ),
                            )
                            .into_any_element(),
                    )
                } else {
                    None
                };

                let approval_blocked_warning = if is_active
                    && principal_approvals_blocked_by_policy(principal)
                {
                    Some(
                            div()
                                .w_full()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(warning.opacity(0.45))
                                .bg(warning.opacity(0.10))
                                .text_xs()
                                .whitespace_normal()
                                .text_color(warning)
                                .child(locale::text(
                                    "This principal has `approvals.resolve`, but its approval policy blocks external approvals (Escalate/Deny). Click Edit and set External approval authority to Allow approving.",
                                    "此主体已授予 `approvals.resolve`，但当前审批策略会拦截外部批复（转交人工/禁止批复）。请点击「编辑权限」将外部审批裁决策略改为「允许批复」。",
                                    "此主體已授予 `approvals.resolve`，但目前審批策略會攔截外部批覆（轉交人工/禁止批覆）。請點擊「編輯權限」將外部審批裁決策略改為「允許批覆」。",
                                ))
                                .into_any_element(),
                        )
                } else {
                    None
                };

                rows.push(
                    v_flex()
                        .id(SharedString::from(format!("operator-principal-{id_key}")))
                        .w_full()
                        .min_w_0()
                        .py_3()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_3()
                                .items_start()
                                .justify_between()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            h_flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .text_color(foreground)
                                                        .child(principal.display_name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(status_color.opacity(0.14))
                                                        .text_xs()
                                                        .font_semibold()
                                                        .text_color(status_color)
                                                        .child(status_label),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(primary.opacity(0.12))
                                                        .text_xs()
                                                        .text_color(primary)
                                                        .child(role_badge),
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
                                .child(actions),
                        )
                        .when_some(approval_blocked_warning, |this, banner| this.child(banner))
                        .when_some(token_strip, |this, strip| this.child(strip))
                        .when(!is_editing, |this| this.child(scope_chips))
                        .when_some(inline_editor, |this, editor| this.child(editor))
                        .into_any_element(),
                );
            }
        }

        section(
            locale::text("Service principals", "服务主体", "服務主體"),
            Some(format!(
                "{} ({})",
                locale::text(
                    "View or copy active tokens, edit permissions in place, rotate with a 5-minute grace window, revoke, or permanently delete revoked principals (audit logs are preserved).",
                    "可随时查看或复制有效令牌、在线修改权限、轮换（旧令牌保留 5 分钟宽限期）、撤销，或删除已撤销的主体（历史审计日志会保留）。",
                    "可隨時檢視或複製有效權杖、線上修改權限、輪換（舊權杖保留 5 分鐘寬限期）、撤銷，或刪除已撤銷的主體（歷史稽核日誌會保留）。",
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

        let principal_names: HashMap<&OperatorPrincipalId, &str> = self
            .principals
            .iter()
            .map(|p| (&p.principal_id, p.display_name.as_str()))
            .collect();

        let mut rows = Vec::new();
        if self.audit.is_empty() {
            rows.push(
                h_flex()
                    .w_full()
                    .py_3()
                    .child(div().text_xs().text_color(muted).child(locale::text(
                        "No external tool calls recorded yet.",
                        "尚未记录任何外部工具调用。",
                        "尚未記錄任何外部工具呼叫。",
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
                let principal_label = match record.principal_id.as_ref() {
                    Some(pid) => match principal_names.get(pid) {
                        Some(name) => format!("{name} ({})", short_principal_id(pid)),
                        None => short_principal_id(pid),
                    },
                    None => locale::text("unauthenticated", "未认证", "未驗證").to_string(),
                };
                let error_suffix = record
                    .error_code
                    .as_deref()
                    .map(|code| format!(" · {code}"))
                    .unwrap_or_default();
                let detail = format!(
                    "{principal_label} · {} ms{error_suffix} · {}",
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
                    "Latest external tool calls persisted in vibex.db.",
                    "保存在 vibex.db 中的最新外部工具调用记录。",
                    "儲存在 vibex.db 中的最新外部工具呼叫記錄。",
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
        self.apply_pending_edit_sync(window, cx);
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
                                "External control",
                                "外部控制",
                                "外部控制",
                            )),
                    )
                    .child(div().text_xs().whitespace_normal().text_color(muted).child(
                        locale::text(
                            "Allow external AI, scripts, orchestrators, and MCP clients to drive Vibex with scoped tokens, approval policies, attachment reads, and audit logs.",
                            "允许外部 AI、外部脚本、编排器和 MCP 客户端使用可控权限令牌、审批策略、附件读取与审计日志控制 Vibex。",
                            "允許外部 AI、外部腳本、編排器與 MCP 用戶端使用可控權限權杖、審批策略、附件讀取與稽核日誌控制 Vibex。",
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
            .child(self.render_quick_start_section(cx))
            .child(self.render_listener_section(cx))
            .child(self.render_principals_section(cx))
            .child(self.render_issue_token_section(cx))
            .child(self.render_audit_section(cx))
    }
}

struct ScopeInfo {
    scope: OperatorScope,
    title: &'static str,
    description: &'static str,
    high_risk: bool,
}

struct ScopeGroup {
    title: &'static str,
    items: Vec<ScopeInfo>,
}

fn scope_groups() -> Vec<ScopeGroup> {
    use OperatorScope::*;
    vec![
        ScopeGroup {
            title: locale::text("Sessions & turns", "会话与对话", "工作階段與對話"),
            items: vec![
                ScopeInfo {
                    scope: SessionsRead,
                    title: locale::text(
                        "Read sessions, timeline & attachments",
                        "读取会话、时间线与图片/附件",
                        "讀取工作階段、時間軸與圖片/附件",
                    ),
                    description: locale::text(
                        "List sessions, fetch timelines, read user images/attachments, and inspect runtime options.",
                        "列出会话、拉取消息时间线、读取用户发送的图片与附件内容、查看运行时选项。",
                        "列出工作階段、擷取訊息時間軸、讀取使用者傳送的圖片與附件內容、檢視執行階段選項。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: SessionsWrite,
                    title: locale::text(
                        "Create & fork sessions",
                        "创建与派生会话",
                        "建立與派生工作階段",
                    ),
                    description: locale::text(
                        "Create new sessions and fork existing conversations.",
                        "新建会话或从已有会话派生分支。",
                        "新建工作階段或從既有工作階段派生分支。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: SessionsManage,
                    title: locale::text(
                        "Manage sessions & sidebar folders",
                        "管理会话、置顶与侧栏文件夹",
                        "管理工作階段、置頂與側欄資料夾",
                    ),
                    description: locale::text(
                        "Rename, pin/unpin, archive/restore sessions, and organize sidebar folders.",
                        "重命名、置顶/取消置顶、归档/恢复会话，以及创建/重命名/删除/移动侧栏文件夹。",
                        "重新命名、置頂/取消置頂、封存/復原工作階段，以及建立/重新命名/刪除/移動側欄資料夾。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: SessionsPrompt,
                    title: locale::text(
                        "Send messages & continue turns",
                        "发送消息与继续对话",
                        "傳送訊息與繼續對話",
                    ),
                    description: locale::text(
                        "Submit user prompts or follow-up turns into allowed sessions.",
                        "向允许的会话发送提示词或继续执行对话轮次。",
                        "向允許的工作階段傳送提示詞或繼續執行對話輪次。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: SessionsInterrupt,
                    title: locale::text(
                        "Interrupt active turns",
                        "中断正在运行的轮次",
                        "中斷執行中的輪次",
                    ),
                    description: locale::text(
                        "Stop an in-flight agent response.",
                        "立即中止正在生成或执行的 Agent 回复。",
                        "立即中止正在產生或執行的 Agent 回覆。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: RuntimeSelect,
                    title: locale::text(
                        "Switch model & runtime",
                        "切换模型与运行时配置",
                        "切換模型與執行階段設定",
                    ),
                    description: locale::text(
                        "Change desired agent, model, or reasoning effort on a session.",
                        "切换会话使用的 Agent、模型或推理强度。",
                        "切換工作階段使用的 Agent、模型或推理強度。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: SessionsDelete,
                    title: locale::text(
                        "Delete sessions permanently",
                        "永久删除会话",
                        "永久刪除工作階段",
                    ),
                    description: locale::text(
                        "Permanently remove a session and its local history.",
                        "不可逆地删除会话及其本地历史记录。",
                        "不可逆地刪除工作階段及其本機歷史記錄。",
                    ),
                    high_risk: true,
                },
            ],
        },
        ScopeGroup {
            title: locale::text(
                "Approvals & team collaboration",
                "审批与团队协作",
                "審批與團隊協作",
            ),
            items: vec![
                ScopeInfo {
                    scope: ApprovalsRead,
                    title: locale::text(
                        "Read pending approvals",
                        "查看待处理审批",
                        "檢視待處理審批",
                    ),
                    description: locale::text(
                        "Inspect pending permission prompts and elicitation questions.",
                        "查看等待确认的权限请求与交互式提问。",
                        "檢視等待確認的權限請求與互動式提問。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: ApprovalsResolve,
                    title: locale::text("Approve or deny requests", "执行审批决策", "執行審批決策"),
                    description: locale::text(
                        "Approve/deny agent tool permissions and answer elicitations.",
                        "代替人工批准或拒绝 Agent 权限请求，并回复交互提问。",
                        "代替人工核准或拒絕 Agent 權限請求，並回覆互動提問。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: TeamRead,
                    title: locale::text(
                        "Read team & session tree",
                        "查看团队与会话树",
                        "檢視團隊與工作階段樹",
                    ),
                    description: locale::text(
                        "Inspect delegated sub-sessions, team snapshots, and session hierarchy.",
                        "查看委派子会话、团队任务快照与会话树结构。",
                        "檢視委派子工作階段、團隊任務快照與工作階段樹結構。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: DelegationManage,
                    title: locale::text(
                        "Delegate & control team tasks",
                        "委派与控制团队任务",
                        "委派與控制團隊任務",
                    ),
                    description: locale::text(
                        "Create delegated tasks, control goals, and acknowledge team events.",
                        "发起多 Agent 委派、控制任务目标并确认团队事件。",
                        "發起多 Agent 委派、控制任務目標並確認團隊事件。",
                    ),
                    high_risk: false,
                },
            ],
        },
        ScopeGroup {
            title: locale::text(
                "Workspaces, files & Git",
                "工作区、文件与 Git",
                "工作區、檔案與 Git",
            ),
            items: vec![
                ScopeInfo {
                    scope: WorkbenchRead,
                    title: locale::text(
                        "Read workspaces, files & Git",
                        "读取工作区、文件与 Git 状态",
                        "讀取工作區、檔案與 Git 狀態",
                    ),
                    description: locale::text(
                        "List workspaces/files, read/search files, and inspect git status/diff/log/blame/branches.",
                        "列出工作区和文件树、读取/搜索文件内容、查看 git status/diff/log/blame/分支。",
                        "列出工作區與檔案樹、讀取/搜尋檔案內容、檢視 git status/diff/log/blame/分支。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: FilesWrite,
                    title: locale::text(
                        "Write & manage workspace files",
                        "写入与管理工作区文件/目录",
                        "寫入與管理工作區檔案/目錄",
                    ),
                    description: locale::text(
                        "Write files, create directories, rename, or delete paths inside allowed workspaces.",
                        "在允许的工作区内直接写入文件、创建目录、重命名或删除文件/目录。",
                        "在允許的工作區內直接寫入檔案、建立目錄、重新命名或刪除檔案/目錄。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: GitWrite,
                    title: locale::text(
                        "Git write operations",
                        "执行 Git 写操作",
                        "執行 Git 寫入操作",
                    ),
                    description: locale::text(
                        "Stage/unstage/discard changes, commit, create/checkout branches, fetch/pull/push, merge/rebase, and stash.",
                        "暂存/取消暂存/丢弃改动、提交、创建与切换分支、fetch/pull/push、merge/rebase 与 stash。",
                        "暫存/取消暫存/捨棄變更、提交、建立與切換分支、fetch/pull/push、merge/rebase 與 stash。",
                    ),
                    high_risk: true,
                },
            ],
        },
        ScopeGroup {
            title: locale::text(
                "Automation & scheduled tasks",
                "自动化与定时任务",
                "自動化與排程任務",
            ),
            items: vec![
                ScopeInfo {
                    scope: ScheduledManage,
                    title: locale::text("Manage scheduled tasks", "管理定时任务", "管理排程任務"),
                    description: locale::text(
                        "List, create, edit, enable/disable, and delete scheduled tasks.",
                        "查看、创建、更新、启停和删除定时任务及其运行历史。",
                        "檢視、建立、更新、啟停與刪除排程任務及其執行歷史。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: AutomationManage,
                    title: locale::text(
                        "Manage automation workflows",
                        "管理自动化工作流",
                        "管理自動化工作流",
                    ),
                    description: locale::text(
                        "Create, update, trigger, archive, and cancel automation runs.",
                        "查看、创建、触发、归档自动化流程以及取消运行中的任务。",
                        "檢視、建立、觸發、封存自動化流程以及取消執行中的任務。",
                    ),
                    high_risk: false,
                },
            ],
        },
        ScopeGroup {
            title: locale::text(
                "Providers & Agents",
                "供应商与 Agent 管理",
                "供應商與 Agent 管理",
            ),
            items: vec![
                ScopeInfo {
                    scope: ProvidersManage,
                    title: locale::text(
                        "Manage providers & model routes",
                        "管理供应商与模型路由",
                        "管理供應商與模型路由",
                    ),
                    description: locale::text(
                        "List, create, edit, delete, test, and bind provider profiles, credentials, route groups, and Agent default model sources.",
                        "查看、创建、更新、删除、测试并绑定供应商档案、凭据、路由组及 Agent 默认模型来源。",
                        "檢視、建立、更新、刪除、測試並綁定供應商檔案、憑證、路由組及 Agent 預設模型來源。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: AgentsManage,
                    title: locale::text(
                        "Manage Agent lifecycle & auth",
                        "管理 Agent 生命周期与认证",
                        "管理 Agent 生命週期與認證",
                    ),
                    description: locale::text(
                        "Install/upgrade/rollback/uninstall managed Agents, register custom ACP Agents, update Agent configs, and manage Agent account login/logout.",
                        "安装/升级/回滚/卸载托管 Agent、注册自定义 ACP Agent、修改配置及管理 Agent 账户登录与登出。",
                        "安裝/升級/回滾/解除安裝託管 Agent、註冊自訂 ACP Agent、修改設定及管理 Agent 帳號登入與登出。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: OperatorAdmin,
                    title: locale::text(
                        "Administer Operator Access (tokens & listener)",
                        "管理外部控制（令牌、策略与监听）",
                        "管理外部控制（權杖、策略與監聽）",
                    ),
                    description: locale::text(
                        "Issue, reveal, rotate, update, revoke, and delete Operator principals/tokens, edit approval policies & webhooks, query audit logs, and start/stop the listener. Never granted by presets.",
                        "签发、查看、轮换、修改、吊销与删除外部控制主体与令牌，配置审批策略与 Webhook，查询审计日志并启停监听。绝不随任何预设默认授予。",
                        "簽發、檢視、輪換、修改、撤銷與刪除外部控制主體與權杖，設定審批策略與 Webhook，查詢稽核日誌並啟停監聽。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: RemoteManage,
                    title: locale::text(
                        "Manage remote instances, mobile pairing & session cloning",
                        "管理远程实例、移动配对与跨实例会话克隆",
                        "管理遠端執行個體、行動配對與跨執行個體工作階段複製",
                    ),
                    description: locale::text(
                        "Manage paired remote runtimes, SSH/WSL profiles, mobile pairing codes/offers/LAN windows, paired devices, and cross-instance session cloning. Never granted by presets.",
                        "管理已配对远程实例、SSH/WSL 连接配置、移动端配对码/配对邀请/局域网配对、已配对设备以及跨实例会话克隆。绝不随任何预设默认授予。",
                        "管理已配對遠端執行個體、SSH/WSL 連線設定、行動端配對碼/配對邀請/區域網路配對、已配對裝置以及跨執行個體工作階段複製。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: TerminalsManage,
                    title: locale::text(
                        "Control PTY terminal sessions",
                        "控制 PTY 终端会话",
                        "控制 PTY 終端工作階段",
                    ),
                    description: locale::text(
                        "Create terminals, write input to running shells, resize PTYs, restart/switch shells, and close terminal sessions. Never granted by presets.",
                        "创建终端、向运行中的 Shell 发送输入、调整 PTY 尺寸、重启/切换 Shell 以及关闭终端会话。绝不随任何预设默认授予。",
                        "建立終端、向執行中的 Shell 傳送輸入、調整 PTY 尺寸、重啟/切換 Shell 以及關閉終端工作階段。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: ImManage,
                    title: locale::text(
                        "Manage IM channels & bot pairings",
                        "管理 IM 渠道与配对绑定",
                        "管理 IM 管道與配對綁定",
                    ),
                    description: locale::text(
                        "Create, configure, test, and delete Telegram/Lark IM channels, store bot secrets, issue IM pairing codes, and revoke paired users or bindings. Never granted by presets.",
                        "创建、配置、测试与删除 Telegram/飞书/Lark IM 渠道，写入机器人密钥，签发配对码及吊销已配对用户或会话绑定。绝不随任何预设默认授予。",
                        "建立、設定、測試與刪除 Telegram/飛書/Lark IM 管道，寫入機器人金鑰，簽發配對碼及撤銷已配對使用者或工作階段綁定。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: ProjectsManage,
                    title: locale::text(
                        "Add & remove projects and workspaces",
                        "添加与移除项目/工作区",
                        "新增與移除專案/工作區",
                    ),
                    description: locale::text(
                        "Open local directories as Vibex projects and delete project or workspace registrations (still constrained by workspaceAllowlist). Never granted by presets.",
                        "将本地目录添加为 Vibex 项目以及移除项目或工作区记录（仍受工作区白名单限制）。绝不随任何预设默认授予。",
                        "將本機目錄新增為 Vibex 專案以及移除專案或工作區記錄（仍受工作區白名單限制）。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: ResourcesManage,
                    title: locale::text(
                        "Manage MCP servers, Skills & Prompts",
                        "管理 MCP、Skills 与 Prompts",
                        "管理 MCP、Skills 與 Prompts",
                    ),
                    description: locale::text(
                        "Create, update, delete, validate, discover, import, and configure Agent matrices for MCP servers, Skills, and reusable Prompts. Never granted by presets.",
                        "增删改、校验、发现、导入并配置 MCP 服务器、Skills 与 Prompts 的 Agent 启用矩阵。绝不随任何预设默认授予。",
                        "增刪改、驗證、探索、匯入並設定 MCP 伺服器、Skills 與 Prompts 的 Agent 啟用矩陣。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
                ScopeInfo {
                    scope: SystemManage,
                    title: locale::text(
                        "App updates, preferences & diagnostics",
                        "应用更新、偏好设置与诊断导出",
                        "應用程式更新、偏好設定與診斷匯出",
                    ),
                    description: locale::text(
                        "Check/download/install app updates, restart the runtime, edit behavior/proxy preferences, and export redacted diagnostic bundles. Never granted by presets.",
                        "检查/下载/安装应用更新、重启运行时、修改行为与代理偏好设置并导出脱敏诊断包。绝不随任何预设默认授予。",
                        "檢查/下載/安裝應用程式更新、重新啟動執行階段、修改行為與代理偏好設定並匯出脫敏診斷包。絕不隨任何預設自動授予。",
                    ),
                    high_risk: true,
                },
            ],
        },
        ScopeGroup {
            title: locale::text("Events & usage", "事件流与用量统计", "事件串流與用量統計"),
            items: vec![
                ScopeInfo {
                    scope: EventsRead,
                    title: locale::text(
                        "Poll & stream live events",
                        "轮询与订阅实时事件流",
                        "輪詢與訂閱即時事件串流",
                    ),
                    description: locale::text(
                        "Poll structured event history and subscribe to MCP SSE notifications.",
                        "轮询事件日志或通过 MCP SSE 实时接收会话与审批通知。",
                        "輪詢事件日誌或透過 MCP SSE 即時接收工作階段與審批通知。",
                    ),
                    high_risk: false,
                },
                ScopeInfo {
                    scope: UsageRead,
                    title: locale::text(
                        "Read token usage & Agent quotas",
                        "查看用量统计与订阅配额",
                        "檢視用量統計與訂閱配額",
                    ),
                    description: locale::text(
                        "Query aggregate/per-session token usage metrics and live Agent subscription quota snapshots.",
                        "查询全局与单会话的 Token 消耗统计，以及各 Agent 的实时订阅配额。",
                        "查詢全域與單一工作階段的 Token 消耗統計，以及各 Agent 的即時訂閱配額。",
                    ),
                    high_risk: false,
                },
            ],
        },
    ]
}

fn scope_short_label(scope: OperatorScope) -> &'static str {
    use OperatorScope::*;
    match scope {
        SessionsRead => locale::text("Read sessions", "读会话/附件", "讀工作階段/附件"),
        SessionsWrite => locale::text("Create/fork", "创建/派生", "建立/派生"),
        SessionsManage => locale::text("Rename/archive", "重命名/归档", "重命名/封存"),
        SessionsDelete => locale::text("Delete sessions", "删除会话", "刪除工作階段"),
        SessionsPrompt => locale::text("Send messages", "发消息", "傳訊息"),
        SessionsInterrupt => locale::text("Interrupt", "中断轮次", "中斷輪次"),
        RuntimeSelect => locale::text("Switch runtime", "切换模型", "切換模型"),
        DelegationManage => locale::text("Delegation", "团队委派", "團隊委派"),
        TeamRead => locale::text("Read team", "读团队", "讀團隊"),
        ApprovalsRead => locale::text("Read approvals", "看审批", "看審批"),
        ApprovalsResolve => locale::text("Resolve approvals", "批审批", "批審批"),
        WorkbenchRead => locale::text("Read files/Git", "读文件/Git", "讀檔案/Git"),
        FilesWrite => locale::text("Write files", "写文件", "寫檔案"),
        GitWrite => locale::text("Git write", "写 Git", "寫 Git"),
        ProvidersManage => locale::text("Providers/routes", "供应商/路由", "供應商/路由"),
        AgentsManage => locale::text("Agents/auth", "Agent/认证", "Agent/認證"),
        OperatorAdmin => locale::text("Operator admin", "控制管理", "控制管理"),
        RemoteManage => locale::text("Remote/clone", "远程/克隆", "遠端/複製"),
        TerminalsManage => locale::text("Terminals", "终端控制", "終端控制"),
        ImManage => locale::text("IM channels", "IM 渠道", "IM 管道"),
        ProjectsManage => locale::text("Projects", "项目管理", "專案管理"),
        ResourcesManage => locale::text("MCP/Skills", "资源管理", "資源管理"),
        SystemManage => locale::text("System/prefs", "系统与偏好", "系統與偏好"),
        ScheduledManage => locale::text("Schedules", "定时任务", "排程任務"),
        AutomationManage => locale::text("Automations", "自动化", "自動化"),
        UsageRead => locale::text("Usage", "用量统计", "用量統計"),
        EventsRead => locale::text("Events/SSE", "实时事件", "即時事件"),
    }
}

fn matched_preset(scopes: &BTreeSet<OperatorScope>) -> Option<OperatorPreset> {
    for preset in [
        OperatorPreset::Observer,
        OperatorPreset::Operator,
        OperatorPreset::Approver,
        OperatorPreset::Admin,
    ] {
        let preset_set: BTreeSet<OperatorScope> = preset.scopes().into_iter().collect();
        if *scopes == preset_set {
            return Some(preset);
        }
    }
    None
}

fn preset_key(preset: OperatorPreset) -> &'static str {
    match preset {
        OperatorPreset::Observer => "observer",
        OperatorPreset::Operator => "operator",
        OperatorPreset::Approver => "approver",
        OperatorPreset::Admin => "admin",
    }
}

fn preset_label(preset: OperatorPreset) -> &'static str {
    match preset {
        OperatorPreset::Observer => locale::text("Observer", "只读观察者", "唯讀觀察者"),
        OperatorPreset::Operator => locale::text("Operator", "操作员", "操作員"),
        OperatorPreset::Approver => locale::text("Approver", "审批员", "審批員"),
        OperatorPreset::Admin => locale::text("Admin", "管理员", "管理員"),
    }
}

fn preset_description(preset: OperatorPreset) -> &'static str {
    match preset {
        OperatorPreset::Observer => locale::text(
            "Read-only visibility into sessions, timelines, attachments, team state, pending approvals, usage, and live events.",
            "纯只读角色：可查看会话、时间线、图片附件、团队状态、待审批项、用量与实时事件，不能修改任何内容。",
            "純唯讀角色：可檢視工作階段、時間軸、圖片附件、團隊狀態、待審批項、用量與即時事件，不能修改任何內容。",
        ),
        OperatorPreset::Operator => locale::text(
            "Everything in Observer plus creating/forking/managing sessions, sending prompts, interrupting turns, switching models, and delegating team tasks. Cannot auto-approve permissions.",
            "包含观察者全部权限，并可创建/派生/管理会话、发送消息、中断对话、切换模型及发起团队委派，但不能代替人工批准权限。",
            "包含觀察者全部權限，並可建立/派生/管理工作階段、傳送訊息、中斷對話、切換模型及發起團隊委派，但不能代替人工核准權限。",
        ),
        OperatorPreset::Approver => locale::text(
            "Everything in Operator plus resolving agent permission prompts and answering interactive elicitations.",
            "包含操作员全部权限，并可批准/拒绝 Agent 权限请求及回复交互式提问。",
            "包含操作員全部權限，並可核准/拒絕 Agent 權限請求及回覆互動式提問。",
        ),
        OperatorPreset::Admin => locale::text(
            "Everything in Approver plus reading workspace files/Git and managing scheduled tasks & automation workflows. High-risk scopes (files.write, sessions.delete) remain off unless checked below.",
            "包含审批员全部权限，并可读取工作区文件/Git、管理定时任务与自动化流程。高风险权限（写文件、永久删除会话）默认关闭，需手动勾选。",
            "包含審批員全部權限，並可讀取工作區檔案/Git、管理排程任務與自動化流程。高風險權限（寫檔案、永久刪除工作階段）預設關閉，需手動勾選。",
        ),
    }
}

fn default_approval_decision_for_preset(preset: OperatorPreset) -> OperatorApprovalDecision {
    match preset {
        OperatorPreset::Approver | OperatorPreset::Admin => OperatorApprovalDecision::Allow,
        OperatorPreset::Observer | OperatorPreset::Operator => OperatorApprovalDecision::Escalate,
    }
}

fn principal_approvals_blocked_by_policy(principal: &OperatorPrincipal) -> bool {
    if !principal.scopes.contains(&OperatorScope::ApprovalsResolve) {
        return false;
    }
    let Some(policy) = principal.approval_policy.as_ref() else {
        return false;
    };
    policy.default_decision != OperatorApprovalDecision::Allow
        && !policy
            .rules
            .iter()
            .any(|rule| rule.decision == OperatorApprovalDecision::Allow)
}

fn decision_key(decision: OperatorApprovalDecision) -> &'static str {
    match decision {
        OperatorApprovalDecision::Escalate => "escalate",
        OperatorApprovalDecision::Allow => "allow",
        OperatorApprovalDecision::Deny => "deny",
    }
}

fn decision_label(decision: OperatorApprovalDecision) -> &'static str {
    match decision {
        OperatorApprovalDecision::Escalate => {
            locale::text("Escalate to human", "转交人工", "轉交人工")
        }
        OperatorApprovalDecision::Allow => locale::text("Allow approving", "允许批复", "允許批覆"),
        OperatorApprovalDecision::Deny => locale::text("Forbid approving", "禁止批复", "禁止批覆"),
    }
}

fn decision_description(decision: OperatorApprovalDecision) -> &'static str {
    match decision {
        OperatorApprovalDecision::Escalate => locale::text(
            "This principal can only deny/cancel; any approval call is rejected and escalated so a human decides in Vibex.",
            "此主体仅可拒绝或取消；尝试通过 API/MCP 批准时会被拦截并转交人工在 Vibex 界面决定。",
            "此主體僅可拒絕或取消；嘗試透過 API/MCP 核准時會被攔截並轉交人工在 Vibex 介面決定。",
        ),
        OperatorApprovalDecision::Allow => locale::text(
            "Allows this principal to approve permission requests and accept elicitations via API/MCP (required for Approver/Admin clients).",
            "允许此主体通过 API/MCP 批准权限请求与回复交互式提问（审批员与管理员需要开启此项）。",
            "允許此主體透過 API/MCP 核准權限請求與回覆互動式提問（審批員與管理員需要開啟此項）。",
        ),
        OperatorApprovalDecision::Deny => locale::text(
            "Strictly forbid this principal from approving permission requests or accepting elicitations.",
            "严格禁止此主体批准权限请求或接受交互式提问，适合严格受限的只读/沙盒脚本。",
            "嚴格禁止此主體核准權限請求或接受互動式提問，適合嚴格受限的唯讀/沙盒腳本。",
        ),
    }
}

fn short_principal_id(id: &OperatorPrincipalId) -> String {
    let raw = id.as_str();
    if raw.len() <= 18 {
        raw.to_string()
    } else {
        format!("{}…{}", &raw[..12], &raw[raw.len() - 4..])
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

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::OperatorApprovalRule;

    fn sample_principal(
        scopes: Vec<OperatorScope>,
        approval_policy: Option<OperatorApprovalPolicy>,
    ) -> OperatorPrincipal {
        OperatorPrincipal {
            principal_id: OperatorPrincipalId::new(),
            display_name: "approver-bot".to_string(),
            scopes,
            workspace_allowlist: Vec::new(),
            agent_allowlist: Vec::new(),
            approval_policy,
            rate_limit_per_minute: None,
            webhook_url: None,
            has_webhook_secret: false,
            webhook_failures: 0,
            last_acked_seq: 0,
            status: OperatorPrincipalStatus::Active,
            created_at_ms: 100,
            updated_at_ms: 100,
            expires_at_ms: 1_000_000,
            token_preview: None,
            can_reveal_secret: false,
        }
    }

    #[test]
    fn preset_approval_defaults_match_approver_and_admin_roles() {
        assert_eq!(
            default_approval_decision_for_preset(OperatorPreset::Observer),
            OperatorApprovalDecision::Escalate
        );
        assert_eq!(
            default_approval_decision_for_preset(OperatorPreset::Operator),
            OperatorApprovalDecision::Escalate
        );
        assert_eq!(
            default_approval_decision_for_preset(OperatorPreset::Approver),
            OperatorApprovalDecision::Allow
        );
        assert_eq!(
            default_approval_decision_for_preset(OperatorPreset::Admin),
            OperatorApprovalDecision::Allow
        );
    }

    #[test]
    fn blocked_approval_policy_is_detected_for_principals_with_resolve_scope() {
        let blocked = sample_principal(
            vec![OperatorScope::ApprovalsResolve],
            Some(OperatorApprovalPolicy {
                rules: Vec::new(),
                default_decision: OperatorApprovalDecision::Escalate,
                elicitation_decision: OperatorApprovalDecision::Escalate,
            }),
        );
        assert!(principal_approvals_blocked_by_policy(&blocked));

        let allowed_by_default = sample_principal(
            vec![OperatorScope::ApprovalsResolve],
            Some(OperatorApprovalPolicy {
                rules: Vec::new(),
                default_decision: OperatorApprovalDecision::Allow,
                elicitation_decision: OperatorApprovalDecision::Allow,
            }),
        );
        assert!(!principal_approvals_blocked_by_policy(&allowed_by_default));

        let allowed_by_rule = sample_principal(
            vec![OperatorScope::ApprovalsResolve],
            Some(OperatorApprovalPolicy {
                rules: vec![OperatorApprovalRule {
                    workspaces: Vec::new(),
                    agents: Vec::new(),
                    risk_categories: Vec::new(),
                    decision: OperatorApprovalDecision::Allow,
                    allow_session_grant: false,
                }],
                default_decision: OperatorApprovalDecision::Escalate,
                elicitation_decision: OperatorApprovalDecision::Escalate,
            }),
        );
        assert!(!principal_approvals_blocked_by_policy(&allowed_by_rule));

        let without_scope = sample_principal(
            vec![OperatorScope::SessionsRead],
            Some(OperatorApprovalPolicy {
                rules: Vec::new(),
                default_decision: OperatorApprovalDecision::Escalate,
                elicitation_decision: OperatorApprovalDecision::Escalate,
            }),
        );
        assert!(!principal_approvals_blocked_by_policy(&without_scope));
    }
}
