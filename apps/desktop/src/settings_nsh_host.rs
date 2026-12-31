//! Desktop host helpers for the NSH-powered Settings surface (`vibex-settings-ui`).
//!
//! Owns:
//! - GPUI theme / appearance / locale mapping into `SettingsThemePalette` and NSH CSS overrides.
//! - Theme palette card catalog projection from `crate::appearance_theme`.
//! - Async Tokio controllers for Operator Access and IM Channels (replacing the
//!   legacy GPUI Kit `operator_access.rs` and `im_channels.rs` modules).
//! - Archived tree snapshot projection.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use gpui::{App, Context, Hsla, Task, WeakEntity};
use gpui_component::{ActiveTheme as _, notification::NotificationType};
use vibex_backend::{BackendError, BackendFacade, MutationRequest};
use vibex_core::{
    AgentSession, DEFAULT_OPERATOR_HOST, DEFAULT_OPERATOR_PORT,
    DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE, ImBindingId, ImBindingStatus, ImBindingSummary,
    ImChannelConfig, ImChannelDraft, ImChannelId, ImChannelKind, ImChannelState, ImChannelSummary,
    ImPairingCodeInfo, ImPairingRequest, ImPluginChannelConfig, ImPrincipalId, ImPrincipalStatus,
    ImPrincipalSummary, ImSessionDefaults, ImTelegramConfig, OperatorApprovalDecision,
    OperatorApprovalPolicy, OperatorAuditListRequest, OperatorAuditOutcome, OperatorAuditRecord,
    OperatorConfig, OperatorIssueTokenRequest, OperatorIssuedToken, OperatorPreset,
    OperatorPrincipal, OperatorPrincipalId, OperatorPrincipalStatus, OperatorRotateTokenRequest,
    OperatorScope, OperatorStatusSnapshot, OperatorUpdatePrincipalRequest, VibexSessionId,
};
use vibex_desktop_model::{ArchivedSessionGroup, ArchivedSidebarFolder, SidebarOrganizationState};
use vibex_settings_ui::{
    ArchivedFolderItem, ArchivedGroupItem, ArchivedProjectOption, ArchivedSessionItem,
    ArchivedSessionPreviewSnapshot, ArchivedSnapshot, ImChannelRow, ImChannelsSnapshot,
    ImPairedIdentityRow, ImRecentSessionOption, ImReplyLanguage, ImSessionBindingRow,
    OperatorAccessSnapshot, OperatorApprovalDefault, OperatorAuditRow, OperatorIssuedSecretBanner,
    OperatorListenerState, OperatorPrincipalRow, PluginImChannelOption, SettingsLocale,
    SettingsThemePalette, SettingsUiAppearance, ThemePaletteCardSnapshot, ThemeRgba,
    ThemeSwatchColors, ThemeVariantSnapshot,
};
use vibex_ui::ThemeDefinition;

use crate::appearance_theme;
use crate::locale;
use crate::theme;

// ---------------------------------------------------------------------------
// Host trait for async Operator Access & IM Channels controllers
// ---------------------------------------------------------------------------

pub(crate) trait SettingsHostAccess: Sized + 'static {
    fn backend(&self, cx: &App) -> Option<BackendFacade>;

    fn notify_hint(
        &mut self,
        tone: NotificationType,
        message: String,
        copy_text: Option<String>,
        cx: &mut Context<Self>,
    );

    fn operator_access_mut(&mut self) -> &mut OperatorAccessController;

    fn im_channels_mut(&mut self) -> &mut ImChannelsController;
}

// ---------------------------------------------------------------------------
// Theme, Appearance & Locale Conversion
// ---------------------------------------------------------------------------

pub(crate) fn settings_locale_to_nsh_locale(
    locale: SettingsLocale,
) -> Option<nsh_core::platform::Locale> {
    locale.to_nsh_locale()
}

pub(crate) fn hsla_to_theme_rgba(color: Hsla) -> ThemeRgba {
    crate::nsh_host::hsla_to_theme_rgba(color)
}

pub(crate) fn build_settings_theme_palette<T>(cx: &Context<T>) -> SettingsThemePalette {
    let p = crate::nsh_host::build_nsh_theme_palette(cx);
    let is_dark = p.dark;
    let mode = if is_dark {
        vibex_ui::GpuiThemeMode::Dark
    } else {
        vibex_ui::GpuiThemeMode::Light
    };
    // Settings is presented inside a floating modal Dialog whose GPUI wrapper
    // is transparent so NSH draws the rounded modal shell. Resolve structural
    // modal surfaces from the authored opaque palette rather than the
    // wallpaper-faded theme colors so Settings stays crisp and solid even when
    // a personal or theme-pack wallpaper is active behind the workbench.
    let def = theme::active_theme(mode);
    let background = theme::semantic_color_for(&def, "background").alpha(1.0);
    let sidebar = theme::semantic_color_for(&def, "sidebar").alpha(1.0);
    let card = theme::semantic_color_for(&def, "card").alpha(1.0);
    let muted = theme::semantic_color_for(&def, "muted").alpha(1.0);
    let popover = theme::settings_popover_surface(is_dark);
    let foreground = theme::semantic_color_for(&def, "foreground");
    let composer_surface = theme::semantic_color_for(&def, "composer-surface").alpha(1.0);
    let module_surface = if is_dark {
        background.blend(card.opacity(0.35))
    } else {
        muted
    };
    let pill_track = background.blend(muted.opacity(0.60));
    let input_bg = if is_dark {
        crate::motion::mix(composer_surface, foreground, 0.055)
    } else {
        composer_surface
    };

    SettingsThemePalette {
        dark: p.dark,
        canvas_bg: hsla_to_theme_rgba(background),
        sidebar_bg: hsla_to_theme_rgba(sidebar),
        surface_card: hsla_to_theme_rgba(module_surface),
        surface_tile: hsla_to_theme_rgba(card),
        surface_elevated: hsla_to_theme_rgba(popover),
        surface_subtle: p.surface_subtle,
        surface_hover: p.surface_hover,
        surface_active: p.surface_active,
        pill_track: hsla_to_theme_rgba(pill_track),
        input_bg: hsla_to_theme_rgba(input_bg),
        fg: p.fg,
        fg_secondary: p.fg_secondary,
        fg_muted: p.fg_muted,
        primary: p.primary,
        primary_fg: p.primary_fg,
        info: p.info,
        success: p.success,
        warning: p.warning,
        danger: p.danger,
    }
}

pub(crate) fn resolve_settings_nsh_theme_override_parts<'a, T>(
    appearance: &'a SettingsUiAppearance,
    cx: &Context<T>,
) -> ([ThemeRgba; 20], Option<&'a str>, Option<&'a str>) {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let mode = if is_dark {
        vibex_ui::GpuiThemeMode::Dark
    } else {
        vibex_ui::GpuiThemeMode::Light
    };
    let def = theme::active_theme(mode);
    let background = theme::semantic_color_for(&def, "background").alpha(1.0);
    let card = theme::semantic_color_for(&def, "card").alpha(1.0);
    let muted = theme::semantic_color_for(&def, "muted").alpha(1.0);
    let secondary = theme::semantic_color_for(&def, "secondary").alpha(1.0);
    let popover = theme::settings_popover_surface(is_dark);
    let sidebar = theme::semantic_color_for(&def, "sidebar").alpha(1.0);
    let composer_surface = theme::semantic_color_for(&def, "composer-surface").alpha(1.0);
    let module_surface = if is_dark {
        background.blend(card.opacity(0.35))
    } else {
        muted
    };

    let colors = [
        hsla_to_theme_rgba(background),
        hsla_to_theme_rgba(t.foreground),
        hsla_to_theme_rgba(module_surface),
        hsla_to_theme_rgba(popover),
        hsla_to_theme_rgba(t.popover_foreground),
        hsla_to_theme_rgba(t.primary),
        hsla_to_theme_rgba(t.primary_foreground),
        hsla_to_theme_rgba(secondary),
        hsla_to_theme_rgba(t.secondary_foreground),
        hsla_to_theme_rgba(muted),
        hsla_to_theme_rgba(t.muted_foreground),
        hsla_to_theme_rgba(t.accent),
        hsla_to_theme_rgba(t.accent_foreground),
        hsla_to_theme_rgba(t.danger),
        hsla_to_theme_rgba(t.danger_foreground),
        ThemeRgba(0),
        hsla_to_theme_rgba(composer_surface),
        hsla_to_theme_rgba(t.ring),
        hsla_to_theme_rgba(sidebar),
        hsla_to_theme_rgba(t.sidebar_foreground),
    ];
    let font_sans = appearance
        .ui_font_family
        .as_deref()
        .filter(|ui_font| !ui_font.trim().is_empty());
    let font_mono = appearance
        .code_font_family
        .as_deref()
        .filter(|code_font| !code_font.trim().is_empty());
    (colors, font_sans, font_mono)
}

pub(crate) fn build_settings_nsh_theme_overrides_json_from_parts(
    colors: &[ThemeRgba; 20],
    font_sans: Option<&str>,
    font_mono: Option<&str>,
) -> String {
    let mut theme_map = serde_json::Map::new();
    theme_map.insert(
        "background".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[0])),
    );
    theme_map.insert(
        "foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[1])),
    );
    theme_map.insert(
        "card".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[2])),
    );
    theme_map.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[1])),
    );
    theme_map.insert(
        "popover".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[3])),
    );
    theme_map.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[4])),
    );
    theme_map.insert(
        "primary".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[5])),
    );
    theme_map.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[6])),
    );
    theme_map.insert(
        "secondary".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[7])),
    );
    theme_map.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[8])),
    );
    theme_map.insert(
        "muted".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[9])),
    );
    theme_map.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[10])),
    );
    theme_map.insert(
        "accent".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[11])),
    );
    theme_map.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[12])),
    );
    theme_map.insert(
        "destructive".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[13])),
    );
    theme_map.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[14])),
    );
    theme_map.insert(
        "border".to_string(),
        serde_json::Value::String("transparent".to_string()),
    );
    theme_map.insert(
        "input".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[16])),
    );
    theme_map.insert(
        "ring".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[17])),
    );
    theme_map.insert(
        "sidebar".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[18])),
    );
    theme_map.insert(
        "sidebar-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[19])),
    );
    if let Some(ui_font) = font_sans {
        theme_map.insert(
            "font-sans".to_string(),
            serde_json::Value::String(ui_font.to_string()),
        );
    }
    if let Some(code_font) = font_mono {
        theme_map.insert(
            "font-mono".to_string(),
            serde_json::Value::String(code_font.to_string()),
        );
    }
    serde_json::json!({
        "cssVars": {
            "theme": theme_map,
        }
    })
    .to_string()
}

#[allow(dead_code)]
pub(crate) fn build_settings_nsh_theme_overrides_json<T>(
    appearance: &SettingsUiAppearance,
    cx: &Context<T>,
) -> String {
    let (colors, font_sans, font_mono) = resolve_settings_nsh_theme_override_parts(appearance, cx);
    build_settings_nsh_theme_overrides_json_from_parts(&colors, font_sans, font_mono)
}

pub(crate) fn swatch_for_definition(def: &ThemeDefinition) -> ThemeSwatchColors {
    let tok = |name: &str| hsla_to_theme_rgba(theme::semantic_color_for(def, name));
    ThemeSwatchColors {
        background: tok("background"),
        sidebar: tok("sidebar"),
        sidebar_accent: tok("sidebar-primary"),
        card: tok("card"),
        primary: tok("primary"),
        muted_line: tok("muted-foreground"),
    }
}

pub(crate) fn build_theme_palette_cards() -> Arc<[ThemePaletteCardSnapshot]> {
    let cards: Vec<ThemePaletteCardSnapshot> = appearance_theme::theme_palette_catalog()
        .into_iter()
        .map(|card| ThemePaletteCardSnapshot {
            family_name: card.name,
            light: card.light.map(|def| ThemeVariantSnapshot {
                id: def.id.to_string(),
                name: def.name.to_string(),
                colors: swatch_for_definition(&def),
            }),
            dark: card.dark.map(|def| ThemeVariantSnapshot {
                id: def.id.to_string(),
                name: def.name.to_string(),
                colors: swatch_for_definition(&def),
            }),
        })
        .collect();
    Arc::from(cards)
}

// ---------------------------------------------------------------------------
// Operator Access Controller
// ---------------------------------------------------------------------------

struct OperatorReloadPayload {
    status: OperatorStatusSnapshot,
    principals: Vec<OperatorPrincipal>,
    audit: Vec<OperatorAuditRecord>,
}

#[derive(Default)]
pub(crate) struct OperatorAccessController {
    status: Option<OperatorStatusSnapshot>,
    principals: Vec<OperatorPrincipal>,
    audit: Vec<OperatorAuditRecord>,
    revealed_secrets: HashMap<OperatorPrincipalId, String>,
    revealing_principal: Option<OperatorPrincipalId>,
    issued_banner: Option<OperatorIssuedSecretBanner>,
    loading: bool,
    loaded: bool,
    saving_config: bool,
    issuing_token: bool,
    busy_principal_id: Option<String>,
    error: Option<String>,
    config_sync_seq: u64,
    token_form_close_seq: u64,
    task: Option<Task<()>>,
}

impl OperatorAccessController {
    pub(crate) fn reset_loaded(&mut self) {
        self.loaded = false;
        self.loading = false;
        self.revealed_secrets.clear();
        self.revealing_principal = None;
        self.issued_banner = None;
        self.error = None;
    }

    pub(crate) fn ensure_loaded<H: SettingsHostAccess>(host: &mut H, cx: &mut Context<H>) {
        if host.operator_access_mut().loaded || host.operator_access_mut().loading {
            return;
        }
        Self::reload(host, cx);
    }

    pub(crate) fn reload<H: SettingsHostAccess>(host: &mut H, cx: &mut Context<H>) {
        if host.operator_access_mut().loading {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            let ctrl = host.operator_access_mut();
            ctrl.loading = false;
            ctrl.loaded = true;
            ctrl.error = Some(
                locale::text(
                    "The runtime has no active backend.",
                    "当前运行时没有活动后端。",
                    "目前執行階段沒有作用中的後端。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        {
            let ctrl = host.operator_access_mut();
            ctrl.loading = true;
            ctrl.error = None;
        }
        cx.notify();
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
            Ok::<OperatorReloadPayload, String>(OperatorReloadPayload {
                status,
                principals,
                audit,
            })
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                let ctrl = host.operator_access_mut();
                ctrl.loading = false;
                ctrl.loaded = true;
                match outcome {
                    Ok(payload) => {
                        let active_ids: BTreeSet<OperatorPrincipalId> = payload
                            .principals
                            .iter()
                            .filter(|p| p.status == OperatorPrincipalStatus::Active)
                            .map(|p| p.principal_id.clone())
                            .collect();
                        ctrl.revealed_secrets
                            .retain(|pid, _| active_ids.contains(pid));
                        ctrl.status = Some(payload.status);
                        ctrl.principals = payload.principals;
                        ctrl.audit = payload.audit;
                        ctrl.error = None;
                        ctrl.config_sync_seq = ctrl.config_sync_seq.wrapping_add(1);
                    }
                    Err(err) => {
                        ctrl.error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn save_config<H: SettingsHostAccess>(
        host: &mut H,
        enabled: bool,
        bind_address: String,
        port: u16,
        public_mode: bool,
        allowed_hosts_csv: String,
        allowed_origins_csv: String,
        default_rate_limit_per_minute: u32,
        cx: &mut Context<H>,
    ) {
        if host.operator_access_mut().saving_config {
            return;
        }
        let listen_host = bind_address.trim().to_string();
        if listen_host.is_empty() {
            let msg = locale::text(
                "Listen host must not be empty.",
                "监听主机不能为空。",
                "監聽主機不能為空。",
            )
            .to_string();
            host.operator_access_mut().error = Some(msg.clone());
            host.notify_hint(NotificationType::Error, msg, None, cx);
            cx.notify();
            return;
        }
        let base = host
            .operator_access_mut()
            .status
            .as_ref()
            .map(|s| s.config.clone())
            .unwrap_or_default();
        let next = OperatorConfig {
            enabled,
            listen_host,
            listen_port: port,
            public_mode,
            allowed_hosts: parse_csv(&allowed_hosts_csv),
            allowed_origins: parse_csv(&allowed_origins_csv),
            rate_limit_per_minute: default_rate_limit_per_minute.max(1),
            ..base
        };
        if let Err(err) = next.validate() {
            let msg = format!("{}: {}", err.code, err.message);
            host.operator_access_mut().error = Some(msg.clone());
            host.notify_hint(NotificationType::Error, msg, None, cx);
            cx.notify();
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.operator_access_mut().saving_config = true;
        host.operator_access_mut().error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .update_operator_config(MutationRequest::new(next))
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().saving_config = false;
                match outcome {
                    Ok(status) => {
                        let ctrl = host.operator_access_mut();
                        ctrl.status = Some(status);
                        ctrl.error = None;
                        ctrl.config_sync_seq = ctrl.config_sync_seq.wrapping_add(1);
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text(
                                "External control configuration saved and applied.",
                                "外部控制配置已保存并立即生效。",
                                "外部控制設定已儲存並立即生效。",
                            )
                            .to_string(),
                            None,
                            cx,
                        );
                    }
                    Err(err) => {
                        host.operator_access_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn issue_token<H: SettingsHostAccess>(
        host: &mut H,
        name: String,
        scopes: Vec<String>,
        ttl_days: u32,
        default_approval_policy: Option<OperatorApprovalDefault>,
        allowed_workspaces_csv: String,
        allowed_agents_csv: String,
        rate_limit_per_minute: Option<u32>,
        cx: &mut Context<H>,
    ) {
        if host.operator_access_mut().issuing_token {
            return;
        }
        let display_name = name.trim().to_string();
        if display_name.is_empty() {
            let msg = locale::text(
                "Enter a display name for the access token.",
                "请为访问令牌输入显示名称。",
                "請為存取權杖輸入顯示名稱。",
            )
            .to_string();
            host.operator_access_mut().error = Some(msg.clone());
            host.notify_hint(NotificationType::Error, msg, None, cx);
            cx.notify();
            return;
        }
        let parsed_scopes: BTreeSet<OperatorScope> = scopes
            .iter()
            .filter_map(|s| OperatorScope::parse(s))
            .collect();
        if parsed_scopes.is_empty() {
            let msg = locale::text(
                "Select at least one permission scope.",
                "请至少勾选一项权限。",
                "請至少勾選一項權限。",
            )
            .to_string();
            host.operator_access_mut().error = Some(msg.clone());
            host.notify_hint(NotificationType::Error, msg, None, cx);
            cx.notify();
            return;
        }
        let ttl_days = ttl_days.max(1);
        let decision = default_approval_policy
            .map(approval_default_to_core)
            .unwrap_or(OperatorApprovalDecision::Escalate);
        let approval_policy = Some(OperatorApprovalPolicy {
            rules: Vec::new(),
            default_decision: decision,
            elicitation_decision: decision,
        });
        let selected_preset = matched_preset(&parsed_scopes);
        let custom_scopes = if selected_preset.is_some() {
            None
        } else {
            Some(parsed_scopes.iter().copied().collect())
        };
        let request = OperatorIssueTokenRequest {
            display_name,
            preset: selected_preset.unwrap_or(OperatorPreset::Operator),
            extra_scopes: Vec::new(),
            custom_scopes,
            ttl_days,
            workspace_allowlist: parse_csv(&allowed_workspaces_csv),
            agent_allowlist: parse_csv(&allowed_agents_csv),
            approval_policy,
            rate_limit_per_minute: rate_limit_per_minute.filter(|v| *v > 0),
            webhook_url: None,
            webhook_secret: None,
        };
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.operator_access_mut().issuing_token = true;
        host.operator_access_mut().error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .issue_operator_token(MutationRequest::new(request))
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().issuing_token = false;
                match outcome {
                    Ok(issued) => Self::handle_issued_secret(host, issued, false, cx),
                    Err(err) => {
                        host.operator_access_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_principal<H: SettingsHostAccess>(
        host: &mut H,
        principal_id: String,
        name: String,
        scopes: Vec<String>,
        default_approval_policy: Option<OperatorApprovalDefault>,
        allowed_workspaces_csv: String,
        allowed_agents_csv: String,
        rate_limit_per_minute: Option<u32>,
        cx: &mut Context<H>,
    ) {
        if host.operator_access_mut().busy_principal_id.is_some() {
            return;
        }
        let display_name = name.trim().to_string();
        if display_name.is_empty() {
            let msg = locale::text(
                "Display name must not be empty.",
                "显示名称不能为空。",
                "顯示名稱不能為空。",
            )
            .to_string();
            host.notify_hint(NotificationType::Error, msg, None, cx);
            return;
        }
        let parsed_scopes: Vec<OperatorScope> = scopes
            .iter()
            .filter_map(|s| OperatorScope::parse(s))
            .collect();
        if parsed_scopes.is_empty() {
            let msg = locale::text(
                "Select at least one permission scope.",
                "请至少保留一项权限。",
                "請至少保留一項權限。",
            )
            .to_string();
            host.notify_hint(NotificationType::Error, msg, None, cx);
            return;
        }
        let Ok(pid) = OperatorPrincipalId::parse(principal_id.clone()) else {
            return;
        };
        let existing_rules = host
            .operator_access_mut()
            .principals
            .iter()
            .find(|p| p.principal_id == pid)
            .and_then(|p| p.approval_policy.as_ref())
            .map(|p| p.rules.clone())
            .unwrap_or_default();
        let decision = default_approval_policy
            .map(approval_default_to_core)
            .unwrap_or(OperatorApprovalDecision::Escalate);
        let rate_limit = rate_limit_per_minute.filter(|v| *v > 0);
        let request = OperatorUpdatePrincipalRequest {
            principal_id: pid,
            display_name: Some(display_name),
            scopes: Some(parsed_scopes),
            workspace_allowlist: Some(parse_csv(&allowed_workspaces_csv)),
            agent_allowlist: Some(parse_csv(&allowed_agents_csv)),
            approval_policy: Some(OperatorApprovalPolicy {
                rules: existing_rules,
                default_decision: decision,
                elicitation_decision: decision,
            }),
            clear_approval_policy: false,
            rate_limit_per_minute: rate_limit,
            clear_rate_limit: rate_limit.is_none(),
            webhook_url: None,
            clear_webhook: false,
            webhook_secret: None,
        };
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.operator_access_mut().busy_principal_id = Some(principal_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .update_operator_principal(MutationRequest::new(request))
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().busy_principal_id = None;
                match outcome {
                    Ok(updated) => {
                        {
                            let ctrl = host.operator_access_mut();
                            ctrl.token_form_close_seq = ctrl.token_form_close_seq.wrapping_add(1);
                            ctrl.loaded = false;
                            ctrl.loading = false;
                        }
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text_filled(
                                "Updated permissions for {name}",
                                "已更新 {name} 的权限配置",
                                "已更新 {name} 的權限設定",
                                &[("name", updated.display_name)],
                            ),
                            None,
                            cx,
                        );
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.operator_access_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn reveal_secret<H: SettingsHostAccess>(
        host: &mut H,
        principal_id: String,
        cx: &mut Context<H>,
    ) {
        let Ok(pid) = OperatorPrincipalId::parse(principal_id) else {
            return;
        };
        if host
            .operator_access_mut()
            .revealed_secrets
            .contains_key(&pid)
        {
            return;
        }
        if host.operator_access_mut().revealing_principal.is_some() {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.operator_access_mut().revealing_principal = Some(pid.clone());
        cx.notify();
        let req_pid = pid.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .reveal_operator_token_secret(req_pid)
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().revealing_principal = None;
                match outcome {
                    Ok(token) => {
                        host.operator_access_mut()
                            .revealed_secrets
                            .insert(pid, token.secret);
                    }
                    Err(err) => {
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn copy_secret<H: SettingsHostAccess>(
        host: &mut H,
        principal_id: String,
        cx: &mut Context<H>,
    ) {
        let Ok(pid) = OperatorPrincipalId::parse(principal_id) else {
            return;
        };
        if let Some(secret) = host
            .operator_access_mut()
            .revealed_secrets
            .get(&pid)
            .cloned()
        {
            host.notify_hint(
                NotificationType::Success,
                locale::text(
                    "Access token copied to clipboard.",
                    "已复制访问令牌到剪贴板。",
                    "已複製存取權杖至剪貼簿。",
                )
                .to_string(),
                Some(secret),
                cx,
            );
            cx.notify();
            return;
        }
        if host.operator_access_mut().revealing_principal.is_some() {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.operator_access_mut().revealing_principal = Some(pid.clone());
        cx.notify();
        let req_pid = pid.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .reveal_operator_token_secret(req_pid)
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().revealing_principal = None;
                match outcome {
                    Ok(token) => {
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text(
                                "Access token copied to clipboard.",
                                "已复制访问令牌到剪贴板。",
                                "已複製存取權杖至剪貼簿。",
                            )
                            .to_string(),
                            Some(token.secret),
                            cx,
                        );
                    }
                    Err(err) => {
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn hide_secret(&mut self, principal_id: &str) {
        let Ok(pid) = OperatorPrincipalId::parse(principal_id) else {
            return;
        };
        self.revealed_secrets.remove(&pid);
    }

    pub(crate) fn rotate_token<H: SettingsHostAccess>(
        host: &mut H,
        principal_id: String,
        cx: &mut Context<H>,
    ) {
        if host.operator_access_mut().busy_principal_id.is_some() {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(pid) = OperatorPrincipalId::parse(principal_id.clone()) else {
            return;
        };
        host.operator_access_mut().busy_principal_id = Some(principal_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .rotate_operator_token(MutationRequest::new(OperatorRotateTokenRequest {
                    principal_id: pid,
                    overlap_seconds: 300,
                    extend_ttl_days: None,
                }))
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().busy_principal_id = None;
                match outcome {
                    Ok(issued) => Self::handle_issued_secret(host, issued, true, cx),
                    Err(err) => {
                        host.operator_access_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn revoke_principal<H: SettingsHostAccess>(
        host: &mut H,
        principal_id: String,
        cx: &mut Context<H>,
    ) {
        if host.operator_access_mut().busy_principal_id.is_some() {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(pid) = OperatorPrincipalId::parse(principal_id.clone()) else {
            return;
        };
        host.operator_access_mut().busy_principal_id = Some(principal_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .revoke_operator_principal(MutationRequest::new(pid))
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().busy_principal_id = None;
                match outcome {
                    Ok(principal) => {
                        host.operator_access_mut()
                            .revealed_secrets
                            .remove(&principal.principal_id);
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text_filled(
                                "Revoked principal {name}",
                                "已撤销主体 {name}",
                                "已撤銷主體 {name}",
                                &[("name", principal.display_name)],
                            ),
                            None,
                            cx,
                        );
                        host.operator_access_mut().loaded = false;
                        host.operator_access_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.operator_access_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn delete_principal<H: SettingsHostAccess>(
        host: &mut H,
        principal_id: String,
        cx: &mut Context<H>,
    ) {
        if host.operator_access_mut().busy_principal_id.is_some() {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(pid) = OperatorPrincipalId::parse(principal_id.clone()) else {
            return;
        };
        host.operator_access_mut().busy_principal_id = Some(principal_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .delete_operator_principal(MutationRequest::new(pid))
                .await
                .map_err(backend_error)
        });
        host.operator_access_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.operator_access_mut().busy_principal_id = None;
                match outcome {
                    Ok(_) => {
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text(
                                "Deleted access token.",
                                "已删除访问令牌。",
                                "已刪除存取權杖。",
                            )
                            .to_string(),
                            None,
                            cx,
                        );
                        host.operator_access_mut().loaded = false;
                        host.operator_access_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.operator_access_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn dismiss_issued_banner(&mut self) {
        self.issued_banner = None;
    }

    fn handle_issued_secret<H: SettingsHostAccess>(
        host: &mut H,
        issued: OperatorIssuedToken,
        rotated: bool,
        cx: &mut Context<H>,
    ) {
        let message = if rotated {
            locale::text(
                "Token rotated (previous token stays valid for 5 minutes).",
                "令牌已轮换（旧令牌将在 5 分钟宽限期内继续有效）。",
                "權杖已輪換（舊權杖將在 5 分鐘寬限期內繼續有效）。",
            )
        } else {
            locale::text(
                "Access token issued.",
                "访问令牌已签发。",
                "存取權杖已簽發。",
            )
        };
        host.notify_hint(
            NotificationType::Success,
            message.to_string(),
            Some(issued.secret.clone()),
            cx,
        );
        let endpoint = {
            let ctrl = host.operator_access_mut();
            let ep = ctrl
                .status
                .as_ref()
                .and_then(|s| s.endpoint.clone())
                .unwrap_or_else(|| {
                    let cfg = ctrl
                        .status
                        .as_ref()
                        .map(|s| &s.config)
                        .cloned()
                        .unwrap_or_default();
                    format!("http://{}:{}", cfg.listen_host, cfg.listen_port)
                });
            format!("{}/mcp", ep.trim_end_matches('/'))
        };
        {
            let ctrl = host.operator_access_mut();
            ctrl.revealed_secrets
                .insert(issued.principal.principal_id.clone(), issued.secret.clone());
            ctrl.issued_banner = Some(OperatorIssuedSecretBanner {
                principal_name: issued.principal.display_name.clone(),
                secret: issued.secret,
                mcp_endpoint: endpoint,
                is_rotation: rotated,
            });
            if !rotated {
                ctrl.token_form_close_seq = ctrl.token_form_close_seq.wrapping_add(1);
            }
            ctrl.loaded = false;
            ctrl.loading = false;
        }
        Self::reload(host, cx);
    }

    pub(crate) fn to_snapshot(&self, has_backend: bool) -> OperatorAccessSnapshot {
        let cfg = self
            .status
            .as_ref()
            .map(|s| &s.config)
            .cloned()
            .unwrap_or_default();
        let listener_state = match self.status.as_ref() {
            Some(s) if s.running => OperatorListenerState::Running,
            Some(s) if s.config.enabled && !s.running => OperatorListenerState::SavedNotRunning,
            Some(_) if self.error.is_some() => OperatorListenerState::Error,
            _ => OperatorListenerState::Stopped,
        };
        let endpoint_url = self
            .status
            .as_ref()
            .and_then(|s| s.endpoint.clone())
            .unwrap_or_else(|| {
                let host = if cfg.listen_host.trim().is_empty() {
                    DEFAULT_OPERATOR_HOST
                } else {
                    cfg.listen_host.trim()
                };
                let port = if cfg.listen_port == 0 {
                    DEFAULT_OPERATOR_PORT
                } else {
                    cfg.listen_port
                };
                format!("http://{host}:{port}")
            });

        let principal_names: HashMap<&str, &str> = self
            .principals
            .iter()
            .map(|p| (p.principal_id.as_str(), p.display_name.as_str()))
            .collect();

        let principals = self
            .principals
            .iter()
            .map(|p| {
                let revealed = self.revealed_secrets.get(&p.principal_id).cloned();
                let revealing = self.revealing_principal.as_ref() == Some(&p.principal_id);
                OperatorPrincipalRow {
                    id: p.principal_id.as_str().to_string(),
                    name: p.display_name.clone(),
                    scopes: p.scopes.iter().map(|s| s.as_str().to_string()).collect(),
                    token_prefix: p
                        .token_preview
                        .clone()
                        .unwrap_or_else(|| "vbx_op_••••".to_string()),
                    created_at_ms: p.created_at_ms,
                    expires_at_ms: (p.expires_at_ms > 0).then_some(p.expires_at_ms),
                    last_used_at_ms: None,
                    revoked: p.status == OperatorPrincipalStatus::Revoked,
                    default_approval_policy: p
                        .approval_policy
                        .as_ref()
                        .map(|pol| approval_core_to_default(pol.default_decision)),
                    allowed_workspaces: p.workspace_allowlist.clone(),
                    allowed_agents: p.agent_allowlist.clone(),
                    rate_limit_per_minute: p.rate_limit_per_minute,
                    revealed_secret: revealed,
                    revealing,
                }
            })
            .collect();

        let audit = self
            .audit
            .iter()
            .map(|rec| {
                let principal_name = rec
                    .principal_id
                    .as_ref()
                    .and_then(|pid| principal_names.get(pid.as_str()).copied())
                    .or_else(|| rec.principal_id.as_ref().map(|pid| pid.as_str()))
                    .unwrap_or("system")
                    .to_string();
                let outcome = match rec.outcome {
                    OperatorAuditOutcome::Ok => "ok".to_string(),
                    OperatorAuditOutcome::Denied => "denied".to_string(),
                    OperatorAuditOutcome::Error => "error".to_string(),
                };
                OperatorAuditRow {
                    timestamp_ms: rec.created_at_ms,
                    principal_name,
                    action: rec.tool_name.clone(),
                    outcome,
                    detail: rec.error_code.clone(),
                    duration_ms: rec.duration_ms,
                }
            })
            .collect();

        OperatorAccessSnapshot {
            has_backend,
            loading: self.loading,
            saving_config: self.saving_config,
            busy_principal_id: self.busy_principal_id.clone(),
            issuing_token: self.issuing_token,
            error: self.error.clone(),
            listener_state,
            listener_error: None,
            endpoint_url,
            enabled: cfg.enabled,
            bind_address: cfg.listen_host,
            port: cfg.listen_port,
            public_mode: cfg.public_mode,
            allowed_hosts_csv: cfg.allowed_hosts.join(", "),
            allowed_origins_csv: cfg.allowed_origins.join(", "),
            default_rate_limit_per_minute: if cfg.rate_limit_per_minute == 0 {
                DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE
            } else {
                cfg.rate_limit_per_minute
            },
            principals,
            audit,
            issued_banner: self.issued_banner.clone(),
            config_sync_seq: self.config_sync_seq,
            token_form_close_seq: self.token_form_close_seq,
        }
    }
}

fn approval_default_to_core(d: OperatorApprovalDefault) -> OperatorApprovalDecision {
    match d {
        OperatorApprovalDefault::Allow => OperatorApprovalDecision::Allow,
        OperatorApprovalDefault::Ask => OperatorApprovalDecision::Escalate,
        OperatorApprovalDefault::Deny => OperatorApprovalDecision::Deny,
    }
}

fn approval_core_to_default(d: OperatorApprovalDecision) -> OperatorApprovalDefault {
    match d {
        OperatorApprovalDecision::Allow => OperatorApprovalDefault::Allow,
        OperatorApprovalDecision::Escalate => OperatorApprovalDefault::Ask,
        OperatorApprovalDecision::Deny => OperatorApprovalDefault::Deny,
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

fn parse_csv(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

// ---------------------------------------------------------------------------
// IM Channels Controller
// ---------------------------------------------------------------------------

struct ImChannelsReloadPayload {
    channels: Vec<ImChannelSummary>,
    principals: HashMap<ImChannelId, Vec<ImPrincipalSummary>>,
    bindings: HashMap<ImChannelId, Vec<ImBindingSummary>>,
    sessions: Vec<AgentSession>,
    available_plugin_channels: Vec<PluginImChannelOption>,
}

#[derive(Default)]
pub(crate) struct ImChannelsController {
    channels: Vec<ImChannelSummary>,
    principals_by_channel: HashMap<ImChannelId, Vec<ImPrincipalSummary>>,
    bindings_by_channel: HashMap<ImChannelId, Vec<ImBindingSummary>>,
    recent_sessions: Vec<AgentSession>,
    available_plugin_channels: Vec<PluginImChannelOption>,
    pairings: HashMap<ImChannelId, ImPairingCodeInfo>,
    test_results: HashMap<ImChannelId, (bool, String)>,
    loading: bool,
    loaded: bool,
    unavailable: bool,
    creating: bool,
    busy_channel_id: Option<String>,
    error: Option<String>,
    create_close_seq: u64,
    last_created_channel_id: Option<String>,
    task: Option<Task<()>>,
}

impl ImChannelsController {
    pub(crate) fn reset_loaded(&mut self) {
        self.loaded = false;
        self.loading = false;
        self.unavailable = false;
        self.pairings.clear();
        self.test_results.clear();
        self.error = None;
    }

    pub(crate) fn ensure_loaded<H: SettingsHostAccess>(host: &mut H, cx: &mut Context<H>) {
        if host.im_channels_mut().loaded || host.im_channels_mut().loading {
            return;
        }
        Self::reload(host, cx);
    }

    pub(crate) fn reload<H: SettingsHostAccess>(host: &mut H, cx: &mut Context<H>) {
        if host.im_channels_mut().loading {
            return;
        }
        let Some(backend) = host.backend(cx) else {
            let ctrl = host.im_channels_mut();
            ctrl.loading = false;
            ctrl.loaded = true;
            ctrl.error = Some(
                locale::text(
                    "The runtime has no active backend.",
                    "当前运行时没有活动后端。",
                    "目前執行階段沒有作用中的後端。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        {
            let ctrl = host.im_channels_mut();
            ctrl.loading = true;
            ctrl.unavailable = false;
            ctrl.error = None;
        }
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let channels = match backend.management().list_im_channels().await {
                Ok(channels) => channels,
                Err(err)
                    if err.kind == vibex_backend::BackendErrorKind::Unsupported
                        || err.code == "im_channels_unavailable" =>
                {
                    return Err((true, backend_error(err)));
                }
                Err(err) => return Err((false, backend_error(err))),
            };
            let sessions = backend
                .agent()
                .list_sessions(false)
                .await
                .unwrap_or_default();
            let mut principals = HashMap::new();
            let mut bindings = HashMap::new();
            for ch in &channels {
                if let Ok(list) = backend
                    .management()
                    .list_im_principals(ch.channel_id.clone())
                    .await
                {
                    principals.insert(ch.channel_id.clone(), list);
                }
                if let Ok(list) = backend
                    .management()
                    .list_im_bindings(ch.channel_id.clone())
                    .await
                {
                    bindings.insert(ch.channel_id.clone(), list);
                }
            }
            let available_plugin_channels = backend
                .plugin()
                .list_installed_plugins()
                .await
                .map(|resp| {
                    let mut opts = Vec::new();
                    for plugin in resp.plugins {
                        if plugin.lifecycle_state != vibex_core::PluginLifecycleState::Enabled {
                            continue;
                        }
                        for ch in plugin.manifest.contributes.im_channels {
                            opts.push(PluginImChannelOption {
                                plugin_id: plugin.plugin_id.as_str().to_string(),
                                plugin_name: plugin.display_name.clone(),
                                channel_id: ch.id,
                                display_name: ch.display_name,
                            });
                        }
                    }
                    opts
                })
                .unwrap_or_default();
            Ok::<ImChannelsReloadPayload, (bool, String)>(ImChannelsReloadPayload {
                channels,
                principals,
                bindings,
                sessions,
                available_plugin_channels,
            })
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err((false, err.to_string())),
            };
            let _ = weak.update(cx, |host, cx| {
                let ctrl = host.im_channels_mut();
                ctrl.loading = false;
                ctrl.loaded = true;
                match outcome {
                    Ok(payload) => {
                        ctrl.unavailable = false;
                        ctrl.channels = payload.channels;
                        ctrl.principals_by_channel = payload.principals;
                        ctrl.bindings_by_channel = payload.bindings;
                        ctrl.recent_sessions = payload.sessions;
                        ctrl.available_plugin_channels = payload.available_plugin_channels;
                        ctrl.error = None;
                    }
                    Err((true, _)) => {
                        ctrl.unavailable = true;
                        ctrl.channels.clear();
                        ctrl.principals_by_channel.clear();
                        ctrl.bindings_by_channel.clear();
                        ctrl.error = None;
                    }
                    Err((false, err)) => {
                        ctrl.unavailable = false;
                        ctrl.error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn create_telegram<H: SettingsHostAccess>(
        host: &mut H,
        name: String,
        bot_token: String,
        chat_id: String,
        topic_mode: bool,
        cx: &mut Context<H>,
    ) {
        if host.im_channels_mut().creating {
            return;
        }
        if name.trim().is_empty() || bot_token.trim().is_empty() || chat_id.trim().is_empty() {
            let msg = locale::text(
                "A name, a bot token, and a chat id are required.",
                "需要填写名称、Bot token 和聊天 ID。",
                "需要填寫名稱、Bot token 和聊天 ID。",
            )
            .to_string();
            host.im_channels_mut().error = Some(msg.clone());
            host.notify_hint(NotificationType::Error, msg, None, cx);
            cx.notify();
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.im_channels_mut().creating = true;
        host.im_channels_mut().error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let draft = ImChannelDraft {
                display_name: name.trim().to_string(),
                config: ImChannelConfig::Telegram(ImTelegramConfig {
                    chat_id: chat_id.trim().to_string(),
                    topic_mode,
                    require_mention_in_groups: true,
                }),
                default_session: None,
                event_filter: Vec::new(),
                locale: None,
            };
            let channel = backend
                .management()
                .create_im_channel(MutationRequest::new(draft))
                .await
                .map_err(backend_error)?;
            let channel_id = channel.channel_id.clone();
            backend
                .management()
                .set_im_channel_bot_token(MutationRequest::new(
                    vibex_backend::ImChannelSecretUpdateRequest {
                        channel_id: channel_id.clone(),
                        bot_token: bot_token.trim().to_string(),
                    },
                ))
                .await
                .map_err(backend_error)?;
            backend
                .management()
                .set_im_channel_enabled(MutationRequest::new(
                    vibex_backend::ImChannelEnabledRequest {
                        channel_id: channel_id.clone(),
                        enabled: true,
                    },
                ))
                .await
                .map_err(backend_error)?;
            Ok::<ImChannelId, String>(channel_id)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().creating = false;
                match outcome {
                    Ok(channel_id) => {
                        {
                            let ctrl = host.im_channels_mut();
                            ctrl.create_close_seq = ctrl.create_close_seq.wrapping_add(1);
                            ctrl.last_created_channel_id = Some(channel_id.as_str().to_string());
                            ctrl.loaded = false;
                            ctrl.loading = false;
                        }
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text(
                                "Telegram channel added. Generate a pairing code, then send /pair <code> in a direct message.",
                                "Telegram 频道已添加。生成配对码，然后在私聊中发送 /pair <配对码>。",
                                "Telegram 頻道已新增。產生配對碼，然後在私聊中傳送 /pair <配對碼>。",
                            )
                            .to_string(),
                            None,
                            cx,
                        );
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.im_channels_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn create_plugin<H: SettingsHostAccess>(
        host: &mut H,
        name: String,
        plugin_id: String,
        channel_id: String,
        chat_id: Option<String>,
        require_mention_in_groups: bool,
        cx: &mut Context<H>,
    ) {
        if host.im_channels_mut().creating {
            return;
        }
        if name.trim().is_empty() || plugin_id.trim().is_empty() || channel_id.trim().is_empty() {
            let msg = locale::text(
                "A channel name and plugin connector are required.",
                "需要填写渠道名称并选择插件连接器。",
                "需要填寫管道名稱並選擇外掛連接器。",
            )
            .to_string();
            host.im_channels_mut().error = Some(msg.clone());
            host.notify_hint(NotificationType::Error, msg, None, cx);
            cx.notify();
            return;
        }
        let Some(backend) = host.backend(cx) else {
            return;
        };
        host.im_channels_mut().creating = true;
        host.im_channels_mut().error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let draft = ImChannelDraft {
                display_name: name.trim().to_string(),
                config: ImChannelConfig::Plugin(ImPluginChannelConfig {
                    plugin_id: plugin_id.trim().to_string(),
                    channel_id: channel_id.trim().to_string(),
                    chat_id: chat_id
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                    require_mention_in_groups,
                    metadata: BTreeMap::new(),
                }),
                default_session: None,
                event_filter: Vec::new(),
                locale: None,
            };
            let channel = backend
                .management()
                .create_im_channel(MutationRequest::new(draft))
                .await
                .map_err(backend_error)?;
            let created_id = channel.channel_id.clone();
            backend
                .management()
                .set_im_channel_enabled(MutationRequest::new(
                    vibex_backend::ImChannelEnabledRequest {
                        channel_id: created_id.clone(),
                        enabled: true,
                    },
                ))
                .await
                .map_err(backend_error)?;
            Ok::<ImChannelId, String>(created_id)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().creating = false;
                match outcome {
                    Ok(created_id) => {
                        {
                            let ctrl = host.im_channels_mut();
                            ctrl.create_close_seq = ctrl.create_close_seq.wrapping_add(1);
                            ctrl.last_created_channel_id = Some(created_id.as_str().to_string());
                            ctrl.loaded = false;
                            ctrl.loading = false;
                        }
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text(
                                "Plugin IM channel added. Generate a pairing code, then send /pair <code> in your chat app.",
                                "插件消息渠道已添加。请生成配对码，然后在聊天软件中发送 /pair <配对码>。",
                                "外掛訊息管道已新增。請產生配對碼，然後在通訊軟體中傳送 /pair <配對碼>。",
                            )
                            .to_string(),
                            None,
                            cx,
                        );
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.im_channels_mut().error = Some(err.clone());
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_enabled<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        enabled: bool,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(cid) = ImChannelId::parse(channel_id.clone()) else {
            return;
        };
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .set_im_channel_enabled(MutationRequest::new(
                    vibex_backend::ImChannelEnabledRequest {
                        channel_id: cid,
                        enabled,
                    },
                ))
                .await
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(_) => {
                        host.im_channels_mut().loaded = false;
                        host.im_channels_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn test_channel<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(cid) = ImChannelId::parse(channel_id.clone()) else {
            return;
        };
        let cid_store = cid.clone();
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .test_im_channel(cid)
                .await
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(report) => {
                        let bot = report.bot_name.unwrap_or_else(|| "Telegram".to_string());
                        let message = match report.chat_title {
                            Some(title) => locale::text_filled(
                                "Connected to {bot} in {title}.",
                                "已连接到 {bot}（{title}）。",
                                "已連線到 {bot}（{title}）。",
                                &[("bot", bot), ("title", title)],
                            ),
                            None => locale::text_filled(
                                "Connected to {bot}.",
                                "已连接到 {bot}。",
                                "已連線到 {bot}。",
                                &[("bot", bot)],
                            ),
                        };
                        host.im_channels_mut()
                            .test_results
                            .insert(cid_store, (true, message.clone()));
                        host.notify_hint(NotificationType::Success, message, None, cx);
                    }
                    Err(err) => {
                        host.im_channels_mut()
                            .test_results
                            .insert(cid_store, (false, err.clone()));
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn delete_channel<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(cid) = ImChannelId::parse(channel_id.clone()) else {
            return;
        };
        let cid_drop = cid.clone();
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .delete_im_channel(MutationRequest::new(cid))
                .await
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(()) => {
                        host.im_channels_mut().pairings.remove(&cid_drop);
                        host.im_channels_mut().test_results.remove(&cid_drop);
                        host.im_channels_mut().loaded = false;
                        host.im_channels_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => {
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn generate_pairing_code<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(cid) = ImChannelId::parse(channel_id.clone()) else {
            return;
        };
        let cid_store = cid.clone();
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .create_im_pairing_code(MutationRequest::new(ImPairingRequest {
                    channel_id: cid,
                    ttl_ms: Some(600_000),
                    scope: vibex_core::ImPairingScope::Direct,
                    target_chat_id: None,
                }))
                .await
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(pairing) => {
                        let code = pairing.code.clone();
                        host.im_channels_mut().pairings.insert(cid_store, pairing);
                        host.notify_hint(
                            NotificationType::Success,
                            locale::text(
                                "Pairing code created. Send /pair <code> in a direct message within 10 minutes.",
                                "配对码已生成。请在 10 分钟内私聊发送 /pair <配对码>。",
                                "配對碼已產生。請在 10 分鐘內私聊傳送 /pair <配對碼>。",
                            )
                            .to_string(),
                            Some(code),
                            cx,
                        );
                    }
                    Err(err) => {
                        host.notify_hint(NotificationType::Error, err, None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn revoke_identity<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        identity_id: String,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(pid) = ImPrincipalId::parse(identity_id) else {
            return;
        };
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .revoke_im_principal(MutationRequest::new(pid))
                .await
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(()) => {
                        host.im_channels_mut().loaded = false;
                        host.im_channels_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => host.notify_hint(NotificationType::Error, err, None, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn unbind_session<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        binding_id: String,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(bid) = ImBindingId::parse(binding_id) else {
            return;
        };
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .revoke_im_binding(MutationRequest::new(bid))
                .await
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(()) => {
                        host.im_channels_mut().loaded = false;
                        host.im_channels_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => host.notify_hint(NotificationType::Error, err, None, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_default_session<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        session_id: Option<String>,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(cid) = ImChannelId::parse(channel_id.clone()) else {
            return;
        };
        let session = session_id.and_then(|sid| {
            host.im_channels_mut()
                .recent_sessions
                .iter()
                .find(|s| s.id.as_str() == sid)
                .cloned()
        });
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let default_session = if let Some(session) = session {
                let selection = backend
                    .agent()
                    .runtime_selection(session.id.clone())
                    .await
                    .map_err(backend_error)?;
                Some(ImSessionDefaults {
                    workspace_root: session.workspace_root.clone(),
                    workspace_mode: session.workspace_mode,
                    agent_id: selection.desired.agent_id.clone(),
                    auth_source: selection.desired.auth_source.clone(),
                    model: selection.desired.model.clone(),
                    reasoning_effort: selection.desired.reasoning_effort.clone(),
                    mode_id: selection.desired.mode_id.clone(),
                    config_values: selection.desired.config_values.clone(),
                })
            } else {
                None
            };
            backend
                .management()
                .set_im_channel_default_session(MutationRequest::new(
                    vibex_backend::ImChannelDefaultSessionUpdate {
                        channel_id: cid,
                        default_session,
                    },
                ))
                .await
                .map(|_| ())
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(()) => {
                        host.im_channels_mut().loaded = false;
                        host.im_channels_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => host.notify_hint(NotificationType::Error, err, None, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_reply_language<H: SettingsHostAccess>(
        host: &mut H,
        channel_id: String,
        language: ImReplyLanguage,
        cx: &mut Context<H>,
    ) {
        let Some(backend) = host.backend(cx) else {
            return;
        };
        let Ok(cid) = ImChannelId::parse(channel_id.clone()) else {
            return;
        };
        let locale_value = match language {
            ImReplyLanguage::Host => None,
            ImReplyLanguage::En => Some("en".to_string()),
            ImReplyLanguage::Zh => Some("zh-CN".to_string()),
        };
        host.im_channels_mut().busy_channel_id = Some(channel_id);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .set_im_channel_locale(MutationRequest::new(vibex_backend::ImChannelLocaleUpdate {
                    channel_id: cid,
                    locale: locale_value,
                }))
                .await
                .map(|_| ())
                .map_err(backend_error)
        });
        host.im_channels_mut().task = Some(cx.spawn(async move |weak: WeakEntity<H>, cx| {
            let outcome = match runner.await {
                Ok(res) => res,
                Err(err) => Err(err.to_string()),
            };
            let _ = weak.update(cx, |host, cx| {
                host.im_channels_mut().busy_channel_id = None;
                match outcome {
                    Ok(()) => {
                        host.im_channels_mut().loaded = false;
                        host.im_channels_mut().loading = false;
                        Self::reload(host, cx);
                    }
                    Err(err) => host.notify_hint(NotificationType::Error, err, None, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn to_snapshot(
        &self,
        has_backend: bool,
        project_names: &BTreeMap<String, String>,
    ) -> ImChannelsSnapshot {
        let session_titles: HashMap<&str, String> = self
            .recent_sessions
            .iter()
            .map(|s| {
                let title = if vibex_core::is_bot_home_root_path(&s.workspace_root, None) {
                    vibex_core::resolve_bot_session_display_title(&s.title, "", true)
                } else {
                    s.title.clone()
                };
                (s.id.as_str(), title)
            })
            .collect();

        let channels = self
            .channels
            .iter()
            .map(|ch| {
                let kind_label = match ch.kind {
                    ImChannelKind::Telegram => "Telegram".to_string(),
                    ImChannelKind::Lark => "Lark".to_string(),
                    ImChannelKind::Plugin => "Plugin".to_string(),
                };
                let connected = ch.status.state == ImChannelState::Connected;
                let status_detail = ch
                    .status
                    .last_error
                    .as_ref()
                    .map(|e| format!("{}: {}", e.code, e.message))
                    .or_else(|| match ch.status.state {
                        ImChannelState::Starting => {
                            Some(locale::text("Starting…", "启动中…", "啟動中…").to_string())
                        }
                        ImChannelState::Degraded => {
                            Some(locale::text("Degraded", "降级", "降級").to_string())
                        }
                        ImChannelState::Stopped => {
                            Some(locale::text("Stopped", "已停止", "已停止").to_string())
                        }
                        ImChannelState::Disabled | ImChannelState::Connected => None,
                    });
                let reply_language = match ch.locale.as_deref() {
                    Some("en") | Some("en-US") => ImReplyLanguage::En,
                    Some("zh") | Some("zh-CN") | Some("zh-TW") => ImReplyLanguage::Zh,
                    _ => ImReplyLanguage::Host,
                };
                let default_session_id = ch.default_session.as_ref().and_then(|d| {
                    self.recent_sessions
                        .iter()
                        .find(|s| s.workspace_root == d.workspace_root && s.agent_id == d.agent_id)
                        .map(|s| s.id.as_str().to_string())
                });
                let default_session_title = ch.default_session.as_ref().map(|d| {
                    let leaf = std::path::Path::new(&d.workspace_root)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(d.workspace_root.as_str());
                    format!("{} · {leaf}", d.agent_id.as_str())
                });
                let pairing = self.pairings.get(&ch.channel_id);
                let paired_identities = self
                    .principals_by_channel
                    .get(&ch.channel_id)
                    .map(|list| {
                        list.iter()
                            .filter(|p| p.status != ImPrincipalStatus::Revoked)
                            .map(|p| ImPairedIdentityRow {
                                id: p.principal_id.as_str().to_string(),
                                display_name: p.display_name.clone(),
                                handle: (!p.external_user_id.is_empty())
                                    .then(|| p.external_user_id.clone()),
                                paired_at_ms: p.paired_at_ms.unwrap_or(0),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let bindings = self
                    .bindings_by_channel
                    .get(&ch.channel_id)
                    .map(|list| {
                        list.iter()
                            .filter(|b| b.status == ImBindingStatus::Active)
                            .map(|b| {
                                let conversation_label = if b.thread_key.is_empty() {
                                    b.external_chat_id.clone()
                                } else {
                                    format!("{} / {}", b.external_chat_id, b.thread_key)
                                };
                                let session_title = b
                                    .title
                                    .as_deref()
                                    .map(|raw| {
                                        if b.target_bot_id.is_some() {
                                            vibex_core::resolve_bot_session_display_title(
                                                raw, "", true,
                                            )
                                        } else {
                                            raw.to_string()
                                        }
                                    })
                                    .or_else(|| {
                                        session_titles
                                            .get(b.session_id.as_str())
                                            .filter(|t| !t.trim().is_empty())
                                            .cloned()
                                    })
                                    .unwrap_or_else(|| b.session_id.as_str().to_string());
                                ImSessionBindingRow {
                                    binding_id: b.binding_id.as_str().to_string(),
                                    conversation_label,
                                    session_id: b.session_id.as_str().to_string(),
                                    session_title,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                ImChannelRow {
                    id: ch.channel_id.as_str().to_string(),
                    name: ch.display_name.clone(),
                    kind_label,
                    enabled: ch.enabled,
                    connected,
                    secret_configured: ch.configured,
                    status_detail,
                    bot_token_masked: if ch.configured {
                        "••••••••".to_string()
                    } else {
                        String::new()
                    },
                    chat_id: String::new(),
                    telegram_topic_mode: false,
                    reply_language,
                    has_default_session: ch.default_session.is_some(),
                    default_session_id,
                    default_session_title,
                    pairing_code: pairing.map(|p| p.code.clone()),
                    pairing_expires_at_ms: pairing.map(|p| p.expires_at_ms),
                    paired_identities,
                    bindings,
                    test_result: self.test_results.get(&ch.channel_id).cloned(),
                }
            })
            .collect();

        let recent_sessions = self
            .recent_sessions
            .iter()
            .take(12)
            .map(|s| {
                let display_title = session_titles
                    .get(s.id.as_str())
                    .cloned()
                    .unwrap_or_else(|| s.title.clone());
                ImRecentSessionOption {
                    session_id: s.id.as_str().to_string(),
                    title: if display_title.trim().is_empty() {
                        s.id.as_str().to_string()
                    } else {
                        display_title
                    },
                    project_name: project_names.get(s.project_id.as_str()).cloned(),
                }
            })
            .collect();

        ImChannelsSnapshot {
            has_backend,
            unavailable: self.unavailable,
            loading: self.loading,
            creating: self.creating,
            busy_channel_id: self.busy_channel_id.clone(),
            error: self.error.clone(),
            channels,
            recent_sessions,
            available_plugin_channels: self.available_plugin_channels.clone(),
            create_close_seq: self.create_close_seq,
            last_created_channel_id: self.last_created_channel_id.clone(),
        }
    }
}

fn backend_error(error: BackendError) -> String {
    error.to_string()
}

// ---------------------------------------------------------------------------
// Archived Tree Projection
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_archived_snapshot(
    loading: bool,
    loading_more: bool,
    error: Option<String>,
    pending_restore_ids: BTreeSet<String>,
    total_session_count: usize,
    has_more: bool,
    auto_archive_status_text: Option<String>,
    archived_sessions: &[AgentSession],
    org: &SidebarOrganizationState,
    project_names: &BTreeMap<String, String>,
    agent_brands: &BTreeMap<String, (String, String)>,
    relative_time: impl Fn(i64) -> String,
    preview: Option<ArchivedSessionPreviewSnapshot>,
) -> ArchivedSnapshot {
    let session_by_id: BTreeMap<&str, &AgentSession> = archived_sessions
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    let container_session_ids = org.archived_container_session_ids();

    let mut project_options = BTreeMap::<String, String>::new();
    for session in archived_sessions {
        let pid = session.project_id.as_str().to_string();
        let label = project_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| pid.clone());
        project_options.entry(pid).or_insert(label);
    }
    for folder in org.archived_folders.values() {
        if let Some(pid) = folder.folder.project_id.as_ref() {
            let label = project_names
                .get(pid)
                .cloned()
                .unwrap_or_else(|| pid.clone());
            project_options.entry(pid.clone()).or_insert(label);
        }
    }
    for group in org.archived_groups.values() {
        let pid = &group.group.project_id;
        let label = project_names
            .get(pid)
            .cloned()
            .unwrap_or_else(|| pid.clone());
        project_options.entry(pid.clone()).or_insert(label);
    }

    let make_session = |session: &AgentSession| -> ArchivedSessionItem {
        let pid = session.project_id.as_str().to_string();
        let project_name = project_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| session.workspace_root.clone());
        let archived_at_ms = session.archived_at_ms.unwrap_or(session.updated_at_ms);
        let active_at_ms = session.last_message_at_ms.max(session.created_at_ms);
        let agent_id = session.agent_id.as_str().to_string();
        let (agent_label, agent_brand_identity) = agent_brands
            .get(&agent_id)
            .cloned()
            .unwrap_or_else(|| (agent_id.clone(), agent_id.clone()));
        let title = if vibex_core::is_bot_home_root_path(&session.workspace_root, None) {
            vibex_core::resolve_bot_session_display_title(&session.title, "", true)
        } else {
            session.title.clone()
        };
        ArchivedSessionItem {
            id: session.id.as_str().to_string(),
            title,
            workspace_root: session.workspace_root.clone(),
            agent_id,
            agent_label,
            agent_brand_identity,
            is_terminal: session.is_terminal(),
            project_id: Some(pid),
            project_name,
            archived_at_label: relative_time(archived_at_ms),
            active_at_label: relative_time(active_at_ms),
            archived_at_ms,
            active_at_ms,
            created_at_ms: session.created_at_ms,
        }
    };

    let make_group = |group_id: &str, record: &ArchivedSessionGroup| -> ArchivedGroupItem {
        let pid = record.group.project_id.clone();
        let project_name = project_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| pid.clone());
        let sessions: Vec<ArchivedSessionItem> = record
            .group
            .member_session_ids
            .iter()
            .filter_map(|sid| session_by_id.get(sid.as_str()).copied())
            .map(&make_session)
            .collect();
        let active_at_ms = sessions
            .iter()
            .map(|s| s.active_at_ms)
            .max()
            .unwrap_or(record.archived_at_ms);
        let created_at_ms = sessions
            .iter()
            .map(|s| s.created_at_ms)
            .max()
            .unwrap_or(record.archived_at_ms);
        ArchivedGroupItem {
            id: group_id.to_string(),
            name: record.group.name.clone(),
            project_id: Some(pid),
            project_name,
            archived_at_label: relative_time(record.archived_at_ms),
            archived_at_ms: record.archived_at_ms,
            active_at_ms,
            created_at_ms,
            sessions,
        }
    };

    #[allow(clippy::too_many_arguments)]
    fn build_folder(
        folder_id: &str,
        org: &SidebarOrganizationState,
        session_by_id: &BTreeMap<&str, &AgentSession>,
        project_names: &BTreeMap<String, String>,
        make_session: &dyn Fn(&AgentSession) -> ArchivedSessionItem,
        make_group: &dyn Fn(&str, &ArchivedSessionGroup) -> ArchivedGroupItem,
        relative_time: &dyn Fn(i64) -> String,
        visited: &mut BTreeSet<String>,
    ) -> Option<ArchivedFolderItem> {
        if !visited.insert(folder_id.to_string()) {
            return None;
        }
        let record: &ArchivedSidebarFolder = org.archived_folders.get(folder_id)?;
        let pid = record.folder.project_id.clone();
        let project_name = pid
            .as_ref()
            .and_then(|id| project_names.get(id).cloned())
            .or_else(|| pid.clone())
            .unwrap_or_default();

        let folders: Vec<ArchivedFolderItem> = org
            .archived_child_folder_ids(folder_id)
            .into_iter()
            .filter_map(|cid| {
                build_folder(
                    &cid,
                    org,
                    session_by_id,
                    project_names,
                    make_session,
                    make_group,
                    relative_time,
                    visited,
                )
            })
            .collect();
        let groups: Vec<ArchivedGroupItem> = org
            .archived_child_group_ids(folder_id)
            .into_iter()
            .filter_map(|gid| {
                org.archived_groups
                    .get(&gid)
                    .map(|rec| make_group(&gid, rec))
            })
            .collect();
        let sessions: Vec<ArchivedSessionItem> = record
            .direct_session_ids
            .iter()
            .filter_map(|sid| session_by_id.get(sid.as_str()).copied())
            .map(make_session)
            .collect();

        let active_at_ms = folders
            .iter()
            .map(|f| f.active_at_ms)
            .chain(groups.iter().map(|g| g.active_at_ms))
            .chain(sessions.iter().map(|s| s.active_at_ms))
            .max()
            .unwrap_or(record.archived_at_ms);
        let created_at_ms = folders
            .iter()
            .map(|f| f.created_at_ms)
            .chain(groups.iter().map(|g| g.created_at_ms))
            .chain(sessions.iter().map(|s| s.created_at_ms))
            .max()
            .unwrap_or(record.archived_at_ms);

        Some(ArchivedFolderItem {
            id: folder_id.to_string(),
            name: record.folder.name.clone(),
            project_id: pid,
            project_name,
            archived_at_label: relative_time(record.archived_at_ms),
            archived_at_ms: record.archived_at_ms,
            active_at_ms,
            created_at_ms,
            folders,
            groups,
            sessions,
        })
    }

    let mut visited = BTreeSet::new();
    let folders: Vec<ArchivedFolderItem> = org
        .archived_root_folder_ids()
        .into_iter()
        .filter_map(|fid| {
            build_folder(
                &fid,
                org,
                &session_by_id,
                project_names,
                &make_session,
                &make_group,
                &relative_time,
                &mut visited,
            )
        })
        .collect();
    let groups: Vec<ArchivedGroupItem> = org
        .archived_root_group_ids()
        .into_iter()
        .filter_map(|gid| {
            org.archived_groups
                .get(&gid)
                .map(|rec| make_group(&gid, rec))
        })
        .collect();
    let sessions: Vec<ArchivedSessionItem> = archived_sessions
        .iter()
        .filter(|s| !container_session_ids.contains(s.id.as_str()))
        .map(&make_session)
        .collect();

    let projects = project_options
        .into_iter()
        .map(|(id, name)| ArchivedProjectOption { id, name })
        .collect();

    let total_container_count = org.archived_folders.len() + org.archived_groups.len();

    ArchivedSnapshot {
        loading,
        loading_more,
        error,
        pending_restore_ids,
        total_session_count,
        total_container_count,
        has_more,
        auto_archive_status_text,
        projects,
        folders,
        groups,
        sessions,
        preview,
    }
}

/// Convert `VibexSessionId` from `String` for archived commands.
pub(crate) fn archived_session_id(raw: String) -> Option<VibexSessionId> {
    VibexSessionId::parse(raw).ok()
}
