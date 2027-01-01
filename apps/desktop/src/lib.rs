use serde::Serialize;

pub mod acp_lifecycle;
pub mod actions;
mod activity_indicator;
mod agent_auth_bridge;
mod agent_updates;
pub mod animated_icon;
pub mod app;
mod appearance_background;
pub mod appearance_theme;
pub mod archive_surface;
mod arena;
pub mod artifact_pins;
pub mod assets;
pub mod bot_live_overlay;
pub mod bot_live_pill;
pub mod browser_surface;
pub mod browser_transport;
pub mod code_workbench;
pub mod composer_spike;
pub mod computer_surface;
pub mod config_scope;
mod context_map;
pub mod data_surface;
pub mod directory_picker;
pub mod document_interaction;
pub mod file_hover_preview;
pub mod file_watch;
pub mod forge_hub;
pub mod glide_fill;
pub mod gpui_ext;
pub mod hex_surface;
pub mod hint_layer;
pub mod image_editor;
pub mod local_history_import;
pub mod local_home_attach;
pub mod local_preview;
pub mod locale;
pub mod log_stream_surface;
pub mod management;
pub mod markdown;
mod markdown_diagrams;
mod markdown_math;
pub mod media_player;
pub mod media_surface;
mod modern_image;
pub mod motion;
pub mod native_content;
pub mod nsh_host;
pub mod office_surface;
pub mod onboarding;
pub mod onboarding_nsh;
pub mod pasted_text_preview;
pub mod pdf_controller;
pub mod pdf_spike;
pub mod pdf_surface;
pub mod pdf_worker;
pub mod peer_pool_adapter;
pub mod performance_log;
pub mod phone_surface;
pub mod platform;
pub mod plugin_host;
pub mod plugin_slots;
pub mod plugin_theme_visuals;
pub mod primitives;
pub mod remote_access_pairing;
pub mod remote_client;
pub mod reply_cards;
pub mod resize_seam;
pub mod responsive;
pub mod runtime_pool;
pub mod selection_guard;
pub mod selection_menu;
mod settings_nsh_host;
pub mod shimmer;
pub mod sidebar_aggregate;
pub mod sidebar_mirror;
pub mod sidebar_store;
pub mod single_instance;
pub mod skeleton;
pub mod spinner;
pub mod ssh_connection;
pub mod system_tray;
pub mod terminal_box_drawing;
pub mod terminal_links;
pub mod terminal_surface;
pub mod terminal_transport;
pub mod testing;
pub mod theme;
pub(crate) mod timeline_motion;
pub mod topbar_nsh;
pub mod translation;
pub mod tray_panel;
mod turn_token_usage;
pub mod typography;
pub mod undo_toast;
pub mod usage;
mod usage_hover;
pub mod views;
pub mod whats_new_dialog;
pub mod whats_new_nsh;
pub mod workflow_flowchart;
pub mod workflow_nsh;

pub const DEFAULT_WIDTH: u32 = 1200;
pub const DEFAULT_HEIGHT: u32 = 780;
pub const MIN_WIDTH: u32 = 360;
pub const MIN_HEIGHT: u32 = 620;

static SAFE_MODE_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SAFE_MODE_EXITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DESKTOP_WEBHOOK_BIND: std::sync::OnceLock<std::net::SocketAddr> = std::sync::OnceLock::new();

/// Records an explicit `--webhook-bind <addr>` CLI override for opt-in
/// inbound Forge & plugin webhook listening in desktop mode.
pub fn set_desktop_webhook_bind(addr: std::net::SocketAddr) {
    let _ = DESKTOP_WEBHOOK_BIND.set(addr);
}

/// Returns the CLI `--webhook-bind` address if explicitly supplied.
pub fn desktop_webhook_bind() -> Option<std::net::SocketAddr> {
    DESKTOP_WEBHOOK_BIND.get().copied()
}

/// Enables emergency safe mode (`--safe-mode` / `VIBEX_SAFE_MODE=1`), which
/// skips loading third-party plugin themes, visual effects, `nsh(js)` views,
/// and dev watchers while keeping Config Center available for recovery.
pub fn enable_safe_mode() {
    SAFE_MODE_EXITED.store(false, std::sync::atomic::Ordering::SeqCst);
    SAFE_MODE_ENABLED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Exits safe mode for the active desktop session after the user has reviewed
/// or disabled suspect plugins in Config Center.
pub fn disable_safe_mode() {
    SAFE_MODE_ENABLED.store(false, std::sync::atomic::Ordering::SeqCst);
    SAFE_MODE_EXITED.store(true, std::sync::atomic::Ordering::SeqCst);
    plugin_host::clear_auto_safe_mode_flag();
}

/// Returns `true` when Vibex Desktop was launched in `--safe-mode` (or with
/// `VIBEX_SAFE_MODE=1` / `true`) and the user has not explicitly exited it.
pub fn is_safe_mode() -> bool {
    if SAFE_MODE_EXITED.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    if SAFE_MODE_ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    std::env::var("VIBEX_SAFE_MODE")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// The user-visible name of the application for one release channel.
///
/// Windows labels a taskbar button with the window title, and this desktop
/// paints its own title bar, so a window that leaves the title unset reaches
/// the taskbar with an empty label: the icon shows, the name does not. The
/// three names match the channel packaging configs (`productName`), which
/// `scripts/check-release.mjs` pins.
pub fn application_display_name(application_id: &str) -> &'static str {
    if application_id == vibex_desktop_runtime::STABLE_DESKTOP_APP_ID {
        "Vibex"
    } else if application_id == vibex_desktop_runtime::RC_APP_ID {
        "Vibex RC"
    } else {
        "Vibex Preview"
    }
}

/// Title bar options for a window that draws its own caption: the component's
/// defaults, carrying `title` as the name the operating system shows.
pub fn titled_titlebar(title: impl Into<gpui::SharedString>) -> gpui::TitlebarOptions {
    gpui::TitlebarOptions {
        title: Some(title.into()),
        ..gpui_component::TitleBar::title_bar_options()
    }
}

/// Title bar options for a workbench window: the component's client-drawn bar,
/// carrying the application name as the title the operating system shows.
pub fn workbench_titlebar(application_id: &str) -> gpui::TitlebarOptions {
    titled_titlebar(application_display_name(application_id))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstFrameProbe {
    pub schema_version: &'static str,
    pub status: &'static str,
    pub dependency_source_policy: &'static str,
    pub platform: &'static str,
    pub architecture: &'static str,
    pub display_backend: String,
    pub default_width: u32,
    pub default_height: u32,
    pub min_width: u32,
    pub min_height: u32,
    pub borderless: bool,
    pub component_story: &'static str,
    pub native_pixels_verified: bool,
    pub release_channel: &'static str,
    pub application_id: &'static str,
    pub home_directory: &'static str,
    pub foundation_contract: testing::FoundationContractProbe,
    pub agent_workbench_contract: testing::AgentWorkbenchContractProbe,
    pub code_workbench_contract: testing::CodeWorkbenchContractProbe,
    pub management_contract: testing::ManagementContractProbe,
    pub embedded_browser_contract: testing::EmbeddedBrowserContractProbe,
    pub computer_use_contract: testing::ComputerUseContractProbe,
    pub bot_live_copilot_contract: testing::BotLiveCoPilotContractProbe,
}

pub fn first_frame_probe() -> FirstFrameProbe {
    let (release_channel, application_id, home_directory) = compiled_release_identity();
    FirstFrameProbe {
        schema_version: "first-frame-probe.v1",
        status: "compiled_probe",
        dependency_source_policy: "fork_submodule_root_cargo_lock",
        platform: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        display_backend: std::env::var("XDG_SESSION_TYPE")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "unreported".to_string()),
        default_width: DEFAULT_WIDTH,
        default_height: DEFAULT_HEIGHT,
        min_width: MIN_WIDTH,
        min_height: MIN_HEIGHT,
        borderless: true,
        component_story: "workbench_runtime_model_state",
        native_pixels_verified: false,
        release_channel,
        application_id,
        home_directory,
        foundation_contract: testing::foundation_contract_probe(),
        agent_workbench_contract: testing::agent_workbench_contract_probe(),
        code_workbench_contract: testing::code_workbench_contract_probe(),
        management_contract: testing::management_contract_probe(),
        embedded_browser_contract: testing::embedded_browser_contract_probe(),
        computer_use_contract: testing::computer_use_contract_probe(),
        bot_live_copilot_contract: testing::bot_live_copilot_contract_probe(),
    }
}

fn compiled_release_identity() -> (&'static str, &'static str, &'static str) {
    match option_env!("VIBEX_CHANNEL") {
        Some("rc") => (
            "rc",
            vibex_desktop_runtime::RC_APP_ID,
            vibex_desktop_runtime::RC_HOME_DIRECTORY,
        ),
        Some("stable") => (
            "stable",
            vibex_desktop_runtime::STABLE_DESKTOP_APP_ID,
            vibex_desktop_runtime::RELEASE_STABLE_HOME_DIRECTORY,
        ),
        Some("preview") | None => (
            "preview",
            vibex_desktop_runtime::PREVIEW_APP_ID,
            vibex_desktop_runtime::PREVIEW_HOME_DIRECTORY,
        ),
        Some(_) => ("invalid", "invalid", "invalid"),
    }
}

/// Resolves multicall CLI arguments when `vibex-desktop` is invoked as `vibex`
/// or `vibex-tui` (e.g. via the macOS bundle symlink) or forwarded through the
/// Linux multicall launcher (`--vibex-cli`).
pub fn multicall_cli_arguments(
    argv0: Option<&std::ffi::OsStr>,
    raw_arguments: &[String],
) -> Option<Vec<String>> {
    if raw_arguments.first().map(String::as_str) == Some(vibex_client::cli::MULTICALL_CLI_FLAG) {
        return Some(raw_arguments[1..].to_vec());
    }
    if vibex_client::cli::is_multicall_cli_argv0(argv0) {
        return Some(raw_arguments.to_vec());
    }
    if raw_arguments.first().map(String::as_str) == Some("tui") {
        return Some(raw_arguments.to_vec());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_keeps_the_window_and_dependency_source_contract() {
        let probe = first_frame_probe();
        assert_eq!(
            probe.dependency_source_policy,
            "fork_submodule_root_cargo_lock"
        );
        assert_eq!((probe.default_width, probe.default_height), (1200, 780));
        assert_eq!((probe.min_width, probe.min_height), (360, 620));
        assert!(probe.borderless);
        assert!(!probe.native_pixels_verified);
        assert_eq!(probe.release_channel, "preview");
        assert_eq!(probe.application_id, "dev.vibex.desktop.preview");
        assert_eq!(probe.home_directory, "desktop-preview");
        assert!(probe.foundation_contract.standard_viewports_resolve);
        assert_eq!(probe.agent_workbench_contract.timeline_kind_count, 17);
        assert_eq!(
            probe.code_workbench_contract.file_tree_fixture_rows,
            100_000
        );
        assert_eq!(probe.management_contract.section_count, 11);
        assert!(probe.management_contract.section_generation_fenced);
        assert!(probe.management_contract.graph_cas_versioned);
    }

    #[test]
    fn probe_json_is_bounded_and_contains_no_machine_path() {
        let serialized = serde_json::to_string(&first_frame_probe()).unwrap();
        // The bound exists to catch a probe that starts dumping state instead of
        // summarising it. It tracks the contract sections the runtime reports,
        // so adding a section raises it deliberately.
        assert!(
            serialized.len() < 6_144,
            "probe grew to {} bytes",
            serialized.len()
        );
        assert!(!serialized.contains("/home/"));
        assert!(!serialized.contains("\\Users\\"));
    }

    /// Windows labels a taskbar button with the window title, and the desktop
    /// draws its own title bar, so the title has to be set for the button to
    /// carry a name at all. Each channel is labelled the way its package is.
    #[test]
    fn every_channel_names_the_window_it_opens() {
        assert_eq!(
            application_display_name(vibex_desktop_runtime::STABLE_DESKTOP_APP_ID),
            "Vibex"
        );
        assert_eq!(
            application_display_name(vibex_desktop_runtime::RC_APP_ID),
            "Vibex RC"
        );
        assert_eq!(
            application_display_name(vibex_desktop_runtime::PREVIEW_APP_ID),
            "Vibex Preview"
        );

        let titlebar = workbench_titlebar(vibex_desktop_runtime::PREVIEW_APP_ID);
        assert_eq!(titlebar.title.as_deref(), Some("Vibex Preview"));
        // The client-drawn bar still owns the window controls and the macOS
        // traffic lights, so the named title must not reset those options.
        assert!(titlebar.appears_transparent);
        assert!(titlebar.traffic_light_position.is_some());
    }

    #[test]
    fn multicall_cli_arguments_dispatch_launcher_symlinks_and_tui_subcommand() {
        let flag = vibex_client::cli::MULTICALL_CLI_FLAG.to_string();
        assert_eq!(
            multicall_cli_arguments(
                Some(std::ffi::OsStr::new("/usr/bin/vibex-desktop")),
                &[flag.clone(), "status".to_string()],
            ),
            Some(vec!["status".to_string()])
        );
        assert_eq!(
            multicall_cli_arguments(
                Some(std::ffi::OsStr::new("/usr/bin/vibex-desktop")),
                &[flag]
            ),
            Some(Vec::new())
        );
        assert_eq!(
            multicall_cli_arguments(
                Some(std::ffi::OsStr::new(
                    "/Applications/Vibex.app/Contents/MacOS/vibex"
                )),
                &["--version".to_string()],
            ),
            Some(vec!["--version".to_string()])
        );
        assert_eq!(
            multicall_cli_arguments(
                Some(std::ffi::OsStr::new("/usr/bin/vibex-desktop")),
                &["tui".to_string(), "--local".to_string()],
            ),
            Some(vec!["tui".to_string(), "--local".to_string()])
        );
        assert_eq!(
            multicall_cli_arguments(
                Some(std::ffi::OsStr::new("/usr/bin/vibex-desktop")),
                &["--probe".to_string()],
            ),
            None
        );
        assert_eq!(
            multicall_cli_arguments(Some(std::ffi::OsStr::new("/usr/bin/vibex-desktop")), &[]),
            None
        );
    }

    #[gpui::test]
    fn terminal_actions_are_registered_once(cx: &mut gpui::TestAppContext) {
        cx.update(terminal_surface::bind_terminal_keys);
    }
}
