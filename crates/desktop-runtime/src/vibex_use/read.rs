use super::*;
use vibex_core::ExecutionResultRange;

pub(super) fn bind_cursor(
    conn: &DbConnection,
    arguments: &serde_json::Value,
    cursor: &mut SessionReadCursor,
) -> VibexResult<()> {
    let session_id = session_reference(&cursor.session_ref)?;
    if let Some(reference) =
        parse_optional_ref(arguments, "executionRef", VibexUseResourceKind::Execution)?
    {
        if cursor
            .execution_ref
            .as_ref()
            .is_some_and(|old| old != &reference)
        {
            return Err(VibexError::validation(
                use_codes::CURSOR_SCOPE_MISMATCH,
                "cursor belongs to another execution",
            ));
        }
        cursor.execution_ref = Some(reference);
    }
    if let Some(reference) = cursor.execution_ref.as_ref() {
        let execution = reference
            .execution_id()
            .map(|id| VibexUseExecutionRepository::get(conn, &id))
            .transpose()?
            .flatten()
            .filter(|execution| execution.session_ref == cursor.session_ref)
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "execution not found",
                )
            })?;
        if !execution.is_settled() {
            return Err(VibexError::conflict(
                "vibex_use_execution_result_pending",
                "this execution has not produced a fixed result yet",
            ));
        }
        let range = execution
            .result_ranges
            .first()
            .cloned()
            .unwrap_or(ExecutionResultRange {
                start_sequence: 1,
                end_sequence: 0,
            });
        if cursor.range.as_ref().is_some_and(|current| {
            current.start_sequence < range.start_sequence
                || current.end_sequence > range.end_sequence
        }) {
            return Err(VibexError::validation(
                use_codes::CURSOR_SCOPE_MISMATCH,
                "cursor exceeds this execution's result range",
            ));
        }
        cursor.range.get_or_insert(range);
    }
    if let Some(reference) =
        parse_optional_ref(arguments, "resourceRef", VibexUseResourceKind::Resource)?
    {
        if cursor
            .resource_ref
            .as_ref()
            .is_some_and(|old| old != &reference)
        {
            return Err(VibexError::validation(
                use_codes::CURSOR_SCOPE_MISMATCH,
                "cursor belongs to another resource",
            ));
        }
        cursor.resource_ref = Some(reference);
    }
    if let Some(reference) = cursor.resource_ref.as_ref() {
        let (source, sequence) = reference
            .resource_location()
            .filter(|(source, _)| source == &session_id)
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::CURSOR_SCOPE_MISMATCH,
                    "resource belongs to another session",
                )
            })?;
        if cursor
            .range
            .as_ref()
            .is_some_and(|range| sequence < range.start_sequence || sequence > range.end_sequence)
        {
            return Err(VibexError::validation(
                use_codes::CURSOR_SCOPE_MISMATCH,
                "resource is outside the requested execution",
            ));
        }
        let _ = source;
        cursor.range = Some(ExecutionResultRange {
            start_sequence: sequence,
            end_sequence: sequence,
        });
    }
    if cursor.snapshot_end_sequence.is_none() {
        cursor.snapshot_end_sequence =
            Some(TimelineRepository::latest_sequence(conn, &session_id)?);
    }
    Ok(())
}

pub(super) fn session_read_page(
    conn: &DbConnection,
    session_ref: &VibexUseRef,
    mut cursor: SessionReadCursor,
    arguments: &serde_json::Value,
) -> VibexResult<SessionReadPage> {
    bind_cursor(conn, arguments, &mut cursor)?;
    let session_id = session_reference(session_ref)?;
    let max_items = bounded_usize(
        arguments,
        "maxItems",
        VIBEX_USE_DEFAULT_READ_ITEMS,
        VIBEX_USE_MAX_READ_ITEMS,
    );
    let max_chars = bounded_usize(
        arguments,
        "maxChars",
        VIBEX_USE_DEFAULT_READ_CHARS,
        VIBEX_USE_MAX_READ_CHARS,
    );
    let limit = u32::try_from(max_items.saturating_mul(4).clamp(1, 800)).unwrap_or(800);
    let snapshot = cursor.snapshot_end_sequence.unwrap_or_default();
    let lower = cursor
        .range
        .as_ref()
        .map_or(1, |range| range.start_sequence);
    let upper = cursor
        .range
        .as_ref()
        .map_or(snapshot, |range| range.end_sequence.min(snapshot));
    let forward = matches!(cursor.anchor, SessionReadAnchor::After { .. });
    let page = match cursor.anchor {
        SessionReadAnchor::After { sequence } => TimelineRepository::fetch_after(
            conn,
            &session_id,
            Some(sequence.max(lower.saturating_sub(1))),
            limit,
        )?,
        SessionReadAnchor::Before { sequence } => TimelineRepository::fetch_before(
            conn,
            &session_id,
            Some(sequence.min(upper.saturating_add(1))),
            limit,
        )?,
        SessionReadAnchor::Latest => TimelineRepository::fetch_before(
            conn,
            &session_id,
            Some(upper.saturating_add(1)),
            limit,
        )?,
    };
    let mut source: Vec<_> = page
        .items
        .iter()
        .filter(|item| item.sequence >= lower && item.sequence <= upper)
        .collect();
    if !forward {
        source.reverse();
    }
    let mut items = Vec::new();
    let mut budget = max_chars;
    let mut scanned = None;
    let mut next_offset = 0;
    let mut stopped = false;
    let mut truncated = false;
    for item in source {
        if items.len() == max_items || budget == 0 {
            stopped = true;
            break;
        }
        scanned = Some(item.sequence);
        if cursor.resource_ref.is_none() && !view_includes(cursor.view, item) {
            continue;
        }
        let text = if cursor.resource_ref.is_some() {
            serde_json::to_string(&item.payload).map_err(internal_encode_error)?
        } else {
            let Some(text) = item_text(item) else {
                continue;
            };
            text
        };
        if text.is_empty() {
            continue;
        }
        let offset = if items.is_empty() {
            cursor.character_offset
        } else {
            0
        };
        let total_chars = text.chars().count();
        if offset > total_chars {
            return Err(VibexError::conflict(
                "vibex_use_read_source_changed",
                "the content referenced by this cursor changed",
            ));
        }
        let chunk: String = text.chars().skip(offset).take(budget).collect();
        let consumed = chunk.chars().count();
        let cut = offset.saturating_add(consumed) < total_chars;
        budget = budget.saturating_sub(consumed);
        items.push(SessionReadEntry {
            sequence: item.sequence,
            kind: timeline_item_kind_name(item.kind).to_string(),
            source: timeline_source_name(item.source).to_string(),
            text: chunk,
            text_offset: offset,
            total_chars,
            truncated: cut,
            artifact_refs: vec![VibexUseRef::resource(&session_id, item.sequence)],
            timestamp_ms: item.timestamp_ms,
        });
        if cut {
            next_offset = offset + consumed;
            truncated = true;
            stopped = true;
            break;
        }
    }
    let database_more = scanned.is_some_and(|sequence| {
        if forward {
            page.has_newer && sequence < upper
        } else {
            page.has_older && sequence > lower
        }
    });
    let next_cursor = if stopped || database_more {
        scanned.map(|sequence| {
            let continuation = next_offset > 0;
            cursor.anchor = if forward {
                SessionReadAnchor::After {
                    sequence: if continuation {
                        sequence.saturating_sub(1)
                    } else {
                        sequence
                    },
                }
            } else {
                SessionReadAnchor::Before {
                    sequence: if continuation {
                        sequence.saturating_add(1)
                    } else {
                        sequence
                    },
                }
            };
            cursor.character_offset = next_offset;
            cursor.clone()
        })
    } else {
        None
    };
    items.sort_by_key(|entry| entry.sequence);
    Ok(SessionReadPage {
        session_ref: session_ref.clone(),
        view: cursor.view,
        items,
        snapshot_end_sequence: upper,
        has_more: next_cursor.is_some(),
        next_cursor,
        truncated,
        notices: if truncated {
            vec!["Continue with nextCursor to read the remaining characters.".to_string()]
        } else {
            Vec::new()
        },
    })
}

/// Longest query a search accepts, in characters.
const SEARCH_QUERY_MAX_CHARS: usize = 256;
/// Most distinct words or phrases one query may carry.
const SEARCH_MAX_TERMS: usize = 16;
const SEARCH_DEFAULT_SNIPPET_CHARS: usize = 240;
const SEARCH_MAX_SNIPPET_CHARS: usize = 1_000;
/// Items fetched per database page while scanning.
const SEARCH_PAGE_ITEMS: u32 = 500;

/// Splits a query into lowercase terms: bare words, and double-quoted runs
/// kept together as one phrase. Duplicates collapse.
pub(super) fn search_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut push = |term: &str| {
        let term = term.trim().to_lowercase();
        if !term.is_empty() && !terms.contains(&term) && terms.len() < SEARCH_MAX_TERMS {
            terms.push(term);
        }
    };
    for (index, part) in query.split('"').enumerate() {
        if index % 2 == 1 {
            // Inside quotes: one phrase, internal whitespace normalized.
            push(&part.split_whitespace().collect::<Vec<_>>().join(" "));
        } else {
            for word in part.split_whitespace() {
                push(word);
            }
        }
    }
    terms
}

/// Scores one item's text against every term. Every term must occur; the
/// score rewards repeated and phrase matches and is `None` on a miss.
fn search_score(lower: &str, terms: &[String]) -> Option<u32> {
    let mut score: u32 = 0;
    for term in terms {
        let count = lower.matches(term.as_str()).count();
        if count == 0 {
            return None;
        }
        let weight = if term.contains(' ') { 3 } else { 1 };
        let capped = u32::try_from(count.min(20)).unwrap_or(20);
        score = score.saturating_add(capped.saturating_mul(weight));
    }
    Some(score)
}

/// Text around the earliest match, cut on character boundaries and marked
/// with an ellipsis where it was cut.
fn search_snippet(text: &str, lower: &str, terms: &[String], max_chars: usize) -> String {
    // `to_lowercase` can change byte lengths, so the match position is mapped
    // back through character counts rather than reused as a byte offset.
    let first_byte = terms
        .iter()
        .filter_map(|term| lower.find(term.as_str()))
        .min()
        .unwrap_or(0);
    let match_char = lower[..first_byte].chars().count();
    let total = text.chars().count();
    let lead = max_chars / 3;
    let start = match_char.saturating_sub(lead);
    let start = start.min(total.saturating_sub(max_chars));
    let body: String = text
        .chars()
        .skip(start)
        .take(max_chars)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    snippet.push_str(&body);
    if start + max_chars < total {
        snippet.push('…');
    }
    snippet
}

/// Searches one session's product-visible content.
///
/// The scan walks the timeline newest-first through the same text projection
/// `vibex_read_session` returns, so a hit never exposes anything a read would
/// not. It is bounded by [`vibex_core::VIBEX_USE_MAX_SEARCH_SCAN_ITEMS`]; a
/// scan that stops early says so and names the range left unsearched.
pub(super) fn session_search(
    conn: &DbConnection,
    session_ref: &VibexUseRef,
    arguments: &serde_json::Value,
) -> VibexResult<vibex_core::SessionSearchPage> {
    let session_id = session_reference(session_ref)?;
    let query = arguments
        .get("query")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if query.is_empty() || query.chars().count() > SEARCH_QUERY_MAX_CHARS {
        return Err(VibexError::validation(
            "vibex_use_search_query_invalid",
            "query must be 1 to 256 characters",
        ));
    }
    let terms = search_terms(query);
    if terms.is_empty() {
        return Err(VibexError::validation(
            "vibex_use_search_query_invalid",
            "query has no searchable words",
        ));
    }
    let view = match arguments.get("view").and_then(serde_json::Value::as_str) {
        None | Some("timeline") => SessionReadView::Timeline,
        Some("conversation") => SessionReadView::Conversation,
        Some("summary") => SessionReadView::Summary,
        Some(_) => {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "view must be summary, conversation or timeline",
            ));
        }
    };
    let max_hits = bounded_usize(
        arguments,
        "maxHits",
        vibex_core::VIBEX_USE_DEFAULT_SEARCH_HITS,
        vibex_core::VIBEX_USE_MAX_SEARCH_HITS,
    );
    let snippet_chars = bounded_usize(
        arguments,
        "snippetChars",
        SEARCH_DEFAULT_SNIPPET_CHARS,
        SEARCH_MAX_SNIPPET_CHARS,
    )
    .max(40);
    let sequence_arg = |key: &str| -> VibexResult<Option<i64>> {
        match arguments.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(value) => value
                .as_i64()
                .filter(|sequence| *sequence >= 1)
                .map(Some)
                .ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "sequence bounds must be positive integers",
                    )
                }),
        }
    };
    let snapshot = TimelineRepository::latest_sequence(conn, &session_id)?;
    let lower_bound = sequence_arg("fromSequence")?.unwrap_or(1);
    let upper_bound = sequence_arg("throughSequence")?
        .unwrap_or(snapshot)
        .min(snapshot);

    let mut hits: Vec<vibex_core::SessionSearchHit> = Vec::new();
    let mut total_matches = 0usize;
    let mut scanned = 0usize;
    let mut partial = false;
    let mut before = upper_bound.saturating_add(1);
    'scan: while before > lower_bound {
        let page =
            TimelineRepository::fetch_before(conn, &session_id, Some(before), SEARCH_PAGE_ITEMS)?;
        if page.items.is_empty() {
            break;
        }
        let mut items = page.items;
        items.sort_by_key(|item| std::cmp::Reverse(item.sequence));
        for item in &items {
            before = before.min(item.sequence);
            if item.sequence < lower_bound {
                break 'scan;
            }
            if scanned == vibex_core::VIBEX_USE_MAX_SEARCH_SCAN_ITEMS {
                partial = true;
                break 'scan;
            }
            scanned += 1;
            if !view_includes(view, item) {
                continue;
            }
            let Some(text) = item_text(item) else {
                continue;
            };
            let lower = text.to_lowercase();
            let Some(score) = search_score(&lower, &terms) else {
                continue;
            };
            total_matches += 1;
            hits.push(vibex_core::SessionSearchHit {
                sequence: item.sequence,
                kind: timeline_item_kind_name(item.kind).to_string(),
                source: timeline_source_name(item.source).to_string(),
                timestamp_ms: item.timestamp_ms,
                score,
                snippet: search_snippet(&text, &lower, &terms, snippet_chars),
                artifact_refs: vec![VibexUseRef::resource(&session_id, item.sequence)],
            });
        }
        if !page.has_older {
            break;
        }
    }
    // Best first; among equal scores the newer item wins, since later turns
    // usually supersede what an earlier one said.
    hits.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then(right.sequence.cmp(&left.sequence))
    });
    hits.truncate(max_hits);

    let mut notices = Vec::new();
    if partial {
        notices.push(format!(
            "Stopped after {scanned} items; items at or before sequence {before} were not \
             searched. Narrow the range with throughSequence to search older content."
        ));
    }
    if total_matches > hits.len() {
        notices.push(format!(
            "{total_matches} items matched; the best {} are shown. Add words or raise maxHits.",
            hits.len()
        ));
    }
    if !hits.is_empty() {
        notices.push(
            "Expand a hit with vibex_read_session using fromSequence/throughSequence around its \
             sequence."
                .to_string(),
        );
    }
    Ok(vibex_core::SessionSearchPage {
        session_ref: session_ref.clone(),
        query: query.to_string(),
        view,
        hits,
        total_matches,
        scanned_items: scanned,
        snapshot_end_sequence: upper_bound,
        partial,
        notices,
    })
}

/// Total characters a reference digest may use.
const DIGEST_MAX_CHARS: usize = 2_400;
/// Characters any one quoted turn may use inside a digest.
const DIGEST_TURN_CHARS: usize = 360;
/// Most recent turns a digest quotes.
const DIGEST_RECENT_TURNS: usize = 8;

/// A compact, bounded overview of one session for a prompt that `@`-mentions
/// it: what it is, how it started, and its latest turns, each with the
/// sequence a reader can expand.
///
/// It is built from the same text projection `vibex_read_session` returns, so
/// it carries nothing a read would not, and it tells the Agent how to search
/// and read the rest instead of pretending to be the whole history. `None`
/// when the session no longer exists.
pub(crate) fn reference_digest(
    conn: &DbConnection,
    session_id: &VibexSessionId,
) -> VibexResult<Option<String>> {
    let Some(session) =
        SessionRepository::get(conn, session_id)?.filter(|session| session.deleted_at_ms.is_none())
    else {
        return Ok(None);
    };
    let latest = TimelineRepository::latest_sequence(conn, session_id)?;
    let (title, _) = vibex_core::bounded_chars(session.title.trim(), 120);
    let mut lines = vec![format!(
        "Digest of conversation \"{}\" ({}, {} timeline items, {}):",
        if title.is_empty() {
            "untitled"
        } else {
            title.as_str()
        },
        session.agent_id.as_str(),
        latest,
        agent_session_state_name(session.state)
    )];
    if latest == 0 {
        lines.push("- It has no content yet.".to_string());
        return Ok(Some(lines.join("\n")));
    }
    let quote = |item: &TimelineItem| -> Option<String> {
        let text = item_text(item)?;
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return None;
        }
        let (text, _) = vibex_core::bounded_chars(&text, DIGEST_TURN_CHARS);
        let who = match item.kind {
            TimelineItemKind::UserMessage => "user",
            TimelineItemKind::AgentMessage => "agent",
            _ => timeline_item_kind_name(item.kind),
        };
        Some(format!("#{} {}: {}", item.sequence, who, text))
    };
    let mut budget = DIGEST_MAX_CHARS;
    let opening = TimelineRepository::fetch_after(conn, session_id, None, 50)?
        .items
        .into_iter()
        .find(|item| item.kind == TimelineItemKind::UserMessage);
    let opening_sequence = opening.as_ref().map(|item| item.sequence);
    if let Some(line) = opening.as_ref().and_then(quote) {
        budget = budget.saturating_sub(line.chars().count());
        lines.push(format!("- Started with {line}"));
    }
    let recent_page =
        TimelineRepository::fetch_before(conn, session_id, Some(latest.saturating_add(1)), 200)?;
    let mut recent_items = recent_page.items;
    recent_items.sort_by_key(|item| std::cmp::Reverse(item.sequence));
    let mut recent = Vec::new();
    for item in &recent_items {
        if recent.len() == DIGEST_RECENT_TURNS || budget == 0 {
            break;
        }
        if Some(item.sequence) == opening_sequence || !view_includes(SessionReadView::Summary, item)
        {
            continue;
        }
        let Some(line) = quote(item) else {
            continue;
        };
        let cost = line.chars().count();
        if cost > budget {
            break;
        }
        budget -= cost;
        recent.push(line);
    }
    if !recent.is_empty() {
        recent.reverse();
        lines.push("- Latest turns:".to_string());
        lines.extend(recent.into_iter().map(|line| format!("  {line}")));
    }
    lines.push(
        "This digest is not the full history. Search it with vibex_search_session and read \
         exact ranges with vibex_read_session before relying on details."
            .to_string(),
    );
    Ok(Some(lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentMessagePayload, AgentSessionSafety, TimelineRedactionState, TimelineSource,
        WorkspaceMode,
    };

    fn fixture() -> (DbConnection, VibexUseRef, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let mut conn = open_database(&directory.path().join("test.db")).unwrap();
        apply_migrations(&mut conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, directory.path(), WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "Reader".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 1,
            last_message_at_ms: 1,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        (conn, VibexUseRef::session(&session.id), directory)
    }

    fn append(conn: &mut DbConnection, reference: &VibexUseRef, text: String) {
        TimelineRepository::append(
            conn,
            &reference.session_id().unwrap(),
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text,
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
    }

    #[test]
    fn newest_pages_visit_every_entry_once_and_keep_their_snapshot() {
        let (mut conn, reference, _directory) = fixture();
        for sequence in 1..=200 {
            append(&mut conn, &reference, sequence.to_string());
        }
        let args = serde_json::json!({"maxItems": 50});
        let mut cursor = SessionReadCursor::new(
            reference.clone(),
            SessionReadView::Conversation,
            SessionReadAnchor::Latest,
        );
        let mut sequences = Vec::new();
        loop {
            let page = session_read_page(&conn, &reference, cursor, &args).unwrap();
            if sequences.is_empty() {
                assert_eq!(page.items.first().unwrap().sequence, 151);
                assert_eq!(page.items.last().unwrap().sequence, 200);
                append(&mut conn, &reference, "outside snapshot".to_string());
            }
            sequences.extend(page.items.iter().map(|item| item.sequence));
            match page.next_cursor {
                Some(next) => cursor = next,
                None => break,
            }
        }
        sequences.sort_unstable();
        assert_eq!(sequences, (1..=200).collect::<Vec<_>>());
    }

    #[test]
    fn a_long_unicode_entry_can_be_read_without_losing_characters() {
        let (mut conn, reference, _directory) = fixture();
        let original = "完整结果🦀abcdefghijklmnopqrstuvwxyz";
        append(&mut conn, &reference, original.to_string());
        let args = serde_json::json!({"maxChars": 4});
        let mut cursor = SessionReadCursor::new(
            reference.clone(),
            SessionReadView::Conversation,
            SessionReadAnchor::Latest,
        );
        let mut result = String::new();
        loop {
            let page = session_read_page(&conn, &reference, cursor, &args).unwrap();
            assert_eq!(page.items[0].text_offset, result.chars().count());
            result.push_str(&page.items[0].text);
            match page.next_cursor {
                Some(next) => cursor = next,
                None => break,
            }
        }
        assert_eq!(result, original);
    }

    #[test]
    fn explicit_context_bounds_never_include_neighbouring_messages() {
        let (mut conn, reference, _directory) = fixture();
        for sequence in 1..=12 {
            append(&mut conn, &reference, sequence.to_string());
        }
        let args = serde_json::json!({"fromSequence": 4, "throughSequence": 7});
        let cursor = parse_read_cursor(&conn, &args, &reference).unwrap();
        let page = session_read_page(&conn, &reference, cursor, &args).unwrap();
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![4, 5, 6, 7]
        );
        assert!(!page.has_more);
    }

    #[test]
    fn resource_reads_are_bound_to_the_originating_session_and_sequence() {
        let (mut conn, reference, _directory) = fixture();
        append(&mut conn, &reference, "complete payload".to_string());
        let resource = VibexUseRef::resource(&reference.session_id().unwrap(), 1);
        let args = serde_json::json!({"resourceRef": resource.as_uri()});
        let cursor = parse_read_cursor(&conn, &args, &reference).unwrap();
        let page = session_read_page(&conn, &reference, cursor, &args).unwrap();
        let payload: TimelinePayload = serde_json::from_str(&page.items[0].text).unwrap();
        assert!(
            matches!(payload, TimelinePayload::AgentMessage(message) if message.text == "complete payload")
        );
        let foreign = VibexUseRef::resource(&VibexSessionId::new(), 1);
        assert!(
            parse_read_cursor(
                &conn,
                &serde_json::json!({"resourceRef": foreign.as_uri()}),
                &reference
            )
            .is_err()
        );
    }

    #[test]
    fn search_terms_keep_quoted_phrases_together_and_drop_duplicates() {
        assert_eq!(
            search_terms(r#"Build  FAILED "exit code 101" build"#),
            vec!["build", "failed", "exit code 101"]
        );
        assert!(search_terms(r#"  "  "  "#).is_empty());
    }

    #[test]
    fn search_requires_every_term_and_ranks_repeated_matches_first() {
        let (mut conn, reference, _directory) = fixture();
        append(
            &mut conn,
            &reference,
            "the cache migration is done".to_string(),
        );
        append(&mut conn, &reference, "unrelated message".to_string());
        append(
            &mut conn,
            &reference,
            "cache migration failed; retry the cache migration".to_string(),
        );
        append(&mut conn, &reference, "only cache here".to_string());
        let page = session_search(
            &conn,
            &reference,
            &serde_json::json!({"query": "Cache MIGRATION"}),
        )
        .unwrap();
        assert_eq!(page.total_matches, 2);
        assert_eq!(
            page.hits.iter().map(|hit| hit.sequence).collect::<Vec<_>>(),
            vec![3, 1],
            "the item repeating both words ranks first"
        );
        assert_eq!(page.hits[0].kind, "agent_message");
        assert!(!page.partial);
        assert!(
            page.notices
                .iter()
                .any(|notice| notice.contains("vibex_read_session"))
        );
    }

    #[test]
    fn search_respects_phrases_ranges_and_the_hit_limit() {
        let (mut conn, reference, _directory) = fixture();
        for index in 1..=30 {
            append(
                &mut conn,
                &reference,
                format!("step {index}: exit code 101"),
            );
        }
        append(&mut conn, &reference, "code exit 101 reordered".to_string());
        let page = session_search(
            &conn,
            &reference,
            &serde_json::json!({"query": "\"exit code 101\"", "maxHits": 5}),
        )
        .unwrap();
        assert_eq!(
            page.total_matches, 30,
            "the reordered words are not the phrase"
        );
        assert_eq!(page.hits.len(), 5);
        assert!(
            page.notices
                .iter()
                .any(|notice| notice.contains("30 items matched"))
        );

        let page = session_search(
            &conn,
            &reference,
            &serde_json::json!({"query": "exit", "fromSequence": 10, "throughSequence": 12}),
        )
        .unwrap();
        let mut sequences: Vec<_> = page.hits.iter().map(|hit| hit.sequence).collect();
        sequences.sort_unstable();
        assert_eq!(sequences, vec![10, 11, 12]);
    }

    #[test]
    fn search_snippets_cut_on_character_boundaries_around_the_match() {
        let (mut conn, reference, _directory) = fixture();
        let text = format!("{}完整结果🦀 NEEDLE {}", "前".repeat(300), "后".repeat(300));
        append(&mut conn, &reference, text);
        let page = session_search(
            &conn,
            &reference,
            &serde_json::json!({"query": "needle", "snippetChars": 60}),
        )
        .unwrap();
        let snippet = &page.hits[0].snippet;
        assert!(snippet.contains("NEEDLE"));
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        assert!(snippet.chars().count() <= 62);
    }

    #[test]
    fn search_rejects_empty_and_oversized_queries() {
        let (conn, reference, _directory) = fixture();
        for query in [serde_json::json!(""), serde_json::json!("x".repeat(257))] {
            let error = session_search(&conn, &reference, &serde_json::json!({ "query": query }))
                .unwrap_err();
            assert_eq!(error.code, "vibex_use_search_query_invalid");
        }
        let error = session_search(
            &conn,
            &reference,
            &serde_json::json!({"query": "x", "view": "raw"}),
        )
        .unwrap_err();
        assert_eq!(error.code, use_codes::REQUEST_INVALID);
    }

    #[test]
    fn a_reference_digest_quotes_the_opening_and_latest_turns_within_budget() {
        let (mut conn, reference, _directory) = fixture();
        let session_id = reference.session_id().unwrap();
        TimelineRepository::append(
            &mut conn,
            &session_id,
            TimelineSource::User,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "Please migrate the cache layer".to_string(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        for index in 1..=40 {
            append(
                &mut conn,
                &reference,
                format!("progress note {index} {}", "x".repeat(500)),
            );
        }
        let digest = reference_digest(&conn, &session_id).unwrap().unwrap();
        assert!(digest.starts_with("Digest of conversation \"Reader\" (codex, 41 timeline items"));
        assert!(digest.contains("- Started with #1 user: Please migrate the cache layer"));
        assert!(digest.contains("#41 agent: progress note 40"));
        assert!(
            !digest.contains("progress note 1 "),
            "old turns are left to search"
        );
        assert!(digest.contains("vibex_search_session"));
        assert!(digest.chars().count() < 3_200, "the digest stays bounded");

        assert!(
            reference_digest(&conn, &VibexSessionId::new())
                .unwrap()
                .is_none()
        );
    }
}
