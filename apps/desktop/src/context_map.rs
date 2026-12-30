//! Session context window decomposition and treemap/waffle layout engine.
//!
//! Turns a session's timeline items and live [`AgentTokenUsage`] snapshot into a
//! calibrated breakdown of what occupies the model's context window (system &
//! tool schemas, tool calls, tool outputs, files & attachments, reasoning,
//! conversation turns, and remaining free space), plus deterministic 2D layouts
//! for both a squarified treemap and a fixed-cell waffle grid.

use std::collections::{BTreeMap, HashMap, HashSet};

use vibex_core::{
    AgentEventRawExtension, AgentTokenUsage, FileOperationKind, TimelineItem, TimelinePayload,
};

/// Logical bucket inside a session's context window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ContextMapCategory {
    System,
    Tools,
    Files,
    ToolResults,
    Reasoning,
    Conversation,
}

impl ContextMapCategory {
    /// Canonical display order for legends, filters, and waffle grids.
    pub const ALL: [Self; 6] = [
        Self::System,
        Self::Tools,
        Self::Files,
        Self::ToolResults,
        Self::Reasoning,
        Self::Conversation,
    ];
}

/// Tag describing the concrete origin of one context item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContextItemTag {
    System,
    Compacted,
    Mcp,
    Tool,
    Shell,
    Search,
    Result,
    Read,
    Edit,
    Write,
    Delete,
    Image,
    Attachment,
    Thought,
    Turn,
    More,
}

/// One named contributor inside a [`ContextMapPart`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMapItem {
    pub key: String,
    pub name: String,
    pub category: ContextMapCategory,
    pub tag: ContextItemTag,
    pub tokens: u64,
    pub count: u32,
}

/// Aggregated category slice inside [`SessionContextMap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMapPart {
    pub category: ContextMapCategory,
    pub tokens: u64,
    pub items: Vec<ContextMapItem>,
}

/// Complete, calibrated snapshot of a session's context window.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionContextMap {
    /// Total tokens occupying the context window (reported when available, else estimated).
    pub used_tokens: u64,
    /// Model context window limit when reported by the Agent.
    pub window_size_tokens: Option<u64>,
    /// Remaining free tokens (`window_size_tokens - used_tokens`).
    pub free_tokens: Option<u64>,
    /// Whether `used_tokens` is anchored to an authoritative Agent usage report.
    pub calibrated: bool,
    /// Whether the timeline contains a compaction boundary prior to the active items.
    pub compacted: bool,
    /// Prompt cache metrics when reported by the Agent.
    pub cache_read_tokens: Option<u64>,
    pub uncached_input_tokens: Option<u64>,
    pub cache_hit_ratio: Option<f64>,
    /// Activity counters for the active (post-compaction) window.
    pub turn_count: u32,
    pub tool_call_count: u32,
    /// Non-empty category partitions in canonical order.
    pub parts: Vec<ContextMapPart>,
}

impl SessionContextMap {
    pub fn has_visual_data(&self) -> bool {
        self.used_tokens > 0 || self.window_size_tokens.is_some_and(|w| w > 0)
    }

    pub fn used_fraction(&self) -> Option<f64> {
        let limit = self.window_size_tokens.filter(|&w| w > 0)?;
        Some((self.used_tokens as f64 / limit as f64).clamp(0.0, 1.0))
    }

    pub fn part(&self, category: ContextMapCategory) -> Option<&ContextMapPart> {
        self.parts.iter().find(|part| part.category == category)
    }

    /// All items across categories (or filtered to one category), sorted by token size descending.
    pub fn ranked_items(&self, filter: Option<ContextMapCategory>) -> Vec<&ContextMapItem> {
        let mut items: Vec<&ContextMapItem> = self
            .parts
            .iter()
            .filter(|part| filter.is_none_or(|wanted| part.category == wanted))
            .flat_map(|part| part.items.iter())
            .filter(|item| item.tokens > 0)
            .collect();
        items.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
        items
    }
}

/// One laid-out rectangle inside the squarified treemap.
#[derive(Debug, Clone, PartialEq)]
pub struct TreemapTile {
    pub key: String,
    pub category: Option<ContextMapCategory>,
    pub is_free: bool,
    pub title: String,
    pub subtitle: Option<String>,
    pub tag: Option<ContextItemTag>,
    pub count: u32,
    pub tokens: u64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One cell in a fixed-size waffle grid representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaffleCell {
    pub category: Option<ContextMapCategory>,
}

/// Estimates token count for mixed ASCII / CJK text.
///
/// English/code averages ~4 UTF-8 bytes per token; CJK characters average ~1.4
/// characters (~4.2 UTF-8 bytes) per token, so counting ASCII bytes at 0.25 and
/// non-ASCII scalar values at 0.7 gives a solid bilingual estimate without a
/// heavyweight BPE tokenizer.
pub fn estimate_text_tokens(text: &str) -> u64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let mut ascii_bytes: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    for ch in trimmed.chars() {
        if ch.is_ascii() {
            ascii_bytes += 1;
        } else {
            non_ascii_chars += 1;
        }
    }
    // ascii_bytes / 4 + non_ascii_chars * 7 / 10 (rounded up, min 1).
    let scaled = ascii_bytes * 25 + non_ascii_chars * 70;
    scaled.div_ceil(100).max(1)
}

fn estimate_raw_input_tokens(ext: Option<&AgentEventRawExtension>) -> u64 {
    let Some(ext) = ext else {
        return 0;
    };
    ext.raw_input
        .as_deref()
        .map(estimate_text_tokens)
        .unwrap_or(0)
}

fn estimate_raw_output_tokens(ext: Option<&AgentEventRawExtension>) -> u64 {
    let Some(ext) = ext else {
        return 0;
    };
    let mut total = ext
        .raw_output
        .as_ref()
        .map(|out| estimate_text_tokens(&out.text))
        .unwrap_or(0);
    for block in &ext.content_blocks {
        total = total.saturating_add(estimate_text_tokens(&block.summary));
    }
    total
}

/// Classifies a tool name into `(display_name, tag)`.
fn classify_tool_name(raw_name: &str) -> (String, ContextItemTag) {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return ("tool".to_string(), ContextItemTag::Tool);
    }
    if let Some(rest) = trimmed.strip_prefix("mcp__") {
        let server = rest.split("__").next().unwrap_or(rest).trim();
        let label = if server.is_empty() { trimmed } else { server };
        return (label.to_string(), ContextItemTag::Mcp);
    }
    if let Some((prefix, _)) = trimmed.split_once(':')
        && !prefix.is_empty()
        && !prefix.contains('/')
    {
        return (prefix.to_string(), ContextItemTag::Mcp);
    }
    if trimmed.starts_with("vibex_") {
        return ("Agent-delegation".to_string(), ContextItemTag::Mcp);
    }
    if trimmed.starts_with("browser_") {
        return ("Embedded-browser".to_string(), ContextItemTag::Mcp);
    }
    if trimmed.starts_with("computer_") {
        return ("Computer-use".to_string(), ContextItemTag::Mcp);
    }
    (trimmed.to_string(), ContextItemTag::Tool)
}

fn extract_command_label(command: &str) -> String {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return "shell".to_string();
    }
    let first = trimmed.split_whitespace().next().unwrap_or("shell");
    let base = first.rsplit('/').next().unwrap_or(first);
    if base.is_empty() {
        "shell".to_string()
    } else {
        base.to_string()
    }
}

fn normalize_file_display_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return "file".to_string();
    }
    // Trim leading absolute home/repo prefixes to keep at most the last 3 path segments.
    let segments: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() <= 3 {
        segments.join("/")
    } else {
        segments[segments.len() - 3..].join("/")
    }
}

#[derive(Default)]
struct AggregatedItem {
    name: String,
    category: Option<ContextMapCategory>,
    tag: Option<ContextItemTag>,
    tokens: u64,
    count: u32,
}

fn add_item(
    buckets: &mut BTreeMap<(ContextMapCategory, String), AggregatedItem>,
    category: ContextMapCategory,
    key: String,
    name: String,
    tag: ContextItemTag,
    tokens: u64,
    count_delta: u32,
) {
    if tokens == 0 && count_delta == 0 {
        return;
    }
    let entry = buckets.entry((category, key)).or_default();
    if entry.name.is_empty() {
        entry.name = name;
        entry.category = Some(category);
        entry.tag = Some(tag);
    }
    entry.tokens = entry.tokens.saturating_add(tokens);
    entry.count = entry.count.saturating_add(count_delta);
}

/// Builds a calibrated [`SessionContextMap`] from the active session's timeline
/// items and latest [`AgentTokenUsage`] snapshot.
pub fn build_session_context_map(
    items: &[TimelineItem],
    token_usage: Option<&AgentTokenUsage>,
) -> SessionContextMap {
    // Locate the latest context compaction boundary so pre-compaction history is
    // rolled into a compact summary rather than double-counted as raw history.
    let compaction_index = items.iter().rposition(|item| {
        matches!(
            &item.payload,
            TimelinePayload::SystemNotice(notice) if notice.is_context_compaction()
        )
    });
    let compacted = compaction_index.is_some();
    let active_items = match compaction_index {
        Some(idx) => &items[idx + 1..],
        None => items,
    };

    // Deduplicate foldable repeated updates (keep the latest item per operation)
    // and track which correlations have a final AgentMessage so streaming deltas
    // are not double-counted.
    let mut latest_foldable_index: HashMap<String, usize> = HashMap::new();
    let mut final_agent_correlations: HashSet<String> = HashSet::new();
    for (idx, item) in active_items.iter().enumerate() {
        if let TimelinePayload::AgentMessage(msg) = &item.payload
            && msg.is_final
            && let Some(corr) = &item.correlation_id
        {
            final_agent_correlations.insert(corr.as_str().to_string());
        }
        if item.kind.folds_repeated_updates()
            && let Some(fold_key) = foldable_dedup_key(item)
        {
            latest_foldable_index.insert(fold_key, idx);
        }
    }

    let mut buckets: BTreeMap<(ContextMapCategory, String), AggregatedItem> = BTreeMap::new();
    let mut turn_count: u32 = 0;
    let mut tool_call_count: u32 = 0;
    let mut reasoning_tokens_from_timeline: u64 = 0;

    if compacted {
        add_item(
            &mut buckets,
            ContextMapCategory::System,
            "compacted".to_string(),
            "Compacted summary".to_string(),
            ContextItemTag::Compacted,
            600,
            1,
        );
    }

    for (idx, item) in active_items.iter().enumerate() {
        if item.kind.folds_repeated_updates()
            && let Some(fold_key) = foldable_dedup_key(item)
            && latest_foldable_index.get(&fold_key).copied() != Some(idx)
        {
            continue;
        }

        match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                turn_count = turn_count.saturating_add(1);
                let text_tokens = estimate_text_tokens(&msg.text);
                if text_tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::Conversation,
                        format!("turn:{turn_count:04}"),
                        turn_count.to_string(),
                        ContextItemTag::Turn,
                        text_tokens,
                        1,
                    );
                }
                for (att_idx, att) in msg.attachments.iter().enumerate() {
                    let is_image = att.mime_type.as_deref().is_some_and(|m| {
                        m.trim()
                            .as_bytes()
                            .get(..6)
                            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"image/"))
                    }) || att
                        .uri
                        .as_deref()
                        .is_some_and(vibex_core::is_data_image_uri);
                    let (tag, est_tokens) = if is_image {
                        (ContextItemTag::Image, 1_200)
                    } else {
                        (
                            ContextItemTag::Attachment,
                            estimate_text_tokens(att.display_label()).max(160),
                        )
                    };
                    let label = normalize_file_display_path(att.display_label());
                    add_item(
                        &mut buckets,
                        ContextMapCategory::Files,
                        format!("att:{turn_count}:{att_idx}:{label}"),
                        label,
                        tag,
                        est_tokens,
                        1,
                    );
                }
            }
            TimelinePayload::AgentMessage(msg) => {
                let current_turn = turn_count.max(1);
                let tokens = estimate_text_tokens(&msg.text);
                if tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::Conversation,
                        format!("turn:{current_turn:04}"),
                        current_turn.to_string(),
                        ContextItemTag::Turn,
                        tokens,
                        0,
                    );
                }
            }
            TimelinePayload::AgentMessageDelta(delta) => {
                let has_final = item
                    .correlation_id
                    .as_ref()
                    .is_some_and(|c| final_agent_correlations.contains(c.as_str()));
                if !has_final {
                    let current_turn = turn_count.max(1);
                    let tokens = estimate_text_tokens(&delta.text_delta);
                    if tokens > 0 {
                        add_item(
                            &mut buckets,
                            ContextMapCategory::Conversation,
                            format!("turn:{current_turn:04}"),
                            current_turn.to_string(),
                            ContextItemTag::Turn,
                            tokens,
                            0,
                        );
                    }
                }
            }
            TimelinePayload::Reasoning(reasoning) => {
                let tokens = estimate_text_tokens(&reasoning.text);
                if tokens > 0 {
                    reasoning_tokens_from_timeline =
                        reasoning_tokens_from_timeline.saturating_add(tokens);
                    let current_turn = turn_count.max(1);
                    add_item(
                        &mut buckets,
                        ContextMapCategory::Reasoning,
                        format!("reasoning:{current_turn:04}"),
                        current_turn.to_string(),
                        ContextItemTag::Thought,
                        tokens,
                        1,
                    );
                }
            }
            TimelinePayload::ToolCall(tool) => {
                tool_call_count = tool_call_count.saturating_add(1);
                let (name, tag) = classify_tool_name(&tool.tool_name);
                let input_tokens = estimate_raw_input_tokens(tool.raw_extension.as_ref())
                    .max(
                        tool.input_summary
                            .as_deref()
                            .map(estimate_text_tokens)
                            .unwrap_or(0),
                    )
                    .max(estimate_text_tokens(&tool.summary))
                    .max(24);
                add_item(
                    &mut buckets,
                    ContextMapCategory::Tools,
                    format!("tool:{name}"),
                    name.clone(),
                    tag,
                    input_tokens,
                    1,
                );

                let output_tokens = estimate_raw_output_tokens(tool.raw_extension.as_ref()).max(
                    tool.output_summary
                        .as_deref()
                        .map(estimate_text_tokens)
                        .unwrap_or(0),
                );
                if output_tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::ToolResults,
                        format!("result:{name}"),
                        name,
                        ContextItemTag::Result,
                        output_tokens,
                        1,
                    );
                }
            }
            TimelinePayload::Command(cmd) => {
                tool_call_count = tool_call_count.saturating_add(1);
                let label = extract_command_label(&cmd.command);
                let input_tokens = estimate_text_tokens(&cmd.command)
                    .max(estimate_raw_input_tokens(cmd.raw_extension.as_ref()))
                    .max(16);
                add_item(
                    &mut buckets,
                    ContextMapCategory::Tools,
                    format!("cmd:{label}"),
                    label.clone(),
                    ContextItemTag::Shell,
                    input_tokens,
                    1,
                );

                let output_tokens = estimate_raw_output_tokens(cmd.raw_extension.as_ref()).max(
                    cmd.output_summary
                        .as_deref()
                        .map(estimate_text_tokens)
                        .unwrap_or(0),
                );
                if output_tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::ToolResults,
                        format!("cmd_out:{label}"),
                        label,
                        ContextItemTag::Result,
                        output_tokens,
                        1,
                    );
                }
            }
            TimelinePayload::FileOperation(file) => {
                tool_call_count = tool_call_count.saturating_add(1);
                let path_label = normalize_file_display_path(&file.path);
                let tag = match file.operation {
                    FileOperationKind::Read => ContextItemTag::Read,
                    FileOperationKind::Write => ContextItemTag::Write,
                    FileOperationKind::Edit | FileOperationKind::Move => ContextItemTag::Edit,
                    FileOperationKind::Delete => ContextItemTag::Delete,
                };
                let patch_tokens = file
                    .patch
                    .as_ref()
                    .map(|p| estimate_text_tokens(&p.text))
                    .unwrap_or(0);
                let diff_tokens = file
                    .old_text
                    .as_deref()
                    .map(estimate_text_tokens)
                    .unwrap_or(0)
                    .saturating_add(
                        file.new_text
                            .as_deref()
                            .map(estimate_text_tokens)
                            .unwrap_or(0),
                    );
                let raw_tokens = estimate_raw_output_tokens(file.raw_extension.as_ref())
                    .saturating_add(estimate_raw_input_tokens(file.raw_extension.as_ref()));
                let summary_tokens = estimate_text_tokens(&file.summary);
                let tokens = patch_tokens
                    .max(diff_tokens)
                    .max(raw_tokens)
                    .max(summary_tokens)
                    .max(40);
                add_item(
                    &mut buckets,
                    ContextMapCategory::Files,
                    format!("file:{path_label}"),
                    path_label,
                    tag,
                    tokens,
                    1,
                );
            }
            TimelinePayload::WebSearch(search) => {
                tool_call_count = tool_call_count.saturating_add(1);
                let query_tokens = estimate_text_tokens(&search.query).max(16);
                add_item(
                    &mut buckets,
                    ContextMapCategory::Tools,
                    "web_search".to_string(),
                    "Web Search".to_string(),
                    ContextItemTag::Search,
                    query_tokens,
                    1,
                );
                let result_tokens = estimate_raw_output_tokens(search.raw_extension.as_ref()).max(
                    search
                        .result_summary
                        .as_deref()
                        .map(estimate_text_tokens)
                        .unwrap_or(0),
                );
                if result_tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::ToolResults,
                        "web_search_result".to_string(),
                        "Web Search".to_string(),
                        ContextItemTag::Result,
                        result_tokens,
                        1,
                    );
                }
            }
            TimelinePayload::Plan(plan) => {
                let mut text = plan.title.clone();
                for step in &plan.steps {
                    text.push(' ');
                    text.push_str(&step.title);
                }
                let tokens = estimate_text_tokens(&text);
                if tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::System,
                        "plan".to_string(),
                        "Plan".to_string(),
                        ContextItemTag::System,
                        tokens,
                        1,
                    );
                }
            }
            TimelinePayload::TodoUpdate(todo) => {
                let mut text = todo.title.clone();
                for step in &todo.items {
                    text.push(' ');
                    text.push_str(&step.title);
                }
                let tokens = estimate_text_tokens(&text);
                if tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::System,
                        "todo".to_string(),
                        "Todo".to_string(),
                        ContextItemTag::System,
                        tokens,
                        1,
                    );
                }
            }
            TimelinePayload::Collaboration(collab) => {
                let label = collab
                    .agent_label
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Subagent".to_string());
                let tokens = estimate_text_tokens(&collab.summary)
                    .max(estimate_raw_output_tokens(collab.raw_extension.as_ref()))
                    .max(32);
                add_item(
                    &mut buckets,
                    ContextMapCategory::Tools,
                    format!("collab:{label}"),
                    label,
                    ContextItemTag::Mcp,
                    tokens,
                    1,
                );
            }
            TimelinePayload::ImageGeneration(img) => {
                let tokens = estimate_text_tokens(&img.summary).max(600);
                add_item(
                    &mut buckets,
                    ContextMapCategory::Files,
                    "generated_image".to_string(),
                    "Generated image".to_string(),
                    ContextItemTag::Image,
                    tokens,
                    1,
                );
            }
            TimelinePayload::SystemNotice(notice)
                if !notice.is_runtime_startup()
                    && !item.provider_correlation_id.as_deref().is_some_and(|id| {
                        id.starts_with(vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX)
                            || id.starts_with(vibex_core::BOT_NOOP_CORRELATION_PREFIX)
                    }) =>
            {
                let tokens = estimate_text_tokens(&notice.message);
                if tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::System,
                        "notices".to_string(),
                        "System notices".to_string(),
                        ContextItemTag::System,
                        tokens,
                        1,
                    );
                }
            }
            TimelinePayload::GitNotice(notice) => {
                let tokens = estimate_text_tokens(&notice.summary);
                if tokens > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::System,
                        "git_notice".to_string(),
                        "Git context".to_string(),
                        ContextItemTag::System,
                        tokens,
                        1,
                    );
                }
            }
            TimelinePayload::SystemNotice(_)
            | TimelinePayload::Goal(_)
            | TimelinePayload::PermissionRequest(_)
            | TimelinePayload::PermissionResolution(_)
            | TimelinePayload::ElicitationRequest(_)
            | TimelinePayload::ElicitationResolution(_)
            | TimelinePayload::UiSurface(_)
            | TimelinePayload::UiSurfaceAction(_)
            | TimelinePayload::Retry(_)
            | TimelinePayload::Error(_) => {}
        }
    }

    // Reconcile against authoritative AgentTokenUsage when reported.
    let reported_used = token_usage
        .and_then(|u| u.context_window_used_tokens)
        .filter(|&v| v > 0);
    let window_size_tokens = token_usage
        .and_then(|u| u.context_window_size_tokens)
        .filter(|&v| v > 0);
    let reported_thought = token_usage
        .and_then(|u| u.thought_tokens)
        .filter(|&v| v > 0);

    let mut local_total: u64 = buckets.values().map(|item| item.tokens).sum();

    let (used_tokens, calibrated) = match reported_used {
        Some(authoritative_used) => {
            if authoritative_used > local_total {
                let mut overhead = authoritative_used - local_total;
                // Surface adapter-reported thought tokens if the timeline did not
                // expose explicit reasoning text.
                if reasoning_tokens_from_timeline == 0
                    && let Some(thought) = reported_thought
                {
                    let thought_alloc = thought.min(overhead);
                    if thought_alloc > 0 {
                        add_item(
                            &mut buckets,
                            ContextMapCategory::Reasoning,
                            "reported_thought".to_string(),
                            "Model reasoning".to_string(),
                            ContextItemTag::Thought,
                            thought_alloc,
                            1,
                        );
                        overhead -= thought_alloc;
                    }
                }
                if overhead > 0 {
                    add_item(
                        &mut buckets,
                        ContextMapCategory::System,
                        "prompt_baseline".to_string(),
                        "System prompt & tools".to_string(),
                        ContextItemTag::System,
                        overhead,
                        1,
                    );
                }
            } else if local_total > authoritative_used && local_total > 0 {
                // Proportionally scale local estimates so the sum matches the
                // authoritative reported context usage without losing ratios.
                let scale = authoritative_used as f64 / local_total as f64;
                let mut assigned: u64 = 0;
                let mut keys_by_rem: Vec<((ContextMapCategory, String), f64)> =
                    Vec::with_capacity(buckets.len());
                for (key, item) in buckets.iter_mut() {
                    let exact = item.tokens as f64 * scale;
                    let floored = exact.floor() as u64;
                    item.tokens = floored;
                    assigned = assigned.saturating_add(floored);
                    keys_by_rem.push((key.clone(), exact - floored as f64));
                }
                keys_by_rem.sort_by(|a, b| {
                    b.1.partial_cmp(&a.1)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.0.cmp(&b.0))
                });
                let mut remainder = authoritative_used.saturating_sub(assigned);
                for (key, _) in keys_by_rem {
                    if remainder == 0 {
                        break;
                    }
                    if let Some(item) = buckets.get_mut(&key) {
                        item.tokens += 1;
                        remainder -= 1;
                    }
                }
            }
            local_total = buckets.values().map(|item| item.tokens).sum();
            (local_total.max(authoritative_used), true)
        }
        None => (local_total, false),
    };

    let free_tokens = window_size_tokens.map(|limit| limit.saturating_sub(used_tokens));

    // Cache hit diagnostics from live usage snapshot.
    let (cache_read_tokens, uncached_input_tokens, cache_hit_ratio) = if let Some(u) = token_usage {
        let raw_input = u.input_tokens.unwrap_or(0);
        let cache_read = u.cached_read_tokens.unwrap_or(0);
        let uncached = crate::usage::uncached_input_tokens_without_cache_double_count(
            raw_input,
            cache_read,
            u.cached_write_tokens.unwrap_or(0),
            u.output_tokens.unwrap_or(0),
            u.total_tokens,
        );
        let denom = uncached.saturating_add(cache_read);
        if u.cached_read_tokens.is_some() && denom > 0 {
            let ratio = (cache_read as f64 / denom as f64).clamp(0.0, 1.0);
            (Some(cache_read), Some(uncached), Some(ratio))
        } else {
            (None, None, None)
        }
    } else {
        (None, None, None)
    };

    // Assemble non-empty category partitions in canonical order.
    let mut parts = Vec::new();
    for category in ContextMapCategory::ALL {
        let mut cat_items: Vec<ContextMapItem> = buckets
            .iter()
            .filter(|((cat, _), item)| *cat == category && item.tokens > 0)
            .map(|((_, key), item)| ContextMapItem {
                key: key.clone(),
                name: item.name.clone(),
                category,
                tag: item.tag.unwrap_or(ContextItemTag::System),
                tokens: item.tokens,
                count: item.count,
            })
            .collect();
        if cat_items.is_empty() {
            continue;
        }
        cat_items.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
        let tokens = cat_items.iter().map(|i| i.tokens).sum();
        parts.push(ContextMapPart {
            category,
            tokens,
            items: cat_items,
        });
    }

    SessionContextMap {
        used_tokens,
        window_size_tokens,
        free_tokens,
        calibrated,
        compacted,
        cache_read_tokens,
        uncached_input_tokens,
        cache_hit_ratio,
        turn_count,
        tool_call_count,
        parts,
    }
}

fn foldable_dedup_key(item: &TimelineItem) -> Option<String> {
    match &item.payload {
        TimelinePayload::ToolCall(tool) if !tool.tool_call_id.is_empty() => {
            Some(format!("tc:{}", tool.tool_call_id))
        }
        _ => item
            .correlation_id
            .as_ref()
            .map(|corr| format!("{:?}:{}", item.kind, corr.as_str())),
    }
}

// ============================================================================
// Squarified Treemap Layout Engine
// ============================================================================

#[derive(Clone)]
struct WeightedNode<T> {
    weight: f32,
    payload: T,
}

#[derive(Clone)]
struct LaidRect<T> {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    payload: T,
}

/// Bruls–Huizing–van Wijk squarified treemap subdivision.
fn squarify<T: Clone>(
    items: &[WeightedNode<T>],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Vec<LaidRect<T>> {
    if items.is_empty() || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let mut sorted: Vec<WeightedNode<T>> = items
        .iter()
        .filter(|item| item.weight.is_finite() && item.weight > 0.0)
        .cloned()
        .collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by(|a, b| {
        b.weight
            .partial_cmp(&a.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let total_weight: f32 = sorted.iter().map(|i| i.weight).sum();
    if total_weight <= 0.0 {
        return Vec::new();
    }
    let scale = (w * h) / total_weight;
    let mut areas: Vec<(f32, T)> = sorted
        .into_iter()
        .map(|node| (node.weight * scale, node.payload))
        .collect();

    let mut out = Vec::with_capacity(areas.len());
    let mut rx = x;
    let mut ry = y;
    let mut rw = w;
    let mut rh = h;

    while !areas.is_empty() && rw > 0.0 && rh > 0.0 {
        let short_side = rw.min(rh);
        let mut row_end = 1usize;
        let mut row_sum = areas[0].0;
        let mut best_worst = worst_aspect(row_sum, areas[0].0, areas[0].0, short_side);

        while row_end < areas.len() {
            let next_area = areas[row_end].0;
            let cand_sum = row_sum + next_area;
            let cand_min = areas[row_end].0; // sorted descending
            let cand_max = areas[0].0;
            let cand_worst = worst_aspect(cand_sum, cand_max, cand_min, short_side);
            if cand_worst <= best_worst {
                row_sum = cand_sum;
                best_worst = cand_worst;
                row_end += 1;
            } else {
                break;
            }
        }

        // Lay out row `areas[0..row_end]` along the short side.
        if rw >= rh {
            let strip_w = if rh > 0.0 {
                (row_sum / rh).min(rw)
            } else {
                0.0
            };
            let mut cy = ry;
            for (area, payload) in areas.drain(0..row_end) {
                let item_h = if strip_w > 0.0 {
                    (area / strip_w).min(ry + rh - cy).max(0.0)
                } else {
                    0.0
                };
                out.push(LaidRect {
                    x: rx,
                    y: cy,
                    w: strip_w,
                    h: item_h,
                    payload,
                });
                cy += item_h;
            }
            rx += strip_w;
            rw = (rw - strip_w).max(0.0);
        } else {
            let strip_h = if rw > 0.0 {
                (row_sum / rw).min(rh)
            } else {
                0.0
            };
            let mut cx = rx;
            for (area, payload) in areas.drain(0..row_end) {
                let item_w = if strip_h > 0.0 {
                    (area / strip_h).min(rx + rw - cx).max(0.0)
                } else {
                    0.0
                };
                out.push(LaidRect {
                    x: cx,
                    y: ry,
                    w: item_w,
                    h: strip_h,
                    payload,
                });
                cx += item_w;
            }
            ry += strip_h;
            rh = (rh - strip_h).max(0.0);
        }
    }

    out
}

fn worst_aspect(sum: f32, max_area: f32, min_area: f32, side: f32) -> f32 {
    if sum <= 0.0 || side <= 0.0 || min_area <= 0.0 {
        return f32::INFINITY;
    }
    let s2 = sum * sum;
    let w2 = side * side;
    ((w2 * max_area) / s2).max(s2 / (w2 * min_area))
}

fn apply_area_floor<T: Clone>(
    nodes: &[WeightedNode<T>],
    total_area: f32,
    floor_px2: f32,
) -> Vec<WeightedNode<T>> {
    let sum: f32 = nodes.iter().map(|n| n.weight).sum();
    if sum <= 0.0 || total_area <= 0.0 {
        return nodes.to_vec();
    }
    let lo = (sum * floor_px2) / total_area.max(1.0);
    nodes
        .iter()
        .map(|n| WeightedNode {
            weight: n.weight.max(lo),
            payload: n.payload.clone(),
        })
        .collect()
}

/// Configuration knobs for treemap layout (mini inline strip vs full inspector map).
#[derive(Debug, Clone, Copy)]
pub struct TreemapLayoutOptions {
    pub width: f32,
    pub height: f32,
    pub min_part_side: f32,
    pub min_subtile_side: f32,
    pub min_subtile_area: f32,
    pub floor_area: f32,
    pub max_subtiles_per_part: usize,
    pub allow_subtiles: bool,
}

impl TreemapLayoutOptions {
    pub fn full(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            min_part_side: 16.0,
            min_subtile_side: 14.0,
            min_subtile_area: 1_250.0,
            floor_area: 520.0,
            max_subtiles_per_part: 8,
            allow_subtiles: true,
        }
    }

    pub fn mini(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            min_part_side: 10.0,
            min_subtile_side: 12.0,
            min_subtile_area: 1_800.0,
            floor_area: 260.0,
            max_subtiles_per_part: 3,
            allow_subtiles: false,
        }
    }
}

/// Computes all visual tiles for the context window treemap.
pub fn layout_context_treemap(
    map: &SessionContextMap,
    opts: TreemapLayoutOptions,
) -> Vec<TreemapTile> {
    let width = opts.width.max(1.0);
    let height = opts.height.max(1.0);
    let scale = map
        .window_size_tokens
        .unwrap_or(map.used_tokens)
        .max(map.used_tokens)
        .max(1);

    let has_free = map.used_tokens < scale;
    let used_width = if map.used_tokens == 0 || map.parts.is_empty() {
        0.0
    } else if has_free {
        let ratio = (map.used_tokens as f64 / scale as f64).clamp(0.0, 1.0);
        // Gentle power curve so low-fill 1M windows still have readable used tiles
        // while keeping a prominent Free space block on the right.
        let curved = (ratio.powf(0.35) as f32) * width;
        let min_used = (width * 0.24).min(72.0);
        let max_used = (width - 64.0).max(min_used);
        curved.clamp(min_used, max_used)
    } else {
        width
    };

    let mut tiles = Vec::new();

    if used_width > 0.0 && !map.parts.is_empty() {
        let used_area = used_width * height;
        let raw_parts: Vec<WeightedNode<&ContextMapPart>> = map
            .parts
            .iter()
            .filter(|part| part.tokens > 0)
            .map(|part| WeightedNode {
                weight: part.tokens as f32,
                payload: part,
            })
            .collect();
        let mut weighted = apply_area_floor(&raw_parts, used_area, opts.floor_area);
        let mut part_rects = squarify(&weighted, 0.0, 0.0, used_width, height);

        // Iteratively boost overly thin category strips so every active category stays
        // hoverable and visually distinct.
        for _ in 0..6 {
            let mut adjusted = false;
            for rect in &part_rects {
                let min_side = rect.w.min(rect.h);
                if min_side < opts.min_part_side {
                    let boost = (opts.min_part_side / min_side.max(1.0)) * 1.08;
                    if let Some(node) = weighted
                        .iter_mut()
                        .find(|n| n.payload.category == rect.payload.category)
                    {
                        node.weight *= boost;
                        adjusted = true;
                    }
                }
            }
            if !adjusted {
                break;
            }
            part_rects = squarify(&weighted, 0.0, 0.0, used_width, height);
        }

        for rect in part_rects {
            let part = rect.payload;
            let area = rect.w * rect.h;
            let items: Vec<&ContextMapItem> =
                part.items.iter().filter(|it| it.tokens > 0).collect();

            if !opts.allow_subtiles || items.len() <= 1 || area < opts.min_subtile_area * 1.8 {
                let single = match items.as_slice() {
                    [only] => Some(*only),
                    _ => None,
                };
                tiles.push(TreemapTile {
                    key: format!("part:{:?}", part.category),
                    category: Some(part.category),
                    is_free: false,
                    title: single
                        .map(|it| it.name.clone())
                        .unwrap_or_else(|| format!("{:?}", part.category)),
                    subtitle: None,
                    tag: single.map(|it| it.tag),
                    count: single.map(|it| it.count).unwrap_or(items.len() as u32),
                    tokens: part.tokens,
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h,
                });
                continue;
            }

            let part_sum: u64 = items.iter().map(|i| i.tokens).sum::<u64>().max(1);
            let mut kept: Vec<&ContextMapItem> = Vec::new();
            let mut rest: Vec<&ContextMapItem> = Vec::new();
            for item in &items {
                let item_area = (item.tokens as f32 / part_sum as f32) * area;
                if kept.len() < opts.max_subtiles_per_part && item_area >= opts.min_subtile_area {
                    kept.push(item);
                } else {
                    rest.push(item);
                }
            }

            enum SubSlot<'a> {
                Single(&'a ContextMapItem),
                Rest(Vec<&'a ContextMapItem>),
            }

            impl Clone for SubSlot<'_> {
                fn clone(&self) -> Self {
                    match self {
                        Self::Single(item) => Self::Single(item),
                        Self::Rest(items) => Self::Rest(items.clone()),
                    }
                }
            }

            let mut sub_nodes: Vec<WeightedNode<SubSlot<'_>>> = kept
                .into_iter()
                .map(|item| WeightedNode {
                    weight: item.tokens as f32,
                    payload: SubSlot::Single(item),
                })
                .collect();

            if rest.len() == 1 && sub_nodes.is_empty() {
                sub_nodes.push(WeightedNode {
                    weight: rest[0].tokens as f32,
                    payload: SubSlot::Single(rest[0]),
                });
            } else if !rest.is_empty() {
                let rest_tokens: u64 = rest.iter().map(|i| i.tokens).sum();
                sub_nodes.push(WeightedNode {
                    weight: rest_tokens as f32,
                    payload: SubSlot::Rest(rest),
                });
            }

            let floored_sub = apply_area_floor(&sub_nodes, area, opts.floor_area * 0.7);
            let laid = squarify(&floored_sub, rect.x, rect.y, rect.w, rect.h);
            if laid.is_empty() || laid.iter().any(|q| q.w.min(q.h) < opts.min_subtile_side) {
                tiles.push(TreemapTile {
                    key: format!("part:{:?}", part.category),
                    category: Some(part.category),
                    is_free: false,
                    title: format!("{:?}", part.category),
                    subtitle: None,
                    tag: None,
                    count: items.len() as u32,
                    tokens: part.tokens,
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h,
                });
                continue;
            }

            for sub in laid {
                match sub.payload {
                    SubSlot::Single(item) => {
                        tiles.push(TreemapTile {
                            key: format!("item:{:?}:{}", part.category, item.key),
                            category: Some(part.category),
                            is_free: false,
                            title: item.name.clone(),
                            subtitle: None,
                            tag: Some(item.tag),
                            count: item.count,
                            tokens: item.tokens,
                            x: sub.x,
                            y: sub.y,
                            w: sub.w,
                            h: sub.h,
                        });
                    }
                    SubSlot::Rest(group) => {
                        let group_tokens: u64 = group.iter().map(|i| i.tokens).sum();
                        tiles.push(TreemapTile {
                            key: format!("rest:{:?}", part.category),
                            category: Some(part.category),
                            is_free: false,
                            title: group.len().to_string(),
                            subtitle: None,
                            tag: Some(ContextItemTag::More),
                            count: group.len() as u32,
                            tokens: group_tokens,
                            x: sub.x,
                            y: sub.y,
                            w: sub.w,
                            h: sub.h,
                        });
                    }
                }
            }
        }
    }

    if has_free && (width - used_width) > 1.0 {
        tiles.push(TreemapTile {
            key: "free".to_string(),
            category: None,
            is_free: true,
            title: "Free".to_string(),
            subtitle: None,
            tag: None,
            count: 0,
            tokens: scale.saturating_sub(map.used_tokens),
            x: used_width,
            y: 0.0,
            w: (width - used_width).max(0.0),
            h: height,
        });
    }

    tiles
}

/// Computes a fixed-size waffle grid (`cell_count` cells, e.g. 100 = 20×5) using
/// largest-remainder rounding so every non-empty category receives at least 1 cell.
pub fn layout_context_waffle(map: &SessionContextMap, cell_count: usize) -> Vec<WaffleCell> {
    if cell_count == 0 {
        return Vec::new();
    }
    let scale = map
        .window_size_tokens
        .unwrap_or(map.used_tokens)
        .max(map.used_tokens)
        .max(1);
    let active_parts: Vec<&ContextMapPart> = map.parts.iter().filter(|p| p.tokens > 0).collect();
    if active_parts.is_empty() || map.used_tokens == 0 {
        return vec![WaffleCell { category: None }; cell_count];
    }

    let raw_used_cells =
        ((map.used_tokens as f64 / scale as f64) * cell_count as f64).round() as usize;
    let used_cells = raw_used_cells
        .max(active_parts.len().min(cell_count))
        .min(cell_count);

    let sum: f64 = active_parts
        .iter()
        .map(|p| p.tokens as f64)
        .sum::<f64>()
        .max(1.0);
    let exact: Vec<f64> = active_parts
        .iter()
        .map(|p| (p.tokens as f64 / sum) * used_cells as f64)
        .collect();
    let mut counts: Vec<usize> = exact.iter().map(|&v| (v.floor() as usize).max(1)).collect();

    let mut current: usize = counts.iter().sum();
    if current < used_cells {
        let mut order: Vec<(usize, f64)> = exact
            .iter()
            .enumerate()
            .map(|(idx, &v)| (idx, v - v.floor()))
            .collect();
        order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut cursor = 0usize;
        while current < used_cells && !order.is_empty() {
            let idx = order[cursor % order.len()].0;
            counts[idx] += 1;
            current += 1;
            cursor += 1;
        }
    } else if current > used_cells {
        // Trim from largest counts above 1 first.
        while current > used_cells {
            if let Some((idx, _)) = counts
                .iter()
                .enumerate()
                .filter(|(_, c)| **c > 1)
                .max_by_key(|(_, c)| **c)
            {
                counts[idx] -= 1;
                current -= 1;
            } else {
                break;
            }
        }
    }

    let mut cells = Vec::with_capacity(cell_count);
    for (part, count) in active_parts.iter().zip(counts) {
        for _ in 0..count {
            if cells.len() < cell_count {
                cells.push(WaffleCell {
                    category: Some(part.category),
                });
            }
        }
    }
    while cells.len() < cell_count {
        cells.push(WaffleCell { category: None });
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentMessageDeltaPayload, AgentMessagePayload, CommandPayload, CommandStatus,
        CorrelationId, FileOperationPayload, MessageAttachment, ReasoningPayload,
        SystemNoticeLevel, SystemNoticePayload, TimelineItemId, TimelinePayloadDepth,
        TimelineRedactionState, TimelineSource, ToolCallPayload, ToolCallStatus,
        UserMessagePayload, VibexSessionId,
    };

    fn make_item(seq: i64, corr: Option<&str>, payload: TimelinePayload) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::parse("session_test_1").expect("valid test session id"),
            sequence: seq,
            timestamp_ms: seq * 1_000,
            source: TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: corr
                .map(|c| CorrelationId::parse(format!("correlation_{c}")).expect("valid corr id")),
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload,
        }
    }

    #[test]
    fn estimates_mixed_ascii_and_cjk_tokens() {
        assert_eq!(estimate_text_tokens(""), 0);
        assert_eq!(estimate_text_tokens("   "), 0);
        assert_eq!(estimate_text_tokens("hello world!"), 3);
        assert!(estimate_text_tokens("上下文窗口地图统计") >= 5);
    }

    #[test]
    fn builds_calibrated_context_map_with_dedup_and_compaction() {
        let items = vec![
            // Pre-compaction turn (should collapse into Compacted summary)
            make_item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "old prompt ".repeat(200),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                None,
                TimelinePayload::SystemNotice(SystemNoticePayload {
                    level: SystemNoticeLevel::Info,
                    message: "Context compacted.".to_string(),
                }),
            ),
            // Active turn 1
            make_item(
                3,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect usage charts and attach screenshot".to_string(),
                    attachments: vec![MessageAttachment {
                        label: "screen.png".to_string(),
                        mime_type: Some("image/png".to_string()),
                        uri: None,
                        inline_text_offset: None,
                    }],
                    ..Default::default()
                }),
            ),
            // Foldable tool call: started then completed -> only counted once
            make_item(
                4,
                Some("c-tool-1"),
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tc-1".to_string(),
                    tool_name: "browser_observe".to_string(),
                    status: ToolCallStatus::Started,
                    summary: "opening page".to_string(),
                    input_summary: Some("url=http://localhost".to_string()),
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            make_item(
                5,
                Some("c-tool-1"),
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tc-1".to_string(),
                    tool_name: "browser_observe".to_string(),
                    status: ToolCallStatus::Completed,
                    summary: "observed page".to_string(),
                    input_summary: Some("url=http://localhost".to_string()),
                    output_summary: Some("DOM tree snapshot ".repeat(120)),
                    raw_extension: None,
                }),
            ),
            make_item(
                6,
                Some("c-cmd-1"),
                TimelinePayload::Command(CommandPayload {
                    command: "cargo test -p vibex-desktop".to_string(),
                    cwd: None,
                    status: CommandStatus::Completed,
                    exit_code: Some(0),
                    output_summary: Some("test result: ok. 26 passed ".repeat(40)),
                    raw_extension: None,
                }),
            ),
            make_item(
                7,
                Some("c-file-1"),
                TimelinePayload::FileOperation(FileOperationPayload {
                    operation: FileOperationKind::Edit,
                    path: "/repo/apps/desktop/src/usage.rs".to_string(),
                    summary: "updated layout".to_string(),
                    old_text: Some("old line\n".repeat(40)),
                    new_text: Some("new line\n".repeat(40)),
                    patch: None,
                    raw_extension: None,
                }),
            ),
            make_item(
                8,
                Some("c-msg-1"),
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "analyzing layout constraints ".repeat(30),
                    is_final: true,
                }),
            ),
            // Delta that should be ignored because final message exists for c-msg-1
            make_item(
                9,
                Some("c-msg-1"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "streaming delta ".repeat(50),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            make_item(
                10,
                Some("c-msg-1"),
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Done! Updated the layout and tests.".to_string(),
                    is_final: true,
                }),
            ),
        ];

        let usage = AgentTokenUsage {
            input_tokens: Some(4_000),
            cached_read_tokens: Some(36_000),
            context_window_used_tokens: Some(50_000),
            context_window_size_tokens: Some(1_000_000),
            ..Default::default()
        };

        let map = build_session_context_map(&items, Some(&usage));
        assert!(map.calibrated);
        assert!(map.compacted);
        assert_eq!(map.used_tokens, 50_000);
        assert_eq!(map.window_size_tokens, Some(1_000_000));
        assert_eq!(map.free_tokens, Some(950_000));
        assert_eq!(map.turn_count, 1);
        assert_eq!(map.tool_call_count, 3); // deduplicated tool + command + file op
        assert_eq!(map.uncached_input_tokens, Some(4_000));
        assert_eq!(map.cache_read_tokens, Some(36_000));
        assert!((map.cache_hit_ratio.unwrap() - 0.9).abs() < 0.001);

        let sum_parts: u64 = map.parts.iter().map(|p| p.tokens).sum();
        assert_eq!(sum_parts, 50_000);

        // System part should carry both Compacted summary and System prompt & tools baseline.
        let system = map.part(ContextMapCategory::System).unwrap();
        assert!(
            system
                .items
                .iter()
                .any(|i| i.tag == ContextItemTag::Compacted)
        );
        assert!(system.items.iter().any(|i| i.key == "prompt_baseline"));

        // High cache hit where cached_read >> uncached input (typical Antigravity turn)
        // must preserve uncached_input_tokens instead of saturating to 0 / 100%.
        let high_cache_usage = AgentTokenUsage {
            input_tokens: Some(39_903),
            cached_read_tokens: Some(1_017_401),
            context_window_used_tokens: Some(50_000),
            context_window_size_tokens: Some(1_000_000),
            ..Default::default()
        };
        let high_cache_map = build_session_context_map(&items, Some(&high_cache_usage));
        assert_eq!(high_cache_map.uncached_input_tokens, Some(39_903));
        assert_eq!(high_cache_map.cache_read_tokens, Some(1_017_401));
        let expected_ratio = 1_017_401.0 / (39_903.0 + 1_017_401.0);
        assert!((high_cache_map.cache_hit_ratio.unwrap() - expected_ratio).abs() < 0.0001);

        // Codex inclusive snapshot (exact #141 scenario: 126,900 input incl. 126,321 cached)
        // must normalize to 579 uncached input and ~99.54% cache hit ratio.
        let codex_inclusive = AgentTokenUsage {
            input_tokens: Some(126_900),
            cached_read_tokens: Some(126_321),
            output_tokens: Some(1_000),
            total_tokens: Some(127_900),
            context_window_used_tokens: Some(126_900),
            context_window_size_tokens: Some(258_000),
            ..Default::default()
        };
        let codex_map = build_session_context_map(&items, Some(&codex_inclusive));
        assert_eq!(codex_map.uncached_input_tokens, Some(579));
        assert_eq!(codex_map.cache_read_tokens, Some(126_321));
        assert!((codex_map.cache_hit_ratio.unwrap() - (126_321.0 / 126_900.0)).abs() < 0.0001);

        // Anthropic / Claude exclusive snapshot with total_tokens stays untouched.
        let claude_exclusive = AgentTokenUsage {
            input_tokens: Some(600),
            cached_read_tokens: Some(1_400),
            cached_write_tokens: Some(250),
            output_tokens: Some(90),
            thought_tokens: Some(30),
            total_tokens: Some(2_370),
            ..Default::default()
        };
        let claude_map = build_session_context_map(&items, Some(&claude_exclusive));
        assert_eq!(claude_map.uncached_input_tokens, Some(600));
        assert_eq!(claude_map.cache_read_tokens, Some(1_400));
        assert!((claude_map.cache_hit_ratio.unwrap() - 0.7).abs() < 0.0001);
    }

    #[test]
    fn treemap_and_waffle_layouts_preserve_geometry_and_cell_invariants() {
        let map = SessionContextMap {
            used_tokens: 32_800,
            window_size_tokens: Some(1_000_000),
            free_tokens: Some(967_200),
            calibrated: true,
            compacted: false,
            cache_read_tokens: Some(32_500),
            uncached_input_tokens: Some(300),
            cache_hit_ratio: Some(0.9908),
            turn_count: 2,
            tool_call_count: 20,
            parts: vec![
                ContextMapPart {
                    category: ContextMapCategory::System,
                    tokens: 18_300,
                    items: vec![ContextMapItem {
                        key: "prompt".into(),
                        name: "System prompt & tools".into(),
                        category: ContextMapCategory::System,
                        tag: ContextItemTag::System,
                        tokens: 18_300,
                        count: 1,
                    }],
                },
                ContextMapPart {
                    category: ContextMapCategory::ToolResults,
                    tokens: 6_800,
                    items: vec![
                        ContextMapItem {
                            key: "bash".into(),
                            name: "bash".into(),
                            category: ContextMapCategory::ToolResults,
                            tag: ContextItemTag::Result,
                            tokens: 4_200,
                            count: 12,
                        },
                        ContextMapItem {
                            key: "rg".into(),
                            name: "rg".into(),
                            category: ContextMapCategory::ToolResults,
                            tag: ContextItemTag::Result,
                            tokens: 2_600,
                            count: 6,
                        },
                    ],
                },
                ContextMapPart {
                    category: ContextMapCategory::Files,
                    tokens: 4_000,
                    items: vec![ContextMapItem {
                        key: "usage.rs".into(),
                        name: "apps/desktop/src/usage.rs".into(),
                        category: ContextMapCategory::Files,
                        tag: ContextItemTag::Edit,
                        tokens: 4_000,
                        count: 2,
                    }],
                },
                ContextMapPart {
                    category: ContextMapCategory::Conversation,
                    tokens: 3_700,
                    items: vec![
                        ContextMapItem {
                            key: "turn:1".into(),
                            name: "1".into(),
                            category: ContextMapCategory::Conversation,
                            tag: ContextItemTag::Turn,
                            tokens: 1_400,
                            count: 1,
                        },
                        ContextMapItem {
                            key: "turn:2".into(),
                            name: "2".into(),
                            category: ContextMapCategory::Conversation,
                            tag: ContextItemTag::Turn,
                            tokens: 2_300,
                            count: 1,
                        },
                    ],
                },
            ],
        };

        let tiles = layout_context_treemap(&map, TreemapLayoutOptions::full(436.0, 144.0));
        assert!(tiles.iter().any(|t| t.is_free));
        assert!(tiles.len() >= 5);
        for tile in &tiles {
            assert!(tile.w > 0.0 && tile.h > 0.0);
            assert!(tile.x >= -0.01 && tile.y >= -0.01);
            assert!(tile.x + tile.w <= 436.5);
            assert!(tile.y + tile.h <= 144.5);
        }

        let waffle = layout_context_waffle(&map, 100);
        assert_eq!(waffle.len(), 100);
        for cat in [
            ContextMapCategory::System,
            ContextMapCategory::ToolResults,
            ContextMapCategory::Files,
            ContextMapCategory::Conversation,
        ] {
            assert!(
                waffle.iter().any(|c| c.category == Some(cat)),
                "category {cat:?} should have at least one waffle cell"
            );
        }
        assert!(waffle.iter().any(|c| c.category.is_none()));
    }

    #[test]
    fn treemap_handles_nonzero_part_with_empty_or_zero_token_items() {
        let map = SessionContextMap {
            used_tokens: 4_000,
            window_size_tokens: Some(100_000),
            free_tokens: Some(96_000),
            calibrated: true,
            compacted: false,
            cache_read_tokens: None,
            uncached_input_tokens: None,
            cache_hit_ratio: None,
            turn_count: 1,
            tool_call_count: 0,
            parts: vec![
                ContextMapPart {
                    category: ContextMapCategory::System,
                    tokens: 2_500,
                    items: vec![],
                },
                ContextMapPart {
                    category: ContextMapCategory::Files,
                    tokens: 1_500,
                    items: vec![ContextMapItem {
                        key: "empty".into(),
                        name: "empty.rs".into(),
                        category: ContextMapCategory::Files,
                        tag: ContextItemTag::Read,
                        tokens: 0,
                        count: 1,
                    }],
                },
            ],
        };

        let tiles = layout_context_treemap(&map, TreemapLayoutOptions::full(436.0, 144.0));
        assert!(
            tiles
                .iter()
                .any(|t| t.category == Some(ContextMapCategory::System))
        );
        assert!(
            tiles
                .iter()
                .any(|t| t.category == Some(ContextMapCategory::Files))
        );
    }
}
