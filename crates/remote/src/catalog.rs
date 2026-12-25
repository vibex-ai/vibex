//! Revision log of the root-session catalogue (capability `catalog_delta_v1`).
//!
//! Every change a client would otherwise learn about by re-reading the whole
//! catalogue bumps one monotonic revision and leaves one entry in a bounded
//! ring: a session row changed or left, the workspace list changed, or the
//! sidebar organisation projection changed. `ListSessionsSince` answers from
//! the ring; a revision older than the ring, a revision from another epoch, or
//! a span that contains a [`CatalogChangeKind::Reset`] gets the whole catalogue.
//!
//! The log also accumulates what the next `sidebar` event says. Emission is the
//! gateway's job (it coalesces bursts); the log only knows what changed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use vibex_core::{REMOTE_SIDEBAR_EVENT_MAX_IDS, RemoteSidebarEventPayload, VibexSessionId};

/// How many changes the log remembers. A client further behind than this reads
/// the whole catalogue, which is what every client did before the log existed.
pub(crate) const CATALOG_CHANGE_LOG_CAPACITY: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CatalogChangeKind {
    /// A session's row changed, or the session appeared. It may also have left
    /// the root catalogue (archived, delegated); the read decides.
    SessionUpserted(VibexSessionId),
    /// A session was deleted.
    SessionRemoved(VibexSessionId),
    /// Projects or workspaces changed.
    Workspaces,
    /// The sidebar organisation projection changed. The desktop shell publishes
    /// this without saying what changed, and it also publishes it after its
    /// own workspace list changed, so it implies [`Self::Workspaces`] too.
    Sidebar,
    /// Changes were lost (a lagged broadcast): nothing older can be answered
    /// with a delta.
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CatalogChange {
    revision: u64,
    kind: CatalogChangeKind,
}

/// What a `ListSessionsSince` read has to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CatalogDeltaPlan {
    /// The whole catalogue, at `revision`.
    Full { revision: u64 },
    /// Only these changes, up to `revision`. The read resolves each id against
    /// the current catalogue: present rows are upserted, the rest removed.
    Delta {
        revision: u64,
        session_ids: Vec<VibexSessionId>,
        sidebar_changed: bool,
        workspaces_changed: bool,
    },
}

#[derive(Debug, Default)]
struct PendingEvent {
    changed: BTreeSet<VibexSessionId>,
    removed: BTreeSet<VibexSessionId>,
    overflow: bool,
}

#[derive(Debug, Default)]
struct CatalogLogState {
    revision: u64,
    /// The newest revision no longer in the ring. A client at or above it can
    /// be answered with a delta.
    floor: u64,
    ring: VecDeque<CatalogChange>,
    pending: PendingEvent,
}

type ChangeListener = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct RemoteCatalogLog {
    epoch: u64,
    capacity: usize,
    state: Mutex<CatalogLogState>,
    listener: Mutex<Option<ChangeListener>>,
}

impl Default for RemoteCatalogLog {
    fn default() -> Self {
        Self::with_capacity(CATALOG_CHANGE_LOG_CAPACITY)
    }
}

impl std::fmt::Debug for RemoteCatalogLog {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteCatalogLog")
            .field("epoch", &self.epoch)
            .field("revision", &self.revision())
            .finish()
    }
}

impl RemoteCatalogLog {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        // The epoch only has to differ between two lifetimes of the log, so a
        // client holding a revision from a previous process reads everything.
        let epoch = u64::try_from(vibex_core::unix_timestamp_ms())
            .unwrap_or(1)
            .max(1);
        Self {
            epoch,
            capacity: capacity.max(1),
            state: Mutex::new(CatalogLogState::default()),
            listener: Mutex::new(None),
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .revision
    }

    /// Called after every recorded change, outside the log's lock. The gateway
    /// installs its coalesced `sidebar` emitter here, so a change recorded by
    /// the dispatcher reaches connected clients the same way.
    pub(crate) fn set_listener(&self, listener: Option<ChangeListener>) {
        *self
            .listener
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = listener;
    }

    pub(crate) fn record(&self, kinds: impl IntoIterator<Item = CatalogChangeKind>) {
        let recorded = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut recorded = false;
            for kind in kinds {
                recorded = true;
                state.revision = state.revision.saturating_add(1);
                let revision = state.revision;
                match &kind {
                    CatalogChangeKind::SessionUpserted(id) => {
                        state.pending.removed.remove(id);
                        state.pending.changed.insert(id.clone());
                    }
                    CatalogChangeKind::SessionRemoved(id) => {
                        state.pending.changed.remove(id);
                        state.pending.removed.insert(id.clone());
                    }
                    CatalogChangeKind::Reset => state.pending.overflow = true,
                    CatalogChangeKind::Workspaces | CatalogChangeKind::Sidebar => {}
                }
                state.ring.push_back(CatalogChange { revision, kind });
                while state.ring.len() > self.capacity {
                    if let Some(evicted) = state.ring.pop_front() {
                        state.floor = evicted.revision;
                    }
                }
            }
            recorded
        };
        if recorded {
            let listener = self
                .listener
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(listener) = listener {
                listener();
            }
        }
    }

    /// Drains what the next `sidebar` event says.
    pub(crate) fn take_event_payload(&self) -> RemoteSidebarEventPayload {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let pending = std::mem::take(&mut state.pending);
        let overflow = pending.overflow
            || pending.changed.len() > REMOTE_SIDEBAR_EVENT_MAX_IDS
            || pending.removed.len() > REMOTE_SIDEBAR_EVENT_MAX_IDS;
        let (changed_session_ids, removed_session_ids) = if overflow {
            (Vec::new(), Vec::new())
        } else {
            (
                pending.changed.into_iter().collect(),
                pending.removed.into_iter().collect(),
            )
        };
        RemoteSidebarEventPayload {
            catalog_epoch: self.epoch,
            revision: state.revision,
            changed_session_ids,
            removed_session_ids,
            overflow,
        }
    }

    /// Whether a client at `(epoch, since)` can still be answered with a
    /// delta: a resubscription that carries this position needs no resync,
    /// because its own `ListSessionsSince` will read what it missed.
    pub(crate) fn answers_delta(&self, epoch: u64, since: u64) -> bool {
        matches!(
            self.plan(Some(epoch), Some(since)),
            CatalogDeltaPlan::Delta { .. }
        )
    }

    /// Decides how to answer a client at `(epoch, since)`.
    ///
    /// The revision is taken before the catalogue is read, so a change that
    /// lands while the read runs is answered again by the next delta rather than
    /// lost: rows are replayed, never skipped.
    pub(crate) fn plan(&self, epoch: Option<u64>, since: Option<u64>) -> CatalogDeltaPlan {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let revision = state.revision;
        let full = CatalogDeltaPlan::Full { revision };
        let (Some(epoch), Some(since)) = (epoch, since) else {
            return full;
        };
        if epoch != self.epoch || since > revision || since < state.floor {
            return full;
        }
        let mut sessions = BTreeMap::<VibexSessionId, ()>::new();
        let mut sidebar_changed = false;
        let mut workspaces_changed = false;
        for change in state.ring.iter().filter(|change| change.revision > since) {
            match &change.kind {
                CatalogChangeKind::SessionUpserted(id) | CatalogChangeKind::SessionRemoved(id) => {
                    sessions.insert(id.clone(), ());
                }
                CatalogChangeKind::Workspaces => workspaces_changed = true,
                CatalogChangeKind::Sidebar => {
                    sidebar_changed = true;
                    workspaces_changed = true;
                }
                CatalogChangeKind::Reset => return full,
            }
        }
        CatalogDeltaPlan::Delta {
            revision,
            session_ids: sessions.into_keys().collect(),
            sidebar_changed,
            workspaces_changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn id(value: &str) -> VibexSessionId {
        VibexSessionId::parse(value).unwrap()
    }

    #[test]
    fn a_client_without_a_revision_or_from_another_epoch_reads_everything() {
        let log = RemoteCatalogLog::default();
        log.record([CatalogChangeKind::SessionUpserted(id("session_a"))]);
        assert_eq!(log.plan(None, None), CatalogDeltaPlan::Full { revision: 1 });
        assert_eq!(
            log.plan(Some(log.epoch()), None),
            CatalogDeltaPlan::Full { revision: 1 }
        );
        assert_eq!(
            log.plan(Some(log.epoch() + 1), Some(1)),
            CatalogDeltaPlan::Full { revision: 1 },
            "a revision from another lifetime of the log means nothing here"
        );
        assert_eq!(
            log.plan(Some(log.epoch()), Some(5)),
            CatalogDeltaPlan::Full { revision: 1 },
            "a revision ahead of the log is not trusted"
        );
    }

    #[test]
    fn a_delta_names_each_changed_session_once_and_the_projection_flags() {
        let log = RemoteCatalogLog::default();
        let epoch = Some(log.epoch());
        log.record([CatalogChangeKind::SessionUpserted(id("session_a"))]);
        let since = log.revision();
        assert_eq!(
            log.plan(epoch, Some(since)),
            CatalogDeltaPlan::Delta {
                revision: since,
                session_ids: Vec::new(),
                sidebar_changed: false,
                workspaces_changed: false,
            },
            "an up-to-date client reads nothing"
        );
        log.record([
            CatalogChangeKind::SessionUpserted(id("session_b")),
            CatalogChangeKind::SessionUpserted(id("session_b")),
            CatalogChangeKind::SessionRemoved(id("session_a")),
        ]);
        assert_eq!(
            log.plan(epoch, Some(since)),
            CatalogDeltaPlan::Delta {
                revision: since + 3,
                session_ids: vec![id("session_a"), id("session_b")],
                sidebar_changed: false,
                workspaces_changed: false,
            }
        );
        log.record([CatalogChangeKind::Workspaces]);
        let CatalogDeltaPlan::Delta {
            sidebar_changed,
            workspaces_changed,
            ..
        } = log.plan(epoch, Some(since + 3))
        else {
            panic!("a workspace change is a delta");
        };
        assert!(workspaces_changed && !sidebar_changed);
        log.record([CatalogChangeKind::Sidebar]);
        let CatalogDeltaPlan::Delta {
            session_ids,
            sidebar_changed,
            workspaces_changed,
            ..
        } = log.plan(epoch, Some(since + 4))
        else {
            panic!("a sidebar change is a delta");
        };
        assert!(session_ids.is_empty() && sidebar_changed && workspaces_changed);
    }

    #[test]
    fn a_revision_that_fell_out_of_the_ring_reads_everything() {
        let log = RemoteCatalogLog::with_capacity(4);
        let epoch = Some(log.epoch());
        for index in 0..6 {
            log.record([CatalogChangeKind::SessionUpserted(id(&format!(
                "session_{index}"
            )))]);
        }
        // Revisions 3..=6 are in the ring; 2 is the newest one evicted.
        assert_eq!(
            log.plan(epoch, Some(1)),
            CatalogDeltaPlan::Full { revision: 6 }
        );
        let CatalogDeltaPlan::Delta { session_ids, .. } = log.plan(epoch, Some(2)) else {
            panic!("everything after revision 2 is still in the ring");
        };
        assert_eq!(session_ids.len(), 4);
    }

    #[test]
    fn a_lost_change_forces_everyone_behind_it_to_read_everything() {
        let log = RemoteCatalogLog::default();
        let epoch = Some(log.epoch());
        log.record([CatalogChangeKind::SessionUpserted(id("session_a"))]);
        log.record([CatalogChangeKind::Reset]);
        log.record([CatalogChangeKind::SessionUpserted(id("session_b"))]);
        assert_eq!(
            log.plan(epoch, Some(1)),
            CatalogDeltaPlan::Full { revision: 3 }
        );
        assert!(matches!(
            log.plan(epoch, Some(2)),
            CatalogDeltaPlan::Delta { revision: 3, .. }
        ));
    }

    #[test]
    fn the_event_payload_coalesces_names_and_overflows_past_the_cap() {
        let log = RemoteCatalogLog::default();
        log.record([
            CatalogChangeKind::SessionUpserted(id("session_a")),
            CatalogChangeKind::SessionUpserted(id("session_a")),
            CatalogChangeKind::SessionUpserted(id("session_b")),
            CatalogChangeKind::SessionRemoved(id("session_b")),
        ]);
        let payload = log.take_event_payload();
        assert_eq!(payload.catalog_epoch, log.epoch());
        assert_eq!(payload.revision, 4);
        assert_eq!(payload.changed_session_ids, vec![id("session_a")]);
        assert_eq!(payload.removed_session_ids, vec![id("session_b")]);
        assert!(!payload.overflow);

        let drained = log.take_event_payload();
        assert!(drained.changed_session_ids.is_empty() && !drained.overflow);
        assert_eq!(
            drained.revision, 4,
            "a drained payload still names the revision"
        );

        log.record(
            (0..=REMOTE_SIDEBAR_EVENT_MAX_IDS)
                .map(|index| CatalogChangeKind::SessionUpserted(id(&format!("session_{index}")))),
        );
        let overflow = log.take_event_payload();
        assert!(overflow.overflow);
        assert!(overflow.changed_session_ids.is_empty());

        log.record([CatalogChangeKind::Reset]);
        assert!(log.take_event_payload().overflow);
    }

    #[test]
    fn every_recorded_batch_wakes_the_listener_once() {
        let log = RemoteCatalogLog::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        log.set_listener(Some(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })));
        log.record([
            CatalogChangeKind::SessionUpserted(id("session_a")),
            CatalogChangeKind::Sidebar,
        ]);
        log.record(std::iter::empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn poisoned_state_and_listener_mutexes_recover_for_all_operations() {
        let log = RemoteCatalogLog::default();
        log.record([CatalogChangeKind::SessionUpserted(id("session_before"))]);
        assert_eq!(log.revision(), 1);

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = log.state.lock().unwrap();
            panic!("poison catalog state");
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = log.listener.lock().unwrap();
            panic!("poison catalog listener");
        }));
        assert!(log.state.is_poisoned());
        assert!(log.listener.is_poisoned());

        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        log.set_listener(Some(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })));
        assert_eq!(log.revision(), 1);

        log.record([CatalogChangeKind::SessionUpserted(id("session_after"))]);
        assert_eq!(log.revision(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        assert_eq!(
            log.plan(Some(log.epoch()), Some(1)),
            CatalogDeltaPlan::Delta {
                revision: 2,
                session_ids: vec![id("session_after")],
                sidebar_changed: false,
                workspaces_changed: false,
            }
        );

        let payload = log.take_event_payload();
        assert_eq!(payload.revision, 2);
        assert!(!payload.overflow);
        assert_eq!(
            payload.changed_session_ids,
            vec![id("session_after"), id("session_before")]
        );
    }
}
