//! Structured diagnostics for unexpected ACP subprocess exits.
//!
//! Strips ANSI control sequences, filters Node/npm runtime boilerplate, redacts
//! accidental secret tokens, extracts up to two diagnostic lines, and classifies
//! common host-environment failures (`ENOSPC`, `ENOENT`, `EACCES`, unsupported
//! Node runtime) into actionable recovery hints.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessExitFailureKind {
    DiskFull,
    BinaryNotFound,
    PermissionDenied,
    NodeVersionTooOld,
    Generic,
}

impl ProcessExitFailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DiskFull => "disk_full",
            Self::BinaryNotFound => "binary_not_found",
            Self::PermissionDenied => "permission_denied",
            Self::NodeVersionTooOld => "node_version_too_old",
            Self::Generic => "generic",
        }
    }

    pub const fn recovery_hint(self) -> Option<&'static str> {
        match self {
            Self::DiskFull => {
                Some("Free disk space on the host volume and retry starting the Agent.")
            }
            Self::BinaryNotFound => Some(
                "Verify the Agent CLI or adapter is installed, or switch to a Vibex-managed copy in Config Center.",
            ),
            Self::PermissionDenied => Some(
                "Check executable permissions on the Agent CLI binary or switch to a Vibex-managed copy.",
            ),
            Self::NodeVersionTooOld => Some(
                "Upgrade Node.js to a supported LTS version or switch to a Vibex-managed Agent installation.",
            ),
            Self::Generic => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitDiagnosticSummary {
    pub kind: ProcessExitFailureKind,
    pub excerpt: String,
    pub recovery_hint: Option<&'static str>,
}

/// Strips ANSI CSI/OSC escape sequences and control characters from captured
/// subprocess output.
pub fn strip_ansi_escapes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI sequence: ESC [ ... <0x40..=0x7E>
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC sequence: ESC ] ... (BEL | ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }
        // Copy valid UTF-8 char starting at `i`
        if let Some(ch) = input[i..].chars().next() {
            if ch == '\n' || ch == '\t' || !ch.is_control() {
                out.push(ch);
            }
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Summarizes raw stderr from an unexpectedly exited ACP subprocess into a
/// concise, redacted diagnostic excerpt and failure classification.
pub fn summarize_process_exit_stderr(raw_stderr: &str) -> ExitDiagnosticSummary {
    let cleaned = strip_ansi_escapes(raw_stderr);
    let lower_full = cleaned.to_ascii_lowercase();
    let kind = classify_exit_failure(&lower_full);

    let meaningful_lines = cleaned
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_boilerplate_line(line))
        .collect::<Vec<_>>();

    let mut chosen: Vec<&str> = Vec::new();
    for line in &meaningful_lines {
        if looks_like_error_headline(line) {
            chosen.push(*line);
            if chosen.len() == 2 {
                break;
            }
        }
    }
    if chosen.is_empty() {
        let start = meaningful_lines.len().saturating_sub(2);
        chosen.extend_from_slice(&meaningful_lines[start..]);
    }

    let redacted = chosen
        .into_iter()
        .map(redact_inline_secrets)
        .collect::<Vec<_>>()
        .join(" | ");
    let excerpt = truncate_chars(&redacted, 280);

    ExitDiagnosticSummary {
        kind,
        excerpt,
        recovery_hint: kind.recovery_hint(),
    }
}

fn classify_exit_failure(lower: &str) -> ProcessExitFailureKind {
    if lower.contains("enospc")
        || lower.contains("edquot")
        || lower.contains("no space left on device")
        || lower.contains("disk quota exceeded")
    {
        return ProcessExitFailureKind::DiskFull;
    }
    if lower.contains("eacces")
        || lower.contains("eperm")
        || lower.contains("permission denied")
        || lower.contains("access is denied")
    {
        return ProcessExitFailureKind::PermissionDenied;
    }
    if lower.contains("enoent")
        || lower.contains("command not found")
        || lower.contains("is not recognized as an internal or external command")
        || lower.contains("no such file or directory")
        || lower.contains("cannot find the path specified")
    {
        return ProcessExitFailureKind::BinaryNotFound;
    }
    if lower.contains("unsupported engine")
        || lower.contains("requires node")
        || lower.contains("err_require_esm")
        || (lower.contains("node.js") && lower.contains("syntaxerror"))
    {
        return ProcessExitFailureKind::NodeVersionTooOld;
    }
    ProcessExitFailureKind::Generic
}

fn is_boilerplate_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("npm notice")
        || lower.starts_with("npm warn")
        || lower.starts_with("debugger listening")
        || lower.starts_with("for help, see: https://nodejs.org")
        || lower.starts_with("(node:")
        || lower.starts_with("node.js v")
        || line.starts_with("at ")
        || line.starts_with("at Object.")
        || line.starts_with("^")
}

fn looks_like_error_headline(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("error")
        || lower.contains("fatal")
        || lower.contains("failed")
        || lower.contains("enospc")
        || lower.contains("edquot")
        || lower.contains("eacces")
        || lower.contains("eperm")
        || lower.contains("enoent")
        || lower.contains("permission denied")
        || lower.contains("not found")
        || lower.contains("cannot ")
        || lower.contains("unable to ")
}

fn redact_inline_secrets(line: &str) -> String {
    let mut words = Vec::new();
    let mut redact_next = false;
    for token in line.split_whitespace() {
        if redact_next {
            words.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "bearer" {
            words.push(token.to_string());
            redact_next = true;
            continue;
        }
        if let Some((key, _val)) = token.split_once('=') {
            let key_lower = key.to_ascii_lowercase();
            if key_lower.contains("token")
                || key_lower.contains("api_key")
                || key_lower.contains("apikey")
                || key_lower.contains("secret")
                || key_lower.contains("password")
            {
                words.push(format!("{key}=[REDACTED]"));
                continue;
            }
        }
        if token.starts_with("sk-") && token.len() > 12 {
            words.push("[REDACTED]".to_string());
            continue;
        }
        words.push(token.to_string());
    }
    words.join(" ")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let prefix: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{prefix}...")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_skips_npm_boilerplate() {
        let raw = "\x1b[33mnpm warn\x1b[0m deprecated pkg\n\
                   (node:1234) ExperimentalWarning: foo\n\
                   \x1b[31mError: ENOSPC: no space left on device, write\x1b[0m\n\
                       at writeSync (node:fs:123:4)\n\
                   Node.js v22.14.0\n";
        let summary = summarize_process_exit_stderr(raw);
        assert_eq!(summary.kind, ProcessExitFailureKind::DiskFull);
        assert_eq!(
            summary.excerpt,
            "Error: ENOSPC: no space left on device, write"
        );
        assert!(summary.recovery_hint.is_some());
    }

    #[test]
    fn redacts_inline_api_keys_and_bearer_tokens() {
        let raw = "Error: failed auth Bearer eyJhbGciOiJIUzI1NiJ9 with api_key=secret123 and sk-ant-api03-1234567890abcdef";
        let summary = summarize_process_exit_stderr(raw);
        assert!(!summary.excerpt.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!summary.excerpt.contains("secret123"));
        assert!(!summary.excerpt.contains("sk-ant-api03"));
        assert!(summary.excerpt.contains("Bearer [REDACTED]"));
        assert!(summary.excerpt.contains("api_key=[REDACTED]"));
    }

    #[test]
    fn classifies_missing_binary_and_permission_errors() {
        let missing = summarize_process_exit_stderr("spawn claude ENOENT");
        assert_eq!(missing.kind, ProcessExitFailureKind::BinaryNotFound);
        assert!(missing.recovery_hint.is_some());

        let perm = summarize_process_exit_stderr("/usr/local/bin/gemini: Permission denied");
        assert_eq!(perm.kind, ProcessExitFailureKind::PermissionDenied);
        assert!(perm.recovery_hint.is_some());
    }
}
