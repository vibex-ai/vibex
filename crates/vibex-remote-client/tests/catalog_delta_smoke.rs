#![cfg(not(target_family = "wasm"))]

//! A session update against a runtime with catalogue revisions costs one
//! `sidebar` event and one small `ListSessionsSince`, where a client without
//! them re-reads the whole session list (and the projections next to it).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use vibex_agent::AgentManager;
use vibex_backend::{
    AgentBackend as _, BackendEvent, BackendFuture, BackendProjection, BackendResult,
};
use vibex_backend::{MutationRequest, WorkspaceBackend as _};
use vibex_core::{
    AgentId, AgentSession, AgentSessionSafety, AgentSessionState, DeviceId, RemoteAttachRequestV2,
    RemoteAttachmentAcceptedV2, RemoteAuthProof, RemoteBinaryFrame,
    RemoteCreatePairingOfferRequest, RemoteDevicePermissionLevel, RemoteRpcRequestV2,
    RemoteRpcResponseV2, RemoteServerInfoV2, RemoteStreamCursor, RemoteSubscribeRequestV2,
    RemoteSubscriptionAcceptedV2, RenameAgentSessionRequest, RequestId, VibexSessionId,
    WorkspaceMode, unix_timestamp_ms,
};
use vibex_db::{SessionRepository, WorkspaceRepository, open_database};
use vibex_remote::{
    RemoteDispatcher, RemoteGateway, RemoteGatewayConfig, RemoteTrustService,
    RemoteWorkbenchRuntime,
};
use vibex_remote_client::{
    ClientDeviceIdentity, DirectWebSocketTransport, RemoteClientConfig, RemoteConnectionSnapshot,
    RemoteGatewayInfo, RemoteLifecycleSignal, RemoteRpcGate, RemoteTransport, RemoteTransportEvent,
    SessionCatalogMirror, WebRemoteBackend, pairing_claim_request,
};

/// Forwards to a Direct transport and records every RPC with the size of its
/// answer, the way the phone and desktop tests count reads.
struct CountingTransport {
    inner: DirectWebSocketTransport,
    calls: Arc<Mutex<Vec<(String, usize)>>>,
}

impl RemoteTransport for CountingTransport {
    fn state(&self) -> RemoteConnectionSnapshot {
        self.inner.state()
    }
    fn server_info(&self) -> Option<RemoteServerInfoV2> {
        self.inner.server_info()
    }
    fn gateway_info(&self) -> Option<RemoteGatewayInfo> {
        self.inner.gateway_info()
    }
    fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
        self.inner.connect()
    }
    fn disconnect(&self) -> BackendFuture<'_, ()> {
        self.inner.disconnect()
    }
    fn request(&self, request: RemoteRpcRequestV2) -> BackendFuture<'_, RemoteRpcResponseV2> {
        let kind = request
            .payload
            .as_ref()
            .and_then(|payload| payload.get("type"))
            .and_then(|kind| kind.as_str())
            .unwrap_or(&request.operation)
            .to_string();
        let calls = self.calls.clone();
        Box::pin(async move {
            let response = self.inner.request(request).await?;
            let bytes = serde_json::to_vec(&response.payload).map_or(0, |bytes| bytes.len());
            calls.lock().unwrap().push((kind, bytes));
            Ok(response)
        })
    }
    fn subscribe(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
        self.inner.subscribe(request)
    }
    fn attach(
        &self,
        request: RemoteAttachRequestV2,
    ) -> BackendFuture<'_, RemoteAttachmentAcceptedV2> {
        self.inner.attach(request)
    }
    fn detach(&self, attachment_id: String) -> BackendFuture<'_, ()> {
        self.inner.detach(attachment_id)
    }
    fn send_binary(&self, frame: RemoteBinaryFrame) -> BackendFuture<'_, ()> {
        self.inner.send_binary(frame)
    }
    fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.inner.next_event()
    }
    fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.inner.next_domain_event()
    }
    fn heartbeat(&self) -> BackendFuture<'_, ()> {
        self.inner.heartbeat()
    }
    fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal) {
        self.inner.apply_lifecycle_signal(signal);
    }
    fn cursors(&self) -> Vec<RemoteStreamCursor> {
        self.inner.cursors()
    }
    fn set_replay_timelines(&self, cursors: Vec<vibex_core::RemoteAgentTimelineCursor>) {
        self.inner.set_replay_timelines(cursors);
    }
    fn rpc_gate(&self) -> Option<Arc<RemoteRpcGate>> {
        self.inner.rpc_gate()
    }
    fn session_catalog(&self) -> Option<Arc<SessionCatalogMirror>> {
        self.inner.session_catalog()
    }
}

fn session_row(
    project: &vibex_core::ProjectRecord,
    workspace: &vibex_core::WorkspaceRecord,
    index: usize,
) -> AgentSession {
    let now = unix_timestamp_ms();
    AgentSession {
        id: VibexSessionId::new(),
        title: format!("Catalogue session {index}"),
        project_id: project.id.clone(),
        workspace_id: workspace.id.clone(),
        workspace_root: workspace.root_path.clone(),
        workspace_mode: workspace.mode,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: now,
        updated_at_ms: now,
        last_message_at_ms: now,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    }
}

/// Syncs and commits, as a caller that installed everything does.
async fn synced(backend: &WebRemoteBackend) -> vibex_backend::SessionCatalogSync {
    let sync = backend.sync_session_catalog(false).await.unwrap();
    if let Some(token) = sync.commit_token {
        backend.commit_session_catalog(token);
    }
    sync
}

async fn next_event(
    events: &mut Box<dyn vibex_backend::BackendEventSubscription>,
) -> BackendResult<Option<BackendEvent>> {
    tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .expect("an event arrives")
}

/// A runtime with a real gateway and the desktop runtime's session bridges,
/// and a counted Direct client connected to it.
struct Harness {
    root: std::path::PathBuf,
    manager: Arc<AgentManager>,
    gateway: RemoteGateway,
    conn: vibex_db::DbConnection,
    backend: WebRemoteBackend,
    calls: Arc<Mutex<Vec<(String, usize)>>>,
    bridges: Vec<tokio::task::JoinHandle<()>>,
}

impl Harness {
    async fn start(permission_level: RemoteDevicePermissionLevel) -> Self {
        let root = std::env::temp_dir().join(format!("vibex-catalog-delta-{}", RequestId::new()));
        std::fs::create_dir_all(&root).unwrap();
        let db_path = root.join("vibex.db");
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let conn = open_database(&db_path).unwrap();
        let gateway_config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        let dispatcher = RemoteDispatcher::with_agent_and_workbench(
            gateway_config.service.clone(),
            manager.clone(),
            RemoteWorkbenchRuntime::new(db_path.clone(), vibex_terminal::TerminalManager::new()),
        );
        let gateway = RemoteGateway::new(
            gateway_config,
            dispatcher,
            &db_path,
            root.join("identity.json"),
        );
        // The desktop runtime's bridges: every session snapshot the manager
        // broadcasts names its row, and every removal names the removed ids.
        let mut updates = manager.subscribe_session_updates();
        let update_gateway = gateway.clone();
        let mut removals = manager.subscribe_session_removals();
        let removal_gateway = gateway.clone();
        let bridges = vec![
            tokio::spawn(async move {
                while let Ok(session) = updates.recv().await {
                    update_gateway
                        .publish_session_catalog_changes([session.id], std::iter::empty())
                        .unwrap();
                }
            }),
            tokio::spawn(async move {
                while let Ok(removed) = removals.recv().await {
                    removal_gateway
                        .publish_session_catalog_changes(std::iter::empty(), removed)
                        .unwrap();
                }
            }),
        ];
        let address = gateway.start().await.unwrap().unwrap();
        let server_identity = gateway.identity().unwrap();
        let seed = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
        let offer = RemoteTrustService::create_pairing_offer(
            &conn,
            &server_identity,
            RemoteCreatePairingOfferRequest {
                permission_level,
                ttl_ms: Some(60_000),
                direct_candidates: Vec::new(),
                relay_candidate: None,
            },
        )
        .unwrap();
        let claim = RemoteTrustService::claim_pairing_offer(
            &conn,
            pairing_claim_request(
                &offer.offer,
                "Catalogue reader",
                seed.public_key_base64(),
                RequestId::new().into_string(),
            )
            .unwrap(),
        )
        .unwrap();
        let identity = ClientDeviceIdentity::from_private_key_base64(
            claim.device.device_id.clone(),
            &seed.private_key_base64(),
        )
        .unwrap();
        let auth = RemoteAuthProof {
            device_id: claim.device.device_id,
            auth_token: claim.device_grant_token,
        };
        let mut config = RemoteClientConfig::new(format!("http://{address}"), auth.clone())
            .with_device_identity(identity);
        config.allow_insecure_local_dev = true;
        config.expected_server_id = Some(server_identity.server_id().to_string());
        config.expected_server_identity_public_key = Some(server_identity.public_key_base64());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(CountingTransport {
            inner: DirectWebSocketTransport::new(config).unwrap(),
            calls: calls.clone(),
        });
        let backend = WebRemoteBackend::new(transport, auth);
        backend.connect().await.unwrap();
        assert!(backend.supports_catalog_delta());
        Self {
            root,
            manager,
            gateway,
            conn,
            backend,
            calls,
            bridges,
        }
    }

    /// Inserts `count` sessions in a new workspace at `name` under the root.
    fn seed(&self, name: &str, count: usize) -> Vec<AgentSession> {
        let workspace_root = self.root.join(name);
        std::fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) = WorkspaceRepository::ensure(
            &self.conn,
            workspace_root.to_str().unwrap(),
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let rows = (0..count)
            .map(|index| session_row(&project, &workspace, index))
            .collect::<Vec<_>>();
        for row in &rows {
            SessionRepository::insert(&self.conn, row).unwrap();
        }
        rows
    }

    async fn stop(self) {
        for bridge in &self.bridges {
            bridge.abort();
        }
        self.backend.disconnect().await.unwrap();
        self.gateway.stop().await.unwrap();
        drop(self.conn);
        let _ = std::fs::remove_dir_all(self.root);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_update_costs_one_event_and_one_small_delta_read() {
    const SESSIONS: usize = 24;
    let harness = Harness::start(RemoteDevicePermissionLevel::ReadOnly).await;
    let rows = harness.seed("catalogue", SESSIONS);
    let Harness {
        manager,
        backend,
        calls,
        ..
    } = &harness;
    let mut events = backend.subscribe().unwrap();

    // What a client without revisions reads for every invalidation.
    let listed = backend.list_sessions(false).await.unwrap();
    assert_eq!(listed.len(), SESSIONS);
    let initial = synced(backend).await;
    assert!(initial.full);
    assert_eq!(initial.sessions.len(), SESSIONS);
    let (list_bytes, full_bytes) = {
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0].0, "list_sessions");
        assert_eq!(calls[1].0, "list_sessions_since");
        (calls[0].1, calls[1].1)
    };

    manager
        .rename_session(RenameAgentSessionRequest {
            session_id: rows[3].id.clone(),
            title: "Renamed on the desktop".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(
        next_event(&mut events).await.unwrap(),
        Some(BackendEvent::ProjectionInvalidated(
            BackendProjection::Sidebar
        )),
        "the update is announced as one sidebar event"
    );
    let reads_before = calls.lock().unwrap().len();
    let delta = synced(backend).await;
    let delta_calls = calls.lock().unwrap()[reads_before..].to_vec();
    assert_eq!(
        delta_calls.len(),
        1,
        "one read answers the event: {delta_calls:?}"
    );
    assert_eq!(delta_calls[0].0, "list_sessions_since");
    let delta_bytes = delta_calls[0].1;
    assert!(!delta.full && delta.sessions_changed);
    assert!(!delta.sidebar_changed && !delta.workspaces_changed);
    assert_eq!(delta.sessions.len(), SESSIONS);
    assert!(
        delta
            .sessions
            .iter()
            .any(|session| session.title == "Renamed on the desktop")
    );
    assert!(
        delta_bytes * 8 < list_bytes,
        "the delta ({delta_bytes} B) is a small fraction of the list ({list_bytes} B)"
    );
    eprintln!(
        "catalogue of {SESSIONS} sessions: ListSessions {list_bytes} B, full ListSessionsSince \
         {full_bytes} B, one-row delta {delta_bytes} B"
    );

    // Once any trailing snapshot of the rename has landed, a sync with nothing
    // new reads an empty delta.
    tokio::time::sleep(Duration::from_millis(500)).await;
    synced(backend).await;
    let quiet = synced(backend).await;
    assert!(!quiet.full && !quiet.sessions_changed);

    harness.stop().await;
}

/// A workspace deletion soft-deletes its sessions behind the Agent manager.
/// The client's catalogue still drops them, and learns the workspace list
/// changed, from one delta read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_deletion_removes_its_sessions_from_the_client_catalogue() {
    let harness = Harness::start(RemoteDevicePermissionLevel::FullControl).await;
    let kept = harness.seed("kept", 2);
    let doomed = harness.seed("doomed", 3);
    let backend = &harness.backend;
    let initial = synced(backend).await;
    assert_eq!(initial.sessions.len(), 5);

    backend
        .delete_workspace(MutationRequest::new(doomed[0].workspace_id.clone()))
        .await
        .unwrap();
    let delta = synced(backend).await;
    assert!(!delta.full, "the removal is a delta, not a reset");
    assert!(delta.sessions_changed && delta.workspaces_changed);
    let mut remaining = delta
        .sessions
        .iter()
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    remaining.sort();
    let mut expected = kept
        .iter()
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(
        remaining, expected,
        "no zombie rows of the deleted workspace"
    );
    harness.stop().await;
}

fn append_agent_messages(root: &std::path::Path, session: &VibexSessionId, count: usize) {
    let mut conn = open_database(&root.join("vibex.db")).unwrap();
    for index in 0..count {
        vibex_db::TimelineRepository::append(
            &mut conn,
            session,
            vibex_core::TimelineSource::Agent,
            vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: format!("message {index}"),
                is_final: true,
            }),
            None,
            None,
            vibex_core::TimelineRedactionState::None,
        )
        .unwrap();
    }
}

/// A reconnect against a runtime with `event_replay_v1`: the open timeline's
/// missed items arrive as live events with no resync, the catalogue position
/// needs none either, and catching the catalogue up is one small read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_replays_the_open_timeline_and_reads_one_catalogue_delta() {
    let harness = Harness::start(RemoteDevicePermissionLevel::ReadOnly).await;
    let rows = harness.seed("replay", 3);
    append_agent_messages(&harness.root, &rows[0].id, 3);
    let backend = &harness.backend;
    assert!(synced(backend).await.full);
    let full_bytes = harness.calls.lock().unwrap().last().unwrap().1;
    backend
        .transport()
        .set_replay_timelines(vec![vibex_core::RemoteAgentTimelineCursor {
            session_id: rows[0].id.clone(),
            after_sequence: 3,
        }]);

    backend.disconnect().await.unwrap();
    append_agent_messages(&harness.root, &rows[0].id, 2);
    harness
        .manager
        .rename_session(RenameAgentSessionRequest {
            session_id: rows[1].id.clone(),
            title: "Renamed while away".to_string(),
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;

    let reads_before = harness.calls.lock().unwrap().len();
    backend.connect().await.unwrap();
    let mut events = backend.subscribe().unwrap();
    let mut replayed = Vec::new();
    while let Ok(event) = tokio::time::timeout(Duration::from_millis(800), events.next()).await {
        match event.unwrap() {
            Some(BackendEvent::Timeline(live)) => {
                assert_eq!(live.session_id, rows[0].id);
                replayed.push(live.sequence);
            }
            // The catalogue moved while the client was away, so a `sidebar`
            // resync is expected; the replayed timeline must not resync.
            Some(BackendEvent::Lagged {
                stream: vibex_backend::BackendEventStream::Timeline,
                ..
            }) => panic!("a replayed reconnect must not resync the timeline"),
            Some(_) => {}
            None => break,
        }
    }
    assert_eq!(replayed, vec![4, 5]);
    let delta = synced(backend).await;
    assert!(!delta.full && delta.sessions_changed);
    assert!(
        delta
            .sessions
            .iter()
            .any(|session| session.title == "Renamed while away")
    );
    let reads = harness.calls.lock().unwrap()[reads_before..].to_vec();
    assert_eq!(
        reads
            .iter()
            .map(|(kind, _)| kind.as_str())
            .collect::<Vec<_>>(),
        vec!["list_sessions_since"],
        "the whole reconnect costs one read"
    );
    eprintln!(
        "reconnect: {} B in one ListSessionsSince delta (a whole read is {full_bytes} B), \
         {} missed timeline items replayed with the handshake",
        reads[0].1,
        replayed.len()
    );

    harness.stop().await;
}
