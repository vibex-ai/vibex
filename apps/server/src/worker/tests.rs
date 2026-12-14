use std::path::PathBuf;
use std::sync::Arc;

use tokio::net::TcpListener;
use vibex_core::{
    ComputeExecStatusResponse, REMOTE_CAPABILITY_COMPUTE_EXEC_V1, REMOTE_DEVICE_RPC_EXEC_STATUS,
    RemoteAgentRequest, RemoteAgentSessionListRequest, RemoteAuthProof, RemoteClientType,
    RemoteCreatePairingCodeRequest, RemoteDevicePermissionLevel, RemoteDeviceRpcRequestV2,
    RemoteOperationKind, RemoteRpcRequestV2, RequestId,
};
use vibex_db::{apply_migrations, open_database};
use vibex_remote::{
    RemoteDispatcher, RemoteGateway, RemoteGatewayConfig, RemoteServiceConfig, RemoteTrustService,
};
use vibex_remote_client::{
    DirectWebSocketTransport, RemoteClientConfig, RemoteTransport, claim_pairing_code_with_identity,
};

use super::*;

/// A platform with fixed answers, so the status a runtime receives can be
/// compared field by field.
struct FixedPlatform;

impl WorkerPlatform for FixedPlatform {
    fn os(&self) -> String {
        "linux".to_string()
    }

    fn arch(&self) -> String {
        "aarch64".to_string()
    }

    fn shells(&self) -> Vec<String> {
        vec!["sh".to_string(), "bash".to_string()]
    }

    fn cpus(&self) -> Option<u32> {
        Some(12)
    }
}

fn scratch_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "vibex-compute-worker-{label}-{}-{}",
        std::process::id(),
        RequestId::new().as_str()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

struct LoopbackRuntime {
    gateway: RemoteGateway,
    base_url: String,
    db_path: PathBuf,
    root: PathBuf,
}

impl LoopbackRuntime {
    async fn start() -> Self {
        let root = scratch_dir("runtime");
        let db_path = root.join("db.sqlite");
        let identity_path = root.join("identity.json");
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        drop(conn);

        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = reservation.local_addr().unwrap();
        drop(reservation);
        let service = RemoteServiceConfig {
            enabled: true,
            bind_addr: address.to_string(),
            ..RemoteServiceConfig::default()
        };
        let dispatcher = RemoteDispatcher::new(service.clone());
        let mut gateway_config = RemoteGatewayConfig::loopback_enabled(address.to_string());
        gateway_config.service = service;
        let gateway = RemoteGateway::new(gateway_config, dispatcher, &db_path, &identity_path);
        let bound = gateway.start().await.unwrap().unwrap();
        Self {
            gateway,
            base_url: format!("http://{bound}"),
            db_path,
            root,
        }
    }

    fn worker_code(&self) -> String {
        let conn = open_database(&self.db_path).unwrap();
        RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000))
            .unwrap()
            .pairing_code
    }

    fn client_code(&self) -> String {
        let conn = open_database(&self.db_path).unwrap();
        RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap()
        .pairing_code
    }

    async fn stop(self) {
        let _ = self.gateway.stop().await;
        let _ = std::fs::remove_dir_all(self.root);
    }
}

fn list_sessions_rpc(auth: RemoteAuthProof) -> RemoteRpcRequestV2 {
    RemoteRpcRequestV2::new(
        RemoteOperationKind::AgentSession,
        Some(
            serde_json::to_value(RemoteAgentRequest::ListSessions(
                RemoteAgentSessionListRequest {
                    auth,
                    include_archived: None,
                    timeline_limit: Some(0),
                },
            ))
            .unwrap(),
        ),
    )
}

/// The code a failed request reports, whether the transport surfaced it as an
/// error response or as a failed future.
async fn rpc_error_code(
    transport: &DirectWebSocketTransport,
    request: RemoteRpcRequestV2,
) -> String {
    match transport.request(request).await {
        Ok(response) => response
            .error
            .map(|error| error.error.code)
            .unwrap_or_else(|| "ok".to_string()),
        Err(error) => error.code,
    }
}

#[test]
fn worker_answers_status_and_refuses_everything_else() {
    let request = RemoteDeviceRpcRequestV2::new(REMOTE_DEVICE_RPC_EXEC_STATUS, None, 5_000, None);
    let response = handle_device_rpc(&FixedPlatform, &request);
    assert!(response.ok);
    assert_eq!(response.request_id, request.request_id);
    let status: ComputeExecStatusResponse =
        serde_json::from_value(response.result.unwrap()).unwrap();
    assert_eq!(status.protocol, REMOTE_CAPABILITY_COMPUTE_EXEC_V1);
    assert_eq!(status.os, "linux");
    assert_eq!(status.arch, "aarch64");
    assert_eq!(status.shells, vec!["sh", "bash"]);
    assert_eq!(status.capacity.cpus, Some(12));
    assert!(!status.capacity.accepting_jobs);

    let submit = RemoteDeviceRpcRequestV2::new("device.exec.submit", None, 5_000, None);
    let refused = handle_device_rpc(&FixedPlatform, &submit);
    assert!(!refused.ok);
    assert_eq!(
        refused.error.unwrap().code,
        "compute_exec_method_unsupported"
    );
    let phone = RemoteDeviceRpcRequestV2::new("device.phone.observe", None, 5_000, None);
    assert_eq!(
        handle_device_rpc(&FixedPlatform, &phone)
            .error
            .unwrap()
            .code,
        "remote_device_rpc_method_unsupported"
    );
}

#[test]
fn worker_command_parsing_requires_one_pairing_target() {
    let args = |values: &[&str]| {
        values
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
    };
    assert!(matches!(
        WorkerCommand::parse(&args(&["pair", "--link", "vibex://pair#/code/x"])).unwrap(),
        WorkerCommand::Pair {
            target: WorkerPairTarget::Link(_),
            ..
        }
    ));
    assert!(matches!(
        WorkerCommand::parse(&args(&[
            "pair",
            "--runtime",
            "https://runtime.example",
            "--code",
            "123-456-789",
            "--name",
            "rack-7"
        ]))
        .unwrap(),
        WorkerCommand::Pair {
            target: WorkerPairTarget::Code { .. },
            display_name: Some(_),
            ..
        }
    ));
    assert_eq!(
        WorkerCommand::parse(&args(&["pair", "--runtime", "https://runtime.example"]))
            .unwrap_err()
            .code,
        "worker_pair_target_invalid"
    );
    assert!(matches!(
        WorkerCommand::parse(&args(&["status", "--json"])).unwrap(),
        WorkerCommand::Status { json: true }
    ));
    assert_eq!(
        WorkerCommand::parse(&args(&["serve"])).unwrap_err().code,
        "worker_subcommand_unknown"
    );
    // A flag never swallows the next flag as its value.
    for line in [
        &["pair", "--link", "vibex://pair#/code/x", "--name", "--json"][..],
        &["pair", "--link", "--name", "rack-7"][..],
        &["runtimes", "--home"][..],
        &["run", "--home", "--allow-insecure-loopback"][..],
    ] {
        assert_eq!(
            WorkerCommand::parse(&args(line)).unwrap_err().code,
            "worker_option_value_missing",
            "{line:?}"
        );
    }
    // The one-time code never reaches a debug log.
    let debug = format!(
        "{:?}",
        WorkerPairTarget::Code {
            runtime_url: "https://runtime.example".to_string(),
            code: "123-456-789".to_string(),
        }
    );
    assert!(!debug.contains("123-456-789"));
}

#[test]
fn worker_store_round_trips_replaces_by_runtime_and_redacts_secrets() {
    let home = scratch_dir("store");
    let store = WorkerStore::new(home.join("nested"));
    assert!(store.load().unwrap().is_empty());
    let record = WorkerRuntimeRecord {
        server_url: "https://runtime.example".to_string(),
        server_id: "server-a".to_string(),
        server_identity_public_key: "server-key".to_string(),
        server_display_name: "studio".to_string(),
        device_id: DeviceId::new(),
        grant_token: "grant-secret".to_string(),
        identity_private_key: "identity-secret".to_string(),
        pinned_tls_certificate_der: None,
        paired_at_ms: 1,
    };
    store.upsert(record.clone()).unwrap();
    let mut repaired = record.clone();
    repaired.grant_token = "grant-secret-2".to_string();
    store.upsert(repaired.clone()).unwrap();
    assert_eq!(store.load().unwrap(), vec![repaired]);

    let debug = format!("{record:?}");
    assert!(!debug.contains("grant-secret"));
    assert!(!debug.contains("identity-secret"));
    // Each save goes through its own temporary file, and none is left behind.
    let leftovers = std::fs::read_dir(home.join("nested"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(leftovers, vec![WORKER_STORE_FILE.to_string()]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn private_file_write_refuses_an_existing_file_and_sets_its_mode() {
    let home = scratch_dir("private-file");
    let path = home.join("secret.json");
    // A file already at the path (with whatever mode it was given) is never
    // written through.
    std::fs::write(&path, b"planted").unwrap();
    assert_eq!(
        write_private_file(&path, b"secret").unwrap_err().code,
        "worker_store_write_failed"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"planted");
    std::fs::remove_file(&path).unwrap();

    write_private_file(&path, b"secret").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(std::fs::read(&path).unwrap(), b"secret");
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn connect_failures_that_retrying_cannot_fix_stop_the_runtime_loop() {
    for code in [
        "remote_device_revoked",
        "remote_device_unknown",
        "remote_auth_invalid",
        "remote_handshake_refused",
        "remote_device_role_mismatch",
    ] {
        assert!(connect_error_is_final(code), "{code}");
    }
    for code in [
        "remote_socket_closed",
        "remote_http_unreachable",
        "remote_handshake_timeout",
        "remote_rate_limited",
    ] {
        assert!(!connect_error_is_final(code), "{code}");
    }
    assert!(same_runtime_url(
        "https://Runtime.example/",
        " https://runtime.example"
    ));
    assert!(!same_runtime_url(
        "https://runtime.example",
        "https://runtime.example:8443"
    ));
}

/// The Phase 1 acceptance path over a real loopback gateway: a runtime mints
/// a worker code, the worker claims it and connects as `compute_worker`, the
/// runtime reads `device.exec.status` through `call_device_rpc`, and the
/// worker can call nothing on the runtime. Codes only bind their own kind of
/// device, in both directions, and a refused claim consumes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compute_worker_pairs_connects_and_answers_status_end_to_end() {
    let runtime = LoopbackRuntime::start().await;
    let worker_code = runtime.worker_code();
    let client_code = runtime.client_code();

    // A phone, desktop, or terminal cannot claim a worker code...
    let refused = claim_pairing_code_with_identity(
        runtime.base_url.clone(),
        worker_code.clone(),
        "Pixel",
        true,
        None,
    )
    .await
    .expect_err("a client must not claim a compute-worker code");
    assert_eq!(refused.code, "remote_pairing_role_mismatch");
    // ...and a worker cannot claim a client code.
    let refused = pair_with_runtime(
        WorkerPairTarget::Code {
            runtime_url: runtime.base_url.clone(),
            code: client_code.clone(),
        },
        "build-box",
        true,
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "remote_pairing_role_mismatch");

    // Neither refusal consumed its code.
    let record = pair_with_runtime(
        WorkerPairTarget::Code {
            runtime_url: runtime.base_url.clone(),
            code: worker_code,
        },
        "build-box",
        true,
        &[],
    )
    .await
    .expect("the worker claims its own code");
    let phone = claim_pairing_code_with_identity(
        runtime.base_url.clone(),
        client_code,
        "Pixel",
        true,
        None,
    )
    .await
    .expect("the client claims its own code");

    let home = scratch_dir("worker-home");
    let store = WorkerStore::new(home.clone());
    store.upsert(record.clone()).unwrap();
    let record = store.load().unwrap().remove(0);

    let worker = connect_worker(&record, Arc::new(FixedPlatform), true)
        .await
        .expect("worker connects as a compute worker");
    let server_info = worker.server_info().expect("handshake completed");
    assert!(
        server_info.device_permissions.is_empty(),
        "a compute worker is granted no action class: {:?}",
        server_info.device_permissions
    );
    let connected = runtime
        .gateway
        .connected_device_capabilities()
        .into_iter()
        .find(|device| device.device_id == record.device_id)
        .expect("worker is connected");
    assert!(
        connected
            .capabilities
            .iter()
            .any(|capability| capability == REMOTE_CAPABILITY_COMPUTE_EXEC_V1)
    );

    // The runtime reads the worker's status through the reverse device RPC.
    let outcome = runtime
        .gateway
        .call_device_rpc(
            &record.device_id,
            RemoteDeviceRpcRequestV2::new(REMOTE_DEVICE_RPC_EXEC_STATUS, None, 5_000, None),
        )
        .await
        .expect("device.exec.status reaches the worker");
    assert!(outcome.response.ok, "{:?}", outcome.response.error);
    let status: ComputeExecStatusResponse =
        serde_json::from_value(outcome.response.result.unwrap()).unwrap();
    assert_eq!(status, worker_status(&FixedPlatform));

    // Any business RPC from the worker is denied, whatever it asks for.
    let worker_auth = RemoteAuthProof {
        device_id: record.device_id.clone(),
        auth_token: record.grant_token.clone(),
    };
    assert_eq!(
        rpc_error_code(&worker, list_sessions_rpc(worker_auth)).await,
        "remote_permission_denied"
    );

    // A client advertising the compute capability does not get it honoured,
    // and is not denied for its role: its own RPC gets past the role gate.
    let phone_identity = phone.identity.clone();
    let mut phone_config = RemoteClientConfig::new(
        runtime.base_url.clone(),
        RemoteAuthProof {
            device_id: phone.response.device.device_id.clone(),
            auth_token: phone.response.auth_token.clone(),
        },
    )
    .with_device_identity(phone_identity.clone());
    phone_config.allow_insecure_local_dev = true;
    phone_config.expected_server_id = Some(record.server_id.clone());
    phone_config.extra_capabilities = vec![REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string()];
    let phone_transport = DirectWebSocketTransport::new(phone_config.clone()).unwrap();
    let phone_info = phone_transport.connect().await.expect("client connects");
    assert!(!phone_info.device_permissions.is_empty());
    let unroutable = runtime
        .gateway
        .call_device_rpc(
            &phone.response.device.device_id,
            RemoteDeviceRpcRequestV2::new(REMOTE_DEVICE_RPC_EXEC_STATUS, None, 5_000, None),
        )
        .await
        .expect_err("device.exec never routes to a client");
    assert_eq!(unroutable.code, "remote_device_capability_unavailable");
    assert_ne!(
        rpc_error_code(
            &phone_transport,
            list_sessions_rpc(phone_config.auth.clone())
        )
        .await,
        "remote_permission_denied"
    );
    let _ = phone_transport.disconnect().await;

    // The hello must agree with the stored role in both directions.
    let _ = worker.disconnect().await;
    // The refusal reaches the caller as a final error, not as a dropped
    // socket, so `worker run` stops instead of retrying it forever.
    let mut impostor = worker_client_config(&record, true).unwrap();
    impostor.client_type = RemoteClientType::Native;
    let refused = DirectWebSocketTransport::new(impostor)
        .unwrap()
        .connect()
        .await
        .expect_err("a worker credential must not connect as a client");
    assert_eq!(refused.code, "remote_handshake_refused");
    assert!(connect_error_is_final(&refused.code));
    let mut impostor = phone_config;
    impostor.client_type = RemoteClientType::ComputeWorker;
    let refused = DirectWebSocketTransport::new(impostor)
        .unwrap()
        .connect()
        .await
        .expect_err("a client credential must not connect as a compute worker");
    assert_eq!(refused.code, "remote_handshake_refused");
    // The refusals above came from the client type alone: the same worker
    // credential still connects when it says what it is.
    let worker = connect_worker(&record, Arc::new(FixedPlatform), true)
        .await
        .expect("the worker reconnects as a compute worker");
    let _ = worker.disconnect().await;

    runtime.stop().await;
    let _ = std::fs::remove_dir_all(home);
}

/// A worker that pairs with the same runtime again presents the identity it
/// stored, so the runtime replaces the grant on the existing row instead of
/// leaving an orphaned active device behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn re_pairing_a_worker_reuses_its_device_row() {
    let runtime = LoopbackRuntime::start().await;
    let target = |code: String| WorkerPairTarget::Code {
        runtime_url: runtime.base_url.clone(),
        code,
    };
    let first = pair_with_runtime(target(runtime.worker_code()), "build-box", true, &[])
        .await
        .unwrap();
    let second = pair_with_runtime(
        target(runtime.worker_code()),
        "build-box",
        true,
        std::slice::from_ref(&first),
    )
    .await
    .unwrap();
    assert_eq!(second.device_id, first.device_id);
    assert_eq!(second.identity_private_key, first.identity_private_key);
    assert_ne!(second.grant_token, first.grant_token);
    let conn = open_database(&runtime.db_path).unwrap();
    let devices = vibex_db::RemoteDeviceRepository::list(&conn).unwrap();
    assert_eq!(devices.len(), 1, "no orphaned device row: {devices:?}");
    drop(conn);

    // The superseded grant no longer connects; the new one does.
    let stale = connect_worker(&first, Arc::new(FixedPlatform), true)
        .await
        .expect_err("the replaced grant must not connect");
    assert!(connect_error_is_final(&stale.code), "{}", stale.code);
    let worker = connect_worker(&second, Arc::new(FixedPlatform), true)
        .await
        .expect("the new grant connects");
    let _ = worker.disconnect().await;

    runtime.stop().await;
}

/// `worker run` stops on its own once no runtime will take it: a deleted
/// device is final, and with nothing left to serve the worker exits instead
/// of idling until Ctrl-C.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_run_exits_once_every_runtime_refuses_it() {
    let runtime = LoopbackRuntime::start().await;
    let record = pair_with_runtime(
        WorkerPairTarget::Code {
            runtime_url: runtime.base_url.clone(),
            code: runtime.worker_code(),
        },
        "build-box",
        true,
        &[],
    )
    .await
    .unwrap();
    let conn = open_database(&runtime.db_path).unwrap();
    RemoteTrustService::delete_device(
        &conn,
        vibex_core::RemoteDeleteDeviceRequest {
            device_id: record.device_id.clone(),
            reason: None,
        },
    )
    .unwrap();
    drop(conn);

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        serve_until(
            vec![record],
            Arc::new(FixedPlatform),
            true,
            std::future::pending(),
        ),
    )
    .await
    .expect("a worker with no runtime left must not wait for Ctrl-C");
    assert_eq!(outcome.unwrap_err().code, "worker_runtimes_stopped");

    runtime.stop().await;
}
