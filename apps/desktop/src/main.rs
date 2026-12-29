#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use gpui::{
    AnyView, App, AppContext as _, Bounds, WindowBounds, WindowDecorations, WindowOptions, px, size,
};
use gpui_component::{Root, TitleBar};
use vibex_agent::{run_delegation_mcp_stdio, run_forge_git_credential_helper};
use vibex_browser::stdio::run_browser_mcp_stdio;
use vibex_computer::cli::run as run_computer_cli;
use vibex_desktop::single_instance::LaunchClaim;
use vibex_desktop::{
    DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH, app, assets,
    code_workbench::{CodeWorkbenchFixture, CodeWorkbenchFixtureKind},
    first_frame_probe, hint_layer, locale, selection_guard, single_instance, system_tray,
    terminal_surface, theme,
};
use vibex_desktop_model::{AppearanceUiState, ThemeMode};
use vibex_terminal::run_terminal_feasibility;

mod acp_lifecycle;
mod composer_spike;
mod document_interaction;
mod native_content;
mod office_surface;
mod pdf_controller;
mod pdf_spike;
mod pdf_surface;
mod pdf_worker;

#[derive(Clone)]
enum LaunchMode {
    Workbench,
    AcpLifecycle(std::path::PathBuf),
    Composer(std::path::PathBuf),
    DocumentInteraction {
        library: std::path::PathBuf,
        pdf: std::path::PathBuf,
        office: std::path::PathBuf,
        output: std::path::PathBuf,
    },
    NativeContentWorkbench(Option<std::path::PathBuf>),
    CodeWorkbench(CodeWorkbenchFixtureKind),
    PdfWorkbench {
        library: std::path::PathBuf,
        document: std::path::PathBuf,
        output: Option<std::path::PathBuf>,
    },
}

/// Global allocator for Rust heap allocations in the desktop process.
///
/// The desktop runs a high-concurrency mix of GPUI workers, Tokio async and
/// blocking workers, NSH engines, and JSON/SQLite decoders. Under Linux glibc
/// `ptmalloc2`, short-lived bursts interleaved with long-lived UI state pin
/// multiple 64 MiB thread subheaps in RSS even with `M_ARENA_MAX` capped.
/// `mimalloc` (built with `no_thp` on Linux so 2 MiB transparent huge pages do
/// not pin sparse allocations in RSS and minimal purge size stays at 4 KiB)
/// purges and decommits unused pages promptly across threads while leaving
/// C-library allocations (`libsqlite3`, GTK, Vulkan/Mesa) on the platform
/// allocator without risky symbol interposition.
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Caps the glibc malloc arenas used by C libraries (SQLite, GTK, Vulkan/Mesa)
/// that allocate directly through libc rather than Rust's global allocator.
///
/// Only meaningful for glibc; musl and the macOS/Windows allocators ignore it.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn configure_allocator() {
    // SAFETY: `mallopt` is a plain glibc tuning call made before any threads
    // exist; M_ARENA_MAX takes an integer and has no failure mode.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn configure_allocator() {}

/// Resolves multicall CLI arguments when `vibex-desktop` is invoked as `vibex`
/// or `vibex-tui` (e.g. via the macOS bundle symlink) or forwarded through the
/// Linux multicall launcher (`--vibex-cli`).
fn multicall_cli_arguments(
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

/// Runs the computer-use helper until its parent goes away.
///
/// The helper entry point itself lives in the computer crate, because the
/// headless server hosts the same helper and the wiring must exist once.
fn run_computer_helper() -> Result<(), String> {
    vibex_computer::helper::run_helper_from_environment()
}

fn resolve_desktop_sentinel_home() -> std::path::PathBuf {
    if let Some(env_home) = std::env::var_os("VIBEX_HOME").filter(|v| !v.is_empty()) {
        return std::path::PathBuf::from(env_home);
    }
    vibex_desktop_runtime::DesktopRuntimeConfig::preview_default()
        .map(|cfg| cfg.home_dir)
        .unwrap_or_else(|_| std::env::temp_dir().join("vibex-home"))
}

fn main() -> std::process::ExitCode {
    configure_allocator();
    let argv0 = std::env::args_os().next();
    let raw_arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if let Some(cli_arguments) = multicall_cli_arguments(argv0.as_deref(), &raw_arguments) {
        return vibex_client::cli::run_main(
            cli_arguments,
            vibex_client::cli::InvocationMode::MulticallDesktop,
        );
    }

    // GPUI's Windows startup path needs more than the default 1 MiB main
    // stack. Run the real entry point on a named thread with a bounded but
    // generous stack so a debug build does not overflow before the first
    // window opens.
    #[cfg(target_os = "windows")]
    {
        let handle = std::thread::Builder::new()
            .name("vibex-main".to_string())
            .stack_size(32 * 1024 * 1024)
            .spawn(move || run(raw_arguments))
            .expect("the Vibex main thread could not start");
        if handle.join().is_err() {
            return std::process::ExitCode::FAILURE;
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        run(raw_arguments);
    }
    std::process::ExitCode::SUCCESS
}

fn run(raw_arguments: Vec<String>) {
    let mut arguments = Vec::with_capacity(raw_arguments.len());
    let mut arg_iter = raw_arguments.into_iter();
    while let Some(arg) = arg_iter.next() {
        if arg == "--safe-mode" {
            vibex_desktop::enable_safe_mode();
        } else if arg == "--webhook-bind" {
            if let Some(raw_addr) = arg_iter.next() {
                match raw_addr.trim().parse::<std::net::SocketAddr>() {
                    Ok(addr) => vibex_desktop::set_desktop_webhook_bind(addr),
                    Err(err) => {
                        eprintln!("Invalid --webhook-bind address `{raw_addr}`: {err}");
                        std::process::exit(2);
                    }
                }
            } else {
                eprintln!("--webhook-bind requires a socket address (e.g. 127.0.0.1:8788)");
                std::process::exit(2);
            }
        } else if let Some(raw_addr) = arg.strip_prefix("--webhook-bind=") {
            match raw_addr.trim().parse::<std::net::SocketAddr>() {
                Ok(addr) => vibex_desktop::set_desktop_webhook_bind(addr),
                Err(err) => {
                    eprintln!("Invalid --webhook-bind address `{raw_addr}`: {err}");
                    std::process::exit(2);
                }
            }
        } else if arg.starts_with("vibex://oauth/callback") {
            let home = resolve_desktop_sentinel_home();
            let _ =
                vibex_desktop::plugin_host::oauth::write_plugin_oauth_deep_link_inbox(&home, &arg);
            return;
        } else {
            arguments.push(arg);
        }
    }
    if vibex_desktop::is_safe_mode() {
        eprintln!(
            "Vibex safe mode active (--safe-mode): third-party plugin themes, UI views, and hooks are disabled for this session."
        );
    }
    // Both self-exec sidecar modes are dispatched here. They run before any
    // GPUI setup, because the process that launches them is a third-party Agent
    // CLI and it expects a plain stdio MCP server on the other end.
    if arguments.len() == 1 && arguments[0] == "--agent-delegation-mcp" {
        if let Err(error) = run_delegation_mcp_stdio() {
            eprintln!("Agent delegation MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.len() == 1 && arguments[0] == "--fake-acp-agent" {
        if let Err(error) = vibex_agent_acp::fake_agent::run_fake_acp_agent_stdio() {
            eprintln!("Fake ACP Agent sidecar failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.first().map(String::as_str) == Some("--forge-git-credential") {
        if let Err(error) = run_forge_git_credential_helper(&arguments[1..]) {
            eprintln!("Forge git credential helper failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.first().map(String::as_str)
        == Some(vibex_desktop::ssh_connection::command::SSH_ASKPASS_HELPER_ARG)
    {
        let prompt = arguments
            .get(1)
            .map(String::as_str)
            .unwrap_or("SSH authentication:");
        match vibex_desktop::ssh_connection::command::run_ssh_askpass_helper_from_env(prompt) {
            Ok(secret) => {
                println!("{secret}");
                return;
            }
            Err(_) => {
                std::process::exit(1);
            }
        }
    }
    if arguments.len() == 1 && arguments[0] == "--browser-mcp" {
        if let Err(error) = run_browser_mcp_stdio() {
            eprintln!("Browser MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.len() == 1 && arguments[0] == "--computer-mcp" {
        if let Err(error) = vibex_computer::stdio::run_computer_mcp_stdio() {
            eprintln!("Computer MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    // The engine helper is spawned by the runtime, never by an Agent CLI: the
    // process that starts it is the process the operating system attaches its
    // screen and accessibility grants to.
    if arguments.len() == 1 && arguments[0] == "--computer-helper" {
        if let Err(error) = run_computer_helper() {
            eprintln!("Computer-use helper failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.len() == 1 && arguments[0] == vibex_speech::SPEECH_WORKER_ARG {
        if let Err(error) = vibex_speech::run_speech_worker_stdio() {
            eprintln!("Speech worker failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    // The CLI path exists for Agents that receive no built-in MCP server at
    // all. It speaks to the same runtime endpoint, so policy, approval and the
    // audit ledger are the same code either way.
    if arguments
        .first()
        .is_some_and(|argument| argument == "computer")
    {
        match run_computer_cli(&arguments[1..]) {
            Ok(output) => {
                println!("{output}");
                return;
            }
            Err(error) => {
                eprintln!("{error}");
                if let Some(hint) = &error.recovery_hint {
                    eprintln!("{hint}");
                }
                std::process::exit(2);
            }
        }
    }
    // The character-grid client runs before any GPUI setup: Linux and macOS
    // packages reach this multicall path via `vibex` / `vibex-tui` or
    // `vibex-desktop tui`, while Windows ships a standalone console `vibex.exe`
    // because the release desktop binary uses `windows_subsystem = "windows"`.
    if arguments.first().is_some_and(|argument| argument == "tui") {
        let code = vibex_client::cli::run_exit_status(
            arguments,
            vibex_client::cli::InvocationMode::MulticallDesktop,
        );
        if code != 0 {
            std::process::exit(code);
        }
        return;
    }
    if arguments.iter().any(|argument| argument == "--probe") {
        println!(
            "{}",
            serde_json::to_string_pretty(&first_frame_probe())
                .expect("first-frame probe should serialize")
        );
        return;
    }
    if let [flag, output] = arguments.as_slice()
        && flag == "--spike-terminal"
    {
        let report = run_terminal_feasibility().unwrap_or_else(|error| {
            eprintln!("terminal feasibility probe failed: {error}");
            std::process::exit(1);
        });
        let serialized = serde_json::to_string_pretty(&report)
            .expect("terminal feasibility report should serialize");
        native_content::write_json_report_atomic(
            std::path::Path::new(output),
            format!("{serialized}\n").as_bytes(),
        )
        .unwrap_or_else(|error| {
            eprintln!("failed to write terminal feasibility report: {error}");
            std::process::exit(1);
        });
        return;
    }
    if let [flag, library, fixture, output, preview] = arguments.as_slice()
        && flag == "--spike-pdf"
    {
        let report =
            pdf_spike::run_pdf_feasibility(library, fixture, preview).unwrap_or_else(|error| {
                eprintln!("PDF feasibility probe failed: {error}");
                std::process::exit(1);
            });
        let serialized =
            serde_json::to_string_pretty(&report).expect("PDF feasibility report should serialize");
        native_content::write_json_report_atomic(
            std::path::Path::new(output),
            format!("{serialized}\n").as_bytes(),
        )
        .unwrap_or_else(|error| {
            eprintln!("failed to write PDF feasibility report: {error}");
            std::process::exit(1);
        });
        return;
    }
    if let [
        flag,
        library,
        document,
        generation,
        page_index,
        target_width,
        output_directory,
        report,
        fault_mode,
    ] = arguments.as_slice()
        && flag == "--native-content-pdf-worker-once"
    {
        let generation = generation.parse::<u64>().unwrap_or_else(|_| {
            eprintln!("PDF worker generation is invalid");
            std::process::exit(2);
        });
        let page_index = page_index.parse::<usize>().unwrap_or_else(|_| {
            eprintln!("PDF worker page index is invalid");
            std::process::exit(2);
        });
        let target_width = target_width.parse::<u16>().unwrap_or_else(|_| {
            eprintln!("PDF worker target width is invalid");
            std::process::exit(2);
        });
        pdf_worker::run_pdf_worker_once(
            library,
            document,
            generation,
            page_index,
            target_width,
            output_directory,
            report,
            fault_mode,
        )
        .unwrap_or_else(|error| {
            eprintln!("PDF worker failed: {error}");
            std::process::exit(1);
        });
        return;
    }
    if let [flag, library, fixture, output] = arguments.as_slice()
        && flag == "--native-content-pdf-worker-supervisor"
    {
        let report =
            pdf_worker::run_pdf_worker_supervisor(library, fixture).unwrap_or_else(|error| {
                eprintln!("PDF worker supervisor failed: {error}");
                std::process::exit(1);
            });
        let serialized = serde_json::to_string_pretty(&report)
            .expect("PDF worker supervisor report should serialize");
        native_content::write_json_report_atomic(
            std::path::Path::new(output),
            format!("{serialized}\n").as_bytes(),
        )
        .unwrap_or_else(|error| {
            eprintln!("failed to write PDF worker supervisor report: {error}");
            std::process::exit(1);
        });
        return;
    }
    if let [flag, library, fixture, output] = arguments.as_slice()
        && flag == "--native-content-pdf-worker-soak"
    {
        let report = pdf_worker::run_pdf_worker_soak(library, fixture).unwrap_or_else(|error| {
            eprintln!("PDF worker soak failed: {error}");
            std::process::exit(1);
        });
        let serialized =
            serde_json::to_string_pretty(&report).expect("PDF worker soak report should serialize");
        native_content::write_json_report_atomic(
            std::path::Path::new(output),
            format!("{serialized}\n").as_bytes(),
        )
        .unwrap_or_else(|error| {
            eprintln!("failed to write PDF worker soak report: {error}");
            std::process::exit(1);
        });
        return;
    }
    if let [
        flag,
        library,
        fixture,
        encrypted_fixture,
        too_many_pages_fixture,
        extreme_page_fixture,
        oversized_source,
        output,
    ] = arguments.as_slice()
        && flag == "--native-content-pdf-controller"
    {
        let encrypted_fixture_password = std::env::var("VIBEX_PDF_ENCRYPTED_FIXTURE_PASSWORD")
            .unwrap_or_else(|_| {
                eprintln!("PDF controller probe requires its reviewed fixture password");
                std::process::exit(1);
            });
        let report = pdf_controller::run_pdf_controller(
            library,
            fixture,
            encrypted_fixture,
            too_many_pages_fixture,
            extreme_page_fixture,
            oversized_source,
            &encrypted_fixture_password,
        )
        .unwrap_or_else(|error| {
            eprintln!("PDF controller probe failed: {error}");
            std::process::exit(1);
        });
        let serialized =
            serde_json::to_string_pretty(&report).expect("PDF controller report should serialize");
        native_content::write_json_report_atomic(
            std::path::Path::new(output),
            format!("{serialized}\n").as_bytes(),
        )
        .unwrap_or_else(|error| {
            eprintln!("failed to write PDF controller report: {error}");
            std::process::exit(1);
        });
        return;
    }
    if let [flag, output] = arguments.as_slice()
        && flag == "--native-content-contract"
    {
        native_content::write_native_content_contract(std::path::PathBuf::from(output))
            .unwrap_or_else(|error| {
                eprintln!("failed to write native content contract report: {error}");
                std::process::exit(1);
            });
        return;
    }
    if let [flag, output] = arguments.as_slice()
        && flag == "--native-content-switch-contract"
    {
        native_content::write_native_content_switch_contract(std::path::PathBuf::from(output))
            .unwrap_or_else(|error| {
                eprintln!("failed to write native content switch contract report: {error}");
                std::process::exit(1);
            });
        return;
    }

    let launch_mode = match arguments.as_slice() {
        [flag, output] if flag == "--spike-acp-lifecycle" => {
            LaunchMode::AcpLifecycle(std::path::PathBuf::from(output))
        }
        [flag, output] if flag == "--spike-composer" => {
            LaunchMode::Composer(std::path::PathBuf::from(output))
        }
        [flag, library, pdf, office, output] if flag == "--native-content-document-interaction" => {
            LaunchMode::DocumentInteraction {
                library: library.into(),
                pdf: pdf.into(),
                office: office.into(),
                output: output.into(),
            }
        }
        [flag] if flag == "--native-content-workbench" => LaunchMode::NativeContentWorkbench(None),
        [flag, output] if flag == "--native-content-workbench" => {
            LaunchMode::NativeContentWorkbench(Some(std::path::PathBuf::from(output)))
        }
        [flag, fixture] if flag == "--code-workbench-fixture" => {
            let kind = match fixture.as_str() {
                "files" => CodeWorkbenchFixtureKind::Files,
                "diff" => CodeWorkbenchFixtureKind::Diff,
                "markdown" => CodeWorkbenchFixtureKind::Markdown,
                _ => {
                    eprintln!("code workbench fixture must be files, diff, or markdown");
                    std::process::exit(2);
                }
            };
            LaunchMode::CodeWorkbench(kind)
        }
        [flag, library, document] if flag == "--native-content-pdf-workbench" => {
            LaunchMode::PdfWorkbench {
                library: std::path::PathBuf::from(library),
                document: std::path::PathBuf::from(document),
                output: None,
            }
        }
        [flag, library, document, output] if flag == "--native-content-pdf-workbench" => {
            LaunchMode::PdfWorkbench {
                library: std::path::PathBuf::from(library),
                document: std::path::PathBuf::from(document),
                output: Some(std::path::PathBuf::from(output)),
            }
        }
        [] => LaunchMode::Workbench,
        _ => {
            eprintln!(
                "usage: vibex-desktop [--safe-mode] [tui [--local]|--probe|--agent-delegation-mcp|--browser-mcp|--code-workbench-fixture <files|diff|markdown>|--native-content-contract <output.json>|--native-content-switch-contract <output.json>|--native-content-document-interaction <pdfium-library> <fixture.pdf> <fixture.docx> <output.json>|--native-content-pdf-controller <pdfium-library> <fixture.pdf> <encrypted-fixture.pdf> <too-many-pages.pdf> <extreme-page.pdf> <oversized-source.pdf> <output.json>|--native-content-pdf-worker-once <pdfium-library> <fixture.pdf> <generation> <page-index> <target-width> <output-directory> <report.json> <none|crash|hang>|--native-content-pdf-worker-supervisor <pdfium-library> <fixture.pdf> <output.json>|--native-content-pdf-worker-soak <pdfium-library> <fixture.pdf> <output.json>|--native-content-pdf-workbench <pdfium-library> <fixture.pdf> [output.json]|--native-content-workbench [output.json]|--spike-acp-lifecycle <output.json>|--spike-composer <output.json>|--spike-terminal <output.json>|--spike-pdf <pdfium-library> <fixture.pdf> <output.json> <preview.rgba>]"
            );
            std::process::exit(2);
        }
    };

    let fixture_theme = if matches!(&launch_mode, LaunchMode::CodeWorkbench(_)) {
        match std::env::var("VIBEX_FIXTURE_THEME") {
            Ok(value) if value == "light" => Some(ThemeMode::Light),
            Ok(value) if value == "dark" => Some(ThemeMode::Dark),
            Ok(value) => {
                eprintln!("VIBEX_FIXTURE_THEME must be light or dark, got {value}");
                std::process::exit(2);
            }
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => {
                eprintln!("failed to read VIBEX_FIXTURE_THEME: {error}");
                std::process::exit(2);
            }
        }
    } else {
        None
    };

    // Opening Vibex while it is already running is a request to see the window
    // that exists, not to build a second one the runtime home lock would refuse
    // with `desktop_runtime_home_locked`. The claim is taken before GPUI
    // connects to the display server, so a second launch costs nothing but the
    // process it was started from: it asks the live shell to come forward and
    // exits without a window.
    let shell_claim = if matches!(launch_mode, LaunchMode::Workbench) {
        match app::claim_workbench_launch() {
            LaunchClaim::Attached => {
                eprintln!("vibex-desktop: raised the running Vibex window");
                return;
            }
            LaunchClaim::Primary(claim) => Some(claim),
            LaunchClaim::Unguarded => None,
        }
    } else {
        None
    };

    let sentinel_home = if matches!(launch_mode, LaunchMode::Workbench) {
        let home = resolve_desktop_sentinel_home();
        if !vibex_desktop::is_safe_mode()
            && let vibex_desktop::plugin_host::BootSentinelOutcome::AutoSafeModeTriggered {
                previous_failures,
            } = vibex_desktop::plugin_host::begin_boot_watch(&home)
        {
            vibex_desktop::enable_safe_mode();
            eprintln!(
                "Vibex automatic safe mode triggered after {previous_failures} consecutive unclean startups: third-party plugins are disabled for this session."
            );
        }
        Some(home)
    } else {
        None
    };

    let application = vibex_desktop::platform::application();
    // On macOS a Dock click on the app icon reaches the running process as a
    // platform reopen request. The workbench owns that window, so the request
    // has to restore it instead of being dropped on the floor.
    application.on_reopen(system_tray::handle_reopen);
    application.on_open_urls(|urls| {
        for url in urls {
            if url.starts_with("vibex://oauth/callback") {
                let _ = vibex_desktop::plugin_host::oauth::deliver_plugin_oauth_deep_link(&url);
            }
        }
    });
    application
        .with_assets(assets::VibexAssets)
        .run(move |cx: &mut App| {
            gpui_tokio::init(cx);
            vibex_remote_client::install_background_runtime(gpui_tokio::Tokio::handle(cx));
            gpui_component::init(cx);
            // Linux windows suppress OS popup hosts in `platform::bounded_text`
            // so popovers render inside the main scene without Wayland/X11
            // surface artifacts. Tell gpui-base as well so menus and dropdowns
            // size and flip against the window bounds instead of extending past
            // the window edge.
            #[cfg(target_os = "linux")]
            gpui_base::set_popups_beyond_window(false, cx);
            hint_layer::init(cx);
            // Every window root, the workbench and its detached panels alike:
            // a drag anywhere must not leave the selection layer armed.
            selection_guard::init(cx);
            if !matches!(launch_mode, LaunchMode::Workbench) {
                terminal_surface::bind_terminal_keys(cx);
            }
            if let Some(fixture_theme) = fixture_theme {
                let appearance = AppearanceUiState {
                    theme: fixture_theme,
                    ..AppearanceUiState::default()
                };
                // A fixture paints the theme and nothing else; there is no home
                // to resolve a background image against.
                theme::apply_appearance(&appearance, theme::Backdrop::Theme, None, cx);
            }
            if let Err(error) = assets::load_fonts(cx) {
                eprintln!("{error}");
            }

            if matches!(launch_mode, LaunchMode::Workbench) {
                let open_task = app::open_workbench_window(cx).unwrap_or_else(|error| {
                    eprintln!("{error}");
                    std::process::exit(1);
                });
                cx.spawn(async move |cx| {
                    if let Err(error) = open_task.await {
                        eprintln!("{error}");
                        std::process::exit(1);
                    }
                    // Only now is there a window to raise and a tray that knows how
                    // to raise it; activations that arrived while the workbench was
                    // still being built are waiting in the claim's queue.
                    cx.update(|cx| {
                        if let Some(claim) = shell_claim {
                            single_instance::install(claim, cx);
                        }
                        cx.activate(true);
                    });
                    if let Some(stable_home) = sentinel_home {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(5))
                            .await;
                        vibex_desktop::plugin_host::mark_boot_stable(&stable_home);
                    }
                })
                .detach();
                return;
            }

            let bounds = Bounds::centered(
                None,
                size(px(DEFAULT_WIDTH as f32), px(DEFAULT_HEIGHT as f32)),
                cx,
            );
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitleBar::title_bar_options()),
                app_id: Some("dev.vibex.desktop.preview".to_string()),
                icon: Some(assets::window_icon().unwrap_or_else(|error| {
                    eprintln!("{error}");
                    std::process::exit(1);
                })),
                window_min_size: Some(size(px(MIN_WIDTH as f32), px(MIN_HEIGHT as f32))),
                window_decorations: Some(WindowDecorations::Client),
                ..Default::default()
            };

            let open_preview = cx.open_window(options, move |window, cx| {
                let view: AnyView = match launch_mode {
                    LaunchMode::AcpLifecycle(output) => cx
                        .new(|cx| acp_lifecycle::AcpLifecycleView::new(output, cx))
                        .into(),
                    LaunchMode::Composer(output) => cx
                        .new(|cx| composer_spike::ComposerSpikeView::new(output, window, cx))
                        .into(),
                    LaunchMode::DocumentInteraction {
                        library,
                        pdf,
                        office,
                        output,
                    } => cx
                        .new(|cx| {
                            document_interaction::DocumentInteractionWorkbench::new(
                                library, pdf, office, output, window, cx,
                            )
                        })
                        .into(),
                    LaunchMode::NativeContentWorkbench(output) => cx
                        .new(|cx| native_content::NativeContentWorkbench::new(output, window, cx))
                        .into(),
                    LaunchMode::CodeWorkbench(kind) => cx
                        .new(|cx| CodeWorkbenchFixture::new(kind, window, cx))
                        .into(),
                    LaunchMode::PdfWorkbench {
                        library,
                        document,
                        output,
                    } => cx
                        .new(|cx| {
                            pdf_surface::PdfSurface::new(
                                Ok(library),
                                Some(document),
                                output,
                                window,
                                cx,
                            )
                        })
                        .into(),
                    LaunchMode::Workbench => {
                        unreachable!("workbench launches through its app root")
                    }
                };
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |cx| {
                open_preview
                    .await
                    .expect("failed to open Vibex preview window");
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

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
