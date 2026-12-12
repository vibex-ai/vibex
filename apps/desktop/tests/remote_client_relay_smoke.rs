#![cfg(not(target_family = "wasm"))]

//! Stack-level smoke for pairing a desktop with another desktop over its
//! self-hosted Relay: a real Relay server, the host's Relay client bound to a
//! real gateway, a relay-only `#/pair/` offer claimed by the same function the
//! "Connect with pairing link" dialog drives, and a `WebRemoteBackend` built
//! from the persisted credential completing the end-to-end encrypted Remote v2
//! handshake and an authenticated RPC through the Relay.

use std::time::Duration;

use tokio::net::TcpListener;
use vibex_agent::AgentManager;
use vibex_backend::AgentBackend as _;
use vibex_core::{
    RemoteCreatePairingOfferRequest, RemoteDevicePermissionLevel, RemotePairingCandidate,
    RemotePairingTransport,
};
use vibex_db::{apply_migrations, open_database};
use vibex_desktop::remote_client::{DesktopRemoteCredentialStore, claim_desktop_pairing_offer};
use vibex_desktop_runtime::{
    RelayClientConnectionState, RelayClientRuntime, RelayClientSettingsUpdate,
};
use vibex_relay_server::{RelayServerConfig, build_router};
use vibex_remote::{RemoteDispatcher, RemoteGateway, RemoteGatewayConfig, RemoteTrustService};
use vibex_remote_client::RemoteConnectionState;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_offer_claim_connects_web_remote_backend_through_the_relay() {
    let root = std::env::temp_dir().join(format!(
        "vibex-desktop-relay-offer-{}-{}",
        std::process::id(),
        vibex_core::RequestId::new().as_str()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create test directory");
    let db_path = root.join("db.sqlite");
    let identity_path = root.join("identity.json");
    let mut conn = open_database(&db_path).expect("open test database");
    apply_migrations(&mut conn).expect("apply test migrations");
    drop(conn);

    // The host desktop: a gateway whose dispatcher answers Relay traffic.
    let direct_reservation = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("reserve gateway port");
    let direct_address = direct_reservation.local_addr().expect("reserved address");
    drop(direct_reservation);
    let gateway_config = RemoteGatewayConfig::loopback_enabled(direct_address.to_string());
    let agent_manager = std::sync::Arc::new(AgentManager::new(&db_path).expect("agent manager"));
    let dispatcher =
        RemoteDispatcher::with_agent_manager(gateway_config.service.clone(), agent_manager);
    let gateway = RemoteGateway::new(gateway_config, dispatcher.clone(), &db_path, &identity_path);
    let identity = gateway.identity().expect("gateway identity");
    let relay_runtime =
        RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).expect("relay client");

    // A real Relay server on loopback.
    let relay_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind relay listener");
    let relay_url = format!(
        "http://{}",
        relay_listener.local_addr().expect("relay addr")
    );
    let relay_server = tokio::spawn(async move {
        axum::serve(
            relay_listener,
            build_router(RelayServerConfig::default())
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .expect("relay server");
    });
    let settings = relay_runtime.get_settings().await;
    relay_runtime
        .update_settings(RelayClientSettingsUpdate {
            enabled: Some(true),
            relay_url: Some(Some(relay_url.clone())),
            ..RelayClientSettingsUpdate::default()
        })
        .await
        .expect("enable relay client");
    relay_runtime.start().await.expect("start relay client");
    wait_for_host(&relay_runtime).await;
    let pc_status = relay_runtime.get_status().await;

    // The host mints a relay-only offer, exactly what "Connect a mobile
    // device" renders when only the Relay is enabled.
    let conn = open_database(&db_path).expect("reopen database");
    let offer = RemoteTrustService::create_pairing_offer(
        &conn,
        &identity,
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
    .expect("create pairing offer");
    drop(conn);
    let link = format!("vibex://open/self_hosted_relay{}", offer.launch_fragment);

    let credential = tokio::time::timeout(
        Duration::from_secs(20),
        claim_desktop_pairing_offer(link.clone(), true),
    )
    .await
    .expect("claim within timeout")
    .expect("claim relay pairing offer");
    assert_eq!(credential.expected_server_id, identity.server_id());
    assert_eq!(
        credential.record.server_identity_public_key.as_deref(),
        Some(identity.public_key_base64().as_str()),
        "the credential pins the identity the offer advertised"
    );
    assert!(credential.is_relay_only());
    let saved_relay = credential.relay.as_ref().expect("relay route saved");
    // The host normalizes candidate URLs when it mints the offer.
    assert_eq!(saved_relay.url.trim_end_matches('/'), relay_url);
    assert_eq!(saved_relay.room_id, settings.room_id);
    assert_eq!(saved_relay.pc_public_key, pc_status.pc_public_key);
    let config = credential.transport_config().expect("transport config");
    assert!(
        config.direct_candidates.is_empty(),
        "a relay-only runtime has no Direct candidate"
    );

    // The credential persists and restores into an identical record.
    let store = DesktopRemoteCredentialStore::new(&root);
    store.save(&credential).expect("save credential");
    let restored = store.load().expect("restore credential");
    assert_eq!(restored, credential);

    // Reuse of the one-time offer is rejected through the Relay too.
    let reused = tokio::time::timeout(
        Duration::from_secs(20),
        claim_desktop_pairing_offer(link, true),
    )
    .await
    .expect("reuse within timeout");
    assert!(reused.is_err(), "a claimed offer must be single-use");

    // The backend built from the restored credential completes the end-to-end
    // encrypted handshake and an authenticated RPC through the Relay.
    let backend = restored.backend().expect("remote backend");
    let server_info = tokio::time::timeout(Duration::from_secs(20), backend.connect())
        .await
        .expect("connect within timeout")
        .expect("relay handshake");
    assert_eq!(server_info.server_id, credential.expected_server_id);
    assert_eq!(
        backend.connection_state().state,
        RemoteConnectionState::Online
    );
    let sessions = tokio::time::timeout(Duration::from_secs(10), backend.list_sessions(false))
        .await
        .expect("list within timeout")
        .expect("list sessions");
    assert!(sessions.is_empty(), "a fresh runtime has no sessions");

    relay_runtime.stop().await.ok();
    relay_server.abort();
    let _ = std::fs::remove_dir_all(&root);
}

async fn wait_for_host(runtime: &RelayClientRuntime) {
    for _ in 0..250 {
        if runtime.get_status().await.state == RelayClientConnectionState::Connected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("host Relay client did not connect");
}
