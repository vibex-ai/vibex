//! Integration test for Remote v2 Live Co-Pilot RPC dispatch and live event
//! bridge (`BotEvent::LiveCoPilotEvent` over `bot_events.v1`).

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use vibex_computer::fixture::FixtureEngine;
use vibex_core::{
    BotLiveBackendSelection, BotLiveCaptureScope, BotLiveCoPilotEventKind, BotLiveCoPilotMode,
    BotLiveCoPilotSnapshot, BotLivePlatformCapabilities, ComputerRect, CreateBotRequest,
    DeicticPointerContext, RemoteBotAction, StartBotLiveCoPilotRequest,
};
use vibex_desktop_runtime::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_v2_bot_live_actions_execute_and_emit_live_events() {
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
            name: "RemoteLiveBot".to_string(),
            description: Some("Tests Remote v2 Live Co-Pilot sync".to_string()),
            template_id: None,
            avatar: None,
            reply_style: None,
            soul: Some("Stay concise.".to_string()),
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            memory_config: None,
            look_around: None,
        })
        .await
        .unwrap();

    let live = runtime.bot_live();
    let mut live_rx = live.subscribe_events();

    // 1. Read-only probe & empty snapshot via RemoteBotAction.
    let caps_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotProbeCapabilities)
        .await
        .unwrap();
    let _caps: BotLivePlatformCapabilities = serde_json::from_value(caps_val).unwrap();
    let empty_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotGetSnapshot)
        .await
        .unwrap();
    let empty: Option<BotLiveCoPilotSnapshot> = serde_json::from_value(empty_val).unwrap();
    assert!(empty.is_none());

    // 2. Start mock live session via RemoteBotAction::LiveCoPilotStart.
    let started_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotStart(Box::new(
            StartBotLiveCoPilotRequest {
                bot_id: bot.id.clone(),
                mode: Some(BotLiveCoPilotMode::CoOp),
                capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                backend: Some(BotLiveBackendSelection::NativeRealtime {
                    protocol: "mock".to_string(),
                    provider_profile_id: None,
                    endpoint_url: None,
                    model: "mock-live".to_string(),
                }),
                idle_timeout_secs: None,
                speak_replies: None,
                pointer_copilot_enabled: None,
                force_handover: false,
            },
        )))
        .await
        .unwrap();
    let started: BotLiveCoPilotSnapshot = serde_json::from_value(started_val).unwrap();
    assert_eq!(started.bot_id, bot.id);

    // 3. Switch capture scope to VirtualDesktop and enter Demonstrate mode.
    let scoped_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotSetCaptureScope {
            capture_scope: BotLiveCaptureScope::VirtualDesktop,
        })
        .await
        .unwrap();
    let scoped: BotLiveCoPilotSnapshot = serde_json::from_value(scoped_val).unwrap();
    assert_eq!(scoped.capture_scope, BotLiveCaptureScope::VirtualDesktop);

    let _ = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotSetMode {
            mode: BotLiveCoPilotMode::Demonstrate,
        })
        .await
        .unwrap();

    // 4. Forward VirtualDesktop/Mobile tap & circle gesture via RemoteBotAction.
    let click_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotIngestPointerClick {
            x: 240.0,
            y: 180.0,
        })
        .await
        .unwrap();
    assert!(click_val.is_null());

    let circle_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotIngestCircleRegion {
            rect: ComputerRect {
                x: 120.0,
                y: 120.0,
                width: 160.0,
                height: 80.0,
            },
        })
        .await
        .unwrap();
    let circled: DeicticPointerContext = serde_json::from_value(circle_val).unwrap();
    assert!(circled.bounds.is_some());

    // 5. Save and clear Demonstrate steps via RemoteBotAction.
    let saved_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotSaveDemo {
            topic: Some("remote-demo".to_string()),
        })
        .await
        .unwrap();
    let saved: BotLiveCoPilotSnapshot = serde_json::from_value(saved_val).unwrap();
    assert!(
        saved
            .demo_recording
            .as_ref()
            .and_then(|r| r.saved_memory_journal_id.as_ref())
            .is_some()
    );

    let cleared_val = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotClearDemo)
        .await
        .unwrap();
    let cleared: BotLiveCoPilotSnapshot = serde_json::from_value(cleared_val).unwrap();
    assert!(
        cleared
            .demo_recording
            .as_ref()
            .is_some_and(|r| r.steps.is_empty())
    );

    // 6. Stop cleanly via RemoteBotAction and verify bounded events arrived.
    let _ = live
        .execute_remote_action(RemoteBotAction::LiveCoPilotStop {
            reason: Some("remote_done".to_string()),
        })
        .await
        .unwrap();

    let mut saw_scope = false;
    let mut saw_ended = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !(saw_scope && saw_ended) {
        if let Ok(ev) = live_rx.try_recv() {
            let wrapped = vibex_core::BotEvent::LiveCoPilotEvent {
                event: Box::new(ev.clone()),
            };
            let encoded = serde_json::to_value(&wrapped).unwrap();
            let decoded: vibex_core::BotEvent = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded, wrapped);
            match ev.kind {
                BotLiveCoPilotEventKind::CaptureScopeChanged {
                    capture_scope: BotLiveCaptureScope::VirtualDesktop,
                } => saw_scope = true,
                BotLiveCoPilotEventKind::SessionEnded { .. } => saw_ended = true,
                _ => {}
            }
        } else {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    assert!(saw_scope, "expected CaptureScopeChanged event");
    assert!(saw_ended, "expected SessionEnded event");

    let _ = runtime.shutdown().await;
}
