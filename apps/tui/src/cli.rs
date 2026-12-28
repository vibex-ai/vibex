//! Command-line entry point shared by the standalone `vibex` binary and the
//! multicall `vibex-desktop` binary.
//!
//! ```text
//! vibex                      attach to (or start) the runtime for this home
//! vibex tui                  same as above
//! vibex connect <link|code>  pair with a runtime and attach to it
//! vibex status               report which mode this home would use
//! vibex computer <command>   drive the desktop through a running runtime
//! vibex --help               usage
//! vibex --version            version
//! ```
//!
//! Seat resolution lives in [`crate::seat`] and the interface itself lives in
//! `vibex-tui`, which never learns how the facade was built.

use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitCode;

use vibex_tui::{ExitReason, SeatKind, TuiOptions};

use crate::seat::{
    Seat, SeatError, SeatRequest, probe, requested_channel, resolve_home_for_channel,
    resolved_channel,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Internal leading flag used by Linux/macOS multicall launchers and restarts
/// to dispatch `vibex-desktop` straight into the `vibex` CLI without touching
/// GUI initialization.
pub const MULTICALL_CLI_FLAG: &str = "--vibex-cli";

/// How the CLI entry point was reached, which controls self-restart arguments
/// during handover and cooperative yield.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationMode {
    /// Standalone `vibex` binary (Windows release packages and `cargo run -p vibex-client`).
    Standalone,
    /// Multicall `vibex-desktop` binary (Linux and macOS desktop packages).
    MulticallDesktop,
}

/// Returns `true` when `argv[0]` names the terminal client (`vibex` or
/// `vibex-tui`), allowing a symlink to `vibex-desktop` to enter CLI mode.
pub fn is_multicall_cli_argv0(argv0: Option<&OsStr>) -> bool {
    let Some(name) = argv0
        .and_then(|raw| Path::new(raw).file_name())
        .and_then(OsStr::to_str)
    else {
        return false;
    };
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name);
    matches!(stem, "vibex" | "vibex-tui")
}

/// Runs the CLI, writing usage output to stdout and errors to stderr, and
/// returns the process exit code.
pub fn run_main(arguments: Vec<String>, mode: InvocationMode) -> ExitCode {
    match run_with_mode(arguments, mode) {
        Ok(code) => code,
        Err(Failure::Usage(text)) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(Failure::Message(text)) => {
            // Written to stderr so a piped invocation still gets clean stdout.
            eprintln!("{text}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the CLI and returns a numeric process exit status (`0` or `1`).
pub fn run_exit_status(arguments: Vec<String>, mode: InvocationMode) -> i32 {
    match run_with_mode(arguments, mode) {
        Ok(ExitCode::SUCCESS) => 0,
        Ok(_) => 1,
        Err(Failure::Usage(text)) => {
            println!("{text}");
            0
        }
        Err(Failure::Message(text)) => {
            eprintln!("{text}");
            1
        }
    }
}

#[derive(Debug)]
enum Failure {
    /// Help or version output: not an error.
    Usage(String),
    Message(String),
}

impl From<SeatError> for Failure {
    fn from(error: SeatError) -> Self {
        Failure::Message(error.to_string())
    }
}

fn run_with_mode(arguments: Vec<String>, mode: InvocationMode) -> Result<ExitCode, Failure> {
    // The computer-use command line is a thin client of an *already running*
    // runtime, so it is answered before any seat resolution: an Agent's shell
    // must not start or attach to a runtime to call one desktop tool. The
    // endpoint and its session token arrive in the environment the runtime
    // gave that Agent.
    if arguments
        .first()
        .is_some_and(|argument| argument == "computer")
    {
        return match vibex_computer::cli::run(&arguments[1..]) {
            Ok(output) => {
                println!("{output}");
                Ok(ExitCode::SUCCESS)
            }
            Err(error) => Err(Failure::Message(match &error.recovery_hint {
                Some(hint) => format!("{error}\n{hint}"),
                None => error.to_string(),
            })),
        };
    }
    if arguments.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Err(Failure::Usage(usage()));
    }
    if arguments
        .iter()
        .any(|arg| arg == "--version" || arg == "-V")
    {
        return Err(Failure::Usage(format!("vibex {VERSION}")));
    }

    let mut request = SeatRequest::default();
    let mut command = Command::Tui;
    let mut theme: Option<String> = None;
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].as_str();
        match argument {
            "tui" => command = Command::Tui,
            "status" => command = Command::Status,
            "connect" => {
                let target = arguments.get(index + 1).cloned().ok_or_else(|| {
                    Failure::Message(
                        "`vibex connect` needs a vibex:// link or a pairing code".to_string(),
                    )
                })?;
                request.connect = Some(target);
                command = Command::Tui;
                index += 1;
            }
            "--home" => {
                let home = arguments
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| Failure::Message("`--home` needs a directory".to_string()))?;
                request.home = Some(std::path::PathBuf::from(home));
                index += 1;
            }
            "--channel" => {
                let channel = arguments.get(index + 1).cloned().ok_or_else(|| {
                    Failure::Message("`--channel` needs stable, rc, or preview".to_string())
                })?;
                request.channel = Some(channel);
                index += 1;
            }
            "--local" => request.prefer_authority = true,
            "--remote" => request.prefer_authority = false,
            "--take-over" => request.take_over = true,
            "--theme" => {
                theme = arguments.get(index + 1).cloned();
                index += 1;
            }
            other if other.starts_with('-') => {
                return Err(Failure::Message(format!(
                    "unknown option `{other}`\n\n{}",
                    usage()
                )));
            }
            other => {
                // A bare argument is treated as a connection target, which is
                // what a pasted link produces.
                request.connect = Some(other.to_string());
            }
        }
        index += 1;
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| Failure::Message(format!("could not start the runtime: {error}")))?;

    // `status` answers "what would happen", so it probes instead of attaching.
    // Attaching first would make it fail for exactly the situations it exists
    // to explain.
    if command == Command::Status {
        let channel = requested_channel(&request);
        let home = resolve_home_for_channel(request.home.clone(), channel.as_deref())
            .map_err(Failure::from)?;
        let probe_result = probe(&home);
        println!("home={}", probe_result.home.display());
        println!("flavour={}", probe_result.flavour.label());
        // Which channel chose that home: the packaged one, `--channel`, or
        // `VIBEX_CHANNEL`. `status` exists to explain a surprising home, and
        // "why this home" was the missing half of the answer.
        println!("channel={}", resolved_channel(channel.as_deref()));
        println!(
            "channel-source={}",
            if request.channel.is_some() {
                "flag"
            } else if channel.is_some() {
                "environment"
            } else {
                "packaged"
            }
        );
        println!(
            "seat={}",
            match probe_result.seat {
                SeatKind::Authority => "authority",
                SeatKind::Remote => "remote",
            }
        );
        if let Some(endpoint) = &probe_result.endpoint {
            println!("endpoint={endpoint}");
        }
        println!("detail={}", probe_result.detail);
        println!("version={VERSION}");
        return Ok(ExitCode::SUCCESS);
    }

    let seat = runtime
        .block_on(Seat::resolve(request))
        .map_err(Failure::from)?;

    // A client of somebody else's runtime can be offered the home if that
    // runtime goes away. The offer is watched here rather than inside the
    // interface: the lock is the host's business, and the interface is a client
    // that must not learn how to start a runtime.
    let handover = (seat.kind == SeatKind::Remote).then(vibex_tui::HandoverOffer::new);
    let home_watch = handover.clone().map(|offer| watch_home(&seat.home, offer));

    let mut options = TuiOptions {
        seat: seat.kind,
        runtime_kind: seat.runtime_kind,
        handover,
        yield_signal: seat.yield_signal.clone(),
        ..TuiOptions::default()
    };
    if let Some(theme) = theme {
        options.theme_id = Some(theme);
    }

    let previous_owner_id = seat.owner_instance_id().map(str::to_string);
    let seat_home = seat.home.clone();
    let result = vibex_tui::run(seat.facade.clone(), options);
    drop(home_watch);
    runtime.block_on(seat.shutdown());

    // The reader asked to own the home. This process is a client of the runtime
    // it has just left, so it restarts as one that owns it — the same binary,
    // the same home, one flag more.
    if matches!(result, Ok(ExitReason::Handover)) {
        return restart_as_authority(&arguments, mode);
    }

    // Another Vibex host took over this home cooperatively. Wait briefly for
    // the successor to publish its local gateway, then reattach as a client.
    if matches!(result, Ok(ExitReason::Yielded)) {
        let successor = vibex_desktop_runtime::wait_for_successor_owner(
            &seat_home,
            previous_owner_id.as_deref(),
            std::time::Duration::from_secs(15),
        );
        if successor.is_some() || !vibex_desktop_runtime::home_lock_is_free(&seat_home) {
            return restart_as_remote(&arguments, mode);
        }
        eprintln!("Home ownership was yielded and no successor started within 15 seconds.");
        return Ok(ExitCode::SUCCESS);
    }

    match result {
        Ok(ExitReason::UserQuit) => Ok(ExitCode::SUCCESS),
        // A lost connection is reported but is not a crash: the next run
        // reconnects.
        Ok(ExitReason::ConnectionLost) => {
            eprintln!("the connection to the runtime ended");
            Ok(ExitCode::SUCCESS)
        }
        // Answered above, before the runtime was shut down.
        Ok(ExitReason::Handover) | Ok(ExitReason::Yielded) => Ok(ExitCode::SUCCESS),
        Err(error) => Err(Failure::Message(format!(
            "{}: {}",
            error.code, error.message
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Tui,
    Status,
}

const HOME_WATCH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// RAII handle for the background home-lock polling thread.
///
/// Dropping or stopping the guard wakes the sleeping thread immediately and
/// joins it so restarting into a child TUI never leaks a polling thread in the
/// waiting parent process.
struct HomeWatchGuard {
    stop: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HomeWatchGuard {
    fn stop(&mut self) {
        let (lock, cvar) = &*self.stop;
        {
            let mut stopped = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            *stopped = true;
        }
        cvar.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HomeWatchGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Publish whether the home this client is attached to has lost its runtime.
///
/// Polling is the honest shape here: the lock is a file, the runtime that held
/// it leaves no event behind, and a probe every few seconds costs one `flock`
/// that writes nothing. The offer is withdrawn as readily as it is made, so a
/// runtime that comes back takes the key away again.
fn watch_home(home: &std::path::Path, offer: vibex_tui::HandoverOffer) -> HomeWatchGuard {
    watch_home_with_interval(home, offer, HOME_WATCH_INTERVAL)
}

fn watch_home_with_interval(
    home: &std::path::Path,
    offer: vibex_tui::HandoverOffer,
    interval: std::time::Duration,
) -> HomeWatchGuard {
    let home = home.to_path_buf();
    let stop = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let thread_stop = std::sync::Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        let (lock, cvar) = &*thread_stop;
        let mut stopped = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        while !*stopped {
            let deadline = std::time::Instant::now() + interval;
            loop {
                if *stopped {
                    return;
                }
                let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                else {
                    break;
                };
                if remaining.is_zero() {
                    break;
                }
                let result = cvar
                    .wait_timeout(stopped, remaining)
                    .unwrap_or_else(|poison| poison.into_inner());
                stopped = result.0;
                if *stopped {
                    return;
                }
                if result.1.timed_out() {
                    break;
                }
            }
            drop(stopped);
            offer.set_available(vibex_desktop_runtime::home_lock_is_free(&home));
            stopped = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        }
    });
    HomeWatchGuard {
        stop,
        thread: Some(thread),
    }
}

fn strip_seat_mode_flags(arguments: &[String]) -> Vec<String> {
    arguments
        .iter()
        .filter(|arg| {
            !matches!(
                arg.as_str(),
                "--local" | "--take-over" | "--remote" | MULTICALL_CLI_FLAG
            )
        })
        .cloned()
        .collect()
}

fn authority_restart_args(arguments: &[String]) -> Vec<String> {
    let mut args = strip_seat_mode_flags(arguments);
    args.push("--take-over".to_string());
    args
}

fn remote_restart_args(arguments: &[String]) -> Vec<String> {
    let mut args = strip_seat_mode_flags(arguments);
    args.push("--remote".to_string());
    args
}

fn restart_args_for_mode(args: Vec<String>, mode: InvocationMode) -> Vec<String> {
    match mode {
        InvocationMode::Standalone => args,
        InvocationMode::MulticallDesktop => {
            let mut prefixed = Vec::with_capacity(args.len() + 1);
            prefixed.push(MULTICALL_CLI_FLAG.to_string());
            prefixed.extend(args);
            prefixed
        }
    }
}

fn resolve_restart_executable(
    appimage_env: Option<std::ffi::OsString>,
    current_exe: std::path::PathBuf,
) -> std::path::PathBuf {
    if let Some(raw) = appimage_env
        && !raw.is_empty()
        && raw.to_str().is_none_or(|text| !text.trim().is_empty())
    {
        let candidate = std::path::PathBuf::from(raw);
        if candidate.is_absolute() && candidate.is_file() {
            return candidate;
        }
    }
    current_exe
}

fn build_restart_command(executable: &std::path::Path, args: &[String]) -> std::process::Command {
    let mut cmd = std::process::Command::new(executable);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
    cmd.args(args);
    cmd
}

fn restart_with_args(args: Vec<String>, mode: InvocationMode) -> Result<ExitCode, Failure> {
    let current_exe = std::env::current_exe()
        .map_err(|error| Failure::Message(format!("could not find this executable: {error}")))?;
    let executable = resolve_restart_executable(std::env::var_os("APPIMAGE"), current_exe);
    let restart_args = restart_args_for_mode(args, mode);
    let status = build_restart_command(&executable, &restart_args)
        .status()
        .map_err(|error| Failure::Message(format!("could not restart the client: {error}")))?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Restart this client so it resolves its seat again, preferring the home.
///
/// `--local` is deliberately not used: the reader answered an offer that was
/// true when it was drawn, and a runtime that has started again since then must
/// leave them with a working client rather than a refusal.
fn restart_as_authority(arguments: &[String], mode: InvocationMode) -> Result<ExitCode, Failure> {
    restart_with_args(authority_restart_args(arguments), mode)
}

/// Restart this client in remote-attach mode after yielding authority of the
/// home to a successor runtime.
fn restart_as_remote(arguments: &[String], mode: InvocationMode) -> Result<ExitCode, Failure> {
    restart_with_args(remote_restart_args(arguments), mode)
}

fn usage() -> String {
    let (channel, home) = match resolved_channel(None) {
        "stable" => ("stable", "~/.vibex/desktop-stable"),
        "rc" => ("rc", "~/.vibex/desktop-rc"),
        _ => ("preview", "~/.vibex/desktop-preview"),
    };
    format!(
        "vibex {VERSION} — character-grid client for a Vibex runtime\n\
         \n\
         USAGE:\n\
         \x20   vibex [tui] [--home <dir>] [--channel <c>] [--local|--remote]\n\
         \x20          [--theme <id>]\n\
         \n\
         HOMES:\n\
         \x20   This client serves the {channel} channel it was packaged as, so\n\
         \x20   plain `vibex` opens {home}.\n\
         \x20   `--channel stable|rc|preview` (or VIBEX_CHANNEL) serves another\n\
         \x20   one. A home ending in desktop-preview / desktop-rc /\n\
         \x20   desktop-stable is that channel; anything else is a server home.\n\
         \x20   The flavour is taken from the path, because the runtime refuses to\n\
         \x20   start a channel in a home that does not match it.\n\
         \x20   vibex connect <vibex://… | pairing-code>\n\
         \x20   vibex status [--home <dir>] [--channel <c>]\n\
         \x20                                      report the mode without attaching\n\
         \x20   vibex computer <command>           drive the desktop; needs the\n\
         \x20                                     environment a running runtime\n\
         \x20                                     gives an Agent session\n\
         \n\
         MODES:\n\
         \x20   local mode   this process starts and owns the runtime for the home\n\
         \x20   remote mode  another runtime owns the home, or a link was given\n\
         \x20   `vibex status` prints the mode as seat=authority or seat=remote.\n\
         \n\
         ENVIRONMENT:\n\
         \x20   VIBEX_HOME        runtime home (default {home})\n\
         \x20   VIBEX_CHANNEL     stable | rc | preview; overrides the packaged one\n\
         \x20   VIBEX_THEME       theme id (default: appearance default)\n\
         \x20   VIBEX_TUI_COLOR   truecolor | ansi256 | 16 | none\n\
         \x20   VIBEX_TUI_ICONS   auto | emoji | ascii\n\
         \x20   VIBEX_TUI_KEYS    key-remap file (default <home>/tui-keys.toml)\n\
         \x20   VIBEX_TUI_LOG     spill file for process diagnostics while the\n\
         \x20                     interface owns the terminal (default\n\
         \x20                     $TMPDIR/vibex-tui-<pid>.log)\n\
         \x20   NO_COLOR          disable colour entirely\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(arguments: Vec<String>) -> Result<ExitCode, Failure> {
        run_with_mode(arguments, InvocationMode::Standalone)
    }

    #[test]
    fn usage_documents_every_entry_point() {
        let text = usage();
        for needle in [
            "vibex connect",
            "vibex status",
            "vibex computer",
            "--channel",
            "VIBEX_HOME",
            "VIBEX_CHANNEL",
            "local mode",
            "remote mode",
        ] {
            assert!(text.contains(needle), "usage is missing {needle}");
        }
    }

    #[test]
    fn multicall_argv0_detection_matches_client_names_only() {
        for matched in [
            "vibex",
            "/usr/bin/vibex",
            "/Applications/Vibex.app/Contents/MacOS/vibex",
            "vibex-tui",
            "/usr/bin/vibex-tui",
            "vibex.exe",
        ] {
            assert!(
                is_multicall_cli_argv0(Some(OsStr::new(matched))),
                "{matched} should dispatch to CLI mode"
            );
        }
        for unmatched in [
            "vibex-desktop",
            "/usr/bin/vibex-desktop",
            "/Applications/Vibex.app/Contents/MacOS/vibex-desktop",
            "Vibex.AppImage",
            "vibex-server",
            "",
        ] {
            assert!(
                !is_multicall_cli_argv0(Some(OsStr::new(unmatched))),
                "{unmatched} must stay in desktop mode"
            );
        }
        assert!(!is_multicall_cli_argv0(None));
    }

    #[test]
    fn multicall_restart_args_prefix_flag_without_duplication() {
        let base = vec![
            MULTICALL_CLI_FLAG.to_string(),
            "--home".to_string(),
            "/var/lib/vibex".to_string(),
            "--remote".to_string(),
        ];
        let authority = restart_args_for_mode(
            authority_restart_args(&base),
            InvocationMode::MulticallDesktop,
        );
        assert_eq!(
            authority,
            vec![
                MULTICALL_CLI_FLAG,
                "--home",
                "/var/lib/vibex",
                "--take-over",
            ]
        );
        let remote = restart_args_for_mode(
            remote_restart_args(&authority),
            InvocationMode::MulticallDesktop,
        );
        assert_eq!(
            remote,
            vec![MULTICALL_CLI_FLAG, "--home", "/var/lib/vibex", "--remote"]
        );
        let standalone =
            restart_args_for_mode(authority_restart_args(&base), InvocationMode::Standalone);
        assert_eq!(standalone, vec!["--home", "/var/lib/vibex", "--take-over"]);
    }

    #[test]
    fn help_and_version_short_circuit() {
        assert!(matches!(
            run(vec!["--help".to_string()]),
            Err(Failure::Usage(_))
        ));
        match run(vec!["--version".to_string()]) {
            Err(Failure::Usage(text)) => assert_eq!(text, format!("vibex {VERSION}")),
            other => panic!("expected version output, got {other:?}"),
        }
    }

    #[test]
    fn status_reports_without_attaching() {
        // `status` must succeed where the real run would fail, because
        // explaining that failure is its whole purpose.
        let home = std::env::temp_dir()
            .join("vibex-status-probe")
            .join("desktop-preview");
        let code = run(vec![
            "status".to_string(),
            "--home".to_string(),
            home.to_string_lossy().into_owned(),
        ])
        .expect("status does not need a seat");
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn connect_without_a_target_is_rejected() {
        assert!(matches!(
            run(vec!["connect".to_string()]),
            Err(Failure::Message(_))
        ));
    }

    #[test]
    fn unknown_options_are_rejected_with_usage() {
        match run(vec!["--wat".to_string()]) {
            Err(Failure::Message(text)) => assert!(text.contains("USAGE")),
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    #[test]
    fn strip_seat_mode_flags_removes_prior_mode_flags_and_duplicates() {
        let raw = vec![
            "tui".to_string(),
            "--home".to_string(),
            "/var/lib/vibex".to_string(),
            "--remote".to_string(),
            "--channel".to_string(),
            "preview".to_string(),
            "--local".to_string(),
            "--take-over".to_string(),
            "--theme".to_string(),
            "nord".to_string(),
            "--take-over".to_string(),
        ];
        assert_eq!(
            strip_seat_mode_flags(&raw),
            vec![
                "tui",
                "--home",
                "/var/lib/vibex",
                "--channel",
                "preview",
                "--theme",
                "nord",
            ]
        );
        assert_eq!(
            authority_restart_args(&raw),
            vec![
                "tui",
                "--home",
                "/var/lib/vibex",
                "--channel",
                "preview",
                "--theme",
                "nord",
                "--take-over",
            ]
        );
        assert_eq!(
            remote_restart_args(&raw),
            vec![
                "tui",
                "--home",
                "/var/lib/vibex",
                "--channel",
                "preview",
                "--theme",
                "nord",
                "--remote",
            ]
        );
        // Repeated handover/yield cycles must not accumulate seat flags.
        let cycled = authority_restart_args(&remote_restart_args(&authority_restart_args(&raw)));
        assert_eq!(
            cycled
                .iter()
                .filter(|arg| arg.as_str() == "--take-over")
                .count(),
            1
        );
        assert!(
            !cycled
                .iter()
                .any(|arg| arg == "--local" || arg == "--remote")
        );
    }

    #[test]
    fn home_watch_guard_terminates_promptly_on_drop() {
        let dir = tempfile::tempdir().expect("temp dir");
        let offer = vibex_tui::HandoverOffer::new();
        let guard = watch_home_with_interval(
            dir.path(),
            offer.clone(),
            std::time::Duration::from_secs(30),
        );
        // Let the worker enter the timed condvar wait.
        std::thread::sleep(std::time::Duration::from_millis(20));

        let started = std::time::Instant::now();
        drop(guard);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "HomeWatchGuard drop waited for the full polling interval instead of waking immediately"
        );
        assert!(
            !offer.is_available(),
            "stopping before the first interval elapsed should not run a redundant probe"
        );
    }

    #[test]
    fn home_watch_guard_polls_while_alive_and_stops_after_drop() {
        let dir = tempfile::tempdir().expect("temp dir");
        let offer = vibex_tui::HandoverOffer::new();
        let guard = watch_home_with_interval(
            dir.path(),
            offer.clone(),
            std::time::Duration::from_millis(15),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !offer.is_available() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            offer.is_available(),
            "watch_home should publish availability when the home lock is free"
        );

        drop(guard);
        offer.set_available(false);
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(
            !offer.is_available(),
            "dropped HomeWatchGuard must not continue polling the home lock"
        );
    }

    #[test]
    fn resolve_restart_executable_prefers_valid_absolute_appimage_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let appimage = dir.path().join("Vibex.AppImage");
        std::fs::write(&appimage, b"appimage").unwrap();
        let dir_candidate = dir.path().join("appimage-dir");
        std::fs::create_dir_all(&dir_candidate).unwrap();
        let current_exe = dir.path().join("usr/bin/vibex");

        assert_eq!(
            resolve_restart_executable(
                Some(appimage.clone().into_os_string()),
                current_exe.clone()
            ),
            appimage
        );
        assert_eq!(
            resolve_restart_executable(None, current_exe.clone()),
            current_exe
        );
        assert_eq!(
            resolve_restart_executable(Some(std::ffi::OsString::new()), current_exe.clone()),
            current_exe
        );
        assert_eq!(
            resolve_restart_executable(Some(std::ffi::OsString::from("   ")), current_exe.clone()),
            current_exe
        );
        assert_eq!(
            resolve_restart_executable(
                Some(std::ffi::OsString::from("relative/Vibex.AppImage")),
                current_exe.clone()
            ),
            current_exe
        );
        assert_eq!(
            resolve_restart_executable(
                Some(dir.path().join("missing.AppImage").into_os_string()),
                current_exe.clone()
            ),
            current_exe
        );
        assert_eq!(
            resolve_restart_executable(Some(dir_candidate.into_os_string()), current_exe.clone()),
            current_exe
        );
    }

    #[test]
    fn restart_command_sanitizes_inherited_appimage_environment() {
        let source = include_str!("cli.rs");
        let body = source
            .split("fn build_restart_command(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn restart_with_args").next())
            .expect("build_restart_command body");
        assert!(
            body.contains(
                "vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd)"
            ),
            "build_restart_command must sanitize inherited AppImage environment"
        );

        let exe = std::path::Path::new("/opt/vibex/Vibex.AppImage");
        let args = authority_restart_args(&["tui".to_string(), "--remote".to_string()]);
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut cmd = build_restart_command(exe, &args);
        assert_eq!(cmd.get_program(), exe.as_os_str());
        let actual_args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
        assert_eq!(
            actual_args,
            vec![
                std::ffi::OsStr::new("tui"),
                std::ffi::OsStr::new("--take-over")
            ]
        );

        #[cfg(target_os = "linux")]
        {
            use std::collections::BTreeMap;
            use std::ffi::{OsStr, OsString};
            use std::path::Path;

            let app_dir = Path::new("/tmp/.mount_vibex-tui-test");
            let inherited = BTreeMap::from([
                (
                    "PATH",
                    OsString::from("/tmp/.mount_vibex-tui-test/usr/bin:/usr/bin"),
                ),
                (
                    "LD_LIBRARY_PATH",
                    OsString::from("/tmp/.mount_vibex-tui-test/usr/lib:/opt/host/lib"),
                ),
            ]);
            vibex_core::process_environment::sanitize_appimage_environment(
                &mut cmd,
                app_dir,
                |key| inherited.get(key).cloned(),
            );
            let envs: BTreeMap<&OsStr, Option<&OsStr>> = cmd.get_envs().collect();
            assert_eq!(
                envs.get(OsStr::new("PATH")),
                Some(&Some(OsStr::new("/usr/bin")))
            );
            assert_eq!(
                envs.get(OsStr::new("LD_LIBRARY_PATH")),
                Some(&Some(OsStr::new("/opt/host/lib")))
            );
            assert_eq!(envs.get(OsStr::new("APPIMAGE")), Some(&None));
            assert_eq!(envs.get(OsStr::new("APPDIR")), Some(&None));
        }
    }
}
