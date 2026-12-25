//! Secret redaction, CI failure classification, and idempotent operation markers.

use std::sync::OnceLock;

use regex::Regex;
use sha2::{Digest, Sha256};

/// Maximum UTF-8 byte budget for redacted CI log tails sent to UIs or Agents.
pub const DEFAULT_LOG_TAIL_MAX_BYTES: usize = 32 * 1024;

/// Hidden HTML comment prefix used for crash-recovery reconciliation of Forge writes.
pub const OP_MARKER_PREFIX: &str = "<!-- vibex-op:";
pub const OP_MARKER_SUFFIX: &str = " -->";

/// Builds a short, deterministic HTML comment marker from an idempotency key.
pub fn build_op_marker(idempotency_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(idempotency_key.as_bytes());
    let digest = hasher.finalize();
    let short_hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{OP_MARKER_PREFIX}{short_hex}{OP_MARKER_SUFFIX}")
}

/// Appends the idempotency operation marker to a Markdown body unless already present.
pub fn append_op_marker(body: &str, op_marker: &str) -> String {
    if body.contains(op_marker) {
        return body.to_string();
    }
    let trimmed = body.trim_end();
    if trimmed.is_empty() {
        op_marker.to_string()
    } else {
        format!("{trimmed}\n\n{op_marker}")
    }
}

/// Extracts the `<!-- vibex-op:<hash> -->` marker from a PR/Issue/comment body if present.
pub fn extract_op_marker(body: &str) -> Option<String> {
    let start = body.find(OP_MARKER_PREFIX)?;
    let rest = &body[start..];
    let end = rest.find(OP_MARKER_SUFFIX)?;
    Some(rest[..end + OP_MARKER_SUFFIX.len()].to_string())
}

/// Injects `Closes #<issue>` into a PR body if no closing keyword already references that issue.
pub fn ensure_closes_issue(body: &str, issue_number: u64) -> String {
    let re = Regex::new(&format!(
        r"(?i)\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s+#{issue_number}\b"
    ))
    .expect("valid closes regex");
    if re.is_match(body) {
        return body.to_string();
    }
    let trimmed = body.trim_end();
    if trimmed.is_empty() {
        format!("Closes #{issue_number}")
    } else {
        format!("{trimmed}\n\nCloses #{issue_number}")
    }
}

/// Result of secret redaction over arbitrary log or error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionResult {
    pub text: String,
    pub redacted_count: u32,
    pub truncated: bool,
}

fn secret_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            (
                Regex::new(r"(?i)(x-access-token:)([^\s@'\x22]+)").unwrap(),
                "${1}[REDACTED_GH_TOKEN]",
            ),
            (
                Regex::new(r"gh[pousr]_[A-Za-z0-9_]{20,}").unwrap(),
                "[REDACTED_GH_TOKEN]",
            ),
            (
                Regex::new(r"github_pat_[A-Za-z0-9_]{20,}").unwrap(),
                "[REDACTED_GH_PAT]",
            ),
            (
                Regex::new(r"glpat-[A-Za-z0-9_\-]{16,}").unwrap(),
                "[REDACTED_GL_PAT]",
            ),
            (
                Regex::new(r"AKIA[0-9A-Z]{16}").unwrap(),
                "[REDACTED_AWS_KEY]",
            ),
            (
                Regex::new(r"(?i)(Bearer\s+)[A-Za-z0-9\-._~+/]+=*").unwrap(),
                "${1}[REDACTED_BEARER]",
            ),
            (
                Regex::new(
                    r"(?i)((?:token|secret|password|passwd|api[_-]?key|access[_-]?key)\s*[=:]\s*)([^\s,;'\x22]{8,})",
                )
                .unwrap(),
                "${1}[REDACTED_SECRET]",
            ),
            (
                Regex::new(r"-----BEGIN [A-Z0-9 ]+ PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]+ PRIVATE KEY-----")
                    .unwrap(),
                "[REDACTED_PRIVATE_KEY]",
            ),
        ]
    })
}

/// Strips common tokens, bearer headers, private keys, and `KEY=value` secrets,
/// and keeps the last `max_bytes` UTF-8 bytes so failing log tails stay bounded.
pub fn redact_and_tail_log(raw: &str, max_bytes: usize) -> RedactionResult {
    let mut current = raw.to_string();
    let mut count = 0u32;

    for (regex, replacement) in secret_patterns() {
        let matches = regex.find_iter(&current).count() as u32;
        if matches > 0 {
            count = count.saturating_add(matches);
            current = regex.replace_all(&current, *replacement).into_owned();
        }
    }

    if current.len() <= max_bytes {
        return RedactionResult {
            text: current,
            redacted_count: count,
            truncated: false,
        };
    }

    // Keep the trailing `max_bytes` on a clean UTF-8 char boundary.
    let mut start = current.len().saturating_sub(max_bytes);
    while start < current.len() && !current.is_char_boundary(start) {
        start += 1;
    }
    // Prefer starting on the next newline if it's within 256 bytes for readable output.
    if let Some(nl_offset) = current[start..].find('\n')
        && nl_offset < 256
    {
        start += nl_offset + 1;
    }
    RedactionResult {
        text: current[start..].to_string(),
        redacted_count: count,
        truncated: true,
    }
}

/// Redacts secrets from an arbitrary CLI stderr/diagnostic line without tail truncation.
pub fn redact_text(raw: &str) -> String {
    redact_and_tail_log(raw, usize::MAX).text
}

/// Heuristic classifier producing concise failure categories from CI log tails.
pub fn classify_ci_failure(log_tail: &str) -> Vec<String> {
    let lower = log_tail.to_ascii_lowercase();
    let mut categories = Vec::new();

    let rules: &[(&str, &[&str])] = &[
        (
            "compile_error",
            &[
                "error[e",
                "could not compile",
                "syntaxerror",
                "type error",
                "tsc failed",
                "cannot find symbol",
            ],
        ),
        (
            "test_failure",
            &[
                "test result: failed",
                "assertion `left == right` failed",
                "assertionerror",
                "fail ",
                "failures:",
                "panic at",
            ],
        ),
        (
            "lint_or_format",
            &[
                "clippy::",
                "cargo fmt",
                "eslint",
                "prettier",
                "diff in ",
                "rustfmt",
            ],
        ),
        (
            "dependency_or_network",
            &[
                "failed to fetch",
                "connection reset",
                "econnreset",
                "econnrefused",
                "etimedout",
                "socket hang up",
                "tls handshake",
                "unexpected eof",
                "http 500",
                "http 502",
                "http 503",
                "http 504",
                "500 internal server error",
                "502 bad gateway",
                "503 service unavailable",
                "504 gateway timeout",
                "rate limit",
                "could not resolve host",
                "failed to download from",
                "npm err! network",
                "error downloading",
                "runner lost communication",
                "runner has received a shutdown signal",
                "the operation was canceled",
            ],
        ),
        (
            "timeout",
            &[
                "timed out",
                "exceeded the maximum execution time",
                "timeout waiting",
                "deadline has elapsed",
                "context deadline exceeded",
            ],
        ),
        (
            "permission_or_auth",
            &[
                "permission denied",
                "403 forbidden",
                "401 unauthorized",
                "resource not accessible by integration",
                "spending limit",
                "account payments have failed",
                "invalid credentials",
            ],
        ),
    ];

    for (category, needles) in rules {
        if needles.iter().any(|needle| lower.contains(needle)) {
            categories.push((*category).to_string());
        }
    }

    if categories.is_empty() {
        categories.push("unknown_failure".to_string());
    }
    categories
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_marker_roundtrip() {
        let marker = build_op_marker("merge:github.com/a/b#1:abc");
        assert!(marker.starts_with(OP_MARKER_PREFIX));
        assert!(marker.ends_with(OP_MARKER_SUFFIX));
        let body = append_op_marker("LGTM", &marker);
        assert_eq!(extract_op_marker(&body).as_deref(), Some(marker.as_str()));
        assert_eq!(append_op_marker(&body, &marker), body);
    }

    #[test]
    fn closes_issue_is_idempotent() {
        assert_eq!(ensure_closes_issue("Summary", 42), "Summary\n\nCloses #42");
        assert_eq!(
            ensure_closes_issue("Fixes #42 already", 42),
            "Fixes #42 already"
        );
        assert_eq!(ensure_closes_issue("", 9), "Closes #9");
    }

    #[test]
    fn redacts_tokens_and_truncates_tail() {
        let raw = "token=supersecretvalue12345\nAuthorization: Bearer abcdef1234567890\nghp_1234567890abcdefghij123456\nhttps://x-access-token:ghs_secret_url_tok@github.com/vibex-ai/vibex.git\nerror[E0425]: cannot find value";
        let res = redact_and_tail_log(raw, 4096);
        assert!(!res.truncated);
        assert!(res.redacted_count >= 4);
        assert!(!res.text.contains("supersecretvalue12345"));
        assert!(!res.text.contains("ghp_1234567890abcdefghij123456"));
        assert!(!res.text.contains("ghs_secret_url_tok"));
        assert!(!res.text.contains("abcdef1234567890"));
        assert_eq!(classify_ci_failure(&res.text), vec!["compile_error"]);
    }

    #[test]
    fn classifies_transient_flakes_and_permissions() {
        assert_eq!(
            classify_ci_failure("Error: The runner lost communication with the server."),
            vec!["dependency_or_network"]
        );
        assert_eq!(
            classify_ci_failure(
                "error: failed to download from `https://crates.io/api/v1/crates`: 504 Gateway Timeout"
            ),
            vec!["dependency_or_network"]
        );
        assert_eq!(
            classify_ci_failure("Error: Resource not accessible by integration"),
            vec!["permission_or_auth"]
        );
    }
}
