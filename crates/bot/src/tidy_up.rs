//! Overnight tool-free memory `Tidy-up` validator & executor with hard caps
//! and whole-run 1-click `Undo` (`P2-T07`).

use std::collections::HashSet;

use vibex_core::{
    BOT_MEMORY_MAX_BYTES, BotId, BotMemoryJournalEntry, BotMemoryScope, BotTidyUpOutcome,
    BotTidyUpProposal, VibexError, VibexResult, unix_timestamp_ms,
};

use crate::home_fs::{
    BotHomePaths, MAX_BOT_REGULAR_FILE_READ_BYTES, atomic_write, read_bounded_regular_utf8_file,
    reject_symlink_or_non_dir_if_present,
};
use crate::redaction::redact_secrets;

/// Hard host guardrails enforced on every tool-free overnight `Tidy-up` pass.
pub const TIDY_UP_MAX_TARGET_LINES: usize = 60;
pub const TIDY_UP_MAX_NEW_LINES: usize = 6;
pub const TIDY_UP_MAX_RECATEGORIZED_LINES: usize = 20;

/// Validated tidy-up plan ready for atomic persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedTidyUpPlan {
    pub sanitized_markdown: String,
    pub archived_lines: Vec<String>,
    pub added_count: usize,
    pub recategorized_count: usize,
    pub final_line_count: usize,
    pub human_summary: String,
}

/// Validates an overnight tool-free `Tidy-up` proposal against hard host caps:
///
/// - Target active memory bullet/content lines `<= 60`
/// - Net new lines added in a single pass `<= 6`
/// - Recategorized lines moved across sections `<= 20`
/// - Byte size within `BOT_MEMORY_MAX_BYTES`
/// - Secrets redacted automatically before persistence
pub fn validate_tidy_up_proposal(
    current_global_markdown: &str,
    proposal: &BotTidyUpProposal,
) -> VibexResult<ValidatedTidyUpPlan> {
    if proposal.recategorized_count > TIDY_UP_MAX_RECATEGORIZED_LINES {
        return Err(VibexError::validation(
            "bot_tidy_up_recategorize_limit",
            format!(
                "tidy-up recategorized {} line(s), exceeding host limit of {}",
                proposal.recategorized_count, TIDY_UP_MAX_RECATEGORIZED_LINES
            ),
        ));
    }

    let redacted = redact_secrets(&proposal.proposed_global_markdown.replace('\r', ""));
    let mut normalized = redacted.sanitized.trim_end().to_string();
    if !normalized.is_empty() {
        normalized.push('\n');
    }

    if normalized.len() > BOT_MEMORY_MAX_BYTES {
        return Err(VibexError::validation(
            "bot_tidy_up_byte_limit",
            format!(
                "tidy-up output {} bytes exceeds {} byte budget",
                normalized.len(),
                BOT_MEMORY_MAX_BYTES
            ),
        ));
    }

    let proposed_fact_lines = collect_fact_lines(&normalized);
    if proposed_fact_lines.len() > TIDY_UP_MAX_TARGET_LINES {
        return Err(VibexError::validation(
            "bot_tidy_up_target_line_limit",
            format!(
                "tidy-up output has {} fact lines, exceeding host target limit of {}",
                proposed_fact_lines.len(),
                TIDY_UP_MAX_TARGET_LINES
            ),
        ));
    }

    let current_set: HashSet<String> = collect_fact_lines(current_global_markdown)
        .into_iter()
        .map(normalize_line_key)
        .collect();
    let added_count = proposed_fact_lines
        .iter()
        .filter(|line| !current_set.contains(&normalize_line_key(line)))
        .count();

    if added_count > TIDY_UP_MAX_NEW_LINES {
        return Err(VibexError::validation(
            "bot_tidy_up_new_line_limit",
            format!(
                "tidy-up added {} new line(s), exceeding host limit of {}",
                added_count, TIDY_UP_MAX_NEW_LINES
            ),
        ));
    }

    let archived_lines: Vec<String> = proposal
        .archived_lines
        .iter()
        .map(|l| redact_secrets(l.trim()).sanitized)
        .filter(|l| !l.is_empty())
        .collect();

    let mut summary_parts = Vec::new();
    if !archived_lines.is_empty() {
        summary_parts.push(format!("archived {} line(s)", archived_lines.len()));
    }
    if proposal.recategorized_count > 0 {
        summary_parts.push(format!(
            "reorganized {} line(s)",
            proposal.recategorized_count
        ));
    }
    if added_count > 0 {
        summary_parts.push(format!("added {} distilled note(s)", added_count));
    }
    let human_summary = if let Some(note) = proposal
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format!("Overnight tidy-up: {note}")
    } else if summary_parts.is_empty() {
        format!(
            "Overnight tidy-up kept {} active line(s) clean",
            proposed_fact_lines.len()
        )
    } else {
        format!("Overnight tidy-up: {}", summary_parts.join(", "))
    };

    Ok(ValidatedTidyUpPlan {
        sanitized_markdown: normalized,
        archived_lines,
        added_count,
        recategorized_count: proposal.recategorized_count,
        final_line_count: proposed_fact_lines.len(),
        human_summary,
    })
}

/// Applies a validated `Tidy-up` plan atomically and writes a full whole-run
/// journal snapshot so the user can revert the entire pass with one click.
pub fn apply_validated_tidy_up(
    bot_id: &BotId,
    paths: &BotHomePaths,
    previous_content: String,
    plan: ValidatedTidyUpPlan,
) -> VibexResult<(BotTidyUpOutcome, BotMemoryJournalEntry)> {
    reject_symlink_or_non_dir_if_present(&paths.home_dir, "bot_tidy_up_archive_read_failed")?;
    reject_symlink_or_non_dir_if_present(&paths.memory_dir, "bot_tidy_up_archive_read_failed")?;

    let archive_update = if !plan.archived_lines.is_empty() {
        let mut archive_content = read_bounded_regular_utf8_file(
            &paths.memory_archive_path,
            MAX_BOT_REGULAR_FILE_READ_BYTES,
            "bot_tidy_up_archive_read_failed",
        )?
        .unwrap_or_else(|| "# Archived Memory\n\n".to_string());
        archive_content.push_str(&format!(
            "\n## Overnight tidy-up ({})\n",
            unix_timestamp_ms()
        ));
        for line in &plan.archived_lines {
            archive_content.push_str(line);
            archive_content.push('\n');
        }
        Some(archive_content)
    } else {
        None
    };

    atomic_write(&paths.memory_md_path, plan.sanitized_markdown.as_bytes())?;
    if let Some(archive_content) = archive_update {
        atomic_write(&paths.memory_archive_path, archive_content.as_bytes())?;
    }

    let journal_id = format!("tidy_{}", uuid::Uuid::new_v4().simple());
    let entry = BotMemoryJournalEntry {
        id: journal_id.clone(),
        bot_id: bot_id.clone(),
        timestamp_ms: unix_timestamp_ms(),
        action: "tidy_up".to_string(),
        scope: BotMemoryScope::Global,
        target_file: "memory/MEMORY.md".to_string(),
        summary: plan.human_summary.clone(),
        previous_content,
        new_content: plan.sanitized_markdown,
        archived_lines: plan.archived_lines.clone(),
        undone: false,
    };

    let outcome = BotTidyUpOutcome {
        journal_id,
        summary: plan.human_summary,
        archived_count: plan.archived_lines.len(),
        added_count: plan.added_count,
        recategorized_count: plan.recategorized_count,
        final_line_count: plan.final_line_count,
        can_undo: true,
    };
    Ok((outcome, entry))
}

fn collect_fact_lines(markdown: &str) -> Vec<String> {
    markdown
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

fn normalize_line_key(line: impl AsRef<str>) -> String {
    line.as_ref()
        .trim()
        .trim_start_matches('-')
        .trim()
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_tidy_up_exceeding_hard_caps() {
        let current = "# Memory\n- Fact A\n- Fact B\n";

        // > 6 new lines rejected
        let too_many_new = BotTidyUpProposal {
            proposed_global_markdown: (1..=8)
                .map(|i| format!("- Brand new fact {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            archived_lines: Vec::new(),
            recategorized_count: 0,
            note: None,
        };
        assert!(validate_tidy_up_proposal(current, &too_many_new).is_err());

        // > 20 recategorized lines rejected
        let too_many_moves = BotTidyUpProposal {
            proposed_global_markdown: current.to_string(),
            archived_lines: Vec::new(),
            recategorized_count: 21,
            note: None,
        };
        assert!(validate_tidy_up_proposal(current, &too_many_moves).is_err());

        // > 60 target lines rejected
        let current_65 = (1..=65)
            .map(|i| format!("- Fact {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let too_long = BotTidyUpProposal {
            proposed_global_markdown: current_65.clone(),
            archived_lines: Vec::new(),
            recategorized_count: 0,
            note: None,
        };
        assert!(validate_tidy_up_proposal(&current_65, &too_long).is_err());
    }

    #[test]
    fn accepts_valid_tidy_up_and_redacts_secrets() {
        let current = "# Memory\n- Keep cargo clippy green\n- Old stale note\n";
        let proposal = BotTidyUpProposal {
            proposed_global_markdown:
                "# Memory\n- Keep cargo clippy green\n- Distilled: avoid sk-proj-abcdefghijklmnopqrstuvwxyz123456789\n"
                    .to_string(),
            archived_lines: vec!["- Old stale note".to_string()],
            recategorized_count: 2,
            note: None,
        };
        let plan = validate_tidy_up_proposal(current, &proposal).unwrap();
        assert_eq!(plan.final_line_count, 2);
        assert_eq!(plan.added_count, 1);
        assert_eq!(plan.archived_lines.len(), 1);
        assert!(plan.sanitized_markdown.contains("[REDACTED"));
        assert!(!plan.sanitized_markdown.contains("sk-proj-"));
    }

    #[test]
    fn apply_validated_tidy_up_rejects_symlink_non_regular_and_oversized_archive() {
        let root =
            std::env::temp_dir().join(format!("vibex-bot-tidy-sec-{}", uuid::Uuid::new_v4()));
        let home_fs = crate::home_fs::BotHomeFs::new(root.clone());
        let paths = home_fs
            .ensure_bot_layout("tidy-sec", "Tidy Sec", "# Soul\n")
            .unwrap();
        let initial_memory = "# Memory\n- Keep fact\n- Old fact\n";
        std::fs::write(&paths.memory_md_path, initial_memory).unwrap();

        let proposal = BotTidyUpProposal {
            proposed_global_markdown: "# Memory\n- Keep fact\n".to_string(),
            archived_lines: vec!["- Old fact".to_string()],
            recategorized_count: 0,
            note: None,
        };
        let plan = validate_tidy_up_proposal(initial_memory, &proposal).unwrap();
        let bot_id = BotId::new();

        // 1. Directory at archive.md must fail without mutating MEMORY.md.
        std::fs::create_dir_all(&paths.memory_archive_path).unwrap();
        let dir_err =
            apply_validated_tidy_up(&bot_id, &paths, initial_memory.to_string(), plan.clone())
                .expect_err("directory archive.md must fail");
        assert_eq!(dir_err.code, "bot_tidy_up_archive_read_failed");
        assert_eq!(
            std::fs::read_to_string(&paths.memory_md_path).unwrap(),
            initial_memory
        );
        std::fs::remove_dir(&paths.memory_archive_path).unwrap();

        // 2. Oversized archive.md (> 8 MiB) must fail without OOM or mutating MEMORY.md.
        let oversized = std::fs::File::create(&paths.memory_archive_path).unwrap();
        oversized
            .set_len(MAX_BOT_REGULAR_FILE_READ_BYTES + 1)
            .unwrap();
        drop(oversized);
        let size_err =
            apply_validated_tidy_up(&bot_id, &paths, initial_memory.to_string(), plan.clone())
                .expect_err("oversized archive.md must fail");
        assert_eq!(size_err.code, "bot_tidy_up_archive_read_failed");
        std::fs::remove_file(&paths.memory_archive_path).unwrap();

        // 3. Symlinked archive.md must fail without reading or overwriting the external target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = root.join("outside-target.txt");
            std::fs::write(&outside, "DO_NOT_TOUCH").unwrap();
            symlink(&outside, &paths.memory_archive_path).unwrap();
            let sym_err =
                apply_validated_tidy_up(&bot_id, &paths, initial_memory.to_string(), plan.clone())
                    .expect_err("symlink archive.md must fail");
            assert_eq!(sym_err.code, "bot_tidy_up_archive_read_failed");
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "DO_NOT_TOUCH");
            assert_eq!(
                std::fs::read_to_string(&paths.memory_md_path).unwrap(),
                initial_memory
            );
            std::fs::remove_file(&paths.memory_archive_path).unwrap();
        }

        // 4. Missing archive.md initializes cleanly and writes archived lines.
        let (outcome, _) =
            apply_validated_tidy_up(&bot_id, &paths, initial_memory.to_string(), plan)
                .expect("valid tidy-up must succeed");
        assert_eq!(outcome.archived_count, 1);
        let archive = std::fs::read_to_string(&paths.memory_archive_path).unwrap();
        assert!(archive.starts_with("# Archived Memory\n\n"));
        assert!(archive.contains("- Old fact"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
