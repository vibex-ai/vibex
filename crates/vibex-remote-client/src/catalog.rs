//! Client mirror of a runtime's root-session catalogue (`catalog_delta_v1`).
//!
//! The mirror holds the catalogue and the `(catalog_epoch, revision)` it is
//! current at. A sync sends that pair to `ListSessionsSince` and applies the
//! answer; a `sidebar` event whose payload names a revision the mirror already
//! holds announces nothing new and is not passed on to a subscriber that
//! consumes the mirror.
//!
//! Applying is two-phase. An answer says which neighbouring projections
//! (workspaces, sidebar organisation) changed, and the caller still has to
//! read and install them. Until the caller commits the apply's token, the
//! mirror holds the rows but not the revision: the next sync reads whole and
//! no event is held. So a caller that fails, is cancelled, or drops its result
//! (a superseded pass) can never leave a projection stale behind a revision it
//! never installed.

use std::sync::Mutex;

use vibex_backend::SessionCatalogSync;
use vibex_core::{AgentSession, RemoteAgentSessionsSinceResponse, RemoteSidebarEventPayload};

#[derive(Debug)]
struct MirrorState {
    epoch: u64,
    revision: u64,
    sessions: Vec<AgentSession>,
    /// The token of an apply whose caller has not committed yet.
    pending: Option<u64>,
}

impl MirrorState {
    fn committed(&self) -> bool {
        self.pending.is_none()
    }
}

#[derive(Debug, Default)]
struct MirrorInner {
    state: Option<MirrorState>,
    next_token: u64,
}

/// One connection's catalogue mirror, shared by every backend on it.
#[derive(Debug, Default)]
pub struct SessionCatalogMirror {
    inner: Mutex<MirrorInner>,
}

impl SessionCatalogMirror {
    /// The `(catalog_epoch, revision)` a delta read starts from, or `None`s
    /// when the mirror holds nothing committed and the read must be whole.
    pub fn cursor(&self) -> (Option<u64>, Option<u64>) {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| {
                inner
                    .state
                    .as_ref()
                    .filter(|state| state.committed())
                    .map(|state| (Some(state.epoch), Some(state.revision)))
            })
            .unwrap_or((None, None))
    }

    /// Whether a `sidebar` event with this payload announces a revision the
    /// mirror already holds, committed.
    pub fn holds(&self, payload: &RemoteSidebarEventPayload) -> bool {
        self.inner.lock().ok().is_some_and(|inner| {
            inner.state.as_ref().is_some_and(|state| {
                state.committed()
                    && state.epoch == payload.catalog_epoch
                    && state.revision >= payload.revision
            })
        })
    }

    /// Forgets the catalogue, so the next sync reads it whole.
    pub fn reset(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.state = None;
        }
    }

    /// Confirms the caller of the apply that returned `token` installed every
    /// projection its answer flagged. A token from an older apply commits
    /// nothing: a later apply's caller owns the mirror now.
    pub fn commit(&self, token: u64) {
        if let Ok(mut inner) = self.inner.lock()
            && let Some(state) = inner.state.as_mut()
            && state.pending == Some(token)
        {
            state.pending = None;
        }
    }

    /// Applies one `ListSessionsSince` answer, pending the caller's commit.
    ///
    /// Returns `None` for a delta the mirror cannot apply (it was reset, or
    /// holds another epoch, while the read was on the wire); the caller then
    /// reads the catalogue whole.
    pub fn apply(&self, response: RemoteAgentSessionsSinceResponse) -> Option<SessionCatalogSync> {
        let mut inner = self.inner.lock().ok()?;
        inner.next_token = inner.next_token.wrapping_add(1);
        let token = inner.next_token;
        let flags = |sessions: Vec<AgentSession>,
                     full: bool,
                     sessions_changed: bool,
                     commit_token: Option<u64>| SessionCatalogSync {
            sessions,
            full,
            sessions_changed,
            sidebar_changed: response.sidebar_changed,
            workspaces_changed: response.workspaces_changed,
            commit_token,
        };
        match inner.state.as_mut() {
            // A sync that started later already landed a newer revision. Its
            // rows are at least as new, so keep them; the flags still describe
            // a change this caller has to act on, but the later sync's caller
            // owns the commit.
            Some(state)
                if state.epoch == response.catalog_epoch && state.revision > response.revision =>
            {
                Some(flags(state.sessions.clone(), response.full, true, None))
            }
            _ if response.full => {
                let mut sessions = response.upserted.clone();
                sort_like_list_sessions(&mut sessions);
                inner.state = Some(MirrorState {
                    epoch: response.catalog_epoch,
                    revision: response.revision,
                    sessions: sessions.clone(),
                    pending: Some(token),
                });
                Some(flags(sessions, true, true, Some(token)))
            }
            Some(state) if state.epoch == response.catalog_epoch => {
                let before = state.sessions.len();
                state
                    .sessions
                    .retain(|session| !response.removed.contains(&session.id));
                let mut sessions_changed = state.sessions.len() != before;
                for session in &response.upserted {
                    sessions_changed = true;
                    match state
                        .sessions
                        .iter_mut()
                        .find(|existing| existing.id == session.id)
                    {
                        Some(existing) => *existing = session.clone(),
                        None => state.sessions.push(session.clone()),
                    }
                }
                if sessions_changed {
                    sort_like_list_sessions(&mut state.sessions);
                }
                state.revision = response.revision;
                state.pending = Some(token);
                Some(flags(
                    state.sessions.clone(),
                    false,
                    sessions_changed,
                    Some(token),
                ))
            }
            _ => None,
        }
    }
}

/// The order `ListSessions` answers in: newest message first, then by id, both
/// descending, as the authority's query sorts them.
fn sort_like_list_sessions(sessions: &mut [AgentSession]) {
    sessions.sort_by(|left, right| {
        right
            .last_message_at_ms
            .cmp(&left.last_message_at_ms)
            .then_with(|| right.id.as_str().cmp(left.id.as_str()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentId, AgentSessionSafety, AgentSessionState, ProjectId, VibexSessionId, WorkspaceId,
        WorkspaceMode,
    };

    fn session(id: &str, last_message_at_ms: i64) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(id).unwrap(),
            title: id.to_string(),
            project_id: ProjectId::parse("project_a").unwrap(),
            workspace_id: WorkspaceId::parse("workspace_a").unwrap(),
            workspace_root: "/tmp/a".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 0,
            updated_at_ms: last_message_at_ms,
            last_message_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        }
    }

    fn response(
        epoch: u64,
        revision: u64,
        full: bool,
        upserted: Vec<AgentSession>,
        removed: &[&str],
    ) -> RemoteAgentSessionsSinceResponse {
        RemoteAgentSessionsSinceResponse {
            catalog_epoch: epoch,
            revision,
            full,
            upserted,
            removed: removed
                .iter()
                .map(|id| VibexSessionId::parse(*id).unwrap())
                .collect(),
            sidebar_changed: full,
            workspaces_changed: full,
        }
    }

    fn ids(sync: &SessionCatalogSync) -> Vec<&str> {
        sync.sessions
            .iter()
            .map(|session| session.id.as_str())
            .collect()
    }

    /// Applies and commits, as a caller that installed everything does.
    fn commit(
        mirror: &SessionCatalogMirror,
        response: RemoteAgentSessionsSinceResponse,
    ) -> Option<SessionCatalogSync> {
        let sync = mirror.apply(response)?;
        if let Some(token) = sync.commit_token {
            mirror.commit(token);
        }
        Some(sync)
    }

    fn payload(epoch: u64, revision: u64) -> RemoteSidebarEventPayload {
        RemoteSidebarEventPayload {
            catalog_epoch: epoch,
            revision,
            changed_session_ids: Vec::new(),
            removed_session_ids: Vec::new(),
            overflow: false,
        }
    }

    #[test]
    fn a_full_answer_replaces_and_a_delta_patches_in_list_order() {
        let mirror = SessionCatalogMirror::default();
        assert_eq!(mirror.cursor(), (None, None));
        let full = commit(
            &mirror,
            response(
                7,
                10,
                true,
                vec![session("session_a", 1), session("session_b", 2)],
                &[],
            ),
        )
        .unwrap();
        assert!(full.full && full.sidebar_changed);
        assert_eq!(ids(&full), ["session_b", "session_a"]);
        assert_eq!(mirror.cursor(), (Some(7), Some(10)));

        let delta = commit(
            &mirror,
            response(
                7,
                12,
                false,
                vec![session("session_a", 5), session("session_c", 3)],
                &["session_b", "session_unknown"],
            ),
        )
        .unwrap();
        assert!(!delta.full && delta.sessions_changed);
        assert!(!delta.sidebar_changed && !delta.workspaces_changed);
        assert_eq!(ids(&delta), ["session_a", "session_c"]);
        assert_eq!(mirror.cursor(), (Some(7), Some(12)));

        let quiet = commit(&mirror, response(7, 13, false, Vec::new(), &[])).unwrap();
        assert!(!quiet.sessions_changed);
        assert_eq!(ids(&quiet), ["session_a", "session_c"]);
    }

    #[test]
    fn an_event_at_a_held_revision_is_not_news() {
        let mirror = SessionCatalogMirror::default();
        assert!(
            !mirror.holds(&payload(7, 0)),
            "an empty mirror holds nothing"
        );
        commit(
            &mirror,
            response(7, 10, true, vec![session("session_a", 1)], &[]),
        )
        .unwrap();
        assert!(mirror.holds(&payload(7, 10)));
        assert!(mirror.holds(&payload(7, 9)));
        assert!(!mirror.holds(&payload(7, 11)));
        assert!(
            !mirror.holds(&payload(8, 1)),
            "another epoch is another catalogue"
        );
        mirror.reset();
        assert!(!mirror.holds(&payload(7, 10)));
        assert_eq!(mirror.cursor(), (None, None));
    }

    #[test]
    fn a_delta_for_a_mirror_it_does_not_fit_is_refused() {
        let mirror = SessionCatalogMirror::default();
        assert!(
            mirror
                .apply(response(7, 3, false, Vec::new(), &[]))
                .is_none()
        );
        commit(
            &mirror,
            response(7, 10, true, vec![session("session_a", 1)], &[]),
        )
        .unwrap();
        assert!(
            mirror
                .apply(response(8, 3, false, Vec::new(), &[]))
                .is_none(),
            "a delta from another epoch cannot patch this catalogue"
        );
    }

    #[test]
    fn an_answer_older_than_the_mirror_keeps_the_newer_rows() {
        let mirror = SessionCatalogMirror::default();
        commit(
            &mirror,
            response(7, 10, true, vec![session("session_a", 1)], &[]),
        )
        .unwrap();
        let stale = commit(
            &mirror,
            response(7, 9, true, vec![session("session_old", 1)], &[]),
        )
        .unwrap();
        assert_eq!(ids(&stale), ["session_a"]);
        assert_eq!(mirror.cursor(), (Some(7), Some(10)));
    }

    #[test]
    fn an_uncommitted_apply_advances_nothing_a_later_sync_relies_on() {
        let mirror = SessionCatalogMirror::default();
        commit(
            &mirror,
            response(7, 10, true, vec![session("session_a", 1)], &[]),
        )
        .unwrap();

        // A delta flagging the sidebar whose caller never installed it (it
        // failed, was cancelled, or its pass was superseded).
        let mut flagged = response(7, 12, false, vec![session("session_b", 2)], &[]);
        flagged.sidebar_changed = true;
        let abandoned = mirror.apply(flagged).unwrap();
        assert_eq!(ids(&abandoned), ["session_b", "session_a"]);
        assert_eq!(mirror.cursor(), (None, None), "the next sync reads whole");
        assert!(
            !mirror.holds(&payload(7, 12)),
            "no event is swallowed meanwhile"
        );

        // The next sync is whole; an older apply's token commits nothing.
        let whole = mirror
            .apply(response(7, 13, true, vec![session("session_b", 2)], &[]))
            .unwrap();
        mirror.commit(abandoned.commit_token.unwrap());
        assert_eq!(mirror.cursor(), (None, None));
        mirror.commit(whole.commit_token.unwrap());
        assert_eq!(mirror.cursor(), (Some(7), Some(13)));
        assert!(mirror.holds(&payload(7, 13)));
    }
}
