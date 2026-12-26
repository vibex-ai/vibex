//! `ComputeRuntime` against a real loopback gateway and a scripted compute
//! worker. The worker side answers the job protocol from memory (its own
//! engine is tested in `vibex-server`), so these run on every platform.

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;

use tokio::net::TcpListener;
use vibex_core::{
    AgentId, AgentSessionSafety, AgentSessionState, ComputeJobState, ComputeWipeReason,
    ComputeWipeReceipt, ComputeWorkerCapacity, ComputeWorkerLimits, ComputeWorkerQueue,
    PermissionResolution, REMOTE_CAPABILITY_COMPUTE_EXEC_V1, RemoteAuthProof, RemoteClientType,
    RemoteDeviceRpcResponseV2, WorkspaceMode,
};
use vibex_db::{SessionRepository, WorkspaceRepository};
use vibex_remote::{
    RemoteDispatcher, RemoteGatewayConfig, RemoteServiceConfig, RemoteTrustService,
};
use vibex_remote_client::{
    DirectWebSocketTransport, RemoteClientConfig, RemoteTransport,
    claim_compute_worker_pairing_code,
};

use super::*;

/// What the scripted worker remembers about one job.
#[derive(Default)]
struct FakeJob {
    command: String,
    expected_chunks: u64,
    received_chunks: u64,
    received_bytes: u64,
    state: Option<ComputeJobState>,
    receipt: Option<ComputeWipeReceipt>,
}

#[derive(Default)]
struct FakeWorker {
    jobs: StdMutex<HashMap<String, FakeJob>>,
    next: StdMutex<u64>,
    seen_methods: StdMutex<Vec<String>>,
}

impl FakeWorker {
    fn receipt(job_id: &str, reason: ComputeWipeReason, bytes: u64) -> ComputeWipeReceipt {
        ComputeWipeReceipt {
            job_id: job_id.to_string(),
            reason,
            removed_files: 3,
            removed_dirs: 4,
            removed_symlinks: 0,
            removed_bytes: bytes,
            manifest_sha256: Some("ab".repeat(32)),
            received_bytes: bytes,
            verified_absent: true,
            wiped_at_ms: unix_timestamp_ms(),
            error_code: None,
        }
    }

    fn view(job_id: &str, job: &FakeJob) -> ComputeJobView {
        ComputeJobView {
            job_id: job_id.to_string(),
            state: job.state.unwrap_or(ComputeJobState::Receiving),
            queue_position: None,
            created_at_ms: 1,
            started_at_ms: None,
            finished_at_ms: None,
            exit_code: (job.state == Some(ComputeJobState::Succeeded)).then_some(0),
            signal: None,
            error_code: None,
            output_bytes: if job.state == Some(ComputeJobState::Succeeded) {
                6
            } else {
                0
            },
            received_bytes: job.received_bytes,
            expected_bytes: 0,
            receipt: job.receipt.clone(),
        }
    }

    fn answer(&self, request: &RemoteDeviceRpcRequestV2) -> RemoteDeviceRpcResponseV2 {
        self.seen_methods
            .lock()
            .unwrap()
            .push(request.method.clone());
        let params = request.params.clone().unwrap_or(Value::Null);
        let ok = |value: Value| {
            RemoteDeviceRpcResponseV2::success(request.request_id.clone(), Some(value), false)
        };
        let mut jobs = self.jobs.lock().unwrap();
        match ComputeExecMethod::parse(&request.method) {
            Some(ComputeExecMethod::Status) => {
                ok(serde_json::to_value(ComputeExecStatusResponse {
                    worker_version: "test".to_string(),
                    protocol: REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
                    os: "linux".to_string(),
                    arch: "x86_64".to_string(),
                    shells: vec!["sh".to_string()],
                    capacity: ComputeWorkerCapacity {
                        cpus: Some(8),
                        max_concurrent_jobs: 1,
                        accepting_jobs: true,
                    },
                    queue: ComputeWorkerQueue::default(),
                    jobs_unavailable_reason: None,
                    limits: Some(ComputeWorkerLimits {
                        max_timeout_ms: 3_600_000,
                        max_output_bytes: 1024 * 1024,
                        max_disk_bytes: 1024 * 1024 * 1024,
                        max_upload_bytes: 1024 * 1024 * 1024,
                    }),
                    env_allowlist: vec!["RUST_LOG".to_string()],
                })
                .unwrap())
            }
            Some(ComputeExecMethod::Submit) => {
                let submit: ComputeExecSubmitRequest = serde_json::from_value(params).unwrap();
                let mut next = self.next.lock().unwrap();
                *next += 1;
                let job_id = format!("worker-job-{next}");
                let job = FakeJob {
                    command: submit.job.command.clone().unwrap_or_default(),
                    expected_chunks: submit.parts.iter().map(|part| part.chunk_count).sum(),
                    ..FakeJob::default()
                };
                let view = Self::view(&job_id, &job);
                jobs.insert(job_id, job);
                ok(serde_json::to_value(view).unwrap())
            }
            Some(ComputeExecMethod::UploadChunk) => {
                let chunk: ComputeExecUploadChunkRequest = serde_json::from_value(params).unwrap();
                let data = base64::engine::general_purpose::STANDARD
                    .decode(chunk.data_base64.as_bytes())
                    .unwrap();
                assert_eq!(
                    hex_sha256(&data),
                    chunk.sha256,
                    "every chunk carries its own hash"
                );
                let job = jobs.get_mut(&chunk.job_id).unwrap();
                job.received_chunks += 1;
                job.received_bytes += data.len() as u64;
                if job.received_chunks == job.expected_chunks {
                    job.state = Some(ComputeJobState::Running);
                }
                ok(serde_json::to_value(Self::view(&chunk.job_id, job)).unwrap())
            }
            Some(ComputeExecMethod::Read) => {
                let read: ComputeExecJobRequest = serde_json::from_value(params).unwrap();
                let job = jobs.get_mut(&read.job_id).unwrap();
                let mut output = Vec::new();
                if job.state == Some(ComputeJobState::Running) && !job.command.contains("sleep") {
                    job.state = Some(ComputeJobState::Succeeded);
                    job.receipt = Some(Self::receipt(
                        &read.job_id,
                        ComputeWipeReason::Completed,
                        job.received_bytes,
                    ));
                }
                if job.state == Some(ComputeJobState::Succeeded) && read.after_offset == 0 {
                    output.push(vibex_core::ComputeOutputChunk {
                        stream: vibex_core::ComputeOutputStream::Stdout,
                        offset: 0,
                        len: 6,
                        text: "hello\n".to_string(),
                    });
                }
                let next_offset = if job.state == Some(ComputeJobState::Succeeded) {
                    6
                } else {
                    0
                };
                ok(serde_json::to_value(ComputeExecReadResponse {
                    job: Self::view(&read.job_id, job),
                    output,
                    next_offset,
                    truncated_before: 0,
                })
                .unwrap())
            }
            Some(ComputeExecMethod::Cancel) => {
                let cancel: ComputeExecJobRequest = serde_json::from_value(params).unwrap();
                let job = jobs.get_mut(&cancel.job_id).unwrap();
                job.state = Some(ComputeJobState::Cancelled);
                job.receipt = Some(Self::receipt(
                    &cancel.job_id,
                    ComputeWipeReason::Cancelled,
                    job.received_bytes,
                ));
                ok(serde_json::to_value(Self::view(&cancel.job_id, job)).unwrap())
            }
            Some(ComputeExecMethod::Release) => {
                let release: ComputeExecJobRequest = serde_json::from_value(params).unwrap();
                ok(serde_json::to_value(Self::view(
                    &release.job_id,
                    jobs.get(&release.job_id).unwrap(),
                ))
                .unwrap())
            }
            Some(ComputeExecMethod::ListJobs) => ok(json!({ "jobs": [] })),
            None => RemoteDeviceRpcResponseV2::failure(
                request.request_id.clone(),
                "compute_exec_method_unsupported",
                "unsupported",
                false,
            ),
        }
    }
}

struct Harness {
    compute: Arc<ComputeRuntime>,
    manager: Arc<AgentManager>,
    gateway: RemoteGateway,
    worker: Arc<DirectWebSocketTransport>,
    fake: Arc<FakeWorker>,
    device_id: String,
    directory: tempfile::TempDir,
}

impl Harness {
    async fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("runtime.db");
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = reservation.local_addr().unwrap();
        drop(reservation);
        let service = RemoteServiceConfig {
            enabled: true,
            bind_addr: address.to_string(),
            ..RemoteServiceConfig::default()
        };
        let mut gateway_config = RemoteGatewayConfig::loopback_enabled(address.to_string());
        gateway_config.service = service.clone();
        let gateway = RemoteGateway::new(
            gateway_config,
            RemoteDispatcher::new(service),
            &db_path,
            directory.path().join("identity.json"),
        );
        let bound = gateway.start().await.unwrap().unwrap();
        let base_url = format!("http://{bound}");
        let code = {
            let conn = vibex_db::open_database(&db_path).unwrap();
            RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000))
                .unwrap()
                .pairing_code
        };
        let bundle = claim_compute_worker_pairing_code(
            base_url.clone(),
            code,
            "build-box",
            true,
            None,
            None,
        )
        .await
        .unwrap();
        let mut config = RemoteClientConfig::new(
            base_url,
            RemoteAuthProof {
                device_id: bundle.response.device.device_id.clone(),
                auth_token: bundle.response.auth_token.clone(),
            },
        )
        .with_device_identity(bundle.identity.clone());
        config.client_type = RemoteClientType::ComputeWorker;
        config.extra_capabilities = vec![
            REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
            REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1.to_string(),
        ];
        config.allow_insecure_local_dev = true;
        config.expected_server_id = Some(bundle.server_id.clone());
        let worker = Arc::new(DirectWebSocketTransport::new(config).unwrap());
        let fake = Arc::new(FakeWorker::default());
        let responder = Arc::downgrade(&worker);
        let answering = fake.clone();
        worker.set_device_rpc_handler(Some(Arc::new(move |request: RemoteDeviceRpcRequestV2| {
            let response = answering.answer(&request);
            let responder = responder.clone();
            tokio::spawn(async move {
                if let Some(transport) = responder.upgrade() {
                    let _ = transport.send_device_rpc_response(response).await;
                }
            });
        })));
        worker.connect().await.unwrap();
        let compute = ComputeRuntime::new(
            directory.path().join("home"),
            manager.clone(),
            gateway.clone(),
        );
        compute.start().unwrap();
        Self {
            compute,
            manager,
            gateway,
            worker,
            fake,
            device_id: bundle.response.device.device_id.as_str().to_string(),
            directory,
        }
    }

    /// A session whose workspace is a git checkout with two files.
    fn session(&self, name: &str) -> AgentSession {
        self.session_in(name, None)
    }

    /// A session working in `sub` (a subdirectory) of the `name` checkout.
    fn session_in(&self, name: &str, sub: Option<&str>) -> AgentSession {
        let root = self.directory.path().join(name);
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&root)
                .status()
                .expect("git is installed")
                .success()
        );
        std::fs::write(root.join("Cargo.toml"), b"[package]\nname = \"x\"\n").unwrap();
        std::fs::write(root.join("src/lib.rs"), b"pub fn f() {}\n").unwrap();
        let root = sub.map_or(root.clone(), |sub| root.join(sub));
        let conn = vibex_db::open_database(self.manager.database_path()).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &root, WorkspaceMode::CurrentCheckout).unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: name.to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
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
        };
        SessionRepository::insert(&conn, &session).unwrap();
        session
    }

    /// Waits for the approval card of `session` and answers it.
    async fn answer_approval(
        &self,
        session: &AgentSession,
        response: PermissionResponseKind,
    ) -> PermissionRequest {
        for _ in 0..400 {
            let conn = vibex_db::open_database(self.manager.database_path()).unwrap();
            let ids = {
                let mut statement = conn
                    .prepare("SELECT request_id FROM permission_requests WHERE session_id = ?1")
                    .unwrap();
                statement
                    .query_map([session.id.as_str()], |row| row.get::<_, String>(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect::<Vec<_>>()
            };
            for id in ids {
                let id = RequestId::parse(&id).unwrap();
                let request = PermissionRepository::get_request(&conn, &id)
                    .unwrap()
                    .unwrap();
                if request.status == PermissionRequestStatus::Pending {
                    PermissionRepository::resolve(
                        &conn,
                        &PermissionResolution {
                            request_id: request.id.clone(),
                            session_id: session.id.clone(),
                            response,
                            responder_device_id: None,
                            provider_resolution_id: None,
                            note: None,
                            resolved_at_ms: unix_timestamp_ms(),
                            responder: None,
                        },
                    )
                    .unwrap();
                    return request;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no approval card was raised");
    }

    async fn settle(&self, session: &AgentSession, job_ref: &str) -> Value {
        for _ in 0..100 {
            let view = self
                .compute
                .job(&session.id, &json!({ "jobRef": job_ref, "waitMs": 2_000 }))
                .await
                .unwrap();
            if job_states::is_terminal(view["state"].as_str().unwrap()) {
                return view;
            }
        }
        panic!("job {job_ref} never settled");
    }

    fn cards(&self, session: &AgentSession) -> Vec<PermissionRequest> {
        let conn = vibex_db::open_database(self.manager.database_path()).unwrap();
        let ids = {
            let mut statement = conn
                .prepare("SELECT request_id FROM permission_requests WHERE session_id = ?1")
                .unwrap();
            statement
                .query_map([session.id.as_str()], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<_>>()
        };
        ids.into_iter()
            .map(|id| {
                PermissionRepository::get_request(&conn, &RequestId::parse(&id).unwrap())
                    .unwrap()
                    .unwrap()
            })
            .collect()
    }

    async fn wait_for_state(&self, session: &AgentSession, job_ref: &str, state: &str) {
        for _ in 0..400 {
            let view = self
                .compute
                .job(&session.id, &json!({ "jobRef": job_ref }))
                .await
                .unwrap();
            if view["state"] == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("job {job_ref} never reached {state}");
    }

    fn audit_summaries(&self) -> Vec<String> {
        let conn = vibex_db::open_database(self.manager.database_path()).unwrap();
        let mut statement = conn
            .prepare("SELECT redacted_summary FROM remote_audit_logs WHERE target_id LIKE 'compute_%' ORDER BY created_at_ms")
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    async fn stop(self) {
        let _ = self.worker.disconnect().await;
        let _ = self.gateway.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_job_ships_the_checkout_runs_and_returns_its_receipt() {
    let harness = Harness::start().await;
    let session = harness.session("app");

    // Paired and connected is not enough: a human must enable the worker.
    let workers = harness.compute.list_workers().unwrap();
    assert_eq!(workers.len(), 1);
    assert!(workers[0].connected && workers[0].runs_jobs && !workers[0].enabled);
    assert_eq!(harness.compute.availability(&session.id), (false, false));
    let refused = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k0", "command": "cargo test" }),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, vibex_use_codes::CAPABILITY_UNAVAILABLE);

    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .unwrap();
    assert_eq!(harness.compute.availability(&session.id), (true, false));

    let started = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "cargo test", "env": { "RUST_LOG": "debug" } }),
        )
        .await
        .unwrap();
    let job_ref = started["jobRef"].as_str().unwrap().to_string();
    assert!(job_ref.starts_with("vibex://job/"));

    // The card names the worker, the command, the env keys (never values)
    // and what is shipped.
    let card = harness
        .answer_approval(&session, PermissionResponseKind::AlwaysAllowForSession)
        .await;
    let detail = |label: &str| {
        card.details
            .iter()
            .find(|detail| detail.label == label)
            .map(|detail| detail.value.clone())
            .unwrap()
    };
    assert!(card.title.contains("build-box"));
    assert_eq!(card.risk_category, PermissionRiskCategory::Command);
    assert!(detail("Worker").contains(&harness.device_id));
    assert_eq!(detail("Command"), "cargo test");
    assert_eq!(detail("Environment"), "RUST_LOG");
    assert!(
        detail("Files shipped").starts_with("2 files")
            && detail("Files shipped").ends_with("Cargo.toml, src/lib.rs"),
        "{}",
        detail("Files shipped")
    );
    assert!(
        !format!("{card:?}").contains("debug"),
        "env values never reach the card"
    );

    let done = harness.settle(&session, &job_ref).await;
    assert_eq!(done["state"], "succeeded");
    assert_eq!(done["exitCode"], 0);
    assert_eq!(done["output"], "hello\n");
    assert_eq!(done["receipt"]["verifiedAbsent"], true);
    assert_eq!(done["receipt"]["reason"], "completed");
    assert!(
        !harness
            .directory
            .path()
            .join("home")
            .join("compute-jobs")
            .join(job_ref.trim_start_matches("vibex://job/"))
            .exists(),
        "the staging copy is deleted"
    );
    let methods = harness.fake.seen_methods.lock().unwrap().clone();
    assert!(methods.iter().any(|method| method == "device.exec.release"));
    assert_eq!(harness.compute.availability(&session.id), (true, true));

    // Ledger and per-call audit rows.
    let jobs = harness.compute.list_jobs(10).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].state, "succeeded");
    assert!(
        jobs[0]
            .receipt
            .as_ref()
            .is_some_and(|receipt| receipt.verified_absent)
    );
    let audit = harness.audit_summaries();
    assert!(
        audit
            .iter()
            .any(|row| row.contains("enabled for agent jobs")),
        "{audit:?}"
    );
    assert!(
        audit
            .iter()
            .any(|row| row.contains("submitted to worker 'build-box'")
                && row.contains("env keys [RUST_LOG]")),
        "{audit:?}"
    );
    assert!(
        audit
            .iter()
            .any(|row| row.contains("wipe receipt") && row.contains("verified absent: true")),
        "{audit:?}"
    );
    assert!(
        !audit.iter().any(|row| row.contains("debug")),
        "env values are never audited"
    );

    // A retry with the same key and arguments is the same job; different
    // arguments under the key are refused.
    let replay = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "cargo test", "env": { "RUST_LOG": "debug" }, "waitMs": 10 }),
        )
        .await
        .unwrap();
    assert_eq!(replay["jobRef"], job_ref);
    assert_eq!(replay["replayed"], true);
    let conflict = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "cargo build" }),
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code, vibex_use_codes::IDEMPOTENCY_PAYLOAD_CONFLICT);

    // Another session can neither read nor cancel the job.
    let other = harness.session("other");
    assert_eq!(
        harness
            .compute
            .job(&other.id, &json!({ "jobRef": job_ref }))
            .await
            .unwrap_err()
            .code,
        vibex_use_codes::NOT_FOUND_OR_NOT_AUTHORIZED
    );
    assert_eq!(
        harness
            .compute
            .cancel_for_session(&other.id, &json!({ "jobRef": job_ref }))
            .await
            .unwrap_err()
            .code,
        vibex_use_codes::NOT_FOUND_OR_NOT_AUTHORIZED
    );

    // "Always allow for this session" covers the next run on this worker:
    // no second card. Cancelling it kills, wipes and returns the receipt.
    let long = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k2", "command": "sleep 600" }),
        )
        .await
        .unwrap();
    let long_ref = long["jobRef"].as_str().unwrap().to_string();
    for _ in 0..200 {
        let view = harness
            .compute
            .job(&session.id, &json!({ "jobRef": long_ref }))
            .await
            .unwrap();
        if view["state"] == "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let cancelled = harness
        .compute
        .cancel_for_session(
            &session.id,
            &json!({ "jobRef": long_ref, "reason": "taking too long" }),
        )
        .await
        .unwrap();
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["receipt"]["reason"], "cancelled");
    let audit = harness.audit_summaries();
    assert!(
        audit
            .iter()
            .any(|row| row.contains("cancel requested: taking too long")),
        "{audit:?}"
    );
    let conn = vibex_db::open_database(harness.manager.database_path()).unwrap();
    let cards: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM permission_requests WHERE session_id = ?1",
            [session.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cards, 1, "the session grant skipped the second card");
    drop(conn);

    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_denied_job_never_reaches_the_worker_and_is_audited() {
    let harness = Harness::start().await;
    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .unwrap();
    let session = harness.session("denied");

    // Env names the worker does not allow are refused before anything ships.
    let refused = harness
        .compute
        .exec(&session, &json!({ "idempotencyKey": "k0", "command": "env", "env": { "AWS_SECRET_ACCESS_KEY": "x" } }))
        .await
        .unwrap_err();
    assert_eq!(refused.code, compute_codes::ENV_DENIED);
    // Escaping the workspace is refused before anything ships.
    let refused = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k0", "command": "ls", "cwd": "../elsewhere" }),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, compute_codes::PATH_INVALID);

    let started = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "make deploy" }),
        )
        .await
        .unwrap();
    let job_ref = started["jobRef"].as_str().unwrap().to_string();
    harness
        .answer_approval(&session, PermissionResponseKind::Deny)
        .await;
    let done = harness.settle(&session, &job_ref).await;
    assert_eq!(done["state"], "denied");
    assert!(
        done.get("receipt").is_none(),
        "nothing was shipped, so nothing was wiped"
    );
    let methods = harness.fake.seen_methods.lock().unwrap().clone();
    assert!(
        !methods.iter().any(|method| method == "device.exec.submit"),
        "a denied job is never submitted: {methods:?}"
    );
    let audit = harness.audit_summaries();
    assert!(
        audit.iter().any(|row| row.contains("was not approved")),
        "{audit:?}"
    );

    // Disabling the worker hides the tool again.
    harness
        .compute
        .set_worker_enabled(&harness.device_id, false)
        .unwrap();
    assert_eq!(harness.compute.availability(&session.id), (false, true));
    harness.stop().await;
}

#[test]
fn the_output_mirror_pages_by_offset_and_drops_the_oldest_output() {
    let mut mirror = OutputMirror::default();
    mirror.push(0, 6, "hello\n".to_string());
    mirror.push(6, 6, "world\n".to_string());
    assert_eq!(mirror.read(0, 100), ("hello\nworld\n".to_string(), 0, 12));
    assert_eq!(mirror.read(3, 4), ("lo\nw".to_string(), 3, 7));
    assert_eq!(mirror.read(12, 10).0, "");
    // A gap means the worker dropped output this runtime never saw.
    mirror.push(100, 3, "end".to_string());
    assert_eq!(mirror.start, 100);
    assert_eq!(mirror.read(0, 100), ("end".to_string(), 100, 103));
}

/// A session grant ("always allow for this session") covers later runs on
/// that worker, but not a run that ships new secret-looking files, and not
/// after the worker was switched off and on again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_grants_stop_at_new_secrets_and_at_a_re_enabled_worker() {
    let harness = Harness::start().await;
    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .unwrap();
    let session = harness.session("grants");
    let first = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "make" }),
        )
        .await
        .unwrap();
    harness
        .answer_approval(&session, PermissionResponseKind::AlwaysAllowForSession)
        .await;
    harness
        .settle(&session, first["jobRef"].as_str().unwrap())
        .await;
    assert_eq!(harness.cards(&session).len(), 1);

    // An untracked secret-looking file appears: the grant does not cover it.
    std::fs::write(
        std::path::Path::new(&session.workspace_root).join(".env"),
        b"TOKEN=x\n",
    )
    .unwrap();
    let second = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k2", "command": "make" }),
        )
        .await
        .unwrap();
    let card = harness
        .answer_approval(&session, PermissionResponseKind::Approve)
        .await;
    let findings = card
        .details
        .iter()
        .find(|detail| detail.label == "Secret findings")
        .unwrap();
    assert!(findings.value.contains(".env"), "{}", findings.value);
    harness
        .settle(&session, second["jobRef"].as_str().unwrap())
        .await;
    std::fs::remove_file(std::path::Path::new(&session.workspace_root).join(".env")).unwrap();

    // Switching the worker off revokes the grant.
    harness
        .compute
        .set_worker_enabled(&harness.device_id, false)
        .unwrap();
    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .unwrap();
    let third = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k3", "command": "make" }),
        )
        .await
        .unwrap();
    harness
        .answer_approval(&session, PermissionResponseKind::Approve)
        .await;
    harness
        .settle(&session, third["jobRef"].as_str().unwrap())
        .await;
    assert_eq!(harness.cards(&session).len(), 3);
    harness.stop().await;
}

/// Cancelling a job that waits for approval withdraws its card (no stale
/// pending card is left for desktop, phone or bot), and a worker switched
/// off while its card was open is never sent the job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_or_disabled_job_leaves_no_pending_card_and_is_never_submitted() {
    let harness = Harness::start().await;
    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .unwrap();
    let session = harness.session("withdraw");
    let started = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "make" }),
        )
        .await
        .unwrap();
    let job_ref = started["jobRef"].as_str().unwrap().to_string();
    harness
        .wait_for_state(&session, &job_ref, "awaiting_approval")
        .await;
    for _ in 0..200 {
        if !harness.cards(&session).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let cancelled = harness
        .compute
        .cancel_for_session(&session.id, &json!({ "jobRef": job_ref }))
        .await
        .unwrap();
    assert_eq!(cancelled["state"], "cancelled");
    let cards = harness.cards(&session);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].status, PermissionRequestStatus::Expired);

    // Approved, but the worker was switched off before the answer arrived.
    let started = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k2", "command": "make" }),
        )
        .await
        .unwrap();
    let job_ref = started["jobRef"].as_str().unwrap().to_string();
    harness
        .wait_for_state(&session, &job_ref, "awaiting_approval")
        .await;
    harness
        .compute
        .set_worker_enabled(&harness.device_id, false)
        .unwrap();
    harness
        .answer_approval(&session, PermissionResponseKind::Approve)
        .await;
    let done = harness.settle(&session, &job_ref).await;
    assert_eq!(done["state"], "denied");
    assert_eq!(done["errorCode"], "compute_worker_disabled");
    let methods = harness.fake.seen_methods.lock().unwrap().clone();
    assert!(
        !methods.iter().any(|method| method == "device.exec.submit"),
        "{methods:?}"
    );
    harness.stop().await;
}

/// A session working in a subdirectory ships the whole checkout; the card
/// says so and names the checkout actually packed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_card_names_the_checkout_actually_packed() {
    let harness = Harness::start().await;
    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .unwrap();
    let session = harness.session_in("nested", Some("src"));
    let started = harness
        .compute
        .exec(
            &session,
            &json!({ "idempotencyKey": "k1", "command": "ls" }),
        )
        .await
        .unwrap();
    let card = harness
        .answer_approval(&session, PermissionResponseKind::Approve)
        .await;
    let shipped = card
        .details
        .iter()
        .find(|detail| detail.label == "Files shipped")
        .unwrap()
        .value
        .clone();
    assert!(
        shipped.contains("the whole checkout, although the session works in src"),
        "{shipped}"
    );
    assert!(
        !shipped.contains(&format!("from {}", session.workspace_root)),
        "{shipped}"
    );
    harness
        .settle(&session, started["jobRef"].as_str().unwrap())
        .await;
    harness.stop().await;
}

#[test]
fn mirror_offsets_follow_raw_bytes_even_for_invalid_utf8() {
    let mut mirror = OutputMirror::default();
    // Two raw bytes that were not UTF-8 decode to two replacement characters
    // (six bytes of text); offsets must keep counting the two raw bytes.
    mirror.push(0, 2, "\u{FFFD}\u{FFFD}".to_string());
    mirror.push(2, 3, "ok\n".to_string());
    assert_eq!(mirror.end, 5);
    let (text, start, next) = mirror.read(0, 100);
    assert_eq!((text.as_str(), start, next), ("\u{FFFD}\u{FFFD}ok\n", 0, 5));
    // A budget too small for the lossy chunk returns it whole rather than
    // splitting it at a byte offset that does not exist in its text.
    let (text, _, next) = mirror.read(0, 1);
    assert_eq!((text.as_str(), next), ("\u{FFFD}\u{FFFD}", 2));
    let (text, start, next) = mirror.read(2, 100);
    assert_eq!((text.as_str(), start, next), ("ok\n", 2, 5));
}

fn compute_tmp_entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("read compute dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".tmp."))
        })
        .collect()
}

#[test]
fn write_compute_workers_atomic_enforces_0600_atomic_overwrite_and_cleanup() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let target = temp_dir.path().join(COMPUTE_WORKERS_FILE);

    // Temp file must be created with 0600 from creation on Unix.
    let (probe_tmp, probe_file) =
        create_unique_private_compute_workers_temp(&target, COMPUTE_WORKERS_FILE)
            .expect("create unique private temp");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = probe_file
            .metadata()
            .expect("probe temp metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "temp file must be created with 0600 mode");
    }
    drop(probe_file);
    std::fs::remove_file(&probe_tmp).expect("remove probe temp");

    write_compute_workers_atomic(&target, br#"{"enabledDeviceIds":["dev-1"]}"#)
        .expect("initial write");
    assert_eq!(
        std::fs::read_to_string(&target).expect("read initial"),
        r#"{"enabledDeviceIds":["dev-1"]}"#
    );
    assert!(
        compute_tmp_entries(temp_dir.path()).is_empty(),
        "initial write must leave no sibling .tmp. files"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&target)
            .expect("target metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "compute-workers.json must be 0600");
    }

    // Atomic overwrite replaces contents and preserves 0600 without stray temps.
    write_compute_workers_atomic(&target, br#"{"enabledDeviceIds":["dev-1","dev-2"]}"#)
        .expect("atomic overwrite");
    assert_eq!(
        std::fs::read_to_string(&target).expect("read overwritten"),
        r#"{"enabledDeviceIds":["dev-1","dev-2"]}"#
    );
    assert!(
        compute_tmp_entries(temp_dir.path()).is_empty(),
        "atomic overwrite must leave no sibling .tmp. files"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&target)
            .expect("overwritten metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "overwritten compute-workers.json must be 0600");
    }

    // Symlink non-traversal on both colliding temp files and destination symlink.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let sentinel = temp_dir.path().join("sentinel.txt");
        std::fs::write(&sentinel, b"untouched").expect("write sentinel");

        let symlink_dir = temp_dir.path().join("symlink-case");
        std::fs::create_dir_all(&symlink_dir).expect("create symlink dir");
        let dest_link = symlink_dir.join(COMPUTE_WORKERS_FILE);
        symlink(&sentinel, &dest_link).expect("create destination symlink");

        let pid = std::process::id();
        let base_seq = COMPUTE_WORKERS_TEMP_SEQ.load(Ordering::Relaxed);
        for seq in base_seq..base_seq + 8 {
            let colliding_tmp =
                symlink_dir.join(format!(".{COMPUTE_WORKERS_FILE}.tmp.{pid}.{seq}"));
            symlink(&sentinel, &colliding_tmp).expect("seed colliding temp symlink");
        }

        write_compute_workers_atomic(&dest_link, br#"{"enabledDeviceIds":["dev-3"]}"#)
            .expect("write must skip temp symlinks and replace destination symlink");
        assert_eq!(
            std::fs::read(&sentinel).expect("read sentinel"),
            b"untouched"
        );
        let meta = std::fs::symlink_metadata(&dest_link).expect("dest symlink metadata");
        assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    // Rename failure onto an existing directory must clean up sibling .tmp. file.
    let blocked_dir = temp_dir.path().join("blocked-workers.json");
    std::fs::create_dir_all(&blocked_dir).expect("create blocking dir");
    let err = write_compute_workers_atomic(&blocked_dir, br#"{"enabledDeviceIds":[]}"#)
        .expect_err("rename over directory must fail");
    assert_ne!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(
        compute_tmp_entries(temp_dir.path()).is_empty(),
        "failed rename must clean up sibling .tmp. file"
    );

    let invalid = write_compute_workers_atomic(Path::new(""), br#"{}"#)
        .expect_err("empty path must be rejected");
    assert_eq!(invalid.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
#[ignore = "invoked as an isolated subprocess by write_compute_workers_atomic_supports_bare_relative_filename"]
fn write_compute_workers_atomic_bare_relative_helper() {
    if std::env::var_os("VIBEX_COMPUTE_WORKERS_BARE_RELATIVE_TEST").is_none() {
        return;
    }
    let path = Path::new(COMPUTE_WORKERS_FILE);
    assert_eq!(path.parent(), Some(Path::new("")));
    write_compute_workers_atomic(path, br#"{"enabledDeviceIds":["rel-1"]}"#)
        .expect("bare relative write must succeed");
}

#[test]
fn write_compute_workers_atomic_supports_bare_relative_filename() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
        .current_dir(temp_dir.path())
        .args([
            "--exact",
            "compute::tests::write_compute_workers_atomic_bare_relative_helper",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("VIBEX_COMPUTE_WORKERS_BARE_RELATIVE_TEST", "1")
        .output()
        .expect("run bare relative helper");
    assert!(
        output.status.success(),
        "bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let written = temp_dir.path().join(COMPUTE_WORKERS_FILE);
    assert_eq!(
        std::fs::read_to_string(&written).expect("read written"),
        r#"{"enabledDeviceIds":["rel-1"]}"#
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&written)
            .expect("bare relative metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert!(
        compute_tmp_entries(temp_dir.path()).is_empty(),
        "bare relative write must leave no sibling .tmp. files"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_worker_enabled_persists_compute_workers_atomically_with_0600() {
    let harness = Harness::start().await;
    let home_dir = harness.directory.path().join("home");
    let workers_path = home_dir.join(COMPUTE_WORKERS_FILE);

    harness
        .compute
        .set_worker_enabled(&harness.device_id, true)
        .expect("enable worker");
    let enabled_persisted: PersistedComputeWorkers =
        serde_json::from_slice(&std::fs::read(&workers_path).expect("read enabled workers"))
            .expect("parse enabled workers");
    assert_eq!(
        enabled_persisted.enabled_device_ids,
        vec![harness.device_id.clone()]
    );
    assert!(
        compute_tmp_entries(&home_dir).is_empty(),
        "enable must leave no .tmp. files"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&workers_path)
            .expect("workers metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "compute-workers.json must be 0600");
    }

    harness
        .compute
        .set_worker_enabled(&harness.device_id, false)
        .expect("disable worker");
    let disabled_persisted: PersistedComputeWorkers =
        serde_json::from_slice(&std::fs::read(&workers_path).expect("read disabled workers"))
            .expect("parse disabled workers");
    assert!(disabled_persisted.enabled_device_ids.is_empty());
    assert!(
        compute_tmp_entries(&home_dir).is_empty(),
        "disable must leave no .tmp. files"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&workers_path)
            .expect("workers metadata after disable")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "overwritten compute-workers.json must be 0600");
    }

    harness.stop().await;
}

#[test]
fn load_enabled_compute_workers_rejects_symlinks_directories_and_oversize_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workers_path = dir.path().join(COMPUTE_WORKERS_FILE);

    // Valid regular file loads cleanly.
    std::fs::write(&workers_path, r#"{"enabledDeviceIds":["worker-1"]}"#).unwrap();
    let loaded = load_enabled_compute_workers(dir.path());
    assert!(loaded.contains("worker-1"));
    std::fs::remove_file(&workers_path).unwrap();

    // Directory is rejected.
    std::fs::create_dir_all(&workers_path).unwrap();
    assert!(load_enabled_compute_workers(dir.path()).is_empty());
    std::fs::remove_dir_all(&workers_path).unwrap();

    // Oversize file (> MAX_COMPUTE_WORKERS_FILE_BYTES) is rejected.
    let mut oversize = String::from(r#"{"enabledDeviceIds":["worker-big"]}"#);
    oversize.push_str(&" ".repeat(MAX_COMPUTE_WORKERS_FILE_BYTES + 16));
    std::fs::write(&workers_path, oversize).unwrap();
    assert!(load_enabled_compute_workers(dir.path()).is_empty());
    std::fs::remove_file(&workers_path).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let external = dir.path().join("external-workers.json");
        std::fs::write(&external, r#"{"enabledDeviceIds":["worker-symlink"]}"#).unwrap();
        symlink(&external, &workers_path).unwrap();
        assert!(
            load_enabled_compute_workers(dir.path()).is_empty(),
            "symlinked compute-workers.json must be rejected via O_NOFOLLOW"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compute_runtime_recovers_from_poisoned_mutexes() {
    let harness = Harness::start().await;
    let compute = Arc::clone(&harness.compute);
    let device_id = harness.device_id.clone();

    // Poison enabled, statuses, session_grants, and jobs mutexes.
    let _ = std::thread::spawn({
        let compute = Arc::clone(&compute);
        let device_id = device_id.clone();
        move || {
            let mut enabled = compute.enabled.lock().unwrap();
            enabled.insert(device_id);
            panic!("poison enabled");
        }
    })
    .join();
    assert!(compute.enabled.is_poisoned());

    let _ = std::thread::spawn({
        let compute = Arc::clone(&compute);
        move || {
            let _statuses = compute.statuses.lock().unwrap();
            panic!("poison statuses");
        }
    })
    .join();
    assert!(compute.statuses.is_poisoned());

    let _ = std::thread::spawn({
        let compute = Arc::clone(&compute);
        let device_id = device_id.clone();
        move || {
            let mut grants = compute.session_grants.lock().unwrap();
            grants.insert(("session_1".to_string(), device_id));
            panic!("poison session_grants");
        }
    })
    .join();
    assert!(compute.session_grants.is_poisoned());

    let (cancel, _) = watch::channel(false);
    let live = Arc::new(LiveJob {
        state: StdMutex::new(LiveState {
            record: ComputeJobLedgerRecord {
                job_id: "job_poison_1".to_string(),
                session_id: "session_1".to_string(),
                device_id: device_id.clone(),
                worker_job_id: None,
                idempotency_key: "idem-1".to_string(),
                spec_fingerprint: "fp-1".to_string(),
                command_summary: "echo hi".to_string(),
                state: "running".to_string(),
                exit_code: None,
                error_code: None,
                receipt_json: None,
                created_at_ms: 1,
                updated_at_ms: 1,
                finished_at_ms: None,
            },
            worker_name: "worker-box".to_string(),
            view: None,
            output: OutputMirror::default(),
            disconnected: false,
            error_message: None,
        }),
        cancel,
    });
    let _ = std::thread::spawn({
        let live = Arc::clone(&live);
        move || {
            let mut state = live.state.lock().unwrap();
            state.output.push(0, 5, "hello".to_string());
            panic!("poison live.state");
        }
    })
    .join();
    assert!(live.state.is_poisoned());

    let _ = std::thread::spawn({
        let compute = Arc::clone(&compute);
        let live = Arc::clone(&live);
        move || {
            let mut jobs = compute.jobs.lock().unwrap();
            jobs.insert("job_poison_1".to_string(), live);
            panic!("poison jobs");
        }
    })
    .join();
    assert!(compute.jobs.is_poisoned());

    // All operations recover cleanly across every poisoned mutex.
    let parsed_device = DeviceId::parse(&device_id).unwrap();
    assert!(compute.worker_still_enabled(&parsed_device));
    let (_, enabled_set, _) = compute.cached_inputs();
    assert!(enabled_set.contains(&device_id));

    let summary = compute
        .summary("job_poison_1")
        .expect("summary should recover from poisoned jobs and live.state");
    assert_eq!(summary.job_id, "job_poison_1");
    assert_eq!(summary.worker_name, "worker-box");

    let view = compute
        .view_json("job_poison_1", 0, 100, false)
        .expect("view_json should recover from poisoned jobs and live.state");
    assert_eq!(view["output"], "hello");

    compute
        .set_worker_enabled(&device_id, false)
        .expect("set_worker_enabled should recover from poisoned enabled and session_grants");
    assert!(!compute.worker_still_enabled(&parsed_device));

    harness.stop().await;
}
