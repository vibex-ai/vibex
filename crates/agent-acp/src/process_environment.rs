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
}
