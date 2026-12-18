#![cfg(not(target_family = "wasm"))]

use std::time::Duration;

use tokio::net::TcpListener;
use vibex_core::{
    AgentId, DeviceId, RelayPeerId, RemoteAgentDeepLinkResolveRequest,
    RemoteAgentDeepLinkResolveResponse, RemoteAgentRequest, RemoteAgentSessionListRequest,
    RemoteAgentSessionListResponse, RemoteAttachRequestV2, RemoteAttachmentKind, RemoteAuthProof,
    RemoteBinaryFrameKind, RemoteCreatePairingOfferRequest, RemoteDeepLinkResolutionStatus,
    RemoteDevicePermissionLevel, RemoteOperationKind, RemotePairingCandidate,
    RemotePairingTransport, RemoteRpcRequestV2, TerminalCreateRequest, TimelinePayload,
    TimelineRedactionState, TimelineSource, WorkspaceMode,
};
use vibex_db::{
    SessionRepository, TimelineRepository, WorkspaceRepository, apply_migrations, open_database,
};
use vibex_desktop_runtime::{RelayClientRuntime, RelayClientSettingsUpdate};
use vibex_relay_server::{RelayServerConfig, build_router};
use vibex_remote::{
    RemoteDispatcher, RemoteGateway, RemoteGatewayConfig, RemoteTrustService,
    RemoteWorkbenchRuntime,
};
use vibex_remote_client::{
    ActiveRemoteRoute, AutoRemoteTransport, AutoRemoteTransportConfig, ChunkedFileReceiver,
    ClientDeviceIdentity, DirectCandidate, FileChunkDescriptor, FileChunkError, FileChunkSink,
    RelayClientConfig, RemoteClientConfig, RemoteConnectionState, RemoteLifecycleSignal,
    RemoteTransport, RemoteTransportEvent, TerminalBinaryBuffer, claim_pairing_offer_via_relay,
    pairing_claim_request,
};
use vibex_terminal::TerminalManager;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_e2ee_remote_v2_handshake_rpc_event_revoke_and_reconnect_smoke() {
    let root = std::env::temp_dir().join(format!(
        "vibex-relay-e2ee-smoke-{}-{}",
        std::process::id(),
        vibex_core::RequestId::new().as_str()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create smoke root");
    let db_path = root.join("vibex.db");
    let identity_path = root.join("desktop-identity.json");
    let workspace_root = root.join("workspace");
    std::fs::create_dir_all(&workspace_root).expect("create workspace");

    let mut connection = open_database(&db_path).expect("open smoke database");
    apply_migrations(&mut connection).expect("apply smoke migrations");
    let manager = std::sync::Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
    let (project, workspace) = WorkspaceRepository::ensure(
        &connection,
        workspace_root.to_str().unwrap(),
        WorkspaceMode::CurrentCheckout,
    )
    .unwrap();
    let workspace_id = workspace.id.clone();
    let file_payload = b"relay-file-transfer-remains-e2ee\n";
    std::fs::write(workspace_root.join("relay-smoke.bin"), file_payload)
        .expect("write Relay file fixture");
    let now = vibex_core::unix_timestamp_ms();
    let session = vibex_core::AgentSession {
        id: vibex_core::VibexSessionId::new(),
        title: "Relay smoke".to_string(),
        project_id: project.id,
        workspace_id: workspace_id.clone(),
        workspace_root: workspace.root_path,
        workspace_mode: workspace.mode,
        agent_id: AgentId::parse("codex").unwrap(),
        state: vibex_core::AgentSessionState::Idle,
        safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: now,
        updated_at_ms: now,
        last_message_at_ms: now,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };
    SessionRepository::insert(&connection, &session).unwrap();

    drop(connection);

    let direct_reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_address = direct_reservation.local_addr().unwrap();
    drop(direct_reservation);
    let direct_url = format!("http://{direct_address}");
    let gateway_config = RemoteGatewayConfig::loopback_enabled(direct_address.to_string());
    let terminal_manager = TerminalManager::with_raw_observation_capacity(128, 64 * 1024);
    let terminal = terminal_manager
        .create(
            &workspace_root,
            TerminalCreateRequest {
                workspace_id: workspace_id.clone(),
                title: Some("Relay terminal smoke".to_string()),
                shell: None,
                cwd: None,
                rows: 24,
                cols: 80,
            },
        )
        .expect("create Relay terminal fixture");
    let terminal_marker = b"relay-terminal-binary-smoke";
    terminal_manager
        .write_bytes(&terminal.id, b"printf 'relay-terminal-binary-smoke\\n'\n")
        .expect("write Relay terminal fixture");
    let dispatcher = RemoteDispatcher::with_agent_and_workbench(
        gateway_config.service.clone(),
        manager.clone(),
        RemoteWorkbenchRuntime::new(&db_path, terminal_manager.clone()),
    );
    let gateway = RemoteGateway::new(gateway_config, dispatcher.clone(), &db_path, identity_path);
    let desktop_identity = gateway.identity().unwrap();
    let relay_runtime =
        RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();

    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_address = relay_listener.local_addr().unwrap();
    let relay_url = format!("http://{relay_address}");
    let relay_server = tokio::spawn(async move {
        // The relay resolves the client address from connect info; the smoke
        // harness has to publish it the same way the binary does.
        axum::serve(
            relay_listener,
            build_router(RelayServerConfig::default())
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let settings = relay_runtime.get_settings().await;
    relay_runtime
        .update_settings(RelayClientSettingsUpdate {
            enabled: Some(true),
            relay_url: Some(Some(relay_url.clone())),
            ..RelayClientSettingsUpdate::default()
        })
        .await
        .unwrap();
    relay_runtime.start().await.unwrap();
    wait_for_pc(&relay_url, &relay_runtime).await;
    // The desktop PC uses its configured room, while the client candidate
    // below pins the same route metadata and persistent PC key.
    let pc_status = relay_runtime.get_status().await;
    let device_seed = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
    let connection = open_database(&db_path).unwrap();
    let offer = RemoteTrustService::create_pairing_offer(
        &connection,
        &desktop_identity,
        RemoteCreatePairingOfferRequest {
            permission_level: RemoteDevicePermissionLevel::ReadOnly,
            ttl_ms: Some(60_000),
            direct_candidates: Vec::new(),
            relay_candidate: Some(RemotePairingCandidate {
                transport: RemotePairingTransport::SelfHostedRelay,
                url: relay_url.clone(),
                relay_room_id: Some(settings.room_id.clone()),
                relay_pc_peer_id: Some(settings.pc_peer_id.clone()),
                relay_pc_public_key: Some(pc_status.pc_public_key.clone()),
            }),
        },
    )
    .unwrap()
    .offer;
    drop(connection);
    let claim_request = pairing_claim_request(
        &offer,
        "Relay smoke device",
        device_seed.public_key_base64(),
        vibex_core::RequestId::new().into_string(),
    )
    .unwrap();
    let claimed = claim_pairing_offer_via_relay(
        relay_url.clone(),
        settings.room_id.clone(),
        RelayPeerId::new(),
        settings.pc_peer_id.clone(),
        pc_status.pc_public_key.clone(),
        claim_request,
        device_seed.clone(),
        true,
    )
    .await
    .expect("Relay-only pairing claim");
    let device = claimed.device;
    let grant_token = claimed.device_grant_token;
    let device_identity = ClientDeviceIdentity::from_private_key_base64(
        device.device_id.clone(),
        &device_seed.private_key_base64(),
    )
    .unwrap();

    let mut remote = RemoteClientConfig::new(
        &relay_url,
        RemoteAuthProof {
            device_id: device.device_id.clone(),
            auth_token: grant_token,
        },
    )
    .with_device_identity(device_identity);
    remote.allow_insecure_local_dev = true;
    remote.expected_server_id = Some(desktop_identity.server_id().to_string());
    remote.expected_server_identity_public_key = Some(desktop_identity.public_key_base64());
    let relay = RelayClientConfig {
        relay_url: relay_url.clone(),
        room_id: settings.room_id,
        local_peer_id: RelayPeerId::new(),
        pc_peer_id: settings.pc_peer_id,
        pc_public_key: Some(pc_status.pc_public_key),
        remote,
    };
    let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
        remote: relay.remote.clone(),
        direct_candidates: vec![DirectCandidate {
            url: direct_url.clone(),
            label: "recovering-direct".to_string(),
            priority: 0,
            tls_certificate_der: None,
        }],
        relay: Some(relay),
    })
    .unwrap();

    let info = match transport.connect().await {
        Ok(info) => info,
        Err(error) => {
            eprintln!("pc relay status: {:?}", relay_runtime.get_status().await);
            if let Ok(response) = reqwest::get(format!("{relay_url}/health")).await {
                eprintln!(
                    "relay health: {}",
                    response.text().await.unwrap_or_default()
                );
            }
            panic!("Relay v2 handshake: {error:?}");
        }
    };
    assert_eq!(info.server_id, desktop_identity.server_id());
    // Both ends advertise `relay_binary_v1`, so the file chunks and terminal
    // output below travel as raw bytes rather than base64 in the envelope.
    assert!(
        info.capabilities
            .iter()
            .any(|capability| capability == vibex_relay::RELAY_CAPABILITY_BINARY_V1)
    );
    assert_eq!(transport.state().state, RemoteConnectionState::Online);
    assert_eq!(transport.active_route(), ActiveRemoteRoute::Relay);
    transport.heartbeat().await.expect("Relay heartbeat");
    // Both ends speak `flow_ack_v1`, so the desktop windows what it sends this
    // device at 64 unacknowledged frames. Far more round trips than that only
    // complete because the device acknowledges what it reads.
    for _ in 0..160 {
        tokio::time::timeout(Duration::from_secs(5), transport.heartbeat())
            .await
            .expect("a windowed Relay stalls without flow acknowledgements")
            .expect("Relay heartbeat");
    }

    let payload = serde_json::to_value(RemoteAgentRequest::ListSessions(
        RemoteAgentSessionListRequest {
            auth: RemoteAuthProof {
                device_id: device.device_id.clone(),
                auth_token: "payload-auth-is-overwritten".to_string(),
            },
            include_archived: Some(false),
            timeline_limit: Some(10),
        },
    ))
    .unwrap();
    let response = transport
        .request(RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(payload),
        ))
        .await
        .expect("Relay RPC");
    let sessions: RemoteAgentSessionListResponse =
        serde_json::from_value(response.payload.unwrap()).unwrap();
    assert_eq!(sessions.sessions.len(), 1);
    assert_eq!(sessions.sessions[0].session.id, session.id);

    let deep_link_payload = serde_json::to_value(RemoteAgentRequest::ResolveOpaqueLocator(
        RemoteAgentDeepLinkResolveRequest {
            auth: RemoteAuthProof {
                device_id: device.device_id.clone(),
                auth_token: "payload-auth-is-overwritten".to_string(),
            },
            notification_id: "relay-notification".to_string(),
            opaque_locator: session.id.as_str().to_string(),
        },
    ))
    .unwrap();
    let deep_link_response = transport
        .request(RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(deep_link_payload),
        ))
        .await
        .expect("Relay authoritative deep-link resolve");
    let deep_link: RemoteAgentDeepLinkResolveResponse =
        serde_json::from_value(deep_link_response.payload.unwrap()).unwrap();
    assert_eq!(
        deep_link.resolution.status,
        RemoteDeepLinkResolutionStatus::Resolved
    );
    assert_eq!(deep_link.resolution.session_id.as_ref(), Some(&session.id));

    let mut connection = open_database(&db_path).unwrap();
    let item = TimelineRepository::append(
        &mut connection,
        &session.id,
        TimelineSource::System,
        TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
            level: vibex_core::SystemNoticeLevel::Info,
            message: "relay-active-event".to_string(),
        }),
        None,
        None,
        TimelineRedactionState::None,
    )
    .unwrap();
    manager.publish_external_timeline_item(item).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(3), transport.next_event())
        .await
        .expect("timeline event timeout")
        .expect("timeline event error")
        .expect("timeline event closed");
    assert!(matches!(event, RemoteTransportEvent::Event(_)));

    let file_attachment_id = "relay-file-download".to_string();
    let file_attachment = transport
        .attach(RemoteAttachRequestV2 {
            attachment_id: file_attachment_id.clone(),
            kind: RemoteAttachmentKind::FileTransfer,
            resource_id: "relay-smoke.bin".to_string(),
            scope_id: Some(workspace_id.as_str().to_string()),
            generation: info.session_epoch,
            after_sequence: 0,
        })
        .await
        .expect("attach Relay file transfer");
    assert_eq!(file_attachment.attachment_id, file_attachment_id);
    let mut file_receiver = ChunkedFileReceiver::new(
        file_attachment_id.clone(),
        1024 * 1024,
        64 * 1024,
        CollectingFileSink::default(),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match transport
                .next_binary_event_for(Some(file_attachment_id.clone()))
                .await
                .expect("Relay file binary event")
            {
                Some(RemoteTransportEvent::Binary(frame)) => {
                    assert_eq!(frame.header.kind, RemoteBinaryFrameKind::FileDownloadChunk);
                    let finished = frame.header.end_of_stream;
                    file_receiver.push_binary_frame(&frame).unwrap();
                    if finished {
                        break;
                    }
                }
                Some(RemoteTransportEvent::Closed) | None => {
                    panic!("Relay closed during file transfer")
                }
                Some(event) => panic!("unexpected Relay file event: {event:?}"),
            }
        }
    })
    .await
    .expect("Relay file transfer timeout");
    let file_sink = file_receiver.into_sink();
    assert!(file_sink.finished);
    assert_eq!(file_sink.bytes, file_payload);
    transport
        .detach(file_attachment_id)
        .await
        .expect("detach Relay file transfer");

    let terminal_attachment_id = "relay-terminal-attachment".to_string();
    let terminal_stream_id = terminal.id.as_str().to_string();
    let terminal_attachment = transport
        .attach(RemoteAttachRequestV2 {
            attachment_id: terminal_attachment_id.clone(),
            kind: RemoteAttachmentKind::Terminal,
            resource_id: terminal_stream_id.clone(),
            scope_id: Some(workspace_id.as_str().to_string()),
            generation: info.session_epoch,
            after_sequence: 1,
        })
        .await
        .expect("attach Relay terminal stream");
    assert_eq!(terminal_attachment.attachment_id, terminal_attachment_id);
    let mut terminal_buffer = TerminalBinaryBuffer::new(terminal.id.clone(), 128, 1);
    let mut terminal_bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match transport
                .next_binary_event_for(Some(terminal_stream_id.clone()))
                .await
                .expect("Relay terminal binary event")
            {
                Some(RemoteTransportEvent::Binary(frame)) => {
                    assert_eq!(frame.header.kind, RemoteBinaryFrameKind::TerminalOutput);
                    terminal_buffer.push_frame(&frame).unwrap();
                    terminal_bytes.extend_from_slice(&frame.payload);
                    if terminal_bytes
                        .windows(terminal_marker.len())
                        .any(|window| window == terminal_marker)
                    {
                        break;
                    }
                }
                Some(RemoteTransportEvent::Closed) | None => {
                    panic!("Relay closed during Terminal streaming")
                }
                Some(event) => panic!("unexpected Relay Terminal event: {event:?}"),
            }
        }
    })
    .await
    .expect("Relay terminal stream timeout");
    assert!(terminal_buffer.take_batch().is_some());
    transport
        .detach(terminal_attachment_id)
        .await
        .expect("detach Relay terminal stream");

    let started_direct = gateway
        .start()
        .await
        .expect("start recovered Direct gateway")
        .expect("Direct gateway address");
    assert_eq!(started_direct, direct_address);
    wait_for_direct(&direct_url).await;
    transport.apply_lifecycle_signal(RemoteLifecycleSignal::NetworkChanged);
    wait_for_route(&transport, ActiveRemoteRoute::Direct).await;
    assert_eq!(transport.state().state, RemoteConnectionState::Online);
    transport
        .heartbeat()
        .await
        .expect("Direct heartbeat after Relay handoff");
    let direct_payload = serde_json::to_value(RemoteAgentRequest::ListSessions(
        RemoteAgentSessionListRequest {
            auth: RemoteAuthProof {
                device_id: device.device_id.clone(),
                auth_token: "payload-auth-is-overwritten".to_string(),
            },
            include_archived: Some(false),
            timeline_limit: Some(10),
        },
    ))
    .unwrap();
    let direct_response = transport
        .request(RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(direct_payload),
        ))
        .await
        .expect("Direct RPC after Relay handoff");
    let direct_sessions: RemoteAgentSessionListResponse =
        serde_json::from_value(direct_response.payload.unwrap()).unwrap();
    assert_eq!(direct_sessions.sessions[0].session.id, session.id);

    gateway
        .stop()
        .await
        .expect("stop Direct gateway for fallback");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let fallback_payload = serde_json::to_value(RemoteAgentRequest::ListSessions(
        RemoteAgentSessionListRequest {
            auth: RemoteAuthProof {
                device_id: device.device_id.clone(),
                auth_token: "payload-auth-is-overwritten".to_string(),
            },
            include_archived: Some(false),
            timeline_limit: Some(10),
        },
    ))
    .unwrap();
    let fallback_response = transport
        .request(RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(fallback_payload),
        ))
        .await
        .expect("offline Direct operation should fall back to Relay");
    let fallback_sessions: RemoteAgentSessionListResponse =
        serde_json::from_value(fallback_response.payload.unwrap()).unwrap();
    assert_eq!(fallback_sessions.sessions[0].session.id, session.id);
    wait_for_route(&transport, ActiveRemoteRoute::Relay).await;
    transport
        .heartbeat()
        .await
        .expect("Relay heartbeat after Direct failure fallback");

    let restored_direct = gateway
        .start()
        .await
        .expect("restore Direct gateway after fallback")
        .expect("restored Direct gateway address");
    assert_eq!(restored_direct, direct_address);
    wait_for_direct(&direct_url).await;
    transport.apply_lifecycle_signal(RemoteLifecycleSignal::NetworkChanged);
    wait_for_route(&transport, ActiveRemoteRoute::Direct).await;
    transport
        .heartbeat()
        .await
        .expect("Direct heartbeat after fallback restoration");

    RemoteTrustService::revoke_device(
        &connection,
        vibex_core::RemoteRevokeDeviceRequest {
            device_id: device.device_id.clone(),
            reason: Some("relay smoke revoke".to_string()),
        },
    )
    .unwrap();
    gateway.disconnect_device(&device.device_id);
    let closed = tokio::time::timeout(Duration::from_secs(3), transport.next_event())
        .await
        .expect("revoke close timeout")
        .expect("revoke event error");
    assert!(matches!(
        closed,
        Some(RemoteTransportEvent::Control(_)) | Some(RemoteTransportEvent::Closed)
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(transport.state().state, RemoteConnectionState::Revoked);

    transport.disconnect().await.unwrap();
    gateway.stop().await.unwrap();
    relay_runtime.stop().await.unwrap();
    terminal_manager.kill(&terminal.id).unwrap();
    relay_server.abort();
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_reconnect_succeeds_while_previous_connection_is_still_open_and_survives_ws_ping() {
    let root = std::env::temp_dir().join(format!(
        "vibex-relay-proxy-reconnect-{}-{}",
        std::process::id(),
        vibex_core::RequestId::new().as_str()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create smoke root");
    let db_path = root.join("vibex.db");
    let identity_path = root.join("desktop-identity.json");
    let workspace_root = root.join("workspace");
    std::fs::create_dir_all(&workspace_root).expect("create workspace");

    let mut connection = open_database(&db_path).expect("open smoke database");
    apply_migrations(&mut connection).expect("apply smoke migrations");
    let manager = std::sync::Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
    let (project, workspace) = WorkspaceRepository::ensure(
        &connection,
        workspace_root.to_str().unwrap(),
        WorkspaceMode::CurrentCheckout,
    )
    .unwrap();
    let now = vibex_core::unix_timestamp_ms();
    let session = vibex_core::AgentSession {
        id: vibex_core::VibexSessionId::new(),
        title: "Relay proxy recovery".to_string(),
        project_id: project.id,
        workspace_id: workspace.id.clone(),
        workspace_root: workspace.root_path,
        workspace_mode: workspace.mode,
        agent_id: AgentId::parse("codex").unwrap(),
        state: vibex_core::AgentSessionState::Idle,
        safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: now,
        updated_at_ms: now,
        last_message_at_ms: now,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };
    SessionRepository::insert(&connection, &session).unwrap();
    drop(connection);

    let direct_reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_address = direct_reservation.local_addr().unwrap();
    drop(direct_reservation);
    let gateway_config = RemoteGatewayConfig::loopback_enabled(direct_address.to_string());
    let terminal_manager = TerminalManager::with_raw_observation_capacity(64, 16 * 1024);
    let dispatcher = RemoteDispatcher::with_agent_and_workbench(
        gateway_config.service.clone(),
        manager.clone(),
        RemoteWorkbenchRuntime::new(&db_path, terminal_manager),
    );
    let gateway = RemoteGateway::new(gateway_config, dispatcher.clone(), &db_path, identity_path);
    let desktop_identity = gateway.identity().unwrap();
    let relay_runtime =
        RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();

    // Use a short heartbeat timeout so the relay server actively sends
    // WebSocket Ping frames (every ~200ms) and enforces device idle timeouts
    // (800ms), proving the client answers Pings with Pongs while idle.
    let relay_config = RelayServerConfig {
        heartbeat_timeout_ms: 400,
        ..RelayServerConfig::default()
    };
    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_address = relay_listener.local_addr().unwrap();
    let relay_url = format!("http://{relay_address}");
    let relay_server = tokio::spawn(async move {
        axum::serve(
            relay_listener,
            build_router(relay_config)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let settings = relay_runtime.get_settings().await;
    relay_runtime
        .update_settings(RelayClientSettingsUpdate {
            enabled: Some(true),
            relay_url: Some(Some(relay_url.clone())),
            heartbeat_interval_ms: Some(150),
            ..RelayClientSettingsUpdate::default()
        })
        .await
        .unwrap();
    relay_runtime.start().await.unwrap();
    wait_for_pc(&relay_url, &relay_runtime).await;

    let pc_status = relay_runtime.get_status().await;
    let device_seed = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
    let connection = open_database(&db_path).unwrap();
    let offer = RemoteTrustService::create_pairing_offer(
        &connection,
        &desktop_identity,
        RemoteCreatePairingOfferRequest {
            permission_level: RemoteDevicePermissionLevel::ReadOnly,
            ttl_ms: Some(60_000),
            direct_candidates: Vec::new(),
            relay_candidate: Some(RemotePairingCandidate {
                transport: RemotePairingTransport::SelfHostedRelay,
                url: relay_url.clone(),
                relay_room_id: Some(settings.room_id.clone()),
                relay_pc_peer_id: Some(settings.pc_peer_id.clone()),
                relay_pc_public_key: Some(pc_status.pc_public_key.clone()),
            }),
        },
    )
    .unwrap()
    .offer;
    drop(connection);
    let claim_request = pairing_claim_request(
        &offer,
        "Relay proxy toggle phone",
        device_seed.public_key_base64(),
        vibex_core::RequestId::new().into_string(),
    )
    .unwrap();
    let claimed = claim_pairing_offer_via_relay(
        relay_url.clone(),
        settings.room_id.clone(),
        RelayPeerId::new(),
        settings.pc_peer_id.clone(),
        pc_status.pc_public_key.clone(),
        claim_request,
        device_seed.clone(),
        true,
    )
    .await
    .expect("Relay-only pairing claim");
    let device_identity = ClientDeviceIdentity::from_private_key_base64(
        claimed.device.device_id.clone(),
        &device_seed.private_key_base64(),
    )
    .unwrap();

    // Persist a single fixed `local_peer_id`, matching what mobile stores on
    // disk across cold restarts.
    let persisted_peer_id = RelayPeerId::new();
    let build_transport = || {
        let mut remote = RemoteClientConfig::new(
            &relay_url,
            RemoteAuthProof {
                device_id: claimed.device.device_id.clone(),
                auth_token: claimed.device_grant_token.clone(),
            },
        )
        .with_device_identity(device_identity.clone());
        remote.allow_insecure_local_dev = true;
        remote.expected_server_id = Some(desktop_identity.server_id().to_string());
        remote.expected_server_identity_public_key = Some(desktop_identity.public_key_base64());
        let relay = RelayClientConfig {
            relay_url: relay_url.clone(),
            room_id: settings.room_id.clone(),
            local_peer_id: persisted_peer_id.clone(),
            pc_peer_id: settings.pc_peer_id.clone(),
            pc_public_key: Some(pc_status.pc_public_key.clone()),
            remote: remote.clone(),
        };
        AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote,
            direct_candidates: Vec::new(),
            relay: Some(relay),
        })
        .unwrap()
    };

    let first = build_transport();
    first.connect().await.expect("first Relay connect");
    assert_eq!(first.state().state, RemoteConnectionState::Online);

    // Stay idle across multiple server-initiated WebSocket Ping intervals
    // (400ms * 2 = 800ms idle timeout). The client must answer Pings with Pongs
    // and stay Online instead of disconnecting.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(
        first.state().state,
        RemoteConnectionState::Online,
        "idle Relay client must survive server WebSocket Pings"
    );
    first.heartbeat().await.expect("first heartbeat after idle");

    // Leave `first` open (mimicking a half-open proxy connection left on the
    // relay server) and open a brand-new transport using the exact same
    // persisted credential bundle (mimicking killing & reopening mobile app).
    let second = build_transport();
    second
        .connect()
        .await
        .expect("reconnect must succeed even while prior Relay socket is still open");
    assert_eq!(second.state().state, RemoteConnectionState::Online);
    second.heartbeat().await.expect("second heartbeat");

    let payload = serde_json::to_value(RemoteAgentRequest::ListSessions(
        RemoteAgentSessionListRequest {
            auth: RemoteAuthProof {
                device_id: claimed.device.device_id.clone(),
                auth_token: "overwritten".to_string(),
            },
            include_archived: Some(false),
            timeline_limit: Some(10),
        },
    ))
    .unwrap();
    let response = second
        .request(RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(payload),
        ))
        .await
        .expect("RPC over reconnected Relay transport");
    let sessions: RemoteAgentSessionListResponse =
        serde_json::from_value(response.payload.unwrap()).unwrap();
    assert_eq!(sessions.sessions.len(), 1);
    assert_eq!(sessions.sessions[0].session.id, session.id);

    second.disconnect().await.unwrap();
    first.disconnect().await.unwrap();
    gateway.stop().await.unwrap();
    relay_runtime.stop().await.unwrap();
    relay_server.abort();
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_server_disallowing_phone_live_preview_blocks_pc_and_mobile_even_when_any_route() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vibex_core::RemoteDeviceRpcRequestV2;
    use vibex_remote_client::RelayE2eeTransport;

    let root = std::env::temp_dir().join(format!(
        "vibex-relay-preview-policy-{}-{}",
        std::process::id(),
        vibex_core::RequestId::new().as_str()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let db_path = root.join("vibex.db");
    let identity_path = root.join("remote-identity.json");
    let workspace_root = root.join("workspace");
    std::fs::create_dir_all(&workspace_root).unwrap();

    let mut connection = open_database(&db_path).unwrap();
    apply_migrations(&mut connection).unwrap();
    drop(connection);

    let direct_reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_address = direct_reservation.local_addr().unwrap();
    drop(direct_reservation);
    let gateway_config = RemoteGatewayConfig::loopback_enabled(direct_address.to_string());
    let terminal_manager = TerminalManager::with_raw_observation_capacity(64, 16 * 1024);
    let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
    let dispatcher = RemoteDispatcher::with_agent_and_workbench(
        gateway_config.service.clone(),
        manager,
        RemoteWorkbenchRuntime::new(&db_path, terminal_manager),
    );
    let gateway = RemoteGateway::new(gateway_config, dispatcher.clone(), &db_path, identity_path);
    gateway.set_relay_live_preview(true).unwrap();
    let desktop_identity = gateway.identity().unwrap();
    let relay_runtime =
        RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();

    let relay_config = RelayServerConfig {
        allow_phone_live_preview: false,
        ..RelayServerConfig::default()
    };
    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_address = relay_listener.local_addr().unwrap();
    let relay_url = format!("http://{relay_address}");
    let relay_server = tokio::spawn(async move {
        axum::serve(
            relay_listener,
            build_router(relay_config)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let settings = relay_runtime.get_settings().await;
    relay_runtime
        .update_settings(RelayClientSettingsUpdate {
            enabled: Some(true),
            relay_url: Some(Some(relay_url.clone())),
            ..RelayClientSettingsUpdate::default()
        })
        .await
        .unwrap();
    relay_runtime.start().await.unwrap();
    wait_for_pc(&relay_url, &relay_runtime).await;

    // Connecting to a Relay server with `allow_phone_live_preview = false`
    // must automatically propagate the server restriction into RemoteGateway.
    assert!(
        !gateway.relay_server_live_preview_allowed(),
        "gateway must observe phoneLivePreview=false from Relay /api/info"
    );

    let pc_status = relay_runtime.get_status().await;
    let device_seed = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
    let connection = open_database(&db_path).unwrap();
    let offer = RemoteTrustService::create_pairing_offer(
        &connection,
        &desktop_identity,
        RemoteCreatePairingOfferRequest {
            permission_level: RemoteDevicePermissionLevel::FullControl,
            ttl_ms: Some(60_000),
            direct_candidates: Vec::new(),
            relay_candidate: Some(RemotePairingCandidate {
                transport: RemotePairingTransport::SelfHostedRelay,
                url: relay_url.clone(),
                relay_room_id: Some(settings.room_id.clone()),
                relay_pc_peer_id: Some(settings.pc_peer_id.clone()),
                relay_pc_public_key: Some(pc_status.pc_public_key.clone()),
            }),
        },
    )
    .unwrap()
    .offer;
    drop(connection);
    let claim_request = pairing_claim_request(
        &offer,
        "Relay preview policy phone",
        device_seed.public_key_base64(),
        vibex_core::RequestId::new().into_string(),
    )
    .unwrap();
    let claimed = claim_pairing_offer_via_relay(
        relay_url.clone(),
        settings.room_id.clone(),
        RelayPeerId::new(),
        settings.pc_peer_id.clone(),
        pc_status.pc_public_key.clone(),
        claim_request,
        device_seed.clone(),
        true,
    )
    .await
    .expect("Relay pairing claim");
    let device_identity = ClientDeviceIdentity::from_private_key_base64(
        claimed.device.device_id.clone(),
        &device_seed.private_key_base64(),
    )
    .unwrap();

    let mut remote = RemoteClientConfig::new(
        &relay_url,
        RemoteAuthProof {
            device_id: claimed.device.device_id.clone(),
            auth_token: claimed.device_grant_token.clone(),
        },
    )
    .with_device_identity(device_identity);
    remote.allow_insecure_local_dev = true;
    remote.expected_server_id = Some(desktop_identity.server_id().to_string());
    remote.expected_server_identity_public_key = Some(desktop_identity.public_key_base64());
    let mobile_transport = RelayE2eeTransport::new(RelayClientConfig {
        relay_url: relay_url.clone(),
        room_id: settings.room_id.clone(),
        local_peer_id: RelayPeerId::new(),
        pc_peer_id: settings.pc_peer_id.clone(),
        pc_public_key: Some(pc_status.pc_public_key.clone()),
        remote,
    })
    .unwrap();
    let rpc_handler_calls = Arc::new(AtomicUsize::new(0));
    let calls_clone = Arc::clone(&rpc_handler_calls);
    mobile_transport.set_device_rpc_handler(Some(Arc::new(move |_req| {
        calls_clone.fetch_add(1, Ordering::SeqCst);
    })));
    mobile_transport
        .connect()
        .await
        .expect("mobile Relay connect");

    // Wait for the PC gateway to register the Relay device connection.
    for _ in 0..100 {
        if gateway
            .connected_device_capabilities()
            .iter()
            .any(|dev| dev.device_id == claimed.device.device_id)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 1. PC-side enforcement: even with local `relay_live_preview = true`
    // (Any route), stream_start is rejected locally before hitting the wire.
    let pc_err = gateway
        .call_device_rpc(
            &claimed.device.device_id,
            RemoteDeviceRpcRequestV2::new("device.phone.stream_start", None, 5_000, None),
        )
        .await
        .expect_err("PC gateway must reject stream_start when Relay disallows live preview");
    assert_eq!(pc_err.code, "remote_relay_server_live_preview_disabled");
    assert_eq!(rpc_handler_calls.load(Ordering::SeqCst), 0);

    // 2. Mobile-side defense-in-depth: even if an older PC client ignored
    // `phoneLivePreview=false` and sent `device.phone.stream_start` over Relay,
    // mobile rejects it with the same server error code without starting a stream.
    gateway.set_relay_server_live_preview(true);
    let outcome = gateway
        .call_device_rpc(
            &claimed.device.device_id,
            RemoteDeviceRpcRequestV2::new("device.phone.stream_start", None, 5_000, None),
        )
        .await
        .expect("mobile should answer with a failure RPC response");
    assert!(!outcome.response.ok);
    assert_eq!(
        outcome.response.error.as_ref().map(|e| e.code.as_str()),
        Some("remote_relay_server_live_preview_disabled")
    );
    assert_eq!(rpc_handler_calls.load(Ordering::SeqCst), 0);

    mobile_transport.disconnect().await.unwrap();
    relay_runtime.stop().await.unwrap();
    assert!(
        gateway.relay_server_live_preview_allowed(),
        "stopping Relay must reset the server live-preview restriction"
    );
    gateway.stop().await.unwrap();
    relay_server.abort();
    let _ = std::fs::remove_dir_all(root);
}

async fn wait_for_pc(relay_url: &str, runtime: &RelayClientRuntime) {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    for _ in 0..100 {
        if runtime.get_status().await.state
            == vibex_desktop_runtime::RelayClientConnectionState::Connected
            && let Ok(response) = client.get(format!("{relay_url}/health")).send().await
            && let Ok(response) = response.error_for_status()
            && let Ok(health) = response
                .json::<vibex_relay_server::RelayHealthStatus>()
                .await
            && health.active_rooms == 1
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("PC Relay client did not connect");
}

async fn wait_for_direct(direct_url: &str) {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    for _ in 0..100 {
        if let Ok(response) = client.get(format!("{direct_url}/api/v2/info")).send().await
            && response.status().is_success()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("Direct gateway did not become reachable");
}

async fn wait_for_route(transport: &AutoRemoteTransport, expected: ActiveRemoteRoute) {
    for _ in 0..150 {
        if transport.active_route() == expected
            && transport.state().state == RemoteConnectionState::Online
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "Auto transport did not switch routes: expected {expected:?}, actual {:?}, state {:?}",
        transport.active_route(),
        transport.state()
    );
}

#[derive(Default)]
struct CollectingFileSink {
    bytes: Vec<u8>,
    finished: bool,
}

impl FileChunkSink for CollectingFileSink {
    fn write_chunk(
        &mut self,
        _descriptor: &FileChunkDescriptor,
        bytes: &[u8],
    ) -> Result<(), FileChunkError> {
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn finish(&mut self, _checksum_sha256: Option<&str>) -> Result<(), FileChunkError> {
        self.finished = true;
        Ok(())
    }

    fn cancel(&mut self) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_inflight_rpc_can_invoke_reverse_device_rpc_without_deadlocking() {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, OnceLock};

    struct ReverseDeviceRpcComposerSource {
        gateway: Arc<OnceLock<RemoteGateway>>,
        target_device: Arc<OnceLock<DeviceId>>,
    }

    impl vibex_remote::RemoteAgentCommandDiscoverySource for ReverseDeviceRpcComposerSource {
        fn discover_commands<'life0, 'async_trait>(
            &'life0 self,
            _request: vibex_core::AgentCommandDiscoverRequest,
        ) -> Pin<
            Box<
                dyn Future<Output = vibex_core::VibexResult<vibex_core::AgentCommandDiscovery>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                let gateway = self
                    .gateway
                    .get()
                    .expect("gateway must be initialized")
                    .clone();
                let device_id = self
                    .target_device
                    .get()
                    .expect("target device must be initialized")
                    .clone();
                let outcome = gateway
                    .call_device_rpc(
                        &device_id,
                        vibex_core::RemoteDeviceRpcRequestV2::new(
                            "device.phone.status",
                            None,
                            3_000,
                            None,
                        ),
                    )
                    .await?;
                let ready = outcome
                    .response
                    .result
                    .as_ref()
                    .and_then(|value| value.get("ready"))
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                Ok(vibex_core::AgentCommandDiscovery {
                    response: vibex_core::AgentCommandDiscoverResponse {
                        entries: Vec::new(),
                        diagnostics: Vec::new(),
                    },
                    slash_commands: ready,
                    skills: false,
                    quick_phrases: Vec::new(),
                    delegation_entries: Vec::new(),
                    session_entries: Vec::new(),
                })
            })
        }
    }

    let root = std::env::temp_dir().join(format!(
        "vibex-relay-reverse-rpc-smoke-{}-{}",
        std::process::id(),
        vibex_core::RequestId::new().as_str()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create smoke root");
    let db_path = root.join("vibex.db");
    let identity_path = root.join("desktop-identity.json");

    let mut connection = open_database(&db_path).expect("open smoke database");
    apply_migrations(&mut connection).expect("apply smoke migrations");
    drop(connection);

    let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
    let gateway_slot = Arc::new(OnceLock::new());
    let target_device_slot = Arc::new(OnceLock::new());
    let source = Arc::new(ReverseDeviceRpcComposerSource {
        gateway: gateway_slot.clone(),
        target_device: target_device_slot.clone(),
    });

    let gateway_config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
    let dispatcher = RemoteDispatcher::with_agent_manager(gateway_config.service.clone(), manager)
        .with_composer_command_source(source);
    let gateway = RemoteGateway::new(gateway_config, dispatcher.clone(), &db_path, identity_path);
    let _ = gateway_slot.set(gateway.clone());
    let desktop_identity = gateway.identity().unwrap();
    let relay_runtime =
        RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();

    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_address = relay_listener.local_addr().unwrap();
    let relay_url = format!("http://{relay_address}");
    let relay_server = tokio::spawn(async move {
        axum::serve(
            relay_listener,
            build_router(RelayServerConfig::default())
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let settings = relay_runtime.get_settings().await;
    relay_runtime
        .update_settings(RelayClientSettingsUpdate {
            enabled: Some(true),
            relay_url: Some(Some(relay_url.clone())),
            ..RelayClientSettingsUpdate::default()
        })
        .await
        .unwrap();
    relay_runtime.start().await.unwrap();
    wait_for_pc(&relay_url, &relay_runtime).await;

    let pc_status = relay_runtime.get_status().await;
    let device_seed = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
    let connection = open_database(&db_path).unwrap();
    let offer = RemoteTrustService::create_pairing_offer(
        &connection,
        &desktop_identity,
        RemoteCreatePairingOfferRequest {
            permission_level: RemoteDevicePermissionLevel::FullControl,
            ttl_ms: Some(60_000),
            direct_candidates: Vec::new(),
            relay_candidate: Some(RemotePairingCandidate {
                transport: RemotePairingTransport::SelfHostedRelay,
                url: relay_url.clone(),
                relay_room_id: Some(settings.room_id.clone()),
                relay_pc_peer_id: Some(settings.pc_peer_id.clone()),
                relay_pc_public_key: Some(pc_status.pc_public_key.clone()),
            }),
        },
    )
    .unwrap()
    .offer;
    drop(connection);

    let claim_request = pairing_claim_request(
        &offer,
        "Relay phone device",
        device_seed.public_key_base64(),
        vibex_core::RequestId::new().into_string(),
    )
    .unwrap();
    let claimed = claim_pairing_offer_via_relay(
        relay_url.clone(),
        settings.room_id.clone(),
        RelayPeerId::new(),
        settings.pc_peer_id.clone(),
        pc_status.pc_public_key.clone(),
        claim_request,
        device_seed.clone(),
        true,
    )
    .await
    .expect("Relay-only pairing claim");

    let device = claimed.device;
    let _ = target_device_slot.set(device.device_id.clone());
    let grant_token = claimed.device_grant_token;
    let device_identity = ClientDeviceIdentity::from_private_key_base64(
        device.device_id.clone(),
        &device_seed.private_key_base64(),
    )
    .unwrap();

    vibex_remote_client::set_extra_client_capability(
        vibex_core::REMOTE_CAPABILITY_ANDROID_VSCREEN_V1,
        true,
    );

    let auth = RemoteAuthProof {
        device_id: device.device_id.clone(),
        auth_token: grant_token,
    };
    let mut remote =
        RemoteClientConfig::new(&relay_url, auth.clone()).with_device_identity(device_identity);
    remote.allow_insecure_local_dev = true;
    remote.expected_server_id = Some(desktop_identity.server_id().to_string());
    remote.expected_server_identity_public_key = Some(desktop_identity.public_key_base64());

    let transport = Arc::new(
        vibex_remote_client::RelayE2eeTransport::new(RelayClientConfig {
            relay_url: relay_url.clone(),
            room_id: settings.room_id,
            local_peer_id: RelayPeerId::new(),
            pc_peer_id: settings.pc_peer_id,
            pc_public_key: Some(pc_status.pc_public_key),
            remote,
        })
        .unwrap(),
    );

    let (device_rpc_seen_tx, device_rpc_seen_rx) = tokio::sync::oneshot::channel::<String>();
    let device_rpc_seen_tx = Arc::new(std::sync::Mutex::new(Some(device_rpc_seen_tx)));
    let handler_transport = transport.clone();
    transport.set_device_rpc_handler(Some(Arc::new(move |request| {
        if let Some(tx) = device_rpc_seen_tx.lock().unwrap().take() {
            let _ = tx.send(request.method.clone());
        }
        let responder = handler_transport.clone();
        tokio::spawn(async move {
            let _ = responder
                .send_device_rpc_response(vibex_core::RemoteDeviceRpcResponseV2::success(
                    request.request_id,
                    Some(serde_json::json!({ "ready": true })),
                    false,
                ))
                .await;
        });
    })));

    transport
        .connect()
        .await
        .expect("Relay transport handshake");

    let rpc = RemoteRpcRequestV2::new(
        RemoteOperationKind::AgentSession,
        Some(
            serde_json::to_value(RemoteAgentRequest::DiscoverCommands(
                vibex_core::RemoteAgentDiscoverCommandsRequest {
                    auth,
                    request: vibex_core::AgentCommandDiscoverRequest {
                        agent_id: None,
                        provider_profile_id: None,
                        session_id: None,
                        workspace_id: None,
                        trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                        query: Some("/".to_string()),
                        limit: Some(5),
                    },
                },
            ))
            .unwrap(),
        ),
    );

    let response = tokio::time::timeout(Duration::from_secs(5), transport.request(rpc))
        .await
        .expect("in-flight Relay RPC invoking reverse DeviceRpc must not deadlock")
        .expect("Relay RPC should succeed");
    assert!(response.error.is_none());
    let decoded: vibex_core::RemoteAgentDiscoverCommandsResponse =
        serde_json::from_value(response.payload.expect("payload")).unwrap();
    assert!(
        decoded.discovery.slash_commands,
        "outer RPC should observe ready=true from reverse DeviceRpcResponse"
    );
    let seen_method = tokio::time::timeout(Duration::from_secs(1), device_rpc_seen_rx)
        .await
        .expect("mobile device RPC handler must have received reverse call")
        .unwrap();
    assert_eq!(seen_method, "device.phone.status");

    let _ = transport.disconnect().await;
    let _ = relay_runtime.stop().await;
    relay_server.abort();
    let _ = std::fs::remove_dir_all(&root);
}
