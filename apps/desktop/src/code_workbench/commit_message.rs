//! Writing a commit message with the Utility / Helper AI (#48).
//!
//! The Git panel's sparkle button sends the changes about to be committed to
//! the configured Helper AI and fills the commit box with its answer. This
//! module holds the parts that do not need a window: when the Helper AI can
//! run at all, the prompt built from the selected changes, the reply cleanup,
//! the guard against overwriting text the user typed meanwhile, and the copy
//! for every outcome. The workbench owns the button, the request and the box.

use std::time::Duration;

use vibex_core::{
    GitChangeKind, HELPER_EMPTY_REPLY, HELPER_GATEWAY_UNAVAILABLE, HELPER_NOT_CONFIGURED,
    HELPER_TIMEOUT, HELPER_UNAVAILABLE, HELPER_UPSTREAM, HelperCompletionRequest, HelperTarget,
    ModelProviderProfileId,
};
use vibex_desktop_model::{HelperAiSource, HelperAiUiState};

use crate::locale;

/// The most prompt text one generation sends, in bytes.
pub(crate) const COMMIT_PROMPT_MAX_BYTES: usize = 24 * 1024;
/// How many recent commit subjects show the model the repository's style.
pub(crate) const COMMIT_RECENT_SUBJECTS: u32 = 10;
/// The most files whose diff is read; the rest are listed by name only.
pub(crate) const COMMIT_DIFF_MAX_FILES: usize = 64;
/// The most files named in the prompt's file list.
const COMMIT_FILE_LIST_MAX: usize = 200;
/// The longest recent subject kept, in characters.
const COMMIT_SUBJECT_MAX_CHARS: usize = 120;
/// Room kept per diff section for its truncation marker.
const COMMIT_MARKER_RESERVE: usize = 64;

/// Nothing is selected for the commit, so there is nothing to describe.
pub(crate) const COMMIT_MESSAGE_NOTHING_SELECTED: &str = "commit_message_nothing_selected";

/// The instruction every commit-message request carries.
pub(crate) const COMMIT_MESSAGE_SYSTEM_PROMPT: &str = "\
You write git commit messages for the change you are given.
- Start with a subject line of at most 72 characters, in the imperative mood \
(\"Add\", \"Fix\", not \"Added\" or \"Fixes\").
- Match the style of the repository's recent commit subjects when they are given, \
including conventions such as conventional-commit types and scopes, capitalization \
and trailing punctuation.
- Add a body only when the change needs explaining: leave one blank line after the \
subject and wrap the body at 72 characters.
- Say what changed and why; do not list every file.
- Output only the commit message: no preamble, no quotes, no code fences, no trailers.";

/// Why the button explains instead of calling the Helper AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitAssistBlocked {
    /// The Helper AI source is Off.
    Off,
    /// A source is chosen but its model or Provider is missing.
    NotConfigured,
    /// The runtime is remote; helpers run only on a local runtime.
    Remote,
}

impl CommitAssistBlocked {
    pub(crate) fn text(self) -> String {
        match self {
            Self::Off => locale::text(
                "Turn on the Helper AI in Settings → Utility / Helper AI to generate commit messages.",
                "请先在“设置 → 实用工具 / 辅助 AI”中启用辅助 AI，才能生成提交信息。",
                "請先在「設定 → 實用工具 / 輔助 AI」中啟用輔助 AI，才能產生提交訊息。",
            ),
            Self::NotConfigured => locale::text(
                "Choose a model for the Helper AI in Settings → Utility / Helper AI.",
                "请在“设置 → 实用工具 / 辅助 AI”中为辅助 AI 选择模型。",
                "請在「設定 → 實用工具 / 輔助 AI」中為輔助 AI 選擇模型。",
            ),
            Self::Remote => locale::text(
                "The Helper AI runs only on a local runtime, so commit messages can't be generated for this remote workspace.",
                "辅助 AI 仅在本地运行时上可用，因此无法为此远程工作区生成提交信息。",
                "輔助 AI 僅在本機執行階段上可用，因此無法為此遠端工作區產生提交訊息。",
            ),
        }
        .to_string()
    }
}

/// What one Helper AI call is sent with, read from the preferences.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommitAssistRun {
    target: HelperTarget,
    temperature: f64,
    max_tokens: u32,
    timeout: Duration,
}

impl CommitAssistRun {
    /// The request for one prompt.
    pub(crate) fn request(&self, prompt: String) -> HelperCompletionRequest {
        HelperCompletionRequest {
            target: self.target.clone(),
            system: COMMIT_MESSAGE_SYSTEM_PROMPT.to_string(),
            user: prompt,
            temperature: Some(self.temperature),
            max_tokens: self.max_tokens,
            timeout: self.timeout,
        }
    }
}

/// Whether the Helper AI can run here, and with what.
///
/// `preferences` is `None` when the workbench has no settings to read, which
/// is treated as Off. Nothing is ever sent for a remote runtime: the backend
/// would only answer `helper_unavailable`.
pub(crate) fn commit_assist_run(
    preferences: Option<&HelperAiUiState>,
    is_local_runtime: bool,
) -> Result<CommitAssistRun, CommitAssistBlocked> {
    if !is_local_runtime {
        return Err(CommitAssistBlocked::Remote);
    }
    let Some(preferences) = preferences else {
        return Err(CommitAssistBlocked::Off);
    };
    let target = match preferences.source {
        HelperAiSource::Off => return Err(CommitAssistBlocked::Off),
        HelperAiSource::Gateway => preferences
            .gateway_model
            .clone()
            .map(|model| HelperTarget::Gateway { model }),
        HelperAiSource::Provider => preferences
            .provider_profile_id
            .clone()
            .and_then(|id| ModelProviderProfileId::parse(id).ok())
            .zip(preferences.provider_model.clone())
            .map(|(profile_id, model)| HelperTarget::Provider { profile_id, model }),
    };
    let target = target.ok_or(CommitAssistBlocked::NotConfigured)?;
    Ok(CommitAssistRun {
        target,
        temperature: preferences.temperature(),
        max_tokens: preferences.max_output_tokens,
        timeout: Duration::from_secs(u64::from(preferences.timeout_secs)),
    })
}

/// One file the commit will include, as the prompt describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommitPromptFile {
    pub path: String,
    pub original_path: Option<String>,
    pub kind: GitChangeKind,
    /// The unified diff of the change, or `None` when it was not read.
    pub diff: Option<String>,
    /// The diff was already cut short where it was read.
    pub truncated: bool,
}

/// The user turn for one generation: recent subjects, the file list and the
/// diffs, kept within [`COMMIT_PROMPT_MAX_BYTES`].
///
/// An empty selection is refused with [`COMMIT_MESSAGE_NOTHING_SELECTED`]
/// rather than asking the model to describe nothing.
pub(crate) fn build_commit_prompt(
    files: &[CommitPromptFile],
    recent_subjects: &[String],
) -> Result<String, &'static str> {
    build_commit_prompt_within(files, recent_subjects, COMMIT_PROMPT_MAX_BYTES)
}

fn build_commit_prompt_within(
    files: &[CommitPromptFile],
    recent_subjects: &[String],
    budget: usize,
) -> Result<String, &'static str> {
    if files.is_empty() {
        return Err(COMMIT_MESSAGE_NOTHING_SELECTED);
    }
    let mut prompt = String::new();
    let subjects = recent_subjects
        .iter()
        .map(|subject| bounded_line(subject, COMMIT_SUBJECT_MAX_CHARS))
        .filter(|subject| !subject.is_empty())
        .take(COMMIT_RECENT_SUBJECTS as usize)
        .collect::<Vec<_>>();
    if !subjects.is_empty() {
        prompt.push_str("Recent commit subjects in this repository, newest first:\n");
        for subject in subjects {
            prompt.push_str("- ");
            prompt.push_str(&subject);
            prompt.push('\n');
        }
        prompt.push('\n');
    }
    prompt.push_str(&format!("Files in this commit ({}):\n", files.len()));
    for file in files.iter().take(COMMIT_FILE_LIST_MAX) {
        prompt.push_str(&format!(
            "{:<10}{}\n",
            kind_label(file.kind),
            file_name(file)
        ));
    }
    if files.len() > COMMIT_FILE_LIST_MAX {
        prompt.push_str(&format!(
            "[… {} more files]\n",
            files.len() - COMMIT_FILE_LIST_MAX
        ));
    }
    // The file list is the part the model can least do without; past the
    // budget even that is cut on a line boundary.
    if prompt.len() > budget {
        let (kept, _) = cut_at_line(&prompt, budget);
        return Ok(kept.to_string());
    }

    let sections = files
        .iter()
        .filter_map(|file| {
            let diff = file.diff.as_deref()?;
            Some((
                format!("=== {} ===\n", file_name(file)),
                diff,
                file.truncated,
            ))
        })
        .collect::<Vec<_>>();
    let unread = files.iter().filter(|file| file.diff.is_none()).count();
    let unread_line =
        (unread > 0).then(|| format!("[diffs of {unread} more files not included]\n"));
    let diff_heading = "\nDiff:\n";
    let mut left = budget
        .saturating_sub(prompt.len())
        .saturating_sub(diff_heading.len())
        .saturating_sub(unread_line.as_ref().map_or(0, String::len));
    if sections.is_empty() {
        if let Some(line) = unread_line
            && prompt.len() + 1 + line.len() <= budget
        {
            prompt.push('\n');
            prompt.push_str(&line);
        }
        return Ok(prompt);
    }
    prompt.push_str(diff_heading);

    // Every section's header comes first; the bodies share what is left.
    let headers = sections
        .iter()
        .map(|(header, _, _)| header.len() + COMMIT_MARKER_RESERVE)
        .sum::<usize>();
    if headers > left {
        let mut omitted = sections.len();
        for (header, _, _) in &sections {
            let omitted_line = format!("[… {} more file diffs omitted]\n", omitted - 1);
            if header.len() + omitted_line.len() > left {
                break;
            }
            prompt.push_str(header);
            left -= header.len();
            omitted -= 1;
        }
        if omitted > 0 {
            let line = format!("[… {omitted} more file diffs omitted]\n");
            if line.len() <= left {
                prompt.push_str(&line);
            }
        }
    } else {
        let pool = left - headers;
        let lengths = sections
            .iter()
            .map(|(_, body, _)| body.len())
            .collect::<Vec<_>>();
        let shares = fair_shares(&lengths, pool);
        for ((header, body, already_truncated), share) in sections.iter().zip(shares) {
            prompt.push_str(header);
            let (kept, omitted_lines) = cut_at_line(body, share);
            if kept.trim().is_empty() && omitted_lines == 0 {
                prompt.push_str("(no textual changes)\n");
                continue;
            }
            prompt.push_str(kept);
            if !kept.ends_with('\n') && !kept.is_empty() {
                prompt.push('\n');
            }
            if omitted_lines > 0 {
                prompt.push_str(&format!("[… diff truncated, {omitted_lines} more lines]\n"));
            } else if *already_truncated {
                prompt.push_str("[… diff truncated]\n");
            }
        }
    }
    if let Some(line) = unread_line {
        prompt.push_str(&line);
    }
    Ok(prompt)
}

/// Splits `pool` bytes among bodies of the given lengths: no body gets more
/// than it needs, and what a short body leaves over goes to the longer ones.
fn fair_shares(lengths: &[usize], pool: usize) -> Vec<usize> {
    let mut order = (0..lengths.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| lengths[index]);
    let mut shares = vec![0; lengths.len()];
    let mut left = pool;
    for (rank, &index) in order.iter().enumerate() {
        let share = left / (order.len() - rank);
        let take = lengths[index].min(share);
        shares[index] = take;
        left -= take;
    }
    shares
}

/// The longest prefix of `text` within `limit` bytes that ends on a line
/// boundary (or, for a first line longer than the limit, on a character
/// boundary), and how many lines were left out.
fn cut_at_line(text: &str, limit: usize) -> (&str, usize) {
    if text.len() <= limit {
        return (text, 0);
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let end = match text[..end].rfind('\n') {
        Some(newline) => newline + 1,
        None => end,
    };
    let omitted = text[end..].lines().count();
    (&text[..end], omitted)
}

fn bounded_line(text: &str, max_chars: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() > max_chars {
        let mut bounded = line.chars().take(max_chars).collect::<String>();
        bounded.push('…');
        bounded
    } else {
        line.to_string()
    }
}

fn file_name(file: &CommitPromptFile) -> String {
    match file.original_path.as_deref() {
        Some(original) if original != file.path => format!("{original} -> {}", file.path),
        _ => file.path.clone(),
    }
}

fn kind_label(kind: GitChangeKind) -> &'static str {
    match kind {
        GitChangeKind::Added | GitChangeKind::Untracked => "added",
        GitChangeKind::Modified => "modified",
        GitChangeKind::Deleted => "deleted",
        GitChangeKind::Renamed => "renamed",
        GitChangeKind::Copied => "copied",
        GitChangeKind::TypeChanged => "type",
        GitChangeKind::Unmerged => "unmerged",
        GitChangeKind::Unknown => "changed",
    }
}

/// The reply as a commit message: one wrapping fence or quote pair removed, a
/// leading "Commit message:" label dropped, trailing spaces trimmed from every
/// line. `None` when nothing is left.
pub(crate) fn clean_commit_reply(reply: &str) -> Option<String> {
    let text = vibex_desktop_runtime::helper_ai::unwrap_reply(reply);
    let mut lines = text.lines().map(str::trim_end).collect::<Vec<_>>();
    if let Some(first) = lines.first() {
        let label = first.trim().trim_end_matches(':').to_ascii_lowercase();
        if first.trim().ends_with(':') && matches!(label.as_str(), "commit message" | "commit") {
            lines.remove(0);
        }
    }
    let text = lines.join("\n");
    let text = vibex_desktop_runtime::helper_ai::unwrap_reply(text.trim());
    (!text.is_empty()).then(|| text.to_string())
}

/// Where a finished suggestion goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SuggestionPlacement {
    /// The box still holds what it held when the request left: fill it.
    Fill,
    /// The user typed meanwhile: offer the suggestion instead of overwriting.
    Offer,
}

/// The guard against overwriting text the user typed during the request.
pub(crate) fn suggestion_placement(at_request: &str, now: &str) -> SuggestionPlacement {
    if at_request == now {
        SuggestionPlacement::Fill
    } else {
        SuggestionPlacement::Offer
    }
}

/// What the commit box shows about a generation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum CommitMessageAssist {
    #[default]
    Idle,
    /// A request is out; the button cancels it.
    Running,
    /// A dismissible line: why nothing was generated, or what failed.
    Notice {
        text: String,
        /// Whether the line offers to open Settings → Utility / Helper AI.
        settings_link: bool,
    },
    /// The user edited the box while the message was being generated, so the
    /// message waits here until they use or dismiss it.
    Suggestion(String),
}

/// The notice for a failed generation, by error code.
pub(crate) fn commit_assist_failure(code: &str) -> CommitMessageAssist {
    let (text, settings_link) = match code {
        COMMIT_MESSAGE_NOTHING_SELECTED => (
            locale::text(
                "Select the changes to commit first.",
                "请先选择要提交的更改。",
                "請先選擇要提交的變更。",
            ),
            false,
        ),
        HELPER_NOT_CONFIGURED => (
            locale::text(
                "The Helper AI isn't fully set up. Check its model or Provider in Settings → Utility / Helper AI.",
                "辅助 AI 尚未完成设置。请在“设置 → 实用工具 / 辅助 AI”中检查模型或供应商。",
                "輔助 AI 尚未完成設定。請在「設定 → 實用工具 / 輔助 AI」中檢查模型或供應商。",
            ),
            true,
        ),
        HELPER_GATEWAY_UNAVAILABLE => (
            locale::text(
                "The Model Gateway isn't running. Start it, or choose a Provider in Settings → Utility / Helper AI.",
                "模型网关未运行。请启动它，或在“设置 → 实用工具 / 辅助 AI”中改选供应商。",
                "模型閘道未執行。請啟動它，或在「設定 → 實用工具 / 輔助 AI」中改選供應商。",
            ),
            true,
        ),
        HELPER_TIMEOUT => (
            locale::text(
                "The Helper AI took too long to answer. Try again, or allow more time in Settings → Utility / Helper AI.",
                "辅助 AI 响应超时。请重试，或在“设置 → 实用工具 / 辅助 AI”中延长超时时间。",
                "輔助 AI 回應逾時。請重試，或在「設定 → 實用工具 / 輔助 AI」中延長逾時時間。",
            ),
            true,
        ),
        HELPER_UPSTREAM => (
            locale::text(
                "The model couldn't be reached or refused the request. Try again later.",
                "无法连接模型，或模型拒绝了请求。请稍后重试。",
                "無法連線至模型，或模型拒絕了請求。請稍後重試。",
            ),
            false,
        ),
        HELPER_EMPTY_REPLY => (
            locale::text(
                "The model answered with an empty message. Try again.",
                "模型返回了空的提交信息。请重试。",
                "模型回傳了空白的提交訊息。請重試。",
            ),
            false,
        ),
        HELPER_UNAVAILABLE => (
            locale::text(
                "The Helper AI runs only on a local runtime.",
                "辅助 AI 仅在本地运行时上可用。",
                "輔助 AI 僅在本機執行階段上可用。",
            ),
            true,
        ),
        _ => (
            locale::text(
                "Couldn't generate a commit message. Try again.",
                "无法生成提交信息。请重试。",
                "無法產生提交訊息。請重試。",
            ),
            false,
        ),
    };
    CommitMessageAssist::Notice {
        text: text.to_string(),
        settings_link,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, kind: GitChangeKind, diff: Option<&str>) -> CommitPromptFile {
        CommitPromptFile {
            path: path.to_string(),
            original_path: None,
            kind,
            diff: diff.map(str::to_string),
            truncated: false,
        }
    }

    fn diff_for(path: &str, lines: usize) -> String {
        let mut diff =
            format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n");
        for line in 0..lines {
            diff.push_str(&format!("+line {line} of {path}\n"));
        }
        diff
    }

    #[test]
    fn an_empty_selection_is_refused() {
        assert_eq!(
            build_commit_prompt(&[], &["feat: x".to_string()]),
            Err(COMMIT_MESSAGE_NOTHING_SELECTED)
        );
    }

    #[test]
    fn the_prompt_lists_recent_subjects_files_and_diffs() {
        let mut renamed = file("src/new.rs", GitChangeKind::Renamed, Some(""));
        renamed.original_path = Some("src/old.rs".to_string());
        let files = [
            file(
                "src/lib.rs",
                GitChangeKind::Modified,
                Some(&diff_for("src/lib.rs", 2)),
            ),
            renamed,
        ];
        let subjects = (0..12)
            .map(|index| format!("feat(git): change {index}\nbody is dropped"))
            .collect::<Vec<_>>();
        let prompt = build_commit_prompt(&files, &subjects).unwrap();
        assert!(prompt.starts_with("Recent commit subjects in this repository"));
        assert!(prompt.contains("- feat(git): change 0\n"));
        assert!(prompt.contains("- feat(git): change 9\n"));
        assert!(!prompt.contains("change 10"), "only ten subjects are kept");
        assert!(!prompt.contains("body is dropped"));
        assert!(prompt.contains("Files in this commit (2):\nmodified  src/lib.rs\n"));
        assert!(prompt.contains("renamed   src/old.rs -> src/new.rs\n"));
        assert!(prompt.contains("=== src/lib.rs ===\ndiff --git a/src/lib.rs b/src/lib.rs\n"));
        assert!(prompt.contains("+line 1 of src/lib.rs\n"));
        assert!(prompt.contains("=== src/old.rs -> src/new.rs ===\n(no textual changes)\n"));
    }

    #[test]
    fn without_history_the_prompt_starts_with_the_files() {
        let files = [file("a.txt", GitChangeKind::Untracked, Some("+a\n"))];
        let prompt = build_commit_prompt(&files, &[]).unwrap();
        assert!(prompt.starts_with("Files in this commit (1):\nadded     a.txt\n"));
    }

    #[test]
    fn a_large_change_is_capped_and_keeps_every_file_header() {
        let files = (0..12)
            .map(|index| {
                let path = format!("src/file_{index}.rs");
                let lines = if index == 0 { 4_000 } else { 200 };
                let diff = diff_for(&path, lines);
                CommitPromptFile {
                    diff: Some(diff),
                    ..file(&path, GitChangeKind::Modified, None)
                }
            })
            .collect::<Vec<_>>();
        let prompt = build_commit_prompt(&files, &["fix: earlier".to_string()]).unwrap();
        assert!(prompt.len() <= COMMIT_PROMPT_MAX_BYTES, "{}", prompt.len());
        for index in 0..12 {
            let path = format!("src/file_{index}.rs");
            assert!(prompt.contains(&format!("=== {path} ===\ndiff --git a/{path} b/{path}\n")));
        }
        assert!(prompt.contains("[… diff truncated, "));
        assert!(prompt.contains("- fix: earlier\n"));
        // A truncated diff is cut on a line boundary.
        for line in prompt.lines().filter(|line| line.starts_with("+line ")) {
            assert!(line.contains(" of src/file_"), "{line}");
        }
    }

    #[test]
    fn small_diffs_are_kept_whole_while_a_large_one_is_cut() {
        let small = diff_for("small.rs", 3);
        let files = [
            file(
                "big.rs",
                GitChangeKind::Modified,
                Some(&diff_for("big.rs", 5_000)),
            ),
            file("small.rs", GitChangeKind::Modified, Some(&small)),
        ];
        let prompt = build_commit_prompt(&files, &[]).unwrap();
        assert!(prompt.contains(&small));
        assert!(prompt.len() <= COMMIT_PROMPT_MAX_BYTES);
    }

    #[test]
    fn a_tiny_budget_keeps_headers_before_bodies_and_counts_the_rest() {
        let files = (0..40)
            .map(|index| {
                let path = format!("dir/file_{index}.rs");
                let diff = diff_for(&path, 50);
                file(&path, GitChangeKind::Modified, Some(&diff))
            })
            .collect::<Vec<_>>();
        let budget = 1_600;
        let prompt = build_commit_prompt_within(&files, &[], budget).unwrap();
        assert!(prompt.len() <= budget, "{}", prompt.len());
        assert!(prompt.contains("=== dir/file_0.rs ===\n"));
        assert!(prompt.contains("more file diffs omitted]"));
        assert!(
            !prompt.contains("+line"),
            "no body fits once headers do not"
        );
    }

    #[test]
    fn unread_diffs_are_named_in_the_list_and_counted() {
        let files = [
            file("read.rs", GitChangeKind::Modified, Some("+x\n")),
            file("unread.rs", GitChangeKind::Modified, None),
        ];
        let prompt = build_commit_prompt(&files, &[]).unwrap();
        assert!(prompt.contains("modified  unread.rs\n"));
        assert!(!prompt.contains("=== unread.rs ==="));
        assert!(prompt.contains("[diffs of 1 more files not included]"));
    }

    #[test]
    fn a_diff_already_truncated_by_git_is_marked() {
        let mut truncated = file("a.rs", GitChangeKind::Modified, Some("+a\n"));
        truncated.truncated = true;
        let prompt = build_commit_prompt(&[truncated], &[]).unwrap();
        assert!(prompt.contains("=== a.rs ===\n+a\n[… diff truncated]\n"));
    }

    #[test]
    fn fair_shares_give_short_bodies_what_they_need() {
        assert_eq!(fair_shares(&[10, 1_000, 20], 300), vec![10, 270, 20]);
        assert_eq!(fair_shares(&[500, 500], 300), vec![150, 150]);
        assert_eq!(fair_shares(&[], 300), Vec::<usize>::new());
    }

    #[test]
    fn cutting_respects_lines_and_characters() {
        assert_eq!(cut_at_line("ab\ncd\nef\n", 7), ("ab\ncd\n", 1));
        assert_eq!(cut_at_line("ab\n", 10), ("ab\n", 0));
        // A single long line is cut on a character boundary.
        assert_eq!(cut_at_line("ééé", 3), ("é", 1));
    }

    #[test]
    fn replies_are_cleaned_into_a_message() {
        assert_eq!(
            clean_commit_reply("```\nfix(git): keep the header\n```").as_deref(),
            Some("fix(git): keep the header")
        );
        assert_eq!(
            clean_commit_reply("\"Add a sparkle button\"").as_deref(),
            Some("Add a sparkle button")
        );
        assert_eq!(
            clean_commit_reply("Commit message:\nfeat: add x   \n\nWhy it matters.  \n").as_deref(),
            Some("feat: add x\n\nWhy it matters.")
        );
        assert_eq!(
            clean_commit_reply("Commit message:\n```\nfeat: add x\n```").as_deref(),
            Some("feat: add x")
        );
        assert_eq!(clean_commit_reply("  \n "), None);
        assert_eq!(clean_commit_reply("```\n```"), None);
    }

    #[test]
    fn a_box_edited_during_the_request_is_not_overwritten() {
        assert_eq!(suggestion_placement("", ""), SuggestionPlacement::Fill);
        assert_eq!(
            suggestion_placement("draft", "draft"),
            SuggestionPlacement::Fill
        );
        assert_eq!(
            suggestion_placement("", "fix: typed meanwhile"),
            SuggestionPlacement::Offer
        );
        assert_eq!(
            suggestion_placement("draft", "draft!"),
            SuggestionPlacement::Offer
        );
    }

    #[test]
    fn the_run_follows_the_helper_preferences() {
        assert_eq!(commit_assist_run(None, true), Err(CommitAssistBlocked::Off));
        let off = HelperAiUiState::default();
        assert_eq!(
            commit_assist_run(Some(&off), true),
            Err(CommitAssistBlocked::Off)
        );
        let gateway = HelperAiUiState {
            source: HelperAiSource::Gateway,
            gateway_model: Some("group/r1/m".to_string()),
            ..HelperAiUiState::default()
        };
        assert_eq!(
            commit_assist_run(Some(&gateway), false),
            Err(CommitAssistBlocked::Remote),
            "a remote runtime never gets a call"
        );
        let run = commit_assist_run(Some(&gateway), true).unwrap();
        let request = run.request("Files in this commit (1):\n".to_string());
        assert_eq!(
            request.target,
            HelperTarget::Gateway {
                model: "group/r1/m".to_string()
            }
        );
        assert_eq!(request.system, COMMIT_MESSAGE_SYSTEM_PROMPT);
        assert_eq!(request.max_tokens, gateway.max_output_tokens);
        assert_eq!(
            request.timeout,
            Duration::from_secs(u64::from(gateway.timeout_secs))
        );
        request.validate().unwrap();

        let incomplete = HelperAiUiState {
            source: HelperAiSource::Provider,
            provider_profile_id: Some(ModelProviderProfileId::new().as_str().to_string()),
            ..HelperAiUiState::default()
        };
        assert_eq!(
            commit_assist_run(Some(&incomplete), true),
            Err(CommitAssistBlocked::NotConfigured)
        );
    }

    #[test]
    fn the_system_prompt_states_the_message_rules() {
        assert!(COMMIT_MESSAGE_SYSTEM_PROMPT.contains("at most 72 characters"));
        assert!(COMMIT_MESSAGE_SYSTEM_PROMPT.contains("imperative mood"));
        assert!(COMMIT_MESSAGE_SYSTEM_PROMPT.contains("wrap the body at 72 characters"));
        assert!(COMMIT_MESSAGE_SYSTEM_PROMPT.contains("Output only the commit message"));
    }

    #[test]
    fn every_helper_failure_has_its_own_copy() {
        let text = |code: &str| match commit_assist_failure(code) {
            CommitMessageAssist::Notice { text, .. } => text,
            other => panic!("unexpected {other:?}"),
        };
        let codes = [
            COMMIT_MESSAGE_NOTHING_SELECTED,
            HELPER_NOT_CONFIGURED,
            HELPER_GATEWAY_UNAVAILABLE,
            HELPER_TIMEOUT,
            HELPER_UPSTREAM,
            HELPER_EMPTY_REPLY,
            HELPER_UNAVAILABLE,
            "something_else",
        ];
        let texts = codes.iter().map(|code| text(code)).collect::<Vec<_>>();
        for (index, text) in texts.iter().enumerate() {
            assert!(!text.is_empty());
            assert!(!text.contains("helper_"), "codes are not shown: {text}");
            assert_eq!(
                texts.iter().filter(|other| *other == text).count(),
                1,
                "{} shares its copy",
                codes[index]
            );
        }
        assert!(matches!(
            commit_assist_failure(HELPER_NOT_CONFIGURED),
            CommitMessageAssist::Notice {
                settings_link: true,
                ..
            }
        ));
        assert!(matches!(
            commit_assist_failure(HELPER_UPSTREAM),
            CommitMessageAssist::Notice {
                settings_link: false,
                ..
            }
        ));
    }
}
