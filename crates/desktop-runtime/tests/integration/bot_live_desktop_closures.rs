//! Integration tests covering the Wave 1 desktop core closures for Bot Live Co-Pilot:
//! - Interactive `live_act` -> `ConfirmGate` suspension loop (physical click + owner voice + fail-closed denial / synthetic rejection)
//! - `< 30 ms` local high-frequency instant commands (`清掉标注` / `往下滚`) bypassing LLM round-trips
//! - `200 ms` pre-action target preview `Box` + `SceneFence` yield cancellation during preview
//! - Automatic `idle_timeout_secs` cutoff watchdog + redacted home-timeline summary archival

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::broadcast;
use vibex_computer::fixture::FixtureEngine;
use vibex_core::{
    BotAutonomyPreset, BotLiveCaptureScope, BotLiveCoPilotEvent, BotLiveCoPilotEventKind,
    BotLiveCoPilotMode, BotLiveCoPilotPhase, BotLiveConfirmSource, BotLiveOverlayShape,
    BotLiveSessionId, ComputerRect, CreateBotRequest, StartBotLiveCoPilotRequest, TimelinePayload,
    bot_live_codes, parse_live_summary_notice, unix_timestamp_ms,
};
use vibex_db::{TimelineRepository, open_database};
use vibex_desktop_runtime::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};
use vibex_realtime::{
    HostInputSignal, LiveCortexEvent, LiveToolCall, MockLiveCortexBackend, MockScriptedStep,
    NullAudioBackend, SimulatedInputMonitor,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(10);

async fn recv_session_event(
    events: &mut broadcast::Receiver<BotLiveCoPilotEvent>,
    session_id: &BotLiveSessionId,
) -> BotLiveCoPilotEvent {
    loop {
        match events.recv().await {
            Ok(ev) if ev.session_id == *session_id => return ev,
            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => {
                panic!("BotLiveCoPilotEvent stream closed unexpectedly");
            }
        }
    }
}

async fn boot_test_runtime() -> (TempDir, Arc<DesktopRuntime>, vibex_core::BotRecord) {
    let dir = TempDir::new().unwrap();
    let mut config = DesktopRuntimeConfig::isolated_test(dir.path());
    config.event_capacity = 512;
    config.computer_use_enabled = true;
    let runtime = DesktopRuntime::start(config).await.unwrap();
    runtime
        .computer()
        .service()
        .install_engine(Arc::new(FixtureEngine::default()));

    let bot = runtime
        .bots()
        .create_bot(CreateBotRequest {
            name: "ClosurePilot".to_string(),
            description: Some("Desktop Live Co-Pilot closures test".to_string()),
            template_id: None,
            avatar: None,
            reply_style: None,
            soul: Some("Stay concise and safe.".to_string()),
            default_runtime: None,
            autonomy_preset: Some(BotAutonomyPreset::StandardEngineering),
            execution_policy: None,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            memory_config: None,
            look_around: None,
        })
        .await
        .unwrap();

    (dir, runtime, bot)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_act_confirm_gate_suspends_rejects_synthetic_and_resumes_on_owner_approval_or_denial()
{
    let (_dir, runtime, bot) = boot_test_runtime().await;
    let live = runtime.bot_live();

    let mock = MockLiveCortexBackend::new(vec![
        // Turn 1: risky step that owner will approve by spoken "允许".
        MockScriptedStep::OnText(vec![LiveCortexEvent::ToolCalls(vec![LiveToolCall {
            call_id: "call_confirm_ok".to_string(),
            name: "live_act".to_string(),
            arguments: json!({
                "app_id": "com.example.notes",
                "foreground": false,
                "steps": [{
                    "kind": "wait",
                    "wait_ms": 10,
                }, {
                    "kind": "click",
                    "x": 180.0,
                    "y": 140.0,
                    "label": "Delete permanently",
                    "requires_confirm": true,
                    "risk_class": "file_deletion_or_share"
                }]
            }),
        }])]),
        // Turn 2: risky step that owner will deny via physical click.
        MockScriptedStep::OnText(vec![LiveCortexEvent::ToolCalls(vec![LiveToolCall {
            call_id: "call_confirm_deny".to_string(),
            name: "live_act".to_string(),
            arguments: json!({
                "app_id": "com.example.notes",
                "foreground": false,
                "steps": [{
                    "kind": "click",
                    "x": 200.0,
                    "y": 160.0,
                    "requires_confirm": true,
                    "confirm_summary": "Submit order"
                }]
            }),
        }])]),
    ]);
    let recorder = mock.recorder();

    let started = live
        .start_session_with_backend(
            StartBotLiveCoPilotRequest {
                bot_id: bot.id.clone(),
                mode: Some(BotLiveCoPilotMode::CoOp),
                capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                backend: None,
                idle_timeout_secs: None,
                speak_replies: None,
                pointer_copilot_enabled: None,
                force_handover: false,
            },
            Box::new(mock),
        )
        .await
        .unwrap();
    live.set_preview_lead_ms(20).await.unwrap();

    let mut events = live.subscribe_events();

    // 1. Trigger risky live_act and verify suspension in AwaitingConfirm + ConfirmRequested event.
    live.send_user_text("Go ahead and delete that draft".to_string())
        .await
        .unwrap();

    let pending_req_id = tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut events, &started.session_id).await;
            if let BotLiveCoPilotEventKind::ConfirmRequested { request } = ev.kind {
                break request.request_id;
            }
        }
    })
    .await
    .expect("ConfirmRequested emitted");

    assert_eq!(
        live.snapshot().await.unwrap().phase,
        BotLiveCoPilotPhase::AwaitingConfirm
    );
    assert!(
        recorder.lock().unwrap().received_tool_results.is_empty(),
        "tool result must stay suspended while ConfirmGate is pending"
    );

    // 2. Synthetic confirmation MUST be rejected and must NOT unblock execution.
    assert!(
        live.resolve_confirm(
            &pending_req_id,
            true,
            BotLiveConfirmSource::PhysicalClick,
            true,
        )
        .await
        .is_err()
    );
    assert_eq!(
        live.snapshot().await.unwrap().phase,
        BotLiveCoPilotPhase::AwaitingConfirm
    );

    // 3. Spoken owner approval ("允许") resolves ConfirmGate and completes the tool call!
    live.send_user_text("允许".to_string()).await.unwrap();

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if !recorder.lock().unwrap().received_tool_results.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("approved tool call completed");

    let first_batch = recorder.lock().unwrap().received_tool_results[0].clone();
    assert_eq!(first_batch.len(), 1);
    assert_eq!(first_batch[0].call_id, "call_confirm_ok");
    // Must not fail with CONFIRM_INVALID (step reached execution cleanly).
    let output_str = first_batch[0].output.to_string();
    assert!(!output_str.contains(bot_live_codes::CONFIRM_INVALID));

    // 4. Second risky live_act denied via physical click fails closed with CONFIRM_INVALID.
    live.send_user_text("Submit the order now".to_string())
        .await
        .unwrap();

    let deny_req_id = tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut events, &started.session_id).await;
            if let BotLiveCoPilotEventKind::ConfirmRequested { request } = ev.kind {
                break request.request_id;
            }
        }
    })
    .await
    .expect("second ConfirmRequested emitted");

    live.resolve_confirm(
        &deny_req_id,
        false,
        BotLiveConfirmSource::PhysicalClick,
        false,
    )
    .await
    .unwrap();

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if recorder.lock().unwrap().received_tool_results.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("denied tool call returned error");

    let second_batch = recorder.lock().unwrap().received_tool_results[1].clone();
    assert!(second_batch[0].is_error);
    assert!(
        second_batch[0]
            .output
            .to_string()
            .contains(bot_live_codes::CONFIRM_INVALID)
    );

    let _ = live.stop_session("test_done").await;
    let _ = runtime.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn instant_local_commands_preview_yield_and_idle_watchdog_close_cleanly() {
    let (_dir, runtime, bot) = boot_test_runtime().await;
    let live = runtime.bot_live();

    let mock = MockLiveCortexBackend::new(vec![
        // Turn 1: draw a guide label so "清掉标注" has something to clear locally.
        MockScriptedStep::OnText(vec![LiveCortexEvent::ToolCalls(vec![LiveToolCall {
            call_id: "draw_1".to_string(),
            name: "live_draw".to_string(),
            arguments: json!({
                "shapes": [{
                    "kind": "label",
                    "point": [120.0, 90.0],
                    "text": "Click here"
                }]
            }),
        }])]),
        // Turn 2: foreground pointer click that previews before clicking.
        MockScriptedStep::OnText(vec![LiveCortexEvent::ToolCalls(vec![LiveToolCall {
            call_id: "click_preview_yield".to_string(),
            name: "live_act".to_string(),
            arguments: json!({
                "app_id": "com.example.notes",
                "foreground": true,
                "steps": [{
                    "kind": "click",
                    "x": 260.0,
                    "y": 180.0
                }]
            }),
        }])]),
    ]);
    let recorder = mock.recorder();
    let (sim_monitor, sim_handle) = SimulatedInputMonitor::new();

    let started = live
        .start_session_with_parts(
            StartBotLiveCoPilotRequest {
                bot_id: bot.id.clone(),
                mode: Some(BotLiveCoPilotMode::CoOp),
                capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                backend: None,
                idle_timeout_secs: Some(60),
                speak_replies: None,
                pointer_copilot_enabled: None,
                force_handover: false,
            },
            Box::new(mock),
            Box::new(NullAudioBackend::default()),
            Box::new(sim_monitor),
        )
        .await
        .unwrap();
    let mut events = live.subscribe_events();

    // 1. Draw an overlay shape via Turn 1 and wait for its tool result to settle so
    //    Turn 2 cannot preempt `active_tool_task` before Turn 1 records its result.
    live.send_user_text("Point at the save label".to_string())
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let overlay_drawn = !live.snapshot().await.unwrap().overlay_shapes.is_empty();
            let result_recorded = !recorder.lock().unwrap().received_tool_results.is_empty();
            if overlay_drawn && result_recorded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("overlay drawn and Turn 1 tool result recorded");

    let texts_before_instant = recorder.lock().unwrap().received_texts.len();

    // 2. Local < 30 ms instant command "清掉标注" clears overlay WITHOUT forwarding to LLM.
    live.send_user_text("清掉标注".to_string()).await.unwrap();
    assert!(live.snapshot().await.unwrap().overlay_shapes.is_empty());
    assert_eq!(
        recorder.lock().unwrap().received_texts.len(),
        texts_before_instant,
        "instant clear-overlay must not hit Live Cortex"
    );

    // 3. Local < 30 ms instant command "往下滚" runs locally WITHOUT forwarding to LLM.
    live.send_user_text("往下滚".to_string()).await.unwrap();
    assert_eq!(
        recorder.lock().unwrap().received_texts.len(),
        texts_before_instant,
        "instant scroll must not hit Live Cortex"
    );

    // 4. Pre-action target preview emits a preview Box; human mouse move during preview cancels click!
    //    Give generous preview headroom (800 ms) so CI scheduler contention cannot expire
    //    the preview sleep before the simulated physical pointer move reaches FloorController.
    live.set_preview_lead_ms(800).await.unwrap();
    live.send_user_text("Click the primary button".to_string())
        .await
        .unwrap();

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut events, &started.session_id).await;
            if let BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes } = ev.kind
                && shapes
                    .iter()
                    .any(|s| matches!(s, BotLiveOverlayShape::Box { .. }))
            {
                break;
            }
        }
    })
    .await
    .expect("target preview Box emitted");

    // Human moves physical cursor > 12 px during the preview lead -> yields floor!
    assert!(sim_handle.send_signal(HostInputSignal::PointerMove {
        point: (100.0, 100.0),
        timestamp_ms: 9_000,
        is_synthetic: false,
    }));
    assert!(sim_handle.send_signal(HostInputSignal::PointerMove {
        point: (240.0, 100.0),
        timestamp_ms: 9_030,
        is_synthetic: false,
    }));

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if recorder.lock().unwrap().received_tool_results.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("preview-cancelled tool result delivered");

    let click_result = recorder.lock().unwrap().received_tool_results[1][0].clone();
    assert!(click_result.is_error);
    assert!(
        click_result
            .output
            .to_string()
            .contains(bot_live_codes::SCENE_DRIFTED),
        "human takeover during preview must fail closed with SCENE_DRIFTED, got: {}",
        click_result.output
    );

    // 5. Idle timeout watchdog closes session automatically and archives parseable JSON summary.
    live.set_idle_timeout_ms(80).await.unwrap();
    let ended_summary = tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut events, &started.session_id).await;
            if let BotLiveCoPilotEventKind::SessionEnded { summary } = ev.kind {
                break summary;
            }
        }
    })
    .await
    .expect("idle watchdog emitted SessionEnded");

    assert_eq!(ended_summary.end_reason, bot_live_codes::IDLE_TIMEOUT);
    assert!(live.snapshot().await.is_none());

    // Verify archived home-timeline SystemNotice decodes via parse_live_summary_notice!
    let home_session = bot.home_session_id.as_ref().unwrap();
    let conn = open_database(&runtime.config().database_path).unwrap();
    let items = TimelineRepository::fetch_after(&conn, home_session, None, 20)
        .unwrap()
        .items;
    let parsed = items.iter().find_map(|item| {
        if let TimelinePayload::SystemNotice(notice) = &item.payload {
            parse_live_summary_notice(item.provider_correlation_id.as_deref(), &notice.message)
        } else {
            None
        }
    });
    let archived = parsed.expect("archived BotLiveSummary decoded from home timeline");
    assert_eq!(archived.end_reason, bot_live_codes::IDLE_TIMEOUT);
    assert_eq!(archived.session_id, ended_summary.session_id);

    let _ = runtime.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p1_config_flags_confirm_hover_pause_and_circle_drag_preview_end_to_end() {
    let (_dir, runtime, bot) = boot_test_runtime().await;
    let live = runtime.bot_live();

    // 1. Verify `speak_replies: Some(false)` & `pointer_copilot_enabled: Some(false)` are honored.
    let mock_silent = MockLiveCortexBackend::new(Vec::new());
    let silent_rec = mock_silent.recorder();
    let (sim_disabled, sim_disabled_handle) = SimulatedInputMonitor::new();
    let mut part1_events = live.subscribe_events();
    let snap = live
        .start_session_with_parts(
            StartBotLiveCoPilotRequest {
                bot_id: bot.id.clone(),
                mode: Some(BotLiveCoPilotMode::CoOp),
                capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                backend: None,
                idle_timeout_secs: None,
                speak_replies: Some(false),
                pointer_copilot_enabled: Some(false),
                force_handover: false,
            },
            Box::new(mock_silent),
            Box::new(NullAudioBackend::default()),
            Box::new(sim_disabled),
        )
        .await
        .unwrap();
    assert!(!snap.speak_replies);
    assert!(
        !silent_rec
            .lock()
            .unwrap()
            .init
            .as_ref()
            .unwrap()
            .speak_replies
    );

    // Physical click must NOT ground pointer anchor when `pointer_copilot_enabled == false`,
    // while Esc x 2 hard stop MUST remain unconditionally active!
    // Sending Esc x 2 after PointerClick on the same FIFO monitor channel deterministically
    // guarantees PointerClick has already been processed once PhaseChanged(Stopped) arrives.
    assert!(
        sim_disabled_handle.send_signal(HostInputSignal::PointerClick {
            point: (150.0, 150.0),
            timestamp_ms: 1_000,
            is_synthetic: false,
        })
    );
    assert!(sim_disabled_handle.send_signal(HostInputSignal::KeyPress {
        is_escape: true,
        timestamp_ms: 2_000,
        is_synthetic: false,
    }));
    assert!(sim_disabled_handle.send_signal(HostInputSignal::KeyPress {
        is_escape: true,
        timestamp_ms: 2_200,
        is_synthetic: false,
    }));
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut part1_events, &snap.session_id).await;
            if matches!(
                ev.kind,
                BotLiveCoPilotEventKind::PhaseChanged {
                    phase: BotLiveCoPilotPhase::Stopped,
                    ..
                }
            ) {
                break;
            }
        }
    })
    .await
    .expect("Esc x 2 hard stop still works when pointer co-pilot is disabled");

    let stopped_snap = live.snapshot().await.unwrap();
    assert_eq!(stopped_snap.phase, BotLiveCoPilotPhase::Stopped);
    assert!(
        stopped_snap.latest_pointer.is_none(),
        "physical click must not ground pointer anchor when pointer_copilot_enabled is false"
    );
    live.stop_session("part1_done").await.unwrap();

    // 2. Verify live Alt circle modifier + drag preview + ConfirmGate hover-pause sync.
    //    `CircleDragFinished` injects a `[DeicticPointerContext · circle_region ...]` text
    //    turn into the backend before the user's explicit `"Send the report"` prompt, so
    //    script Turn 1 as a no-op ack and Turn 2 as the risky `live_act` confirm gate.
    let mock_live = MockLiveCortexBackend::new(vec![
        MockScriptedStep::OnText(vec![LiveCortexEvent::TurnComplete]),
        MockScriptedStep::OnText(vec![LiveCortexEvent::ToolCalls(vec![LiveToolCall {
            call_id: "hover_confirm".to_string(),
            name: "live_act".to_string(),
            arguments: json!({
                "app_id": "com.example.notes",
                "foreground": false,
                "steps": [{
                    "kind": "click",
                    "x": 140.0,
                    "y": 120.0,
                    "requires_confirm": true,
                    "confirm_summary": "Send report"
                }]
            }),
        }])]),
    ]);
    let live_rec = mock_live.recorder();
    let (sim_mon, sim_handle) = SimulatedInputMonitor::new();
    let mut events = live.subscribe_events();
    let part2_snap = live
        .start_session_with_parts(
            StartBotLiveCoPilotRequest {
                bot_id: bot.id.clone(),
                mode: Some(BotLiveCoPilotMode::CoOp),
                capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                backend: None,
                idle_timeout_secs: None,
                speak_replies: Some(true),
                pointer_copilot_enabled: Some(true),
                force_handover: false,
            },
            Box::new(mock_live),
            Box::new(NullAudioBackend::default()),
            Box::new(sim_mon),
        )
        .await
        .unwrap();
    live.set_preview_lead_ms(20).await.unwrap();

    // Alt held -> CircleModifierChanged(true) -> CircleDragProgress -> CircleDragPreview(Some)
    // -> CircleDragFinished -> CircleDragPreview(None) + PointerAnchorUpdated -> Alt release.
    let preview_rect = ComputerRect {
        x: 60.0,
        y: 80.0,
        width: 120.0,
        height: 70.0,
    };
    assert!(sim_handle.send_circle_modifier(true, 5_000));
    assert!(sim_handle.send_circle_progress(preview_rect, 5_050));
    assert!(sim_handle.send_circle_finished(preview_rect, 5_100));
    assert!(sim_handle.send_circle_modifier(false, 5_120));

    let mut saw_mod_on = false;
    let mut saw_preview_some = false;
    let mut saw_preview_none = false;
    let mut saw_pointer_anchor = false;
    let mut saw_mod_off = false;
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut events, &part2_snap.session_id).await;
            match ev.kind {
                BotLiveCoPilotEventKind::CircleModifierChanged { active: true } => {
                    saw_mod_on = true;
                }
                BotLiveCoPilotEventKind::CircleDragPreview { rect: Some(r) }
                    if r == preview_rect =>
                {
                    saw_preview_some = true;
                }
                BotLiveCoPilotEventKind::CircleDragPreview { rect: None } => {
                    saw_preview_none = true;
                }
                BotLiveCoPilotEventKind::PointerAnchorUpdated { .. } => {
                    saw_pointer_anchor = true;
                }
                BotLiveCoPilotEventKind::CircleModifierChanged { active: false } => {
                    saw_mod_off = true;
                }
                _ => {}
            }
            if saw_mod_on
                && saw_preview_some
                && saw_preview_none
                && saw_pointer_anchor
                && saw_mod_off
            {
                break;
            }
        }
    })
    .await
    .expect("circle modifier & live drag preview events received in full");

    assert!(
        live_rec
            .lock()
            .unwrap()
            .received_texts
            .iter()
            .any(|t| t.contains("circle_region")),
        "CircleDragFinished must forward deictic circle_region context to backend"
    );
    assert!(
        live.snapshot().await.unwrap().pending_confirm.is_none(),
        "circle drag must not prematurely trigger the ConfirmGate turn"
    );

    // Trigger ConfirmGate and verify hover-pause RPC keeps it cleanly pending and extends TTL.
    live.send_user_text("Send the report".to_string())
        .await
        .unwrap();
    let initial_req = tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let ev = recv_session_event(&mut events, &part2_snap.session_id).await;
            if let BotLiveCoPilotEventKind::ConfirmRequested { request } = ev.kind {
                break request;
            }
        }
    })
    .await
    .expect("ConfirmRequested emitted");

    live.set_confirm_hover_paused(true).await.unwrap();
    let paused_at_ms = unix_timestamp_ms();
    tokio::time::sleep(Duration::from_millis(60)).await;
    while unix_timestamp_ms() <= paused_at_ms {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    live.set_confirm_hover_paused(false).await.unwrap();
    let extended_req = live
        .snapshot()
        .await
        .unwrap()
        .pending_confirm
        .expect("confirm still pending after hover pause");
    assert!(
        extended_req.expires_at_ms > initial_req.expires_at_ms,
        "hover-pause must shift ConfirmGate TTL forward ({} -> {})",
        initial_req.expires_at_ms,
        extended_req.expires_at_ms
    );

    live.resolve_confirm(
        &extended_req.request_id,
        false,
        BotLiveConfirmSource::PhysicalClick,
        false,
    )
    .await
    .unwrap();

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if !live_rec.lock().unwrap().received_tool_results.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("denied confirm tool result delivered");

    live.stop_session("p1_done").await.unwrap();
    let _ = runtime.shutdown().await;
}
