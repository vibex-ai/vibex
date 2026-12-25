use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use tokio::sync::broadcast;
use vibex_core::{AgentSession, FetchTimelineRequest, TimelinePage, VibexError, VibexSessionId};

use crate::{DesktopEvent, DesktopEventReceiver, DesktopRuntimeFacade};

pub struct FixtureDesktopRuntime {
    sessions: RwLock<Vec<AgentSession>>,
    timelines: RwLock<BTreeMap<VibexSessionId, TimelinePage>>,
    events: broadcast::Sender<DesktopEvent>,
    shutdown: AtomicBool,
}

impl FixtureDesktopRuntime {
    pub fn new(sessions: Vec<AgentSession>, timelines: Vec<TimelinePage>) -> Arc<Self> {
        let (events, _) = broadcast::channel(128);
        Arc::new(Self {
            sessions: RwLock::new(sessions),
            timelines: RwLock::new(
                timelines
                    .into_iter()
                    .map(|timeline| (timeline.session_id.clone(), timeline))
                    .collect(),
            ),
            events,
            shutdown: AtomicBool::new(false),
        })
    }

    pub fn publish(&self, event: DesktopEvent) -> bool {
        self.events.send(event).is_ok()
    }
}

#[async_trait]
impl DesktopRuntimeFacade for FixtureDesktopRuntime {
    fn subscribe(&self) -> DesktopEventReceiver {
        DesktopEventReceiver::new(self.events.subscribe())
    }

    async fn list_sessions(&self, include_archived: bool) -> Result<Vec<AgentSession>, VibexError> {
        let sessions = self
            .sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(sessions
            .iter()
            .filter(|session| include_archived || session.archived_at_ms.is_none())
            .cloned()
            .collect())
    }

    async fn fetch_timeline(
        &self,
        request: FetchTimelineRequest,
    ) -> Result<TimelinePage, VibexError> {
        self.timelines
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&request.session_id)
            .cloned()
            .ok_or_else(|| {
                VibexError::validation("fixture_timeline_missing", "fixture timeline was not found")
            })
    }

    async fn shutdown(&self) -> Result<(), VibexError> {
        if !self.shutdown.swap(true, Ordering::SeqCst) {
            let _ = self.events.send(DesktopEvent::Shutdown);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fixture_uses_the_product_facade_and_shutdown_event() {
        let runtime: Arc<dyn DesktopRuntimeFacade> =
            FixtureDesktopRuntime::new(Vec::new(), Vec::new());
        let mut events = runtime.subscribe();
        assert!(runtime.list_sessions(false).await.unwrap().is_empty());
        runtime.shutdown().await.unwrap();
        assert_eq!(events.recv().await.unwrap(), DesktopEvent::Shutdown);
    }

    #[tokio::test]
    async fn fixture_recovers_poisoned_session_and_timeline_locks() {
        let runtime = FixtureDesktopRuntime::new(Vec::new(), Vec::new());
        let poison_sessions = Arc::clone(&runtime);
        let _ = std::thread::spawn(move || {
            let _guard = poison_sessions.sessions.write().unwrap();
            panic!("poison fixture sessions lock");
        })
        .join();
        let poison_timelines = Arc::clone(&runtime);
        let _ = std::thread::spawn(move || {
            let _guard = poison_timelines.timelines.write().unwrap();
            panic!("poison fixture timelines lock");
        })
        .join();
        assert!(runtime.sessions.is_poisoned());
        assert!(runtime.timelines.is_poisoned());

        assert!(runtime.list_sessions(false).await.unwrap().is_empty());
        let missing = runtime
            .fetch_timeline(FetchTimelineRequest {
                session_id: VibexSessionId::new(),
                after_sequence: None,
                before_sequence: None,
                limit: 20,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap_err();
        assert_eq!(missing.code, "fixture_timeline_missing");
    }
}
