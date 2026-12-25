//! Reaction mirroring: an Agent's emoji reaches the chat message it answered.
//!
//! The runtime records an Agent reaction as a hidden system notice whose
//! provider correlation names the user timeline item it decorates. That item id
//! is not the chat's message id, so the channel remembers the chat message a
//! prompt came from, keyed by the correlation the prompt carried; when the user
//! timeline item appears on the live stream, the target moves onto it. A later
//! reaction then finds the message to react to.
//!
//! The map is memory-only on purpose: a reaction is presentation and arrives
//! while the chat that sent the prompt is connected. A restart mid-turn loses
//! the mirror, not the transcript.

use vibex_core::{SystemNoticePayload, VIBEX_USE_REACTION_CORRELATION_PREFIX};

use super::*;

/// Where one prompt came from, so a reaction can find the chat message again.
#[derive(Debug, Clone)]
pub(super) struct PromptTarget {
    pub channel_id: ImChannelId,
    pub external_chat_id: String,
    pub thread_key: String,
    /// The provider's id for the message the reader sent.
    pub external_message_id: String,
    pub created_at_ms: i64,
}

/// A reaction arrives seconds after the message, not days.
const PROMPT_TARGET_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Enough for a busy group without letting the map grow without bound.
const PROMPT_TARGET_LIMIT: usize = 256;

#[derive(Default)]
pub(super) struct PromptTargets {
    /// Correlation id to target, until the user timeline item names itself.
    pending: HashMap<String, PromptTarget>,
    /// `(session, timeline item)` to target, once that item exists.
    by_item: HashMap<(String, String), PromptTarget>,
}

impl PromptTargets {
    /// Drops what is too old or leaves the oldest behind past the cap.
    fn prune(&mut self, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(PROMPT_TARGET_TTL_MS);
        self.pending
            .retain(|_, target| target.created_at_ms >= cutoff);
        self.by_item
            .retain(|_, target| target.created_at_ms >= cutoff);
        while self.by_item.len() > PROMPT_TARGET_LIMIT {
            let Some(oldest) = self
                .by_item
                .iter()
                .min_by_key(|(_, target)| target.created_at_ms)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.by_item.remove(&oldest);
        }
        while self.pending.len() > PROMPT_TARGET_LIMIT {
            let Some(oldest) = self
                .pending
                .iter()
                .min_by_key(|(_, target)| target.created_at_ms)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.pending.remove(&oldest);
        }
    }
}

impl ImChannelService {
    /// Remembers which chat message a submitted prompt came from.
    pub(super) fn note_prompt_target(&self, correlation: &CorrelationId, target: PromptTarget) {
        let mut targets = self
            .inner
            .prompt_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        targets
            .pending
            .insert(correlation.as_str().to_string(), target);
        targets.prune(unix_timestamp_ms());
    }

    /// Moves a pending target onto the user timeline item it became.
    pub(super) fn bind_prompt_item(
        &self,
        session_id: &VibexSessionId,
        item_id: &str,
        correlation: &str,
    ) {
        let mut targets = self
            .inner
            .prompt_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(target) = targets.pending.remove(correlation) else {
            return;
        };
        targets.by_item.insert(
            (session_id.as_str().to_string(), item_id.to_string()),
            target,
        );
        targets.prune(unix_timestamp_ms());
    }

    fn prompt_target_for(
        &self,
        session_id: &VibexSessionId,
        item_id: &str,
    ) -> Option<PromptTarget> {
        let targets = self
            .inner
            .prompt_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        targets
            .by_item
            .get(&(session_id.as_str().to_string(), item_id.to_string()))
            .cloned()
    }

    /// Mirrors an Agent reaction onto the chat message it reacted to.
    pub(super) async fn mirror_reaction(
        &self,
        session_id: &VibexSessionId,
        notice: &SystemNoticePayload,
        correlation: &str,
    ) {
        let Some(item_id) = correlation.strip_prefix(VIBEX_USE_REACTION_CORRELATION_PREFIX) else {
            return;
        };
        let Some(target) = self.prompt_target_for(session_id, item_id) else {
            return;
        };
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&target.channel_id)
            .cloned()
        else {
            return;
        };
        let target_message = ImTarget {
            chat_id: target.external_chat_id,
            thread_key: target.thread_key,
        };
        // A transport that cannot react, or a provider that refuses this emoji,
        // is not a failure the reader needs to hear about.
        if let Err(error) = runtime
            .adapter
            .set_reaction(
                &target_message,
                &target.external_message_id,
                notice.message.trim(),
            )
            .await
        {
            tracing::debug!(
                target: "vibex_im",
                error_code = error.code(),
                "IM reaction was not mirrored"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_port::AdministrativeAgent;

    fn test_service() -> (ImChannelService, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "vibex-im-reactions-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        let service = ImChannelService::new(ImChannelServiceConfig {
            db_path: dir.join("im.db"),
            home_dir: dir.clone(),
            agent: Arc::new(AdministrativeAgent),
            telegram_api_base: None,
            lark_api_base: None,
            locale: None,
        })
        .expect("build ImChannelService");
        (service, dir)
    }

    fn sample_target(channel_id: &ImChannelId, idx: usize, created_at_ms: i64) -> PromptTarget {
        PromptTarget {
            channel_id: channel_id.clone(),
            external_chat_id: format!("chat-{idx}"),
            thread_key: String::new(),
            external_message_id: format!("msg-{idx}"),
            created_at_ms,
        }
    }

    #[test]
    fn pending_and_by_item_never_exceed_prompt_target_limit() {
        let (service, dir) = test_service();
        let channel_id = ImChannelId::new();
        let session_id = VibexSessionId::new();
        let base_ts = unix_timestamp_ms();

        // Insert past PROMPT_TARGET_LIMIT into `pending`: length must never exceed the cap.
        let total = PROMPT_TARGET_LIMIT + 32;
        for i in 0..total {
            let corr = CorrelationId::parse(format!("correlation_pending_{i}"))
                .expect("valid correlation id");
            service.note_prompt_target(
                &corr,
                sample_target(&channel_id, i, base_ts.saturating_add(i as i64)),
            );
            let targets = service
                .inner
                .prompt_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(
                targets.pending.len() <= PROMPT_TARGET_LIMIT,
                "pending exceeded limit at insert {i}: {}",
                targets.pending.len()
            );
        }
        {
            let targets = service
                .inner
                .prompt_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert_eq!(targets.pending.len(), PROMPT_TARGET_LIMIT);
            assert!(
                !targets.pending.contains_key("correlation_pending_0"),
                "oldest pending target must be evicted"
            );
            assert!(
                targets
                    .pending
                    .contains_key(&format!("correlation_pending_{}", total - 1)),
                "newest pending target must be retained"
            );
        }

        // Now bind more than PROMPT_TARGET_LIMIT items into `by_item`: length must never exceed the cap.
        for i in 0..total {
            let corr_str = format!("correlation_bind_{i}");
            let corr = CorrelationId::parse(corr_str.clone()).expect("valid correlation id");
            service.note_prompt_target(
                &corr,
                sample_target(&channel_id, i, base_ts.saturating_add((total + i) as i64)),
            );
            service.bind_prompt_item(&session_id, &format!("item-{i}"), &corr_str);
            let targets = service
                .inner
                .prompt_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(
                targets.by_item.len() <= PROMPT_TARGET_LIMIT,
                "by_item exceeded limit at bind {i}: {}",
                targets.by_item.len()
            );
        }

        assert!(
            service.prompt_target_for(&session_id, "item-0").is_none(),
            "oldest bound item must be evicted"
        );
        let newest = service
            .prompt_target_for(&session_id, &format!("item-{}", total - 1))
            .expect("newest bound item must remain retrievable");
        assert_eq!(newest.external_message_id, format!("msg-{}", total - 1));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prompt_targets_recover_from_poisoned_mutex() {
        let (service, dir) = test_service();
        let channel_id = ImChannelId::new();
        let session_id = VibexSessionId::new();

        let inner = Arc::clone(&service.inner);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = inner.prompt_targets.lock().expect("lock before poison");
            panic!("poison prompt_targets mutex");
        }));
        assert!(service.inner.prompt_targets.lock().is_err());

        let corr = CorrelationId::parse("correlation_after_poison").expect("valid correlation id");
        service.note_prompt_target(&corr, sample_target(&channel_id, 7, unix_timestamp_ms()));
        service.bind_prompt_item(&session_id, "item-after-poison", corr.as_str());
        let recovered = service
            .prompt_target_for(&session_id, "item-after-poison")
            .expect("prompt target operations must recover poisoned mutex");
        assert_eq!(recovered.external_message_id, "msg-7");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
