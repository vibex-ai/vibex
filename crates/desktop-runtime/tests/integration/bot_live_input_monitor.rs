//! Integration test for M2 global physical input monitor, circle-region
//! grounding, and honest capability degradation through `DesktopRuntime::bot_live`.

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use vibex_computer::fixture::FixtureEngine;
use vibex_core::{
    BotLiveCapabilitySupport, BotLiveCaptureScope, BotLiveCoPilotEventKind, BotLiveCoPilotMode,
    BotLiveCoPilotPhase, BotLivePointerGesture, ComputerRect, CreateBotRequest,
    StartBotLiveCoPilotRequest,
};
use vibex_desktop_runtime::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};
use vibex_realtime::{
    HostInputSignal, InputMonitorEvent, MockLiveCortexBackend, NullAudioBackend,
    SimulatedInputMonitor,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_monitor_grounds_circle_degrades_honestly_and_hard_stops_on_double_esc() {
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
            name: "CoPilotM2".to_string(),
            description: Some("M2 input monitor integration test".to_string()),
            template_id: None,
            avatar: None,
            reply_style: None,
            soul: Some("Be concise.".to_string()),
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

    let mock_backend = MockLiveCortexBackend::new(Vec::new());
    let recorder = mock_backend.recorder();
    let (sim_monitor, sim_handle) = SimulatedInputMonitor::new();
    let live = runtime.bot_live();
    let mut events = live.subscribe_events();

    let started = live
        .start_session_with_parts(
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
            Box::new(mock_backend),
            Box::new(NullAudioBackend::default()),
            Box::new(sim_monitor),
        )
        .await
        .unwrap();
    assert_eq!(started.phase, BotLiveCoPilotPhase::Listening);

    // 1. CircleDragFinished grounds the region and injects deictic context into Live Cortex.
    assert!(sim_handle.send_circle_finished(
        ComputerRect {
            x: 100.0,
            y: 80.0,
            width: 160.0,
            height: 70.0,
        },
        1_000,
    ));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if recorder
                .lock()
                .unwrap()
                .received_texts
                .iter()
                .any(|t| t.contains("circle_region"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    let snap = live.snapshot().await.unwrap();
    let anchor = snap.latest_pointer.expect("pointer anchor present");
    assert_eq!(anchor.gesture, BotLivePointerGesture::CircleRegion);
    assert!(anchor.bounds.is_some());

    // 2. MonitorDegraded updates capabilities honestly and emits CapabilitiesDegraded.
    assert!(sim_handle.send(InputMonitorEvent::MonitorDegraded {
        reason: "Wayland test boundary".to_string(),
    }));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let s = live.snapshot().await.unwrap();
            if s.capabilities.physical_input_monitor == BotLiveCapabilitySupport::Degraded
                && s.capabilities
                    .notes
                    .iter()
                    .any(|n| n.contains("Wayland test boundary"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    // 3. Double physical Escape via InputMonitor triggers immediate HardStopped.
    assert!(sim_handle.send_signal(HostInputSignal::KeyPress {
        is_escape: true,
        timestamp_ms: 2_000,
        is_synthetic: false,
    }));
    assert!(sim_handle.send_signal(HostInputSignal::KeyPress {
        is_escape: true,
        timestamp_ms: 2_250,
        is_synthetic: false,
    }));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if live.snapshot().await.unwrap().phase == BotLiveCoPilotPhase::Stopped {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    let mut saw_anchor = false;
    let mut saw_degraded = false;
    while let Ok(ev) = events.try_recv() {
        match ev.kind {
            BotLiveCoPilotEventKind::PointerAnchorUpdated { .. } => saw_anchor = true,
            BotLiveCoPilotEventKind::CapabilitiesDegraded { .. } => saw_degraded = true,
            _ => {}
        }
    }
    assert!(saw_anchor);
    assert!(saw_degraded);

    let _ = live.stop_session("test_done").await;
    let _ = runtime.shutdown().await;
}
