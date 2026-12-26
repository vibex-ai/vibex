//! Built-in + external CLI code formatting helper (`Shift+Alt+F` and optional
//! Format on Save). Runs off the UI thread with bounded stdin/stdout piping.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn format_code_content(
    relative_path: &str,
    language: Option<&str>,
    content: &str,
) -> Result<String, String> {
    let lang = language
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    // Fast built-in formatter for JSON (zero external dependency).
    if (lang == "json" || relative_path.to_ascii_lowercase().ends_with(".json"))
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(content)
        && let Ok(mut formatted) = serde_json::to_string_pretty(&value)
    {
        formatted.push('\n');
        return Ok(formatted);
    }

    let candidates: Vec<(&str, Vec<String>)> = match lang.as_str() {
        "rust" => vec![
            (
                "rustfmt",
                vec![
                    "--emit".into(),
                    "stdout".into(),
                    "--edition".into(),
                    "2024".into(),
                ],
            ),
            (
                "rustfmt",
                vec![
                    "--emit".into(),
                    "stdout".into(),
                    "--edition".into(),
                    "2021".into(),
                ],
            ),
        ],
        "typescript" | "tsx" | "javascript" | "jsx" | "css" | "scss" | "html" | "markdown"
        | "yaml" | "json" => {
            let file_arg = Path::new(relative_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file.ts")
                .to_string();
            vec![
                (
                    "biome",
                    vec![
                        "format".into(),
                        "--stdin-file-path".into(),
                        file_arg.clone(),
                    ],
                ),
                ("prettier", vec!["--stdin-filepath".into(), file_arg]),
            ]
        }
        "go" => vec![("gofmt", vec![])],
        "python" => vec![
            (
                "ruff",
                vec![
                    "format".into(),
                    "--stdin-filename".into(),
                    relative_path.to_string(),
                    "-".into(),
                ],
            ),
            ("black", vec!["-q".into(), "-".into()]),
        ],
        "c" | "cpp" | "csharp" | "java" => vec![(
            "clang-format",
            vec![format!("--assume-filename={relative_path}")],
        )],
        "bash" | "sh" => vec![("shfmt", vec![])],
        "toml" => vec![("taplo", vec!["fmt".into(), "-".into()])],
        "zig" => vec![("zig", vec!["fmt".into(), "--stdin".into()])],
        _ => Vec::new(),
    };

    if candidates.is_empty() {
        return Err(format!(
            "No formatter configured for language '{}'",
            if lang.is_empty() { "plain text" } else { &lang }
        ));
    }

    let mut last_error = String::new();
    for (program, args) in candidates {
        match run_stdin_formatter(program, &args, content) {
            Ok(output) => return Ok(output),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

const FORMATTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const FORMATTER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);
const MAX_FORMATTER_STDOUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_FORMATTER_STDERR_BYTES: usize = 64 * 1024;

fn spawn_formatter_command(mut command: Command) -> std::io::Result<command_group::GroupChild> {
    use command_group::CommandGroup as _;

    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        vibex_core::process_environment::attach_parent_death_signal(&mut command);
        let mut group = command.group();
        // `command-group` starts with `creation_flags = 0` and overwrites any
        // flags set on the inner `Command` when adding `CREATE_SUSPENDED`, so
        // `CREATE_NO_WINDOW` must be re-applied directly on the group builder.
        #[cfg(windows)]
        group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW);
        group.kill_on_drop(true);
        group.spawn()
    })
}

fn format_timeout_label(timeout: std::time::Duration) -> String {
    if timeout.subsec_nanos() == 0 {
        format!("{}s", timeout.as_secs())
    } else {
        format!("{}ms", timeout.as_millis())
    }
}

fn run_stdin_formatter(program: &str, args: &[String], input: &str) -> Result<String, String> {
    run_stdin_formatter_with_limits(
        program,
        args,
        input,
        FORMATTER_TIMEOUT,
        MAX_FORMATTER_STDOUT_BYTES,
    )
}

#[cfg(all(unix, test))]
fn run_stdin_formatter_with_timeout(
    program: &str,
    args: &[String],
    input: &str,
    timeout: std::time::Duration,
) -> Result<String, String> {
    run_stdin_formatter_with_limits(program, args, input, timeout, MAX_FORMATTER_STDOUT_BYTES)
}

fn run_stdin_formatter_with_limits(
    program: &str,
    args: &[String],
    input: &str,
    timeout: std::time::Duration,
    max_stdout_bytes: usize,
) -> Result<String, String> {
    use std::io::Read as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
    vibex_core::process_environment::apply_windows_no_window(&mut cmd);
    let mut child = spawn_formatter_command(cmd)
        .map_err(|error| format!("Formatter `{program}` unavailable: {error}"))?;
    let stdin = child.inner().stdin.take();
    let stdout = child.inner().stdout.take();
    let stderr = child.inner().stderr.take();
    let writer_done = AtomicBool::new(stdin.is_none());
    let stdout_done = AtomicBool::new(stdout.is_none());
    let stderr_done = AtomicBool::new(stderr.is_none());
    let stdout_overflow = AtomicBool::new(false);

    let (status, stdout_bytes, stderr_bytes) = std::thread::scope(|scope| {
        let writer = stdin.map(|mut stdin| {
            let writer_done = &writer_done;
            scope.spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
                drop(stdin);
                writer_done.store(true, Ordering::Release);
            })
        });
        let stdout_reader = stdout.map(|mut stdout| {
            let stdout_done = &stdout_done;
            let stdout_overflow = &stdout_overflow;
            scope.spawn(move || {
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    match stdout.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(read) => {
                            let remaining = max_stdout_bytes.saturating_sub(bytes.len());
                            if read > remaining {
                                stdout_overflow.store(true, Ordering::Release);
                                break;
                            }
                            bytes.extend_from_slice(&chunk[..read]);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                drop(stdout);
                stdout_done.store(true, Ordering::Release);
                bytes
            })
        });
        let stderr_reader = stderr.map(|mut stderr| {
            let stderr_done = &stderr_done;
            scope.spawn(move || {
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(read) => {
                            let remaining = MAX_FORMATTER_STDERR_BYTES.saturating_sub(bytes.len());
                            if remaining > 0 {
                                let keep = read.min(remaining);
                                bytes.extend_from_slice(&chunk[..keep]);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                drop(stderr);
                stderr_done.store(true, Ordering::Release);
                bytes
            })
        });

        let started = std::time::Instant::now();
        let mut exit_status: Option<std::process::ExitStatus> = None;
        let status = loop {
            if stdout_overflow.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!(
                    "Formatter `{program}` output exceeded {max_stdout_bytes} bytes"
                ));
            }
            if exit_status.is_none() {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exit_status = Some(status);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(format!("Formatter `{program}` failed: {error}"));
                    }
                }
            }
            if let Some(status) = exit_status
                && writer_done.load(Ordering::Acquire)
                && stdout_done.load(Ordering::Acquire)
                && stderr_done.load(Ordering::Acquire)
            {
                if stdout_overflow.load(Ordering::Acquire) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!(
                        "Formatter `{program}` output exceeded {max_stdout_bytes} bytes"
                    ));
                }
                break Ok(status);
            }
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!(
                    "Formatter `{program}` timed out after {}",
                    format_timeout_label(timeout)
                ));
            }
            std::thread::sleep(FORMATTER_POLL_INTERVAL);
        };

        if let Some(handle) = writer {
            let _ = handle.join();
        }
        let stdout_bytes = stdout_reader
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let stderr_bytes = stderr_reader
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        if status.is_ok() && stdout_overflow.load(Ordering::Acquire) {
            Err(format!(
                "Formatter `{program}` output exceeded {max_stdout_bytes} bytes"
            ))
        } else {
            status.map(|exit_status| (exit_status, stdout_bytes, stderr_bytes))
        }
    })?;
    if status.success() {
        String::from_utf8(stdout_bytes)
            .map_err(|error| format!("Formatter `{program}` returned non-UTF-8 output: {error}"))
    } else {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        Err(if stderr.is_empty() {
            format!("Formatter `{program}` exited with {status}")
        } else {
            format!("`{program}`: {stderr}")
        })
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::{
        MAX_FORMATTER_STDERR_BYTES, run_stdin_formatter_with_limits,
        run_stdin_formatter_with_timeout,
    };

    #[cfg(unix)]
    fn write_executable(path: &std::path::Path, body: &str) {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;

        let temporary = path.with_extension("tmp");
        let mut file = std::fs::File::create(&temporary).unwrap();
        file.write_all(body.as_bytes()).unwrap();
        file.sync_all().unwrap();
        drop(file);
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&temporary, path).unwrap();
    }

    #[cfg(target_os = "linux")]
    fn unix_pid_is_gone(pid: u32) -> bool {
        // SAFETY: signal 0 only checks process existence without delivering a signal.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn unix_pid_is_gone(pid: u32) -> bool {
        !std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    #[cfg(target_os = "linux")]
    fn force_kill_pid(pid: u32) {
        // SAFETY: cleanup for a test-owned process if an assertion is about to fail.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn force_kill_pid(pid: u32) {
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status();
    }

    #[test]
    fn formatter_spawn_applies_windows_no_window_and_linux_pdeathsig() {
        let source = include_str!("formatter.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("formatter.rs test module boundary");
        assert!(production.contains("sanitize_inherited_appimage_environment"));
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert!(production.contains("command.group()"));
        assert!(production.contains(
            "group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW)"
        ));
        assert!(production.contains("group.kill_on_drop(true)"));
        assert!(!production.contains("cmd.spawn()"));
    }

    #[cfg(unix)]
    #[test]
    fn formatter_timeout_kills_wrapper_and_grandchild_holding_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let pids_file = dir.path().join("pids");
        let wrapper = dir.path().join("hanging-formatter.sh");
        write_executable(
            &wrapper,
            "#!/bin/sh\nsleep 60 &\ngrandchild=$!\nprintf '%s %s\\n' \"$$\" \"$grandchild\" > \"$1.tmp\"\nmv \"$1.tmp\" \"$1\"\nwait \"$grandchild\"\n",
        );

        let started = std::time::Instant::now();
        let result = run_stdin_formatter_with_timeout(
            wrapper.to_str().unwrap(),
            &[pids_file.to_string_lossy().into_owned()],
            "fn main() {}\n",
            std::time::Duration::from_millis(250),
        );
        let elapsed = started.elapsed();

        let error = result.expect_err("hanging formatter wrapper must time out");
        assert!(
            error.contains("timed out"),
            "unexpected timeout error: {error}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "formatter timeout hung waiting for grandchild pipes: {elapsed:?}"
        );

        let pids_raw = std::fs::read_to_string(&pids_file).expect("wrapper should record PIDs");
        let mut parts = pids_raw.split_whitespace();
        let wrapper_pid: u32 = parts.next().unwrap().parse().unwrap();
        let grandchild_pid: u32 = parts.next().unwrap().parse().unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut both_gone = false;
        while std::time::Instant::now() < deadline {
            if unix_pid_is_gone(wrapper_pid) && unix_pid_is_gone(grandchild_pid) {
                both_gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !both_gone {
            force_kill_pid(grandchild_pid);
            force_kill_pid(wrapper_pid);
        }
        assert!(
            both_gone,
            "wrapper ({wrapper_pid}) or grandchild ({grandchild_pid}) survived process-group kill"
        );
    }

    #[cfg(unix)]
    #[test]
    fn formatter_caps_stdout_overflow_and_drains_truncated_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let flood = dir.path().join("stdout-flood.sh");
        write_executable(
            &flood,
            "#!/bin/sh\ns=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\ns=\"$s$s$s$s$s$s$s$s$s$s$s$s$s$s$s$s\"\nprintf '%s' \"$s\"\nsleep 60 &\nwait\n",
        );

        let started = std::time::Instant::now();
        let overflow_err = run_stdin_formatter_with_limits(
            flood.to_str().unwrap(),
            &[],
            "",
            std::time::Duration::from_secs(5),
            256,
        )
        .expect_err("oversized stdout must fail");
        assert!(
            overflow_err.contains("exceeded 256 bytes"),
            "unexpected overflow error: {overflow_err}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "stdout overflow should kill process group promptly"
        );

        let noisy_fail = dir.path().join("noisy-stderr-fail.sh");
        write_executable(
            &noisy_fail,
            "#!/bin/sh\ns=\"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\"\ns=\"$s$s$s$s$s$s$s$s$s$s$s$s$s$s$s$s\"\ni=0\nwhile [ \"$i\" -lt 70 ]; do printf '%s' \"$s\" >&2; i=$((i + 1)); done\nexit 1\n",
        );
        let stderr_err = run_stdin_formatter_with_timeout(
            noisy_fail.to_str().unwrap(),
            &[],
            "",
            std::time::Duration::from_secs(5),
        )
        .expect_err("failing formatter must return error");
        assert!(
            stderr_err.len() <= MAX_FORMATTER_STDERR_BYTES + 256,
            "stderr error should stay bounded, got {} bytes",
            stderr_err.len()
        );

        let noisy_ok = dir.path().join("noisy-stderr-ok.sh");
        write_executable(
            &noisy_ok,
            "#!/bin/sh\ns=\"wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww\"\ns=\"$s$s$s$s$s$s$s$s$s$s$s$s$s$s$s$s\"\ni=0\nwhile [ \"$i\" -lt 70 ]; do printf '%s' \"$s\" >&2; i=$((i + 1)); done\nprintf 'formatted\\n'\n",
        );
        let formatted = run_stdin_formatter_with_timeout(
            noisy_ok.to_str().unwrap(),
            &[],
            "",
            std::time::Duration::from_secs(5),
        )
        .expect("draining truncated stderr must not block or fail a succeeding formatter");
        assert_eq!(formatted, "formatted\n");
    }
}
