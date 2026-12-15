//! Secret redaction for Bot memory writes and host-generated summaries.
//!
//! Ensures credentials, API keys, bearer tokens, and private keys are never
//! persisted into `MEMORY.md`, topic files, or `memory-journal.jsonl`.

use std::sync::OnceLock;

use regex::Regex;

/// Result of running secret redaction over a text snippet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionResult {
    pub sanitized: String,
    pub redaction_count: usize,
}

fn secret_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            // PEM private key blocks
            Regex::new(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
            )
            .expect("pem regex"),
            // Provider & VCS API tokens (OpenAI/Anthropic/GitHub/Slack/AWS/Google/Stripe/npm)
            Regex::new(
                r"\b(?:sk-(?:proj-|ant-api\d+-)?[A-Za-z0-9_\-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9\-]{16,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z\-_]{30,}|glpat-[A-Za-z0-9_\-]{16,}|npm_[A-Za-z0-9]{20,})\b",
            )
            .expect("token prefix regex"),
            // Authorization Bearer tokens
            Regex::new(r"(?i)(Bearer\s+)([A-Za-z0-9._\-~+/=]{20,})")
                .expect("bearer regex"),
            // Generic key/secret/password assignments with high-entropy-looking values
            Regex::new(
                r#"(?i)\b((?:api[_-]?key|secret|token|password|passwd|access[_-]?key|private[_-]?key)\s*[:=]\s*["']?)([A-Za-z0-9._\-+/=]{16,})(["']?)"#,
            )
            .expect("kv secret regex"),
        ]
    })
}

/// Stable identifiers of the shared secret rules, in pattern order.
pub const SECRET_RULE_IDS: [&str; 4] = [
    "content.pem_private_key",
    "content.provider_token",
    "content.bearer_token",
    "content.secret_assignment",
];

/// Where a secret rule matched. Deliberately carries no matched text so a
/// finding can be logged, serialized, or shown without leaking the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretRuleMatch {
    pub rule_id: &'static str,
    /// 1-based line of the match start.
    pub line: u32,
}

/// Reports every rule/line where [`redact_secrets`] would redact something,
/// without returning the values. Results are ordered by line, then rule.
pub fn find_secret_matches(input: &str) -> Vec<SecretRuleMatch> {
    let patterns = secret_patterns();
    let newline_offsets: Vec<usize> = input
        .bytes()
        .enumerate()
        .filter_map(|(offset, byte)| (byte == b'\n').then_some(offset))
        .collect();
    let line_of = |offset: usize| -> u32 {
        let newlines = newline_offsets.partition_point(|newline| *newline < offset);
        u32::try_from(newlines + 1).unwrap_or(u32::MAX)
    };
    let mut matches = Vec::new();
    for (index, regex) in patterns.iter().enumerate() {
        for caps in regex.captures_iter(input) {
            if index == 3
                && caps
                    .get(2)
                    .is_some_and(|value| value.as_str().starts_with("[REDACTED"))
            {
                continue;
            }
            let Some(whole) = caps.get(0) else {
                continue;
            };
            matches.push(SecretRuleMatch {
                rule_id: SECRET_RULE_IDS[index],
                line: line_of(whole.start()),
            });
        }
    }
    matches.sort_by_key(|found| (found.line, found.rule_id));
    matches.dedup();
    matches
}

/// Replaces recognized secret patterns with `[REDACTED <N> chars]`.
pub fn redact_secrets(input: &str) -> RedactionResult {
    let patterns = secret_patterns();
    let mut current = input.to_string();
    let mut count = 0usize;

    // Pattern 0 & 1: full-match replacements
    for regex in &patterns[..2] {
        let replaced = regex.replace_all(&current, |caps: &regex::Captures<'_>| {
            count += 1;
            let len = caps.get(0).map(|m| m.as_str().len()).unwrap_or(0);
            format!("[REDACTED {len} chars]")
        });
        current = replaced.into_owned();
    }

    // Pattern 2: Bearer <token>
    {
        let replaced = patterns[2].replace_all(&current, |caps: &regex::Captures<'_>| {
            count += 1;
            let prefix = caps.get(1).map(|m| m.as_str()).unwrap_or("Bearer ");
            let len = caps.get(2).map(|m| m.as_str().len()).unwrap_or(0);
            format!("{prefix}[REDACTED {len} chars]")
        });
        current = replaced.into_owned();
    }

    // Pattern 3: key=secret
    {
        let replaced = patterns[3].replace_all(&current, |caps: &regex::Captures<'_>| {
            let val = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            if val.starts_with("[REDACTED") {
                return caps.get(0).map(|m| m.as_str()).unwrap_or("").to_string();
            }
            count += 1;
            let prefix = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let suffix = caps.get(3).map(|m| m.as_str()).unwrap_or("");
            format!("{prefix}[REDACTED {} chars]{suffix}", val.len())
        });
        current = replaced.into_owned();
    }

    RedactionResult {
        sanitized: current,
        redaction_count: count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_bearer_and_pem() {
        let input = "Use sk-proj-abcdefghijklmnopqrstuvwx and ghp_1234567890abcdefghij123456 with Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.payload";
        let result = redact_secrets(input);
        assert!(result.redaction_count >= 3);
        assert!(!result.sanitized.contains("sk-proj-"));
        assert!(!result.sanitized.contains("ghp_12345"));
        assert!(!result.sanitized.contains("eyJhbGci"));
        assert!(result.sanitized.contains("[REDACTED "));
    }

    #[test]
    fn finds_rule_and_line_without_values() {
        let input = "first line\nOPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwx\n\nAuthorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.payload\n-----BEGIN RSA PRIVATE KEY-----\nMIIEabc\n-----END RSA PRIVATE KEY-----\n";
        let found = find_secret_matches(input);
        assert!(found.contains(&SecretRuleMatch {
            rule_id: "content.provider_token",
            line: 2
        }));
        assert!(found.contains(&SecretRuleMatch {
            rule_id: "content.bearer_token",
            line: 4
        }));
        assert!(found.contains(&SecretRuleMatch {
            rule_id: "content.pem_private_key",
            line: 5
        }));
        assert!(!format!("{found:?}").contains("sk-proj"));
        assert!(find_secret_matches("cargo test -p vibex-bot").is_empty());
    }

    #[test]
    fn leaves_normal_engineering_notes_intact() {
        let input =
            "Run `cargo test -p vibex-bot` before opening a PR on `crates/bot/src/memory.rs`.";
        let result = redact_secrets(input);
        assert_eq!(result.redaction_count, 0);
        assert_eq!(result.sanitized, input);
    }
}
