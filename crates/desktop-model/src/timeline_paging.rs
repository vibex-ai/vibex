//! Pure timeline pagination boundary, prepend, and anchor-recovery algorithms.

/// How many whole conversational turn boundaries `page` already covers when its
/// leading end sits on a turn boundary.
pub fn timeline_page_turn_boundaries(page: &vibex_core::TimelinePage) -> usize {
    if !page.starts_at_turn_start {
        return 0;
    }
    page.items
        .iter()
        .filter(|item| item.kind == vibex_core::TimelineItemKind::UserMessage)
        .count()
        .max(1)
}

/// Reaches a replaced window back to the oldest sequence a reader still holds.
///
/// A replacement reads the newest page, which is not where a reader who has
/// scrolled up is: their rows sit in pages below it, and the preserved anchor
/// can only be restored onto a row the new window holds. Dropping the anchored
/// turn therefore does not merely lose the pixel offset — it leaves an offset
/// from a longer window behind, and the list clamps that to the newest row,
/// which reads as the scroll being undone.
///
/// The read walks down one page at a time and stops at whichever comes first: a
/// page that reaches `cover_sequence`, the end of the history, or the item
/// budget in `max_added_items`.
///
/// Best effort by design: a page that fails, or that answers a cursor it does
/// not understand, leaves the window exactly as it arrived. Losing the reader's
/// place is the bug this prevents; losing the refetch that repairs the stream
/// as well would be worse.
pub async fn extend_timeline_window_back_to_with_limit<F, Fut>(
    mut page: vibex_core::TimelinePage,
    cover_sequence: Option<i64>,
    max_added_items: usize,
    mut fetch_before: F,
) -> vibex_core::TimelinePage
where
    F: FnMut(i64) -> Fut,
    Fut: std::future::Future<Output = vibex_core::VibexResult<vibex_core::TimelinePage>>,
{
    let Some(cover_sequence) = cover_sequence else {
        return page;
    };
    let initial_items = page.items.len();
    while let Some(start_sequence) = page.start_sequence {
        let added_items = page.items.len().saturating_sub(initial_items);
        if start_sequence <= cover_sequence || !page.has_older || added_items >= max_added_items {
            break;
        }
        let older = match fetch_before(start_sequence).await {
            Ok(older) => older,
            Err(_) => {
                // A page read can fail transiently — a saturated machine, a
                // busy store — and giving up on the first hiccup abandons the
                // turn the reader is reading, which is the jump this walk
                // exists to prevent. One retry stays within the best-effort
                // contract: a read that fails twice leaves the window exactly
                // as it arrived.
                match fetch_before(start_sequence).await {
                    Ok(older) => older,
                    Err(_) => break,
                }
            }
        };
        if !prepend_older_timeline_page(&mut page, older) {
            break;
        }
    }
    page
}

/// Puts a page below the window it was read for.
///
/// Returns whether the page really sat there: a page that belongs to another
/// session, that is empty, or that runs into the rows already held describes
/// some other cursor, and prepending it would duplicate or reorder the window
/// instead of extending it.
pub fn prepend_older_timeline_page(
    page: &mut vibex_core::TimelinePage,
    older: vibex_core::TimelinePage,
) -> bool {
    let Some(newer_start) = page.start_sequence else {
        return false;
    };
    if older.session_id != page.session_id
        || older.items.is_empty()
        || older.omitted.as_ref().is_some_and(|gap| !gap.is_empty())
        || older.items.iter().any(|item| item.sequence >= newer_start)
    {
        return false;
    }
    let mut items = older.items;
    items.append(&mut page.items);
    page.start_sequence = items.first().map(|item| item.sequence);
    page.items = items;
    // The page now opens where the older one did, so its leading end is what
    // describes the merged window. `omitted` stays with the newest page: a hole
    // it reported is in the middle of the span this read did not fill.
    page.has_older = older.has_older;
    page.starts_at_turn_start = older.starts_at_turn_start;
    page.leading_turn_start = older.leading_turn_start;
    true
}

/// Everything above `after_sequence`, for a refreshed cached window.
///
/// A restored view already holds a contiguous prefix, so only the tail above
/// it is missing. That tail can span several pages after a session streamed
/// while the reader was elsewhere, so this one loops.
pub fn timeline_tail_first_item_matches(
    first: Option<&vibex_core::TimelineItem>,
    verify_first: Option<&(i64, vibex_core::TimelineItemId)>,
) -> bool {
    let Some((expected_sequence, expected_id)) = verify_first else {
        return true;
    };
    first.is_some_and(|item| item.sequence == *expected_sequence && item.id == *expected_id)
}
