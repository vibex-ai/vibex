use super::*;
use std::time::{Duration, Instant};
use vibex_core::{CreateBotRequest, CreateBotRoomRequest};
use vibex_desktop_model::{
    SidebarModeTabOrder, SidebarMultiInstanceLayout, SidebarRuntimeScope, StartupDestination,
};
use vibex_desktop_runtime::{
    DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade, HomeOwnerControlConfig,
    HomeOwnerControlHandle, HomeOwnerKind,
};

async fn wait_and_draw_until<F>(cx: &mut VisualTestContext, timeout: Duration, mut pred: F) -> bool
where
    F: FnMut(&mut VisualTestContext) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        if pred(cx) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        cx.background_executor
            .timer(Duration::from_millis(25))
            .await;
    }
}

fn test_temp_root() -> tempfile::TempDir {
    if let Ok(home) = std::env::var("HOME") {
        let base = std::path::PathBuf::from(home).join("tmp");
        if std::fs::create_dir_all(&base).is_ok()
            && let Ok(dir) = tempfile::tempdir_in(&base)
        {
            return dir;
        }
    }
    tempfile::tempdir().expect("create isolated test temp dir")
}

/// Behavioral regression test covering attaching to an occupied runtime without
/// interrupting it (both local loopback attach and remote SSH attach):
/// 1. `BotsFirst` + `StartupDestination::NewSession` stays on the Bot stage and
///    hydrates Bot list + direct timeline without being hijacked to New Session
///    or having `agent_loading` prematurely cleared.
/// 2. `ProjectsFirst` + `RestoreWorkbench` with a persisted Bot session cleanly
///    lands on the Project session, populates the `BotSessions` filter, loads
///    NormalBot, parallel sub-topics, heavy (>280 KiB hidden-tail) timelines,
///    BotRoom transcripts, and preserves local-attach identity + Bot hydration
///    across `RuntimeUiSignal::RemoteReconnected`.
/// 3. Remote attach (`install_remote_client`) kicks off Bot sync immediately
///    alongside `load_agent_overview` instead of deferring 350 ms.
/// 4. Multi-instance (`All + Tabs`) switching away from a local-attached host
///    to a remote runtime keeps `local_attached` parked, maintains `"local"` in
///    `bot_shell.runtime_mirrors`, and reuses `local_attached` when switching
///    back to `"local"` without falling back into `HomeLocked`.
#[gpui::test]
async fn attach_to_occupied_runtime_hydrates_bot_sessions_reliably(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(gpui_tokio::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.executor().allow_parking();

    let home = test_temp_root();
    let home_path = home.path().to_path_buf();

    let owner_config = DesktopRuntimeConfig::isolated_test(&home_path);
    let client_config = owner_config.clone();
    let db_path = owner_config.database_path.clone();

    let owner_runtime = cx
        .update(|cx| {
            gpui_tokio::Tokio::spawn(cx, async move {
                DesktopRuntime::start(owner_config).await.unwrap()
            })
        })
        .await
        .unwrap();

    let (bot1, bot1_sid, bot1_topic_sid, bot2, bot2_sid, room, project_sid, _managed_sid) = {
        let rt = owner_runtime.clone();
        let db = db_path.clone();
        let ws_dir = home_path.join("project-a");
        std::fs::create_dir_all(&ws_dir).unwrap();
        cx.update(|cx| {
            gpui_tokio::Tokio::spawn(cx, async move {
                let bot1 = rt
                    .bots()
                    .create_bot(CreateBotRequest {
                        name: "NormalBot".to_string(),
                        description: Some("Normal bot".to_string()),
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
                let bot1_sid = bot1.home_session_id.clone().expect("bot1 home");
                let topic1 = rt
                    .bots()
                    .create_direct_topic(&bot1.id, Some("Topic Alpha".to_string()))
                    .await
                    .unwrap();
                let bot1_topic_sid = topic1.id.clone();

                let bot2 = rt
                    .bots()
                    .create_bot(CreateBotRequest {
                        name: "HeavyBot".to_string(),
                        description: Some("Heavy hidden+tool bot".to_string()),
                        template_id: None,
                        avatar: None,
                        reply_style: None,
                        soul: Some("Be thorough.".to_string()),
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
                let bot2_sid = bot2.home_session_id.clone().expect("bot2 home");

                let room = rt
                    .bots()
                    .create_bot_room(CreateBotRoomRequest {
                        title: "TeamRoom".to_string(),
                        member_bot_ids: vec![bot1.id.clone(), bot2.id.clone()],
                        member_refs: None,
                        lead_bot_id: Some(bot1.id.clone()),
                        reply_mode: Some(vibex_core::BotRoomReplyMode::DefaultBot),
                        group_id: None,
                    })
                    .unwrap();

                let mut conn = vibex_db::open_database(&db).unwrap();
                for (sid, prefix) in [(&bot1_sid, "Bot1Home"), (&bot1_topic_sid, "Bot1Topic")] {
                    vibex_db::TimelineRepository::append(
                        &mut conn,
                        sid,
                        TimelineSource::User,
                        TimelinePayload::UserMessage(UserMessagePayload {
                            text: format!("{prefix} user hello"),
                            ..Default::default()
                        }),
                        None,
                        None,
                        TimelineRedactionState::None,
                    )
                    .unwrap();
                    vibex_db::TimelineRepository::append(
                        &mut conn,
                        sid,
                        TimelineSource::Agent,
                        TimelinePayload::AgentMessage(AgentMessagePayload {
                            text: format!("{prefix} agent reply"),
                            is_final: true,
                        }),
                        None,
                        None,
                        TimelineRedactionState::None,
                    )
                    .unwrap();
                }

                // Older visible turn followed by a large hidden routine + tool tail (>280 KiB).
                vibex_db::TimelineRepository::append(
                    &mut conn,
                    &bot2_sid,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "HeavyBot visible question".to_string(),
                        ..Default::default()
                    }),
                    None,
                    None,
                    TimelineRedactionState::None,
                )
                .unwrap();
                vibex_db::TimelineRepository::append(
                    &mut conn,
                    &bot2_sid,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "HeavyBot visible answer".to_string(),
                        is_final: true,
                    }),
                    None,
                    None,
                    TimelineRedactionState::None,
                )
                .unwrap();
                vibex_db::TimelineRepository::append(
                    &mut conn,
                    &bot2_sid,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "[Scheduled task: background check]\nCheck repo status".to_string(),
                        ..Default::default()
                    }),
                    None,
                    None,
                    TimelineRedactionState::None,
                )
                .unwrap();
                for idx in 0..8 {
                    let big_output = format!("chunk-{idx}-{}", "x".repeat(40_000));
                    vibex_db::TimelineRepository::append(
                        &mut conn,
                        &bot2_sid,
                        TimelineSource::Agent,
                        TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                            tool_call_id: format!("call_{idx}"),
                            tool_name: format!("shell_{idx}"),
                            status: vibex_core::ToolCallStatus::Completed,
                            summary: format!("shell check {idx}"),
                            input_summary: Some("git status".to_string()),
                            output_summary: Some(big_output),
                            raw_extension: None,
                        }),
                        None,
                        None,
                        TimelineRedactionState::None,
                    )
                    .unwrap();
                }
                vibex_db::TimelineRepository::append(
                    &mut conn,
                    &bot2_sid,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "[[QUIET]]".to_string(),
                        is_final: true,
                    }),
                    None,
                    None,
                    TimelineRedactionState::None,
                )
                .unwrap();

                vibex_db::BotRoomMessageRepository::insert(
                    &conn,
                    &vibex_core::BotRoomMessage {
                        id: "room_msg_1".to_string(),
                        room_id: room.id.clone(),
                        sender_kind: vibex_core::BotRoomSenderKind::User,
                        sender_bot_id: None,
                        sender_instance_id: None,
                        sender_label: "User".to_string(),
                        text: "Hello room".to_string(),
                        routed_bot_ids: vec![bot1.id.clone()],
                        created_at_ms: 1_700_000_001_000,
                    },
                )
                .unwrap();

                let (project, workspace) = vibex_db::WorkspaceRepository::ensure(
                    &conn,
                    ws_dir,
                    vibex_core::WorkspaceMode::CurrentCheckout,
                )
                .unwrap();
                let project_sid = VibexSessionId::parse("session_attach_project_1").unwrap();
                let session = vibex_core::AgentSession {
                    id: project_sid.clone(),
                    title: "Project Session 1".to_string(),
                    project_id: project.id.clone(),
                    workspace_id: workspace.id.clone(),
                    workspace_root: workspace.root_path.clone(),
                    workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                    agent_id: AgentId::parse("codex").unwrap(),
                    state: vibex_core::AgentSessionState::Idle,
                    safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                    created_at_ms: 1_700_000_000_000,
                    updated_at_ms: 1_700_000_000_100,
                    last_message_at_ms: 1_700_000_000_100,
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    tools: Default::default(),
                    transport: vibex_core::SessionTransport::Acp,
                    terminal: None,
                };
                vibex_db::SessionRepository::insert(&conn, &session).unwrap();
                vibex_db::TimelineRepository::append(
                    &mut conn,
                    &project_sid,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "Project user msg".to_string(),
                        ..Default::default()
                    }),
                    None,
                    None,
                    TimelineRedactionState::None,
                )
                .unwrap();
                vibex_db::TimelineRepository::append(
                    &mut conn,
                    &project_sid,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "Project reply msg".to_string(),
                        is_final: true,
                    }),
                    None,
                    None,
                    TimelineRedactionState::None,
                )
                .unwrap();

                let managed_sid = VibexSessionId::parse("session_attach_bot_managed_1").unwrap();
                let managed_session = vibex_core::AgentSession {
                    id: managed_sid.clone(),
                    title: "Bot Managed Session".to_string(),
                    project_id: project.id.clone(),
                    workspace_id: workspace.id.clone(),
                    workspace_root: workspace.root_path,
                    workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                    agent_id: AgentId::parse("codex").unwrap(),
                    state: vibex_core::AgentSessionState::Idle,
                    safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                    created_at_ms: 1_700_000_000_200,
                    updated_at_ms: 1_700_000_000_300,
                    last_message_at_ms: 1_700_000_000_300,
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    tools: Default::default(),
                    transport: vibex_core::SessionTransport::Acp,
                    terminal: None,
                };
                vibex_db::SessionRepository::insert(&conn, &managed_session).unwrap();
                vibex_db::BotManagedSessionRepository::upsert(
                    &conn,
                    &vibex_core::BotManagedSessionRecord {
                        bot_id: bot1.id.clone(),
                        session_id: managed_sid.clone(),
                        project_id: project.id,
                        workspace_id: workspace.id,
                        origin: vibex_core::BotManagedSessionOrigin::Created,
                        state: vibex_core::BotManagedSessionState::Controlled,
                        keep_open: false,
                        item_id: None,
                        note: None,
                        created_at_ms: 1_700_000_000_200,
                        updated_at_ms: 1_700_000_000_300,
                    },
                )
                .unwrap();

                (
                    bot1,
                    bot1_sid,
                    bot1_topic_sid,
                    bot2,
                    bot2_sid,
                    room,
                    project_sid,
                    managed_sid,
                )
            })
        })
        .await
        .unwrap()
    };

    let (yield_tx, _yield_rx) = std::sync::mpsc::channel();
    let owner_tokio = cx.update(|cx| gpui_tokio::Tokio::handle(cx));
    let hooks = Arc::new(DesktopHomeControlHooks {
        runtime: owner_runtime.clone(),
        application_id: client_config.application_id.clone(),
        tokio_handle: owner_tokio,
        parked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        yield_tx,
    });
    let owner_control = HomeOwnerControlHandle::install(
        HomeOwnerControlConfig {
            home_dir: home_path.clone(),
            owner_kind: HomeOwnerKind::Desktop,
            application_id: client_config.application_id.clone(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            local_gateway: owner_runtime.local_gateway_record(),
            supervisor: None,
        },
        hooks,
    )
    .unwrap();
    owner_runtime.set_home_owner_gateway_publisher(Some(owner_control.gateway_publisher()));

    // 1. Local attach with BotsFirst + StartupDestination::NewSession stays in Bot mode
    //    and loads Bots + direct conversation timeline.
    {
        let mut state = DesktopUiStateV1::default();
        state.appearance.locale = LocaleMode::En;
        state.onboarding.mark_auto_skipped(None);
        state.bot_sidebar.enabled = true;
        state.workbench.sidebar_mode_tab_order = SidebarModeTabOrder::BotsFirst;
        state.desktop_behavior.startup_destination = StartupDestination::NewSession;
        state.workbench.selected_session_id = Some(project_sid.as_str().to_string());
        UiStateStore::new(ui_state_path(&home_path))
            .save(&state)
            .unwrap();

        let slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
        let stored = slot.clone();
        let cfg = client_config.clone();
        let init_state = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                let mut wb =
                    VibexWorkbench::with_initial_state(Some(cfg), init_state, None, window, cx);
                wb.startup_loading = false;
                wb.onboarding.open = false;
                wb
            });
            *stored.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workbench = slot.borrow().clone().unwrap();

        workbench.update(cx, |wb, cx| wb.boot_local_runtime(cx));
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(10), |cx| {
                workbench.read_with(cx, |wb, _| {
                    matches!(wb.runtime_status, RuntimeStatus::HomeLocked { .. })
                })
            })
            .await,
            "second instance should observe HomeLocked"
        );
        let (owner_kind, gateway) = workbench.read_with(cx, |wb, _| match &wb.runtime_status {
            RuntimeStatus::HomeLocked { owner, .. } => {
                (owner.owner_kind, owner.local_gateway.clone())
            }
            other => panic!("unexpected status: {other:?}"),
        });
        workbench.update(cx, |wb, cx| {
            wb.attach_to_local_home_owner(owner_kind, gateway, cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(10), |cx| {
                workbench.read_with(cx, |wb, _| {
                    matches!(wb.runtime_status, RuntimeStatus::Ready)
                        && wb.sessions_loaded
                        && wb.bot_shell.has_applied_backend_snapshot
                        && !wb.agent_loading
                        && !wb.timeline.items.is_empty()
                })
            })
            .await,
            "local attach in BotsFirst + NewSession mode must load Bot timeline"
        );
        // Drain deferred frame hooks to verify New Session never hijacks Bot mode.
        for _ in 0..3 {
            cx.background_executor
                .timer(Duration::from_millis(30))
                .await;
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
        }
        workbench.read_with(cx, |wb, _| {
            assert!(wb.bot_shell.bot_mode, "must stay in Bot mode");
            assert!(
                !wb.new_session_open,
                "StartupDestination::NewSession must not hijack active Bot stage"
            );
            assert_eq!(wb.bot_shell.bots.len(), 2);
            assert_eq!(wb.bot_shell.statuses.len(), 2);
            assert_eq!(wb.bot_shell.bot_rooms.len(), 1);
            assert!(
                !wb.timeline.items.is_empty(),
                "active Bot direct timeline must remain populated"
            );
            let snap = wb
                .bot_shell
                .nsh_host
                .as_ref()
                .expect("Bot NSH host should mount")
                .bridge
                .latest_snapshot();
            assert_eq!(snap.statuses.len(), 2);
            assert!(
                !snap.direct_timeline.is_empty(),
                "NSH Bot snapshot must carry direct timeline messages"
            );
            assert!(!snap.direct_timeline_loading);
        });

        workbench.update(cx, |wb, cx| {
            wb.ui_writer = None;
            wb.stop_bot_nsh_host(cx);
            wb.disconnect_local_attached(cx);
        });
        cx.run_until_parked();
    }

    // 2. ProjectsFirst + RestoreWorkbench with persisted Bot home session + BotSessions filter
    //    + sub-topic + HeavyBot + BotRoom + RemoteReconnected recovery.
    {
        let mut state = DesktopUiStateV1::default();
        state.appearance.locale = LocaleMode::En;
        state.onboarding.mark_auto_skipped(None);
        state.bot_sidebar.enabled = true;
        state.workbench.sidebar_mode_tab_order = SidebarModeTabOrder::ProjectsFirst;
        state.desktop_behavior.startup_destination = StartupDestination::RestoreWorkbench;
        state.workbench.selected_session_id = Some(bot1_sid.as_str().to_string());
        UiStateStore::new(ui_state_path(&home_path))
            .save(&state)
            .unwrap();

        let slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
        let stored = slot.clone();
        let cfg = client_config.clone();
        let init_state = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                let mut wb =
                    VibexWorkbench::with_initial_state(Some(cfg), init_state, None, window, cx);
                wb.startup_loading = false;
                wb.onboarding.open = false;
                wb
            });
            *stored.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workbench = slot.borrow().clone().unwrap();

        workbench.update(cx, |wb, cx| wb.boot_local_runtime(cx));
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(10), |cx| {
                workbench.read_with(cx, |wb, _| {
                    matches!(wb.runtime_status, RuntimeStatus::HomeLocked { .. })
                })
            })
            .await
        );
        let (owner_kind, gateway) = workbench.read_with(cx, |wb, _| match &wb.runtime_status {
            RuntimeStatus::HomeLocked { owner, .. } => {
                (owner.owner_kind, owner.local_gateway.clone())
            }
            other => panic!("unexpected status: {other:?}"),
        });
        workbench.update(cx, |wb, cx| {
            wb.attach_to_local_home_owner(owner_kind, gateway, cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(10), |cx| {
                workbench.read_with(cx, |wb, _| {
                    matches!(wb.runtime_status, RuntimeStatus::Ready)
                        && wb.sessions_loaded
                        && wb.bot_shell.has_applied_backend_snapshot
                        && !wb.agent_loading
                })
            })
            .await
        );
        workbench.read_with(cx, |wb, _| {
            assert!(!wb.bot_shell.bot_mode);
            assert!(
                !wb.new_session_open,
                "early Bot snapshot must not open New Session before project overview arrives"
            );
            assert!(
                wb.selected_session_id
                    .as_ref()
                    .is_some_and(|sid| !wb.is_bot_session(sid)),
                "Projects mode should restore a non-Bot project session"
            );
            assert_eq!(wb.bot_shell.bot_created_session_ids.len(), 1);
            assert_eq!(wb.bot_shell.all_managed_sessions.len(), 1);
        });

        // Switch to Bots and verify NormalBot, sub-topic, HeavyBot, and BotRoom.
        workbench.update(cx, |wb, cx| {
            wb.enter_bot_mode(cx);
            wb.select_bot_space_bot(bot1.id.clone(), cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.timeline.session_id.as_ref() == Some(&bot1_sid)
                        && wb.timeline.items.len() >= 2
                        && !wb.agent_loading
                })
            })
            .await,
            "NormalBot direct timeline should hydrate"
        );

        workbench.update(cx, |wb, cx| {
            wb.select_bot_space_topic(bot1.id.clone(), bot1_topic_sid.clone(), cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.timeline.session_id.as_ref() == Some(&bot1_topic_sid)
                        && wb.timeline.items.len() >= 2
                        && !wb.agent_loading
                })
            })
            .await,
            "Bot sub-topic timeline should hydrate"
        );

        workbench.update(cx, |wb, cx| {
            wb.select_bot_space_bot(bot2.id.clone(), cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.timeline.session_id.as_ref() == Some(&bot2_sid) && !wb.agent_loading
                })
            })
            .await,
            "HeavyBot timeline should hydrate"
        );

        workbench.update(cx, |wb, cx| {
            wb.select_bot_space_room(room.id.clone(), cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| !wb.bot_shell.selected_room_messages.is_empty())
            })
            .await,
            "BotRoom messages should hydrate"
        );

        // Reconnect signal must keep local-attached note and trigger a Bot snapshot refresh.
        let prev_gen = workbench.read_with(cx, |wb, _| wb.bot_shell.sync_generation);
        workbench.update(cx, |wb, cx| {
            wb.apply_runtime_ui_signals(vec![RuntimeUiSignal::RemoteReconnected], cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.bot_shell.sync_generation > prev_gen && !wb.bot_shell.sync_in_flight
                })
            })
            .await,
            "RemoteReconnected must refresh Bot snapshot"
        );
        workbench.read_with(cx, |wb, _| {
            let note = wb.runtime_note.as_deref().unwrap_or("");
            assert!(
                note.contains("Attached locally") || note.contains("已本地附着"),
                "local_attached runtime note must not be overwritten on reconnect: {note:?}"
            );
            assert_eq!(wb.bot_shell.bots.len(), 2);
        });

        workbench.update(cx, |wb, cx| {
            wb.ui_writer = None;
            wb.stop_bot_nsh_host(cx);
            wb.disconnect_local_attached(cx);
        });
        cx.run_until_parked();
    }

    // 3. Remote attach (`install_remote_client`) starts Bot sync immediately instead of
    //    deferring 350 ms in background housekeeping.
    {
        let mut state = DesktopUiStateV1::default();
        state.appearance.locale = LocaleMode::En;
        state.onboarding.mark_auto_skipped(None);
        state.bot_sidebar.enabled = true;
        state.workbench.sidebar_mode_tab_order = SidebarModeTabOrder::BotsFirst;
        state.desktop_behavior.startup_destination = StartupDestination::RestoreWorkbench;
        state.workbench.selected_session_id = Some(project_sid.as_str().to_string());

        let slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
        let stored = slot.clone();
        let cfg = client_config.clone();
        let init_state = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                let mut wb =
                    VibexWorkbench::with_initial_state(Some(cfg), init_state, None, window, cx);
                wb.startup_loading = false;
                wb.onboarding.open = false;
                wb
            });
            *stored.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workbench = slot.borrow().clone().unwrap();

        let home_for_attach = home_path.clone();
        let db_for_attach = db_path.clone();
        let attached = cx
            .update(|_, cx| {
                gpui_tokio::Tokio::spawn(cx, async move {
                    crate::local_home_attach::bootstrap_local_desktop_attachment(
                        &home_for_attach,
                        &db_for_attach,
                        Some(HomeOwnerKind::Desktop),
                        None,
                    )
                    .await
                    .unwrap()
                })
            })
            .await
            .unwrap();
        let cred = crate::remote_client::DesktopRemoteCredential {
            schema_version: "vibex-desktop-remote.v1".to_string(),
            record: vibex_remote_client::RemoteCredentialRecord {
                server_url: attached.endpoint.clone(),
                auth: vibex_core::RemoteAuthProof {
                    device_id: vibex_core::DeviceId::new(),
                    auth_token: "test-token".to_string(),
                },
                device_identity_public_key: "pub".to_string(),
                server_identity_public_key: None,
            },
            identity_private_key: "priv".to_string(),
            expected_server_id: attached.server_id.clone(),
            allow_insecure_local_dev: false,
            display_name: Some("SshAttached".to_string()),
            server_kind: attached.server_kind,
            pinned_tls_certificate_der: None,
            relay: None,
        };
        let remote_client = crate::runtime_pool::DesktopRemoteClient {
            runtime_id: "ssh_attached_1".to_string(),
            credential: cred,
            backend: attached.backend.clone(),
        };
        let started_immediately = workbench.update(cx, |wb, cx| {
            wb.install_remote_client(remote_client, cx);
            wb.bot_shell.sync_in_flight
        });
        assert!(
            started_immediately,
            "install_remote_client must start Bot snapshot sync immediately, not after 350ms"
        );
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.bot_shell.has_applied_backend_snapshot
                        && wb.bot_shell.bots.len() == 2
                        && !wb.agent_loading
                        && !wb.timeline.items.is_empty()
                })
            })
            .await,
            "SSH attach should hydrate Bots and direct timeline cleanly"
        );

        workbench.update(cx, |wb, cx| {
            wb.ui_writer = None;
            wb.stop_bot_nsh_host(cx);
            wb.disconnect_remote_client(cx);
        });
        cx.run_until_parked();
    }

    // 4. Multi-instance (`All + Tabs`): parking `local_attached` when switching to a
    //    remote runtime keeps `"local"` online with its Bot mirror, and switching back
    //    reuses `local_attached` without falling back into `HomeLocked`.
    {
        let mut state = DesktopUiStateV1::default();
        state.appearance.locale = LocaleMode::En;
        state.onboarding.mark_auto_skipped(None);
        state.bot_sidebar.enabled = true;
        state.workbench.sidebar_mode_tab_order = SidebarModeTabOrder::BotsFirst;
        state.desktop_behavior.startup_destination = StartupDestination::RestoreWorkbench;
        state.sidebar.runtime_scope = SidebarRuntimeScope::All;
        state.sidebar.multi_instance_layout = SidebarMultiInstanceLayout::Tabs;
        state.workbench.selected_session_id = Some(project_sid.as_str().to_string());
        UiStateStore::new(ui_state_path(&home_path))
            .save(&state)
            .unwrap();

        let slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
        let stored = slot.clone();
        let cfg = client_config.clone();
        let init_state = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                let mut wb =
                    VibexWorkbench::with_initial_state(Some(cfg), init_state, None, window, cx);
                wb.startup_loading = false;
                wb.onboarding.open = false;
                wb
            });
            *stored.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workbench = slot.borrow().clone().unwrap();
        workbench.update(cx, |wb, cx| wb.boot_local_runtime(cx));
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(10), |cx| {
                workbench.read_with(cx, |wb, _| {
                    matches!(wb.runtime_status, RuntimeStatus::HomeLocked { .. })
                })
            })
            .await
        );
        let (owner_kind, gateway) = workbench.read_with(cx, |wb, _| match &wb.runtime_status {
            RuntimeStatus::HomeLocked { owner, .. } => {
                (owner.owner_kind, owner.local_gateway.clone())
            }
            other => panic!("unexpected status: {other:?}"),
        });
        workbench.update(cx, |wb, cx| {
            wb.attach_to_local_home_owner(owner_kind, gateway, cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(10), |cx| {
                workbench.read_with(cx, |wb, _| {
                    matches!(wb.runtime_status, RuntimeStatus::Ready)
                        && wb.bot_shell.has_applied_backend_snapshot
                        && wb.bot_shell.bots.len() == 2
                })
            })
            .await
        );

        // Switch focal authority to a remote client while `local_attached` is active.
        let home_for_remote = home_path.clone();
        let db_for_remote = db_path.clone();
        let second_conn = cx
            .update(|_, cx| {
                gpui_tokio::Tokio::spawn(cx, async move {
                    crate::local_home_attach::bootstrap_local_desktop_attachment(
                        &home_for_remote,
                        &db_for_remote,
                        Some(HomeOwnerKind::Desktop),
                        None,
                    )
                    .await
                    .unwrap()
                })
            })
            .await
            .unwrap();
        let remote_cred = crate::remote_client::DesktopRemoteCredential {
            schema_version: "vibex-desktop-remote.v1".to_string(),
            record: vibex_remote_client::RemoteCredentialRecord {
                server_url: second_conn.endpoint.clone(),
                auth: vibex_core::RemoteAuthProof {
                    device_id: vibex_core::DeviceId::new(),
                    auth_token: "test-token-2".to_string(),
                },
                device_identity_public_key: "pub".to_string(),
                server_identity_public_key: None,
            },
            identity_private_key: "priv".to_string(),
            expected_server_id: second_conn.server_id.clone(),
            allow_insecure_local_dev: false,
            display_name: Some("RemotePeer".to_string()),
            server_kind: second_conn.server_kind,
            pinned_tls_certificate_der: None,
            relay: None,
        };
        let remote_client = crate::runtime_pool::DesktopRemoteClient {
            runtime_id: "remote_peer_1".to_string(),
            credential: remote_cred,
            backend: second_conn.backend.clone(),
        };
        workbench.update(cx, |wb, cx| {
            wb.install_remote_client(remote_client, cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.runtime_registry.active_runtime_id() == "remote_peer_1"
                        && wb.is_runtime_online(LOCAL_RUNTIME_ID)
                        && wb
                            .bot_shell
                            .runtime_mirrors
                            .get(LOCAL_RUNTIME_ID)
                            .is_some_and(|m| m.statuses.len() == 2)
                })
            })
            .await,
            "local_attached must stay online and mirrored in background while viewing remote runtime"
        );

        // Switch back to `"local"`: must reuse parked `local_attached` without hitting HomeLocked.
        workbench.update(cx, |wb, cx| {
            wb.activate_local_runtime(cx);
        });
        assert!(
            wait_and_draw_until(cx, Duration::from_secs(5), |cx| {
                workbench.read_with(cx, |wb, _| {
                    wb.runtime_registry.active_runtime_id() == LOCAL_RUNTIME_ID
                        && matches!(wb.runtime_status, RuntimeStatus::Ready)
                        && wb.local_attached.is_some()
                        && wb.bot_shell.has_applied_backend_snapshot
                        && wb.bot_shell.bots.len() == 2
                        && !wb.agent_loading
                        && !wb.timeline.items.is_empty()
                })
            })
            .await,
            "switching back to local must reuse local_attached and hydrate Bot data"
        );

        workbench.update(cx, |wb, cx| {
            wb.ui_writer = None;
            wb.stop_bot_nsh_host(cx);
            wb.disconnect_remote_client(cx);
            wb.disconnect_local_attached(cx);
        });
        cx.run_until_parked();
    }

    drop(owner_control);
    let rt = owner_runtime.clone();
    let _ = cx
        .update(|cx| gpui_tokio::Tokio::spawn(cx, async move { rt.shutdown().await }))
        .await;
}
