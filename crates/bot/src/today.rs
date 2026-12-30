//! Smart local-timezone `Snooze` presets and 24-hour `Today` digest builder (`P2-T02`).

use chrono::{Datelike, Duration, FixedOffset, NaiveTime, TimeZone, Timelike, Utc, Weekday};
use vibex_core::{
    BotId, BotItem, BotItemStatus, BotNeedsYouEntry, BotRecord, BotSnoozePreset, BotTodayDigest,
    BotTodayEntry,
};

/// Default window for the `Today` digest (24 hours).
pub const BOT_TODAY_DEFAULT_WINDOW_HOURS: u32 = 24;

/// Builds local-timezone smart `Snooze` presets whose wake targets are returned
/// as exact UTC millisecond timestamps:
///
/// - Before 17:00 local time: `Today 18:00`
/// - At or after 17:00 local time: `In 3 hours`
/// - Always: `Tomorrow 09:00`
/// - Always: `Next Monday 09:00`
pub fn build_smart_snooze_presets(now_utc_ms: i64, tz_offset_minutes: i32) -> Vec<BotSnoozePreset> {
    let clamped_offset_secs = tz_offset_minutes.clamp(-14 * 60, 14 * 60) * 60;
    let offset = FixedOffset::east_opt(clamped_offset_secs)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset valid"));
    let now_utc = Utc
        .timestamp_millis_opt(now_utc_ms)
        .single()
        .unwrap_or_else(Utc::now);
    let local_now = now_utc.with_timezone(&offset);

    let mut presets = Vec::with_capacity(3);

    if local_now.hour() < 17 {
        let target_naive = local_now
            .date_naive()
            .and_time(NaiveTime::from_hms_opt(18, 0, 0).expect("18:00 valid"));
        if let Some(local_target) = offset.from_local_datetime(&target_naive).single() {
            presets.push(BotSnoozePreset {
                key: "today_18".to_string(),
                label: "Today 18:00".to_string(),
                until_ms: local_target.with_timezone(&Utc).timestamp_millis(),
            });
        }
    } else {
        let three_hours_later = now_utc + Duration::hours(3);
        presets.push(BotSnoozePreset {
            key: "in_3h".to_string(),
            label: "In 3 hours".to_string(),
            until_ms: three_hours_later.timestamp_millis(),
        });
    }

    // Tomorrow 09:00 local time
    let tomorrow_date = local_now.date_naive() + Duration::days(1);
    let tomorrow_naive =
        tomorrow_date.and_time(NaiveTime::from_hms_opt(9, 0, 0).expect("09:00 valid"));
    if let Some(tomorrow_local) = offset.from_local_datetime(&tomorrow_naive).single() {
        presets.push(BotSnoozePreset {
            key: "tomorrow_9".to_string(),
            label: "Tomorrow 09:00".to_string(),
            until_ms: tomorrow_local.with_timezone(&Utc).timestamp_millis(),
        });
    }

    // Next Monday 09:00 local time (always strictly in the future; if today is Monday, +7 days)
    let days_until_monday = match local_now.weekday() {
        Weekday::Mon => 7,
        Weekday::Tue => 6,
        Weekday::Wed => 5,
        Weekday::Thu => 4,
        Weekday::Fri => 3,
        Weekday::Sat => 2,
        Weekday::Sun => 1,
    };
    let next_monday_date = local_now.date_naive() + Duration::days(days_until_monday);
    let next_monday_naive =
        next_monday_date.and_time(NaiveTime::from_hms_opt(9, 0, 0).expect("09:00 valid"));
    if let Some(monday_local) = offset.from_local_datetime(&next_monday_naive).single() {
        presets.push(BotSnoozePreset {
            key: "next_monday_9".to_string(),
            label: "Next Monday 09:00".to_string(),
            until_ms: monday_local.with_timezone(&Utc).timestamp_millis(),
        });
    }

    presets
}

/// Builds the dual-section `Today` digest (delivered outputs vs. human blockers)
/// over the trailing `window_hours` (defaults to 24h).
pub fn build_bot_today_digest(
    filter_bot_id: Option<&BotId>,
    bots: &[BotRecord],
    items: &[BotItem],
    needs_you: &[BotNeedsYouEntry],
    now_ms: i64,
    window_hours: u32,
) -> BotTodayDigest {
    let effective_hours = window_hours.clamp(1, 168);
    let cutoff_ms = now_ms.saturating_sub(i64::from(effective_hours) * 60 * 60 * 1000);

    let bot_name_for = |bot_id: &BotId| -> String {
        bots.iter()
            .find(|b| &b.id == bot_id)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "Bot".to_string())
    };

    let mut delivered = Vec::new();
    let mut blockers = Vec::new();
    let mut seen_blocker_item_ids = std::collections::HashSet::new();

    for entry in needs_you {
        if let Some(target) = filter_bot_id
            && &entry.bot_id != target
        {
            continue;
        }
        if let Some(item_id) = &entry.item_id {
            seen_blocker_item_ids.insert(item_id.clone());
        }
        blockers.push(BotTodayEntry {
            id: entry.id.clone(),
            bot_id: entry.bot_id.clone(),
            bot_name: entry.bot_name.clone(),
            item_id: entry.item_id.clone(),
            item_number: entry.item_number,
            title: entry.title.clone(),
            summary: entry.detail.clone(),
            pr_url: None,
            session_id: Some(
                entry
                    .worker_session_id
                    .clone()
                    .unwrap_or_else(|| entry.session_id.clone()),
            ),
            timestamp_ms: entry.created_at_ms,
            is_blocker: true,
        });
    }

    for item in items {
        if let Some(target) = filter_bot_id
            && &item.bot_id != target
        {
            continue;
        }
        if item.updated_at_ms < cutoff_ms {
            continue;
        }
        match item.status {
            BotItemStatus::Done => {
                let pr_url = item.linked_pr_refs.first().and_then(|pr| pr.url.clone());
                delivered.push(BotTodayEntry {
                    id: format!("delivered:{}", item.id.as_str()),
                    bot_id: item.bot_id.clone(),
                    bot_name: bot_name_for(&item.bot_id),
                    item_id: Some(item.id.clone()),
                    item_number: Some(item.number),
                    title: item.title.clone(),
                    summary: item
                        .summary
                        .clone()
                        .unwrap_or_else(|| "Completed".to_string()),
                    pr_url,
                    session_id: item
                        .question
                        .as_ref()
                        .and_then(|q| q.session_id.clone())
                        .or_else(|| item.origin_session_id.clone()),
                    timestamp_ms: item.updated_at_ms,
                    is_blocker: false,
                });
            }
            BotItemStatus::NeedsYou => {
                if seen_blocker_item_ids.contains(&item.id) {
                    continue;
                }
                if item.snoozed_until_ms.is_some_and(|until| until > now_ms) {
                    continue;
                }
                blockers.push(BotTodayEntry {
                    id: format!("blocker:{}", item.id.as_str()),
                    bot_id: item.bot_id.clone(),
                    bot_name: bot_name_for(&item.bot_id),
                    item_id: Some(item.id.clone()),
                    item_number: Some(item.number),
                    title: item.title.clone(),
                    summary: item
                        .question
                        .as_ref()
                        .map(|q| q.prompt.trim())
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .or_else(|| {
                            item.summary
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned)
                        })
                        .unwrap_or_else(|| "Waiting for your input".to_string()),
                    pr_url: item.linked_pr_refs.first().and_then(|pr| pr.url.clone()),
                    session_id: item
                        .question
                        .as_ref()
                        .and_then(|q| q.session_id.clone())
                        .or_else(|| item.origin_session_id.clone()),
                    timestamp_ms: item.updated_at_ms,
                    is_blocker: true,
                });
            }
            _ => {}
        }
    }

    delivered.sort_by_key(|a| std::cmp::Reverse(a.timestamp_ms));
    blockers.sort_by_key(|a| std::cmp::Reverse(a.timestamp_ms));

    BotTodayDigest {
        bot_id: filter_bot_id.cloned(),
        window_hours: effective_hours,
        generated_at_ms: now_ms,
        delivered,
        blockers,
        forge_highlights: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use vibex_core::{BotItemId, BotPrRef, VibexSessionId};

    use super::*;

    #[test]
    fn smart_snooze_before_17_00_offers_today_18_00() {
        // 2026-12-07 14:30 Asia/Shanghai (+08:00) == 2026-12-07 06:30 UTC (Monday)
        let now_utc = Utc.with_ymd_and_hms(2026, 12, 7, 6, 30, 0).unwrap();
        let presets = build_smart_snooze_presets(now_utc.timestamp_millis(), 8 * 60);
        assert_eq!(presets.len(), 3);
        assert_eq!(presets[0].key, "today_18");
        assert_eq!(presets[0].label, "Today 18:00");
        // 18:00 +08:00 == 10:00 UTC
        let expected_today_18 = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        assert_eq!(presets[0].until_ms, expected_today_18.timestamp_millis());

        // Tomorrow 09:00 +08:00 == 2026-12-08 01:00 UTC
        let expected_tomorrow = Utc.with_ymd_and_hms(2026, 12, 8, 1, 0, 0).unwrap();
        assert_eq!(presets[1].until_ms, expected_tomorrow.timestamp_millis());

        // Monday -> Next Monday is Dec 14 09:00 +08:00 == 2026-12-14 01:00 UTC
        let expected_next_mon = Utc.with_ymd_and_hms(2026, 12, 14, 1, 0, 0).unwrap();
        assert_eq!(presets[2].until_ms, expected_next_mon.timestamp_millis());
    }

    #[test]
    fn smart_snooze_after_17_00_switches_to_3_hours_across_day_boundary() {
        // 2026-12-07 22:30 UTC-05:00 (Monday night) == 2026-12-08 03:30 UTC
        let now_utc = Utc.with_ymd_and_hms(2026, 12, 8, 3, 30, 0).unwrap();
        let presets = build_smart_snooze_presets(now_utc.timestamp_millis(), -5 * 60);
        assert_eq!(presets[0].key, "in_3h");
        assert_eq!(presets[0].label, "In 3 hours");
        assert_eq!(
            presets[0].until_ms,
            (now_utc + Duration::hours(3)).timestamp_millis()
        );
        // Tomorrow local is Tuesday Dec 8 09:00 -05:00 == Dec 8 14:00 UTC
        let expected_tomorrow = Utc.with_ymd_and_hms(2026, 12, 8, 14, 0, 0).unwrap();
        assert_eq!(presets[1].until_ms, expected_tomorrow.timestamp_millis());
    }

    #[test]
    fn today_digest_splits_delivered_and_blockers_within_24h() {
        let now = 1_750_000_000_000_i64;
        let bot_id = BotId::new();
        let done_recent = BotItem {
            id: BotItemId::new(),
            bot_id: bot_id.clone(),
            number: 1,
            title: "Ship PR #42".to_string(),
            summary: Some("Merged cleanly".to_string()),
            status: BotItemStatus::Done,
            origin_session_id: Some(VibexSessionId::new()),
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: vec![BotPrRef {
                repo: "vibex-ai/vibex".to_string(),
                number: 42,
                url: Some("https://github.com/vibex-ai/vibex/pull/42".to_string()),
                state: Some("merged".to_string()),
            }],
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now - 3600 * 1000,
            updated_at_ms: now - 1800 * 1000,
        };
        let done_stale = BotItem {
            updated_at_ms: now - 30 * 3600 * 1000,
            id: BotItemId::new(),
            number: 2,
            ..done_recent.clone()
        };
        let blocker = BotNeedsYouEntry {
            id: "ny_1".to_string(),
            bot_id: bot_id.clone(),
            bot_name: "Partner".to_string(),
            item_id: None,
            item_number: None,
            session_id: VibexSessionId::new(),
            worker_session_id: None,
            title: "Approve migration".to_string(),
            detail: "Needs confirmation".to_string(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: Some("apr_1".to_string()),
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: now - 600 * 1000,
        };

        let digest = build_bot_today_digest(
            Some(&bot_id),
            &[],
            &[done_recent, done_stale],
            &[blocker],
            now,
            24,
        );
        assert_eq!(digest.delivered.len(), 1);
        assert_eq!(digest.delivered[0].item_number, Some(1));
        assert_eq!(digest.blockers.len(), 1);
        assert_eq!(digest.blockers[0].title, "Approve migration");
    }

    #[test]
    fn today_digest_blocker_prefers_question_session_id_over_origin_session_id() {
        let now = 1_750_000_000_000_i64;
        let bot_id = BotId::new();
        let origin_sid = VibexSessionId::new();
        let asking_sid = VibexSessionId::new();
        let needs_you_item = BotItem {
            id: BotItemId::new(),
            bot_id: bot_id.clone(),
            number: 7,
            title: "Verify canary rollout".to_string(),
            summary: Some("Created in Topic A, escalated in Topic B".to_string()),
            status: BotItemStatus::NeedsYou,
            origin_session_id: Some(origin_sid),
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: Some(vibex_core::BotItemQuestion {
                prompt: "Proceed with canary?".to_string(),
                detail: None,
                session_id: Some(asking_sid.clone()),
                worker_session_id: None,
                approval_request_id: None,
                options: vec!["Proceed".to_string()],
            }),
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now - 3600 * 1000,
            updated_at_ms: now - 600 * 1000,
        };

        let digest = build_bot_today_digest(Some(&bot_id), &[], &[needs_you_item], &[], now, 24);
        assert_eq!(digest.blockers.len(), 1);
        assert_eq!(digest.blockers[0].session_id, Some(asking_sid.clone()));
        assert_eq!(digest.blockers[0].summary, "Proceed with canary?");

        // Empty synthesized question prompt falls back cleanly to item.summary.
        let promptless_item = BotItem {
            id: BotItemId::new(),
            bot_id: bot_id.clone(),
            number: 8,
            title: "Sign off migration".to_string(),
            summary: Some("Migration checklist ready in Topic B".to_string()),
            status: BotItemStatus::NeedsYou,
            origin_session_id: Some(VibexSessionId::new()),
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: Some(vibex_core::BotItemQuestion {
                prompt: String::new(),
                detail: None,
                session_id: Some(asking_sid.clone()),
                worker_session_id: None,
                approval_request_id: None,
                options: Vec::new(),
            }),
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now - 3600 * 1000,
            updated_at_ms: now - 300 * 1000,
        };
        let promptless_digest =
            build_bot_today_digest(Some(&bot_id), &[], &[promptless_item], &[], now, 24);
        assert_eq!(promptless_digest.blockers.len(), 1);
        assert_eq!(promptless_digest.blockers[0].session_id, Some(asking_sid));
        assert_eq!(
            promptless_digest.blockers[0].summary,
            "Migration checklist ready in Topic B"
        );
    }
}
