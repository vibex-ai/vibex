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
    if lang == "json" || relative_path.to_ascii_lowercase().ends_with(".json") {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(content)
            && let Ok(mut formatted) = serde_json::to_string_pretty(&value)
        {
            formatted.push('\n');
            return Ok(formatted);
        }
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

fn run_stdin_formatter(program: &str, args: &[String], input: &str) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("Formatter `{program}` unavailable: {error}"))?;
    let stdin = child.stdin.take();
    let output = std::thread::scope(|scope| {
        let writer = stdin.map(|mut stdin| {
            scope.spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            })
        });
        let output = child.wait_with_output();
        if let Some(handle) = writer {
            let _ = handle.join();
        }
        output
    })
    .map_err(|error| format!("Formatter `{program}` failed: {error}"))?;
    if output.status.success() {
        String::from_utf8(output.stdout)
            .map_err(|error| format!("Formatter `{program}` returned non-UTF-8 output: {error}"))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("Formatter `{program}` exited with {}", output.status)
        } else {
            format!("`{program}`: {stderr}")
        })
    }
}
