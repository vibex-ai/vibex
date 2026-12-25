//! Terminal ownership: entering the alternate screen, handing the terminal to
//! another program, and — most importantly — always giving it back.
//!
//! Three hand-off shapes are needed and each has a distinct failure mode:
//!
//! * [`TerminalGuard`] restores on `Drop` **and** installs a panic hook, so a
//!   panic inside a render or a backend call cannot leave the user in raw mode
//!   with an invisible cursor.
//! * [`with_terminal_restored`] runs a child that needs a real TTY (`$EDITOR`,
//!   `git commit`) and re-enters the TUI afterwards even if the child failed.
//! * Restoration is best-effort across *all* steps: the code deliberately keeps
//!   going after the first error instead of returning early, because a partial
//!   restore is still better than none.
//!
//! Taking the screen also means taking `stderr`: while the guard is active, the
//! process's own diagnostics are diverted into a spill file by [`crate::console`]
//! so that a stray `eprintln!` from anywhere in the process cannot land in a
//! frame. [`report_captured_stderr`] says where they went once the screen is
//! back.
//!
//! The clipboard goes through OSC 52, so the client never links an
//! X11/Wayland clipboard crate and never touches the user's display server.
//!
//! Taking the screen is also where the keyboard protocol is asked for, because
//! without it a terminal cannot report a chord like `Shift+Enter` at all — see
//! [`push_keyboard_enhancement`].

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

use vibex_backend::{BackendError, BackendResult};

/// The keyboard-protocol flags the client asks a capable terminal for.
///
/// `DISAMBIGUATE_ESCAPE_CODES` is what makes `Shift+Enter` a key of its own: a
/// terminal that has not been asked for the protocol sends the same carriage
/// return for `Enter` and `Shift+Enter`, so "break the line" and "send" arrive
/// as one event and only one of them can win.
///
/// `REPORT_ALTERNATE_KEYS` is what keeps *text* intact under it. The protocol
/// reports a shifted key as its unshifted code plus a `Shift` modifier, and the
/// character the reader actually pressed travels only in the alternate keycode;
/// without the flag `Shift+2` would type `2` rather than `@`.
const KEYBOARD_ENHANCEMENT: KeyboardEnhancementFlags =
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        .union(KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS);

/// Whether those flags are currently pushed onto the terminal's stack.
///
/// A terminal that does not implement the protocol ignores both sequences, so
/// this exists only to keep the pop balanced with the push: a `Pop` a terminal
/// never had pushed is not an error, but it is also not ours to send when a
/// parent program may have flags of its own.
static KEYBOARD_ENHANCED: AtomicBool = AtomicBool::new(false);

/// Whether both stdin and stdout are interactive terminals.
///
/// A TUI that cannot ask a question has to fail loudly instead of half-drawing;
/// the caller uses this to print a plain error and exit non-zero.
pub fn is_interactive_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Restores the terminal. Idempotent, and safe to call from a panic hook.
pub fn restore_terminal() {
    // Every step is attempted even if an earlier one failed: leaving the
    // cursor hidden is worse than a failed mouse-mode reset.
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    // The keyboard protocol is popped first and only when it was pushed, so the
    // program that gets the terminal back reads the keys it expects rather than
    // one it never asked to have reported this way.
    if KEYBOARD_ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        crossterm::cursor::Show,
        DisableMouseCapture,
        DisableBracketedPaste,
        // Focus reporting is what tells the notifier whether the reader is
        // looking at the session in front of them; the program that gets the
        // terminal back must not keep receiving those reports.
        crossterm::event::DisableFocusChange
    );
    let _ = stdout.flush();
    // `stderr` comes back last: whatever is printed after the screen is
    // restored — a panic message, a late diagnostic — is visible again.
    crate::console::restore_stderr();
}

/// Ask the terminal to report keys the legacy encoding cannot distinguish.
///
/// Deliberately optimistic. The two sequences are defined to be ignored by a
/// terminal that does not implement the protocol, and the question can only be
/// asked through the same input queue the interface is about to read: asking
/// first would stall startup on every terminal that answers the companion
/// device-attributes query but not this one, for an answer that changes nothing
/// but the wording of the key bar. A terminal that ignores the push keeps its
/// legacy keys, where `Ctrl+J` — a line feed, which every terminal sends as a
/// byte of its own — is the newline chord.
fn push_keyboard_enhancement() {
    let mut stdout = io::stdout();
    let pushed = execute!(stdout, PushKeyboardEnhancementFlags(KEYBOARD_ENHANCEMENT));
    if pushed.is_ok() {
        KEYBOARD_ENHANCED.store(true, Ordering::SeqCst);
    }
}

/// Report the diagnostics captured while the interface owned the terminal.
///
/// They are kept off the screen by design, so naming the spill file is what
/// makes "diverted" mean something other than "lost". Callers run this after
/// [`TerminalGuard::release`], when `stderr` is a terminal again.
pub fn report_captured_stderr() {
    if let Some((path, bytes)) = crate::console::captured() {
        eprintln!(
            "vibex: {bytes} bytes of in-process diagnostics were captured in {}",
            path.display()
        );
    }
}

/// Owns the terminal for the lifetime of the interface.
pub struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    /// Enter raw mode and the alternate screen.
    pub fn enter() -> BackendResult<Self> {
        // The diversion goes up before the alternate screen does: output
        // written in between would still land in the frame.
        let _ = crate::console::divert_stderr();
        let entered = (|| -> io::Result<()> {
            enable_raw_mode()?;
            let mut stdout = io::stdout();
            execute!(
                stdout,
                EnterAlternateScreen,
                EnableMouseCapture,
                EnableBracketedPaste,
                // Asked for with the screen: a terminal that does not implement
                // focus reporting ignores the sequence, and the notifier treats
                // the missing answer as "assume the reader is at the terminal".
                crossterm::event::EnableFocusChange,
                crossterm::cursor::Hide
            )?;
            stdout.flush()
        })();
        if let Err(error) = entered {
            // A half-entered terminal is worse than none, so give back whatever
            // was taken — including `stderr` — before reporting the failure.
            restore_terminal();
            return Err(BackendError::failed(
                "tui_terminal_unavailable",
                error.to_string(),
            ));
        }
        // Asked for after the screen is taken, and a terminal that will not
        // answer is not a terminal that cannot run the interface.
        push_keyboard_enhancement();
        install_panic_hook();
        Ok(Self { active: true })
    }

    /// Hand the terminal back early. Dropping afterwards is a no-op.
    pub fn release(&mut self) {
        if self.active {
            restore_terminal();
            self.active = false;
        }
    }

    /// Re-enter after a child program has finished with the terminal.
    pub fn reacquire(&mut self) -> BackendResult<()> {
        if self.active {
            return Ok(());
        }
        *self = Self::enter()?;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.release();
    }
}

fn install_panic_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Restore first: the previous hook may print, and printing into the
            // alternate screen is exactly what we are trying to avoid.
            restore_terminal();
            previous(info);
        }));
    });
}

/// Run `f` with the terminal handed back to the operating system.
///
/// Used for `$EDITOR` and for interactive git commands. The guard is released
/// before the callback and re-acquired afterwards, so a panic or an `Err`
/// inside `f` still leaves the TUI usable.
pub fn with_terminal_restored<T>(
    guard: &mut TerminalGuard,
    f: impl FnOnce() -> T,
) -> Result<T, BackendError> {
    guard.release();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    // Re-acquire regardless of how the child ended.
    let reacquire = guard.reacquire();
    match result {
        Ok(value) => {
            reacquire?;
            Ok(value)
        }
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|value| (*value).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "child program panicked".to_string());
            // Report both failures when re-acquisition also failed, so the
            // user is not told only half of what went wrong.
            match reacquire {
                Ok(()) => Err(BackendError::failed("tui_child_failed", message)),
                Err(error) => Err(BackendError::failed(
                    "tui_child_failed",
                    format!(
                        "{message}; the interface could not be restored: {}",
                        error.message
                    ),
                )),
            }
        }
    }
}

/// Replace `exec`-style hand-off: run a program and wait for it.
///
/// Sanitizes inherited Linux AppImage environment variables so host programs
/// such as `$EDITOR` load system libraries instead of the AppImage mount.
pub fn run_child(program: &str, arguments: &[String]) -> BackendResult<i32> {
    let mut command = std::process::Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    let status = command.args(arguments).status().map_err(|error| {
        BackendError::failed(
            "tui_child_spawn_failed",
            format!("could not run {program}: {error}"),
        )
    })?;
    Ok(status.code().unwrap_or(-1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UrlOpenPlatform {
    MacOs,
    Windows,
    OtherUnix,
}

impl UrlOpenPlatform {
    const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::OtherUnix
        }
    }
}

fn validate_open_url(raw: &str) -> BackendResult<&str> {
    if raw.chars().any(char::is_control) {
        return Err(BackendError::failed(
            "tui_open_url_refused",
            "URL contains control characters and will not be opened",
        ));
    }
    let url = raw.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(BackendError::failed(
            "tui_open_url_refused",
            format!("{url} is not a link this client will open"),
        ));
    }
    Ok(url)
}

fn url_open_command_spec_for(platform: UrlOpenPlatform, url: &str) -> (&'static str, Vec<String>) {
    match platform {
        UrlOpenPlatform::MacOs => ("open", vec![url.to_string()]),
        UrlOpenPlatform::Windows => (
            "rundll32.exe",
            vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()],
        ),
        UrlOpenPlatform::OtherUnix => ("xdg-open", vec![url.to_string()]),
    }
}

fn url_open_command_spec(url: &str) -> (&'static str, Vec<String>) {
    url_open_command_spec_for(UrlOpenPlatform::current(), url)
}

#[cfg(unix)]
fn spawn_detached_child_reaper(
    mut child: std::process::Child,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("vibex-tui-open-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
        })
        .ok()
}

fn reap_detached_child(child: std::process::Child) {
    #[cfg(unix)]
    {
        let _ = spawn_detached_child_reaper(child);
    }

    #[cfg(not(unix))]
    let _ = child;
}

/// Hand a URL to whatever this desktop uses to open links.
///
/// The caller does not block on the child: a browser outlives the key press
/// that asked for it, and a client that blocked on one would freeze until the
/// reader closed a window it never opened. On Unix, a lightweight background
/// reaper thread collects the detached opener's exit status so it never
/// lingers as a zombie process.
///
/// Only `http` and `https` without control characters are handed over.
/// Everything else — a `file:`, a `javascript:`, or something with no scheme
/// at all — reaches the opener as a path or a flag, which is how a "link"
/// becomes a way to run something.
pub fn open_url(url: &str) -> BackendResult<()> {
    let url = validate_open_url(url)?;
    let (program, arguments) = url_open_command_spec(url);
    let mut command = std::process::Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    command
        .args(&arguments)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let child = command.spawn().map_err(|error| {
        BackendError::failed(
            "tui_open_url_failed",
            format!("could not open {url}: {error}"),
        )
    })?;
    reap_detached_child(child);
    Ok(())
}

/// Open `$EDITOR` (or `$VISUAL`) on `body` and return the edited text.
pub fn edit_in_editor(title: &str, body: &str) -> BackendResult<Option<String>> {
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "vi".to_string());

    let scratch = EditorScratch::create(title, body)
        .map_err(|error| BackendError::failed("tui_editor_scratch_failed", error.to_string()))?;

    let mut parts = editor.split_whitespace();
    let program = parts.next().unwrap_or("vi").to_string();
    let mut arguments = parts.map(str::to_string).collect::<Vec<_>>();
    arguments.push(scratch.path.to_string_lossy().to_string());
    const EDITOR_SCRATCH_MAX_BYTES: usize = 16 * 1024 * 1024;
    let status = run_child(&program, &arguments);
    let edited = crate::user_home::read_private_regular_utf8_bounded(
        &scratch.path,
        EDITOR_SCRATCH_MAX_BYTES,
    )
    .ok();
    status?;
    Ok(edited)
}

/// Ensures `dir` exists as a real non-symlink directory restricted to `0700`
/// on Unix.
fn ensure_private_dir(dir: &std::path::Path) -> io::Result<std::path::PathBuf> {
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "refusing non-directory or symlink scratch directory: {}",
                        dir.display()
                    ),
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(0o700);
            builder.create(dir)?;
            let meta = std::fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "refusing non-directory or symlink scratch directory: {}",
                        dir.display()
                    ),
                ));
            }
        }
        Err(error) => return Err(error),
    }

    #[cfg(unix)]
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;

    Ok(dir.to_path_buf())
}

/// Ensures a fallback scratch directory exists without following a symlink at
/// the leaf path, tightening permissions when newly created (or best-effort if
/// already existing, such as a shared system temp directory).
fn ensure_fallback_scratch_dir(dir: &std::path::Path) -> io::Result<std::path::PathBuf> {
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "refusing non-directory or symlink scratch directory: {}",
                        dir.display()
                    ),
                ));
            }
            #[cfg(unix)]
            {
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(0o700);
            builder.create(dir)?;
            let meta = std::fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "refusing non-directory or symlink scratch directory: {}",
                        dir.display()
                    ),
                ));
            }
            #[cfg(unix)]
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Err(error) => return Err(error),
    }

    Ok(dir.to_path_buf())
}

fn ensure_private_scratch_dir_from(
    vibex_tmp: Option<std::path::PathBuf>,
    tmpdir_env: Option<std::ffi::OsString>,
    user_home_dir: Option<std::path::PathBuf>,
    fallback_temp: std::path::PathBuf,
) -> io::Result<std::path::PathBuf> {
    if let Some(dir) = vibex_tmp {
        return ensure_private_dir(&dir);
    }
    if let Some(dir) = tmpdir_env.and_then(crate::user_home::non_empty_env_path) {
        return ensure_fallback_scratch_dir(&dir);
    }
    if let Some(home) = user_home_dir {
        return ensure_private_dir(&home.join("tmp"));
    }
    ensure_fallback_scratch_dir(&fallback_temp)
}

/// Resolves and ensures the user-private scratch directory for editor drafts
/// and clipboard temporary files.
///
/// Prefers `crate::user_home::vibex_tmp_dir()` (`0700` on Unix, rejecting
/// symlinks), falling back to `TMPDIR` -> `~/tmp` -> `std::env::temp_dir()`.
fn ensure_private_scratch_dir() -> io::Result<std::path::PathBuf> {
    ensure_private_scratch_dir_from(
        crate::user_home::vibex_tmp_dir(),
        std::env::var_os("TMPDIR"),
        crate::user_home::user_home(),
        std::env::temp_dir(),
    )
}

/// Each editor invocation owns its scratch file, even when sessions use the
/// same title. Cleanup follows that invocation on success and failure alike.
struct EditorScratch {
    path: std::path::PathBuf,
}

impl EditorScratch {
    fn create(title: &str, body: &str) -> io::Result<Self> {
        let scratch_dir = ensure_private_scratch_dir()?;
        let path = scratch_dir.join(format!(
            "vibex-tui-{}-{}-{}.md",
            sanitize(title),
            std::process::id(),
            vibex_core::RequestId::new()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let scratch = Self { path };
        let result = (|| -> io::Result<()> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(body.as_bytes())?;
            file.sync_all()
        })();
        // Close before cleanup on a failed write, including on Windows.
        drop(file);
        result?;
        Ok(scratch)
    }
}

impl Drop for EditorScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .take(24)
        .collect()
}

/// Copy `text` to the system clipboard through OSC 52.
///
/// OSC 52 is understood by tmux, kitty, iTerm2, WezTerm, Windows Terminal and
/// most other modern terminals, and it works over SSH — which a native
/// clipboard library would not.
pub fn copy_to_clipboard(text: &str) -> BackendResult<()> {
    use base64::encode;
    let encoded = encode(text.as_bytes());
    let sequence = format!("\x1b]52;c;{encoded}\x07");
    let mut stdout = io::stdout();
    stdout
        .write_all(sequence.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| BackendError::failed("tui_clipboard_unavailable", error.to_string()))
}

/// Write control bytes the notification layer built.
///
/// The bytes are already a complete sequence (see [`crate::notify`]); this is
/// the one door they leave through, so the frame's own writer stays the only
/// thing that knows about the frame. It is called by the run loop after a draw,
/// never from inside one: a sequence injected between two of the frame's writes
/// would land in the middle of a row.
pub fn write_control(bytes: &[u8]) -> BackendResult<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let mut stdout = io::stdout();
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.flush())
        .map_err(|error| BackendError::failed("tui_notification_unavailable", error.to_string()))
}

/// How long a clipboard helper may take before it is killed.
///
/// These programs talk to a clipboard owner that may be gone; a request that
/// has not answered in a moment is not going to. The budget has to fit the
/// slowest helper, which is the shell on macOS and Windows that has to start an
/// interpreter first — and it is spent on a worker thread, so the interface
/// never waits for it.
const CLIPBOARD_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(2_000);

/// Maximum bytes captured from a clipboard helper process (16 MiB).
///
/// Intentionally larger than [`crate::composer::IMAGE_MAX_BYTES`] (5 MiB) so
/// oversized user screenshots still reach the composer's explicit "image
/// exceeds 5 MiB" diagnostic while capping runaway clipboard streams.
const CLIPBOARD_CAPTURE_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Image types the composer can attach, in the order a clipboard is asked for
/// them. PNG first: a screenshot is always one.
const IMAGE_TYPES: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
];

/// Read an image off the system clipboard, if there is one.
///
/// A terminal gives a client no way to ask for pixels, so this shells out to
/// whichever clipboard tool the desktop provides: `wl-paste` on Wayland,
/// `xclip` under X11, `pngpaste` or `osascript` on macOS, PowerShell on
/// Windows. A machine with none of them simply has no clipboard images, which
/// is reported as `None` rather than an error — the reader can still attach a
/// file by path.
///
/// The clipboard decides what kind of image it holds — a screenshot is a PNG,
/// a picture copied out of a browser or a photo library is usually a JPEG — so
/// the offered types are listed first and the bytes are read back under the
/// type the owner offers. Asking for PNG and nothing else finds nothing on half
/// the clipboards it meets.
pub fn read_clipboard_image() -> Option<(String, Vec<u8>)> {
    // Wayland. A clipboard that lists no image is not a reason to stop: an X11
    // application's copy may only be visible through the compatibility layer.
    let wayland = list_clipboard_types("wl-paste", &["--list-types"])
        .and_then(|listing| first_image_type(&listing));
    if let Some(mime) = wayland
        && let Some(bytes) = run_clipboard_command(
            "wl-paste",
            &[
                "--no-newline".to_string(),
                "--type".to_string(),
                mime.clone(),
            ],
        )
    {
        return Some((mime, bytes));
    }
    // X11.
    let x11 = list_clipboard_types("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"])
        .and_then(|listing| first_image_type(&listing));
    if let Some(mime) = x11
        && let Some(bytes) = run_clipboard_command(
            "xclip",
            &[
                "-selection".to_string(),
                "clipboard".to_string(),
                "-t".to_string(),
                mime.clone(),
                "-o".to_string(),
            ],
        )
    {
        return Some((mime, bytes));
    }
    // macOS: `pngpaste` when it is installed, otherwise the system script host,
    // which can write the clipboard's PNG to a file and needs no install.
    if let Some(bytes) = run_clipboard_command("pngpaste", &["-".to_string()]) {
        return Some(("image/png".to_string(), bytes));
    }
    if cfg!(target_os = "macos")
        && let Some(bytes) =
            read_clipboard_image_via_file(|path| Some(macos_clipboard_script(path)))
    {
        return Some(("image/png".to_string(), bytes));
    }
    // Windows.
    read_clipboard_image_via_file(|path| {
        let script = windows_clipboard_script(path)?;
        Some(vec![
            "powershell".to_string(),
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-Command".to_string(),
            script,
        ])
    })
    .map(|bytes| ("image/png".to_string(), bytes))
}

/// Read the clipboard's text, if it has any.
///
/// The reader's own paste gesture: a terminal in bracketed-paste mode never
/// sends the key, so this exists for the ones that do, and for a client that
/// wants to paste without a terminal's help.
pub fn read_clipboard_text() -> Option<String> {
    for (program, args) in [
        ("wl-paste", vec!["--no-newline"]),
        ("xclip", vec!["-selection", "clipboard", "-o"]),
        ("pbpaste", vec![]),
    ] {
        let args = args.into_iter().map(str::to_string).collect::<Vec<_>>();
        if let Some(bytes) = run_clipboard_command(program, &args)
            && let Ok(text) = String::from_utf8(bytes)
        {
            return Some(text);
        }
    }
    None
}

/// A unique path in the user-private scratch directory for a clipboard helper
/// to write into.
fn clipboard_temp_path() -> std::path::PathBuf {
    let dir = ensure_private_scratch_dir().unwrap_or_else(|_| std::env::temp_dir());
    dir.join(format!(
        "vibex-clipboard-{}-{}.png",
        std::process::id(),
        vibex_core::RequestId::new()
    ))
}

/// The first image type a clipboard offers, in [`IMAGE_TYPES`] order.
///
/// Pure, so the parsing is testable without a clipboard.
fn first_image_type(listing: &str) -> Option<String> {
    let offered = listing
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    IMAGE_TYPES
        .iter()
        .find(|wanted| offered.contains(wanted))
        .map(|mime| (*mime).to_string())
}

/// The clipboard's offered types, one per line, or `None` without a helper.
fn list_clipboard_types(program: &str, args: &[&str]) -> Option<String> {
    let args = args
        .iter()
        .map(|arg| (*arg).to_string())
        .collect::<Vec<_>>();
    let bytes = run_clipboard_command(program, &args)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

struct RemoveTempFileGuard {
    path: std::path::PathBuf,
}

impl Drop for RemoveTempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn read_bounded_regular_file(path: &std::path::Path, max_bytes: usize) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let opened_meta = file.metadata().ok()?;
    if !opened_meta.is_file() || opened_meta.len() > max_bytes as u64 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if opened_meta.dev() != meta.dev() || opened_meta.ino() != meta.ino() {
            return None;
        }
    }
    let mut bytes = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return None;
    }
    Some(bytes)
}

/// Run a helper that writes the clipboard image to a unique temporary file,
/// then verify, read, and remove that file.
fn read_clipboard_image_via_file(
    build_command: impl FnOnce(&std::path::Path) -> Option<Vec<String>>,
) -> Option<Vec<u8>> {
    let path = clipboard_temp_path();
    read_clipboard_image_via_path(path, build_command)
}

fn read_clipboard_image_via_path(
    path: std::path::PathBuf,
    build_command: impl FnOnce(&std::path::Path) -> Option<Vec<String>>,
) -> Option<Vec<u8>> {
    let args = build_command(&path)?;
    let (program, rest) = args.split_first()?;
    let _cleanup = RemoveTempFileGuard { path: path.clone() };
    let _ = std::fs::remove_file(&path);
    run_clipboard_command_inner(program, rest, CLIPBOARD_CAPTURE_MAX_BYTES, false)?;
    read_bounded_regular_file(&path, CLIPBOARD_CAPTURE_MAX_BYTES)
}

/// AppleScript command that writes the clipboard's PNG to `path`, passed as a
/// positional `argv` entry rather than interpolated into AppleScript source.
fn macos_clipboard_script(path: &std::path::Path) -> Vec<String> {
    vec![
        "osascript".to_string(),
        "-e".to_string(),
        "on run argv".to_string(),
        "-e".to_string(),
        "set outFile to POSIX file (item 1 of argv)".to_string(),
        "-e".to_string(),
        "set theImage to (the clipboard as «class PNGf»)".to_string(),
        "-e".to_string(),
        "set fh to open for access outFile with write permission".to_string(),
        "-e".to_string(),
        "try".to_string(),
        "-e".to_string(),
        "set eof fh to 0".to_string(),
        "-e".to_string(),
        "write theImage to fh".to_string(),
        "-e".to_string(),
        "close access fh".to_string(),
        "-e".to_string(),
        "on error errMsg number errNum".to_string(),
        "-e".to_string(),
        "close access fh".to_string(),
        "-e".to_string(),
        "error errMsg number errNum".to_string(),
        "-e".to_string(),
        "end try".to_string(),
        "-e".to_string(),
        "end run".to_string(),
        "--".to_string(),
        path.to_string_lossy().into_owned(),
    ]
}

fn windows_clipboard_script_body(path: &std::path::Path) -> String {
    let escaped_path = path.to_string_lossy().replace('\'', "''");
    format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $image = [System.Windows.Forms.Clipboard]::GetImage(); \
         if ($image) {{ $image.Save('{escaped_path}', [System.Drawing.Imaging.ImageFormat]::Png) }}"
    )
}

/// PowerShell that saves the clipboard image to `path`.
fn windows_clipboard_script(path: &std::path::Path) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    Some(windows_clipboard_script_body(path))
}

fn run_clipboard_command_inner(
    program: &str,
    args: &[String],
    max_bytes: usize,
    require_non_empty: bool,
) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut command = Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    // The pipe fills long before an image is done, so a reader thread drains it
    // while the parent watches the clock.
    let mut stdout = child.stdout.take()?;
    let cap = (max_bytes as u64).saturating_add(1);
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut stdout).take(cap).read_to_end(&mut bytes);
        let _ = io::copy(&mut stdout, &mut io::sink());
        bytes
    });
    let deadline = std::time::Instant::now() + CLIPBOARD_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().unwrap_or_default();
                if !status.success()
                    || bytes.len() > max_bytes
                    || (require_non_empty && bytes.is_empty())
                {
                    return None;
                }
                return Some(bytes);
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            // A helper that overruns is killed: the reader thread sees EOF and
            // ends by itself.
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

/// Run one clipboard helper, with a deadline and a size cap.
fn run_clipboard_command(program: &str, args: &[String]) -> Option<Vec<u8>> {
    run_clipboard_command_inner(program, args, CLIPBOARD_CAPTURE_MAX_BYTES, true)
}

/// Base64 for a data URL, exposed so attachments do not grow a second copy.
pub fn encode_base64(input: &[u8]) -> String {
    base64::encode(input)
}

/// Base64 for the terminal's own clipboard, which carries its answer in it.
///
/// `None` for anything that is not valid base64, padding included: the module
/// below is deliberately strict, because a decoder that skips what it does not
/// understand turns a corrupted packet into an apparently valid one.
pub(crate) fn decode_base64(input: &str) -> Option<Vec<u8>> {
    base64::decode(input)
}

/// Minimal base64 so the client does not pull a dependency for two calls.
mod base64 {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(input: &[u8]) -> String {
        let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = *chunk.get(1).unwrap_or(&0) as u32;
            let b2 = *chunk.get(2).unwrap_or(&0) as u32;
            let triple = (b0 << 16) | (b1 << 8) | b2;
            output.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
            output.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
            output.push(if chunk.len() > 1 {
                ALPHABET[((triple >> 6) & 0x3f) as usize] as char
            } else {
                '='
            });
            output.push(if chunk.len() > 2 {
                ALPHABET[(triple & 0x3f) as usize] as char
            } else {
                '='
            });
        }
        output
    }

    /// Decode `input`, refusing anything that is not whole padded base64.
    pub fn decode(input: &str) -> Option<Vec<u8>> {
        let bytes = input.as_bytes();
        if !bytes.len().is_multiple_of(4) {
            return None;
        }
        let mut output = Vec::with_capacity(bytes.len() / 4 * 3);
        for chunk in bytes.chunks(4) {
            let mut values = [0u32; 4];
            let mut padding = 0usize;
            for (index, byte) in chunk.iter().enumerate() {
                if *byte == b'=' {
                    // Padding is only ever the tail of a quantum.
                    if index < 2 {
                        return None;
                    }
                    padding += 1;
                    continue;
                }
                if padding > 0 {
                    // Data behind padding is not a padded quantum.
                    return None;
                }
                values[index] = u32::try_from(ALPHABET.iter().position(|it| it == byte)?).ok()?;
            }
            let triple = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
            output.push(((triple >> 16) & 0xff) as u8);
            if padding < 2 {
                output.push(((triple >> 8) & 0xff) as u8);
            }
            if padding < 1 {
                output.push((triple & 0xff) as u8);
            }
        }
        Some(output)
    }
}

/// The message printed when stdout is not a terminal.
pub fn non_interactive_help() -> &'static str {
    "vibex tui needs an interactive terminal.\n\
     Run it from a terminal, or use a non-interactive entry point such as\n\
     `vibex --help`."
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;

    #[test]
    fn the_offered_image_type_is_the_one_that_is_read_back() {
        // A screenshot is a PNG, a picture from a browser is usually a JPEG,
        // and a client that only ever asks for PNG finds nothing on half the
        // clipboards it meets.
        // PNG is preferred when the clipboard offers it, and JPEG is taken when
        // that is all there is.
        let listing = "text/plain\nTEXT\nimage/jpeg\nimage/png\n";
        assert_eq!(first_image_type(listing).as_deref(), Some("image/png"));
        assert_eq!(
            first_image_type("text/plain\nimage/jpeg").as_deref(),
            Some("image/jpeg")
        );
        assert_eq!(
            first_image_type("image/png\nimage/jpeg").as_deref(),
            Some("image/png")
        );
        assert_eq!(first_image_type("text/plain\nTEXT\n"), None);
        assert_eq!(first_image_type(""), None);
        // A type the composer cannot attach is not a type it asks for.
        assert_eq!(first_image_type("image/tiff\nimage/svg+xml"), None);
        assert_eq!(
            first_image_type("  image/webp  \n"),
            Some("image/webp".to_string())
        );
    }

    #[test]
    fn the_clipboard_scripts_pass_paths_safely_without_injection() {
        let tricky_path = std::path::Path::new("/tmp/o'neil \"quote\"/vibex-clipboard.png");
        let macos = macos_clipboard_script(tricky_path);
        assert_eq!(macos[0], "osascript");
        assert!(macos.iter().any(|part| part == "on run argv"));
        assert!(
            macos
                .iter()
                .any(|part| part.contains("POSIX file (item 1 of argv)"))
        );
        assert!(macos.iter().any(|part| part.contains("PNGf")));
        assert_eq!(macos.get(macos.len() - 2).map(String::as_str), Some("--"));
        assert_eq!(
            macos.last().map(String::as_str),
            Some(tricky_path.to_str().unwrap())
        );
        // Path must never be interpolated into any `-e` AppleScript expression.
        let mut iter = macos.iter();
        while let Some(arg) = iter.next() {
            if arg == "-e" {
                let expr = iter.next().expect("expression after -e");
                assert!(
                    !expr.contains("o'neil") && !expr.contains("{path}"),
                    "path must not be interpolated into AppleScript expression: {expr}"
                );
            }
        }

        // The Windows script body escapes single quotes by doubling them.
        let win_path = std::path::Path::new("C:\\Users\\O'Neil\\tmp\\clip's.png");
        let win_body = windows_clipboard_script_body(win_path);
        assert!(
            win_body.contains("$image.Save('C:\\Users\\O''Neil\\tmp\\clip''s.png'"),
            "Windows clipboard script must double single quotes: {win_body}"
        );
        // The Windows script helper only enables on Windows.
        assert_eq!(
            windows_clipboard_script(std::path::Path::new("x.png")).is_some(),
            cfg!(windows)
        );
    }

    #[test]
    fn clipboard_temp_path_lives_in_private_vibex_tmp_and_is_unpredictable() {
        let home = tempfile::tempdir().expect("temp VIBEX_HOME");
        let _vibex_home = crate::user_home::ScopedTestVibexHome::set(home.path());

        let first = clipboard_temp_path();
        let second = clipboard_temp_path();
        let expected_dir = home.path().join("tmp");
        assert_eq!(first.parent(), Some(expected_dir.as_path()));
        assert_eq!(second.parent(), Some(expected_dir.as_path()));
        assert_ne!(first, second, "clipboard temp paths must be unique");

        let name = first.file_name().unwrap().to_string_lossy();
        let pid_prefix = format!("vibex-clipboard-{}-", std::process::id());
        assert!(
            name.starts_with(&pid_prefix) && name.ends_with(".png"),
            "unexpected clipboard temp name: {name}"
        );
        assert!(
            name.len() > pid_prefix.len() + ".png".len(),
            "clipboard temp name must include RequestId suffix: {name}"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::symlink_metadata(&expected_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "vibex tmp dir must be 0700");
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_clipboard_command_enforces_16_mib_capture_cap() {
        // Small payload succeeds.
        let small = run_clipboard_command(
            "/bin/sh",
            &["-c".to_string(), "printf 'clipboard-ok'".to_string()],
        );
        assert_eq!(small.as_deref(), Some(&b"clipboard-ok"[..]));

        // Exact boundary succeeds; cap + 1 returns None and still drains cleanly.
        let exact = run_clipboard_command_inner(
            "/bin/sh",
            &[
                "-c".to_string(),
                "dd if=/dev/zero bs=1024 count=4 2>/dev/null".to_string(),
            ],
            4096,
            true,
        );
        assert_eq!(exact.as_ref().map(Vec::len), Some(4096));

        let one_over = run_clipboard_command_inner(
            "/bin/sh",
            &[
                "-c".to_string(),
                "dd if=/dev/zero bs=1 count=4097 2>/dev/null".to_string(),
            ],
            4096,
            true,
        );
        assert!(one_over.is_none(), "payload exceeding cap must return None");

        // Exceeding the real 16 MiB CLIPBOARD_CAPTURE_MAX_BYTES cap returns None.
        let oversized = run_clipboard_command(
            "/bin/sh",
            &[
                "-c".to_string(),
                "dd if=/dev/zero bs=65536 count=257 2>/dev/null".to_string(),
            ],
        );
        assert!(
            oversized.is_none(),
            "payload > 16 MiB must be rejected by run_clipboard_command"
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_clipboard_image_via_path_rejects_symlinks_and_cleans_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let secret = dir.path().join("secret.png");
        std::fs::write(&secret, b"sensitive-bytes").expect("write secret");
        let target = dir.path().join("vibex-clipboard-symlink.png");

        let result = read_clipboard_image_via_path(target.clone(), |path| {
            Some(vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "ln -s \"$1\" \"$2\"".to_string(),
                "sh".to_string(),
                secret.to_string_lossy().into_owned(),
                path.to_string_lossy().into_owned(),
            ])
        });
        assert!(
            result.is_none(),
            "symlink clipboard output file must be rejected"
        );
        assert!(
            !target.exists() && std::fs::symlink_metadata(&target).is_err(),
            "RAII guard must remove the temporary path"
        );
        assert!(secret.exists(), "symlink target file must remain untouched");

        // Regular file written by helper is returned and cleaned up.
        let regular_target = dir.path().join("vibex-clipboard-regular.png");
        let regular = read_clipboard_image_via_path(regular_target.clone(), |path| {
            Some(vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "cp \"$1\" \"$2\"".to_string(),
                "sh".to_string(),
                secret.to_string_lossy().into_owned(),
                path.to_string_lossy().into_owned(),
            ])
        });
        assert_eq!(regular.as_deref(), Some(&b"sensitive-bytes"[..]));
        assert!(
            !regular_target.exists(),
            "RAII guard must remove regular clipboard file after reading"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_reference_vectors() {
        assert_eq!(base64::encode(b""), "");
        assert_eq!(base64::encode(b"f"), "Zg==");
        assert_eq!(base64::encode(b"fo"), "Zm8=");
        assert_eq!(base64::encode(b"foo"), "Zm9v");
        assert_eq!(base64::encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64::encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64::encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn base64_handles_cjk_and_emoji() {
        let value = "中文 👋";
        let encoded = base64::encode(value.as_bytes());
        assert!(encoded.len().is_multiple_of(4));
        // The terminal's own clipboard answers in base64, so the two halves
        // have to be each other's inverse for every width of input.
        assert_eq!(decode_base64(&encoded).as_deref(), Some(value.as_bytes()));
    }

    #[test]
    fn base64_decoding_refuses_what_is_not_base64() {
        assert_eq!(decode_base64("").as_deref(), Some(&b""[..]));
        assert_eq!(decode_base64("Zg==").as_deref(), Some(&b"f"[..]));
        assert_eq!(decode_base64("Zm8=").as_deref(), Some(&b"fo"[..]));
        assert_eq!(decode_base64("Zm9v").as_deref(), Some(&b"foo"[..]));
        // A packet is decoded as it arrives, so a truncated quantum must not
        // pass for a short one.
        assert_eq!(decode_base64("Zg="), None);
        assert_eq!(decode_base64("Z"), None);
        // Padding is only ever the tail of a quantum.
        assert_eq!(decode_base64("=Zg="), None);
        assert_eq!(decode_base64("Z=g="), None);
        assert_eq!(decode_base64("Zg==Zg==").as_deref(), Some(&b"ff"[..]));
        // Characters outside the alphabet are refused rather than skipped.
        assert_eq!(decode_base64("Zm9\n"), None);
        assert_eq!(decode_base64("Zm9-"), None);
    }

    #[test]
    fn scratch_filenames_are_sanitized() {
        assert_eq!(sanitize("Hello World!"), "Hello-World-");
        assert_eq!(sanitize("../../etc/passwd"), "------etc-passwd");
        assert!(sanitize(&"x".repeat(100)).len() <= 24);
    }

    #[test]
    fn simultaneous_editors_with_the_same_title_own_separate_scratch_files() {
        let home = tempfile::tempdir().expect("temp VIBEX_HOME");
        let home_path = home.path();
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                let _vibex_home = crate::user_home::ScopedTestVibexHome::set(home_path);
                EditorScratch::create("New session", "first draft")
            });
            let second = scope.spawn(|| {
                let _vibex_home = crate::user_home::ScopedTestVibexHome::set(home_path);
                EditorScratch::create("New session", "second draft")
            });
            (
                first.join().unwrap().unwrap(),
                second.join().unwrap().unwrap(),
            )
        });
        let expected_dir = home_path.join("tmp");
        assert_eq!(first.path.parent(), Some(expected_dir.as_path()));
        assert_eq!(second.path.parent(), Some(expected_dir.as_path()));
        assert_ne!(first.path, second.path);
        assert_eq!(std::fs::read_to_string(&first.path).unwrap(), "first draft");
        assert_eq!(
            std::fs::read_to_string(&second.path).unwrap(),
            "second draft"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let dir_mode = std::fs::symlink_metadata(&expected_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "vibex tmp dir must be 0700");
            for scratch in [&first, &second] {
                let file_mode = std::fs::symlink_metadata(&scratch.path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(file_mode, 0o600, "editor scratch file must be 0600");
            }
        }

        std::fs::write(&first.path, "edited first draft").unwrap();
        let first_path = first.path.clone();
        drop(first);
        assert!(!first_path.exists());
        assert_eq!(
            std::fs::read_to_string(&second.path).unwrap(),
            "second draft"
        );

        let second_path = second.path.clone();
        drop(second);
        assert!(!second_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_scratch_dir_rejects_symlinks_and_follows_fallback_order() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = tempfile::tempdir().expect("tempdir");
        let real_target = root.path().join("real-target");
        std::fs::create_dir(&real_target).expect("create target dir");
        let symlink_tmp = root.path().join("tmp");
        symlink(&real_target, &symlink_tmp).expect("create symlink tmp");

        let _vibex_home = crate::user_home::ScopedTestVibexHome::set(root.path());
        let err = ensure_private_scratch_dir().expect_err("symlink vibex_tmp_dir must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let editor_err = EditorScratch::create("Draft", "hello")
            .err()
            .expect("EditorScratch must fail on symlink tmp dir");
        assert_eq!(editor_err.kind(), io::ErrorKind::InvalidInput);

        // Verify fallback precedence: vibex_tmp -> TMPDIR -> ~/tmp -> temp_dir.
        let tmpdir_candidate = root.path().join("custom-tmpdir");
        let home_candidate = root.path().join("custom-home");
        let fallback_candidate = root.path().join("fallback-temp");

        let chosen_tmpdir = ensure_private_scratch_dir_from(
            None,
            Some(tmpdir_candidate.clone().into_os_string()),
            Some(home_candidate.clone()),
            fallback_candidate.clone(),
        )
        .expect("TMPDIR fallback");
        assert_eq!(chosen_tmpdir, tmpdir_candidate);

        let chosen_home_tmp = ensure_private_scratch_dir_from(
            None,
            Some(std::ffi::OsString::from("   ")),
            Some(home_candidate.clone()),
            fallback_candidate.clone(),
        )
        .expect("home/tmp fallback");
        assert_eq!(chosen_home_tmp, home_candidate.join("tmp"));
        assert_eq!(
            std::fs::symlink_metadata(&chosen_home_tmp)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let chosen_fallback =
            ensure_private_scratch_dir_from(None, None, None, fallback_candidate.clone())
                .expect("temp_dir fallback");
        assert_eq!(chosen_fallback, fallback_candidate);
    }

    #[test]
    fn a_missing_editor_binary_reports_a_spawn_failure() {
        let error = run_child("definitely-not-a-real-binary-xyz", &[]).unwrap_err();
        assert_eq!(error.code, "tui_child_spawn_failed");
    }

    #[test]
    fn running_a_real_child_reports_its_exit_code() {
        let code = run_child("true", &[]).expect("true exists");
        assert_eq!(code, 0);
    }

    #[test]
    fn restoration_is_idempotent() {
        // The guard is not entered here (there is no tty in the test harness),
        // but releasing a never-entered guard must be a no-op rather than a
        // panic.
        let mut guard = TerminalGuard { active: false };
        guard.release();
        guard.release();
    }

    #[test]
    fn the_keyboard_protocol_asks_for_disambiguation_and_alternate_keys() {
        // The exact wire form, because it is the whole fix: without the push a
        // terminal has no way to report `Shift+Enter` as anything but `Enter`.
        // Disambiguate is bit 1 and alternate keys bit 4.
        use crossterm::Command;

        let mut push = String::new();
        PushKeyboardEnhancementFlags(KEYBOARD_ENHANCEMENT)
            .write_ansi(&mut push)
            .expect("the push has an ANSI form");
        assert_eq!(push, "\u{1b}[>5u");

        let mut pop = String::new();
        PopKeyboardEnhancementFlags
            .write_ansi(&mut pop)
            .expect("the pop has an ANSI form");
        assert_eq!(pop, "\u{1b}[<1u");
    }

    #[test]
    fn non_interactive_help_points_at_a_working_command() {
        assert!(non_interactive_help().contains("--help"));
    }

    #[test]
    fn open_url_rejects_non_http_schemes_and_control_characters() {
        for refused in [
            "",
            "   ",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://example.com/file",
            "example.com",
            "https://example.com/a\nb",
            "https://example.com/a\rb",
            "https://example.com/a\0b",
            "https://example.com/\x1b]52;c;abc\x07",
            "https://example.com/trailing\n",
            "https://example.com/trailing\r\n",
            "https://example.com/tab\tpath",
        ] {
            let err = open_url(refused).expect_err("unsafe URL must be refused");
            assert_eq!(
                err.code, "tui_open_url_refused",
                "expected refusal for {refused:?}"
            );
        }

        assert_eq!(
            validate_open_url(
                "  https://github.com/login/oauth/authorize?client_id=abc&scope=repo  "
            )
            .expect("valid https URL with query params should pass"),
            "https://github.com/login/oauth/authorize?client_id=abc&scope=repo"
        );
        assert_eq!(
            validate_open_url("http://127.0.0.1:8080/callback?a=1&b=2")
                .expect("valid http URL should pass"),
            "http://127.0.0.1:8080/callback?a=1&b=2"
        );
    }

    #[test]
    fn url_open_command_spec_uses_rundll32_on_windows_and_preserves_ampersands() {
        let oauth_url = "https://github.com/login/oauth/authorize?client_id=abc&scope=repo";

        let (win_prog, win_args) = url_open_command_spec_for(UrlOpenPlatform::Windows, oauth_url);
        assert_eq!(win_prog, "rundll32.exe");
        assert_ne!(win_prog, "cmd");
        assert!(!win_args.iter().any(|arg| arg.eq_ignore_ascii_case("/C")));
        assert_eq!(
            win_args,
            vec![
                "url.dll,FileProtocolHandler".to_string(),
                oauth_url.to_string(),
            ]
        );

        let (mac_prog, mac_args) = url_open_command_spec_for(UrlOpenPlatform::MacOs, oauth_url);
        assert_eq!(mac_prog, "open");
        assert_eq!(mac_args, vec![oauth_url.to_string()]);

        let (unix_prog, unix_args) =
            url_open_command_spec_for(UrlOpenPlatform::OtherUnix, oauth_url);
        assert_eq!(unix_prog, "xdg-open");
        assert_eq!(unix_args, vec![oauth_url.to_string()]);
    }

    #[test]
    fn external_spawn_paths_sanitize_inherited_appimage_environment() {
        let source = include_str!("terminal.rs");
        let run_child_body = source
            .split("pub fn run_child(")
            .nth(1)
            .and_then(|rest| rest.split("\n#[derive(").next())
            .expect("run_child body");
        assert!(run_child_body.contains("sanitize_inherited_appimage_environment"));

        let open_url_body = source
            .split("pub fn open_url(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// Open `$EDITOR`").next())
            .expect("open_url body");
        assert!(open_url_body.contains("sanitize_inherited_appimage_environment"));
        assert!(open_url_body.contains("reap_detached_child"));

        let clipboard_body = source
            .split("fn run_clipboard_command_inner(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// Run one clipboard helper").next())
            .expect("run_clipboard_command_inner body");
        assert!(clipboard_body.contains("sanitize_inherited_appimage_environment"));
    }

    #[cfg(unix)]
    #[test]
    fn detached_child_reaper_waits_and_leaves_no_zombie() {
        let child = std::process::Command::new("true")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn true");
        #[cfg(target_os = "linux")]
        let pid = child.id();

        let handle = spawn_detached_child_reaper(child).expect("reaper thread should spawn");
        handle
            .join()
            .expect("reaper thread should wait for child exit without panicking");

        #[cfg(target_os = "linux")]
        {
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                && let Some(after_comm) = stat.rsplit_once(") ").map(|(_, rest)| rest)
            {
                let mut fields = after_comm.split_whitespace();
                let state = fields.next();
                let ppid = fields.next().and_then(|s| s.parse::<u32>().ok());
                assert!(
                    !(state == Some("Z") && ppid == Some(std::process::id())),
                    "detached child {pid} remained a zombie after reaping: {stat}"
                );
            }
        }
    }
}
