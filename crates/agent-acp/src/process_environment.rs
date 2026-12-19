//! Process hygiene shared by every agent-side child, plus the one Windows flag
//! the ACP spawn path adds on top of it.
//!
//! The AppImage policy itself lives in [`vibex_core::process_environment`]: the
//! computer-use helper launches the same kind of host binary from the same
//! mount, and a second copy of the rule is a second place for the two to drift.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Filename for the Windows Node.js preload hook that enforces `windowsHide: true`
/// on every `child_process` API and bypasses npm `.cmd` shims.
pub const WINDOWS_NODE_CHILD_PROCESS_HOOK_NAME: &str = "vibex-windows-child-process.cjs";

/// Preload script injected via `NODE_OPTIONS` (and required directly by managed
/// npm launchers) on Windows so descendant processes spawned by Node-based ACP
/// agents and MCP servers do not flash standalone CMD console windows.
pub const WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE: &str = r#""use strict";
if (process.platform === "win32" && !globalThis.__vibexWindowsChildProcessHookInstalled) {
  globalThis.__vibexWindowsChildProcessHookInstalled = true;
  try {
    const childProcess = require("child_process");
    const fs = require("fs");
    const path = require("path");
    const util = require("util");
    const { syncBuiltinESMExports } = require("module");
    const promisifyCustom = util && util.promisify && util.promisify.custom;
    const hiddenOptions = (options) => ({ ...(options || {}), windowsHide: true });
    const resolveOptionsArg = (args, options) =>
      args == null && options !== undefined ? options : args;

    // npm installs every Windows command as a `.cmd` shim that re-runs `node`
    // on the package's entry script. Spawning the shim makes Node go through
    // `cmd.exe`, which allocates a console host per child and adds a process
    // and a shell parse to every launch. The shim's script path is stable, so
    // resolve it once and spawn `process.execPath` directly instead.
    const shimCache = new Map();
    const nodeShim = (command) => {
      if (typeof command !== "string") return null;
      const lower = command.toLowerCase();
      if (!lower.endsWith(".cmd") && !lower.endsWith(".bat")) return null;
      if (shimCache.has(command)) return shimCache.get(command);
      let resolved = null;
      try {
        const source = fs.readFileSync(command, "utf8");
        const match = source.match(/"(%dp0%[^"]*\.(?:c|m)?js)"/i);
        if (match) {
          const script = path.resolve(
            path.dirname(command),
            match[1].replace(/%dp0%/gi, "."),
          );
          if (fs.existsSync(script)) {
            resolved = { command: process.execPath, args: [script] };
          }
        }
      } catch {
        // A shim that cannot be read or is not a Node launcher keeps the
        // original command; the caller falls back to the shell path.
      }
      shimCache.set(command, resolved);
      return resolved;
    };
    const withNodeShim = (command, args, options) => {
      const shim = nodeShim(command);
      if (!shim) return null;
      return {
        command: shim.command,
        args: shim.args.concat(Array.isArray(args) ? args : []),
        options: { ...hiddenOptions(options), shell: false },
      };
    };

    const wrapSpawn = (original) => function(command, args, options) {
      if (Array.isArray(args)) {
        const shim = withNodeShim(command, args, options);
        if (shim) return original.call(this, shim.command, shim.args, shim.options);
        return original.call(this, command, args, hiddenOptions(options));
      }
      const effectiveOptions = resolveOptionsArg(args, options);
      const shim = withNodeShim(command, [], effectiveOptions);
      if (shim) return original.call(this, shim.command, shim.args, shim.options);
      return original.call(this, command, hiddenOptions(effectiveOptions));
    };
    const wrapExecFileSync = (original) => function(file, args, options) {
      if (Array.isArray(args)) {
        const shim = withNodeShim(file, args, options);
        if (shim) return original.call(this, shim.command, shim.args, shim.options);
        return original.call(this, file, args, hiddenOptions(options));
      }
      const effectiveOptions = resolveOptionsArg(args, options);
      const shim = withNodeShim(file, [], effectiveOptions);
      if (shim) return original.call(this, shim.command, shim.args, shim.options);
      return original.call(this, file, hiddenOptions(effectiveOptions));
    };

    childProcess.spawn = wrapSpawn(childProcess.spawn);
    childProcess.spawnSync = wrapSpawn(childProcess.spawnSync);
    childProcess.fork = wrapSpawn(childProcess.fork);
    childProcess.execFileSync = wrapExecFileSync(childProcess.execFileSync);

    const originalExec = childProcess.exec;
    const wrappedExec = function(command, options, callback) {
      if (typeof options === "function") {
        return originalExec.call(this, command, hiddenOptions(), options);
      }
      return originalExec.call(this, command, hiddenOptions(options), callback);
    };
    if (promisifyCustom && typeof originalExec[promisifyCustom] === "function") {
      const originalExecPromisify = originalExec[promisifyCustom];
      Object.defineProperty(wrappedExec, promisifyCustom, {
        value: function(command, options) {
          return originalExecPromisify.call(this, command, hiddenOptions(options));
        },
        configurable: true,
      });
    }
    childProcess.exec = wrappedExec;

    const originalExecSync = childProcess.execSync;
    childProcess.execSync = function(command, options) {
      return originalExecSync.call(this, command, hiddenOptions(options));
    };

    const originalExecFile = childProcess.execFile;
    const wrappedExecFile = function(file, args, options, callback) {
      if (Array.isArray(args)) {
        if (typeof options === "function") {
          const shim = withNodeShim(file, args, undefined);
          if (shim) return originalExecFile.call(this, shim.command, shim.args, shim.options, options);
          return originalExecFile.call(this, file, args, hiddenOptions(), options);
        }
        const shim = withNodeShim(file, args, options);
        if (shim) return originalExecFile.call(this, shim.command, shim.args, shim.options, callback);
        return originalExecFile.call(this, file, args, hiddenOptions(options), callback);
      }
      if (typeof args === "function") {
        const shim = withNodeShim(file, [], undefined);
        if (shim) return originalExecFile.call(this, shim.command, shim.args, shim.options, args);
        return originalExecFile.call(this, file, [], hiddenOptions(), args);
      }
      if (args == null) {
        if (typeof options === "function") {
          const shim = withNodeShim(file, [], undefined);
          if (shim) return originalExecFile.call(this, shim.command, shim.args, shim.options, options);
          return originalExecFile.call(this, file, [], hiddenOptions(), options);
        }
        const shim = withNodeShim(file, [], options);
        if (shim) return originalExecFile.call(this, shim.command, shim.args, shim.options, callback);
        return originalExecFile.call(this, file, [], hiddenOptions(options), callback);
      }
      const shim = withNodeShim(file, [], args);
      if (shim) return originalExecFile.call(this, shim.command, shim.args, shim.options, options);
      return originalExecFile.call(this, file, [], hiddenOptions(args), options);
    };
    if (promisifyCustom && typeof originalExecFile[promisifyCustom] === "function") {
      const originalExecFilePromisify = originalExecFile[promisifyCustom];
      Object.defineProperty(wrappedExecFile, promisifyCustom, {
        value: function(file, args, options) {
          if (Array.isArray(args)) {
            const shim = withNodeShim(file, args, options);
            if (shim) return originalExecFilePromisify.call(this, shim.command, shim.args, shim.options);
            return originalExecFilePromisify.call(this, file, args, hiddenOptions(options));
          }
          const effectiveOptions = resolveOptionsArg(args, options);
          const shim = withNodeShim(file, [], effectiveOptions);
          if (shim) return originalExecFilePromisify.call(this, shim.command, shim.args, shim.options);
          return originalExecFilePromisify.call(this, file, [], hiddenOptions(effectiveOptions));
        },
        configurable: true,
      });
    }
    childProcess.execFile = wrappedExecFile;

    const preloadPath = __filename.replace(/\\/g, "/");
    const inheritedOptions = process.env.NODE_OPTIONS || "";
    if (
      !inheritedOptions.includes(preloadPath) &&
      !inheritedOptions.includes("vibex-windows-child-process.cjs")
    ) {
      const preloadOption = `--require="${preloadPath}"`;
      process.env.NODE_OPTIONS = [inheritedOptions, preloadOption].filter(Boolean).join(" ");
    }
    if (typeof syncBuiltinESMExports === "function") {
      syncBuiltinESMExports();
    }
  } catch {
    // Best-effort console suppression must never break a user-installed Node runtime.
  }
}
"#;

/// Remove the ACP child from the desktop's controlling terminal before the
/// process-group hook moves it into the background. Some CLIs open `/dev/tty`
/// for interactive services even in ACP mode; a background process group that
/// does so is stopped by `SIGTTIN` and never answers the ACP handshake.
///
/// `setsid()` would detach the child too, but it cannot be used here: the child
/// is spawned into its own process group, a session leader may not call
/// `setpgid`, and the group spawn registers that call immediately after this
/// hook. A `setsid()` in this hook would therefore fail every spawn.
#[cfg(unix)]
pub fn detach_from_controlling_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: the hook only performs async-signal-safe syscalls between fork
    // and exec. It does not allocate, lock, or access shared Rust state.
    unsafe {
        command.pre_exec(|| {
            const DEV_TTY: &[u8] = b"/dev/tty\0";
            // The child may not have a controlling terminal (for example in a
            // service or test process), so failure to open it is expected.
            let fd = libc::open(DEV_TTY.as_ptr().cast(), libc::O_RDWR | libc::O_CLOEXEC);
            if fd >= 0 {
                // `libc` names `TIOCNOTTY` for Linux and the BSDs but not for
                // Android, although the Android kernel implements the same
                // request, so Android names Linux's `<asm-generic/ioctls.h>`
                // value for itself instead of shipping without a detach.
                #[cfg(target_os = "android")]
                let request = 0x5422;
                #[cfg(not(target_os = "android"))]
                let request = libc::TIOCNOTTY;

                libc::ioctl(fd, request);
                libc::close(fd);
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
pub fn detach_from_controlling_terminal(_command: &mut Command) {}

#[cfg(any(target_os = "linux", target_os = "android"))]
const LINUX_PARENT_DEATH_SIGNAL: libc::c_int = libc::SIGTERM;

/// Ask the Linux/Android kernel to deliver `signal` to the child if the thread
/// that forked it exits, and close the fork-to-`prctl` race window by checking
/// `getppid()` immediately afterward.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn attach_linux_parent_death_signal(
    command: &mut Command,
    parent_pid: libc::pid_t,
    signal: libc::c_int,
) {
    use std::os::unix::process::CommandExt as _;

    // SAFETY: the hook only performs async-signal-safe syscalls between fork
    // and exec (`prctl`, `getppid`, `_exit`). It does not allocate, lock, or
    // access shared Rust state.
    unsafe {
        command.pre_exec(move || {
            // Best-effort under restrictive seccomp filters: if `prctl` fails
            // we still check whether the parent already exited during the fork
            // window without aborting normal process startup.
            let _ = libc::prctl(
                libc::PR_SET_PDEATHSIG,
                signal as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            );
            if libc::getppid() != parent_pid {
                libc::_exit(128 + signal);
            }
            Ok(())
        });
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
type SpawnerJob = Box<dyn FnOnce() + Send + 'static>;

/// Dedicated process-lifetime OS thread used to fork ACP children on Linux and
/// Android.
///
/// Linux delivers `PR_SET_PDEATHSIG` when the *thread* that called `fork()`
/// exits, not when the parent process exits. Spawning directly from a Tokio
/// `spawn_blocking` thread or any other short-lived worker thread would
/// prematurely terminate long-lived ACP children as soon as that thread idles
/// out. Funneling `spawn()` through a single immortal thread guarantees the
/// kernel only sends `SIGTERM` when the entire parent process exits or is
/// killed (`SIGKILL` / OOM / crash).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn pdeathsig_spawner_sender() -> Option<&'static std::sync::mpsc::Sender<SpawnerJob>> {
    use std::sync::OnceLock;
    use std::sync::mpsc;

    static SPAWNER_TX: OnceLock<Option<mpsc::Sender<SpawnerJob>>> = OnceLock::new();
    SPAWNER_TX
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<SpawnerJob>();
            let spawned = std::thread::Builder::new()
                .name("vibex-acp-pdeathsig-spawner".to_string())
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        job();
                    }
                });
            match spawned {
                Ok(_) => Some(tx),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "failed to start dedicated ACP PR_SET_PDEATHSIG spawner thread; falling back to caller thread"
                    );
                    None
                }
            }
        })
        .as_ref()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn run_on_pdeathsig_spawner_thread<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    let Some(tx) = pdeathsig_spawner_sender() else {
        return f();
    };
    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
    let job: SpawnerJob = Box::new(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let _ = reply_tx.send(outcome);
    });
    if let Err(std::sync::mpsc::SendError(job)) = tx.send(job) {
        job();
    }
    match reply_rx.recv() {
        Ok(Ok(value)) => value,
        Ok(Err(payload)) => std::panic::resume_unwind(payload),
        Err(_) => panic!("ACP PR_SET_PDEATHSIG spawner thread exited unexpectedly"),
    }
}

/// Spawn an ACP child inside its own process group (`kill_on_drop(true)`).
///
/// - On Windows, preserves [`WINDOWS_CREATE_NO_WINDOW`] on the
///   [`command_group::AsyncCommandGroup`] builder because `command-group`
///   overwrites `Command::creation_flags` when adding `CREATE_SUSPENDED`.
///   Windows also binds the child to a `KILL_ON_JOB_CLOSE` Job Object via
///   `kill_on_drop(true)`.
/// - On Linux/Android, attaches `PR_SET_PDEATHSIG(SIGTERM)` (with a post-fork
///   `getppid()` race check) and executes the spawn on a dedicated
///   process-lifetime thread so short-lived caller threads exiting never
///   trigger spurious parent-death signals.
pub(crate) fn spawn_acp_command_group(
    mut command: tokio::process::Command,
) -> std::io::Result<command_group::AsyncGroupChild> {
    use command_group::AsyncCommandGroup as _;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        run_on_pdeathsig_spawner_thread(move || {
            let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
            // SAFETY: `getpid` is always safe to call.
            let parent_pid = unsafe { libc::getpid() };
            attach_linux_parent_death_signal(
                command.as_std_mut(),
                parent_pid,
                LINUX_PARENT_DEATH_SIGNAL,
            );
            command.group().kill_on_drop(true).spawn()
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let mut process_group = command.group();
        #[cfg(windows)]
        process_group.creation_flags(WINDOWS_CREATE_NO_WINDOW);
        process_group.kill_on_drop(true).spawn()
    }
}

/// Spawn a non-grouped async ACP helper child (for example a managed adapter
/// health probe or bridge contract probe).
///
/// On Linux/Android, attaches `PR_SET_PDEATHSIG(SIGTERM)` on the dedicated
/// process-lifetime spawner thread. On Windows, the caller's
/// [`sanitize_inherited_appimage_environment`] has already applied
/// [`WINDOWS_CREATE_NO_WINDOW`] to `command`, and `command.spawn()` preserves
/// those creation flags untouched.
pub(crate) fn spawn_acp_tokio_command(
    mut command: tokio::process::Command,
) -> std::io::Result<tokio::process::Child> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        run_on_pdeathsig_spawner_thread(move || {
            let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
            // SAFETY: `getpid` is always safe to call.
            let parent_pid = unsafe { libc::getpid() };
            attach_linux_parent_death_signal(
                command.as_std_mut(),
                parent_pid,
                LINUX_PARENT_DEATH_SIGNAL,
            );
            command.spawn()
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        command.spawn()
    }
}

/// Spawn a blocking `std::process::Command` ACP child.
///
/// On Linux/Android, attaches `PR_SET_PDEATHSIG(SIGTERM)` on the dedicated
/// process-lifetime spawner thread. On Windows, the caller's
/// [`sanitize_inherited_appimage_environment`] has already applied
/// [`WINDOWS_CREATE_NO_WINDOW`] to `command`, and `command.spawn()` preserves
/// those creation flags untouched.
pub(crate) fn spawn_acp_std_command(mut command: Command) -> std::io::Result<std::process::Child> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        run_on_pdeathsig_spawner_thread(move || {
            // SAFETY: `getpid` is always safe to call.
            let parent_pid = unsafe { libc::getpid() };
            attach_linux_parent_death_signal(&mut command, parent_pid, LINUX_PARENT_DEATH_SIGNAL);
            command.spawn()
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        command.spawn()
    }
}

#[cfg(windows)]
pub(crate) const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Configure ACP child processes without leaking AppImage paths or opening
/// standalone Windows console windows.
pub fn sanitize_inherited_appimage_environment(command: &mut Command) {
    vibex_core::process_environment::sanitize_inherited_appimage_environment(command);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        command.creation_flags(WINDOWS_CREATE_NO_WINDOW);
    }
}

/// Append `--require="<hook_path>"` to an existing `NODE_OPTIONS` value unless
/// the hook is already present or the path cannot be safely quoted.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn append_windows_node_preload_option(
    existing: Option<&str>,
    hook_path: &Path,
) -> Option<String> {
    let raw_path = hook_path.to_str()?;
    if raw_path.is_empty()
        || raw_path.contains('"')
        || raw_path.contains('\n')
        || raw_path.contains('\r')
    {
        return None;
    }
    let normalized = raw_path.replace('\\', "/");
    let existing_trimmed = existing.map(str::trim).unwrap_or("");
    if existing_trimmed.contains(&normalized)
        || existing_trimmed.contains(WINDOWS_NODE_CHILD_PROCESS_HOOK_NAME)
    {
        return None;
    }
    let preload = format!("--require=\"{normalized}\"");
    if existing_trimmed.is_empty() {
        Some(preload)
    } else {
        Some(format!("{existing_trimmed} {preload}"))
    }
}

/// Resolve the effective `NODE_OPTIONS` value for an ACP child process on
/// Windows, preserving any user/profile overlays and respecting explicit unsets.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn resolve_windows_node_options_value(
    env_overlays: &[(String, String)],
    runtime_env: &[(String, String)],
    required_env: &[(String, String)],
    env_unsets: &[String],
    hook_path: &Path,
    ambient_lookup: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let explicit = env_overlays
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("NODE_OPTIONS"))
        .or_else(|| {
            runtime_env
                .iter()
                .rev()
                .find(|(key, _)| key.eq_ignore_ascii_case("NODE_OPTIONS"))
        })
        .or_else(|| {
            required_env
                .iter()
                .rev()
                .find(|(key, _)| key.eq_ignore_ascii_case("NODE_OPTIONS"))
        })
        .map(|(_, value)| value.clone());

    if explicit.is_none()
        && env_unsets
            .iter()
            .any(|unset| unset.eq_ignore_ascii_case("NODE_OPTIONS"))
    {
        return None;
    }

    let existing = explicit.or_else(|| ambient_lookup("NODE_OPTIONS"));
    append_windows_node_preload_option(existing.as_deref(), hook_path)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn ensure_windows_node_preload_hook_in(dir: &Path) -> Option<PathBuf> {
    let hook_path = dir.join(WINDOWS_NODE_CHILD_PROCESS_HOOK_NAME);
    let expected = WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE.as_bytes();
    if std::fs::read(&hook_path).ok().as_deref() == Some(expected) {
        return Some(hook_path);
    }
    if crate::private_fs::write_private_runtime_file_atomic(&hook_path, expected).is_err()
        && std::fs::read(&hook_path).ok().as_deref() != Some(expected)
    {
        return None;
    }
    Some(hook_path)
}

#[cfg(windows)]
pub(crate) fn ensure_windows_node_preload_hook() -> Option<PathBuf> {
    let base_dir = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    ensure_windows_node_preload_hook_in(&base_dir.join("Vibex").join("runtime"))
}

/// Inject the Windows Node `child_process` console-hiding preload hook into a
/// `Command`'s `NODE_OPTIONS` environment variable on Windows. No-op on other
/// platforms.
#[cfg(windows)]
pub fn apply_windows_node_preload_hook_to_command(command: &mut Command) {
    if let Some(hook_path) = ensure_windows_node_preload_hook() {
        let existing = std::env::var("NODE_OPTIONS").ok();
        if let Some(effective) = append_windows_node_preload_option(existing.as_deref(), &hook_path)
        {
            command.env("NODE_OPTIONS", effective);
        }
    }
}

#[cfg(not(windows))]
pub fn apply_windows_node_preload_hook_to_command(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn acp_child_does_not_inherit_the_controlling_terminal() {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(
            "if dd if=/dev/tty of=/dev/null count=0 2>/dev/null; then exit 42; else exit 0; fi",
        );
        detach_from_controlling_terminal(&mut command);

        let status = command.status().unwrap();

        assert!(status.success());
    }

    #[test]
    fn windows_node_preload_option_handles_spaces_dedup_and_unsets() {
        let hook_path = Path::new(
            r"C:\Users\Alice Smith\AppData\Local\Vibex\runtime\vibex-windows-child-process.cjs",
        );
        assert_eq!(
            append_windows_node_preload_option(None, hook_path).as_deref(),
            Some(
                r#"--require="C:/Users/Alice Smith/AppData/Local/Vibex/runtime/vibex-windows-child-process.cjs""#
            )
        );
        assert_eq!(
            append_windows_node_preload_option(Some("--max-old-space-size=4096"), hook_path)
                .as_deref(),
            Some(
                r#"--max-old-space-size=4096 --require="C:/Users/Alice Smith/AppData/Local/Vibex/runtime/vibex-windows-child-process.cjs""#
            )
        );
        // Already loaded via another install root's hook file: do not duplicate.
        assert_eq!(
            append_windows_node_preload_option(
                Some(r#"--require="D:/other/vibex-windows-child-process.cjs""#),
                hook_path
            ),
            None
        );

        // Explicit unset without re-setting overlay skips injection.
        assert_eq!(
            resolve_windows_node_options_value(
                &[],
                &[],
                &[],
                &["NODE_OPTIONS".to_string()],
                hook_path,
                |_| Some("--trace-warnings".to_string()),
            ),
            None
        );

        // Explicit overlay overrides ambient and unset, and keeps user flags.
        assert_eq!(
            resolve_windows_node_options_value(
                &[(
                    "NODE_OPTIONS".to_string(),
                    "--dns-result-order=ipv4first".to_string()
                )],
                &[],
                &[],
                &["NODE_OPTIONS".to_string()],
                hook_path,
                |_| Some("--trace-warnings".to_string()),
            )
            .as_deref(),
            Some(
                r#"--dns-result-order=ipv4first --require="C:/Users/Alice Smith/AppData/Local/Vibex/runtime/vibex-windows-child-process.cjs""#
            )
        );
    }

    #[test]
    fn windows_node_preload_hook_materializes_and_patches_all_child_process_apis() {
        let temp = tempfile::tempdir().unwrap();
        let hook_path = ensure_windows_node_preload_hook_in(temp.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&hook_path).unwrap(),
            WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE
        );
        // Second call reuses identical file without rewriting.
        assert_eq!(
            ensure_windows_node_preload_hook_in(temp.path()).unwrap(),
            hook_path
        );

        for required in [
            "__vibexWindowsChildProcessHookInstalled",
            "windowsHide: true",
            "childProcess.spawn =",
            "childProcess.spawnSync =",
            "childProcess.fork =",
            "childProcess.exec =",
            "childProcess.execSync =",
            "childProcess.execFile =",
            "childProcess.execFileSync =",
            "promisifyCustom",
            "process.env.NODE_OPTIONS",
            "syncBuiltinESMExports()",
        ] {
            assert!(
                WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE.contains(required),
                "missing {required} in WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE"
            );
        }

        // If `node` is installed in the test environment, verify syntax AND
        // execute the hook under a simulated win32 platform to validate every
        // patched API (including `execSync`, `(cmd, undefined, opts)`, and
        // `util.promisify(exec/execFile)` custom return shape).
        if let Ok(check) = Command::new("node")
            .env_remove("NODE_OPTIONS")
            .arg("--check")
            .arg(&hook_path)
            .output()
        {
            assert!(
                check.status.success(),
                "node --check failed: {}",
                String::from_utf8_lossy(&check.stderr)
            );
            let test_script = r#"
const assert = require("assert");
const util = require("util");
const hookPath = process.argv[1];
const cp = require("child_process");
const calls = [];
for (const name of ["spawn", "spawnSync", "fork", "exec", "execSync", "execFile", "execFileSync"]) {
  const fn = function(...args) { calls.push([name, args]); return name; };
  if (name === "exec" || name === "execFile") {
    fn[util.promisify.custom] = function(...args) {
      calls.push([`${name}:promisify`, args]);
      const p = Promise.resolve({ stdout: "ok", stderr: "" });
      p.child = { pid: 1 };
      return p;
    };
  }
  cp[name] = fn;
}
Object.defineProperty(process, "platform", { value: "win32" });
require(hookPath);
// Requiring a second time must be idempotent.
require(hookPath);

cp.spawn("echo", undefined, { cwd: "/tmp" });
cp.spawnSync("echo", ["hi"]);
cp.fork("worker.js", undefined, { silent: true });
cp.exec("echo hi", () => {});
cp.execSync("echo hi");
cp.execFile("git", undefined, { cwd: "/tmp" }, () => {});
cp.execFileSync("git", undefined, { cwd: "/tmp" });

const execAsync = util.promisify(cp.exec);
const execFileAsync = util.promisify(cp.execFile);
const p1 = execAsync("echo hi", { cwd: "/tmp" });
const p2 = execFileAsync("git", ["status"], { cwd: "/tmp" });
assert.ok(p1.child && p2.child, "promisified exec/execFile must preserve .child");

Promise.all([p1, p2]).then(([r1, r2]) => {
  assert.deepStrictEqual(r1, { stdout: "ok", stderr: "" });
  assert.deepStrictEqual(r2, { stdout: "ok", stderr: "" });

  assert.strictEqual(calls.length, 9);
  assert.strictEqual(calls[0][0], "spawn");
  assert.strictEqual(calls[0][1][1].cwd, "/tmp");
  assert.strictEqual(calls[0][1][1].windowsHide, true);

  assert.strictEqual(calls[1][0], "spawnSync");
  assert.strictEqual(calls[1][1][2].windowsHide, true);

  assert.strictEqual(calls[2][0], "fork");
  assert.strictEqual(calls[2][1][1].silent, true);
  assert.strictEqual(calls[2][1][1].windowsHide, true);

  assert.strictEqual(calls[3][0], "exec");
  assert.strictEqual(calls[3][1][1].windowsHide, true);
  assert.strictEqual(typeof calls[3][1][2], "function");

  assert.strictEqual(calls[4][0], "execSync");
  assert.strictEqual(calls[4][1][1].windowsHide, true);

  assert.strictEqual(calls[5][0], "execFile");
  assert.strictEqual(calls[5][1][2].cwd, "/tmp");
  assert.strictEqual(calls[5][1][2].windowsHide, true);
  assert.strictEqual(typeof calls[5][1][3], "function");

  assert.strictEqual(calls[6][0], "execFileSync");
  assert.strictEqual(calls[6][1][1].cwd, "/tmp");
  assert.strictEqual(calls[6][1][1].windowsHide, true);

  assert.strictEqual(calls[7][0], "exec:promisify");
  assert.strictEqual(calls[7][1][1].cwd, "/tmp");
  assert.strictEqual(calls[7][1][1].windowsHide, true);

  assert.strictEqual(calls[8][0], "execFile:promisify");
  assert.deepStrictEqual(calls[8][1][1], ["status"]);
  assert.strictEqual(calls[8][1][2].cwd, "/tmp");
  assert.strictEqual(calls[8][1][2].windowsHide, true);

  assert.ok((process.env.NODE_OPTIONS || "").includes("vibex-windows-child-process.cjs"));
}).catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
            let run = Command::new("node")
                .env_remove("NODE_OPTIONS")
                .arg("-e")
                .arg(test_script)
                .arg(&hook_path)
                .output()
                .unwrap();
            assert!(
                run.status.success(),
                "node hook behavior test failed: {}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
    }

    #[test]
    fn windows_no_window_and_acp_spawn_wrappers_contract() {
        let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let process_env_src =
            std::fs::read_to_string(crate_root.join("src/process_environment.rs")).unwrap();
        let runtime_src = std::fs::read_to_string(crate_root.join("src/runtime.rs")).unwrap();
        let managed_adapter_src =
            std::fs::read_to_string(crate_root.join("src/managed_adapter.rs")).unwrap();
        let bridge_contract_src =
            std::fs::read_to_string(crate_root.join("src/bridge_contract.rs")).unwrap();
        let lib_src = std::fs::read_to_string(crate_root.join("src/lib.rs")).unwrap();

        // Windows must keep CREATE_NO_WINDOW on both standard commands and
        // command-group builders (since `command-group` overwrites inner
        // creation flags with `CREATE_SUSPENDED`).
        assert!(
            process_env_src.contains("command.creation_flags(WINDOWS_CREATE_NO_WINDOW);"),
            "sanitize_inherited_appimage_environment must keep WINDOWS_CREATE_NO_WINDOW"
        );
        assert!(
            process_env_src.contains("process_group.creation_flags(WINDOWS_CREATE_NO_WINDOW);"),
            "spawn_acp_command_group must keep WINDOWS_CREATE_NO_WINDOW on Windows"
        );

        // Every ACP child process spawn site must go through the shared
        // cross-platform spawn helpers instead of raw `command.group()`.
        assert!(runtime_src.contains("crate::process_environment::spawn_acp_command_group("));
        assert!(
            !runtime_src.contains("command.group()"),
            "runtime.rs should not bypass spawn_acp_command_group with raw command.group()"
        );
        assert!(
            managed_adapter_src.contains("crate::process_environment::spawn_acp_tokio_command(")
        );
        assert!(
            bridge_contract_src.contains("crate::process_environment::spawn_acp_tokio_command(")
        );
        assert!(lib_src.contains("process_environment::spawn_acp_std_command("));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as a child process by PR_SET_PDEATHSIG tests"]
    fn pdeathsig_test_helper() {
        let Ok(role) = std::env::var("VIBEX_PDEATHSIG_TEST_ROLE") else {
            return;
        };
        match role.as_str() {
            "wait_for_stdin_eof" => {
                println!("\nREADY=1");
                let _ = std::io::Write::flush(&mut std::io::stdout());
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
            }
            "middleman_parent" => {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let sleep_cmd = || {
                        let mut cmd = Command::new(std::env::current_exe().unwrap());
                        cmd.arg("--exact")
                            .arg("process_environment::tests::pdeathsig_test_helper")
                            .arg("--ignored")
                            .arg("--nocapture")
                            .arg("--test-threads=1")
                            .env("VIBEX_PDEATHSIG_TEST_ROLE", "sleep_until_killed")
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null());
                        detach_from_controlling_terminal(&mut cmd);
                        cmd
                    };

                    let _group_child =
                        spawn_acp_command_group(tokio::process::Command::from(sleep_cmd()))
                            .unwrap();
                    let _tokio_child =
                        spawn_acp_tokio_command(tokio::process::Command::from(sleep_cmd()))
                            .unwrap();
                    let mut std_child = spawn_acp_std_command(sleep_cmd()).unwrap();

                    let pids = [
                        _group_child.id().unwrap(),
                        _tokio_child.id().unwrap(),
                        std_child.id(),
                    ];
                    println!("\nGRANDCHILD_PIDS={},{},{}", pids[0], pids[1], pids[2]);
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                    // Hold all child handles alive so Drop never runs when this
                    // middleman receives SIGKILL; only kernel PR_SET_PDEATHSIG
                    // can terminate the grandchildren.
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    let _ = std_child.wait();
                });
            }
            "sleep_until_killed" => {
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            other => panic!("unexpected VIBEX_PDEATHSIG_TEST_ROLE: {other}"),
        }
    }

    #[cfg(target_os = "linux")]
    fn helper_std_command(role: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--exact")
            .arg("process_environment::tests::pdeathsig_test_helper")
            .arg("--ignored")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env("VIBEX_PDEATHSIG_TEST_ROLE", role)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        cmd
    }

    #[cfg(target_os = "linux")]
    fn read_prefixed_value(buf_reader: &mut impl std::io::BufRead, prefix: &str) -> String {
        let mut line = String::new();
        loop {
            line.clear();
            let read = buf_reader.read_line(&mut line).unwrap();
            assert!(
                read > 0,
                "helper stdout ended before emitting `{prefix}` line"
            );
            if let Some(value) = line.trim().strip_prefix(prefix) {
                return value.to_string();
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn linux_pid_is_gone_or_zombie(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only checks process existence without delivering a signal.
        if unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Ok(stat) => stat
                .rsplit_once(") ")
                .and_then(|(_, rest)| rest.chars().next())
                .is_some_and(|state| matches!(state, 'Z' | 'X')),
            Err(_) => false,
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn acp_child_sets_pdeathsig_and_survives_caller_thread_exit() {
        // Part 1: blocking std::process::Command spawned from a short-lived thread.
        let mut std_child = std::thread::spawn(|| {
            let mut cmd = helper_std_command("wait_for_stdin_eof");
            detach_from_controlling_terminal(&mut cmd);
            spawn_acp_std_command(cmd).unwrap()
        })
        .join()
        .unwrap();

        let mut std_stdout = std::io::BufReader::new(std_child.stdout.take().unwrap());
        assert_eq!(read_prefixed_value(&mut std_stdout, "READY="), "1");

        // Give the kernel time to deliver any spurious PDEATHSIG if the child
        // had been forked on the now-exited caller thread instead of the
        // dedicated process-lifetime spawner thread.
        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!(
            std_child.try_wait().unwrap().is_none(),
            "ACP child exited prematurely after short-lived caller thread exited"
        );
        drop(std_child.stdin.take());
        let status = std_child.wait().unwrap();
        drop(std_stdout);
        assert!(status.success(), "std child exited with {status:?}");

        // Part 2 & 3: grouped and non-grouped tokio::process::Command spawned
        // from short-lived threads entering a Tokio runtime handle.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        let mut grouped_child = std::thread::spawn(move || {
            let _enter = handle.enter();
            let mut cmd = tokio::process::Command::from(helper_std_command("wait_for_stdin_eof"));
            detach_from_controlling_terminal(cmd.as_std_mut());
            spawn_acp_command_group(cmd).unwrap()
        })
        .join()
        .unwrap();

        let handle = runtime.handle().clone();
        let mut tokio_child = std::thread::spawn(move || {
            let _enter = handle.enter();
            let mut cmd = tokio::process::Command::from(helper_std_command("wait_for_stdin_eof"));
            detach_from_controlling_terminal(cmd.as_std_mut());
            spawn_acp_tokio_command(cmd).unwrap()
        })
        .join()
        .unwrap();

        runtime.block_on(async {
            use tokio::io::AsyncBufReadExt as _;

            let stdout = grouped_child.inner().stdout.take().unwrap();
            let mut reader = tokio::io::BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                let read = reader.read_line(&mut line).await.unwrap();
                assert!(read > 0, "grouped helper stdout ended before READY");
                if line.trim() == "READY=1" {
                    break;
                }
            }

            let tokio_stdout = tokio_child.stdout.take().unwrap();
            let mut tokio_reader = tokio::io::BufReader::new(tokio_stdout);
            loop {
                line.clear();
                let read = tokio_reader.read_line(&mut line).await.unwrap();
                assert!(read > 0, "tokio helper stdout ended before READY");
                if line.trim() == "READY=1" {
                    break;
                }
            }

            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            assert!(
                grouped_child.try_wait().unwrap().is_none(),
                "grouped ACP child exited prematurely after short-lived caller thread exited"
            );
            assert!(
                tokio_child.try_wait().unwrap().is_none(),
                "tokio ACP child exited prematurely after short-lived caller thread exited"
            );
            drop(grouped_child.inner().stdin.take());
            drop(tokio_child.stdin.take());
            assert!(grouped_child.wait().await.unwrap().success());
            assert!(tokio_child.wait().await.unwrap().success());
            drop(reader);
            drop(tokio_reader);
        });

        // Direct kernel PR_GET_PDEATHSIG inspection on the child's main thread
        // (Rust's libtest executes `#[test]` on a worker thread, and Linux
        // clears `pdeath_signal` on `clone()`, so a single-threaded child is
        // needed to read `PR_GET_PDEATHSIG` directly).
        if Command::new("python3")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            let probe_script = "import ctypes; libc = ctypes.CDLL(None); sig = ctypes.c_int(-1); assert libc.prctl(2, ctypes.byref(sig), 0, 0, 0) == 0; print(f'PDEATHSIG={sig.value}', flush=True)";
            let make_probe_cmd = || {
                let mut cmd = Command::new("python3");
                cmd.arg("-c")
                    .arg(probe_script)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped());
                detach_from_controlling_terminal(&mut cmd);
                cmd
            };

            let mut std_probe = spawn_acp_std_command(make_probe_cmd()).unwrap();
            let mut std_probe_stdout = std::io::BufReader::new(std_probe.stdout.take().unwrap());
            let std_sig: libc::c_int = read_prefixed_value(&mut std_probe_stdout, "PDEATHSIG=")
                .parse()
                .unwrap();
            assert!(std_probe.wait().unwrap().success());
            drop(std_probe_stdout);
            assert_eq!(std_sig, LINUX_PARENT_DEATH_SIGNAL);

            runtime.block_on(async {
                use tokio::io::AsyncReadExt as _;

                let mut grouped_probe =
                    spawn_acp_command_group(tokio::process::Command::from(make_probe_cmd()))
                        .unwrap();
                let mut grouped_out = String::new();
                grouped_probe
                    .inner()
                    .stdout
                    .take()
                    .unwrap()
                    .read_to_string(&mut grouped_out)
                    .await
                    .unwrap();
                assert!(grouped_probe.wait().await.unwrap().success());
                assert_eq!(
                    grouped_out
                        .trim()
                        .strip_prefix("PDEATHSIG=")
                        .unwrap()
                        .parse::<libc::c_int>()
                        .unwrap(),
                    LINUX_PARENT_DEATH_SIGNAL
                );

                let mut tokio_probe =
                    spawn_acp_tokio_command(tokio::process::Command::from(make_probe_cmd()))
                        .unwrap();
                let mut tokio_out = String::new();
                tokio_probe
                    .stdout
                    .take()
                    .unwrap()
                    .read_to_string(&mut tokio_out)
                    .await
                    .unwrap();
                assert!(tokio_probe.wait().await.unwrap().success());
                assert_eq!(
                    tokio_out
                        .trim()
                        .strip_prefix("PDEATHSIG=")
                        .unwrap()
                        .parse::<libc::c_int>()
                        .unwrap(),
                    LINUX_PARENT_DEATH_SIGNAL
                );
            });
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn acp_children_exit_when_parent_process_is_sigkilled() {
        let mut middleman = helper_std_command("middleman_parent")
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut middleman_stdout = std::io::BufReader::new(middleman.stdout.take().unwrap());
        let grandchild_pids: Vec<libc::pid_t> =
            read_prefixed_value(&mut middleman_stdout, "GRANDCHILD_PIDS=")
                .split(',')
                .map(|raw| raw.parse::<libc::pid_t>().unwrap())
                .collect();
        assert_eq!(grandchild_pids.len(), 3);

        for &pid in &grandchild_pids {
            assert!(
                !linux_pid_is_gone_or_zombie(pid),
                "grandchild {pid} should be running before parent SIGKILL"
            );
        }

        // Hard-kill the middleman with SIGKILL so Rust Drop cannot run; only
        // the kernel's PR_SET_PDEATHSIG(SIGTERM) can clean up all 3 children.
        middleman.kill().unwrap();
        let _ = middleman.wait();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut all_exited = false;
        while std::time::Instant::now() < deadline {
            if grandchild_pids
                .iter()
                .all(|&pid| linux_pid_is_gone_or_zombie(pid))
            {
                all_exited = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        if !all_exited {
            // Best-effort cleanup so a failing test never leaks a sleep helper.
            for &pid in &grandchild_pids {
                // SAFETY: terminating our own test grandchildren on timeout.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        assert!(
            all_exited,
            "ACP grandchildren {grandchild_pids:?} survived SIGKILL of their parent process"
        );
    }
}
