//! Full `Items` panel filtering, 5-day automatic stale collapsing, and item
//! detail drawer preparation (`P2-T01`).

use vibex_core::{BotItem, BotItemFilter, BotItemStatus};

/// Open items with no activity for 5 full days are automatically collapsed into
/// the stale bucket so the active list stays scannable.
pub const BOT_ITEM_STALE_THRESHOLD_MS: i64 = 5 * 24 * 60 * 60 * 1000;

/// Partitioned result for the `Items` panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionedBotItems {
    pub filter: BotItemFilter,
    pub active: Vec<BotItem>,
    pub stale: Vec<BotItem>,
    pub counts: BotItemFilterCounts,
}

/// Per-filter counts rendered as compact badges in the `Items` filter bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotItemFilterCounts {
    pub all: usize,
    pub needs_you: usize,
    pub in_progress: usize,
    pub waiting: usize,
    pub planned: usize,
    pub done: usize,
    pub canceled: usize,
    pub stale: usize,
}

/// Structured detail payload for the slide-over / inline Item detail drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotItemDetail {
    pub item: BotItem,
    pub is_stale: bool,
    pub is_snoozed: bool,
    pub linked_worker_count: usize,
    pub linked_pr_count: usize,
    pub linked_issue_count: usize,
    pub age_days: i64,
}

/// Returns `true` when an open item has had no activity for more than 5 days
/// and is not currently snoozed into the future.
pub fn is_item_stale(item: &BotItem, now_ms: i64) -> bool {
    if !item.status.is_open() {
        return false;
    }
    if item.status == BotItemStatus::NeedsYou {
        // Explicit attention items still age into stale after 5 days if ignored,
        // unless actively snoozed into the future.
        if item.snoozed_until_ms.is_some_and(|until| until > now_ms) {
            return false;
        }
    } else if item.snoozed_until_ms.is_some_and(|until| until > now_ms) {
        return false;
    }
    now_ms.saturating_sub(item.updated_at_ms) >= BOT_ITEM_STALE_THRESHOLD_MS
}

/// Counts items across all filter tabs and partitions the filtered subset into
/// fresh (`active`) and auto-collapsed (`stale`) items.
pub fn partition_bot_items(
    items: &[BotItem],
    filter: BotItemFilter,
    now_ms: i64,
) -> PartitionedBotItems {
    let mut counts = BotItemFilterCounts {
        all: items.len(),
        ..BotItemFilterCounts::default()
    };

    let mut active = Vec::new();
    let mut stale = Vec::new();

    for item in items {
        match item.status {
            BotItemStatus::NeedsYou => counts.needs_you += 1,
            BotItemStatus::Working => counts.in_progress += 1,
            BotItemStatus::Waiting => counts.waiting += 1,
            BotItemStatus::Planned => counts.planned += 1,
            BotItemStatus::Done => counts.done += 1,
            BotItemStatus::Canceled => counts.canceled += 1,
        }
        let stale_flag = is_item_stale(item, now_ms);
        if stale_flag {
            counts.stale += 1;
        }
        if !filter.matches(item.status) {
            continue;
        }
        if stale_flag {
            stale.push(item.clone());
        } else {
            active.push(item.clone());
        }
    }

    let sort_items = |list: &mut Vec<BotItem>| {
        list.sort_by(|a, b| {
            status_sort_rank(a.status)
                .cmp(&status_sort_rank(b.status))
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| b.number.cmp(&a.number))
        });
    };
    sort_items(&mut active);
    sort_items(&mut stale);

    PartitionedBotItems {
        filter,
        active,
        stale,
        counts,
    }
}

/// Builds the detail drawer model for a selected item.
pub fn build_item_detail(item: &BotItem, now_ms: i64) -> BotItemDetail {
    let is_stale = is_item_stale(item, now_ms);
    let is_snoozed = item.snoozed_until_ms.is_some_and(|until| until > now_ms);
    let age_days = now_ms.saturating_sub(item.updated_at_ms).max(0) / (24 * 60 * 60 * 1000);
    BotItemDetail {
        item: item.clone(),
        is_stale,
        is_snoozed,
        linked_worker_count: item.linked_delegation_ids.len(),
        linked_pr_count: item.linked_pr_refs.len(),
        linked_issue_count: item.linked_issue_refs.len(),
        age_days,
    }
}

const fn status_sort_rank(status: BotItemStatus) -> u8 {
    match status {
        BotItemStatus::NeedsYou => 0,
        BotItemStatus::Working => 1,
        BotItemStatus::Waiting => 2,
        BotItemStatus::Planned => 3,
        BotItemStatus::Done => 4,
        BotItemStatus::Canceled => 5,
    }
}

#[cfg(test)]
mod tests {
    use vibex_core::{BotId, BotItemId};

    use super::*;

    fn sample_item(number: u64, status: BotItemStatus, updated_at_ms: i64) -> BotItem {
        BotItem {
            id: BotItemId::new(),
            bot_id: BotId::new(),
            number,
            title: format!("Item #{number}"),
            summary: Some("Summary".to_string()),
            status,
            origin_session_id: None,
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: updated_at_ms,
            updated_at_ms,
        }
    }

    #[test]
    fn stale_collapses_open_items_older_than_five_days_only() {
        let now = 1_750_000_000_000_i64;
        let fresh = sample_item(1, BotItemStatus::Working, now - 2 * 24 * 3600 * 1000);
        let stale_open = sample_item(2, BotItemStatus::Waiting, now - 6 * 24 * 3600 * 1000);
        let old_done = sample_item(3, BotItemStatus::Done, now - 10 * 24 * 3600 * 1000);
        let mut snoozed_old = sample_item(4, BotItemStatus::NeedsYou, now - 7 * 24 * 3600 * 1000);
        snoozed_old.snoozed_until_ms = Some(now + 3600 * 1000);

        let result = partition_bot_items(
            &[
                fresh.clone(),
                stale_open.clone(),
                old_done.clone(),
                snoozed_old.clone(),
            ],
            BotItemFilter::All,
            now,
        );
        assert_eq!(result.stale.len(), 1);
        assert_eq!(result.stale[0].number, 2);
        assert_eq!(result.active.len(), 3);
        assert_eq!(result.counts.stale, 1);
        assert_eq!(result.counts.done, 1);
        assert_eq!(result.counts.needs_you, 1);
    }

    #[test]
    fn filter_selects_matching_status_and_preserves_counts() {
        let now = 1_750_000_000_000_i64;
        let items = vec![
            sample_item(1, BotItemStatus::NeedsYou, now - 1000),
            sample_item(2, BotItemStatus::Working, now - 2000),
            sample_item(3, BotItemStatus::Done, now - 3000),
            sample_item(4, BotItemStatus::Canceled, now - 4000),
        ];
        let done_only = partition_bot_items(&items, BotItemFilter::Done, now);
        assert_eq!(done_only.active.len(), 1);
        assert_eq!(done_only.active[0].number, 3);
        assert_eq!(done_only.counts.all, 4);
        assert_eq!(done_only.counts.canceled, 1);
    }
}
