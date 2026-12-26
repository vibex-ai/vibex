//! Ephemeral local NSH presentation signals for the Settings UI.
//!
//! Keeping popovers, search inputs, inline editors, confirmation modals, and
//! tree expansion state inside local NSH signals avoids round-tripping
//! transient UI interactions through GPUI.

use std::collections::BTreeSet;

use nsh_core::prelude::*;

use crate::bridge::{
    ArchivedSelectionKey, ArchivedSortOrder, ArchivedTypeFilter, ConnectionTransport,
    OperatorApprovalDefault,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveSettingsModal {
    ConfirmClearSessionsAndAttachments,
    ConfirmClearTerminalData,
    ConfirmClearDiagnosticData,
    ConfirmImportRcData,
    ConfirmClearBrowserData,
    BrowserProfileImport,
    CustomShell,
    EditShortcut {
        action: String,
        label: String,
        default_binding: String,
    },
    ConnectionsAddSsh,
    ConnectionsBootstrapSsh,
    ConnectionsAddWsl,
    ConnectionsPairLink,
    ConnectionsConfirmRemove {
        id: String,
        name: String,
        transport: ConnectionTransport,
    },
    ConnectionsConfirmUninstall {
        profile_id: String,
        name: String,
        uses_adopted_home: bool,
    },
    ArchivedConfirmDeleteSession {
        id: String,
        title: String,
    },
    ArchivedConfirmDeleteFolder {
        id: String,
        name: String,
        session_count: usize,
    },
    ArchivedConfirmDeleteGroup {
        id: String,
        name: String,
        session_count: usize,
    },
    ArchivedConfirmDeleteSelected {
        count: usize,
    },
    ArchivedConfirmDeleteAll {
        session_count: usize,
        container_count: usize,
    },
    ImChannelConfirmDelete {
        channel_id: String,
        name: String,
    },
    PhoneRenameDevice {
        device_id: String,
    },
    PhoneConfirmRevokeDevice {
        device_id: String,
        name: String,
    },
    PhoneConfirmRestoreDevice {
        device_id: String,
        name: String,
    },
    PhoneConfirmDeleteDevice {
        device_id: String,
        name: String,
        revoked: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorTokenConfirmKind {
    Rotate,
    Revoke,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorTokenConfirm {
    pub principal_id: String,
    pub principal_name: String,
    pub kind: OperatorTokenConfirmKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorTokenDraft {
    pub editing_principal_id: Option<String>,
    pub name: String,
    pub ttl_days_str: String,
    pub scopes: BTreeSet<String>,
    pub default_approval_policy: Option<OperatorApprovalDefault>,
    pub allowed_workspaces_csv: String,
    pub allowed_agents_csv: String,
    pub rate_limit_str: String,
    pub scopes_expanded: bool,
}

impl Default for OperatorTokenDraft {
    fn default() -> Self {
        let mut scopes = BTreeSet::new();
        for s in OPERATOR_ROLE_OBSERVER_SCOPES {
            scopes.insert((*s).to_string());
        }
        Self {
            editing_principal_id: None,
            name: String::new(),
            ttl_days_str: "90".to_string(),
            scopes,
            default_approval_policy: Some(OperatorApprovalDefault::Ask),
            allowed_workspaces_csv: String::new(),
            allowed_agents_csv: String::new(),
            rate_limit_str: String::new(),
            scopes_expanded: false,
        }
    }
}

pub const OPERATOR_ROLE_OBSERVER_SCOPES: &[&str] = &[
    "sessions.read",
    "team.read",
    "approvals.read",
    "usage.read",
    "events.read",
];

pub const OPERATOR_ROLE_OPERATOR_SCOPES: &[&str] = &[
    "sessions.read",
    "sessions.write",
    "sessions.manage",
    "sessions.prompt",
    "sessions.interrupt",
    "runtime.select",
    "delegation.manage",
    "team.read",
    "approvals.read",
    "usage.read",
    "events.read",
];

pub const OPERATOR_ROLE_APPROVER_SCOPES: &[&str] = &[
    "sessions.read",
    "sessions.write",
    "sessions.manage",
    "sessions.prompt",
    "sessions.interrupt",
    "runtime.select",
    "delegation.manage",
    "team.read",
    "approvals.read",
    "approvals.resolve",
    "usage.read",
    "events.read",
];

pub const OPERATOR_ROLE_ADMIN_SCOPES: &[&str] = &[
    "sessions.read",
    "sessions.write",
    "sessions.manage",
    "sessions.prompt",
    "sessions.interrupt",
    "runtime.select",
    "delegation.manage",
    "team.read",
    "approvals.read",
    "approvals.resolve",
    "workbench.read",
    "scheduled.manage",
    "automation.manage",
    "usage.read",
    "events.read",
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OperatorListenerDraft {
    pub initialized: bool,
    pub enabled: bool,
    pub bind_address: String,
    pub port_str: String,
    pub public_mode: bool,
    pub allowed_hosts_csv: String,
    pub allowed_origins_csv: String,
    pub default_rate_limit_str: String,
    pub advanced_expanded: bool,
}

#[derive(Clone, Copy)]
pub struct SettingsUiSignals {
    // Global chrome & navigation
    pub search_query: Signal<String>,
    pub search_focused: Signal<bool>,
    pub search_input_ref: ElementRef,
    pub search_selected_index: Signal<usize>,
    pub highlighted_title: Signal<Option<String>>,
    pub highlight_reveal_seq: Signal<u64>,
    pub open_dropdown: Signal<Option<String>>,
    pub dropdown_search: Signal<String>,
    pub active_modal: Signal<Option<ActiveSettingsModal>>,

    // Appearance
    pub themes_expanded: Signal<bool>,

    // General proxy drafts
    pub proxy_url_draft: Signal<String>,
    pub proxy_bypass_draft: Signal<String>,

    // Browser drafts & import
    pub browser_start_url_draft: Signal<String>,
    pub browser_search_url_draft: Signal<String>,
    pub browser_import_choice: Signal<Option<(String, String)>>,

    // Terminal custom shell
    pub custom_shell_draft: Signal<String>,
    pub custom_shell_error: Signal<Option<String>>,

    // Phone device rename
    pub phone_rename_draft: Signal<String>,

    // Speech drafts
    pub speech_local_url_draft: Signal<String>,
    pub speech_provider_model_draft: Signal<String>,

    // Shortcuts editor
    pub shortcut_draft: Signal<String>,

    // Connections dialogs & inline state
    pub conn_manual_host: Signal<String>,
    pub conn_selected_host: Signal<Option<String>>,
    pub conn_bootstrap_user: Signal<String>,
    pub conn_wsl_selected: Signal<Option<String>>,
    pub conn_wsl_port: Signal<String>,
    pub conn_pair_entry: Signal<String>,
    pub conn_pair_server: Signal<String>,
    pub conn_uninstall_remove_home: Signal<bool>,
    pub conn_open_row_menu: Signal<Option<String>>,

    // Archived filters, tree, selection
    pub archived_auto_expanded: Signal<bool>,
    pub archived_search: Signal<String>,
    pub archived_project_filter: Signal<Option<String>>,
    pub archived_type_filter: Signal<ArchivedTypeFilter>,
    pub archived_sort: Signal<ArchivedSortOrder>,
    pub archived_expanded: Signal<BTreeSet<String>>,
    pub archived_selected: Signal<BTreeSet<ArchivedSelectionKey>>,

    // Operator Access
    pub op_create_open: Signal<bool>,
    pub op_draft: Signal<OperatorTokenDraft>,
    pub op_form_error: Signal<Option<String>>,
    pub op_listener_draft: Signal<OperatorListenerDraft>,
    pub op_listener_error: Signal<Option<String>>,
    pub op_open_row_menu: Signal<Option<String>>,
    pub op_confirm: Signal<Option<OperatorTokenConfirm>>,

    // IM Channels
    pub im_selected_channel_id: Signal<Option<String>>,
    pub im_create_open: Signal<bool>,
    pub im_create_kind: Signal<String>,
    pub im_name_draft: Signal<String>,
    pub im_token_draft: Signal<String>,
    pub im_chat_id_draft: Signal<String>,
    pub im_topic_mode_draft: Signal<bool>,
    pub im_plugin_choice: Signal<Option<(String, String)>>,
    pub im_plugin_require_mention: Signal<bool>,
    pub im_create_error: Signal<Option<String>>,

    // About
    pub nightly_confirm_open: Signal<bool>,
}

impl SettingsUiSignals {
    pub fn new() -> Self {
        Self {
            search_query: signal(String::new()),
            search_focused: signal(false),
            search_input_ref: element_ref(),
            search_selected_index: signal(0),
            highlighted_title: signal(None),
            highlight_reveal_seq: signal(0),
            open_dropdown: signal(None),
            dropdown_search: signal(String::new()),
            active_modal: signal(None),
            themes_expanded: signal(false),
            proxy_url_draft: signal(String::new()),
            proxy_bypass_draft: signal(String::new()),
            browser_start_url_draft: signal(String::new()),
            browser_search_url_draft: signal(String::new()),
            browser_import_choice: signal(None),
            custom_shell_draft: signal(String::new()),
            custom_shell_error: signal(None),
            phone_rename_draft: signal(String::new()),
            speech_local_url_draft: signal(String::new()),
            speech_provider_model_draft: signal(String::new()),
            shortcut_draft: signal(String::new()),
            conn_manual_host: signal(String::new()),
            conn_selected_host: signal(None),
            conn_bootstrap_user: signal(String::new()),
            conn_wsl_selected: signal(None),
            conn_wsl_port: signal("8765".to_string()),
            conn_pair_entry: signal(String::new()),
            conn_pair_server: signal(String::new()),
            conn_uninstall_remove_home: signal(false),
            conn_open_row_menu: signal(None),
            archived_auto_expanded: signal(false),
            archived_search: signal(String::new()),
            archived_project_filter: signal(None),
            archived_type_filter: signal(ArchivedTypeFilter::All),
            archived_sort: signal(ArchivedSortOrder::ArchivedAt),
            archived_expanded: signal(BTreeSet::new()),
            archived_selected: signal(BTreeSet::new()),
            op_create_open: signal(false),
            op_draft: signal(OperatorTokenDraft::default()),
            op_form_error: signal(None),
            op_listener_draft: signal(OperatorListenerDraft::default()),
            op_listener_error: signal(None),
            op_open_row_menu: signal(None),
            op_confirm: signal(None),
            im_selected_channel_id: signal(None),
            im_create_open: signal(false),
            im_create_kind: signal("telegram".to_string()),
            im_name_draft: signal(String::new()),
            im_token_draft: signal(String::new()),
            im_chat_id_draft: signal(String::new()),
            im_topic_mode_draft: signal(false),
            im_plugin_choice: signal(None),
            im_plugin_require_mention: signal(true),
            im_create_error: signal(None),
            nightly_confirm_open: signal(false),
        }
    }

    pub fn bump_highlight_reveal(&self) {
        let next = self.highlight_reveal_seq.get_untracked().wrapping_add(1);
        self.highlight_reveal_seq.set(next);
    }

    pub fn close_popovers(&self) {
        self.open_dropdown.set(None);
        self.dropdown_search.set(String::new());
        self.conn_open_row_menu.set(None);
        self.op_open_row_menu.set(None);
    }
}
