//! Live mirror of the desktop shell's unsent per-session composer drafts.
//!
//! The GPUI shell owns the composer textarea and its in-memory draft store.
//! The runtime holds this lightweight text mirror so paired mobile clients can
//! read a session's unsent desktop draft when switching into that session.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use vibex_core::{VibexResult, VibexSessionId};
use vibex_remote::RemoteAgentComposerDraftSource;

#[derive(Clone, Default)]
pub struct ComposerDraftsBridge {
    drafts: Arc<RwLock<BTreeMap<String, String>>>,
}

impl ComposerDraftsBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            drafts: Arc::new(RwLock::new(BTreeMap::new())),
        })
    }

    pub fn get(&self, session_id: &str) -> Option<String> {
        self.drafts
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(session_id)
            .cloned()
    }

    pub fn set(&self, session_id: impl Into<String>, text: Option<String>) {
        let session_id = session_id.into();
        let mut drafts = self
            .drafts
            .write()
            .unwrap_or_else(|error| error.into_inner());
        match text.filter(|value| !value.trim().is_empty()) {
            Some(value) => {
                drafts.insert(session_id, value);
            }
            None => {
                drafts.remove(&session_id);
            }
        }
    }

    pub fn remove(&self, session_id: &str) {
        self.drafts
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .remove(session_id);
    }

    pub fn retain(&self, mut keep: impl FnMut(&str) -> bool) {
        self.drafts
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|session_id, _| keep(session_id));
    }

    pub fn replace_all(&self, next: BTreeMap<String, String>) {
        let filtered = next
            .into_iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .collect();
        *self
            .drafts
            .write()
            .unwrap_or_else(|error| error.into_inner()) = filtered;
    }
}

#[async_trait]
impl RemoteAgentComposerDraftSource for ComposerDraftsBridge {
    async fn composer_draft(&self, session_id: &VibexSessionId) -> VibexResult<Option<String>> {
        Ok(self.get(session_id.as_str()))
    }

    async fn set_composer_draft(
        &self,
        session_id: &VibexSessionId,
        draft: Option<String>,
    ) -> VibexResult<()> {
        self.set(session_id.as_str(), draft);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mirror_tracks_updates_clears_whitespace_and_retains_sessions() {
        let bridge = ComposerDraftsBridge::new();
        let first = VibexSessionId::new();
        let second = VibexSessionId::new();

        assert_eq!(bridge.composer_draft(&first).await.unwrap(), None);

        bridge.set(first.as_str(), Some("Check the failing test".to_string()));
        bridge.set(second.as_str(), Some("   \n  ".to_string()));
        assert_eq!(
            bridge.composer_draft(&first).await.unwrap().as_deref(),
            Some("Check the failing test")
        );
        assert_eq!(bridge.composer_draft(&second).await.unwrap(), None);

        bridge.set(second.as_str(), Some("Follow up on mobile".to_string()));
        bridge.retain(|id| id == second.as_str());
        assert_eq!(bridge.composer_draft(&first).await.unwrap(), None);
        assert_eq!(
            bridge.composer_draft(&second).await.unwrap().as_deref(),
            Some("Follow up on mobile")
        );

        bridge.remove(second.as_str());
        assert_eq!(bridge.composer_draft(&second).await.unwrap(), None);
    }
}
