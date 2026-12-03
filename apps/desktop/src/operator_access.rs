//! External Control (Operator Access) settings page.
//!
//! Manages the runtime's local/headless External Control surface. The page is
//! organised around the one task it exists for — letting another app drive
//! Vibex — so it reads as four short sections instead of a wall of fields:
//!
//! 1. **Get connected**: three steps that light up as they are done, with the
//!    client snippet beside them.
//! 2. **Access tokens**: create a token from a role, then scan the tokens that
//!    exist; permissions and allowlists live behind the editor.
//! 3. **Listener**: the on/off switch and address; security posture and
//!    retention sit behind "Advanced".
//! 4. **Recent activity**: what external clients called, collapsed to a list.
//!
//! Everything goes through [`vibex_backend::ManagementBackend`] so the page
//! works identically against a local and a remote runtime.

use std::collections::{BTreeSet, HashMap};

use chrono::{Local, TimeZone};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, Hsla, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    StyledExt as _, Theme,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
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

/// The page column width below which "Get connected" stacks its steps above
/// the snippet instead of placing them side by side.
///
/// Each half needs room for a readable step label and a snippet line; below
/// this the two columns would each be too narrow to scan.
const CONNECT_TWO_COLUMN_MIN_WIDTH: f32 = 640.0;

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
    /// Whether the listener's security and retention fields are shown.
    listener_advanced: bool,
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
    snippet_tab: ConnectSnippetTab,
    /// Whether the user has copied a snippet this session.
    snippet_copied: bool,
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
                "e.g. Claude Desktop, CI bot",
                "例如 Claude Desktop、CI 机器人",
                "例如 Claude Desktop、CI 機器人",
            ))
        });
        let token_ttl_days_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("30")
                .placeholder("30")
        });
        let token_workspaces_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "/path/to/repo1, /path/to/repo2",
                "/path/to/repo1, /path/to/repo2",
                "/path/to/repo1, /path/to/repo2",
            ))
        });
        let token_agents_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "codex, claude-code",
                "codex, claude-code",
                "codex, claude-code",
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
            listener_advanced: false,
            token_name_input,
            token_scopes: default_scopes,
            token_scopes_expanded: false,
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
            snippet_tab: ConnectSnippetTab::McpHttp,
            snippet_copied: false,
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
                    "Saved locally. You can show or copy it again from Access tokens.",
                    "已保存在本地，之后可在「访问令牌」中再次查看或复制。",
                    "已儲存在本機，之後可在「存取權杖」中再次檢視或複製。",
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

    // -----------------------------------------------------------------
    // Page header: what this page is for, and the one state that matters.
    // -----------------------------------------------------------------

    /// The page's opening statement: a title, one sentence of purpose, and the
    /// listener state as the page's single status line.
    ///
    /// The old page repeated "external control" in a title, a badge, a section
    /// heading, and a step list. Here the title names the page, the sentence
    /// names the outcome, and everything else is a section below.
    fn render_page_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_start()
            .justify_between()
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
                            "Let other apps drive Vibex: create a token, turn on the listener, paste the snippet.",
                            "让其他应用操作 Vibex：创建令牌、开启监听，粘贴配置即可。",
                            "讓其他應用程式操作 Vibex：建立權杖、開啟監聽，貼上設定即可。",
                        ),
                    )),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(self.render_listener_state(cx))
                    .child(
                        Button::new("operator-access-refresh")
                            .small()
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .tooltip(locale::text("Refresh", "刷新", "重新整理"))
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            )
            .into_any_element()
    }

    /// The listener state as one line: colour + dot + word, never colour alone.
    fn render_listener_state(&self, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (color, label, detail) = match &self.status {
            Some(status) if status.running => (
                cx.theme().success,
                locale::text("Listening", "监听中", "監聽中"),
                status
                    .endpoint
                    .clone()
                    .unwrap_or_else(|| self.active_endpoint_base()),
            ),
            Some(status) if status.config.enabled => (
                cx.theme().warning,
                locale::text("Saved, not running", "已保存，未运行", "已儲存，未執行"),
                locale::text(
                    "Save again to restart the listener.",
                    "请再次保存以重启监听。",
                    "請再次儲存以重新啟動監聽。",
                )
                .to_string(),
            ),
            _ => (
                cx.theme().muted_foreground,
                locale::text("Off", "未启用", "未啟用"),
                locale::text(
                    "Turn it on in Listener.",
                    "在「监听」中开启。",
                    "在「監聽」中開啟。",
                )
                .to_string(),
            ),
        };

        h_flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(color.opacity(0.12))
            .child(div().flex_none().size(px(6.0)).rounded_full().bg(color))
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(color)
                    .child(label),
            )
            .child(
                div()
                    .max_w(px(240.0))
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(detail),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------
    // Get connected: one primary path, with the client snippet beside it.
    // -----------------------------------------------------------------

    /// "Get connected": the three steps that actually have to happen, each
    /// showing whether it is already true, next to the snippet the user copies.
    ///
    /// The steps are the page's navigation. A step that is not done yet is a
    /// button that takes the user to the section that finishes it, instead of a
    /// paragraph telling them to scroll somewhere and find a control.
    fn render_connect_section(&self, stacked: bool, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();

        let is_running = self.status.as_ref().is_some_and(|s| s.running);
        let has_token = self
            .principals
            .iter()
            .any(|p| p.status == OperatorPrincipalStatus::Active);

        let steps = v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(self.render_connect_step(
                "listener",
                1,
                is_running,
                locale::text("Listener on", "启用监听", "啟用監聽"),
                if is_running {
                    locale::text("Reachable", "已可访问", "已可存取").to_string()
                } else {
                    locale::text("Not listening", "未监听", "未監聽").to_string()
                },
                cx,
            ))
            .child(self.render_connect_step(
                "token",
                2,
                has_token,
                locale::text("Access token", "访问令牌", "存取權杖"),
                if has_token {
                    locale::text("Issued", "已签发", "已簽發").to_string()
                } else {
                    locale::text("None yet", "尚未签发", "尚未簽發").to_string()
                },
                cx,
            ))
            .child(self.render_connect_step(
                "client",
                3,
                self.snippet_copied,
                locale::text("Paste into your client", "粘贴到客户端", "貼到用戶端"),
                if self.snippet_copied {
                    locale::text("Copied", "已复制", "已複製").to_string()
                } else {
                    locale::text("Copy the snippet", "复制连接配置", "複製連線設定").to_string()
                },
                cx,
            ));

        let snippet = self.render_snippet_card(cx);

        // Steps and snippet share a row only when the page has room for both;
        // below that they stack, steps first, because the steps are the task
        // and the snippet is what finishing it produces.
        let body = if stacked {
            v_flex()
                .w_full()
                .min_w_0()
                .gap_4()
                .child(steps)
                .child(snippet)
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .min_w_0()
                .items_stretch()
                .gap_4()
                .child(div().flex_1().min_w_0().child(steps))
                .child(div().flex_1().min_w_0().child(snippet))
                .into_any_element()
        };

        card(
            locale::text("Get connected", "接入步骤", "接入步驟"),
            None,
            body,
            is_dark,
            cx,
        )
    }

    /// One numbered step: a badge, the step, and whether it is done.
    ///
    /// The steps are a checklist, not navigation. The controls that finish them
    /// are the sections directly below, so a step never promises a jump the
    /// page cannot make.
    fn render_connect_step(
        &self,
        id: &'static str,
        number: u8,
        done: bool,
        title: &'static str,
        state: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().primary;
        let success = cx.theme().success;

        let badge_color = if done { success } else { muted };
        let badge = div()
            .flex_none()
            .size(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(badge_color.opacity(0.16))
            .text_xs()
            .font_semibold()
            .text_color(badge_color)
            .child(if done {
                "✓".to_string()
            } else {
                number.to_string()
            });

        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(1.0))
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(if done { muted } else { foreground })
                    .child(title),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(if done { muted } else { accent })
                    .whitespace_normal()
                    .child(state),
            );

        h_flex()
            .id(SharedString::from(format!("operator-step-{id}")))
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .px_2()
            .py_2()
            .rounded(px(8.0))
            .child(badge)
            .child(text)
            .into_any_element()
    }

    /// The connection snippet, with its target chosen as three short tabs.
    fn render_snippet_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;

        let tabs = [
            (
                ConnectSnippetTab::McpHttp,
                "mcp-http",
                locale::text("Claude / Cursor", "Claude / Cursor", "Claude / Cursor"),
            ),
            (
                ConnectSnippetTab::HttpCurl,
                "http-curl",
                locale::text("REST / curl", "REST / curl", "REST / curl"),
            ),
            (
                ConnectSnippetTab::McpStdio,
                "mcp-stdio",
                locale::text("CLI (stdio)", "命令行（stdio）", "命令列（stdio）"),
            ),
        ];

        let snippet = self.build_connect_snippet(self.snippet_tab);
        let snippet_copy = snippet.clone();
        let has_real_token = self.has_revealable_token();

        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .font_medium()
                    .text_color(foreground)
                    .child(locale::text("Connection snippet", "连接配置", "連線設定")),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(h_flex().flex_wrap().gap_1().children(tabs.into_iter().map(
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
                            .label(locale::text("Copy", "复制", "複製"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.snippet_copied = true;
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
            .when(!has_real_token, |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(muted)
                        .child(locale::text(
                            "This is a placeholder until a token exists.",
                            "尚未创建令牌时，这里只是占位符。",
                            "尚未建立權杖時，這裡只是佔位符。",
                        )),
                )
            })
            .into_any_element()
    }

    fn has_revealable_token(&self) -> bool {
        self.last_issued.is_some() || !self.revealed_secrets.is_empty()
    }

    // -----------------------------------------------------------------
    // Access tokens: issue at the top, then the list of what exists.
    // -----------------------------------------------------------------

    /// "Access tokens": one primary action, then the existing tokens.
    ///
    /// Issuing is a compact form with a role picker — the five presets cover
    /// what almost everyone wants, and the 27 individual scopes live behind
    /// "Customise permissions" instead of being the first thing on screen.
    fn render_tokens_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        card(
            locale::text("Access tokens", "访问令牌", "存取權杖"),
            Some(locale::text(
                "One token per client. Pick a role; revoke it when the client is gone.",
                "每个客户端一个令牌：选择角色，不用时撤销。",
                "每個用戶端一個權杖：選擇角色，不用時撤銷。",
            )),
            v_flex()
                .w_full()
                .min_w_0()
                .gap_4()
                .child(self.render_token_issue_form(cx))
                .child(self.render_token_list(cx))
                .into_any_element(),
            is_dark,
            cx,
        )
    }

    fn render_token_issue_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let accent = cx.theme().primary;

        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            // Row 1: what it is called.
            .child(field(
                locale::text("Name", "名称", "名稱"),
                Input::new(&self.token_name_input)
                    .small()
                    .w_full()
                    .into_any_element(),
                cx,
            ))
            // Row 2: what it may do, as four human roles.
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(locale::text("What can it do?", "它能做什么？", "它能做什麼？")),
                    )
                    .child(self.render_role_picker("issue", &self.token_scopes, false, cx))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(foreground)
                            .child(role_summary(&self.token_scopes, cx)),
                    ),
            )
            // Row 3: how long it lasts, and the escape hatches.
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(
                        div().w(px(140.0)).flex_none().child(field(
                            locale::text("Expires in (days)", "有效期（天）", "有效期（天）"),
                            Input::new(&self.token_ttl_days_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        )),
                    )
                    .child(
                        Button::new("operator-issue-advanced-toggle")
                            .xsmall()
                            .ghost()
                            .icon(if self.token_scopes_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label(locale::text(
                                "Customise permissions",
                                "自定义权限",
                                "自訂權限",
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.token_scopes_expanded = !this.token_scopes_expanded;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("operator-issue-token")
                            .small()
                            .primary()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .label(locale::text("Create token", "创建令牌", "建立權杖"))
                            .on_click(cx.listener(|this, _, _, cx| this.issue_token(cx))),
                    ),
            )
            // Advanced: scopes, the approval authority, and the allowlists.
            .when(self.token_scopes_expanded, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .pt_3()
                        .border_t_1()
                        .border_color(border.opacity(0.5))
                        .child(self.render_scope_matrix("issue", &self.token_scopes, false, cx))
                        .child(self.render_approval_choice(cx))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .gap_3()
                                .items_start()
                                .child(field(
                                    locale::text(
                                        "Only these workspaces",
                                        "只允许这些工作区",
                                        "只允許這些工作區",
                                    ),
                                    Input::new(&self.token_workspaces_input)
                                        .small()
                                        .w_full()
                                        .into_any_element(),
                                    cx,
                                ))
                                .child(field(
                                    locale::text("Only these Agents", "只允许这些 Agent", "只允許這些 Agent"),
                                    Input::new(&self.token_agents_input)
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
                                        Input::new(&self.token_rate_limit_input)
                                            .small()
                                            .w_full()
                                            .into_any_element(),
                                        cx,
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(muted)
                                .child(locale::text(
                                    "Leave the allowlists empty to permit every workspace and Agent.",
                                    "白名单留空表示允许全部工作区与 Agent。",
                                    "白名單留空表示允許全部工作區與 Agent。",
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(accent)
                                .child(locale::text(
                                    "Permissions can be changed after the token is created.",
                                    "令牌创建后仍可随时调整权限。",
                                    "權杖建立後仍可隨時調整權限。",
                                )),
                        ),
                )
            })
            .into_any_element()
    }

    /// The four human roles as a compact, single-choice row.
    ///
    /// Selecting a role replaces the scope set; the detailed matrix below stays
    /// the authority and switches to "Custom" as soon as a scope is toggled.
    fn render_role_picker(
        &self,
        id_prefix: &'static str,
        selected_scopes: &BTreeSet<OperatorScope>,
        is_edit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presets = [
            OperatorPreset::Observer,
            OperatorPreset::Operator,
            OperatorPreset::Approver,
            OperatorPreset::Admin,
        ];
        let current = matched_preset(selected_scopes);

        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap_2()
            .children(presets.into_iter().map(|preset| {
                let selected = current == Some(preset);
                Button::new(SharedString::from(format!(
                    "{id_prefix}-role-{}",
                    preset_key(preset)
                )))
                .small()
                .outline()
                .selected(selected)
                .tooltip(preset_description(preset))
                .label(preset_label(preset))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next: BTreeSet<OperatorScope> = preset.scopes().into_iter().collect();
                    let decision = default_approval_decision_for_preset(preset);
                    if is_edit {
                        this.edit_scopes = next;
                        this.edit_approval_default = decision;
                    } else {
                        this.token_scopes = next;
                        this.token_approval_default = decision;
                    }
                    cx.notify();
                }))
            }))
            .into_any_element()
    }

    fn render_approval_choice(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let decisions = [
            OperatorApprovalDecision::Escalate,
            OperatorApprovalDecision::Allow,
            OperatorApprovalDecision::Deny,
        ];
        let current = self.token_approval_default;
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(locale::text(
                "When this client asks to approve a tool call",
                "当此客户端请求批准工具调用时",
                "當此用戶端請求核准工具呼叫時",
            )))
            .child(h_flex().w_full().min_w_0().flex_wrap().gap_2().children(
                decisions.into_iter().map(|decision| {
                    Button::new(SharedString::from(format!(
                        "issue-approval-{}",
                        decision_key(decision)
                    )))
                    .xsmall()
                    .outline()
                    .selected(current == decision)
                    .label(decision_label(decision))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.token_approval_default = decision;
                        cx.notify();
                    }))
                }),
            ))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(muted)
                    .child(decision_description(current)),
            )
            .into_any_element()
    }

    /// The token list: one row per client, scannable, with secondary commands
    /// behind an overflow menu.
    fn render_token_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;

        if self.principals.is_empty() {
            return empty_block(
                locale::text("No tokens yet", "还没有令牌", "還沒有權杖"),
                locale::text(
                    "Name one above and choose Create token.",
                    "在上方填写名称并点击「创建令牌」。",
                    "在上方填寫名稱並點擊「建立權杖」。",
                ),
                cx,
            );
        }

        v_flex()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .border_t_1()
                    .border_color(border.opacity(0.5)),
            )
            .children(
                self.principals
                    .iter()
                    .map(|principal| self.render_token_row(principal, cx)),
            )
            .into_any_element()
    }

    /// Opens or closes the inline editor for one token.
    ///
    /// The editor is one at a time: opening another token's editor replaces the
    /// draft rather than showing two permission matrices that could be saved
    /// against the wrong token.
    fn toggle_token_editor(&mut self, principal: &OperatorPrincipal, cx: &mut Context<Self>) {
        if self.editing_principal_id.as_ref() == Some(&principal.principal_id) {
            self.editing_principal_id = None;
            cx.notify();
            return;
        }
        self.begin_edit_principal(principal, cx);
    }

    fn render_token_row(
        &self,
        principal: &OperatorPrincipal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border = cx.theme().border;
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let warning = cx.theme().warning;
        let danger = cx.theme().danger;
        let accent = cx.theme().primary;

        let principal_id = principal.principal_id.clone();
        let id_key = principal.principal_id.to_string();
        let is_active = principal.status == OperatorPrincipalStatus::Active;
        let is_editing = self.editing_principal_id.as_ref() == Some(&principal_id);
        let revealed = self.revealed_secrets.get(&principal_id).cloned();
        let is_revealing = self.revealing_principal.as_ref() == Some(&principal_id);
        let scope_set: BTreeSet<OperatorScope> = principal.scopes.iter().copied().collect();
        let role = matched_preset(&scope_set)
            .map(preset_label)
            .unwrap_or_else(|| locale::text("Custom", "自定义", "自訂"));

        let status_color = if is_active { success } else { muted };
        let status_label = if is_active {
            locale::text("Active", "有效", "有效")
        } else {
            locale::text("Revoked", "已撤销", "已撤銷")
        };

        // Short metadata: role, scope count, expiry. No allowlist/rate/approval
        // dump — those belong to the editor, not the scan.
        let meta = format!(
            "{} · {} {} · {} {}",
            role,
            principal.scopes.len(),
            locale::text("permissions", "项权限", "項權限"),
            locale::text("expires", "有效期至", "有效期至"),
            short_expiry(principal.expires_at_ms),
        );

        let status_badge = div()
            .flex_none()
            .px_2()
            .py(px(1.0))
            .rounded(px(4.0))
            .bg(status_color.opacity(0.14))
            .text_xs()
            .font_semibold()
            .text_color(status_color)
            .child(status_label);

        let identity = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(1.0))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .text_color(foreground)
                            .child(principal.display_name.clone()),
                    )
                    .child(status_badge),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(meta),
            );

        // The token value: masked until revealed, and only for live tokens.
        let token_line = is_active.then(|| {
            let value = revealed
                .clone()
                .or_else(|| principal.token_preview.clone())
                .unwrap_or_else(|| {
                    locale::text(
                        "Issued before tokens were viewable — rotate to see it",
                        "旧令牌不可回看，轮换一次即可查看",
                        "舊權杖不可回看，輪換一次即可檢視",
                    )
                    .to_string()
                });
            let shown = revealed.is_some();
            let pid_view = principal_id.clone();
            let pid_copy = principal_id.clone();
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(if shown { foreground } else { muted })
                        .child(value),
                )
                .child(
                    Button::new(SharedString::from(format!("operator-reveal-{id_key}")))
                        .xsmall()
                        .ghost()
                        .loading(is_revealing)
                        .icon(if shown {
                            IconName::EyeOff
                        } else {
                            IconName::Eye
                        })
                        .label(if shown {
                            locale::text("Hide", "隐藏", "隱藏")
                        } else {
                            locale::text("Show", "查看", "檢視")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reveal_or_copy_secret(pid_view.clone(), false, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("operator-copy-token-{id_key}")))
                        .xsmall()
                        .ghost()
                        .loading(is_revealing)
                        .icon(IconName::Copy)
                        .tooltip(locale::text("Copy token", "复制令牌", "複製權杖"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reveal_or_copy_secret(pid_copy.clone(), true, cx);
                        })),
                )
        });

        let blocked_warning = (is_active && principal_approvals_blocked_by_policy(principal)).then(|| {
            warning_block(
                locale::text(
                    "Approvals are blocked by this token's policy. Set it to Allow approving in Edit permissions.",
                    "该令牌的策略拦截了批复。请在「编辑权限」中改为「允许批复」。",
                    "該權杖的策略攔截了批覆。請在「編輯權限」中改為「允許批覆」。",
                ),
                warning,
                foreground,
            )
        });

        let more_menu = {
            let center = cx.weak_entity();
            let edit = principal.clone();
            let rotate_id = principal_id.clone();
            let revoke_id = principal_id.clone();
            let delete_id = principal_id.clone();
            let active = is_active;
            let busy = self.busy;
            Button::new(SharedString::from(format!("operator-more-{id_key}")))
                .xsmall()
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip(locale::text("More actions", "更多操作", "更多操作"))
                .disabled(busy)
                .dropdown_menu(move |menu, _, _| {
                    let edit = edit.clone();
                    let show_edit = {
                        let center = center.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            center
                                .update(cx, |this, cx| this.toggle_token_editor(&edit, cx))
                                .ok();
                        }
                    };
                    let rotate = {
                        let center = center.clone();
                        let id = rotate_id.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            center
                                .update(cx, |this, cx| this.rotate_token(id.clone(), cx))
                                .ok();
                        }
                    };
                    let revoke = {
                        let center = center.clone();
                        let id = revoke_id.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            center
                                .update(cx, |this, cx| {
                                    this.pending_revoke = Some(id.clone());
                                    cx.notify();
                                })
                                .ok();
                        }
                    };
                    let delete = {
                        let center = center.clone();
                        let id = delete_id.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            center
                                .update(cx, |this, cx| {
                                    this.pending_delete = Some(id.clone());
                                    cx.notify();
                                })
                                .ok();
                        }
                    };
                    menu.item(
                        PopupMenuItem::new(locale::text(
                            if is_editing {
                                "Close editor"
                            } else {
                                "Edit permissions"
                            },
                            if is_editing {
                                "收起编辑"
                            } else {
                                "编辑权限"
                            },
                            if is_editing {
                                "收合編輯"
                            } else {
                                "編輯權限"
                            },
                        ))
                        .icon(IconName::Settings2)
                        .disabled(!active)
                        .on_click(show_edit),
                    )
                    .item(
                        PopupMenuItem::new(locale::text("Rotate token", "轮换令牌", "輪換權杖"))
                            .icon(IconName::RotateCw)
                            .disabled(!active)
                            .on_click(rotate),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(locale::text("Revoke", "撤销", "撤銷"))
                            .icon(IconName::CircleX)
                            .disabled(!active)
                            .on_click(revoke),
                    )
                    .item(
                        PopupMenuItem::new(locale::text(
                            "Delete permanently",
                            "永久删除",
                            "永久刪除",
                        ))
                        .icon(Icon::default().path("icons/vibex/trash-2.svg"))
                        .disabled(active)
                        .on_click(delete),
                    )
                })
        };

        let confirming_revoke = self.pending_revoke.as_ref() == Some(&principal_id);
        let confirming_delete = self.pending_delete.as_ref() == Some(&principal_id);

        let mut row = v_flex()
            .id(SharedString::from(format!("operator-principal-{id_key}")))
            .w_full()
            .min_w_0()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(border.opacity(0.35))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap_3()
                    .child(identity)
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            // Ink stays visible: a destructive command must not
                            // hide behind hover, and the menu is always there.
                            .child(more_menu),
                    ),
            )
            .when_some(token_line, |this, line| this.child(line))
            .when_some(blocked_warning, |this, warning| this.child(warning));

        if confirming_revoke {
            row = row.child(confirm_strip(
                &id_key,
                locale::text(
                    "Revoke this token? Clients using it stop working immediately.",
                    "撤销此令牌？正在使用它的客户端会立即失效。",
                    "撤銷此權杖？正在使用它的用戶端會立即失效。",
                ),
                locale::text("Revoke", "撤销", "撤銷"),
                danger,
                {
                    let center = cx.weak_entity();
                    let id = principal_id.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        center
                            .update(cx, |this, cx| this.revoke_principal(id.clone(), cx))
                            .ok();
                    }
                },
                {
                    let center = cx.weak_entity();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        center
                            .update(cx, |this, cx| {
                                this.pending_revoke = None;
                                cx.notify();
                            })
                            .ok();
                    }
                },
                cx,
            ));
        }

        if confirming_delete {
            row = row.child(confirm_strip(
                &id_key,
                locale::text(
                    "Delete this revoked token permanently? Its audit history is kept.",
                    "永久删除这个已撤销的令牌？审计历史会保留。",
                    "永久刪除這個已撤銷的權杖？稽核歷史會保留。",
                ),
                locale::text("Delete", "删除", "刪除"),
                danger,
                {
                    let center = cx.weak_entity();
                    let id = principal_id.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        center
                            .update(cx, |this, cx| this.delete_principal(id.clone(), cx))
                            .ok();
                    }
                },
                {
                    let center = cx.weak_entity();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        center
                            .update(cx, |this, cx| {
                                this.pending_delete = None;
                                cx.notify();
                            })
                            .ok();
                    }
                },
                cx,
            ));
        }

        if is_active && is_editing {
            row = row.child(self.render_token_editor(&id_key, accent, cx));
        }

        row.into_any_element()
    }

    /// Inline editor for one token: the same role picker and matrix as issuing,
    /// plus the allowlists. Reachable from the row's overflow menu.
    fn render_token_editor(
        &self,
        id_key: &str,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let id_key = id_key.to_string();

        v_flex()
            .w_full()
            .min_w_0()
            .mt_2()
            .p_3()
            .gap_3()
            .rounded(px(8.0))
            .border_1()
            .border_color(accent.opacity(0.35))
            .bg(cx.theme().background.opacity(0.65))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(foreground)
                            .child(locale::text(
                                "Permissions and limits",
                                "权限与限制",
                                "權限與限制",
                            )),
                    )
                    .child(
                        Button::new(SharedString::from(format!("operator-edit-close-{id_key}")))
                            .xsmall()
                            .ghost()
                            .label(locale::text("Close", "收起", "收合"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing_principal_id = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_3()
                    .items_start()
                    .child(field(
                        locale::text("Name", "名称", "名稱"),
                        Input::new(&self.edit_name_input)
                            .small()
                            .w_full()
                            .into_any_element(),
                        cx,
                    ))
                    .child(
                        div().w(px(140.0)).flex_none().child(field(
                            locale::text("Rate limit / min", "限流/分钟", "限流/分鐘"),
                            Input::new(&self.edit_rate_limit_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        )),
                    ),
            )
            .child(self.render_role_picker("edit", &self.edit_scopes, true, cx))
            .child(self.render_scope_matrix("edit", &self.edit_scopes, true, cx))
            .child(self.render_edit_approval(cx))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_3()
                    .items_start()
                    .child(field(
                        locale::text(
                            "Only these workspaces",
                            "只允许这些工作区",
                            "只允許這些工作區",
                        ),
                        Input::new(&self.edit_workspaces_input)
                            .small()
                            .w_full()
                            .into_any_element(),
                        cx,
                    ))
                    .child(field(
                        locale::text("Only these Agents", "只允许这些 Agent", "只允許這些 Agent"),
                        Input::new(&self.edit_agents_input)
                            .small()
                            .w_full()
                            .into_any_element(),
                        cx,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(muted)
                    .child(locale::text(
                        "Changes apply to the next request this client makes.",
                        "修改会在该客户端的下一次请求时生效。",
                        "修改會在該用戶端下一次請求時生效。",
                    )),
            )
            .child(
                h_flex().w_full().justify_end().gap_2().child(
                    Button::new(SharedString::from(format!("operator-edit-save-{id_key}")))
                        .small()
                        .primary()
                        .loading(self.busy)
                        .disabled(self.busy)
                        .label(locale::text("Save changes", "保存更改", "儲存變更"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_principal_edit(cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_edit_approval(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let decisions = [
            OperatorApprovalDecision::Escalate,
            OperatorApprovalDecision::Allow,
            OperatorApprovalDecision::Deny,
        ];
        let current = self.edit_approval_default;
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(locale::text(
                "When this client asks to approve a tool call",
                "当此客户端请求批准工具调用时",
                "當此用戶端請求核准工具呼叫時",
            )))
            .child(h_flex().w_full().min_w_0().flex_wrap().gap_2().children(
                decisions.into_iter().map(|decision| {
                    Button::new(SharedString::from(format!(
                        "edit-approval-{}",
                        decision_key(decision)
                    )))
                    .xsmall()
                    .outline()
                    .selected(current == decision)
                    .label(decision_label(decision))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_approval_default = decision;
                        cx.notify();
                    }))
                }),
            ))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(muted)
                    .child(decision_description(current)),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------
    // Listener: the on/off and address, with security behind a disclosure.
    // -----------------------------------------------------------------

    /// "Listener": the switch and address first, the security posture next,
    /// and the low-level fields behind "Advanced".
    fn render_listener_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;

        let dirty = self.is_config_dirty(cx);
        // An enabled-but-stopped listener has no unsaved edits, yet saving is
        // the only way back to running. Offer it in that state too, or the page
        // tells the reader to do something it disables.
        let needs_restart = self
            .status
            .as_ref()
            .is_some_and(|status| status.config.enabled && !status.running);
        let can_save = dirty || needs_restart;
        let endpoint = self.status.as_ref().and_then(|s| s.endpoint.clone());
        let host_value = self.listen_host_input.read(cx).value().trim().to_string();
        let is_loopback = matches!(
            host_value.to_ascii_lowercase().as_str(),
            "127.0.0.1" | "::1" | "localhost"
        );
        let allowed_hosts_empty =
            parse_csv(self.allowed_hosts_input.read(cx).value().as_ref()).is_empty();

        let body = v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            // The enable switch is the one decision on this section.
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(foreground)
                                    .child(locale::text(
                                        "Allow external clients",
                                        "允许外部客户端连接",
                                        "允許外部用戶端連線",
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .whitespace_normal()
                                    .text_color(muted)
                                    .child(locale::text(
                                        "Off by default. Turning it on opens an authenticated HTTP and MCP endpoint.",
                                        "默认关闭。开启后提供需要认证的 HTTP 与 MCP 端点。",
                                        "預設關閉。開啟後提供需要驗證的 HTTP 與 MCP 端點。",
                                    )),
                            ),
                    )
                    .child(
                        Switch::new("operator-enabled-switch")
                            .small()
                            .checked(self.enabled)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, checked, _, cx| {
                                this.enabled = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(
                        div().flex_1().min_w(px(180.0)).child(field(
                            locale::text("Address", "监听地址", "監聽位址"),
                            Input::new(&self.listen_host_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        )),
                    )
                    .child(
                        div().w(px(110.0)).flex_none().child(field(
                            locale::text("Port", "端口", "連接埠"),
                            Input::new(&self.listen_port_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        )),
                    )
                    .child(
                        Button::new("operator-advanced-toggle")
                            .xsmall()
                            .ghost()
                            .icon(if self.listener_advanced {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label(locale::text("Advanced", "高级选项", "進階選項"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.listener_advanced = !this.listener_advanced;
                                cx.notify();
                            })),
                    ),
            )
            // One sentence of consequence, not a paragraph.
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(muted)
                    .child(if is_loopback {
                        locale::text(
                            "Only this computer can reach it.",
                            "仅本机可以访问。",
                            "僅本機可以存取。",
                        )
                    } else if !self.public_mode {
                        locale::text(
                            "Other devices can reach this address. Allow network access and list the hosts below.",
                            "其他设备可以访问该地址。请在下方允许网络访问并填写 Host。",
                            "其他裝置可以存取該位址。請在下方允許網路存取並填寫 Host。",
                        )
                    } else if allowed_hosts_empty {
                        locale::text(
                            "List at least one allowed host, or requests will be rejected.",
                            "至少填写一个允许的 Host，否则请求会被拒绝。",
                            "至少填寫一個允許的 Host，否則請求會被拒絕。",
                        )
                    } else {
                        locale::text(
                            "Reachable from the hosts you listed.",
                            "仅填写的主机可以访问。",
                            "僅填寫的主機可以存取。",
                        )
                    }),
            )
            .when_some(endpoint, |this, endpoint| {
                this.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(cx.theme().background.opacity(0.6))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(foreground)
                                .child(endpoint.clone()),
                        )
                        .child(
                            Button::new("operator-copy-endpoint")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Copy)
                                .tooltip(locale::text("Copy address", "复制地址", "複製位址"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_with_feedback(
                                        endpoint.clone(),
                                        locale::text(
                                            "Endpoint URL copied.",
                                            "已复制监听地址。",
                                            "已複製監聽位址。",
                                        ),
                                        cx,
                                    );
                                })),
                        ),
                )
            })
            // Advanced: the security posture and retention settings.
            .when(self.listener_advanced, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .pt_3()
                        .border_t_1()
                        .border_color(border.opacity(0.5))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(1.0))
                                        .child(div().text_xs().text_color(foreground).child(
                                            locale::text(
                                                "Reachable from other devices",
                                                "允许其他设备访问",
                                                "允許其他裝置存取",
                                            ),
                                        ))
                                        .child(
                                            div()
                                                .text_xs()
                                                .whitespace_normal()
                                                .text_color(muted)
                                                .child(locale::text(
                                                    "Required for Tailscale, LAN, or a reverse proxy.",
                                                    "使用 Tailscale、局域网或反向代理时需要开启。",
                                                    "使用 Tailscale、區域網路或反向代理時需要開啟。",
                                                )),
                                        ),
                                )
                                .child(
                                    Switch::new("operator-public-mode-switch")
                                        .small()
                                        .checked(self.public_mode)
                                        .disabled(self.busy)
                                        .on_click(cx.listener(|this, checked, _, cx| {
                                            this.public_mode = *checked;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(field(
                            locale::text("Allowed hosts", "允许的 Host", "允許的 Host"),
                            Input::new(&self.allowed_hosts_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        ))
                        .child(field(
                            locale::text(
                                "Allowed browser origins",
                                "允许的浏览器 Origin",
                                "允許的瀏覽器 Origin",
                            ),
                            Input::new(&self.allowed_origins_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        ))
                        .child(field(
                            locale::text(
                                "Default rate limit / min",
                                "默认限流/分钟",
                                "預設限流/分鐘",
                            ),
                            Input::new(&self.default_rate_limit_input)
                                .small()
                                .w_full()
                                .into_any_element(),
                            cx,
                        )),
                )
            })
            // Save is the section's commitment; it appears only when needed.
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(if dirty || needs_restart {
                                cx.theme().warning
                            } else {
                                muted
                            })
                            .child(if dirty {
                                locale::text(
                                    "Unsaved changes",
                                    "有未保存的修改",
                                    "有未儲存的變更",
                                )
                            } else if needs_restart {
                                locale::text(
                                    "Enabled but not running",
                                    "已启用但未运行",
                                    "已啟用但未執行",
                                )
                            } else {
                                locale::text("Saved", "已保存", "已儲存")
                            }),
                    )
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
                                        .label(locale::text("Discard", "放弃修改", "放棄修改"))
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
                                    .disabled(self.busy || !can_save)
                                    .label(if needs_restart && !dirty {
                                        locale::text("Start listener", "启动监听", "啟動監聽")
                                    } else {
                                        locale::text("Save", "保存", "儲存")
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.save_config(cx))),
                            ),
                    ),
            );

        let body = body.into_any_element();
        card(
            locale::text("Listener", "监听", "監聽"),
            None,
            body,
            is_dark,
            cx,
        )
    }

    // -----------------------------------------------------------------
    // Audit: the record of what external clients did.
    // -----------------------------------------------------------------

    fn render_audit_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let warning = cx.theme().warning;
        let danger = cx.theme().danger;

        let names: HashMap<&OperatorPrincipalId, &str> = self
            .principals
            .iter()
            .map(|p| (&p.principal_id, p.display_name.as_str()))
            .collect();

        let rows: Vec<AnyElement> = self
            .audit
            .iter()
            .map(|record| {
                let (color, label) = match record.outcome {
                    OperatorAuditOutcome::Ok => (success, "ok"),
                    OperatorAuditOutcome::Denied => (warning, "denied"),
                    OperatorAuditOutcome::Error => (danger, "error"),
                };
                let who = match record.principal_id.as_ref() {
                    Some(pid) => names
                        .get(pid)
                        .map(|name| format!("{name} ({})", short_principal_id(pid)))
                        .unwrap_or_else(|| short_principal_id(pid)),
                    None => locale::text("unauthenticated", "未认证", "未驗證").to_string(),
                };
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_3()
                    .py_2()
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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(foreground)
                            .child(record.tool_name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{who} · {} ms", record.duration_ms)),
                    )
                    .into_any_element()
            })
            .collect();

        let body = if rows.is_empty() {
            empty_block(
                locale::text("No calls yet", "还没有调用记录", "還沒有呼叫記錄"),
                locale::text(
                    "Calls from external clients appear here.",
                    "外部客户端的调用会记录在这里。",
                    "外部用戶端的呼叫會記錄在這裡。",
                ),
                cx,
            )
        } else {
            v_flex()
                .w_full()
                .min_w_0()
                .p_3()
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border.opacity(0.5))
                .children(rows)
                .into_any_element()
        };

        card(
            locale::text("Recent activity", "最近活动", "最近活動"),
            None,
            v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(body)
                .when(!self.audit.is_empty(), |this| {
                    this.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(muted)
                            .child(locale::text(
                                "Kept locally in vibex.db.",
                                "保存在本地 vibex.db 中。",
                                "儲存在本機 vibex.db 中。",
                            )),
                    )
                })
                .into_any_element(),
            is_dark,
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
        // The page decides its own two-column threshold from the column it is
        // actually drawn into, not from the window around the settings dialog.
        let page_width = crate::app::settings_page_width(f32::from(window.viewport_size().width));
        let stacked = page_width < CONNECT_TWO_COLUMN_MIN_WIDTH;

        v_flex()
            .id("operator-access-page")
            .w_full()
            .min_w_0()
            .gap_6()
            .px(px(SETTINGS_PAGE_PADDING_X))
            .py_8()
            .text_color(foreground)
            .child(self.render_page_header(cx))
            .when_some(self.last_issued.as_ref(), |this, banner| {
                this.child(self.render_secret_banner(banner, cx))
            })
            .child(self.render_connect_section(stacked, cx))
            .child(self.render_tokens_section(cx))
            .child(self.render_listener_section(cx))
            .child(self.render_audit_section(cx))
    }
}

/// One section of the page: a small heading, an optional one-line lead, and a
/// panel of content.
///
/// Sections carry the page's hierarchy, so their heading is the only place a
/// section is named; rows inside do not repeat it.
fn card(
    title: &'static str,
    description: Option<&'static str>,
    body: AnyElement,
    is_dark: bool,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(1.0))
                .child(div().text_sm().font_semibold().child(title))
                .when_some(description, |this, description| {
                    this.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(muted)
                            .child(description),
                    )
                }),
        )
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .rounded(px(10.0))
                .bg(theme::module_surface(is_dark))
                .p_4()
                .child(body),
        )
        .into_any_element()
}

/// An empty state that says what is missing and what produces it.
fn empty_block(title: &'static str, description: &'static str, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .py_4()
        .child(div().text_xs().font_medium().child(title))
        .child(
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .text_color(muted)
                .child(description),
        )
        .into_any_element()
}

/// A warning line with its own border, used where a token's policy contradicts
/// the permission it holds.
fn warning_block(message: &'static str, warning: Hsla, foreground: Hsla) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2()
        .px_3()
        .py_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(warning.opacity(0.4))
        .bg(warning.opacity(0.08))
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_semibold()
                .text_color(warning)
                .child("!"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .text_color(foreground)
                .child(message),
        )
        .into_any_element()
}

/// A destructive confirmation that stays inline with the object it affects,
/// instead of a modal that hides which token is being changed.
fn confirm_strip(
    id: &str,
    message: &'static str,
    confirm_label: &'static str,
    danger: Hsla,
    on_confirm: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let foreground = cx.theme().foreground;
    let cancel_id = format!("operator-confirm-cancel-{id}");
    let confirm_id = format!("operator-confirm-destructive-{id}");
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .rounded(px(6.0))
        .bg(danger.opacity(0.08))
        .border_1()
        .border_color(danger.opacity(0.35))
        .child(
            div()
                .flex_1()
                .min_w(px(200.0))
                .whitespace_normal()
                .text_xs()
                .text_color(foreground)
                .child(message),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_2()
                .child(
                    Button::new(SharedString::from(cancel_id))
                        .xsmall()
                        .ghost()
                        .label(locale::text("Cancel", "取消", "取消"))
                        .on_click(on_cancel),
                )
                .child(
                    Button::new(SharedString::from(confirm_id))
                        .xsmall()
                        .danger()
                        .label(confirm_label)
                        .on_click(on_confirm),
                ),
        )
        .into_any_element()
}

/// One sentence describing what the currently selected role can do.
///
/// The scope matrix lists every permission by name; this is the summary a
/// reader needs before choosing a role, so the form does not ask them to
/// reconstruct a role's meaning from 27 checkboxes.
fn role_summary(scopes: &BTreeSet<OperatorScope>, _cx: &App) -> String {
    match matched_preset(scopes) {
        Some(preset) => preset_description(preset).to_string(),
        None => locale::text(
            "Custom permissions — check the list below; high-risk ones are marked.",
            "自定义权限——请检查下方列表，高风险项已标注。",
            "自訂權限——請檢查下方清單，高風險項已標註。",
        )
        .to_string(),
    }
}

/// A token's expiry, shortened to a date: the exact minute is not what a reader
/// scanning the list needs.
fn short_expiry(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| ms.to_string())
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

fn field(label: &'static str, input: AnyElement, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(3.0))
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
