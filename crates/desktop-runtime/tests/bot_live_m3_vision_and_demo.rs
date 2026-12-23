//! End-to-end integration tests for M3:
//! 1. Change-gated real-time screen capture pump, pointer trail/click-ripple
//!    compositing, and `Alt/Option` circle-region crop fast-path;
//! 2. `Demonstrate` ("show me") semantic step recording, owner-triggered replay
//!    through `ComputerService` (`FixtureEngine`), and Bot memory persistence.

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use vibex_computer::fixture::FixtureEngine;
use vibex_core::{
    BotLiveCaptureScope, BotLiveCoPilotEventKind, BotLiveCoPilotMode, BotLiveCoPilotPhase,
    ComputerRect, CreateBotRequest, StartBotLiveCoPilotRequest, unix_timestamp_ms,
};
use vibex_desktop_runtime::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};
use vibex_realtime::{
    HostInputSignal, MockLiveCortexBackend, NullAudioBackend, RawRgbFrame, SimulatedInputMonitor,
    SimulatedScreenFrameSource,
};

fn solid_rgb_frame(w: u32, h: u32, rgb: [u8; 3], captured_at_ms: i64) -> RawRgbFrame {
    let mut buf = Vec::with_capacity((w * h * 3) as usize);
    for _ in 0..(w * h) {
        buf.extend_from_slice(&rgb);
    }
    RawRgbFrame {
        width: w,
        height: h,
        rgb: buf,
        logical_bounds: ComputerRect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 800.0,
        },
        captured_at_ms,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn m3_change_gated_frame_pump_pointer_compositing_and_demonstrate_replay_flow() {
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
            name: "DemoBotM3".to_string(),
            description: Some("M3 vision and demonstrate test bot".to_string()),
            template_id: None,
            avatar: None,
            reply_style: None,
            soul: Some("Observe carefully and replay reliably.".to_string()),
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

    let now_ms = unix_timestamp_ms();
    let frame_source = Arc::new(SimulatedScreenFrameSource::new(vec![solid_rgb_frame(
        640,
        400,
        [24, 30, 42],
        now_ms,
    )]));
    let mock_backend = MockLiveCortexBackend::new(Vec::new());
    let recorder = mock_backend.recorder();
    let (sim_monitor, sim_handle) = SimulatedInputMonitor::new();
    let live = runtime.bot_live();
    let mut events = live.subscribe_events();

    let started = live
        .start_session_with_frame_source(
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
            Arc::clone(&frame_source) as Arc<dyn vibex_realtime::ScreenFrameSource>,
            Duration::from_millis(25),
        )
        .await
        .unwrap();
    assert_eq!(started.phase, BotLiveCoPilotPhase::Listening);

    // 1. Initial frame arrives from change-gated pump.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if recorder.lock().unwrap().received_frames >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    let count_after_first = recorder.lock().unwrap().received_frames;
    assert_eq!(count_after_first, 1);

    // Static screen stays gated (no frame flood over 150 ms).
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(recorder.lock().unwrap().received_frames, count_after_first);

    // 2. Circle-region fast-path streams a crisp cropped JPEG + deictic note.
    assert!(sim_handle.send_circle_finished(
        ComputerRect {
            x: 120.0,
            y: 100.0,
            width: 240.0,
            height: 120.0,
        },
        unix_timestamp_ms(),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ready = {
                let guard = recorder.lock().unwrap();
                guard.received_frames >= 2
                    && guard
                        .received_texts
                        .iter()
                        .any(|t| t.contains("circle_region"))
            };
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    // 3. Switch to Demonstrate ("show me") mode and record semantic human steps.
    let demo_snap = live
        .set_mode(BotLiveCoPilotMode::Demonstrate)
        .await
        .unwrap();
    assert_eq!(demo_snap.mode, BotLiveCoPilotMode::Demonstrate);
    assert!(demo_snap.demo_recording.is_some());

    // Simulate pointer trail + physical click on fixture target.
    let t0 = unix_timestamp_ms();
    assert!(sim_handle.send_signal(HostInputSignal::PointerMove {
        point: (200.0, 150.0),
        timestamp_ms: t0,
        is_synthetic: false,
    }));
    assert!(sim_handle.send_signal(HostInputSignal::PointerClick {
        point: (240.0, 180.0),
        timestamp_ms: t0 + 40,
        is_synthetic: false,
    }));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = live.snapshot().await.unwrap();
            if snap
                .demo_recording
                .as_ref()
                .is_some_and(|r| !r.steps.is_empty())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    // Also verify a changed screen + active click ripple emits another composited frame
    // once the 500 ms active cadence window elapses.
    frame_source.push(solid_rgb_frame(
        640,
        400,
        [210, 215, 225],
        unix_timestamp_ms() + 600,
    ));
    let before_change = recorder.lock().unwrap().received_frames;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if recorder.lock().unwrap().received_frames > before_change {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // 4. Owner-confirmed replay executes recorded click step via FixtureEngine!
    let replayed = live.replay_demo_recording().await.unwrap();
    let rec_after_replay = replayed.demo_recording.as_ref().unwrap();
    assert!(!rec_after_replay.replay_running);
    assert!(
        rec_after_replay
            .last_replay_summary
            .as_deref()
            .is_some_and(|s| s.contains("Replayed 1/1")),
        "unexpected replay summary: {:?}",
        rec_after_replay.last_replay_summary
    );

    // 5. Save demonstrated workflow to Bot topic memory with Undo journal!
    let saved = live
        .save_demo_recording_to_memory(Some("deploy-checklist".to_string()))
        .await
        .unwrap();
    let journal_id = saved
        .demo_recording
        .as_ref()
        .and_then(|r| r.saved_memory_journal_id.clone())
        .expect("saved memory journal id");
    assert!(!journal_id.is_empty());

    // 6. Clear demonstration steps cleanly.
    let cleared = live.clear_demo_recording().await.unwrap();
    assert!(
        cleared
            .demo_recording
            .as_ref()
            .is_some_and(|r| r.steps.is_empty())
    );

    let mut saw_demo_event = false;
    while let Ok(ev) = events.try_recv() {
        if matches!(
            ev.kind,
            BotLiveCoPilotEventKind::DemoRecordingUpdated { .. }
        ) {
            saw_demo_event = true;
        }
    }
    assert!(saw_demo_event);

    let summary = live.stop_session("m3_test_done").await.unwrap().unwrap();
    assert!(summary.action_count >= 1);
    assert!(!summary.memory_journal_ids.is_empty());
    let _ = runtime.shutdown().await;
}
