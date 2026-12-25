//! Phase 4: Declarative `.vibex/steward.yml` repository policy loader and
//! security-bounded overlay merger.
//!
//! Allows repositories to version-control their preferred automation rules in
//! `.vibex/steward.yml` (or `.vibex/steward.yaml`) while enforcing hard
//! local-runtime safety guardrails:
//! - In-repo YAML can NEVER enable `allow_fork_code_execution`.
//! - In-repo YAML can NEVER set `pr_address_external_feedback` to `auto`
//!   (prompt-injection boundary; clamped to `draft_or_ask`).
//! - In-repo YAML can NEVER escalate `pr_merge_when_green` to `auto`
//!   (human-in-the-loop merge gate; clamped to `draft_or_ask`).
//! - Unknown keys or malformed entries produce non-fatal warnings without
//!   disrupting watcher/webhook execution.

use std::path::{Path, PathBuf};

use vibex_core::{AutomationRuleMode, RepoAutomationPolicy, ReviewStrictness};

/// Candidate filenames searched inside a repository's local checkout.
pub const STEWARD_POLICY_CANDIDATES: &[&str] = &[".vibex/steward.yml", ".vibex/steward.yaml"];
const MAX_STEWARD_POLICY_FILE_BYTES: usize = 256 * 1024;

/// Result of loading and applying a `.vibex/steward.yml` policy overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardPolicyOverlayResult {
    pub policy: RepoAutomationPolicy,
    pub source_path: Option<PathBuf>,
    pub applied_keys: Vec<String>,
    pub warnings: Vec<String>,
}

/// Checks `<workspace_root>/.vibex/steward.yml` (then `.yaml`) and merges any
/// valid, safety-compliant overrides onto `base`.
///
/// If neither file exists, returns `base` untouched with `source_path: None`.
pub fn load_workspace_steward_policy_overlay(
    workspace_root: &Path,
    base: &RepoAutomationPolicy,
) -> StewardPolicyOverlayResult {
    for rel in STEWARD_POLICY_CANDIDATES {
        let candidate = workspace_root.join(rel);
        match crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
            &candidate,
            MAX_STEWARD_POLICY_FILE_BYTES,
        ) {
            Ok(content) => {
                let mut res = apply_steward_yaml_overlay(&content, base);
                res.source_path = Some(candidate);
                return res;
            }
            Err(crate::bounded_fs::BoundedReadError::NotFound(_)) => continue,
            Err(err) => {
                return StewardPolicyOverlayResult {
                    policy: base.clone(),
                    source_path: Some(candidate),
                    applied_keys: Vec::new(),
                    warnings: vec![format!("failed to read steward policy file: {err}")],
                };
            }
        }
    }

    StewardPolicyOverlayResult {
        policy: base.clone(),
        source_path: None,
        applied_keys: Vec::new(),
        warnings: Vec::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveSection {
    Root,
    Rules,
    TrustedBots,
    TrustedCollaborators,
    Unknown,
}

/// Parses a declarative `.vibex/steward.yml` document and applies safe
/// overrides onto `base`.
pub fn apply_steward_yaml_overlay(
    yaml: &str,
    base: &RepoAutomationPolicy,
) -> StewardPolicyOverlayResult {
    let mut policy = base.clone();
    let mut applied_keys = Vec::new();
    let mut warnings = Vec::new();
    let mut section = ActiveSection::Root;

    for (line_idx, raw_line) in yaml.lines().enumerate() {
        let line_no = line_idx + 1;
        let line = strip_yaml_comment(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            continue;
        }
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();

        // List item under an active list section.
        if let Some(rest) = trimmed.strip_prefix('-')
            && (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t'))
        {
            let value = unquote_yaml_scalar(rest.trim());
            if value.is_empty() {
                continue;
            }
            match section {
                ActiveSection::TrustedBots => {
                    if !policy
                        .trusted_bot_logins
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&value))
                    {
                        policy.trusted_bot_logins.push(value);
                    }
                    push_unique(&mut applied_keys, "trusted_bots");
                }
                ActiveSection::TrustedCollaborators => {
                    if !policy
                        .trusted_collaborator_logins
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&value))
                    {
                        policy.trusted_collaborator_logins.push(value);
                    }
                    push_unique(&mut applied_keys, "trusted_collaborators");
                }
                _ => {
                    warnings.push(format!(
                        "line {line_no}: unexpected list item outside trusted_bots/trusted_collaborators"
                    ));
                }
            }
            continue;
        }

        // Top-level reset when indentation returns to column 0.
        if indent == 0 {
            section = ActiveSection::Root;
        }

        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            warnings.push(format!(
                "line {line_no}: ignored malformed entry '{trimmed}'"
            ));
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase().replace('-', "_");
        let val = raw_val.trim();

        // Section headers (empty value after `:`)
        if val.is_empty() {
            section = match key.as_str() {
                "rules" | "policy" => ActiveSection::Rules,
                "trusted_bots" | "trusted_bot_logins" => ActiveSection::TrustedBots,
                "trusted_collaborators" | "trusted_collaborator_logins" => {
                    ActiveSection::TrustedCollaborators
                }
                _ => {
                    warnings.push(format!("line {line_no}: ignored unknown section '{key}'"));
                    ActiveSection::Unknown
                }
            };
            continue;
        }

        if section == ActiveSection::Unknown {
            continue;
        }

        // Inline list syntax: trusted_bots: [coderabbitai[bot], greptile-apps[bot]]
        if matches!(
            key.as_str(),
            "trusted_bots"
                | "trusted_bot_logins"
                | "trusted_collaborators"
                | "trusted_collaborator_logins"
        ) && val.starts_with('[')
            && val.ends_with(']')
        {
            let inner = &val[1..val.len() - 1];
            let is_bots = matches!(key.as_str(), "trusted_bots" | "trusted_bot_logins");
            let target = if is_bots {
                &mut policy.trusted_bot_logins
            } else {
                &mut policy.trusted_collaborator_logins
            };
            for item in inner.split(',') {
                let cleaned = unquote_yaml_scalar(item.trim());
                if !cleaned.is_empty()
                    && !target
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&cleaned))
                {
                    target.push(cleaned);
                }
            }
            push_unique(
                &mut applied_keys,
                if is_bots {
                    "trusted_bots"
                } else {
                    "trusted_collaborators"
                },
            );
            continue;
        }

        let scalar = unquote_yaml_scalar(val);
        apply_policy_kv(
            &mut policy,
            &key,
            &scalar,
            line_no,
            &mut applied_keys,
            &mut warnings,
        );
    }

    StewardPolicyOverlayResult {
        policy,
        source_path: None,
        applied_keys,
        warnings,
    }
}

fn apply_policy_kv(
    policy: &mut RepoAutomationPolicy,
    key: &str,
    scalar: &str,
    line_no: usize,
    applied_keys: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    match key {
        "preset" => match scalar.to_ascii_lowercase().as_str() {
            "conservative" => {
                apply_conservative_preset(policy);
                push_unique(applied_keys, "preset");
            }
            "balanced" | "standard" => {
                apply_balanced_preset(policy);
                push_unique(applied_keys, "preset");
            }
            "autonomous" => {
                apply_autonomous_preset(policy);
                push_unique(applied_keys, "preset");
            }
            _ => warnings.push(format!(
                "line {line_no}: unknown preset '{scalar}' (expected conservative | balanced | autonomous)"
            )),
        },
        "allow_fork_code_execution" => {
            warnings.push(format!(
                "line {line_no}: ignored 'allow_fork_code_execution' in repo YAML (local runtime owner setting only)"
            ));
        }
        "issue_triage_and_label" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.issue_triage_and_label = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "issue_auto_reply" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.issue_auto_reply = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "issue_implement_on_label" => {
            if scalar.is_empty()
                || scalar.eq_ignore_ascii_case("null")
                || scalar.eq_ignore_ascii_case("none")
                || scalar == "~"
            {
                policy.issue_implement_on_label = None;
            } else {
                policy.issue_implement_on_label = Some(scalar.to_string());
            }
            push_unique(applied_keys, key);
        }
        "issue_implement_mode" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.issue_implement_mode = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "pr_ai_review" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.pr_ai_review = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "pr_review_strictness" => match scalar.to_ascii_lowercase().as_str() {
            "standard" => {
                policy.pr_review_strictness = ReviewStrictness::Standard;
                push_unique(applied_keys, key);
            }
            "deep" | "deep_multi_expert" | "deepmultiexpert" => {
                policy.pr_review_strictness = ReviewStrictness::DeepMultiExpert;
                push_unique(applied_keys, key);
            }
            _ => warnings.push(format!(
                "line {line_no}: invalid pr_review_strictness '{scalar}' (expected standard | deep_multi_expert)"
            )),
        },
        "pr_address_owner_feedback" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.pr_address_owner_feedback = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "pr_address_trusted_bot_feedback" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.pr_address_trusted_bot_feedback = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "pr_address_external_feedback" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                if mode == AutomationRuleMode::Auto {
                    policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
                    warnings.push(format!(
                        "line {line_no}: clamped 'pr_address_external_feedback: auto' to 'draft_or_ask' (prompt-injection guardrail)"
                    ));
                } else {
                    policy.pr_address_external_feedback = mode;
                }
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "pr_resolve_conflicts" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.pr_resolve_conflicts = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "pr_merge_when_green" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                if mode == AutomationRuleMode::Auto {
                    policy.pr_merge_when_green = AutomationRuleMode::DraftOrAsk;
                    warnings.push(format!(
                        "line {line_no}: clamped 'pr_merge_when_green: auto' to 'draft_or_ask' (human merge approval guardrail)"
                    ));
                } else {
                    policy.pr_merge_when_green = mode;
                }
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "ci_triage_and_rerun_flake" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.ci_triage_and_rerun_flake = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "ci_auto_fix_pr" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.ci_auto_fix_pr = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "ci_watch_default_branch" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.ci_watch_default_branch = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "workflow_dispatch" => {
            if let Some(mode) = parse_rule_mode(scalar) {
                policy.workflow_dispatch = mode;
                push_unique(applied_keys, key);
            } else {
                warn_bad_mode(warnings, line_no, key, scalar);
            }
        }
        "emoji_progress_reactions" => match scalar.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => {
                policy.emoji_progress_reactions = true;
                push_unique(applied_keys, key);
            }
            "false" | "no" | "off" | "0" => {
                policy.emoji_progress_reactions = false;
                push_unique(applied_keys, key);
            }
            _ => warnings.push(format!(
                "line {line_no}: invalid boolean '{scalar}' for '{key}'"
            )),
        },
        "watch_scope" => {
            warnings.push(format!(
                "line {line_no}: 'watch_scope' is user-owned and ignored in repository .vibex/steward.yml"
            ));
        }
        "version" | "schema" => {}
        _ => {
            warnings.push(format!("line {line_no}: ignored unknown key '{key}'"));
        }
    }
}

fn parse_rule_mode(raw: &str) -> Option<AutomationRuleMode> {
    match raw.to_ascii_lowercase().as_str() {
        "off" | "disabled" | "none" | "false" => Some(AutomationRuleMode::Off),
        "ask" | "draft" | "draft_or_ask" | "draftorask" => Some(AutomationRuleMode::DraftOrAsk),
        "auto" | "enabled" => Some(AutomationRuleMode::Auto),
        _ => None,
    }
}

fn warn_bad_mode(warnings: &mut Vec<String>, line_no: usize, key: &str, scalar: &str) {
    warnings.push(format!(
        "line {line_no}: invalid rule mode '{scalar}' for '{key}' (expected off | draft_or_ask | auto)"
    ));
}

fn apply_conservative_preset(policy: &mut RepoAutomationPolicy) {
    policy.issue_triage_and_label = AutomationRuleMode::DraftOrAsk;
    policy.issue_auto_reply = AutomationRuleMode::DraftOrAsk;
    policy.issue_implement_mode = AutomationRuleMode::DraftOrAsk;
    policy.pr_ai_review = AutomationRuleMode::DraftOrAsk;
    policy.pr_address_owner_feedback = AutomationRuleMode::DraftOrAsk;
    policy.pr_address_trusted_bot_feedback = AutomationRuleMode::DraftOrAsk;
    policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
    policy.pr_resolve_conflicts = AutomationRuleMode::DraftOrAsk;
    policy.pr_merge_when_green = AutomationRuleMode::DraftOrAsk;
    policy.ci_triage_and_rerun_flake = AutomationRuleMode::DraftOrAsk;
    policy.ci_auto_fix_pr = AutomationRuleMode::DraftOrAsk;
}

fn apply_balanced_preset(policy: &mut RepoAutomationPolicy) {
    policy.issue_triage_and_label = AutomationRuleMode::Auto;
    policy.issue_auto_reply = AutomationRuleMode::Auto;
    policy.issue_implement_mode = AutomationRuleMode::DraftOrAsk;
    policy.pr_ai_review = AutomationRuleMode::DraftOrAsk;
    policy.pr_address_owner_feedback = AutomationRuleMode::Auto;
    policy.pr_address_trusted_bot_feedback = AutomationRuleMode::Auto;
    policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
    policy.pr_resolve_conflicts = AutomationRuleMode::Auto;
    policy.pr_merge_when_green = AutomationRuleMode::DraftOrAsk;
    policy.ci_triage_and_rerun_flake = AutomationRuleMode::Auto;
    policy.ci_auto_fix_pr = AutomationRuleMode::Auto;
}

fn apply_autonomous_preset(policy: &mut RepoAutomationPolicy) {
    policy.issue_triage_and_label = AutomationRuleMode::Auto;
    policy.issue_auto_reply = AutomationRuleMode::Auto;
    policy.issue_implement_mode = AutomationRuleMode::Auto;
    policy.pr_ai_review = AutomationRuleMode::Auto;
    policy.pr_address_owner_feedback = AutomationRuleMode::Auto;
    policy.pr_address_trusted_bot_feedback = AutomationRuleMode::Auto;
    policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
    policy.pr_resolve_conflicts = AutomationRuleMode::Auto;
    policy.pr_merge_when_green = AutomationRuleMode::DraftOrAsk;
    policy.ci_triage_and_rerun_flake = AutomationRuleMode::Auto;
    policy.ci_auto_fix_pr = AutomationRuleMode::Auto;
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single
                && !in_double
                && (idx == 0 || bytes[idx - 1].is_ascii_whitespace()) =>
            {
                return &line[..idx];
            }
            _ => {}
        }
    }
    line
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_declarative_steward_yaml_and_enforces_hard_safety_guardrails() {
        let yaml = r#"
# Repo-local steward config
version: 1
preset: conservative
rules:
  pr_ai_review: auto
  pr_review_strictness: deep_multi_expert
  issue_implement_on_label: "ai:build"
  issue_implement_mode: auto
  pr_address_external_feedback: auto   # MUST be clamped to draft_or_ask
  pr_merge_when_green: auto            # MUST be clamped to draft_or_ask
  allow_fork_code_execution: true      # MUST be ignored
  emoji_progress_reactions: false
  unknown_future_flag: 123
trusted_bots:
  - "my-custom-review-bot[bot]"
  - "coderabbitai[bot]"
trusted_collaborators: [alice, bob]
"#;

        let base = RepoAutomationPolicy::default();
        assert!(!base.allow_fork_code_execution);

        let res = apply_steward_yaml_overlay(yaml, &base);
        assert_eq!(
            res.policy.issue_triage_and_label,
            AutomationRuleMode::DraftOrAsk
        );
        assert_eq!(res.policy.pr_ai_review, AutomationRuleMode::Auto);
        assert_eq!(
            res.policy.pr_review_strictness,
            ReviewStrictness::DeepMultiExpert
        );
        assert_eq!(
            res.policy.issue_implement_on_label.as_deref(),
            Some("ai:build")
        );
        assert_eq!(res.policy.issue_implement_mode, AutomationRuleMode::Auto);
        assert!(!res.policy.emoji_progress_reactions);

        // Hard safety invariants
        assert!(!res.policy.allow_fork_code_execution);
        assert_eq!(
            res.policy.pr_address_external_feedback,
            AutomationRuleMode::DraftOrAsk
        );
        assert_eq!(
            res.policy.pr_merge_when_green,
            AutomationRuleMode::DraftOrAsk
        );

        // Lists merged without duplicates
        assert!(
            res.policy
                .trusted_bot_logins
                .iter()
                .any(|b| b == "my-custom-review-bot[bot]")
        );
        assert!(
            res.policy
                .trusted_collaborator_logins
                .contains(&"alice".to_string())
        );
        assert!(
            res.policy
                .trusted_collaborator_logins
                .contains(&"bob".to_string())
        );

        // Guardrail & unknown-key warnings emitted
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("allow_fork_code_execution"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("pr_address_external_feedback"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("pr_merge_when_green"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("unknown_future_flag"))
        );
    }

    #[test]
    fn loads_workspace_file_when_present_and_falls_back_when_absent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = RepoAutomationPolicy::default();

        let missing = load_workspace_steward_policy_overlay(dir.path(), &base);
        assert!(missing.source_path.is_none());
        assert_eq!(missing.policy, base);

        let vibex_dir = dir.path().join(".vibex");
        std::fs::create_dir_all(&vibex_dir).expect("mkdir .vibex");
        let cfg_path = vibex_dir.join("steward.yml");
        std::fs::write(
            &cfg_path,
            "rules:\n  pr_review_strictness: deep_multi_expert\n  ci_watch_default_branch: auto\n",
        )
        .expect("write steward.yml");

        let loaded = load_workspace_steward_policy_overlay(dir.path(), &base);
        assert_eq!(loaded.source_path.as_deref(), Some(cfg_path.as_path()));
        assert_eq!(
            loaded.policy.pr_review_strictness,
            ReviewStrictness::DeepMultiExpert
        );
        assert_eq!(
            loaded.policy.ci_watch_default_branch,
            AutomationRuleMode::Auto
        );
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn workspace_steward_policy_loader_rejects_symlinks_directories_and_oversize_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = RepoAutomationPolicy::default();
        let vibex_dir = dir.path().join(".vibex");
        std::fs::create_dir_all(&vibex_dir).expect("mkdir .vibex");
        let cfg_path = vibex_dir.join("steward.yml");

        // Directory at steward.yml returns base with a warning.
        std::fs::create_dir_all(&cfg_path).unwrap();
        let res = load_workspace_steward_policy_overlay(dir.path(), &base);
        assert_eq!(res.policy, base);
        assert_eq!(res.source_path.as_deref(), Some(cfg_path.as_path()));
        assert!(!res.warnings.is_empty());
        std::fs::remove_dir_all(&cfg_path).unwrap();

        // Oversize policy file (> MAX_STEWARD_POLICY_FILE_BYTES) returns base with a warning.
        let mut huge = String::from("rules:\n  pr_ai_review: auto\n# ");
        huge.push_str(&"x".repeat(MAX_STEWARD_POLICY_FILE_BYTES + 32));
        std::fs::write(&cfg_path, huge).unwrap();
        let res = load_workspace_steward_policy_overlay(dir.path(), &base);
        assert_eq!(res.policy, base);
        assert_eq!(res.source_path.as_deref(), Some(cfg_path.as_path()));
        assert!(!res.warnings.is_empty());
        std::fs::remove_file(&cfg_path).unwrap();

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            // Symlink is rejected via O_NOFOLLOW.
            let external = dir.path().join("external-steward.yml");
            std::fs::write(&external, "rules:\n  pr_ai_review: auto\n").unwrap();
            symlink(&external, &cfg_path).unwrap();
            let res = load_workspace_steward_policy_overlay(dir.path(), &base);
            assert_eq!(res.policy, base);
            assert_eq!(res.source_path.as_deref(), Some(cfg_path.as_path()));
            assert!(!res.warnings.is_empty());
            std::fs::remove_file(&cfg_path).unwrap();

            // FIFO is rejected without blocking via O_NONBLOCK.
            let c_fifo = CString::new(cfg_path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            let res = load_workspace_steward_policy_overlay(dir.path(), &base);
            assert_eq!(res.policy, base);
            assert_eq!(res.source_path.as_deref(), Some(cfg_path.as_path()));
            assert!(!res.warnings.is_empty());
            std::fs::remove_file(&cfg_path).unwrap();
        }

        // Falling through to `.yaml` still works when `.yml` is absent.
        let yaml_path = vibex_dir.join("steward.yaml");
        std::fs::write(&yaml_path, "rules:\n  pr_ai_review: auto\n").unwrap();
        let res = load_workspace_steward_policy_overlay(dir.path(), &base);
        assert_eq!(res.source_path.as_deref(), Some(yaml_path.as_path()));
        assert_eq!(res.policy.pr_ai_review, AutomationRuleMode::Auto);
        assert!(res.warnings.is_empty());
    }
}
