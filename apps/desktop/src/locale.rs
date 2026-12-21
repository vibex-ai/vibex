#[cfg(test)]
use std::cell::Cell;
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};

use vibex_desktop_model::LocaleMode;
use vibex_ui::locale::Locale as SharedLocale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedLocale {
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl ResolvedLocale {
    /// Every locale the application ships, in the order the language picker
    /// lists them.
    pub const ALL: [ResolvedLocale; 10] = [
        Self::En,
        Self::ZhCn,
        Self::ZhTw,
        Self::Ja,
        Self::Ko,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::PtBr,
        Self::Ru,
    ];

    pub const fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::PtBr => "pt-BR",
            Self::Ru => "ru",
        }
    }

    /// The desktop's locale for a shared one.
    pub const fn from_shared(locale: SharedLocale) -> Self {
        match locale {
            SharedLocale::En => Self::En,
            SharedLocale::ZhCn => Self::ZhCn,
            SharedLocale::ZhTw => Self::ZhTw,
            SharedLocale::Ja => Self::Ja,
            SharedLocale::Ko => Self::Ko,
            SharedLocale::De => Self::De,
            SharedLocale::Fr => Self::Fr,
            SharedLocale::Es => Self::Es,
            SharedLocale::PtBr => Self::PtBr,
            SharedLocale::Ru => Self::Ru,
        }
    }

    /// The platform-neutral locale the shared UI copy resolves through.
    pub const fn shared(self) -> SharedLocale {
        match self {
            Self::En => SharedLocale::En,
            Self::ZhCn => SharedLocale::ZhCn,
            Self::ZhTw => SharedLocale::ZhTw,
            Self::Ja => SharedLocale::Ja,
            Self::Ko => SharedLocale::Ko,
            Self::De => SharedLocale::De,
            Self::Fr => SharedLocale::Fr,
            Self::Es => SharedLocale::Es,
            Self::PtBr => SharedLocale::PtBr,
            Self::Ru => SharedLocale::Ru,
        }
    }

    /// Compact code for the resolved-locale cache.
    const fn code(self) -> u8 {
        match self {
            Self::En => 0,
            Self::ZhCn => 1,
            Self::ZhTw => 2,
            Self::Ja => 3,
            Self::Ko => 4,
            Self::De => 5,
            Self::Fr => 6,
            Self::Es => 7,
            Self::PtBr => 8,
            Self::Ru => 9,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::ZhCn,
            2 => Self::ZhTw,
            3 => Self::Ja,
            4 => Self::Ko,
            5 => Self::De,
            6 => Self::Fr,
            7 => Self::Es,
            8 => Self::PtBr,
            9 => Self::Ru,
            _ => Self::En,
        }
    }
}

/// The process-wide resolved locale.
///
/// Resolving a locale from the system tag allocates twice
/// ([`SharedLocale::from_system_tag`] lowercases and rewrites the tag), and
/// `text()` is called around a thousand times per rendered frame. The answer
/// only changes when [`apply_locale`] runs, so it is resolved once there and
/// read back as a plain atomic afterwards.
#[cfg(not(test))]
static CURRENT_LOCALE: AtomicU8 = AtomicU8::new(ResolvedLocale::En.code());

#[cfg(test)]
thread_local! {
    static CURRENT_LOCALE: Cell<u8> = const { Cell::new(ResolvedLocale::En.code()) };
}

fn store_current_locale(code: u8) {
    #[cfg(not(test))]
    CURRENT_LOCALE.store(code, Ordering::Relaxed);
    #[cfg(test)]
    CURRENT_LOCALE.with(|slot| slot.set(code));
}

fn load_current_locale() -> u8 {
    #[cfg(not(test))]
    {
        CURRENT_LOCALE.load(Ordering::Relaxed)
    }
    #[cfg(test)]
    {
        CURRENT_LOCALE.with(Cell::get)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Strings {
    /// The locale this snapshot was resolved for.
    ///
    /// Carried on the snapshot so a caller holding a [`Strings`] can resolve a
    /// further label in the same language. Reaching for the process-wide locale
    /// instead would make the same decision twice and let the two disagree —
    /// which is how a screen ends up half translated.
    pub locale: ResolvedLocale,
    pub sessions: &'static str,
    pub workbench: &'static str,
    pub preview: &'static str,
    pub files_git: &'static str,
    pub loading_runtime: &'static str,
    pub runtime_ready: &'static str,
    pub runtime_using: &'static str,
    pub runtime_waiting: &'static str,
    pub runtime_preparing: &'static str,
    pub runtime_still_using: &'static str,
    pub runtime_use_current: &'static str,
    pub retry: &'static str,
    pub no_workspace: &'static str,
    pub open_workspace: &'static str,
    pub no_preview: &'static str,
    pub no_workspace_files: &'static str,
    pub message_agent: &'static str,
    pub agent_loading_session: &'static str,
    pub agent_start_conversation: &'static str,
    pub agent_select_session: &'static str,
    pub agent_timeline_description: &'static str,
    pub agent_process_events: &'static str,
    pub agent_worked_for: &'static str,
    /// Shown in a turn's header while its own first row is still being read.
    pub agent_turn_loading: &'static str,
    pub agent_pending_response: &'static str,
    pub agent_waiting_confirmation: &'static str,
    pub agent_expand_process: &'static str,
    pub agent_collapse_process: &'static str,
    /// The control that opens the rest of a long settled message body.
    pub agent_show_full_message: &'static str,
    /// The control that folds a message body back to its head.
    pub agent_show_less_message: &'static str,
    pub new_session_description: &'static str,
    pub new_session_prompt_placeholder: &'static str,
    pub new_session_project_label: &'static str,
    pub new_session_project_placeholder: &'static str,
    pub new_session_search_project: &'static str,
    pub new_session_no_projects: &'static str,
    pub new_session_choose_project: &'static str,
    pub new_session_create: &'static str,
    /// Names the answer a session without a project has. The project menu
    /// offers it as its own fixed row and the trigger shows it once chosen, so
    /// both read the same term.
    pub new_session_working_in: &'static str,
    /// Explains that fixed row before it is chosen.
    pub new_session_temporary_hint: &'static str,
    /// Explains the same row on a runtime that cannot resolve a root for a
    /// session with no project.
    pub new_session_temporary_unavailable: &'static str,
    pub new_session_no_agents: &'static str,
    pub new_session_add_agent: &'static str,
    pub model_provider_label: &'static str,
    pub model_label: &'static str,
    pub reasoning_depth: &'static str,
    pub conversation_mode: &'static str,
    pub agent_workbench: &'static str,
    pub runtime_unavailable: &'static str,
    pub collapse_sidebar: &'static str,
    pub expand_sidebar: &'static str,
    pub resize_sidebar: &'static str,
    pub go_back: &'static str,
    pub go_forward: &'static str,
    pub pair_mobile: &'static str,
    pub open_settings: &'static str,
    pub settings: &'static str,
    pub undo_changes: &'static str,
    pub general: &'static str,
    pub general_description: &'static str,
    pub close_behavior: &'static str,
    pub close_behavior_description: &'static str,
    pub network_proxy: &'static str,
    pub network_proxy_description: &'static str,
    pub network_proxy_url: &'static str,
    pub network_proxy_url_description: &'static str,
    pub network_proxy_bypass: &'static str,
    pub network_proxy_bypass_description: &'static str,
    pub network_proxy_test: &'static str,
    pub network_proxy_test_description: &'static str,
    pub network_proxy_testing: &'static str,
    pub network_proxy_placeholder: &'static str,
    pub network_proxy_required: &'static str,
    pub network_proxy_invalid: &'static str,
    pub direct: &'static str,
    pub custom: &'static str,
    pub tray_open_vibex: &'static str,
    pub tray_quit_vibex: &'static str,
    pub appearance: &'static str,
    pub appearance_description: &'static str,
    pub session_settings: &'static str,
    pub session_settings_description: &'static str,
    pub theme: &'static str,
    pub theme_description: &'static str,
    pub light: &'static str,
    pub dark: &'static str,
    pub light_theme: &'static str,
    pub light_theme_description: &'static str,
    pub dark_theme: &'static str,
    pub dark_theme_description: &'static str,
    pub system: &'static str,
    pub system_default: &'static str,
    pub language: &'static str,
    pub language_description: &'static str,
    pub english: &'static str,
    pub simplified_chinese: &'static str,
    pub traditional_chinese: &'static str,
    pub japanese: &'static str,
    pub korean: &'static str,
    pub german: &'static str,
    pub french: &'static str,
    pub spanish: &'static str,
    pub brazilian_portuguese: &'static str,
    pub russian: &'static str,
    pub window_scale: &'static str,
    pub window_scale_description: &'static str,
    pub decrease_window_scale: &'static str,
    pub increase_window_scale: &'static str,
    pub interface_font: &'static str,
    pub interface_font_description: &'static str,
    pub system_ui: &'static str,
    pub choose_interface_font: &'static str,
    pub interface_font_size: &'static str,
    pub interface_font_size_description: &'static str,
    pub interface_font_weight: &'static str,
    pub interface_font_weight_description: &'static str,
    pub code_font: &'static str,
    pub code_font_description: &'static str,
    pub system_monospace: &'static str,
    pub choose_code_font: &'static str,
    pub code_font_size: &'static str,
    pub code_font_size_description: &'static str,
    pub code_font_weight: &'static str,
    pub code_font_weight_description: &'static str,
    pub session_turn_preview_rail: &'static str,
    pub session_turn_preview_rail_description: &'static str,
    pub show_agent_generation_status: &'static str,
    pub show_agent_generation_status_description: &'static str,
    pub session_content_width: &'static str,
    pub session_content_width_description: &'static str,
    pub session_content_width_narrow: &'static str,
    pub session_content_width_standard: &'static str,
    pub session_content_width_full: &'static str,
    pub reasoning_display_mode: &'static str,
    pub reasoning_display_mode_description: &'static str,
    pub reasoning_display_latest: &'static str,
    pub reasoning_display_timeline: &'static str,
    pub reasoning_expanded_by_default: &'static str,
    pub reasoning_expanded_by_default_description: &'static str,
    pub reasoning_expansion_mode: &'static str,
    pub reasoning_expansion_mode_description: &'static str,
    pub reasoning_expansion_full: &'static str,
    pub reasoning_expansion_window: &'static str,
    pub enhanced_command_execution_display: &'static str,
    pub enhanced_command_execution_display_description: &'static str,
    pub enhanced_file_operation_display: &'static str,
    pub enhanced_file_operation_display_description: &'static str,
    pub auto_collapse_tool_calls: &'static str,
    pub auto_collapse_tool_calls_description: &'static str,
    pub decrease_font_size: &'static str,
    pub increase_font_size: &'static str,
    pub decrease_font_weight: &'static str,
    pub increase_font_weight: &'static str,
    pub command_palette_open: &'static str,
    pub command_palette_placeholder: &'static str,
    pub command_palette_recent: &'static str,
    pub command_palette_sessions: &'static str,
    pub command_palette_agents: &'static str,
    pub command_palette_agent_config_hint: &'static str,
    pub command_palette_settings: &'static str,
    pub command_palette_actions: &'static str,
    pub command_palette_no_results: &'static str,
    pub command_palette_loading: &'static str,
    pub command_palette_hint: &'static str,
    pub command_palette_close: &'static str,
    pub sidebar_new_session: &'static str,
    pub sidebar_providers: &'static str,
    pub sidebar_projects: &'static str,
    pub sidebar_no_matching_sessions: &'static str,
    pub sidebar_new_project: &'static str,
    pub sidebar_import_sessions: &'static str,
    pub sidebar_no_sessions: &'static str,
    pub sidebar_delete_project: &'static str,
    pub sidebar_collapse_all: &'static str,
    pub sidebar_restore: &'static str,
    pub sidebar_batch: &'static str,
    pub sidebar_exit_batch: &'static str,
    pub sidebar_select_all: &'static str,
    pub sidebar_clear: &'static str,
    pub sidebar_delete_selected: &'static str,
    pub sidebar_archive_selected: &'static str,
    pub sidebar_pin: &'static str,
    pub sidebar_unpin: &'static str,
    pub sidebar_pinned: &'static str,
    pub sidebar_rename: &'static str,
    pub sidebar_delete: &'static str,
    pub sidebar_rename_placeholder: &'static str,
    pub sidebar_rename_empty: &'static str,
    pub sidebar_rename_failed: &'static str,
    pub sidebar_cancel: &'static str,
    pub sidebar_confirm_delete_session: &'static str,
    pub sidebar_confirm_delete_project: &'static str,
    /// Default name stem for a new session group; the ordinal is appended.
    pub sidebar_group_stem: &'static str,
    pub sidebar_group_rename_placeholder: &'static str,
    pub sidebar_group_rename_empty: &'static str,
    pub sidebar_group_new_from_selection: &'static str,
    pub sidebar_group_add_to: &'static str,
    pub sidebar_group_remove_from: &'static str,
    pub sidebar_group_dissolve: &'static str,
    pub sidebar_group_auto_continue: &'static str,
    pub sidebar_group_merge_panes: &'static str,
    pub sidebar_group_split_pane: &'static str,
    pub sidebar_group_confirm_delete: &'static str,
    pub sidebar_group_other_worktree: &'static str,
    pub sidebar_state_pending: &'static str,
    /// Tooltip for the sidebar marker that tells the user the Agent is waiting
    /// on an approval or an answer.
    pub sidebar_needs_input: &'static str,
    #[allow(dead_code)]
    pub sidebar_state_initializing: &'static str,
    pub sidebar_state_error: &'static str,
    pub sidebar_state_archived: &'static str,
    pub sidebar_yesterday: &'static str,
}

pub fn resolve_locale(mode: LocaleMode, system_locale: Option<&str>) -> ResolvedLocale {
    match mode {
        LocaleMode::En => ResolvedLocale::En,
        LocaleMode::ZhCn => ResolvedLocale::ZhCn,
        LocaleMode::ZhTw => ResolvedLocale::ZhTw,
        LocaleMode::Ja => ResolvedLocale::Ja,
        LocaleMode::Ko => ResolvedLocale::Ko,
        LocaleMode::De => ResolvedLocale::De,
        LocaleMode::Fr => ResolvedLocale::Fr,
        LocaleMode::Es => ResolvedLocale::Es,
        LocaleMode::PtBr => ResolvedLocale::PtBr,
        LocaleMode::Ru => ResolvedLocale::Ru,
        LocaleMode::System => {
            ResolvedLocale::from_shared(SharedLocale::from_system_tag(system_locale))
        }
    }
}

/// The copy table for `locale`.
///
/// One static per language: the table is a few kilobytes of `&'static str`
/// fields, and the renderer reads it many times per frame, so it is never
/// rebuilt or copied — callers borrow the table for the process lifetime.
pub fn strings(locale: ResolvedLocale) -> &'static Strings {
    match locale {
        ResolvedLocale::En => &STRINGS_EN,
        ResolvedLocale::ZhCn => &STRINGS_ZH_CN,
        ResolvedLocale::ZhTw => &STRINGS_ZH_TW,
        ResolvedLocale::Ja => &STRINGS_JA,
        ResolvedLocale::Ko => &STRINGS_KO,
        ResolvedLocale::De => &STRINGS_DE,
        ResolvedLocale::Fr => &STRINGS_FR,
        ResolvedLocale::Es => &STRINGS_ES,
        ResolvedLocale::PtBr => &STRINGS_PT_BR,
        ResolvedLocale::Ru => &STRINGS_RU,
    }
}

static STRINGS_EN: Strings = Strings {
    locale: ResolvedLocale::En,
    sessions: "Sessions",
    workbench: "Workbench",
    preview: "Preview",
    files_git: "Files & Git",
    loading_runtime: "Starting local runtime",
    runtime_ready: "Local runtime ready",
    runtime_using: "Using",
    runtime_waiting: "Waiting to switch to",
    runtime_preparing: "Preparing",
    runtime_still_using: "Still using",
    runtime_use_current: "Use current",
    retry: "Retry",
    no_workspace: "No workspace selected",
    open_workspace: "Open a workspace",
    no_preview: "No preview",
    no_workspace_files: "No workspace files",
    message_agent: "Type a message, or / for commands",
    agent_loading_session: "Loading session...",
    agent_start_conversation: "Start a conversation",
    agent_select_session: "Create or select a session",
    agent_timeline_description: "The authoritative timeline and live runtime events will appear here.",
    agent_process_events: "process events",
    agent_worked_for: "Worked for",
    agent_turn_loading: "Loading this turn...",
    agent_pending_response: "Thinking...",
    agent_waiting_confirmation: "Waiting for confirmation...",
    agent_expand_process: "Expand reasoning",
    agent_collapse_process: "Collapse reasoning",
    agent_show_full_message: "Show full message",
    agent_show_less_message: "Show less",
    new_session_description: "Create a fresh session from a project directory or a temporary workspace",
    new_session_prompt_placeholder: "Describe a task, or type / for commands, @ for files, $ for skills",
    new_session_project_label: "Project directory",
    new_session_project_placeholder: "Optional: enter or paste a project directory path",
    new_session_search_project: "Search projects...",
    new_session_no_projects: "No matching projects",
    new_session_choose_project: "Choose another directory",
    new_session_create: "Create session",
    new_session_working_in: "Temporary session",
    new_session_temporary_hint: "Starts in a temporary directory, with no project",
    new_session_temporary_unavailable: "This runtime cannot start a session without a project",
    new_session_no_agents: "No Agent has been added. Open Config Center to add one.",
    new_session_add_agent: "Add Agent",
    model_provider_label: "Model provider",
    model_label: "Model",
    reasoning_depth: "Thinking depth",
    conversation_mode: "Conversation mode",
    agent_workbench: "Agent workbench",
    runtime_unavailable: "Runtime unavailable",
    collapse_sidebar: "Collapse sidebar",
    expand_sidebar: "Expand sidebar",
    resize_sidebar: "Resize sidebar",
    go_back: "Go back",
    go_forward: "Go forward",
    pair_mobile: "Pair device",
    open_settings: "Open settings",
    settings: "Settings",
    undo_changes: "Undo changes",
    general: "General",
    general_description: "Configure default behavior for the desktop shell.",
    close_behavior: "When closing Vibex",
    close_behavior_description: "Choose whether closing the main window keeps Vibex running in the system tray or quits it.",
    network_proxy: "Proxy",
    network_proxy_description: "Choose how Vibex reaches the network: Agent requests, Git and terminal commands, Agent installs, and updates.",
    network_proxy_url: "Proxy URL",
    network_proxy_url_description: "Supports http, https, socks5, and socks5h proxy addresses.",
    network_proxy_bypass: "Bypass list",
    network_proxy_bypass_description: "Hosts that skip the proxy.",
    network_proxy_test: "Test",
    network_proxy_test_description: "Reach the Vibex release feed through the proxy to confirm the configuration works.",
    network_proxy_testing: "Testing…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "Enter a proxy address to use a custom proxy.",
    network_proxy_invalid: "Enter a valid http(s) or socks5 proxy address.",
    direct: "Direct",
    custom: "Custom",
    tray_open_vibex: "Open Vibex",
    tray_quit_vibex: "Quit Vibex",
    appearance: "Appearance",
    appearance_description: "Choose how Vibex looks. These settings stay on this device.",
    session_settings: "Session",
    session_settings_description: "Configure how Agent sessions and activity are displayed.",
    theme: "Theme",
    theme_description: "Applies immediately and persists locally on this device.",
    light: "Light",
    dark: "Dark",
    light_theme: "Light theme",
    light_theme_description: "Used whenever the appearance above resolves to light.",
    dark_theme: "Dark theme",
    dark_theme_description: "Used whenever the appearance above resolves to dark.",
    system: "System",
    system_default: "System default",
    language: "Language",
    language_description: "Select the display language preference for this device.",
    english: "English",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "Window scale",
    window_scale_description: "Scales the entire desktop interface on this device.",
    decrease_window_scale: "Decrease window scale",
    increase_window_scale: "Increase window scale",
    interface_font: "Interface font",
    interface_font_description: "Choose from fonts installed on this device. Editor and terminal fonts stay unchanged.",
    system_ui: "System UI",
    choose_interface_font: "Choose interface font",
    interface_font_size: "Interface font size",
    interface_font_size_description: "Sets the base UI font size in pixels.",
    interface_font_weight: "Interface font weight",
    interface_font_weight_description: "Sets the base UI font weight.",
    code_font: "Code font",
    code_font_description: "Applies to code blocks, terminal surfaces, and the integrated editor.",
    system_monospace: "System monospace",
    choose_code_font: "Choose code font",
    code_font_size: "Code font size",
    code_font_size_description: "Sets the code rendering font size in pixels.",
    code_font_weight: "Code font weight",
    code_font_weight_description: "Sets the code rendering font weight.",
    session_turn_preview_rail: "Session preview rail",
    session_turn_preview_rail_description: "Show the left-edge conversation turn preview inside Agent sessions.",
    show_agent_generation_status: "Agent generation status",
    show_agent_generation_status_description: "Show the current Agent phase, elapsed time, tool calls and token speed above the composer while generating.",
    session_content_width: "Session content width",
    session_content_width_description: "Controls the shared width of session messages and the composer.",
    session_content_width_narrow: "Narrow",
    session_content_width_standard: "Standard",
    session_content_width_full: "Full width",
    reasoning_display_mode: "Reasoning display",
    reasoning_display_mode_description: "Choose whether live reasoning stays at the bottom or remains in the conversation timeline.",
    reasoning_display_latest: "Latest at bottom",
    reasoning_display_timeline: "In timeline",
    reasoning_expanded_by_default: "Expand reasoning by default",
    reasoning_expanded_by_default_description: "Open reasoning content by default; collapsed content can always be expanded from its row.",
    reasoning_expansion_mode: "Reasoning expansion",
    reasoning_expansion_mode_description: "Choose how a thought is drawn while the Agent is still thinking: the whole text as it grows, or a fixed-height window that keeps just its newest rows in view.",
    reasoning_expansion_full: "Full render",
    reasoning_expansion_window: "Window render",
    enhanced_command_execution_display: "Command card rendering",
    enhanced_command_execution_display_description: "Render command executions as standalone detail cards. When off, include them in the collapsible tool activity display.",
    enhanced_file_operation_display: "File edit card rendering",
    enhanced_file_operation_display_description: "Render file edits as standalone diff cards. When off, include them in the collapsible tool activity display.",
    auto_collapse_tool_calls: "Auto-collapse tool calls",
    auto_collapse_tool_calls_description: "Keep runs of tool calls folded into one summary line while the Agent works. Expand a run to see every call.",
    decrease_font_size: "Decrease font size",
    increase_font_size: "Increase font size",
    decrease_font_weight: "Decrease font weight",
    increase_font_weight: "Increase font weight",
    command_palette_open: "Global search",
    command_palette_placeholder: "Search sessions, agents, settings, and actions",
    command_palette_recent: "Recent sessions",
    command_palette_sessions: "Sessions",
    command_palette_agents: "Agents",
    command_palette_agent_config_hint: "Open in Config Center",
    command_palette_settings: "Settings",
    command_palette_actions: "Quick actions",
    command_palette_no_results: "No matching sessions, agents, settings, or actions",
    command_palette_loading: "Indexing session content…",
    command_palette_hint: "↑↓ to navigate · ↵ to open · Esc to close",
    command_palette_close: "Close search",
    sidebar_new_session: "New chat",
    sidebar_providers: "Config Center",
    sidebar_projects: "Projects",
    sidebar_no_matching_sessions: "No matching sessions",
    sidebar_new_project: "New project",
    sidebar_import_sessions: "Import sessions",
    sidebar_no_sessions: "No sessions",
    sidebar_delete_project: "Delete project",
    sidebar_collapse_all: "Collapse all sessions",
    sidebar_restore: "Restore sessions",
    sidebar_batch: "Batch sessions",
    sidebar_exit_batch: "Exit batch mode",
    sidebar_select_all: "Select all",
    sidebar_clear: "Clear",
    sidebar_delete_selected: "Delete selected",
    sidebar_archive_selected: "Archive selected",
    sidebar_pin: "Pin",
    sidebar_unpin: "Unpin",
    sidebar_pinned: "Pinned",
    sidebar_rename: "Rename",
    sidebar_delete: "Delete",
    sidebar_rename_placeholder: "Session title",
    sidebar_rename_empty: "Enter a session title.",
    sidebar_rename_failed: "Rename failed.",
    sidebar_cancel: "Cancel",
    sidebar_confirm_delete_session: "Delete session?",
    sidebar_confirm_delete_project: "Delete project?",
    sidebar_group_stem: "Session group",
    sidebar_group_rename_placeholder: "Session group name",
    sidebar_group_rename_empty: "Enter a session group name.",
    sidebar_group_new_from_selection: "New session group",
    sidebar_group_add_to: "Add to session group",
    sidebar_group_remove_from: "Remove from session group",
    sidebar_group_dissolve: "Dissolve session group",
    sidebar_group_auto_continue: "Auto continue (all sessions)",
    sidebar_group_merge_panes: "Merge panes",
    sidebar_group_split_pane: "Split pane",
    sidebar_group_confirm_delete: "Delete session group?",
    sidebar_group_other_worktree: "A session group can only hold sessions from one Worktree.",
    sidebar_state_pending: "PENDING",
    sidebar_needs_input: "Waiting for your approval or input",
    sidebar_state_initializing: "INIT",
    sidebar_state_error: "ERROR",
    sidebar_state_archived: "ARCHIVED",
    sidebar_yesterday: "Yesterday",
};

static STRINGS_ZH_CN: Strings = Strings {
    locale: ResolvedLocale::ZhCn,
    sessions: "会话",
    workbench: "工作台",
    preview: "预览",
    files_git: "文件与 Git",
    loading_runtime: "正在启动本地运行时",
    runtime_ready: "本地运行时已就绪",
    runtime_using: "正在使用",
    runtime_waiting: "正在等待切换到",
    runtime_preparing: "正在准备",
    runtime_still_using: "仍在使用",
    runtime_use_current: "使用当前运行时",
    retry: "重试",
    no_workspace: "尚未选择工作区",
    open_workspace: "打开工作区",
    no_preview: "暂无预览",
    no_workspace_files: "暂无工作区文件",
    message_agent: "输入消息，或输入 / 唤出命令、@ 引用文件、会话或 Agent、$ 调用 Skill",
    agent_loading_session: "正在加载会话...",
    agent_start_conversation: "开始对话",
    agent_select_session: "创建或选择会话",
    agent_timeline_description: "权威会话历史和实时运行事件将在这里显示。",
    agent_process_events: "条过程事件",
    agent_worked_for: "工作了",
    agent_turn_loading: "正在加载这一轮...",
    agent_pending_response: "思考中...",
    agent_waiting_confirmation: "等待确认中...",
    agent_expand_process: "展开推理过程",
    agent_collapse_process: "收起推理过程",
    agent_show_full_message: "展开全文",
    agent_show_less_message: "收起全文",
    new_session_description: "从项目目录或临时工作区创建一个新的会话",
    new_session_prompt_placeholder: "描述你的任务，或输入 / 唤出命令、@ 引用文件、$ 调用 Skill",
    new_session_project_label: "项目目录",
    new_session_project_placeholder: "可选：输入或粘贴项目目录路径",
    new_session_search_project: "搜索项目...",
    new_session_no_projects: "没有匹配的项目",
    new_session_choose_project: "选择其他目录",
    new_session_create: "创建会话",
    new_session_working_in: "临时会话",
    new_session_temporary_hint: "在临时目录中启动，不加入任何项目",
    new_session_temporary_unavailable: "该运行时不支持无项目的临时会话",
    new_session_no_agents: "尚未添加 Agent，请进入配置中心添加。",
    new_session_add_agent: "添加 Agent",
    model_provider_label: "模型供应商",
    model_label: "模型",
    reasoning_depth: "思考深度",
    conversation_mode: "对话模式",
    agent_workbench: "Agent 工作台",
    runtime_unavailable: "运行时不可用",
    collapse_sidebar: "收起侧栏",
    expand_sidebar: "展开侧栏",
    resize_sidebar: "调整侧栏宽度",
    go_back: "后退",
    go_forward: "前进",
    pair_mobile: "配对设备",
    open_settings: "打开设置",
    settings: "设置",
    undo_changes: "撤销更改",
    general: "常规",
    general_description: "配置桌面端的默认行为。",
    close_behavior: "关闭 Vibex 时",
    close_behavior_description: "选择关闭主窗口后让 Vibex 继续在系统托盘中后台运行，还是直接退出。",
    network_proxy: "代理",
    network_proxy_description: "选择 Vibex 访问网络的方式：Agent 请求、Git 与终端命令、Agent 安装和更新。",
    network_proxy_url: "代理 URL",
    network_proxy_url_description: "支持 http、https、socks5 和 socks5h 代理地址。",
    network_proxy_bypass: "绕过列表",
    network_proxy_bypass_description: "不走代理的主机。",
    network_proxy_test: "测试",
    network_proxy_test_description: "通过代理访问 Vibex 发布源，确认当前配置可用。",
    network_proxy_testing: "正在测试…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "使用自定义代理前请输入代理地址。",
    network_proxy_invalid: "请输入有效的 http(s) 或 socks5 代理地址。",
    direct: "直连",
    custom: "自定义",
    tray_open_vibex: "打开 Vibex",
    tray_quit_vibex: "退出 Vibex",
    appearance: "外观",
    appearance_description: "选择 Vibex 的外观。这些设置只保存在此设备上。",
    session_settings: "会话",
    session_settings_description: "配置 Agent 会话及活动内容的显示方式。",
    theme: "主题",
    theme_description: "立即生效，并保存在此设备上。",
    light: "浅色",
    dark: "深色",
    light_theme: "浅色主题",
    light_theme_description: "当上方外观为浅色时使用。",
    dark_theme: "深色主题",
    dark_theme_description: "当上方外观为深色时使用。",
    system: "跟随系统",
    system_default: "系统默认",
    language: "语言",
    language_description: "选择此设备的界面语言偏好。",
    english: "English",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "窗口缩放比例",
    window_scale_description: "调整此设备上整个桌面界面的缩放比例。",
    decrease_window_scale: "缩小窗口界面",
    increase_window_scale: "放大窗口界面",
    interface_font: "界面字体",
    interface_font_description: "从本机已安装字体中选择，编辑器和终端字体保持不变。",
    system_ui: "系统界面字体",
    choose_interface_font: "选择界面字体",
    interface_font_size: "界面字号",
    interface_font_size_description: "按像素设置界面基础字号。",
    interface_font_weight: "界面字重",
    interface_font_weight_description: "设置界面基础字重。",
    code_font: "代码字体",
    code_font_description: "应用到代码块、终端和集成编辑器。",
    system_monospace: "系统等宽字体",
    choose_code_font: "选择代码字体",
    code_font_size: "代码字号",
    code_font_size_description: "按像素设置代码渲染字号。",
    code_font_weight: "代码字重",
    code_font_weight_description: "设置代码渲染字重。",
    session_turn_preview_rail: "会话预览条",
    session_turn_preview_rail_description: "在 Agent 会话中显示左侧对话轮次预览条。",
    show_agent_generation_status: "Agent 生成状态",
    show_agent_generation_status_description: "生成期间在输入框上方显示当前 Agent 阶段、耗时、工具调用次数和 Token 速度。",
    session_content_width: "会话内容宽度",
    session_content_width_description: "控制会话消息和下方输入框的整体宽度。",
    session_content_width_narrow: "窄屏",
    session_content_width_standard: "标准",
    session_content_width_full: "全屏",
    reasoning_display_mode: "推理显示方式",
    reasoning_display_mode_description: "选择将实时推理固定在底部，或保留在会话时间线中。",
    reasoning_display_latest: "最新内容置底",
    reasoning_display_timeline: "显示在时间线",
    reasoning_expanded_by_default: "默认展开推理",
    reasoning_expanded_by_default_description: "默认打开推理内容；折叠内容仍可在对应行展开。",
    reasoning_expansion_mode: "推理展开方式",
    reasoning_expansion_mode_description: "选择推理内容在生成过程中的展开方式：完整显示不断增长的内容，或用固定高度的窗口只保留最新的行。",
    reasoning_expansion_full: "全量渲染",
    reasoning_expansion_window: "窗口渲染",
    enhanced_command_execution_display: "命令卡片渲染",
    enhanced_command_execution_display_description: "将命令执行渲染为独立详情卡片；关闭后，命令会合入可折叠的工具活动显示。",
    enhanced_file_operation_display: "文件编辑卡片渲染",
    enhanced_file_operation_display_description: "将文件编辑渲染为独立差异卡片；关闭后，文件编辑会合入可折叠的工具活动显示。",
    auto_collapse_tool_calls: "自动折叠工具调用",
    auto_collapse_tool_calls_description: "Agent 工作时，将连续的工具调用折叠为一行摘要；展开后即可查看每次调用。",
    decrease_font_size: "减小字体",
    increase_font_size: "增大字体",
    decrease_font_weight: "减小字重",
    increase_font_weight: "增大字重",
    command_palette_open: "全局搜索",
    command_palette_placeholder: "搜索会话、Agent、设置项和快捷操作",
    command_palette_recent: "最近会话",
    command_palette_sessions: "会话",
    command_palette_agents: "Agent",
    command_palette_agent_config_hint: "打开配置中心",
    command_palette_settings: "设置",
    command_palette_actions: "快捷操作",
    command_palette_no_results: "没有匹配的会话、Agent、设置项或快捷操作",
    command_palette_loading: "正在索引会话内容…",
    command_palette_hint: "↑↓ 选择 · ↵ 打开 · Esc 关闭",
    command_palette_close: "关闭搜索",
    sidebar_new_session: "新建会话",
    sidebar_providers: "配置中心",
    sidebar_projects: "项目",
    sidebar_no_matching_sessions: "没有匹配的会话",
    sidebar_new_project: "新建项目",
    sidebar_import_sessions: "导入会话",
    sidebar_no_sessions: "暂无会话",
    sidebar_delete_project: "删除项目",
    sidebar_collapse_all: "折叠全部会话",
    sidebar_restore: "恢复会话状态",
    sidebar_batch: "批量处理会话",
    sidebar_exit_batch: "退出批量处理",
    sidebar_select_all: "全选会话",
    sidebar_clear: "清空选择",
    sidebar_delete_selected: "删除所选",
    sidebar_archive_selected: "归档所选",
    sidebar_pin: "置顶",
    sidebar_unpin: "取消置顶",
    sidebar_pinned: "已置顶",
    sidebar_rename: "重命名",
    sidebar_delete: "删除",
    sidebar_rename_placeholder: "会话标题",
    sidebar_rename_empty: "请输入会话标题。",
    sidebar_rename_failed: "重命名失败。",
    sidebar_cancel: "取消",
    sidebar_confirm_delete_session: "删除会话？",
    sidebar_confirm_delete_project: "删除项目？",
    sidebar_group_stem: "会话组",
    sidebar_group_rename_placeholder: "会话组名称",
    sidebar_group_rename_empty: "请输入会话组名称。",
    sidebar_group_new_from_selection: "新建会话组",
    sidebar_group_add_to: "加入会话组",
    sidebar_group_remove_from: "移出会话组",
    sidebar_group_dissolve: "解散会话组",
    sidebar_group_auto_continue: "自动继续（组内全部会话）",
    sidebar_group_merge_panes: "合并面板",
    sidebar_group_split_pane: "分屏",
    sidebar_group_confirm_delete: "删除会话组？",
    sidebar_group_other_worktree: "会话组只能包含同一个 Worktree 下的会话。",
    sidebar_state_pending: "待处理",
    sidebar_needs_input: "等待你的确认或输入",
    sidebar_state_initializing: "初始化",
    sidebar_state_error: "错误",
    sidebar_state_archived: "已归档",
    sidebar_yesterday: "昨天",
};

static STRINGS_ZH_TW: Strings = Strings {
    locale: ResolvedLocale::ZhTw,
    sessions: "工作階段",
    workbench: "工作台",
    preview: "預覽",
    files_git: "檔案與 Git",
    loading_runtime: "正在啟動本機執行環境",
    runtime_ready: "本機執行環境已就緒",
    runtime_using: "正在使用",
    runtime_waiting: "正在等待切換到",
    runtime_preparing: "正在準備",
    runtime_still_using: "仍在使用",
    runtime_use_current: "使用目前執行環境",
    retry: "重試",
    no_workspace: "尚未選取工作區",
    open_workspace: "開啟工作區",
    no_preview: "暫無預覽",
    no_workspace_files: "暫無工作區檔案",
    message_agent: "輸入訊息，或輸入 / 喚出命令、@ 引用檔案、會話或 Agent、$ 呼叫 Skill",
    agent_loading_session: "正在載入會話...",
    agent_start_conversation: "開始對話",
    agent_select_session: "建立或選擇會話",
    agent_timeline_description: "權威會話歷史和即時執行事件會顯示在這裡。",
    agent_process_events: "條過程事件",
    agent_worked_for: "工作了",
    agent_turn_loading: "正在載入這一輪...",
    agent_pending_response: "思考中...",
    agent_waiting_confirmation: "等待確認中...",
    agent_expand_process: "展開推理過程",
    agent_collapse_process: "收起推理過程",
    agent_show_full_message: "展開全文",
    agent_show_less_message: "收起全文",
    new_session_description: "從專案目錄或臨時工作區建立一個新的會話。",
    new_session_prompt_placeholder: "描述你的任務，或輸入 / 喚出命令、@ 引用檔案、$ 呼叫 Skill",
    new_session_project_label: "專案目錄",
    new_session_project_placeholder: "可選：輸入或貼上專案目錄路徑",
    new_session_search_project: "搜尋專案...",
    new_session_no_projects: "沒有符合的專案",
    new_session_choose_project: "選擇其他目錄",
    new_session_create: "建立會話",
    new_session_working_in: "臨時會話",
    new_session_temporary_hint: "在臨時目錄中啟動，不加入任何專案",
    new_session_temporary_unavailable: "此執行環境不支援無專案的臨時工作階段",
    new_session_no_agents: "尚未新增 Agent，請進入配置中心新增。",
    new_session_add_agent: "新增 Agent",
    model_provider_label: "模型供應商",
    model_label: "模型",
    reasoning_depth: "思考深度",
    conversation_mode: "對話模式",
    agent_workbench: "Agent 工作台",
    runtime_unavailable: "執行環境無法使用",
    collapse_sidebar: "收合側邊欄",
    expand_sidebar: "展開側邊欄",
    resize_sidebar: "調整側邊欄寬度",
    go_back: "返回",
    go_forward: "前進",
    pair_mobile: "配對裝置",
    open_settings: "開啟設定",
    settings: "設定",
    undo_changes: "撤銷變更",
    general: "一般",
    general_description: "設定桌面端的預設行為。",
    close_behavior: "關閉 Vibex 時",
    close_behavior_description: "選擇關閉主視窗後讓 Vibex 繼續在系統匣中背景執行，還是直接結束。",
    network_proxy: "代理",
    network_proxy_description: "選擇 Vibex 存取網路的方式：Agent 請求、Git 與終端機命令、Agent 安裝與更新。",
    network_proxy_url: "代理 URL",
    network_proxy_url_description: "支援 http、https、socks5 和 socks5h 代理位址。",
    network_proxy_bypass: "繞過清單",
    network_proxy_bypass_description: "不走代理的主機。",
    network_proxy_test: "測試",
    network_proxy_test_description: "透過代理存取 Vibex 發佈來源，確認目前設定可用。",
    network_proxy_testing: "正在測試…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "使用自訂代理前請輸入代理位址。",
    network_proxy_invalid: "請輸入有效的 http(s) 或 socks5 代理位址。",
    direct: "直連",
    custom: "自訂",
    tray_open_vibex: "開啟 Vibex",
    tray_quit_vibex: "結束 Vibex",
    appearance: "外觀",
    appearance_description: "選擇 Vibex 的外觀。這些設定只儲存在此裝置上。",
    session_settings: "會話",
    session_settings_description: "設定 Agent 會話及活動內容的顯示方式。",
    theme: "主題",
    theme_description: "立即生效，並儲存在此裝置上。",
    light: "淺色",
    dark: "深色",
    light_theme: "淺色主題",
    light_theme_description: "當上方外觀為淺色時使用。",
    dark_theme: "深色主題",
    dark_theme_description: "當上方外觀為深色時使用。",
    system: "跟隨系統",
    system_default: "系統預設",
    language: "語言",
    language_description: "選擇此裝置的介面語言偏好。",
    english: "English",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "視窗縮放比例",
    window_scale_description: "調整此裝置上整個桌面介面的縮放比例。",
    decrease_window_scale: "縮小視窗介面",
    increase_window_scale: "放大視窗介面",
    interface_font: "介面字體",
    interface_font_description: "從本機已安裝字體中選擇，編輯器和終端字體保持不變。",
    system_ui: "系統介面字體",
    choose_interface_font: "選擇介面字體",
    interface_font_size: "介面字號",
    interface_font_size_description: "按像素設定介面基礎字號。",
    interface_font_weight: "介面字重",
    interface_font_weight_description: "設定介面基礎字重。",
    code_font: "程式碼字體",
    code_font_description: "套用到程式碼區塊、終端機和整合編輯器。",
    system_monospace: "系統等寬字體",
    choose_code_font: "選擇程式碼字體",
    code_font_size: "程式碼字號",
    code_font_size_description: "按像素設定程式碼渲染字號。",
    code_font_weight: "程式碼字重",
    code_font_weight_description: "設定程式碼渲染字重。",
    session_turn_preview_rail: "會話預覽條",
    session_turn_preview_rail_description: "在 Agent 會話中顯示左側對話輪次預覽條。",
    show_agent_generation_status: "Agent 生成狀態",
    show_agent_generation_status_description: "生成期間在輸入框上方顯示目前 Agent 階段、耗時、工具呼叫次數與 Token 速度。",
    session_content_width: "會話內容寬度",
    session_content_width_description: "控制會話訊息和下方輸入框的整體寬度。",
    session_content_width_narrow: "窄屏",
    session_content_width_standard: "標準",
    session_content_width_full: "全屏",
    reasoning_display_mode: "推理顯示方式",
    reasoning_display_mode_description: "選擇將即時推理固定在底部，或保留在會話時間線中。",
    reasoning_display_latest: "最新內容置底",
    reasoning_display_timeline: "顯示在時間線",
    reasoning_expanded_by_default: "預設展開推理",
    reasoning_expanded_by_default_description: "預設開啟推理內容；折疊內容仍可在對應列展開。",
    reasoning_expansion_mode: "推理展開方式",
    reasoning_expansion_mode_description: "選擇推理內容在生成過程中的展開方式：完整顯示不斷增長的內容，或用固定高度的視窗只保留最新的行。",
    reasoning_expansion_full: "全量渲染",
    reasoning_expansion_window: "視窗渲染",
    enhanced_command_execution_display: "命令卡片渲染",
    enhanced_command_execution_display_description: "將命令執行渲染為獨立詳情卡片；關閉後，命令會合入可折疊的工具活動顯示。",
    enhanced_file_operation_display: "檔案編輯卡片渲染",
    enhanced_file_operation_display_description: "將檔案編輯渲染為獨立差異卡片；關閉後，檔案編輯會合入可折疊的工具活動顯示。",
    auto_collapse_tool_calls: "自動折疊工具呼叫",
    auto_collapse_tool_calls_description: "Agent 工作時，將連續的工具呼叫折疊為一行摘要；展開後即可查看每次呼叫。",
    decrease_font_size: "縮小字體",
    increase_font_size: "放大字體",
    decrease_font_weight: "減小字重",
    increase_font_weight: "增大字重",
    command_palette_open: "全域搜尋",
    command_palette_placeholder: "搜尋會話、Agent、設定項目與快捷操作",
    command_palette_recent: "最近會話",
    command_palette_sessions: "會話",
    command_palette_agents: "Agent",
    command_palette_agent_config_hint: "開啟配置中心",
    command_palette_settings: "設定",
    command_palette_actions: "快捷操作",
    command_palette_no_results: "沒有符合的會話、Agent、設定項目或快捷操作",
    command_palette_loading: "正在建立會話內容索引…",
    command_palette_hint: "↑↓ 選擇 · ↵ 開啟 · Esc 關閉",
    command_palette_close: "關閉搜尋",
    sidebar_new_session: "建立會話",
    sidebar_providers: "配置中心",
    sidebar_projects: "專案",
    sidebar_no_matching_sessions: "沒有符合的會話",
    sidebar_new_project: "新建專案",
    sidebar_import_sessions: "匯入會話",
    sidebar_no_sessions: "暫無會話",
    sidebar_delete_project: "刪除專案",
    sidebar_collapse_all: "折疊全部會話",
    sidebar_restore: "恢復會話狀態",
    sidebar_batch: "批量處理會話",
    sidebar_exit_batch: "退出批量處理",
    sidebar_select_all: "全選會話",
    sidebar_clear: "清空選擇",
    sidebar_delete_selected: "刪除所選",
    sidebar_archive_selected: "封存所選",
    sidebar_pin: "置頂",
    sidebar_unpin: "取消置頂",
    sidebar_pinned: "已置頂",
    sidebar_rename: "重新命名",
    sidebar_delete: "刪除",
    sidebar_rename_placeholder: "會話標題",
    sidebar_rename_empty: "請輸入會話標題。",
    sidebar_rename_failed: "重新命名失敗。",
    sidebar_cancel: "取消",
    sidebar_confirm_delete_session: "刪除會話？",
    sidebar_confirm_delete_project: "刪除專案？",
    sidebar_group_stem: "會話組",
    sidebar_group_rename_placeholder: "會話組名稱",
    sidebar_group_rename_empty: "請輸入會話組名稱。",
    sidebar_group_new_from_selection: "新增會話組",
    sidebar_group_add_to: "加入會話組",
    sidebar_group_remove_from: "移出會話組",
    sidebar_group_dissolve: "解散會話組",
    sidebar_group_auto_continue: "自動繼續（組內全部會話）",
    sidebar_group_merge_panes: "合併面板",
    sidebar_group_split_pane: "分割畫面",
    sidebar_group_confirm_delete: "刪除會話組？",
    sidebar_group_other_worktree: "會話組只能包含同一個 Worktree 下的會話。",
    sidebar_state_pending: "待處理",
    sidebar_needs_input: "等待你的確認或輸入",
    sidebar_state_initializing: "初始化",
    sidebar_state_error: "錯誤",
    sidebar_state_archived: "已封存",
    sidebar_yesterday: "昨天",
};

static STRINGS_JA: Strings = Strings {
    locale: ResolvedLocale::Ja,
    sessions: "セッション",
    workbench: "作業台",
    preview: "プレビュー",
    files_git: "ファイルとGit",
    loading_runtime: "ローカルランタイムの起動",
    runtime_ready: "ローカルランタイムの準備完了",
    runtime_using: "使用する",
    runtime_waiting: "に切り替えるのを待っています",
    runtime_preparing: "準備中",
    runtime_still_using: "まだ使用中",
    runtime_use_current: "電流を使用",
    retry: "再試行",
    no_workspace: "ワークスペースが選択されていません",
    open_workspace: "ワークスペースを開く",
    no_preview: "プレビューなし",
    no_workspace_files: "ワークスペースファイルがありません",
    message_agent: "コマンドまたはクイックフレーズの場合は「/」を入力し、ファイルおよびセッションを参照するかエージェントに委任するには「@」を入力し、スキルの場合は「$」を入力し、履歴から入力するには「↑/↓」を入力します。",
    agent_loading_session: "セッションを読み込み中...",
    agent_start_conversation: "会話を始める",
    agent_select_session: "セッションを作成または選択する",
    agent_timeline_description: "権限のあるタイムラインとライブ ランタイム イベントがここに表示されます。",
    agent_process_events: "プロセスイベント",
    agent_worked_for: "のために働いた",
    agent_turn_loading: "このターンを読み込んでいます...",
    agent_pending_response: "考え中...",
    agent_waiting_confirmation: "確認を待っています...",
    agent_expand_process: "推論を拡張する",
    agent_collapse_process: "論理の崩壊",
    agent_show_full_message: "メッセージ全文を表示",
    agent_show_less_message: "表示を少なくする",
    new_session_description: "プロジェクト ディレクトリまたは一時ワークスペースから新しいセッションを作成する",
    new_session_prompt_placeholder: "タスクを説明するか、コマンドの場合は「/」、ファイルの場合は「@」、スキルの場合は「$」を入力します。",
    new_session_project_label: "プロジェクトディレクトリ",
    new_session_project_placeholder: "オプション: プロジェクト ディレクトリ パスを入力または貼り付けます",
    new_session_search_project: "プロジェクトを検索...",
    new_session_no_projects: "一致するプロジェクトはありません",
    new_session_choose_project: "別のディレクトリを選択してください",
    new_session_create: "セッションの作成",
    new_session_working_in: "一時セッション",
    new_session_temporary_hint: "プロジェクトなしで一時ディレクトリで開始します",
    new_session_temporary_unavailable: "このランタイムはプロジェクトなしではセッションを開始できません",
    new_session_no_agents: "エージェントは追加されていません。構成センターを開いて追加します。",
    new_session_add_agent: "エージェントの追加",
    model_provider_label: "モデルプロバイダー",
    model_label: "モデル",
    reasoning_depth: "思考の深さ",
    conversation_mode: "会話モード",
    agent_workbench: "エージェントワークベンチ",
    runtime_unavailable: "ランタイムが使用不可",
    collapse_sidebar: "サイドバーを折りたたむ",
    expand_sidebar: "サイドバーを展開する",
    resize_sidebar: "サイドバーのサイズを変更する",
    go_back: "戻る",
    go_forward: "前進してください",
    pair_mobile: "デバイスをペアリング",
    open_settings: "設定を開く",
    settings: "設定",
    undo_changes: "変更を元に戻す",
    general: "一般",
    general_description: "デスクトップ シェルのデフォルトの動作を構成します。",
    close_behavior: "Vibexを閉じるとき",
    close_behavior_description: "メイン ウィンドウを閉じても Vibex がシステム トレイで実行されたままになるか、終了するかを選択します。",
    network_proxy: "プロキシ",
    network_proxy_description: "Vibex がネットワークに到達する方法を選択します: エージェントのリクエスト、Git およびターミナル コマンド、エージェントのインストール、およびアップデート。",
    network_proxy_url: "プロキシURL",
    network_proxy_url_description: "http、https、socks5、socks5h のプロキシ アドレスをサポートします。",
    network_proxy_bypass: "バイパスリスト",
    network_proxy_bypass_description: "プロキシをスキップするホスト。",
    network_proxy_test: "テスト",
    network_proxy_test_description: "プロキシ経由で Vibex リリース フィードにアクセスし、構成が機能していることを確認します。",
    network_proxy_testing: "テスト中…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "カスタム プロキシを使用するには、プロキシ アドレスを入力します。",
    network_proxy_invalid: "有効な http(s) または Socks5 プロキシ アドレスを入力します。",
    direct: "直接",
    custom: "カスタム",
    tray_open_vibex: "オープンバイベックス",
    tray_quit_vibex: "バイベックスをやめる",
    appearance: "外観",
    appearance_description: "Vibex の外観を選択します。これらの設定はこのデバイスに残ります。",
    session_settings: "セッション",
    session_settings_description: "エージェントのセッションとアクティビティの表示方法を構成します。",
    theme: "テーマ",
    theme_description: "すぐに適用され、このデバイス上でローカルに保持されます。",
    light: "ライト",
    dark: "暗い",
    light_theme: "ライトテーマ",
    light_theme_description: "上の外観が光に解決されるたびに使用されます。",
    dark_theme: "ダークテーマ",
    dark_theme_description: "上の外観が暗く解決されるたびに使用されます。",
    system: "システム",
    system_default: "システムのデフォルト",
    language: "言語",
    language_description: "このデバイスの表示言語設定を選択します。",
    english: "英語",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "ウィンドウスケール",
    window_scale_description: "このデバイス上のデスクトップ インターフェイス全体をスケーリングします。",
    decrease_window_scale: "ウィンドウスケールを小さくする",
    increase_window_scale: "ウィンドウスケールを大きくする",
    interface_font: "インターフェースフォント",
    interface_font_description: "このデバイスにインストールされているフォントから選択します。エディターと端末のフォントは変更されません。",
    system_ui: "システムUI",
    choose_interface_font: "インターフェイスのフォントを選択してください",
    interface_font_size: "インターフェースのフォントサイズ",
    interface_font_size_description: "基本 UI フォント サイズをピクセル単位で設定します。",
    interface_font_weight: "インターフェースのフォントウェイト",
    interface_font_weight_description: "基本の UI フォントの太さを設定します。",
    code_font: "コードフォント",
    code_font_description: "コード ブロック、ターミナル サーフェス、および統合エディターに適用されます。",
    system_monospace: "システム等空間",
    choose_code_font: "コードフォントを選択してください",
    code_font_size: "コードのフォントサイズ",
    code_font_size_description: "コードレンダリングのフォントサイズをピクセル単位で設定します。",
    code_font_weight: "コードのフォントの太さ",
    code_font_weight_description: "コードレンダリングのフォントの太さを設定します。",
    session_turn_preview_rail: "セッションプレビューレール",
    session_turn_preview_rail_description: "エージェント セッション内で左端の会話ターン プレビューを表示します。",
    show_agent_generation_status: "エージェントの生成ステータス",
    show_agent_generation_status_description: "現在のエージェントフェーズ、経過時間、ツール呼び出し、生成中のコンポーザーの上のトークン速度を表示します。",
    session_content_width: "セッションコンテンツの幅",
    session_content_width_description: "セッションメッセージとコンポーザーの共有幅を制御します。",
    session_content_width_narrow: "狭い",
    session_content_width_standard: "標準",
    session_content_width_full: "全幅",
    reasoning_display_mode: "推理表示",
    reasoning_display_mode_description: "ライブ推論を下部に残すか、会話のタイムラインに残すかを選択します。",
    reasoning_display_latest: "最新は一番下にあります",
    reasoning_display_timeline: "タイムライン内",
    reasoning_expanded_by_default: "デフォルトで推論を拡張する",
    reasoning_expanded_by_default_description: "デフォルトで推論コンテンツを開きます。折りたたまれたコンテンツはいつでもその行から展開できます。",
    reasoning_expansion_mode: "推論の展開",
    reasoning_expansion_mode_description: "エージェントがまだ考えている間に考えをどのように描画するかを選択します。成長に合わせてテキスト全体を表示するか、最新の行のみを表示し続ける固定高のウィンドウを表示します。",
    reasoning_expansion_full: "フルレンダリング",
    reasoning_expansion_window: "ウィンドウのレンダリング",
    enhanced_command_execution_display: "コマンドカードのレンダリング",
    enhanced_command_execution_display_description: "コマンドの実行をスタンドアロンの詳細カードとしてレンダリングします。オフの場合、それらは折りたたみ可能なツールのアクティビティ表示に含まれます。",
    enhanced_file_operation_display: "ファイル編集カードのレンダリング",
    enhanced_file_operation_display_description: "ファイル編集をスタンドアロンの差分カードとしてレンダリングします。オフの場合、それらは折りたたみ可能なツールのアクティビティ表示に含まれます。",
    auto_collapse_tool_calls: "ツール呼び出しを自動で折りたたむ",
    auto_collapse_tool_calls_description: "Agent の実行中、連続するツール呼び出しを 1 行の概要に折りたたみます。展開すると各呼び出しを確認できます。",
    decrease_font_size: "フォントサイズを小さくする",
    increase_font_size: "フォントサイズを大きくする",
    decrease_font_weight: "フォントの太さを減らす",
    increase_font_weight: "フォントの太さを増やす",
    command_palette_open: "グローバル検索",
    command_palette_placeholder: "セッション、エージェント、設定、およびアクションを検索します",
    command_palette_recent: "最近のセッション",
    command_palette_sessions: "セッション",
    command_palette_agents: "エージェント",
    command_palette_agent_config_hint: "構成センターで開く",
    command_palette_settings: "設定",
    command_palette_actions: "クイックアクション",
    command_palette_no_results: "一致するセッション、エージェント、設定、またはアクションがありません",
    command_palette_loading: "セッションコンテンツのインデックス作成中…",
    command_palette_hint: "↑↓ で移動します · ↵ で開きます · Esc で閉じます",
    command_palette_close: "検索を閉じる",
    sidebar_new_session: "新しいチャット",
    sidebar_providers: "構成センター",
    sidebar_projects: "プロジェクト",
    sidebar_no_matching_sessions: "一致するセッションがありません",
    sidebar_new_project: "新しいプロジェクト",
    sidebar_import_sessions: "セッションのインポート",
    sidebar_no_sessions: "セッションなし",
    sidebar_delete_project: "プロジェクトの削除",
    sidebar_collapse_all: "すべてのセッションを折りたたむ",
    sidebar_restore: "セッションを復元する",
    sidebar_batch: "バッチセッション",
    sidebar_exit_batch: "バッチモードを終了する",
    sidebar_select_all: "すべて選択",
    sidebar_clear: "クリア",
    sidebar_delete_selected: "選択したものを削除",
    sidebar_archive_selected: "アーカイブが選択されました",
    sidebar_pin: "ピン",
    sidebar_unpin: "固定を解除する",
    sidebar_pinned: "固定された",
    sidebar_rename: "名前の変更",
    sidebar_delete: "削除",
    sidebar_rename_placeholder: "セッションタイトル",
    sidebar_rename_empty: "セッションのタイトルを入力します。",
    sidebar_rename_failed: "名前の変更に失敗しました。",
    sidebar_cancel: "キャンセル",
    sidebar_confirm_delete_session: "セッションを削除しますか?",
    sidebar_confirm_delete_project: "プロジェクトを削除しますか?",
    sidebar_group_stem: "セッショングループ",
    sidebar_group_rename_placeholder: "セッショングループ名",
    sidebar_group_rename_empty: "セッショングループ名を入力します。",
    sidebar_group_new_from_selection: "新しいセッショングループ",
    sidebar_group_add_to: "セッショングループに追加",
    sidebar_group_remove_from: "セッショングループから削除",
    sidebar_group_dissolve: "セッショングループを解散する",
    sidebar_group_auto_continue: "自動継続 (すべてのセッション)",
    sidebar_group_merge_panes: "ペインを結合する",
    sidebar_group_split_pane: "分割ペイン",
    sidebar_group_confirm_delete: "セッショングループを削除しますか?",
    sidebar_group_other_worktree: "セッション グループは、1 つのワークツリーからのセッションのみを保持できます。",
    sidebar_state_pending: "保留中",
    sidebar_needs_input: "あなたの承認または入力を待っています",
    sidebar_state_initializing: "初期化",
    sidebar_state_error: "エラー",
    sidebar_state_archived: "アーカイブ済み",
    sidebar_yesterday: "昨日",
};

static STRINGS_KO: Strings = Strings {
    locale: ResolvedLocale::Ko,
    sessions: "세션",
    workbench: "작업대",
    preview: "미리보기",
    files_git: "파일 및 힘내",
    loading_runtime: "로컬 런타임 시작",
    runtime_ready: "로컬 런타임 준비됨",
    runtime_using: "사용",
    runtime_waiting: "다음으로 전환 대기 중",
    runtime_preparing: "준비 중",
    runtime_still_using: "아직 사용 중",
    runtime_use_current: "현재 사용",
    retry: "재시도",
    no_workspace: "선택한 작업공간이 없습니다.",
    open_workspace: "작업공간 열기",
    no_preview: "미리보기 없음",
    no_workspace_files: "작업공간 파일 없음",
    message_agent: "명령 또는 빠른 문구의 경우 /를 입력하고, 파일 및 세션을 참조하거나 에이전트에 위임하려면 @를 입력하고, 기술의 경우 $를 입력하고, 기록에서 채우려면 ↑/↓를 입력하세요.",
    agent_loading_session: "세션 로드 중...",
    agent_start_conversation: "대화 시작",
    agent_select_session: "세션 생성 또는 선택",
    agent_timeline_description: "신뢰할 수 있는 타임라인과 실시간 런타임 이벤트가 여기에 표시됩니다.",
    agent_process_events: "프로세스 이벤트",
    agent_worked_for: "일한",
    agent_turn_loading: "이번 차례 로드 중...",
    agent_pending_response: "생각하다...",
    agent_waiting_confirmation: "확인을 기다리는 중...",
    agent_expand_process: "추론 확장",
    agent_collapse_process: "추론 축소",
    agent_show_full_message: "전체 메시지 표시",
    agent_show_less_message: "간략히 보기",
    new_session_description: "프로젝트 디렉토리 또는 임시 작업공간에서 새로운 세션 생성",
    new_session_prompt_placeholder: "작업을 설명하거나 명령의 경우 /, 파일의 경우 @, 기술의 경우 $를 입력하세요.",
    new_session_project_label: "프로젝트 디렉토리",
    new_session_project_placeholder: "선택사항: 프로젝트 디렉터리 경로를 입력하거나 붙여넣습니다.",
    new_session_search_project: "프로젝트 검색...",
    new_session_no_projects: "일치하는 프로젝트가 없습니다.",
    new_session_choose_project: "다른 디렉토리를 선택하세요",
    new_session_create: "세션 생성",
    new_session_working_in: "임시 세션",
    new_session_temporary_hint: "프로젝트 없이 임시 디렉터리에서 시작합니다.",
    new_session_temporary_unavailable: "이 런타임은 프로젝트 없이 세션을 시작할 수 없습니다.",
    new_session_no_agents: "추가된 에이전트가 없습니다. 구성 센터를 열어 추가하세요.",
    new_session_add_agent: "에이전트 추가",
    model_provider_label: "모델 제공자",
    model_label: "모델",
    reasoning_depth: "사고의 깊이",
    conversation_mode: "대화 모드",
    agent_workbench: "에이전트 워크벤치",
    runtime_unavailable: "런타임을 사용할 수 없음",
    collapse_sidebar: "사이드바 접기",
    expand_sidebar: "사이드바 확장",
    resize_sidebar: "사이드바 크기 조정",
    go_back: "돌아가기",
    go_forward: "앞으로 나아가다",
    pair_mobile: "기기 페어링",
    open_settings: "설정 열기",
    settings: "설정",
    undo_changes: "변경사항 취소",
    general: "일반",
    general_description: "데스크탑 셸의 기본 동작을 구성합니다.",
    close_behavior: "바이벡스를 종료할 때",
    close_behavior_description: "메인 창을 닫아도 Vibex가 시스템 트레이에서 계속 실행되는지 아니면 종료되는지 선택하세요.",
    network_proxy: "프록시",
    network_proxy_description: "Vibex가 네트워크에 도달하는 방법(에이전트 요청, Git 및 터미널 명령, 에이전트 설치 및 업데이트)을 선택하세요.",
    network_proxy_url: "프록시 URL",
    network_proxy_url_description: "http, https, 양말5 및 양말5h 프록시 주소를 지원합니다.",
    network_proxy_bypass: "우회 목록",
    network_proxy_bypass_description: "프록시를 건너뛰는 호스트.",
    network_proxy_test: "테스트",
    network_proxy_test_description: "프록시를 통해 Vibex 릴리스 피드에 접속하여 구성이 작동하는지 확인하세요.",
    network_proxy_testing: "테스트 중…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "사용자 정의 프록시를 사용하려면 프록시 주소를 입력하세요.",
    network_proxy_invalid: "유효한 http(s) 또는 sock5 프록시 주소를 입력하세요.",
    direct: "직접",
    custom: "맞춤",
    tray_open_vibex: "바이벡스 열기",
    tray_quit_vibex: "바이벡스를 종료하세요",
    appearance: "외관",
    appearance_description: "Vibex의 모양을 선택하세요. 이러한 설정은 이 기기에 유지됩니다.",
    session_settings: "세션",
    session_settings_description: "에이전트 세션 및 활동이 표시되는 방식을 구성합니다.",
    theme: "테마",
    theme_description: "즉시 적용되고 이 장치에 로컬로 유지됩니다.",
    light: "빛",
    dark: "어둠",
    light_theme: "밝은 테마",
    light_theme_description: "위의 모습이 빛으로 바뀔 때마다 사용됩니다.",
    dark_theme: "어두운 테마",
    dark_theme_description: "위의 모양이 어두워질 때마다 사용됩니다.",
    system: "시스템",
    system_default: "시스템 기본값",
    language: "언어",
    language_description: "이 장치의 표시 언어 기본 설정을 선택하세요.",
    english: "영어",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "창 규모",
    window_scale_description: "이 장치의 전체 데스크톱 인터페이스를 확장합니다.",
    decrease_window_scale: "창 크기 줄이기",
    increase_window_scale: "창 크기 늘리기",
    interface_font: "인터페이스 글꼴",
    interface_font_description: "이 장치에 설치된 글꼴 중에서 선택하세요. 편집기 및 터미널 글꼴은 변경되지 않습니다.",
    system_ui: "시스템 UI",
    choose_interface_font: "인터페이스 글꼴 선택",
    interface_font_size: "인터페이스 글꼴 크기",
    interface_font_size_description: "기본 UI 글꼴 크기를 픽셀 단위로 설정합니다.",
    interface_font_weight: "인터페이스 글꼴 두께",
    interface_font_weight_description: "기본 UI 글꼴 두께를 설정합니다.",
    code_font: "코드 글꼴",
    code_font_description: "코드 블록, 터미널 표면 및 통합 편집기에 적용됩니다.",
    system_monospace: "시스템 고정폭",
    choose_code_font: "코드 글꼴 선택",
    code_font_size: "코드 글꼴 크기",
    code_font_size_description: "코드 렌더링 글꼴 크기를 픽셀 단위로 설정합니다.",
    code_font_weight: "코드 글꼴 두께",
    code_font_weight_description: "코드 렌더링 글꼴 두께를 설정합니다.",
    session_turn_preview_rail: "세션 미리보기 레일",
    session_turn_preview_rail_description: "에이전트 세션 내에서 왼쪽 가장자리 대화 차례 미리보기를 표시합니다.",
    show_agent_generation_status: "에이전트 생성 상태",
    show_agent_generation_status_description: "생성하는 동안 작성기 위에 현재 에이전트 단계, 경과 시간, 도구 호출 및 토큰 속도를 표시합니다.",
    session_content_width: "세션 콘텐츠 너비",
    session_content_width_description: "세션 메시지와 작성기의 공유 너비를 제어합니다.",
    session_content_width_narrow: "좁다",
    session_content_width_standard: "표준",
    session_content_width_full: "전폭",
    reasoning_display_mode: "추론 디스플레이",
    reasoning_display_mode_description: "실시간 추론을 하단에 유지할지 아니면 대화 타임라인에 유지할지 선택하세요.",
    reasoning_display_latest: "최신은 맨 아래",
    reasoning_display_timeline: "타임라인에서",
    reasoning_expanded_by_default: "기본적으로 추론 확장",
    reasoning_expanded_by_default_description: "기본적으로 추론 콘텐츠를 공개합니다. 접힌 콘텐츠는 항상 해당 행에서 확장될 수 있습니다.",
    reasoning_expansion_mode: "추론 확장",
    reasoning_expansion_mode_description: "에이전트가 계속 생각하는 동안 생각이 그려지는 방식을 선택하세요. 전체 텍스트가 늘어나면서 표시되거나, 최신 행만 표시되는 고정 높이 창 중에서 선택할 수 있습니다.",
    reasoning_expansion_full: "전체 렌더링",
    reasoning_expansion_window: "창 렌더링",
    enhanced_command_execution_display: "명령 카드 렌더링",
    enhanced_command_execution_display_description: "명령 실행을 독립형 세부 카드로 렌더링합니다. 꺼져 있으면 축소 가능한 도구 활동 표시에 포함됩니다.",
    enhanced_file_operation_display: "파일 편집 카드 렌더링",
    enhanced_file_operation_display_description: "파일 편집 내용을 독립형 diff 카드로 렌더링합니다. 꺼져 있으면 축소 가능한 도구 활동 표시에 포함됩니다.",
    auto_collapse_tool_calls: "도구 호출 자동 접기",
    auto_collapse_tool_calls_description: "Agent가 작업하는 동안 연속된 도구 호출을 한 줄 요약으로 접습니다. 펼치면 각 호출을 볼 수 있습니다.",
    decrease_font_size: "글꼴 크기 줄이기",
    increase_font_size: "글꼴 크기 늘리기",
    decrease_font_weight: "글꼴 무게 줄이기",
    increase_font_weight: "글꼴 두께 늘리기",
    command_palette_open: "글로벌 검색",
    command_palette_placeholder: "세션, 상담원, 설정, 작업 검색",
    command_palette_recent: "최근 세션",
    command_palette_sessions: "세션",
    command_palette_agents: "에이전트",
    command_palette_agent_config_hint: "구성 센터에서 열기",
    command_palette_settings: "설정",
    command_palette_actions: "빠른 작업",
    command_palette_no_results: "일치하는 세션, 에이전트, 설정 또는 작업이 없습니다.",
    command_palette_loading: "세션 콘텐츠 색인을 생성하는 중…",
    command_palette_hint: "탐색하려면 ↑↓ · 열려면 ↵ · 닫으려면 Esc",
    command_palette_close: "검색 닫기",
    sidebar_new_session: "새 채팅",
    sidebar_providers: "구성 센터",
    sidebar_projects: "프로젝트",
    sidebar_no_matching_sessions: "일치하는 세션이 없습니다.",
    sidebar_new_project: "새 프로젝트",
    sidebar_import_sessions: "세션 가져오기",
    sidebar_no_sessions: "세션 없음",
    sidebar_delete_project: "프로젝트 삭제",
    sidebar_collapse_all: "모든 세션 축소",
    sidebar_restore: "세션 복원",
    sidebar_batch: "일괄 세션",
    sidebar_exit_batch: "일괄 모드 종료",
    sidebar_select_all: "모두 선택",
    sidebar_clear: "지우기",
    sidebar_delete_selected: "선택 항목 삭제",
    sidebar_archive_selected: "선택한 아카이브",
    sidebar_pin: "핀",
    sidebar_unpin: "고정 해제",
    sidebar_pinned: "고정됨",
    sidebar_rename: "이름 바꾸기",
    sidebar_delete: "삭제",
    sidebar_rename_placeholder: "세션 제목",
    sidebar_rename_empty: "세션 제목을 입력하세요.",
    sidebar_rename_failed: "이름을 바꾸지 못했습니다.",
    sidebar_cancel: "취소",
    sidebar_confirm_delete_session: "세션을 삭제하시겠습니까?",
    sidebar_confirm_delete_project: "프로젝트를 삭제하시겠습니까?",
    sidebar_group_stem: "세션 그룹",
    sidebar_group_rename_placeholder: "세션 그룹 이름",
    sidebar_group_rename_empty: "세션 그룹 이름을 입력하세요.",
    sidebar_group_new_from_selection: "새 세션 그룹",
    sidebar_group_add_to: "세션 그룹에 추가",
    sidebar_group_remove_from: "세션 그룹에서 제거",
    sidebar_group_dissolve: "세션 그룹 해제",
    sidebar_group_auto_continue: "자동 계속(모든 세션)",
    sidebar_group_merge_panes: "창 병합",
    sidebar_group_split_pane: "분할 창",
    sidebar_group_confirm_delete: "세션 그룹을 삭제하시겠습니까?",
    sidebar_group_other_worktree: "세션 그룹은 하나의 Worktree의 세션만 보유할 수 있습니다.",
    sidebar_state_pending: "보류 중",
    sidebar_needs_input: "귀하의 승인이나 의견을 기다리는 중",
    sidebar_state_initializing: "초기화",
    sidebar_state_error: "오류",
    sidebar_state_archived: "보관됨",
    sidebar_yesterday: "어제",
};

static STRINGS_DE: Strings = Strings {
    locale: ResolvedLocale::De,
    sessions: "Sitzungen",
    workbench: "Werkbank",
    preview: "Vorschau",
    files_git: "Dateien & Git",
    loading_runtime: "Lokale Laufzeit starten",
    runtime_ready: "Lokale Laufzeit bereit",
    runtime_using: "Benutzen",
    runtime_waiting: "Ich warte darauf, zu wechseln",
    runtime_preparing: "Vorbereiten",
    runtime_still_using: "Wird immer noch verwendet",
    runtime_use_current: "Strom verwenden",
    retry: "Versuchen Sie es noch einmal",
    no_workspace: "Kein Arbeitsbereich ausgewählt",
    open_workspace: "Öffnen Sie einen Arbeitsbereich",
    no_preview: "Keine Vorschau",
    no_workspace_files: "Keine Arbeitsbereichsdateien",
    message_agent: "Geben Sie / für Befehle oder Kurzphrasen ein, @ zum Referenzieren von Dateien und Sitzungen oder zum Delegieren an einen Agenten, $ für Fertigkeiten und ↑/↓ zum Ausfüllen aus dem Verlauf",
    agent_loading_session: "Sitzung wird geladen...",
    agent_start_conversation: "Beginnen Sie ein Gespräch",
    agent_select_session: "Erstellen Sie eine Sitzung oder wählen Sie sie aus",
    agent_timeline_description: "Hier werden die maßgebliche Zeitleiste und Live-Laufzeitereignisse angezeigt.",
    agent_process_events: "Prozessereignisse",
    agent_worked_for: "Gearbeitet für",
    agent_turn_loading: "Diese Runde wird geladen...",
    agent_pending_response: "Denken...",
    agent_waiting_confirmation: "Warte auf Bestätigung...",
    agent_expand_process: "Erweitern Sie die Argumentation",
    agent_collapse_process: "Argumentation zusammenbrechen",
    agent_show_full_message: "Vollständige Nachricht anzeigen",
    agent_show_less_message: "Weniger anzeigen",
    new_session_description: "Erstellen Sie eine neue Sitzung aus einem Projektverzeichnis oder einem temporären Arbeitsbereich",
    new_session_prompt_placeholder: "Beschreiben Sie eine Aufgabe oder geben Sie / für Befehle, @ für Dateien und $ für Fähigkeiten ein",
    new_session_project_label: "Projektverzeichnis",
    new_session_project_placeholder: "Optional: Geben Sie einen Projektverzeichnispfad ein oder fügen Sie ihn ein",
    new_session_search_project: "Projekte suchen...",
    new_session_no_projects: "Keine passenden Projekte",
    new_session_choose_project: "Wählen Sie ein anderes Verzeichnis",
    new_session_create: "Sitzung erstellen",
    new_session_working_in: "Temporäre Sitzung",
    new_session_temporary_hint: "Startet in einem temporären Verzeichnis ohne Projekt",
    new_session_temporary_unavailable: "Diese Laufzeit kann keine Sitzung ohne ein Projekt starten",
    new_session_no_agents: "Es wurde kein Agent hinzugefügt. Öffnen Sie das Config Center, um eines hinzuzufügen.",
    new_session_add_agent: "Agent hinzufügen",
    model_provider_label: "Modellanbieter",
    model_label: "Modell",
    reasoning_depth: "Tiefe des Denkens",
    conversation_mode: "Konversationsmodus",
    agent_workbench: "Agenten-Workbench",
    runtime_unavailable: "Laufzeit nicht verfügbar",
    collapse_sidebar: "Seitenleiste einklappen",
    expand_sidebar: "Seitenleiste erweitern",
    resize_sidebar: "Größe der Seitenleiste ändern",
    go_back: "Geh zurück",
    go_forward: "Gehen Sie vorwärts",
    pair_mobile: "Gerät koppeln",
    open_settings: "Einstellungen öffnen",
    settings: "Einstellungen",
    undo_changes: "Änderungen rückgängig machen",
    general: "Allgemein",
    general_description: "Konfigurieren Sie das Standardverhalten für die Desktop-Shell.",
    close_behavior: "Beim Schließen von Vibex",
    close_behavior_description: "Wählen Sie, ob beim Schließen des Hauptfensters Vibex in der Taskleiste weiter ausgeführt oder beendet werden soll.",
    network_proxy: "Stellvertreter",
    network_proxy_description: "Wählen Sie aus, wie Vibex das Netzwerk erreicht: Agentenanfragen, Git- und Terminalbefehle, Agenteninstallationen und Updates.",
    network_proxy_url: "Proxy-URL",
    network_proxy_url_description: "Unterstützt HTTP-, https-, SOCKS5- und SOCKS5H-Proxy-Adressen.",
    network_proxy_bypass: "Bypass-Liste",
    network_proxy_bypass_description: "Hosts, die den Proxy überspringen.",
    network_proxy_test: "Testen",
    network_proxy_test_description: "Erreichen Sie den Vibex-Release-Feed über den Proxy, um zu bestätigen, dass die Konfiguration funktioniert.",
    network_proxy_testing: "Testen…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "Geben Sie eine Proxy-Adresse ein, um einen benutzerdefinierten Proxy zu verwenden.",
    network_proxy_invalid: "Geben Sie eine gültige HTTP(s)- oder Socks5-Proxy-Adresse ein.",
    direct: "Direkt",
    custom: "Benutzerdefiniert",
    tray_open_vibex: "Öffnen Sie Vibex",
    tray_quit_vibex: "Beenden Sie Vibex",
    appearance: "Aussehen",
    appearance_description: "Wählen Sie, wie Vibex aussehen soll. Diese Einstellungen bleiben auf diesem Gerät.",
    session_settings: "Sitzung",
    session_settings_description: "Konfigurieren Sie, wie Agentensitzungen und -aktivitäten angezeigt werden.",
    theme: "Thema",
    theme_description: "Wird sofort angewendet und bleibt lokal auf diesem Gerät bestehen.",
    light: "Licht",
    dark: "Dunkel",
    light_theme: "Lichtthema",
    light_theme_description: "Wird immer dann verwendet, wenn sich die obige Erscheinung in Licht auflöst.",
    dark_theme: "Dunkles Thema",
    dark_theme_description: "Wird immer dann verwendet, wenn das obige Erscheinungsbild dunkel wird.",
    system: "System",
    system_default: "Systemstandard",
    language: "Sprache",
    language_description: "Wählen Sie die bevorzugte Anzeigesprache für dieses Gerät aus.",
    english: "Englisch",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "Fenstermaßstab",
    window_scale_description: "Skaliert die gesamte Desktop-Oberfläche auf diesem Gerät.",
    decrease_window_scale: "Fenstermaßstab verkleinern",
    increase_window_scale: "Fenstermaßstab vergrößern",
    interface_font: "Schnittstellenschriftart",
    interface_font_description: "Wählen Sie aus den auf diesem Gerät installierten Schriftarten. Editor- und Terminal-Schriftarten bleiben unverändert.",
    system_ui: "System-Benutzeroberfläche",
    choose_interface_font: "Wählen Sie die Schriftart der Benutzeroberfläche",
    interface_font_size: "Schriftgröße der Benutzeroberfläche",
    interface_font_size_description: "Legt die Basisschriftgröße der Benutzeroberfläche in Pixel fest.",
    interface_font_weight: "Schriftstärke der Benutzeroberfläche",
    interface_font_weight_description: "Legt die Basisschriftstärke der Benutzeroberfläche fest.",
    code_font: "Codeschriftart",
    code_font_description: "Gilt für Codeblöcke, Terminaloberflächen und den integrierten Editor.",
    system_monospace: "System-Monospace",
    choose_code_font: "Wählen Sie die Codeschriftart",
    code_font_size: "Code-Schriftgröße",
    code_font_size_description: "Legt die Schriftgröße für die Codewiedergabe in Pixel fest.",
    code_font_weight: "Code-Schriftstärke",
    code_font_weight_description: "Legt die Schriftstärke für die Codewiedergabe fest.",
    session_turn_preview_rail: "Sitzungsvorschauleiste",
    session_turn_preview_rail_description: "Zeigt die Vorschau der Konversationsrunde am linken Rand in Agentensitzungen an.",
    show_agent_generation_status: "Status der Agentengenerierung",
    show_agent_generation_status_description: "Zeigen Sie beim Generieren die aktuelle Agentenphase, die verstrichene Zeit, die Tool-Aufrufe und die Token-Geschwindigkeit über dem Composer an.",
    session_content_width: "Breite des Sitzungsinhalts",
    session_content_width_description: "Steuert die gemeinsame Breite von Sitzungsnachrichten und dem Composer.",
    session_content_width_narrow: "Schmal",
    session_content_width_standard: "Standard",
    session_content_width_full: "Volle Breite",
    reasoning_display_mode: "Argumentationsanzeige",
    reasoning_display_mode_description: "Wählen Sie, ob Live-Argumentation unten oder in der Konversations-Timeline bleibt.",
    reasoning_display_latest: "Neueste unten",
    reasoning_display_timeline: "In der Zeitleiste",
    reasoning_expanded_by_default: "Erweitern Sie die Argumentation standardmäßig",
    reasoning_expanded_by_default_description: "Standardmäßig offene Argumentationsinhalte; Reduzierter Inhalt kann jederzeit von seiner Zeile aus erweitert werden.",
    reasoning_expansion_mode: "Argumentationserweiterung",
    reasoning_expansion_mode_description: "Wählen Sie, wie ein Gedanke gezeichnet wird, während der Agent noch denkt: der gesamte Text, während er wächst, oder ein Fenster mit fester Höhe, das nur die neuesten Zeilen im Blick behält.",
    reasoning_expansion_full: "Vollständige Darstellung",
    reasoning_expansion_window: "Fensterrendering",
    enhanced_command_execution_display: "Befehlskarten-Rendering",
    enhanced_command_execution_display_description: "Rendern Sie Befehlsausführungen als eigenständige Detailkarten. Wenn diese Option deaktiviert ist, werden sie in die zusammenklappbare Werkzeugaktivitätsanzeige einbezogen.",
    enhanced_file_operation_display: "Rendering der Dateibearbeitungskarte",
    enhanced_file_operation_display_description: "Rendern Sie Dateiänderungen als eigenständige Diff-Karten. Wenn diese Option deaktiviert ist, werden sie in die zusammenklappbare Werkzeugaktivitätsanzeige einbezogen.",
    auto_collapse_tool_calls: "Werkzeugaufrufe automatisch einklappen",
    auto_collapse_tool_calls_description: "Fasst laufende Werkzeugaufrufe während der Agent arbeitet zu einer Zusammenfassungszeile zusammen. Aufklappen zeigt jeden Aufruf.",
    decrease_font_size: "Schriftgröße verringern",
    increase_font_size: "Schriftgröße erhöhen",
    decrease_font_weight: "Schriftstärke verringern",
    increase_font_weight: "Erhöhen Sie die Schriftstärke",
    command_palette_open: "Globale Suche",
    command_palette_placeholder: "Durchsuchen Sie Sitzungen, Agenten, Einstellungen und Aktionen",
    command_palette_recent: "Letzte Sitzungen",
    command_palette_sessions: "Sitzungen",
    command_palette_agents: "Agenten",
    command_palette_agent_config_hint: "Im Config Center öffnen",
    command_palette_settings: "Einstellungen",
    command_palette_actions: "Schnelle Aktionen",
    command_palette_no_results: "Keine passenden Sitzungen, Agenten, Einstellungen oder Aktionen",
    command_palette_loading: "Sitzungsinhalte indizieren…",
    command_palette_hint: "↑↓ zum Navigieren · ↵ zum Öffnen · Esc zum Schließen",
    command_palette_close: "Suche schließen",
    sidebar_new_session: "Neuer Chat",
    sidebar_providers: "Konfigurationscenter",
    sidebar_projects: "Projekte",
    sidebar_no_matching_sessions: "Keine passenden Sitzungen",
    sidebar_new_project: "Neues Projekt",
    sidebar_import_sessions: "Sitzungen importieren",
    sidebar_no_sessions: "Keine Sitzungen",
    sidebar_delete_project: "Projekt löschen",
    sidebar_collapse_all: "Reduzieren Sie alle Sitzungen",
    sidebar_restore: "Sitzungen wiederherstellen",
    sidebar_batch: "Batch-Sitzungen",
    sidebar_exit_batch: "Verlassen Sie den Batch-Modus",
    sidebar_select_all: "Alles auswählen",
    sidebar_clear: "Klar",
    sidebar_delete_selected: "Ausgewählte löschen",
    sidebar_archive_selected: "Archiv ausgewählt",
    sidebar_pin: "Stift",
    sidebar_unpin: "Lösen",
    sidebar_pinned: "Angepinnt",
    sidebar_rename: "Umbenennen",
    sidebar_delete: "Löschen",
    sidebar_rename_placeholder: "Sitzungstitel",
    sidebar_rename_empty: "Geben Sie einen Sitzungstitel ein.",
    sidebar_rename_failed: "Umbenennen fehlgeschlagen.",
    sidebar_cancel: "Abbrechen",
    sidebar_confirm_delete_session: "Sitzung löschen?",
    sidebar_confirm_delete_project: "Projekt löschen?",
    sidebar_group_stem: "Sitzungsgruppe",
    sidebar_group_rename_placeholder: "Name der Sitzungsgruppe",
    sidebar_group_rename_empty: "Geben Sie einen Sitzungsgruppennamen ein.",
    sidebar_group_new_from_selection: "Neue Sitzungsgruppe",
    sidebar_group_add_to: "Zur Sitzungsgruppe hinzufügen",
    sidebar_group_remove_from: "Aus Sitzungsgruppe entfernen",
    sidebar_group_dissolve: "Sitzungsgruppe auflösen",
    sidebar_group_auto_continue: "Automatisch fortfahren (alle Sitzungen)",
    sidebar_group_merge_panes: "Fenster zusammenführen",
    sidebar_group_split_pane: "Geteilter Bereich",
    sidebar_group_confirm_delete: "Sitzungsgruppe löschen?",
    sidebar_group_other_worktree: "Eine Sitzungsgruppe kann nur Sitzungen von einem Worktree abhalten.",
    sidebar_state_pending: "AUSSTEHEND",
    sidebar_needs_input: "Warten auf Ihre Genehmigung oder Eingabe",
    sidebar_state_initializing: "INIT",
    sidebar_state_error: "FEHLER",
    sidebar_state_archived: "ARCHIVIERT",
    sidebar_yesterday: "Gestern",
};

static STRINGS_FR: Strings = Strings {
    locale: ResolvedLocale::Fr,
    sessions: "Séances",
    workbench: "Établi",
    preview: "Aperçu",
    files_git: "Fichiers et Git",
    loading_runtime: "Démarrage du runtime local",
    runtime_ready: "Prêt pour l'exécution locale",
    runtime_using: "Utilisation",
    runtime_waiting: "En attendant de passer à",
    runtime_preparing: "Préparation",
    runtime_still_using: "J'utilise toujours",
    runtime_use_current: "Utiliser le courant",
    retry: "Réessayer",
    no_workspace: "Aucun espace de travail sélectionné",
    open_workspace: "Ouvrir un espace de travail",
    no_preview: "Pas d'aperçu",
    no_workspace_files: "Aucun fichier d'espace de travail",
    message_agent: "Tapez / pour les commandes ou les phrases rapides, @ pour référencer des fichiers et des sessions ou déléguer à un agent, $ pour les compétences, ↑/↓ pour remplir à partir de l'historique",
    agent_loading_session: "Chargement de la session...",
    agent_start_conversation: "Démarrer une conversation",
    agent_select_session: "Créer ou sélectionner une session",
    agent_timeline_description: "La chronologie faisant autorité et les événements d'exécution en direct apparaîtront ici.",
    agent_process_events: "événements de processus",
    agent_worked_for: "A travaillé pour",
    agent_turn_loading: "Chargement de ce tour...",
    agent_pending_response: "En pensant...",
    agent_waiting_confirmation: "En attente de confirmation...",
    agent_expand_process: "Développer le raisonnement",
    agent_collapse_process: "Raisonnement d'effondrement",
    agent_show_full_message: "Afficher le message complet",
    agent_show_less_message: "Afficher moins",
    new_session_description: "Créer une nouvelle session à partir d'un répertoire de projet ou d'un espace de travail temporaire",
    new_session_prompt_placeholder: "Décrivez une tâche, ou tapez / pour les commandes, @ pour les fichiers, $ pour les compétences",
    new_session_project_label: "Répertoire du projet",
    new_session_project_placeholder: "Facultatif : saisissez ou collez le chemin du répertoire du projet",
    new_session_search_project: "Rechercher des projets...",
    new_session_no_projects: "Aucun projet correspondant",
    new_session_choose_project: "Choisissez un autre répertoire",
    new_session_create: "Créer une session",
    new_session_working_in: "Séance temporaire",
    new_session_temporary_hint: "Démarre dans un répertoire temporaire, sans projet",
    new_session_temporary_unavailable: "Ce runtime ne peut pas démarrer une session sans projet",
    new_session_no_agents: "Aucun agent n'a été ajouté. Ouvrez Config Center pour en ajouter un.",
    new_session_add_agent: "Ajouter un agent",
    model_provider_label: "Fournisseur de modèles",
    model_label: "Modèle",
    reasoning_depth: "Profondeur de réflexion",
    conversation_mode: "Mode conversation",
    agent_workbench: "Établi d'agent",
    runtime_unavailable: "Exécution indisponible",
    collapse_sidebar: "Réduire la barre latérale",
    expand_sidebar: "Développer la barre latérale",
    resize_sidebar: "Redimensionner la barre latérale",
    go_back: "Retourner",
    go_forward: "Avancer",
    pair_mobile: "Associer un appareil",
    open_settings: "Ouvrir les paramètres",
    settings: "Paramètres",
    undo_changes: "Annuler les modifications",
    general: "Général",
    general_description: "Configurez le comportement par défaut du shell du bureau.",
    close_behavior: "Lors de la fermeture de Vibex",
    close_behavior_description: "Choisissez si la fermeture de la fenêtre principale maintient Vibex en cours d'exécution dans la barre d'état système ou la quitte.",
    network_proxy: "Procuration",
    network_proxy_description: "Choisissez comment Vibex atteint le réseau : requêtes d'agent, commandes Git et de terminal, installations d'agent et mises à jour.",
    network_proxy_url: "URL du proxy",
    network_proxy_url_description: "Prend en charge les adresses proxy http, https, chaussettes5 et chaussettes5h.",
    network_proxy_bypass: "Liste de contournement",
    network_proxy_bypass_description: "Hôtes qui ignorent le proxy.",
    network_proxy_test: "Tester",
    network_proxy_test_description: "Accédez au flux de version Vibex via le proxy pour confirmer que la configuration fonctionne.",
    network_proxy_testing: "Test…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "Saisissez une adresse proxy pour utiliser un proxy personnalisé.",
    network_proxy_invalid: "Entrez une adresse proxy http(s) ou chaussettes5 valide.",
    direct: "Direct",
    custom: "Personnalisé",
    tray_open_vibex: "Ouvrir Vibex",
    tray_quit_vibex: "Quitter Vibex",
    appearance: "Apparence",
    appearance_description: "Choisissez à quoi ressemble Vibex. Ces paramètres restent sur cet appareil.",
    session_settings: "Séance",
    session_settings_description: "Configurez la façon dont les sessions et l'activité de l'agent sont affichées.",
    theme: "Thème",
    theme_description: "S'applique immédiatement et persiste localement sur cet appareil.",
    light: "Lumière",
    dark: "Sombre",
    light_theme: "Thème lumière",
    light_theme_description: "Utilisé chaque fois que l’apparence ci-dessus se transforme en lumière.",
    dark_theme: "Thème sombre",
    dark_theme_description: "Utilisé chaque fois que l'apparence ci-dessus devient sombre.",
    system: "Système",
    system_default: "Valeur par défaut du système",
    language: "Langue",
    language_description: "Sélectionnez la préférence de langue d’affichage pour cet appareil.",
    english: "Anglais",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "Échelle de la fenêtre",
    window_scale_description: "Met à l’échelle l’intégralité de l’interface de bureau sur cet appareil.",
    decrease_window_scale: "Diminuer l'échelle de la fenêtre",
    increase_window_scale: "Augmenter l'échelle de la fenêtre",
    interface_font: "Police d'interface",
    interface_font_description: "Choisissez parmi les polices installées sur cet appareil. Les polices de l'éditeur et du terminal restent inchangées.",
    system_ui: "Interface utilisateur du système",
    choose_interface_font: "Choisir la police de l'interface",
    interface_font_size: "Taille de la police de l'interface",
    interface_font_size_description: "Définit la taille de police de base de l'interface utilisateur en pixels.",
    interface_font_weight: "Poids de la police de l'interface",
    interface_font_weight_description: "Définit l’épaisseur de base de la police de l’interface utilisateur.",
    code_font: "Police de code",
    code_font_description: "S'applique aux blocs de code, aux surfaces de terminal et à l'éditeur intégré.",
    system_monospace: "Système monospace",
    choose_code_font: "Choisir la police du code",
    code_font_size: "Taille de la police du code",
    code_font_size_description: "Définit la taille de la police de rendu du code en pixels.",
    code_font_weight: "Poids de la police du code",
    code_font_weight_description: "Définit le poids de la police de rendu du code.",
    session_turn_preview_rail: "Rail d'aperçu de la session",
    session_turn_preview_rail_description: "Afficher l'aperçu de la conversation sur le bord gauche dans les sessions de l'agent.",
    show_agent_generation_status: "Statut de génération d'agent",
    show_agent_generation_status_description: "Affiche la phase actuelle de l'agent, le temps écoulé, les appels d'outils et la vitesse du jeton au-dessus du compositeur lors de la génération.",
    session_content_width: "Largeur du contenu de la session",
    session_content_width_description: "Contrôle la largeur partagée des messages de session et du compositeur.",
    session_content_width_narrow: "Étroit",
    session_content_width_standard: "Norme",
    session_content_width_full: "Pleine largeur",
    reasoning_display_mode: "Affichage du raisonnement",
    reasoning_display_mode_description: "Choisissez si le raisonnement en direct reste en bas ou reste dans la chronologie de la conversation.",
    reasoning_display_latest: "Dernier en bas",
    reasoning_display_timeline: "Dans la chronologie",
    reasoning_expanded_by_default: "Développer le raisonnement par défaut",
    reasoning_expanded_by_default_description: "Contenu de raisonnement ouvert par défaut ; le contenu réduit peut toujours être développé à partir de sa ligne.",
    reasoning_expansion_mode: "Expansion du raisonnement",
    reasoning_expansion_mode_description: "Choisissez la façon dont une pensée est dessinée pendant que l'agent réfléchit encore : le texte entier à mesure qu'il s'agrandit ou une fenêtre à hauteur fixe qui garde uniquement ses lignes les plus récentes en vue.",
    reasoning_expansion_full: "Rendu complet",
    reasoning_expansion_window: "Rendu de la fenêtre",
    enhanced_command_execution_display: "Rendu de la carte de commande",
    enhanced_command_execution_display_description: "Rendre les exécutions de commandes sous forme de cartes de détails autonomes. Lorsqu'ils sont désactivés, incluez-les dans l'affichage d'activité de l'outil pliable.",
    enhanced_file_operation_display: "Rendu de la carte d'édition de fichiers",
    enhanced_file_operation_display_description: "Rendre les modifications de fichiers sous forme de cartes de comparaison autonomes. Lorsqu'ils sont désactivés, incluez-les dans l'affichage d'activité de l'outil pliable.",
    auto_collapse_tool_calls: "Replier automatiquement les appels d'outils",
    auto_collapse_tool_calls_description: "Regroupe les appels d'outils successifs sur une ligne de résumé pendant que l'Agent travaille. Déplier pour voir chaque appel.",
    decrease_font_size: "Diminuer la taille de la police",
    increase_font_size: "Augmenter la taille de la police",
    decrease_font_weight: "Diminuer le poids de la police",
    increase_font_weight: "Augmenter le poids de la police",
    command_palette_open: "Recherche globale",
    command_palette_placeholder: "Rechercher des sessions, des agents, des paramètres et des actions",
    command_palette_recent: "Séances récentes",
    command_palette_sessions: "Séances",
    command_palette_agents: "Agents",
    command_palette_agent_config_hint: "Ouvrir dans le Centre de configuration",
    command_palette_settings: "Paramètres",
    command_palette_actions: "Actions rapides",
    command_palette_no_results: "Aucune session, agent, paramètre ou action correspondant",
    command_palette_loading: "Contenu de la session d’indexation…",
    command_palette_hint: "↑↓ pour naviguer · ↵ pour ouvrir · Esc pour fermer",
    command_palette_close: "Fermer la recherche",
    sidebar_new_session: "Nouvelle discussion",
    sidebar_providers: "Centre de configuration",
    sidebar_projects: "Projets",
    sidebar_no_matching_sessions: "Aucune session correspondante",
    sidebar_new_project: "Nouveau projet",
    sidebar_import_sessions: "Sessions d'importation",
    sidebar_no_sessions: "Aucune séance",
    sidebar_delete_project: "Supprimer le projet",
    sidebar_collapse_all: "Réduire toutes les sessions",
    sidebar_restore: "Restaurer des sessions",
    sidebar_batch: "Sessions par lots",
    sidebar_exit_batch: "Quitter le mode batch",
    sidebar_select_all: "Tout sélectionner",
    sidebar_clear: "Effacer",
    sidebar_delete_selected: "Supprimer la sélection",
    sidebar_archive_selected: "Archive sélectionnée",
    sidebar_pin: "Épingle",
    sidebar_unpin: "Désépingler",
    sidebar_pinned: "Épinglé",
    sidebar_rename: "Renommer",
    sidebar_delete: "Supprimer",
    sidebar_rename_placeholder: "Titre de la séance",
    sidebar_rename_empty: "Saisissez un titre de session.",
    sidebar_rename_failed: "Échec du changement de nom.",
    sidebar_cancel: "Annuler",
    sidebar_confirm_delete_session: "Supprimer la séance ?",
    sidebar_confirm_delete_project: "Supprimer le projet ?",
    sidebar_group_stem: "Groupe de séances",
    sidebar_group_rename_placeholder: "Nom du groupe de sessions",
    sidebar_group_rename_empty: "Entrez un nom de groupe de session.",
    sidebar_group_new_from_selection: "Nouveau groupe de sessions",
    sidebar_group_add_to: "Ajouter au groupe de sessions",
    sidebar_group_remove_from: "Supprimer du groupe de sessions",
    sidebar_group_dissolve: "Dissoudre le groupe de session",
    sidebar_group_auto_continue: "Continuer automatiquement (toutes les sessions)",
    sidebar_group_merge_panes: "Fusionner les volets",
    sidebar_group_split_pane: "Volet divisé",
    sidebar_group_confirm_delete: "Supprimer le groupe de sessions ?",
    sidebar_group_other_worktree: "Un groupe de sessions ne peut organiser des sessions qu'à partir d'un seul Worktree.",
    sidebar_state_pending: "EN ATTENTE",
    sidebar_needs_input: "En attente de votre approbation ou de votre contribution",
    sidebar_state_initializing: "INIT",
    sidebar_state_error: "ERREUR",
    sidebar_state_archived: "ARCHIVÉ",
    sidebar_yesterday: "Hier",
};

static STRINGS_ES: Strings = Strings {
    locale: ResolvedLocale::Es,
    sessions: "Sesiones",
    workbench: "Banco de trabajo",
    preview: "Vista previa",
    files_git: "Archivos y Git",
    loading_runtime: "Iniciando el tiempo de ejecución local",
    runtime_ready: "Tiempo de ejecución local listo",
    runtime_using: "Usando",
    runtime_waiting: "Esperando para cambiar a",
    runtime_preparing: "preparando",
    runtime_still_using: "Todavía usando",
    runtime_use_current: "Usar actual",
    retry: "Reintentar",
    no_workspace: "Ningún espacio de trabajo seleccionado",
    open_workspace: "Abrir un espacio de trabajo",
    no_preview: "Sin vista previa",
    no_workspace_files: "Sin archivos de espacio de trabajo",
    message_agent: "Escriba / para comandos o frases rápidas, @ para hacer referencia a archivos y sesiones o delegar a un Agente, $ para habilidades, ↑/↓ para completar desde el historial",
    agent_loading_session: "Cargando sesión...",
    agent_start_conversation: "iniciar una conversación",
    agent_select_session: "Crear o seleccionar una sesión",
    agent_timeline_description: "La línea de tiempo autorizada y los eventos de ejecución en vivo aparecerán aquí.",
    agent_process_events: "procesar eventos",
    agent_worked_for: "Trabajó para",
    agent_turn_loading: "Cargando este turno...",
    agent_pending_response: "Pensando...",
    agent_waiting_confirmation: "Esperando confirmación...",
    agent_expand_process: "Ampliar el razonamiento",
    agent_collapse_process: "Colapso de razonamiento",
    agent_show_full_message: "Mostrar mensaje completo",
    agent_show_less_message: "Mostrar menos",
    new_session_description: "Cree una nueva sesión desde un directorio de proyecto o un espacio de trabajo temporal",
    new_session_prompt_placeholder: "Describe una tarea o escribe / para comandos, @ para archivos, $ para habilidades",
    new_session_project_label: "Directorio de proyectos",
    new_session_project_placeholder: "Opcional: ingrese o pegue la ruta del directorio del proyecto",
    new_session_search_project: "Buscar proyectos...",
    new_session_no_projects: "No hay proyectos coincidentes",
    new_session_choose_project: "Elige otro directorio",
    new_session_create: "Crear sesión",
    new_session_working_in: "Sesión temporal",
    new_session_temporary_hint: "Comienza en un directorio temporal, sin proyecto.",
    new_session_temporary_unavailable: "Este tiempo de ejecución no puede iniciar una sesión sin un proyecto.",
    new_session_no_agents: "No se ha agregado ningún agente. Abra el Centro de configuración para agregar uno.",
    new_session_add_agent: "Agregar agente",
    model_provider_label: "Proveedor de modelos",
    model_label: "modelo",
    reasoning_depth: "Profundidad de pensamiento",
    conversation_mode: "Modo de conversación",
    agent_workbench: "Banco de trabajo del agente",
    runtime_unavailable: "Tiempo de ejecución no disponible",
    collapse_sidebar: "Contraer barra lateral",
    expand_sidebar: "Expandir barra lateral",
    resize_sidebar: "Cambiar el tamaño de la barra lateral",
    go_back: "volver",
    go_forward: "seguir adelante",
    pair_mobile: "Emparejar dispositivo",
    open_settings: "Abrir configuración",
    settings: "Configuración",
    undo_changes: "Deshacer cambios",
    general: "generales",
    general_description: "Configure el comportamiento predeterminado para el shell del escritorio.",
    close_behavior: "Al cerrar Vibex",
    close_behavior_description: "Elija si cerrar la ventana principal mantiene Vibex ejecutándose en la bandeja del sistema o lo cierra.",
    network_proxy: "apoderado",
    network_proxy_description: "Elija cómo llega Vibex a la red: solicitudes de agentes, comandos de terminal y Git, instalaciones y actualizaciones de agentes.",
    network_proxy_url: "URL de proxy",
    network_proxy_url_description: "Admite direcciones proxy http, https, Socks5 y Socks5h.",
    network_proxy_bypass: "Lista de omisión",
    network_proxy_bypass_description: "Hosts que se saltan el proxy.",
    network_proxy_test: "prueba",
    network_proxy_test_description: "Acceda a la fuente de lanzamiento de Vibex a través del proxy para confirmar que la configuración funciona.",
    network_proxy_testing: "Probando…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "Ingrese una dirección de proxy para usar un proxy personalizado.",
    network_proxy_invalid: "Ingrese una dirección proxy http(s) o calcetines5 válida.",
    direct: "directo",
    custom: "personalizado",
    tray_open_vibex: "Abrir Vibex",
    tray_quit_vibex: "Salir de Vibex",
    appearance: "Apariencia",
    appearance_description: "Elige cómo se ve Vibex. Estas configuraciones permanecen en este dispositivo.",
    session_settings: "Sesión",
    session_settings_description: "Configure cómo se muestran las sesiones y la actividad del Agente.",
    theme: "Tema",
    theme_description: "Se aplica inmediatamente y persiste localmente en este dispositivo.",
    light: "Luz",
    dark: "oscuro",
    light_theme: "Tema ligero",
    light_theme_description: "Se utiliza siempre que la apariencia anterior se vuelve clara.",
    dark_theme: "tema oscuro",
    dark_theme_description: "Se utiliza siempre que la apariencia anterior se vuelve oscura.",
    system: "Sistema",
    system_default: "Valor predeterminado del sistema",
    language: "Idioma",
    language_description: "Seleccione la preferencia de idioma de visualización para este dispositivo.",
    english: "ingles",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "Escala de ventana",
    window_scale_description: "Escala toda la interfaz de escritorio en este dispositivo.",
    decrease_window_scale: "Disminuir la escala de la ventana",
    increase_window_scale: "Aumentar la escala de la ventana",
    interface_font: "Fuente de interfaz",
    interface_font_description: "Elija entre las fuentes instaladas en este dispositivo. Las fuentes del editor y del terminal permanecen sin cambios.",
    system_ui: "Interfaz de usuario del sistema",
    choose_interface_font: "Elija la fuente de la interfaz",
    interface_font_size: "Tamaño de fuente de la interfaz",
    interface_font_size_description: "Establece el tamaño de fuente de la interfaz de usuario base en píxeles.",
    interface_font_weight: "Peso de fuente de la interfaz",
    interface_font_weight_description: "Establece el peso de fuente de la interfaz de usuario base.",
    code_font: "Fuente de código",
    code_font_description: "Se aplica a bloques de código, superficies de terminales y el editor integrado.",
    system_monospace: "Sistema monoespacio",
    choose_code_font: "Elige la fuente del código",
    code_font_size: "Tamaño de fuente del código",
    code_font_size_description: "Establece el tamaño de fuente de representación del código en píxeles.",
    code_font_weight: "Peso de fuente de código",
    code_font_weight_description: "Establece el peso de la fuente de representación del código.",
    session_turn_preview_rail: "Carril de vista previa de la sesión",
    session_turn_preview_rail_description: "Muestra la vista previa del turno de conversación del borde izquierdo dentro de las sesiones del Agente.",
    show_agent_generation_status: "Estado de generación del agente",
    show_agent_generation_status_description: "Muestra la fase actual del Agente, el tiempo transcurrido, las llamadas a herramientas y la velocidad del token por encima del compositor mientras se genera.",
    session_content_width: "Ancho del contenido de la sesión",
    session_content_width_description: "Controla el ancho compartido de los mensajes de sesión y el compositor.",
    session_content_width_narrow: "Estrecho",
    session_content_width_standard: "Estándar",
    session_content_width_full: "Ancho completo",
    reasoning_display_mode: "visualización de razonamiento",
    reasoning_display_mode_description: "Elija si el razonamiento en vivo permanece al final o permanece en la línea de tiempo de la conversación.",
    reasoning_display_latest: "Lo último en la parte inferior",
    reasoning_display_timeline: "en la línea de tiempo",
    reasoning_expanded_by_default: "Ampliar el razonamiento por defecto",
    reasoning_expanded_by_default_description: "Abrir contenido de razonamiento de forma predeterminada; El contenido contraído siempre se puede expandir desde su fila.",
    reasoning_expansion_mode: "Expansión del razonamiento",
    reasoning_expansion_mode_description: "Elija cómo se dibuja un pensamiento mientras el Agente sigue pensando: el texto completo a medida que crece, o una ventana de altura fija que mantiene a la vista solo las filas más recientes.",
    reasoning_expansion_full: "renderizado completo",
    reasoning_expansion_window: "renderizado de ventana",
    enhanced_command_execution_display: "Representación de tarjeta de comando",
    enhanced_command_execution_display_description: "Represente ejecuciones de comandos como tarjetas de detalles independientes. Cuando esté desactivado, inclúyalos en la pantalla de actividad de la herramienta plegable.",
    enhanced_file_operation_display: "Representación de tarjeta de edición de archivos",
    enhanced_file_operation_display_description: "Renderice las ediciones de archivos como tarjetas de diferencias independientes. Cuando esté desactivado, inclúyalos en la pantalla de actividad de la herramienta plegable.",
    auto_collapse_tool_calls: "Contraer automáticamente las llamadas de herramientas",
    auto_collapse_tool_calls_description: "Agrupa las llamadas de herramientas consecutivas en una línea de resumen mientras el Agent trabaja. Despliega para ver cada llamada.",
    decrease_font_size: "Disminuir el tamaño de fuente",
    increase_font_size: "Aumentar el tamaño de fuente",
    decrease_font_weight: "Disminuir el peso de la fuente",
    increase_font_weight: "Aumentar el peso de la fuente",
    command_palette_open: "búsqueda global",
    command_palette_placeholder: "Buscar sesiones, agentes, configuraciones y acciones",
    command_palette_recent: "Sesiones recientes",
    command_palette_sessions: "Sesiones",
    command_palette_agents: "Agentes",
    command_palette_agent_config_hint: "Abrir en el Centro de configuración",
    command_palette_settings: "Configuración",
    command_palette_actions: "Acciones rápidas",
    command_palette_no_results: "No hay sesiones, agentes, configuraciones o acciones coincidentes",
    command_palette_loading: "Contenido de la sesión de indexación...",
    command_palette_hint: "↑↓ para navegar · ↵ para abrir · Esc para cerrar",
    command_palette_close: "Cerrar búsqueda",
    sidebar_new_session: "Nuevo chat",
    sidebar_providers: "Centro de configuración",
    sidebar_projects: "Proyectos",
    sidebar_no_matching_sessions: "No hay sesiones coincidentes",
    sidebar_new_project: "Nuevo proyecto",
    sidebar_import_sessions: "Importar sesiones",
    sidebar_no_sessions: "Sin sesiones",
    sidebar_delete_project: "Eliminar proyecto",
    sidebar_collapse_all: "Contraer todas las sesiones",
    sidebar_restore: "Restaurar sesiones",
    sidebar_batch: "Sesiones por lotes",
    sidebar_exit_batch: "Salir del modo por lotes",
    sidebar_select_all: "Seleccionar todo",
    sidebar_clear: "Borrar",
    sidebar_delete_selected: "Eliminar seleccionado",
    sidebar_archive_selected: "Archivo seleccionado",
    sidebar_pin: "Alfiler",
    sidebar_unpin: "Desanclar",
    sidebar_pinned: "Fijado",
    sidebar_rename: "Cambiar nombre",
    sidebar_delete: "Eliminar",
    sidebar_rename_placeholder: "Título de la sesión",
    sidebar_rename_empty: "Introduzca un título de sesión.",
    sidebar_rename_failed: "Error al cambiar el nombre.",
    sidebar_cancel: "Cancelar",
    sidebar_confirm_delete_session: "¿Eliminar sesión?",
    sidebar_confirm_delete_project: "¿Eliminar proyecto?",
    sidebar_group_stem: "grupo de sesión",
    sidebar_group_rename_placeholder: "Nombre del grupo de sesión",
    sidebar_group_rename_empty: "Introduzca un nombre de grupo de sesión.",
    sidebar_group_new_from_selection: "Nuevo grupo de sesión",
    sidebar_group_add_to: "Agregar al grupo de sesión",
    sidebar_group_remove_from: "Eliminar del grupo de sesión",
    sidebar_group_dissolve: "Disolver grupo de sesión",
    sidebar_group_auto_continue: "Continuar automáticamente (todas las sesiones)",
    sidebar_group_merge_panes: "Fusionar paneles",
    sidebar_group_split_pane: "Panel dividido",
    sidebar_group_confirm_delete: "¿Eliminar grupo de sesión?",
    sidebar_group_other_worktree: "Un grupo de sesiones solo puede realizar sesiones de un árbol de trabajo.",
    sidebar_state_pending: "PENDIENTE",
    sidebar_needs_input: "Esperando su aprobación o aporte",
    sidebar_state_initializing: "INICIAR",
    sidebar_state_error: "ERROR",
    sidebar_state_archived: "ARCHIVADO",
    sidebar_yesterday: "ayer",
};

static STRINGS_PT_BR: Strings = Strings {
    locale: ResolvedLocale::PtBr,
    sessions: "Sessões",
    workbench: "Bancada de trabalho",
    preview: "Visualização",
    files_git: "Arquivos e Git",
    loading_runtime: "Iniciando o tempo de execução local",
    runtime_ready: "Pronto para tempo de execução local",
    runtime_using: "Usando",
    runtime_waiting: "Esperando para mudar para",
    runtime_preparing: "Preparando",
    runtime_still_using: "Ainda usando",
    runtime_use_current: "Usar atual",
    retry: "Tentar novamente",
    no_workspace: "Nenhum espaço de trabalho selecionado",
    open_workspace: "Abra um espaço de trabalho",
    no_preview: "Sem visualização",
    no_workspace_files: "Nenhum arquivo de espaço de trabalho",
    message_agent: "Digite / para comandos ou frases rápidas, @ para referenciar arquivos e sessões ou delegar a um Agente, $ para habilidades, ↑/↓ para preencher a partir do histórico",
    agent_loading_session: "Carregando sessão...",
    agent_start_conversation: "Inicie uma conversa",
    agent_select_session: "Crie ou selecione uma sessão",
    agent_timeline_description: "A linha do tempo oficial e os eventos de tempo de execução ao vivo aparecerão aqui.",
    agent_process_events: "processar eventos",
    agent_worked_for: "Trabalhou para",
    agent_turn_loading: "Carregando este turno...",
    agent_pending_response: "Pensando...",
    agent_waiting_confirmation: "Aguardando confirmação...",
    agent_expand_process: "Expanda o raciocínio",
    agent_collapse_process: "Recolher raciocínio",
    agent_show_full_message: "Mostrar mensagem completa",
    agent_show_less_message: "Mostrar menos",
    new_session_description: "Crie uma nova sessão a partir de um diretório de projeto ou de um espaço de trabalho temporário",
    new_session_prompt_placeholder: "Descreva uma tarefa ou digite / para comandos, @ para arquivos, $ para habilidades",
    new_session_project_label: "Diretório do projeto",
    new_session_project_placeholder: "Opcional: insira ou cole um caminho de diretório do projeto",
    new_session_search_project: "Pesquisar projetos...",
    new_session_no_projects: "Nenhum projeto correspondente",
    new_session_choose_project: "Escolha outro diretório",
    new_session_create: "Criar sessão",
    new_session_working_in: "Sessão temporária",
    new_session_temporary_hint: "Inicia em um diretório temporário, sem projeto",
    new_session_temporary_unavailable: "Este tempo de execução não pode iniciar uma sessão sem um projeto",
    new_session_no_agents: "Nenhum agente foi adicionado. Abra o Config Center para adicionar um.",
    new_session_add_agent: "Adicionar agente",
    model_provider_label: "Provedor de modelo",
    model_label: "Modelo",
    reasoning_depth: "Profundidade de pensamento",
    conversation_mode: "Modo de conversa",
    agent_workbench: "Bancada de agente",
    runtime_unavailable: "Tempo de execução indisponível",
    collapse_sidebar: "Recolher barra lateral",
    expand_sidebar: "Expandir barra lateral",
    resize_sidebar: "Redimensionar barra lateral",
    go_back: "Volte",
    go_forward: "Vá em frente",
    pair_mobile: "Emparelhar dispositivo",
    open_settings: "Abrir configurações",
    settings: "Configurações",
    undo_changes: "Desfazer alterações",
    general: "Geral",
    general_description: "Configure o comportamento padrão do shell da área de trabalho.",
    close_behavior: "Ao fechar o Vibex",
    close_behavior_description: "Escolha se fechar a janela principal mantém o Vibex em execução na bandeja do sistema ou o fecha.",
    network_proxy: "Procurador",
    network_proxy_description: "Escolha como o Vibex alcança a rede: solicitações de agentes, comandos Git e de terminal, instalações e atualizações de agentes.",
    network_proxy_url: "URL proxy",
    network_proxy_url_description: "Suporta endereços proxy http, https, Socks5 e Socks5h.",
    network_proxy_bypass: "Lista de ignorados",
    network_proxy_bypass_description: "Hosts que ignoram o proxy.",
    network_proxy_test: "Teste",
    network_proxy_test_description: "Acesse o feed de lançamento do Vibex por meio do proxy para confirmar se a configuração funciona.",
    network_proxy_testing: "Testando…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "Insira um endereço de proxy para usar um proxy personalizado.",
    network_proxy_invalid: "Insira um endereço de proxy HTTP(s) ou Socks5 válido.",
    direct: "Direto",
    custom: "Personalizado",
    tray_open_vibex: "Abra o Vibex",
    tray_quit_vibex: "Sair do Vibex",
    appearance: "Aparência",
    appearance_description: "Escolha a aparência do Vibex. Essas configurações permanecem neste dispositivo.",
    session_settings: "Sessão",
    session_settings_description: "Configure como as sessões e atividades do agente são exibidas.",
    theme: "Tema",
    theme_description: "Aplica-se imediatamente e persiste localmente neste dispositivo.",
    light: "Luz",
    dark: "Escuro",
    light_theme: "Tema claro",
    light_theme_description: "Usado sempre que a aparência acima se ilumina.",
    dark_theme: "Tema escuro",
    dark_theme_description: "Usado sempre que a aparência acima fica escura.",
    system: "Sistema",
    system_default: "Padrão do sistema",
    language: "Idioma",
    language_description: "Selecione a preferência de idioma de exibição para este dispositivo.",
    english: "Inglês",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "Escala de janela",
    window_scale_description: "Dimensiona toda a interface da área de trabalho neste dispositivo.",
    decrease_window_scale: "Diminuir escala da janela",
    increase_window_scale: "Aumentar a escala da janela",
    interface_font: "Fonte da interface",
    interface_font_description: "Escolha uma das fontes instaladas neste dispositivo. As fontes do editor e do terminal permanecem inalteradas.",
    system_ui: "IU do sistema",
    choose_interface_font: "Escolha a fonte da interface",
    interface_font_size: "Tamanho da fonte da interface",
    interface_font_size_description: "Define o tamanho da fonte base da IU em pixels.",
    interface_font_weight: "Peso da fonte da interface",
    interface_font_weight_description: "Define o peso da fonte base da UI.",
    code_font: "Fonte do código",
    code_font_description: "Aplica-se a blocos de código, superfícies de terminal e editor integrado.",
    system_monospace: "Sistema monoespaçado",
    choose_code_font: "Escolha a fonte do código",
    code_font_size: "Tamanho da fonte do código",
    code_font_size_description: "Define o tamanho da fonte de renderização do código em pixels.",
    code_font_weight: "Peso da fonte do código",
    code_font_weight_description: "Define o peso da fonte de renderização do código.",
    session_turn_preview_rail: "Trilho de visualização da sessão",
    session_turn_preview_rail_description: "Mostrar a visualização da conversa no canto esquerdo nas sessões do agente.",
    show_agent_generation_status: "Status de geração do agente",
    show_agent_generation_status_description: "Mostra a fase atual do Agente, o tempo decorrido, as chamadas de ferramentas e a velocidade do token acima do compositor durante a geração.",
    session_content_width: "Largura do conteúdo da sessão",
    session_content_width_description: "Controla a largura compartilhada das mensagens da sessão e do compositor.",
    session_content_width_narrow: "Estreito",
    session_content_width_standard: "Padrão",
    session_content_width_full: "Largura total",
    reasoning_display_mode: "Exibição de raciocínio",
    reasoning_display_mode_description: "Escolha se o raciocínio ao vivo permanece na parte inferior ou na linha do tempo da conversa.",
    reasoning_display_latest: "Últimas na parte inferior",
    reasoning_display_timeline: "Na linha do tempo",
    reasoning_expanded_by_default: "Expanda o raciocínio por padrão",
    reasoning_expanded_by_default_description: "Conteúdo de raciocínio aberto por padrão; o conteúdo recolhido sempre pode ser expandido a partir de sua linha.",
    reasoning_expansion_mode: "Expansão do raciocínio",
    reasoning_expansion_mode_description: "Escolha como um pensamento é desenhado enquanto o Agente ainda está pensando: o texto inteiro conforme ele cresce ou uma janela de altura fixa que mantém apenas as linhas mais recentes à vista.",
    reasoning_expansion_full: "Renderização completa",
    reasoning_expansion_window: "Renderização de janela",
    enhanced_command_execution_display: "Renderização de cartão de comando",
    enhanced_command_execution_display_description: "Renderize execuções de comando como cartões de detalhes independentes. Quando desativado, inclua-os na exibição recolhível de atividades da ferramenta.",
    enhanced_file_operation_display: "Renderização de cartão de edição de arquivo",
    enhanced_file_operation_display_description: "Renderize edições de arquivos como cartões de comparação independentes. Quando desativado, inclua-os na exibição recolhível de atividades da ferramenta.",
    auto_collapse_tool_calls: "Recolher chamadas de ferramentas automaticamente",
    auto_collapse_tool_calls_description: "Agrupa chamadas de ferramentas consecutivas em uma linha de resumo enquanto o Agent trabalha. Expanda para ver cada chamada.",
    decrease_font_size: "Diminuir o tamanho da fonte",
    increase_font_size: "Aumentar o tamanho da fonte",
    decrease_font_weight: "Diminuir o peso da fonte",
    increase_font_weight: "Aumentar o peso da fonte",
    command_palette_open: "Pesquisa global",
    command_palette_placeholder: "Pesquise sessões, agentes, configurações e ações",
    command_palette_recent: "Sessões recentes",
    command_palette_sessions: "Sessões",
    command_palette_agents: "Agentes",
    command_palette_agent_config_hint: "Abrir no Centro de Configuração",
    command_palette_settings: "Configurações",
    command_palette_actions: "Ações rápidas",
    command_palette_no_results: "Nenhuma sessão, agente, configuração ou ação correspondente",
    command_palette_loading: "Indexando conteúdo da sessão…",
    command_palette_hint: "↑↓ navegar · ↵ abrir · Esc fechar",
    command_palette_close: "Fechar pesquisa",
    sidebar_new_session: "Novo bate-papo",
    sidebar_providers: "Centro de configuração",
    sidebar_projects: "Projetos",
    sidebar_no_matching_sessions: "Nenhuma sessão correspondente",
    sidebar_new_project: "Novo projeto",
    sidebar_import_sessions: "Importar sessões",
    sidebar_no_sessions: "Nenhuma sessão",
    sidebar_delete_project: "Excluir projeto",
    sidebar_collapse_all: "Recolher todas as sessões",
    sidebar_restore: "Restaurar sessões",
    sidebar_batch: "Sessões em lote",
    sidebar_exit_batch: "Sair do modo em lote",
    sidebar_select_all: "Selecionar tudo",
    sidebar_clear: "Limpar",
    sidebar_delete_selected: "Excluir selecionado",
    sidebar_archive_selected: "Arquivo selecionado",
    sidebar_pin: "Alfinete",
    sidebar_unpin: "Liberar",
    sidebar_pinned: "Fixado",
    sidebar_rename: "Renomear",
    sidebar_delete: "Excluir",
    sidebar_rename_placeholder: "Título da sessão",
    sidebar_rename_empty: "Insira um título de sessão.",
    sidebar_rename_failed: "Falha ao renomear.",
    sidebar_cancel: "Cancelar",
    sidebar_confirm_delete_session: "Excluir sessão?",
    sidebar_confirm_delete_project: "Excluir projeto?",
    sidebar_group_stem: "Grupo de sessão",
    sidebar_group_rename_placeholder: "Nome do grupo de sessão",
    sidebar_group_rename_empty: "Insira um nome de grupo de sessão.",
    sidebar_group_new_from_selection: "Novo grupo de sessão",
    sidebar_group_add_to: "Adicionar ao grupo de sessão",
    sidebar_group_remove_from: "Remover do grupo de sessão",
    sidebar_group_dissolve: "Dissolver grupo de sessão",
    sidebar_group_auto_continue: "Continuação automática (todas as sessões)",
    sidebar_group_merge_panes: "Mesclar painéis",
    sidebar_group_split_pane: "Painel dividido",
    sidebar_group_confirm_delete: "Excluir grupo de sessão?",
    sidebar_group_other_worktree: "Um grupo de sessões só pode manter sessões de uma Worktree.",
    sidebar_state_pending: "PENDENTE",
    sidebar_needs_input: "Aguardando sua aprovação ou contribuição",
    sidebar_state_initializing: "INICIAR",
    sidebar_state_error: "ERRO",
    sidebar_state_archived: "ARQUIVADO",
    sidebar_yesterday: "Ontem",
};

static STRINGS_RU: Strings = Strings {
    locale: ResolvedLocale::Ru,
    sessions: "Сессии",
    workbench: "Верстак",
    preview: "Предварительный просмотр",
    files_git: "Файлы и Git",
    loading_runtime: "Запуск локальной среды выполнения",
    runtime_ready: "Готовая локальная среда выполнения",
    runtime_using: "Использование",
    runtime_waiting: "Ожидание перехода на",
    runtime_preparing: "Подготовка",
    runtime_still_using: "Все еще использую",
    runtime_use_current: "Использовать текущий",
    retry: "Повторить попытку",
    no_workspace: "Рабочая область не выбрана",
    open_workspace: "Открыть рабочую область",
    no_preview: "Нет предварительного просмотра",
    no_workspace_files: "Нет файлов рабочей области",
    message_agent: "Введите / для команд или быстрых фраз, @ для ссылки на файлы и сеансы или делегирования агенту, $ для навыков, ↑/↓ для заполнения из истории",
    agent_loading_session: "Загрузка сеанса...",
    agent_start_conversation: "Начать разговор",
    agent_select_session: "Создать или выбрать сеанс",
    agent_timeline_description: "Здесь появится авторитетная временная шкала и события в реальном времени.",
    agent_process_events: "обрабатывать события",
    agent_worked_for: "Работал для",
    agent_turn_loading: "Загрузка этого хода...",
    agent_pending_response: "Думая...",
    agent_waiting_confirmation: "Ожидание подтверждения...",
    agent_expand_process: "Развернуть рассуждения",
    agent_collapse_process: "Свернуть рассуждения",
    agent_show_full_message: "Показать полное сообщение",
    agent_show_less_message: "Показать меньше",
    new_session_description: "Создайте новый сеанс из каталога проекта или временной рабочей области.",
    new_session_prompt_placeholder: "Опишите задачу или введите / для команд, @ для файлов, $ для навыков.",
    new_session_project_label: "Каталог проекта",
    new_session_project_placeholder: "Необязательно: введите или вставьте путь к каталогу проекта.",
    new_session_search_project: "Поиск проектов...",
    new_session_no_projects: "Нет подходящих проектов",
    new_session_choose_project: "Выбрать другой каталог",
    new_session_create: "Создать сеанс",
    new_session_working_in: "Временная сессия",
    new_session_temporary_hint: "Запускается во временном каталоге без проекта",
    new_session_temporary_unavailable: "Эта среда выполнения не может запустить сеанс без проекта.",
    new_session_no_agents: "Агент не добавлен. Откройте Центр конфигурации, чтобы добавить его.",
    new_session_add_agent: "Добавить агента",
    model_provider_label: "Поставщик модели",
    model_label: "Модель",
    reasoning_depth: "Глубина мышления",
    conversation_mode: "Режим разговора",
    agent_workbench: "Рабочее место агента",
    runtime_unavailable: "Время выполнения недоступно",
    collapse_sidebar: "Свернуть боковую панель",
    expand_sidebar: "Развернуть боковую панель",
    resize_sidebar: "Изменение размера боковой панели",
    go_back: "Вернуться назад",
    go_forward: "Идти вперед",
    pair_mobile: "Подключить устройство",
    open_settings: "Открыть настройки",
    settings: "Настройки",
    undo_changes: "Отменить изменения",
    general: "Общий",
    general_description: "Настройте поведение по умолчанию для оболочки рабочего стола.",
    close_behavior: "При закрытии Vibex",
    close_behavior_description: "Выберите, будет ли закрытие главного окна продолжать работу Vibex на панели задач или закроет его.",
    network_proxy: "Прокси",
    network_proxy_description: "Выберите способ доступа Vibex к сети: запросы агента, команды Git и терминала, установку агента и обновления.",
    network_proxy_url: "URL-адрес прокси-сервера",
    network_proxy_url_description: "Поддерживает прокси-адреса http, https,socks5 иsocks5h.",
    network_proxy_bypass: "Список обхода",
    network_proxy_bypass_description: "Хосты, которые пропускают прокси.",
    network_proxy_test: "Тест",
    network_proxy_test_description: "Подключитесь к каналу выпуска Vibex через прокси-сервер, чтобы убедиться, что конфигурация работает.",
    network_proxy_testing: "Тестирование…",
    network_proxy_placeholder: "http://127.0.0.1:7890",
    network_proxy_required: "Введите адрес прокси, чтобы использовать собственный прокси.",
    network_proxy_invalid: "Введите действительный адрес прокси-сервера http(s) или Socks5.",
    direct: "Прямой",
    custom: "Пользовательский",
    tray_open_vibex: "Открыть Вибекс",
    tray_quit_vibex: "Выйти из Вибекса",
    appearance: "Внешний вид",
    appearance_description: "Выберите, как будет выглядеть Vibex. Эти настройки останутся на этом устройстве.",
    session_settings: "Сессия",
    session_settings_description: "Настройте способ отображения сеансов и активности агента.",
    theme: "Тема",
    theme_description: "Применяется немедленно и сохраняется локально на этом устройстве.",
    light: "Свет",
    dark: "Темный",
    light_theme: "Светлая тема",
    light_theme_description: "Используется всякий раз, когда вышеуказанное явление превращается в свет.",
    dark_theme: "Темная тема",
    dark_theme_description: "Используется всякий раз, когда изображение выше становится темным.",
    system: "Система",
    system_default: "Система по умолчанию",
    language: "Язык",
    language_description: "Выберите предпочтительный язык дисплея для этого устройства.",
    english: "английский",
    simplified_chinese: "简体中文",
    traditional_chinese: "繁體中文",
    japanese: "日本語",
    korean: "한국어",
    german: "Deutsch",
    french: "Français",
    spanish: "Español",
    brazilian_portuguese: "Português (Brasil)",
    russian: "Русский",
    window_scale: "Масштаб окна",
    window_scale_description: "Масштабирует весь интерфейс рабочего стола на этом устройстве.",
    decrease_window_scale: "Уменьшить масштаб окна",
    increase_window_scale: "Увеличить масштаб окна",
    interface_font: "Шрифт интерфейса",
    interface_font_description: "Выберите один из шрифтов, установленных на этом устройстве. Шрифты редактора и терминала остаются неизменными.",
    system_ui: "Системный интерфейс",
    choose_interface_font: "Выбрать шрифт интерфейса",
    interface_font_size: "Размер шрифта интерфейса",
    interface_font_size_description: "Устанавливает размер шрифта базового пользовательского интерфейса в пикселях.",
    interface_font_weight: "Вес шрифта интерфейса",
    interface_font_weight_description: "Устанавливает толщину шрифта базового пользовательского интерфейса.",
    code_font: "Шрифт кода",
    code_font_description: "Применяется к блокам кода, поверхностям терминалов и встроенному редактору.",
    system_monospace: "Система моноширинная",
    choose_code_font: "Выберите шрифт кода",
    code_font_size: "Размер шрифта кода",
    code_font_size_description: "Устанавливает размер шрифта рендеринга кода в пикселях.",
    code_font_weight: "Вес шрифта кода",
    code_font_weight_description: "Устанавливает толщину шрифта рендеринга кода.",
    session_turn_preview_rail: "Панель предварительного просмотра сеанса",
    session_turn_preview_rail_description: "Показывать предварительный просмотр поворота разговора слева внутри сеансов агента.",
    show_agent_generation_status: "Статус создания агента",
    show_agent_generation_status_description: "Покажите текущую фазу агента, затраченное время, вызовы инструментов и скорость токена над композитором во время генерации.",
    session_content_width: "Ширина содержимого сеанса",
    session_content_width_description: "Управляет общей шириной сообщений сеанса и композитора.",
    session_content_width_narrow: "Узкий",
    session_content_width_standard: "Стандартный",
    session_content_width_full: "Полная ширина",
    reasoning_display_mode: "Отображение рассуждений",
    reasoning_display_mode_description: "Выберите, будут ли живые рассуждения оставаться внизу или на временной шкале разговора.",
    reasoning_display_latest: "Последние внизу",
    reasoning_display_timeline: "В хронологии",
    reasoning_expanded_by_default: "Развернуть рассуждения по умолчанию",
    reasoning_expanded_by_default_description: "Открыть содержимое рассуждений по умолчанию; Свернутое содержимое всегда можно развернуть из своей строки.",
    reasoning_expansion_mode: "Расширение рассуждений",
    reasoning_expansion_mode_description: "Выберите, как будет отображаться мысль, пока агент думает: весь текст по мере его роста или окно фиксированной высоты, в котором будут видны только самые новые строки.",
    reasoning_expansion_full: "Полный рендер",
    reasoning_expansion_window: "Окно рендеринга",
    enhanced_command_execution_display: "Рендеринг командной карты",
    enhanced_command_execution_display_description: "Отображайте выполнение команд как отдельные подробные карты. Если этот параметр отключен, включите их в сворачиваемый дисплей активности инструмента.",
    enhanced_file_operation_display: "Рендеринг карты редактирования файла",
    enhanced_file_operation_display_description: "Отрисовывайте изменения файлов как отдельные карты различий. Если этот параметр отключен, включите их в сворачиваемый дисплей активности инструмента.",
    auto_collapse_tool_calls: "Автоматически сворачивать вызовы инструментов",
    auto_collapse_tool_calls_description: "Объединяет последовательные вызовы инструментов в одну строку-сводку, пока Agent работает. Разверните, чтобы увидеть каждый вызов.",
    decrease_font_size: "Уменьшить размер шрифта",
    increase_font_size: "Увеличить размер шрифта",
    decrease_font_weight: "Уменьшить толщину шрифта",
    increase_font_weight: "Увеличить толщину шрифта",
    command_palette_open: "Глобальный поиск",
    command_palette_placeholder: "Поиск сессий, агентов, настроек и действий",
    command_palette_recent: "Последние сессии",
    command_palette_sessions: "Сессии",
    command_palette_agents: "Агенты",
    command_palette_agent_config_hint: "Открыть в Центре конфигурации",
    command_palette_settings: "Настройки",
    command_palette_actions: "Быстрые действия",
    command_palette_no_results: "Нет соответствующих сеансов, агентов, настроек или действий.",
    command_palette_loading: "Индексирование содержимого сеанса…",
    command_palette_hint: "↑↓ для навигации · ↵ для открытия · Esc для закрытия",
    command_palette_close: "Закрыть поиск",
    sidebar_new_session: "Новый чат",
    sidebar_providers: "Центр конфигурации",
    sidebar_projects: "Проекты",
    sidebar_no_matching_sessions: "Нет подходящих сеансов",
    sidebar_new_project: "Новый проект",
    sidebar_import_sessions: "Импортировать сеансы",
    sidebar_no_sessions: "Нет сеансов",
    sidebar_delete_project: "Удалить проект",
    sidebar_collapse_all: "Свернуть все сеансы",
    sidebar_restore: "Восстановление сеансов",
    sidebar_batch: "Пакетные сеансы",
    sidebar_exit_batch: "Выйти из пакетного режима",
    sidebar_select_all: "Выбрать все",
    sidebar_clear: "Очистить",
    sidebar_delete_selected: "Удалить выбранное",
    sidebar_archive_selected: "Архив выбран",
    sidebar_pin: "Приколоть",
    sidebar_unpin: "Открепить",
    sidebar_pinned: "Закреплено",
    sidebar_rename: "Переименовать",
    sidebar_delete: "Удалить",
    sidebar_rename_placeholder: "Название сессии",
    sidebar_rename_empty: "Введите название сеанса.",
    sidebar_rename_failed: "Переименовать не удалось.",
    sidebar_cancel: "Отмена",
    sidebar_confirm_delete_session: "Удалить сеанс?",
    sidebar_confirm_delete_project: "Удалить проект?",
    sidebar_group_stem: "Группа сеансов",
    sidebar_group_rename_placeholder: "Имя группы сеансов",
    sidebar_group_rename_empty: "Введите имя группы сеансов.",
    sidebar_group_new_from_selection: "Новая группа сеансов",
    sidebar_group_add_to: "Добавить в группу сеансов",
    sidebar_group_remove_from: "Удалить из группы сеансов",
    sidebar_group_dissolve: "Распустить группу сеансов",
    sidebar_group_auto_continue: "Автоматическое продолжение (все сеансы)",
    sidebar_group_merge_panes: "Объединение панелей",
    sidebar_group_split_pane: "Разделить панель",
    sidebar_group_confirm_delete: "Удалить группу сеансов?",
    sidebar_group_other_worktree: "Группа сеансов может содержать сеансы только из одного рабочего дерева.",
    sidebar_state_pending: "В ОЖИДАНИИ",
    sidebar_needs_input: "Ожидание вашего одобрения или ввода",
    sidebar_state_initializing: "ИНИТ",
    sidebar_state_error: "ОШИБКА",
    sidebar_state_archived: "В АРХИВЕ",
    sidebar_yesterday: "Вчера",
};

pub fn apply_locale(mode: LocaleMode) -> ResolvedLocale {
    let locale = resolve_locale(mode, system_locale());
    store_current_locale(locale.code());
    gpui_component::set_locale(locale.tag());
    locale
}

/// The locale the workbench is currently rendering in.
///
/// Reads the value [`apply_locale`] stored; the system tag is not re-parsed on
/// every lookup.
pub fn current_locale() -> ResolvedLocale {
    ResolvedLocale::from_code(load_current_locale())
}

/// The process-wide locale in the shared, platform-neutral form.
///
/// The desktop's snapshot carries a few strings the shared table cannot know
/// about, but a split or a phrase that every native client must draw the same
/// way lives on [`SharedLocale`] so no client owns a second copy of it. This is
/// the bridge between the desktop's own resolved locale and that table.
pub fn shared_locale() -> SharedLocale {
    current_locale().shared()
}

/// The resolved locale expressed as the preference a dialog can hold.
///
/// A component that resolves its own strings from a [`LocaleMode`] — the
/// directory picker does — needs the mode that is in force, and the resolved
/// locale is the only thing this module keeps.
pub fn current_locale_mode() -> LocaleMode {
    match current_locale() {
        ResolvedLocale::En => LocaleMode::En,
        ResolvedLocale::ZhCn => LocaleMode::ZhCn,
        ResolvedLocale::ZhTw => LocaleMode::ZhTw,
        ResolvedLocale::Ja => LocaleMode::Ja,
        ResolvedLocale::Ko => LocaleMode::Ko,
        ResolvedLocale::De => LocaleMode::De,
        ResolvedLocale::Fr => LocaleMode::Fr,
        ResolvedLocale::Es => LocaleMode::Es,
        ResolvedLocale::PtBr => LocaleMode::PtBr,
        ResolvedLocale::Ru => LocaleMode::Ru,
    }
}

pub fn current_strings() -> &'static Strings {
    strings(current_locale())
}

pub fn text_for(
    locale: ResolvedLocale,
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
) -> &'static str {
    match locale {
        ResolvedLocale::En => en,
        ResolvedLocale::ZhCn => zh_cn,
        ResolvedLocale::ZhTw => zh_tw,
        // The added languages carry no argument at the call site: their copy is
        // keyed by the English sentence in the shared table.
        other => vibex_ui::locale_copy::localized(other.shared(), en),
    }
}

pub fn text(en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
    text_for(current_locale(), en, zh_cn, zh_tw)
}

pub fn text_filled_for(
    locale: ResolvedLocale,
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
    args: &[(&str, String)],
) -> String {
    locale.shared().text_filled(en, zh_cn, zh_tw, args)
}

pub fn text_filled(
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
    args: &[(&str, String)],
) -> String {
    text_filled_for(current_locale(), en, zh_cn, zh_tw, args)
}

/// The runtime's own name for an Agent account, said in the reader's language.
///
/// The runtime writes one account label for every client, and writes it in
/// English, because an Agent account is the product's own concept rather than a
/// name the reader chose. A stored label keeps whatever the runtime wrote when
/// the turn ran — including the wording it used before the account was renamed
/// — and this is what turns either into the reader's name. Anything that is not
/// the runtime's wording, such as a Provider Profile's own name, is returned
/// exactly as written, and the account hint behind the name is kept.
pub fn agent_account_display_label(label: &str) -> String {
    let account = text("Agent account", "Agent 账户", "Agent 帳戶");
    match vibex_core::agent_account_label_hint(label) {
        Some("") => account.to_string(),
        Some(hint) => format!("{account} - {hint}"),
        None => label.to_string(),
    }
}

#[derive(Clone, Copy)]
struct MessageTranslation {
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
}

const ERROR_MESSAGES: &[MessageTranslation] = &[
    MessageTranslation {
        en: "Runtime selection is not ready",
        zh_cn: "运行时选择尚未就绪",
        zh_tw: "執行環境選擇尚未就緒",
    },
    MessageTranslation {
        en: "Attachment save location is unavailable",
        zh_cn: "附件保存位置不可用",
        zh_tw: "附件儲存位置無法使用",
    },
    MessageTranslation {
        en: "Select a session before creating a terminal",
        zh_cn: "请先选择会话，再创建终端",
        zh_tw: "請先選擇會話，再建立終端機",
    },
    MessageTranslation {
        en: "No available Agent runtime is configured",
        zh_cn: "尚未配置可用的 Agent 运行时",
        zh_tw: "尚未設定可用的 Agent 執行環境",
    },
    MessageTranslation {
        en: "No enabled Agent is available",
        zh_cn: "没有可用的已启用 Agent",
        zh_tw: "沒有可用的已啟用 Agent",
    },
    MessageTranslation {
        en: "Enter a session title.",
        zh_cn: "请输入会话标题。",
        zh_tw: "請輸入會話標題。",
    },
    MessageTranslation {
        en: "The editor is not ready to save or has an external conflict",
        zh_cn: "编辑器尚未准备好保存，或文件存在外部冲突",
        zh_tw: "編輯器尚未準備好儲存，或檔案存在外部衝突",
    },
    MessageTranslation {
        en: "Select one or more changes first",
        zh_cn: "请先选择一项或多项更改",
        zh_tw: "請先選擇一項或多項變更",
    },
    MessageTranslation {
        en: "Another Git mutation is already running",
        zh_cn: "另一项 Git 操作正在运行",
        zh_tw: "另一項 Git 操作正在執行",
    },
    MessageTranslation {
        en: "worktree name must be non-empty and bounded",
        zh_cn: "Worktree 名称不能为空且长度必须受限",
        zh_tw: "Worktree 名稱不能為空且長度必須受限",
    },
    MessageTranslation {
        en: "custom worktree path must be non-empty and bounded",
        zh_cn: "自定义 Worktree 路径不能为空且长度必须受限",
        zh_tw: "自訂 Worktree 路徑不能為空且長度必須受限",
    },
    MessageTranslation {
        en: "custom worktree path must be absolute",
        zh_cn: "自定义 Worktree 路径必须是绝对路径",
        zh_tw: "自訂 Worktree 路徑必須是絕對路徑",
    },
    MessageTranslation {
        en: "custom worktree path already exists",
        zh_cn: "自定义 Worktree 路径已存在",
        zh_tw: "自訂 Worktree 路徑已存在",
    },
    MessageTranslation {
        en: "custom worktree path is already owned by a managed worktree",
        zh_cn: "自定义路径已属于另一个托管 Worktree",
        zh_tw: "自訂路徑已屬於另一個受管 Worktree",
    },
    MessageTranslation {
        en: "custom worktree path must be outside the repository checkout",
        zh_cn: "自定义 Worktree 路径必须位于仓库目录之外",
        zh_tw: "自訂 Worktree 路徑必須位於儲存庫目錄之外",
    },
    MessageTranslation {
        en: "custom worktree path must be outside an existing project workspace",
        zh_cn: "自定义 Worktree 路径必须位于现有项目工作区之外",
        zh_tw: "自訂 Worktree 路徑必須位於現有專案工作區之外",
    },
    MessageTranslation {
        en: "project Git eligibility changed before worktree creation",
        zh_cn: "创建 Worktree 前项目 Git 状态已变化，请重试",
        zh_tw: "建立 Worktree 前專案 Git 狀態已變更，請重試",
    },
    MessageTranslation {
        en: "A workspace-relative path is required",
        zh_cn: "请输入工作区相对路径",
        zh_tw: "請輸入工作區相對路徑",
    },
    MessageTranslation {
        en: "Workspace switch is waiting because one or more editor buffers are dirty",
        zh_cn: "一个或多个编辑器缓冲区存在未保存更改，工作区切换正在等待",
        zh_tw: "一個或多個編輯器緩衝區存在未儲存變更，工作區切換正在等待",
    },
    MessageTranslation {
        en: "Terminal session is no longer available",
        zh_cn: "终端会话已不可用",
        zh_tw: "終端機會話已無法使用",
    },
    MessageTranslation {
        en: "Unpin the tab before closing it",
        zh_cn: "请先取消固定标签页，再将其关闭",
        zh_tw: "請先取消固定分頁，再將其關閉",
    },
    MessageTranslation {
        en: "Save or discard the dirty editor before closing it",
        zh_cn: "请先保存或放弃编辑器中的更改，再将其关闭",
        zh_tw: "請先儲存或捨棄編輯器中的變更，再將其關閉",
    },
    MessageTranslation {
        en: "Pinned or dirty tabs were kept open",
        zh_cn: "已固定或存在未保存更改的标签页仍保持打开",
        zh_tw: "已固定或存在未儲存變更的分頁仍保持開啟",
    },
    MessageTranslation {
        en: "Another file mutation is already running",
        zh_cn: "另一项文件操作正在运行",
        zh_tw: "另一項檔案操作正在執行",
    },
    MessageTranslation {
        en: "Unsupported binary file",
        zh_cn: "不支持预览此二进制文件",
        zh_tw: "不支援預覽此二進位檔案",
    },
    MessageTranslation {
        en: "Unsupported image format",
        zh_cn: "不支持此图片格式",
        zh_tw: "不支援此圖片格式",
    },
    MessageTranslation {
        en: "The image could not be decoded",
        zh_cn: "无法解码此图片",
        zh_tw: "無法解碼此圖片",
    },
    MessageTranslation {
        en: "Image exceeds the native preview budget",
        zh_cn: "图片超过原生预览大小限制",
        zh_tw: "圖片超過原生預覽大小限制",
    },
    MessageTranslation {
        en: "Corrupt UI state was detected; recovery is waiting for the runtime lock",
        zh_cn: "检测到界面状态损坏；正在等待运行时锁以执行恢复",
        zh_tw: "偵測到介面狀態損毀；正在等待執行環境鎖定以執行復原",
    },
    MessageTranslation {
        en: "Corrupt UI state was quarantined and defaults were restored",
        zh_cn: "已隔离损坏的界面状态并恢复默认设置",
        zh_tw: "已隔離損毀的介面狀態並復原預設設定",
    },
    MessageTranslation {
        en: "Management runtime is not connected",
        zh_cn: "管理运行时未连接",
        zh_tw: "管理執行環境未連線",
    },
    MessageTranslation {
        en: "Model id is required",
        zh_cn: "模型 ID 为必填项",
        zh_tw: "模型 ID 為必填欄位",
    },
    MessageTranslation {
        en: "Select an Agent before creating a provider profile",
        zh_cn: "请先选择 Agent，再创建供应商配置",
        zh_tw: "請先選擇 Agent，再建立供應商設定",
    },
    MessageTranslation {
        en: "Provider profile name is required",
        zh_cn: "供应商配置名称为必填项",
        zh_tw: "供應商設定名稱為必填欄位",
    },
    MessageTranslation {
        en: "Provider profile identity is invalid",
        zh_cn: "供应商配置标识无效",
        zh_tw: "供應商設定識別碼無效",
    },
    MessageTranslation {
        en: "model interface is not supported by the selected Agent projection descriptor",
        zh_cn: "该 Agent 不支持所选模型的接口协议",
        zh_tw: "該 Agent 不支援所選模型的介面協定",
    },
    MessageTranslation {
        en: "Invalid Agent id",
        zh_cn: "Agent 标识无效",
        zh_tw: "Agent 識別碼無效",
    },
    MessageTranslation {
        en: "Only enabled provider profiles can join failover",
        zh_cn: "只有已启用的供应商配置才能加入故障转移",
        zh_tw: "只有已啟用的供應商設定才能加入故障轉移",
    },
    MessageTranslation {
        en: "MCP server was not found",
        zh_cn: "未找到 MCP 服务器",
        zh_tw: "找不到 MCP 伺服器",
    },
    MessageTranslation {
        en: "Skill was not found",
        zh_cn: "未找到 Skill",
        zh_tw: "找不到 Skill",
    },
    MessageTranslation {
        en: "Select exactly two nodes to create an edge",
        zh_cn: "请选择两个节点来创建连线",
        zh_tw: "請選擇兩個節點來建立連線",
    },
    MessageTranslation {
        en: "Graph changed elsewhere. Draft preserved; reload before retrying.",
        zh_cn: "自动化图已在其他位置发生更改。草稿已保留，请重新加载后重试。",
        zh_tw: "自動化圖已在其他位置發生變更。草稿已保留，請重新載入後重試。",
    },
    MessageTranslation {
        en: "A graph title and at least one node are required",
        zh_cn: "自动化图标题和至少一个节点为必填项",
        zh_tw: "自動化圖標題和至少一個節點為必填欄位",
    },
    MessageTranslation {
        en: "Open a workspace session before creating an automation graph",
        zh_cn: "请先打开工作区会话，再创建自动化图",
        zh_tw: "請先開啟工作區會話，再建立自動化圖",
    },
    MessageTranslation {
        en: "ACP command is required",
        zh_cn: "ACP 命令为必填项",
        zh_tw: "ACP 命令為必填欄位",
    },
    MessageTranslation {
        en: "Scheduled task title and prompt are required",
        zh_cn: "定时任务标题和提示词为必填项",
        zh_tw: "排程任務標題和提示詞為必填欄位",
    },
    MessageTranslation {
        en: "Open a workspace session before creating a scheduled task",
        zh_cn: "请先打开工作区会话，再创建定时任务",
        zh_tw: "請先開啟工作區會話，再建立排程任務",
    },
    MessageTranslation {
        en: "A node cannot connect to itself",
        zh_cn: "节点不能连接到自身",
        zh_tw: "節點不能連線到自身",
    },
    MessageTranslation {
        en: "The edge source node is missing",
        zh_cn: "连线的源节点不存在",
        zh_tw: "連線的來源節點不存在",
    },
    MessageTranslation {
        en: "The edge target node is missing",
        zh_cn: "连线的目标节点不存在",
        zh_tw: "連線的目標節點不存在",
    },
    MessageTranslation {
        en: "The edge already exists",
        zh_cn: "该连线已存在",
        zh_tw: "該連線已存在",
    },
    MessageTranslation {
        en: "Automation graph title is required",
        zh_cn: "自动化图标题为必填项",
        zh_tw: "自動化圖標題為必填欄位",
    },
    MessageTranslation {
        en: "Add at least one automation node",
        zh_cn: "请至少添加一个自动化节点",
        zh_tw: "請至少新增一個自動化節點",
    },
    MessageTranslation {
        en: "Node ids must be unique",
        zh_cn: "节点标识必须唯一",
        zh_tw: "節點識別碼必須唯一",
    },
    MessageTranslation {
        en: "Node title is required",
        zh_cn: "节点标题为必填项",
        zh_tw: "節點標題為必填欄位",
    },
    MessageTranslation {
        en: "Save the graph before replacing its definition",
        zh_cn: "请先保存自动化图，再替换其定义",
        zh_tw: "請先儲存自動化圖，再取代其定義",
    },
    MessageTranslation {
        en: "Opened link in the system browser",
        zh_cn: "已在系统浏览器中打开链接",
        zh_tw: "已在系統瀏覽器中開啟連結",
    },
    MessageTranslation {
        en: "File operation completed",
        zh_cn: "文件操作已完成",
        zh_tw: "檔案操作已完成",
    },
    MessageTranslation {
        en: "Git operation completed",
        zh_cn: "Git 操作已完成",
        zh_tw: "Git 操作已完成",
    },
    MessageTranslation {
        en: "Current Agent work did not finish before the runtime switch deadline.",
        zh_cn: "当前 Agent 工作未能在运行时切换期限前完成。",
        zh_tw: "目前 Agent 工作未能在執行環境切換期限前完成。",
    },
    MessageTranslation {
        en: "Retry the selection after the current work finishes.",
        zh_cn: "请在当前工作完成后重试此选择。",
        zh_tw: "請在目前工作完成後重試此選擇。",
    },
    MessageTranslation {
        en: "The selected Agent runtime requires authentication.",
        zh_cn: "所选 Agent 运行时需要身份验证。",
        zh_tw: "所選 Agent 執行環境需要身分驗證。",
    },
    MessageTranslation {
        en: "Configure the selected Agent profile, then retry the selection.",
        zh_cn: "请配置所选 Agent 配置，然后重试此选择。",
        zh_tw: "請設定所選 Agent 設定，然後重試此選擇。",
    },
    MessageTranslation {
        en: "The selected Agent runtime configuration is unavailable.",
        zh_cn: "所选 Agent 运行时配置不可用。",
        zh_tw: "所選 Agent 執行環境設定無法使用。",
    },
    MessageTranslation {
        en: "Restore or reopen the project, or start the session in another workspace.",
        zh_cn: "请恢复或重新打开该项目，或在其他工作区中启动会话。",
        zh_tw: "請恢復或重新開啟該專案，或在其他工作區中啟動工作階段。",
    },
    MessageTranslation {
        en: "Restore the configured working directory, then retry the session.",
        zh_cn: "请恢复已配置的工作子目录，然后重试该会话。",
        zh_tw: "請恢復已設定的工作子目錄，然後重試該工作階段。",
    },
    MessageTranslation {
        en: "Review the selected Agent profile and model, then retry.",
        zh_cn: "请检查所选 Agent 配置和模型，然后重试。",
        zh_tw: "請檢查所選 Agent 設定和模型，然後重試。",
    },
    MessageTranslation {
        en: "Vibex could not reserve local runtime state because the database stayed busy.",
        zh_cn: "Vibex 无法锁定本地运行时状态，因为数据库持续繁忙。",
        zh_tw: "Vibex 無法鎖定本機執行環境狀態，因為資料庫持續忙碌。",
    },
    MessageTranslation {
        en: "Retry initialization shortly; no Agent work was started.",
        zh_cn: "请稍后重试初始化；Agent 尚未开始工作。",
        zh_tw: "請稍後重試初始化；Agent 尚未開始工作。",
    },
    MessageTranslation {
        en: "The selected Agent runtime could not be activated; the previous runtime remains available.",
        zh_cn: "无法激活所选 Agent 运行时；之前的运行时仍可使用。",
        zh_tw: "無法啟用所選 Agent 執行環境；先前的執行環境仍可使用。",
    },
    MessageTranslation {
        en: "Review the selected runtime configuration and retry.",
        zh_cn: "请检查所选运行时配置并重试。",
        zh_tw: "請檢查所選執行環境設定並重試。",
    },
    MessageTranslation {
        en: "An MCP server needs a name",
        zh_cn: "MCP 服务需要名称",
        zh_tw: "MCP 服務需要名稱",
    },
    MessageTranslation {
        en: "A stdio MCP server needs a command",
        zh_cn: "stdio MCP 服务需要命令",
        zh_tw: "stdio MCP 服務需要命令",
    },
    MessageTranslation {
        en: "An HTTP or SSE MCP server needs a URL",
        zh_cn: "HTTP 或 SSE MCP 服务需要 URL",
        zh_tw: "HTTP 或 SSE MCP 服務需要 URL",
    },
    MessageTranslation {
        en: "Each header line must use Name: value format",
        zh_cn: "每行请求头需使用 Name: value 格式",
        zh_tw: "每行請求標頭需使用 Name: value 格式",
    },
    MessageTranslation {
        en: "Select at least one Agent",
        zh_cn: "请至少选择一个 Agent",
        zh_tw: "請至少選擇一個 Agent",
    },
];

const ERROR_PREFIXES: &[MessageTranslation] = &[
    MessageTranslation {
        en: "UI state load failed: ",
        zh_cn: "界面状态加载失败：",
        zh_tw: "介面狀態載入失敗：",
    },
    MessageTranslation {
        en: "Preview configuration failed: ",
        zh_cn: "预览配置失败：",
        zh_tw: "預覽設定失敗：",
    },
    MessageTranslation {
        en: "agent overview task failed: ",
        zh_cn: "Agent 概览任务失败：",
        zh_tw: "Agent 概覽任務失敗：",
    },
    MessageTranslation {
        en: "right-rail plugin load failed: ",
        zh_cn: "右侧栏插件加载失败：",
        zh_tw: "右側欄外掛載入失敗：",
    },
    MessageTranslation {
        en: "right-rail reorder failed: ",
        zh_cn: "右侧栏排序失败：",
        zh_tw: "右側欄排序失敗：",
    },
    MessageTranslation {
        en: "session load task failed: ",
        zh_cn: "会话加载任务失败：",
        zh_tw: "會話載入任務失敗：",
    },
    MessageTranslation {
        en: "message submission failed: ",
        zh_cn: "消息发送失败：",
        zh_tw: "訊息傳送失敗：",
    },
    MessageTranslation {
        en: "The Agent session workspace is missing: ",
        zh_cn: "Agent 会话的工作目录已不存在：",
        zh_tw: "Agent 工作階段的工作目錄已不存在：",
    },
    MessageTranslation {
        en: "The Agent session working directory is missing: ",
        zh_cn: "Agent 会话的工作子目录已不存在：",
        zh_tw: "Agent 工作階段的工作子目錄已不存在：",
    },
    MessageTranslation {
        en: "clipboard image capture failed: ",
        zh_cn: "读取剪贴板图片失败：",
        zh_tw: "讀取剪貼簿圖片失敗：",
    },
    MessageTranslation {
        en: "image save failed: ",
        zh_cn: "图片保存失败：",
        zh_tw: "圖片儲存失敗：",
    },
    MessageTranslation {
        en: "terminal create task failed: ",
        zh_cn: "终端创建任务失败：",
        zh_tw: "終端機建立任務失敗：",
    },
    MessageTranslation {
        en: "terminal create failed: ",
        zh_cn: "终端创建失败：",
        zh_tw: "終端機建立失敗：",
    },
    MessageTranslation {
        en: "terminal close task failed: ",
        zh_cn: "终端关闭任务失败：",
        zh_tw: "終端機關閉任務失敗：",
    },
    MessageTranslation {
        en: "Terminal close failed: ",
        zh_cn: "终端关闭失败：",
        zh_tw: "終端機關閉失敗：",
    },
    MessageTranslation {
        en: "terminal close failed: ",
        zh_cn: "终端关闭失败：",
        zh_tw: "終端機關閉失敗：",
    },
    MessageTranslation {
        en: "terminal shell switch task failed: ",
        zh_cn: "终端 Shell 切换任务失败：",
        zh_tw: "終端機 Shell 切換任務失敗：",
    },
    MessageTranslation {
        en: "terminal shell switch failed: ",
        zh_cn: "终端 Shell 切换失败：",
        zh_tw: "終端機 Shell 切換失敗：",
    },
    MessageTranslation {
        en: "external import failed: ",
        zh_cn: "外部导入失败：",
        zh_tw: "外部匯入失敗：",
    },
    MessageTranslation {
        en: "Agent action failed: ",
        zh_cn: "Agent 操作失败：",
        zh_tw: "Agent 操作失敗：",
    },
    MessageTranslation {
        en: "session creation failed: ",
        zh_cn: "会话创建失败：",
        zh_tw: "會話建立失敗：",
    },
    MessageTranslation {
        en: "runtime switch failed: ",
        zh_cn: "运行时切换失败：",
        zh_tw: "執行環境切換失敗：",
    },
    MessageTranslation {
        en: "runtime cancel failed: ",
        zh_cn: "取消运行时切换失败：",
        zh_tw: "取消執行環境切換失敗：",
    },
    MessageTranslation {
        en: "session rename failed: ",
        zh_cn: "会话重命名失败：",
        zh_tw: "會話重新命名失敗：",
    },
    MessageTranslation {
        en: "session mutation failed: ",
        zh_cn: "会话操作失败：",
        zh_tw: "會話操作失敗：",
    },
    MessageTranslation {
        en: "UI state flush failed: ",
        zh_cn: "界面状态保存失败：",
        zh_tw: "介面狀態儲存失敗：",
    },
    MessageTranslation {
        en: "file tree task failed: ",
        zh_cn: "文件树加载任务失败：",
        zh_tw: "檔案樹載入任務失敗：",
    },
    MessageTranslation {
        en: "Git status task failed: ",
        zh_cn: "Git 状态任务失败：",
        zh_tw: "Git 狀態任務失敗：",
    },
    MessageTranslation {
        en: "Git history task failed: ",
        zh_cn: "Git 历史任务失败：",
        zh_tw: "Git 歷史任務失敗：",
    },
    MessageTranslation {
        en: "file save task failed: ",
        zh_cn: "文件保存任务失败：",
        zh_tw: "檔案儲存任務失敗：",
    },
    MessageTranslation {
        en: "file mutation task failed: ",
        zh_cn: "文件操作任务失败：",
        zh_tw: "檔案操作任務失敗：",
    },
    MessageTranslation {
        en: "Git diff task failed: ",
        zh_cn: "Git 差异任务失败：",
        zh_tw: "Git 差異任務失敗：",
    },
    MessageTranslation {
        en: "commit detail task failed: ",
        zh_cn: "提交详情任务失败：",
        zh_tw: "提交詳細資料任務失敗：",
    },
    MessageTranslation {
        en: "blame task failed: ",
        zh_cn: "Git 追溯任务失败：",
        zh_tw: "Git 追溯任務失敗：",
    },
    MessageTranslation {
        en: "Git mutation task failed: ",
        zh_cn: "Git 操作任务失败：",
        zh_tw: "Git 操作任務失敗：",
    },
    MessageTranslation {
        en: "MCP validation task failed: ",
        zh_cn: "MCP 验证任务失败：",
        zh_tw: "MCP 驗證任務失敗：",
    },
    MessageTranslation {
        en: "Skill validation task failed: ",
        zh_cn: "Skill 验证任务失败：",
        zh_tw: "Skill 驗證任務失敗：",
    },
    MessageTranslation {
        en: "management action failed: ",
        zh_cn: "管理操作失败：",
        zh_tw: "管理操作失敗：",
    },
    MessageTranslation {
        en: "Config center refresh failed: ",
        zh_cn: "配置中心刷新失败：",
        zh_tw: "配置中心重新整理失敗：",
    },
    MessageTranslation {
        en: "API Key loading failed: ",
        zh_cn: "API Key 加载失败：",
        zh_tw: "API Key 載入失敗：",
    },
    MessageTranslation {
        en: "Provider configuration save failed: ",
        zh_cn: "供应商配置保存失败：",
        zh_tw: "供應商設定儲存失敗：",
    },
    MessageTranslation {
        en: "Model detection failed: ",
        zh_cn: "模型探测失败：",
        zh_tw: "模型探測失敗：",
    },
    MessageTranslation {
        en: "Config center action failed: ",
        zh_cn: "配置中心操作失败：",
        zh_tw: "配置中心操作失敗：",
    },
    MessageTranslation {
        en: "MCP discovery failed: ",
        zh_cn: "MCP 探测失败：",
        zh_tw: "MCP 探測失敗：",
    },
    MessageTranslation {
        en: "MCP import failed: ",
        zh_cn: "MCP 导入失败：",
        zh_tw: "MCP 匯入失敗：",
    },
    MessageTranslation {
        en: "Skill discovery failed: ",
        zh_cn: "Skill 探测失败：",
        zh_tw: "Skill 探測失敗：",
    },
    MessageTranslation {
        en: "Skill import failed: ",
        zh_cn: "Skill 导入失败：",
        zh_tw: "Skill 匯入失敗：",
    },
    MessageTranslation {
        en: "Graph save failed: ",
        zh_cn: "自动化图保存失败：",
        zh_tw: "自動化圖儲存失敗：",
    },
    MessageTranslation {
        en: "Graph creation failed: ",
        zh_cn: "自动化图创建失败：",
        zh_tw: "自動化圖建立失敗：",
    },
    MessageTranslation {
        en: "Native export preview failed: ",
        zh_cn: "原生配置导出预览失败：",
        zh_tw: "原生設定匯出預覽失敗：",
    },
    MessageTranslation {
        en: "Scheduled task creation failed: ",
        zh_cn: "定时任务创建失败：",
        zh_tw: "排程任務建立失敗：",
    },
    MessageTranslation {
        en: "Saved image copy to ",
        zh_cn: "图片副本已保存到 ",
        zh_tw: "圖片副本已儲存到 ",
    },
    MessageTranslation {
        en: "Saved ",
        zh_cn: "已保存 ",
        zh_tw: "已儲存 ",
    },
    MessageTranslation {
        en: "Opened ",
        zh_cn: "已打开 ",
        zh_tw: "已開啟 ",
    },
];

fn translated_message<'a>(
    locale: ResolvedLocale,
    message: &'a str,
) -> Option<std::borrow::Cow<'a, str>> {
    for translation in ERROR_MESSAGES {
        if [translation.en, translation.zh_cn, translation.zh_tw].contains(&message) {
            return Some(std::borrow::Cow::Borrowed(text_for(
                locale,
                translation.en,
                translation.zh_cn,
                translation.zh_tw,
            )));
        }
    }
    for translation in ERROR_PREFIXES {
        for prefix in [translation.en, translation.zh_cn, translation.zh_tw] {
            if let Some(detail) = message.strip_prefix(prefix) {
                let localized_detail = if detail.contains("; ")
                    || detail
                        .split_once(": ")
                        .is_some_and(|(code, _)| is_stable_error_code(code))
                {
                    std::borrow::Cow::Owned(localize_error_message_for(locale, detail))
                } else {
                    std::borrow::Cow::Borrowed(detail)
                };
                return Some(std::borrow::Cow::Owned(format!(
                    "{}{}",
                    text_for(locale, translation.en, translation.zh_cn, translation.zh_tw,),
                    localized_detail
                )));
            }
        }
    }
    None
}

fn is_stable_error_code(value: &str) -> bool {
    value.contains('_')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn contains_han(value: &str) -> bool {
    value
        .chars()
        .any(|character| matches!(character, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'))
}

fn error_code_summary(locale: ResolvedLocale, code: &str) -> &'static str {
    let (en, zh_cn, zh_tw) = if code.contains("not_found") {
        (
            "The requested item was not found",
            "未找到请求的项目",
            "找不到要求的項目",
        )
    } else if code.contains("invalid") || code.contains("malformed") {
        ("The request is invalid", "请求无效", "要求無效")
    } else if code.contains("unavailable") || code.contains("not_ready") {
        (
            "The requested function is unavailable",
            "请求的功能不可用",
            "要求的功能無法使用",
        )
    } else if code == "repo_path_missing" || code == "workspace_root_missing" {
        // The path the operation needed is gone; nothing about the request was
        // missing, so this must not fall through to the "required information"
        // summary that made a deleted folder read like a form validation bug.
        (
            "The workspace folder no longer exists",
            "工作区文件夹已不存在",
            "工作區資料夾已不存在",
        )
    } else if code.ends_with("_path_missing") {
        ("The path no longer exists", "路径已不存在", "路徑已不存在")
    } else if code == "acp_restore_transient_failure" {
        (
            "Session restore failed due to a temporary network or runtime error",
            "由于临时网络或运行时错误，无法恢复会话",
            "由於暫時性網路或執行期錯誤，無法復原工作階段",
        )
    } else if code == "acp_restore_authentication_required"
        || code.contains("authentication_required")
    {
        (
            "Agent authentication is required",
            "需要先完成 Agent 身份验证",
            "需要先完成 Agent 身分驗證",
        )
    } else if code == "acp_restore_fatal_failure" || code == "acp_restore_failed" {
        ("Session restore failed", "恢复会话失败", "復原工作階段失敗")
    } else if code.contains("required") || code.contains("missing") {
        (
            "Required information is missing",
            "缺少必填信息",
            "缺少必填資訊",
        )
    } else if code == "git_pull_rebase_conflicts" {
        (
            "Pull with rebase stopped due to conflicts; resolve them and continue or abort rebase",
            "变基拉取遇到冲突，请解决冲突后继续或中止变基",
            "變基拉取遇到衝突，請解決衝突後繼續或中止變基",
        )
    } else if code == "git_pull_merge_conflicts" {
        (
            "Pull with merge stopped due to conflicts; resolve them and commit or abort merge",
            "合并拉取遇到冲突，请解决冲突后提交或中止合并",
            "合併拉取遇到衝突，請解決衝突後提交或中止合併",
        )
    } else if code == "git_pull_operation_in_progress" {
        (
            "Another Git merge or rebase is already in progress",
            "当前已有进行中的 Git 合并或变基操作，请先完成或中止",
            "目前已有進行中的 Git 合併或變基操作，請先完成或中止",
        )
    } else if code == "git_push_rejected_non_fast_forward" {
        (
            "Remote has newer commits; pull and integrate before pushing",
            "远端已有新提交，请先拉取整合后再推送",
            "遠端已有新提交，請先拉取整合後再推送",
        )
    } else if code == "git_push_upstream_mismatch" {
        (
            "The upstream branch name does not match the current branch",
            "当前分支名与上游分支名不一致，请明确选择推送目标",
            "目前分支名與上游分支名不一致，請明確選擇推送目標",
        )
    } else if code == "git_push_detached_head" {
        (
            "Cannot push automatically from a detached HEAD",
            "当前处于分离头指针状态，无法自动推送",
            "目前處於分離頭指標狀態，無法自動推送",
        )
    } else if code == "git_push_no_origin" {
        (
            "Remote 'origin' is not configured",
            "未配置名为 origin 的远端仓库，无法自动推送",
            "未設定名為 origin 的遠端儲存庫，無法自動推送",
        )
    } else if code == "git_push_target_incomplete" {
        (
            "Push target requires both remote and branch",
            "推送目标需要同时指定远端和分支",
            "推送目標需要同時指定遠端和分支",
        )
    } else if code == "git_command_failed" {
        ("Git command failed", "Git 命令执行失败", "Git 命令執行失敗")
    } else if code.contains("conflict") || code.contains("revision_changed") {
        (
            "The current state conflicts with this operation",
            "当前状态与此操作冲突",
            "目前狀態與此操作衝突",
        )
    } else if code.contains("diverged") || code.contains("fast_forward") {
        (
            "The branch cannot fast-forward to its upstream",
            "本地分支无法快进到远端",
            "本地分支無法快進到遠端",
        )
    } else if code.contains("no_upstream") {
        (
            "The branch has no upstream to pull from",
            "当前分支没有可拉取的远端分支",
            "目前分支沒有可拉取的遠端分支",
        )
    } else if code.contains("not_git") || code.contains("not_working_tree") {
        (
            "This folder is not a Git repository",
            "此目录不是 Git 仓库",
            "此目錄不是 Git 儲存庫",
        )
    } else if code.contains("denied") || code.contains("permission") || code.contains("forbidden") {
        ("Permission was denied", "权限不足", "權限不足")
    } else if code.contains("timeout") || code.contains("timed_out") {
        ("The operation timed out", "操作超时", "操作逾時")
    } else if code.contains("already_exists") {
        (
            "The requested item already exists",
            "请求的项目已存在",
            "要求的項目已存在",
        )
    } else {
        ("The operation failed", "操作失败", "操作失敗")
    };
    text_for(locale, en, zh_cn, zh_tw)
}

pub fn localize_error_message_for(locale: ResolvedLocale, message: &str) -> String {
    if let Some(translated) = translated_message(locale, message) {
        return translated.into_owned();
    }
    // The runtime's own failures are translated once in `vibex-ui`, so a
    // surface that only has the sentence can reuse that copy instead of
    // growing a second table here.
    if let Some(translated) = vibex_ui::error_copy::known_message(locale.shared(), message) {
        return translated.to_string();
    }

    if let Some((code, detail)) = message.split_once(": ")
        && is_stable_error_code(code)
    {
        let translated_detail = translated_message(locale, detail)
            .map(|value| value.into_owned())
            .or_else(|| vibex_ui::error_copy::known_error_message(locale.shared(), code, detail));
        let detail = translated_detail.unwrap_or_else(|| {
            if let Some((head, tail)) = detail.split_once("\n\n")
                && !tail.trim().is_empty()
            {
                let translated_head = translated_message(locale, head)
                    .map(|value| value.into_owned())
                    .or_else(|| {
                        vibex_ui::error_copy::known_error_message(locale.shared(), code, head)
                    })
                    .unwrap_or_else(|| match locale {
                        ResolvedLocale::En if !contains_han(head) => head.to_string(),
                        ResolvedLocale::ZhCn | ResolvedLocale::ZhTw if contains_han(head) => {
                            head.to_string()
                        }
                        _ => error_code_summary(locale, code).to_string(),
                    });
                return format!("{translated_head}\n\n{}", tail.trim());
            }
            match locale {
                ResolvedLocale::En if !contains_han(detail) => detail.to_string(),
                ResolvedLocale::ZhCn | ResolvedLocale::ZhTw if contains_han(detail) => {
                    detail.to_string()
                }
                _ => error_code_summary(locale, code).to_string(),
            }
        });
        return format!("{code}: {detail}");
    }

    if message.contains("; ") {
        return message
            .split("; ")
            .map(|part| localize_error_message_for(locale, part))
            .collect::<Vec<_>>()
            .join(text_for(locale, "; ", "；", "；"));
    }

    match locale {
        ResolvedLocale::En if !contains_han(message) => message.to_string(),
        ResolvedLocale::En => "Operation failed".to_string(),
        ResolvedLocale::ZhCn if contains_han(message) => message.to_string(),
        ResolvedLocale::ZhTw if contains_han(message) => message.to_string(),
        ResolvedLocale::ZhCn => format!("操作失败（诊断信息：{message}）"),
        ResolvedLocale::ZhTw => format!("操作失敗（診斷資訊：{message}）"),
        other => {
            let prefix = text_for(other, "Operation failed", "操作失败", "操作失敗");
            if contains_han(message) {
                prefix.to_string()
            } else {
                format!("{prefix} ({message})")
            }
        }
    }
}

pub fn localize_error_message(message: &str) -> String {
    localize_error_message_for(current_locale(), message)
}

pub fn localize_ui_message_for(locale: ResolvedLocale, message: &str) -> String {
    translated_message(locale, message)
        .map(|message| message.into_owned())
        .unwrap_or_else(|| message.to_string())
}

pub fn localize_ui_message(message: &str) -> String {
    localize_ui_message_for(current_locale(), message)
}

/// The locale the operating system reports, resolved once per process.
///
/// The borrow is `'static` on purpose: the render path calls this many times per
/// frame, and handing back an owned copy made every `strings()` lookup allocate.
pub fn system_locale() -> Option<&'static str> {
    static SYSTEM_LOCALE: OnceLock<Option<String>> = OnceLock::new();
    SYSTEM_LOCALE
        .get_or_init(|| {
            sys_locale::get_locale()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    ["LC_ALL", "LC_MESSAGES", "LANG"]
                        .into_iter()
                        .find_map(|key| {
                            std::env::var(key)
                                .ok()
                                .filter(|value| !value.trim().is_empty())
                        })
                })
                .or_else(|| {
                    let locale = gpui_component::locale().to_string();
                    (!locale.trim().is_empty()).then_some(locale)
                })
        })
        .as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_modes_resolve_without_hidden_fallbacks() {
        assert_eq!(
            resolve_locale(LocaleMode::En, Some("zh_CN")),
            ResolvedLocale::En
        );
        assert_eq!(
            resolve_locale(LocaleMode::ZhCn, Some("en_US")),
            ResolvedLocale::ZhCn
        );
        assert_eq!(
            resolve_locale(LocaleMode::ZhTw, Some("en_US")),
            ResolvedLocale::ZhTw
        );
        assert_eq!(
            resolve_locale(LocaleMode::System, Some("zh_TW.UTF-8")),
            ResolvedLocale::ZhTw
        );
        assert_eq!(
            resolve_locale(LocaleMode::System, Some("zh_CN.UTF-8")),
            ResolvedLocale::ZhCn
        );
        assert_eq!(
            resolve_locale(LocaleMode::System, Some("zh-HK")),
            ResolvedLocale::ZhTw
        );
        assert_eq!(
            resolve_locale(LocaleMode::System, Some("en_US.UTF-8")),
            ResolvedLocale::En
        );
    }

    /// The added languages are real tables, not the English one with a
    /// different `locale` field: a page drawn in Japanese must not read English.
    #[test]
    fn every_added_language_has_its_own_copy_table() {
        assert_eq!(strings(ResolvedLocale::Ja).locale, ResolvedLocale::Ja);
        assert_eq!(strings(ResolvedLocale::De).settings, "Einstellungen");
        assert_eq!(strings(ResolvedLocale::Fr).general, "Général");
        assert_eq!(strings(ResolvedLocale::Ru).retry, "Повторить попытку");
        assert_eq!(strings(ResolvedLocale::Ko).sidebar_cancel, "취소");
        assert_eq!(strings(ResolvedLocale::Es).language, "Idioma");
        // Portuguese ships as the Brazilian variant.
        assert_eq!(strings(ResolvedLocale::PtBr).locale, ResolvedLocale::PtBr);
        assert_ne!(
            strings(ResolvedLocale::PtBr).settings,
            strings(ResolvedLocale::En).settings
        );

        // No table may fall back to English for a field the others translate.
        for locale in ResolvedLocale::ALL {
            let table = strings(locale);
            assert_eq!(table.locale, locale);
            assert!(!table.settings.trim().is_empty(), "{locale:?} settings");
            assert!(!table.sidebar_cancel.trim().is_empty(), "{locale:?} cancel");
        }
    }

    /// A language the build does not carry resolves from its system tag to
    /// English rather than to a neighbouring language.
    #[test]
    fn the_added_languages_resolve_from_their_system_tags() {
        for (tag, expected) in [
            ("ja_JP.UTF-8", ResolvedLocale::Ja),
            ("ko-KR", ResolvedLocale::Ko),
            ("de_DE.UTF-8", ResolvedLocale::De),
            ("fr_FR.UTF-8", ResolvedLocale::Fr),
            ("es_ES.UTF-8", ResolvedLocale::Es),
            ("pt_BR.UTF-8", ResolvedLocale::PtBr),
            ("ru_RU.UTF-8", ResolvedLocale::Ru),
            ("th_TH.UTF-8", ResolvedLocale::En),
        ] {
            assert_eq!(
                resolve_locale(LocaleMode::System, Some(tag)),
                expected,
                "{tag}"
            );
        }
    }

    /// The preference a resolved locale came from.
    fn locale_mode_for(locale: ResolvedLocale) -> LocaleMode {
        match locale {
            ResolvedLocale::En => LocaleMode::En,
            ResolvedLocale::ZhCn => LocaleMode::ZhCn,
            ResolvedLocale::ZhTw => LocaleMode::ZhTw,
            ResolvedLocale::Ja => LocaleMode::Ja,
            ResolvedLocale::Ko => LocaleMode::Ko,
            ResolvedLocale::De => LocaleMode::De,
            ResolvedLocale::Fr => LocaleMode::Fr,
            ResolvedLocale::Es => LocaleMode::Es,
            ResolvedLocale::PtBr => LocaleMode::PtBr,
            ResolvedLocale::Ru => LocaleMode::Ru,
        }
    }

    /// A stored language choice survives the round trip and comes back as the
    /// same mode, which is what the picker has to show selected.
    #[test]
    fn every_language_mode_round_trips_through_the_resolved_locale() {
        for mode in [
            LocaleMode::En,
            LocaleMode::ZhCn,
            LocaleMode::ZhTw,
            LocaleMode::Ja,
            LocaleMode::Ko,
            LocaleMode::De,
            LocaleMode::Fr,
            LocaleMode::Es,
            LocaleMode::PtBr,
            LocaleMode::Ru,
        ] {
            let resolved = resolve_locale(mode, Some("en_US.UTF-8"));
            assert_eq!(locale_mode_for(resolved), mode, "{mode:?}");
        }
    }

    /// `text()` translates the added languages from the shared catalogue and
    /// shows the English sentence it was given when there is no row yet.
    #[test]
    fn text_translates_the_added_languages_and_falls_back_to_english() {
        assert_eq!(
            text_for(ResolvedLocale::De, "Settings", "设置", "設定"),
            "Einstellungen"
        );
        assert_eq!(
            text_for(ResolvedLocale::Ja, "Settings", "设置", "設定"),
            "設定"
        );
        assert_eq!(
            text_for(ResolvedLocale::ZhCn, "Settings", "设置", "設定"),
            "设置"
        );
        let unseen = "a sentence the catalogue has never seen";
        assert_eq!(text_for(ResolvedLocale::Ru, unseen, "", ""), unseen);
    }

    /// The English column is what the catalogue is keyed by, so a call site that
    /// renames its English sentence is a missing translation until the table is
    /// regenerated. This is the test that notices.
    #[test]
    fn the_english_column_is_covered_by_the_copy_catalogue() {
        let table = strings(ResolvedLocale::En);
        let fields: [(&str, &str); 8] = [
            ("settings", table.settings),
            ("cancel", table.sidebar_cancel),
            ("retry", table.retry),
            ("general", table.general),
            ("language", table.language),
            ("theme", table.theme),
            ("appearance", table.appearance),
            ("workbench", table.workbench),
        ];
        for (name, english) in fields {
            for locale in [
                ResolvedLocale::Ja,
                ResolvedLocale::Ko,
                ResolvedLocale::De,
                ResolvedLocale::Fr,
                ResolvedLocale::Es,
                ResolvedLocale::PtBr,
                ResolvedLocale::Ru,
            ] {
                assert!(
                    vibex_ui::locale_copy::row_for(english).is_some(),
                    "{name} is missing from the catalogue"
                );
                assert_ne!(
                    vibex_ui::locale_copy::localized(locale.shared(), english),
                    english,
                    "{name} has no {locale:?} translation"
                );
            }
        }
    }

    #[test]
    fn locale_tags_and_settings_strings_cover_all_supported_languages() {
        assert_eq!(ResolvedLocale::En.tag(), "en");
        assert_eq!(ResolvedLocale::ZhCn.tag(), "zh-CN");
        assert_eq!(ResolvedLocale::ZhTw.tag(), "zh-TW");
        assert_eq!(ResolvedLocale::Ja.tag(), "ja");
        assert_eq!(ResolvedLocale::Ko.tag(), "ko");
        assert_eq!(ResolvedLocale::De.tag(), "de");
        assert_eq!(ResolvedLocale::Fr.tag(), "fr");
        assert_eq!(ResolvedLocale::Es.tag(), "es");
        assert_eq!(ResolvedLocale::PtBr.tag(), "pt-BR");
        assert_eq!(ResolvedLocale::Ru.tag(), "ru");
        // The picker lists every shipped language plus System.
        assert_eq!(ResolvedLocale::ALL.len(), 10);

        assert_eq!(strings(ResolvedLocale::En).settings, "Settings");
        assert_eq!(strings(ResolvedLocale::ZhCn).settings, "设置");
        assert_eq!(strings(ResolvedLocale::ZhTw).settings, "設定");
        assert_eq!(strings(ResolvedLocale::En).general, "General");
        assert_eq!(strings(ResolvedLocale::ZhCn).theme, "主题");
        assert_eq!(strings(ResolvedLocale::ZhTw).undo_changes, "撤銷變更");
        // The bar's empty state names all three triggers, in the order the
        // composer answers them: `/` for commands, `@` for a file, a session or
        // an Agent, `$` for a Skill. It stays one sentence so it still reads as
        // a hint rather than text the reader typed.
        assert_eq!(
            strings(ResolvedLocale::ZhCn).message_agent,
            "输入消息，或输入 / 唤出命令、@ 引用文件、会话或 Agent、$ 调用 Skill"
        );
        assert!(
            strings(ResolvedLocale::ZhTw)
                .message_agent
                .contains("$ 呼叫 Skill"),
            "the Chinese twin names the same three triggers"
        );
        assert_eq!(
            strings(ResolvedLocale::En).message_agent,
            "Type a message, or / for commands"
        );
        assert_eq!(strings(ResolvedLocale::ZhTw).appearance, "外觀");
        // Closing Vibex is a choice between two named outcomes in every
        // language, so the row title asks about the moment, not about a switch.
        assert_eq!(
            strings(ResolvedLocale::En).close_behavior,
            "When closing Vibex"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhCn).close_behavior,
            "关闭 Vibex 时"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhTw).close_behavior,
            "關閉 Vibex 時"
        );
        assert_eq!(strings(ResolvedLocale::ZhCn).session_settings, "会话");
        assert_eq!(
            strings(ResolvedLocale::ZhCn).session_turn_preview_rail,
            "会话预览条"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhTw).session_content_width,
            "會話內容寬度"
        );
        assert_eq!(
            strings(ResolvedLocale::En).session_content_width_full,
            "Full width"
        );
        assert_eq!(
            strings(ResolvedLocale::En).enhanced_command_execution_display,
            "Command card rendering"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhCn).enhanced_command_execution_display,
            "命令卡片渲染"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhTw).enhanced_command_execution_display,
            "命令卡片渲染"
        );
        assert_eq!(
            strings(ResolvedLocale::En).enhanced_file_operation_display,
            "File edit card rendering"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhCn).enhanced_file_operation_display,
            "文件编辑卡片渲染"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhTw).enhanced_file_operation_display,
            "檔案編輯卡片渲染"
        );
        assert_eq!(
            strings(ResolvedLocale::En).new_session_prompt_placeholder,
            "Describe a task, or type / for commands, @ for files, $ for skills"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhCn).new_session_prompt_placeholder,
            "描述你的任务，或输入 / 唤出命令、@ 引用文件、$ 调用 Skill"
        );
        assert_eq!(
            strings(ResolvedLocale::ZhTw).new_session_prompt_placeholder,
            "描述你的任務，或輸入 / 喚出命令、@ 引用檔案、$ 呼叫 Skill"
        );
    }

    #[test]
    fn stored_errors_are_rendered_in_the_requested_locale() {
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "file_not_found: workspace file does not exist",
            ),
            "file_not_found: 未找到请求的项目"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhTw,
                "file save task failed: background worker stopped",
            ),
            "檔案儲存任務失敗：background worker stopped"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "terminal create failed: terminal_not_found: terminal is gone",
            ),
            "终端创建失败：terminal_not_found: 未找到请求的项目"
        );
        assert_eq!(
            localize_error_message_for(ResolvedLocale::En, "请输入会话标题。"),
            "Enter a session title."
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "worktree_path_exists: custom worktree path already exists",
            ),
            "worktree_path_exists: 自定义 Worktree 路径已存在"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "git_pull_diverged: the branch and its upstream have diverged; pull cannot fast-forward",
            ),
            "git_pull_diverged: 本地分支无法快进到远端"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "git_pull_rebase_conflicts: pull with rebase stopped with conflicts",
            ),
            "git_pull_rebase_conflicts: 变基拉取遇到冲突，请解决冲突后继续或中止变基"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "git_pull_merge_conflicts: pull with merge stopped with conflicts",
            ),
            "git_pull_merge_conflicts: 合并拉取遇到冲突，请解决冲突后提交或中止合并"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "not_git_repository: path is not inside a Git work tree",
            ),
            "not_git_repository: 此目录不是 Git 仓库"
        );
        // A removed workspace must not read like a missing form field.
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "repo_path_missing: Git path does not exist",
            ),
            "repo_path_missing: 工作区文件夹已不存在"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "workspace_root_missing: workspace root does not exist",
            ),
            "workspace_root_missing: 工作区文件夹已不存在"
        );
        assert_eq!(
            localize_error_message_for(ResolvedLocale::ZhCn, "file_path_missing: the file is gone",),
            "file_path_missing: 路径已不存在"
        );
        // Runtime-authored provider errors are product copy, not provider
        // prose, so a surface that only carries the sentence still translates
        // it through the shared catalogue.
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "The model provider rejected the request because account usage is unavailable",
            ),
            "模型供应商拒绝了请求，因为账户用量不可用"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhTw,
                "provider_access_unavailable: The model provider rejected the request because account usage is unavailable",
            ),
            "provider_access_unavailable: 模型供應商拒絕了請求，因為帳戶用量無法使用"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "acp_restore_transient_failure: Internal error: Network connection failed to CCPA API",
            ),
            "acp_restore_transient_failure: 由于临时网络或运行时错误，无法恢复会话"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "acp_restore_authentication_required: permission denied",
            ),
            "acp_restore_authentication_required: 需要先完成 Agent 身份验证"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "acp_restore_fatal_failure: unexpected provider failure",
            ),
            "acp_restore_fatal_failure: 恢复会话失败"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "acp_rpc_error: ACP agent returned a JSON-RPC error\n\nThis client is no longer supported for Gemini Code Assist for individuals.",
            ),
            "acp_rpc_error: ACP Agent 返回了 JSON-RPC 错误\n\nThis client is no longer supported for Gemini Code Assist for individuals."
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhTw,
                "acp_rpc_error: ACP agent returned a JSON-RPC error\n\nThis client is no longer supported for Gemini Code Assist for individuals.",
            ),
            "acp_rpc_error: ACP Agent 傳回了 JSON-RPC 錯誤\n\nThis client is no longer supported for Gemini Code Assist for individuals."
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::En,
                "acp_rpc_error: ACP agent returned a JSON-RPC error\n\nThis client is no longer supported for Gemini Code Assist for individuals.",
            ),
            "acp_rpc_error: ACP agent returned a JSON-RPC error\n\nThis client is no longer supported for Gemini Code Assist for individuals."
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "custom_agent_auth_error: upstream auth failed\n\nProject ID is required",
            ),
            "custom_agent_auth_error: 操作失败\n\nProject ID is required"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "git_command_failed: git command failed\n\nPermission denied (publickey).",
            ),
            "git_command_failed: Git 命令执行失败\n\nPermission denied (publickey)."
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "git_push_rejected_non_fast_forward: remote contains commits that are not present locally; pull and integrate before pushing",
            ),
            "git_push_rejected_non_fast_forward: 远端已有新提交，请先拉取整合后再推送"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "git_push_upstream_mismatch: the upstream branch name does not match the current branch name; choose an explicit push target",
            ),
            "git_push_upstream_mismatch: 当前分支名与上游分支名不一致，请明确选择推送目标"
        );
    }

    #[test]
    fn compound_validation_errors_translate_each_message() {
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "Automation graph title is required; Add at least one automation node",
            ),
            "自动化图标题为必填项；请至少添加一个自动化节点"
        );
    }

    #[test]
    fn status_messages_can_be_relocalized_after_they_are_stored() {
        assert_eq!(
            localize_ui_message_for(ResolvedLocale::ZhTw, "File operation completed"),
            "檔案操作已完成"
        );
        assert_eq!(
            localize_ui_message_for(ResolvedLocale::En, "已保存 src/main.rs"),
            "Saved src/main.rs"
        );
    }

    #[test]
    fn mcp_editor_validation_errors_localize_directly() {
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhCn,
                "Each header line must use Name: value format",
            ),
            "每行请求头需使用 Name: value 格式"
        );
        assert_eq!(
            localize_error_message_for(
                ResolvedLocale::ZhTw,
                "Each header line must use Name: value format",
            ),
            "每行請求標頭需使用 Name: value 格式"
        );
    }
}
