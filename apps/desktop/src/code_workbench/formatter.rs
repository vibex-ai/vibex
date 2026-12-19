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

fn run_stdin_formatter(program: &str, args: &[String], input: &str) -> Result<String, String> {
    use std::io::Read as _;

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
    vibex_core::process_environment::apply_windows_no_window(&mut cmd);
    let mut child =
        vibex_core::process_environment::spawn_std_command_with_parent_death_signal(cmd)
            .map_err(|error| format!("Formatter `{program}` unavailable: {error}"))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (status, stdout_bytes, stderr_bytes) = std::thread::scope(|scope| {
        let writer = stdin.map(|mut stdin| {
            scope.spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            })
        });
        let stdout_reader = stdout.map(|mut stdout| {
            scope.spawn(move || {
                let mut bytes = Vec::new();
                let _ = stdout.read_to_end(&mut bytes);
                bytes
            })
        });
        let stderr_reader = stderr.map(|mut stderr| {
            scope.spawn(move || {
                let mut bytes = Vec::new();
                let _ = stderr.read_to_end(&mut bytes);
                bytes
            })
        });

        let started = std::time::Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    if started.elapsed() >= FORMATTER_TIMEOUT {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(format!(
                            "Formatter `{program}` timed out after {}s",
                            FORMATTER_TIMEOUT.as_secs()
                        ));
                    }
                    std::thread::sleep(FORMATTER_POLL_INTERVAL);
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!("Formatter `{program}` failed: {error}"));
                }
            }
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
        status.map(|exit_status| (exit_status, stdout_bytes, stderr_bytes))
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
    #[test]
    fn formatter_spawn_applies_windows_no_window_and_linux_pdeathsig() {
        let source = include_str!("formatter.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("formatter.rs test module boundary");
        assert!(production.contains("sanitize_inherited_appimage_environment"));
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("spawn_std_command_with_parent_death_signal"));
        assert!(!production.contains("cmd.spawn()"));
    }
}
