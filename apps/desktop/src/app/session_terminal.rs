use super::*;

impl VibexWorkbench {
    /// The page a terminal-mode session draws instead of a timeline.
    ///
    /// Everything the Agent says is inside its own TUI, so this surface is the
    /// whole conversation: no timeline, no composer, no permission cards. What
    /// Vibex keeps outside that rectangle — the sidebar dot, the title, unread,
    /// archive — is drawn by the shell around it exactly as for any session.
    ///
    /// The grid itself is framed as an embedded window: a gutter of the
    /// sidebar's tone runs around it and its corners are rounded, so the Agent's
    /// TUI reads as a terminal inside the workbench rather than as the workbench.
    /// The page draws no header of its own either — the session's title already
    /// rides the title bar, and repeating it here only cost the grid a row.
    pub(in crate::app) fn render_session_terminal_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.selected_session().cloned() else {
            return empty_center_content();
        };
        self.render_session_terminal_page_for_session(session, true, false, window, cx)
    }

    /// The terminal page for one session.
    ///
    /// The single-session column and every terminal tab in a group workspace
    /// draw the same page. `focused` says whether this page is the one the
    /// keyboard belongs to; a visible pane that does not hold it still streams
    /// its Agent's output, it just does not consume the focus hand-off.
    pub(in crate::app) fn render_session_terminal_page_for_session(
        &mut self,
        session: AgentSession,
        focused: bool,
        pane_focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = self.render_session_terminal_body(session, focused, window, cx);
        let window_fill = cx.theme().background;
        div()
            .id("session-terminal-page")
            .debug_selector(|| "session-terminal-page".to_string())
            .size_full()
            .min_w_0()
            .min_h_0()
            // The gutter is the sidebar's tone, so the window reads as a panel
            // set into the workbench rather than as the workbench itself.
            .p(px(SESSION_TERMINAL_FRAME_INSET))
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .id("session-terminal-window")
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded(px(SESSION_TERMINAL_WINDOW_RADIUS))
                    // The window owns the fill the grid would otherwise paint:
                    // a square surface background would spill into the corners
                    // the radius cuts away.
                    .bg(window_fill)
                    .border_1()
                    // A selected pane is marked by its content: a terminal
                    // lights its own rounded window, the way the active pane is
                    // drawn in a terminal multiplexer. The single-session page
                    // has no pane to mark and keeps the hairline.
                    .border_color(if pane_focused {
                        cx.theme().ring
                    } else {
                        cx.theme().border
                    })
                    .child(body),
            )
            .into_any_element()
    }

    /// The surface the page frames, or the stand-in that explains its absence.
    pub(in crate::app) fn render_session_terminal_body(
        &mut self,
        session: AgentSession,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A session whose Agent ended is answered before the surface is
        // considered. The link survives a quit on purpose — that is what lets
        // the page offer a restart — so checking the link first kept drawing the
        // dead grid, and the "Agent has exited" state never reached the reader.
        if matches!(
            session.state,
            vibex_core::AgentSessionState::Closed | vibex_core::AgentSessionState::Error
        ) {
            return self.render_session_terminal_placeholder(&session, cx);
        }
        let terminal_id = session
            .terminal
            .as_ref()
            .and_then(|facts| facts.terminal_id.clone());
        let transport = self.terminal_transport(cx);
        let (Some(terminal_id), Some(transport)) = (terminal_id, transport) else {
            // The two reasons this page cannot attach look identical on
            // screen, and they have different causes: a snapshot that arrived
            // without its link, or a runtime with no terminal transport. Say
            // which one it was, once, at the moment it happens.
            tracing::warn!(
                target: "vibex_desktop",
                error_code = "session_terminal_page_unattachable",
                has_terminal = session.terminal.is_some(),
                has_transport = self.terminal_transport(cx).is_some(),
                session_id = session.id.as_str(),
                "a terminal session page has nothing to attach"
            );
            return self.render_session_terminal_placeholder(&session, cx);
        };
        let key = session.id.as_str().to_string();
        let workspace_root = std::path::PathBuf::from(&session.workspace_root);
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.session_terminal_surfaces.entry(key.clone())
        {
            let transport = transport.transport;
            let surface_session = session.clone();
            let surface_terminal = TerminalSession {
                id: terminal_id.clone(),
                workspace_id: surface_session.workspace_id.clone(),
                title: surface_session.title.clone(),
                shell: String::new(),
                cwd: surface_session.workspace_root.clone(),
                rows: 24,
                cols: 100,
                status: vibex_core::TerminalStatus::Running,
                created_at_ms: surface_session.created_at_ms,
                updated_at_ms: surface_session.updated_at_ms,
                closed_at_ms: None,
            };
            let workbench = cx.entity().downgrade();
            let surface = cx.new(|cx| {
                TerminalSurface::from_session_shared_session_with_transport(
                    transport,
                    workspace_root,
                    surface_terminal,
                    window,
                    cx,
                )
                .with_open_url_handler(move |url, window, cx| {
                    workbench
                        .update(cx, |this, cx| {
                            this.try_open_web_link_in_embedded_browser(url, window, cx)
                        })
                        .unwrap_or(false)
                })
            });
            entry.insert(surface);
        }
        self.sync_session_terminal_surface_activity(cx);
        let surface = self.session_terminal_surfaces.get(&key).cloned();
        // The surface registers its focus handle while it renders, so the
        // keyboard moves on the deferred pass rather than in the middle of the
        // tree that is still being built.
        if focused
            && self.active_session_terminal_ids.contains(key.as_str())
            && self.session_terminal_focus_request.as_deref() == Some(key.as_str())
        {
            self.session_terminal_focus_request = None;
            if let Some(surface) = surface.clone() {
                cx.defer_in(window, move |_, window, cx| {
                    surface.update(cx, |surface, cx| surface.focus_input(window, cx));
                });
            }
        }
        surface
            .map(|surface| {
                // Rendered directly rather than through `cached`: a cached
                // element keeps the size it was first laid out at, so opening or
                // collapsing the right rail left the grid measuring the old
                // width and the PTY never claimed the space back.
                surface.into_any_element()
            })
            .unwrap_or_else(|| self.render_session_terminal_placeholder(&session, cx))
    }

    /// What the page shows when the session has no running PTY.
    pub(in crate::app) fn render_session_terminal_placeholder(
        &mut self,
        session: &AgentSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = if session.state == vibex_core::AgentSessionState::Error {
            crate::locale::text(
                "The Agent did not start in this session's terminal.",
                "该会话的终端未能启动 Agent。",
                "該會話的終端未能啟動 Agent。",
            )
        } else if session.state == vibex_core::AgentSessionState::Closed {
            // The Agent's process ended — the reader quit the CLI, or it
            // crashed. Saying so is the whole difference between a session that
            // looks idle and one that is gone.
            crate::locale::text("The Agent has exited.", "Agent 已退出。", "Agent 已退出。")
        } else {
            crate::locale::text(
                "This session's terminal is not running.",
                "该会话的终端未运行。",
                "該會話的終端未執行。",
            )
        };
        // A quit is recoverable: the session kept its row and the command it
        // ran, so restarting it is the same Agent in the same checkout rather
        // than a lookalike. Offering that here is the difference between "this
        // is over" and "you can pick it back up".
        let restartable = matches!(
            session.state,
            vibex_core::AgentSessionState::Closed
                | vibex_core::AgentSessionState::Error
                | vibex_core::AgentSessionState::Idle
        );
        let session_id = session.id.clone();
        let restarting =
            self.terminal_session_restart_pending.as_deref() == Some(session_id.as_str());
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(div().text_sm().child(message))
            .when_some(self.session_terminal_error.clone(), |this, error| {
                this.child(div().text_xs().text_color(cx.theme().danger).child(error))
            })
            .when(restartable, |this| {
                this.child(
                    Button::new("session-terminal-restart")
                        .small()
                        .secondary()
                        .loading(restarting)
                        .disabled(restarting)
                        .icon(IconName::Play)
                        .label(crate::locale::text(
                            "Restart Agent",
                            "重新启动 Agent",
                            "重新啟動 Agent",
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restart_terminal_session(session_id.clone(), cx);
                        })),
                )
            })
            .into_any_element()
    }

    /// Starts a terminal session's Agent again.
    ///
    /// The page shows the placeholder until the restarted snapshot arrives, so
    /// the button reports its own progress rather than leaving the reader
    /// pressing it twice.
    pub(in crate::app) fn restart_terminal_session(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let generation = self.session_generation;
        self.terminal_session_restart_pending = Some(session_id.as_str().to_string());
        let entity = cx.weak_entity();
        let restarted_id = session_id.clone();
        // A restart replaces the PTY, which is blocking work; keep it off the
        // frame thread like the initial start.
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().restart_terminal_session(restarted_id).await
        });
        self.agent_action_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await.unwrap_or_else(|_| {
                Err(vibex_backend::BackendError::failed(
                    "terminal_session_restart_cancelled",
                    "the runtime stopped before the terminal session restarted",
                ))
            });
            let _ = entity.update(cx, |this, cx| {
                if this.session_generation != generation {
                    return;
                }
                this.terminal_session_restart_pending = None;
                match outcome {
                    Ok(session) => {
                        this.agent_action_pending = false;
                        this.session_terminal_error = None;
                        // The restart replaced the PTY, so the surface bound to
                        // the old terminal id can only ever show the dead grid it
                        // was killed in. Dropping it makes the page build one for
                        // the new terminal, which is what re-attaches the poll
                        // loop; without this the content stayed frozen until a
                        // resize forced a fresh snapshot.
                        let key = session.id.as_str().to_string();
                        if let Some(surface) = this.session_terminal_surfaces.remove(&key) {
                            this.active_session_terminal_ids.remove(key.as_str());
                            surface.update(cx, |surface, cx| surface.set_active(false, cx));
                        }
                        this.upsert_session_snapshot(session);
                    }
                    Err(error) => {
                        this.agent_action_pending = false;
                        this.session_terminal_error =
                            Some(format!("{}: {}", error.code, error.message));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Keeps exactly the visible terminal-mode surfaces polling.
    pub(in crate::app) fn sync_session_terminal_surface_activity(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let desired = self.visible_terminal_session_ids();
        if desired == self.active_session_terminal_ids {
            return;
        }
        let stopped: Vec<String> = self
            .active_session_terminal_ids
            .difference(&desired)
            .cloned()
            .collect();
        let started: Vec<String> = desired
            .difference(&self.active_session_terminal_ids)
            .cloned()
            .collect();
        for key in &stopped {
            if let Some(surface) = self.session_terminal_surfaces.get(key) {
                surface.update(cx, |surface, cx| surface.set_active(false, cx));
            }
        }
        for key in &started {
            if let Some(surface) = self.session_terminal_surfaces.get(key) {
                surface.update(cx, |surface, cx| surface.set_active(true, cx));
            }
        }
        // Only the selected page takes the keyboard. A group's other terminal
        // panes stream frames but leave the keys where the reader put them.
        let selected = self
            .selected_session_id
            .as_ref()
            .map(|session_id| session_id.as_str().to_string());
        if selected
            .as_ref()
            .is_some_and(|session_id| started.iter().any(|key| key == session_id))
        {
            self.session_terminal_focus_request = selected;
        }
        self.active_session_terminal_ids = desired;
    }

    /// The terminal surfaces a painted page is showing right now.
    ///
    /// The single-session column shows one terminal; an open group shows the
    /// active tab of every pane it paints. A hidden tab and a pane the
    /// maximized layout is not drawing are not visible, so they stay out. The
    /// set follows the painted panes, not the presentation budget, so a pane
    /// that loses the keyboard keeps its grid polling.
    pub(in crate::app) fn visible_terminal_session_ids(&self) -> BTreeSet<String> {
        let mut visible = BTreeSet::new();
        for popout_id in self.session_popouts.popped_out_project_session_ids() {
            self.note_visible_terminal_session(&mut visible, &popout_id);
        }
        if self.ui_state.workbench.active_tab != "agent"
            || self.new_session_open
            || self.settings_open
        {
            return visible;
        }
        if let Some(layout) = self
            .active_pane_host()
            .and_then(|host| self.pane_layout(&host))
        {
            let painted = layout.painted_session_ids();
            for pane_id in layout.tree.pane_ids() {
                if layout
                    .maximized_pane_id
                    .as_deref()
                    .is_some_and(|maximized| maximized != pane_id)
                {
                    continue;
                }
                let Some(active) = layout
                    .tree
                    .find_pane(&pane_id)
                    .and_then(|pane| pane.active_session_id.as_deref())
                else {
                    continue;
                };
                if painted.iter().any(|id| id == active) {
                    self.note_visible_terminal_session(&mut visible, active);
                }
            }
        } else if let Some(session) = self.selected_session() {
            self.note_visible_terminal_session(&mut visible, session.id.as_str());
        }
        visible
    }

    /// Adds one session to the visible terminal set when it can actually paint.
    pub(in crate::app) fn note_visible_terminal_session(
        &self,
        visible: &mut BTreeSet<String>,
        session_id: &str,
    ) {
        if self
            .registered_session(session_id)
            .is_some_and(AgentSession::is_terminal)
            && self.session_terminal_surfaces.contains_key(session_id)
        {
            visible.insert(session_id.to_string());
        }
    }

    pub(in crate::app) fn render_runtime_failure(
        &mut self,
        code: String,
        message: String,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("foundation-runtime-error")
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(
                div()
                    .max_w(px(560.0))
                    .text_center()
                    .font_semibold()
                    .child(locale::text(
                        "Local runtime could not start",
                        "本地运行时无法启动",
                        "本機執行環境無法啟動",
                    )),
            )
            .child(
                div()
                    .max_w(px(560.0))
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::localize_error_message(&format!(
                        "{code}: {message}"
                    ))),
            )
            .child(
                div()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .px_2()
                    .py_1()
                    .text_xs()
                    .child(code),
            )
            .child(
                Button::new("retry-runtime")
                    .primary()
                    .label(strings.retry)
                    .on_click(cx.listener(|this, _, _, cx| this.begin_runtime_start(cx))),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_runtime_home_locked(
        &mut self,
        code: String,
        message: String,
        owner: LocalHomeLockOwner,
        action_pending: bool,
        action_error: Option<String>,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner_label = home_owner_kind_display_label(owner.owner_kind.map(|k| k.as_str()));
        let owner_summary = match (owner.version.as_deref(), owner.process_id) {
            (Some(version), Some(pid)) => format!("{owner_label} · v{version} · PID {pid}"),
            (Some(version), None) => format!("{owner_label} · v{version}"),
            (None, Some(pid)) => format!("{owner_label} · PID {pid}"),
            (None, None) => owner_label.to_string(),
        };
        let attach_owner_kind = owner.owner_kind;
        let attach_gateway = owner.local_gateway.clone();
        let has_active_work = owner.has_active_work();
        let can_attach = owner.can_attach;
        let can_yield = owner.can_yield;
        let controllable = owner.controllable;
        let active_agent_turns = owner.active_agent_turns;
        let active_terminals = owner.active_terminals;
        let connected_clients = owner.connected_clients;
        let status_note = self.runtime_note.clone();

        v_flex()
            .id("foundation-runtime-home-locked")
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(520.0))
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .p_5()
                    .gap_4()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_base()
                                    .text_color(cx.theme().foreground)
                                    .child(locale::text(
                                        "Vibex home is in use by another instance",
                                        "当前 Vibex 数据目录正由其他实例占用",
                                        "目前 Vibex 資料目錄正由其他實例佔用",
                                    )),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(owner_summary),
                            ),
                    )
                    .when(controllable, |this| {
                        this.child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    div()
                                        .rounded_sm()
                                        .bg(cx.theme().background)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .px_2()
                                        .py_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{}: {active_agent_turns}",
                                            locale::text(
                                                "Active Agent turns",
                                                "运行中 Agent 任务",
                                                "執行中 Agent 任務",
                                            )
                                        )),
                                )
                                .child(
                                    div()
                                        .rounded_sm()
                                        .bg(cx.theme().background)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .px_2()
                                        .py_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{}: {active_terminals}",
                                            locale::text("Terminals", "终端会话", "終端工作階段")
                                        )),
                                )
                                .child(
                                    div()
                                        .rounded_sm()
                                        .bg(cx.theme().background)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .px_2()
                                        .py_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{}: {connected_clients}",
                                            locale::text(
                                                "Connected clients",
                                                "已连接客户端",
                                                "已連線用戶端",
                                            )
                                        )),
                                ),
                        )
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(if has_active_work {
                                cx.theme().warning
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(if has_active_work {
                                locale::text(
                                    "The running host has active work. Attach as a local client to work seamlessly without interrupting it, or take over ownership locally (the host will yield and reattach as a client).",
                                    "当前宿主实例有正在进行的任务。建议直接附着使用，不会中断运行中的会话；也可以将控制权接管到本地桌面端。",
                                    "目前宿主實例有正在進行的任務。建議直接附著使用，不會中斷執行中的工作階段；也可以將控制權接管到本機桌面端。",
                                )
                                .to_string()
                            } else if can_attach || can_yield {
                                locale::text(
                                    "You can attach directly as a local client without restarting the host, or take over ownership in this desktop window.",
                                    "你可以直接以本地客户端身份附着使用，或将目录控制权优雅接管到当前桌面端。",
                                    "你可以直接以本機用戶端身分附著使用，或將目錄控制權優雅接管到目前桌面端。",
                                )
                                .to_string()
                            } else {
                                locale::localize_error_message(&format!("{code}: {message}"))
                            }),
                    )
                    .when(action_pending, |this| {
                        this.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(Spinner::new().xsmall())
                                .child(status_note.unwrap_or_else(|| {
                                    locale::text(
                                        "Switching home ownership…",
                                        "正在切换目录使用权…",
                                        "正在切換目錄使用權…",
                                    )
                                    .to_string()
                                })),
                        )
                    })
                    .when_some(action_error, |this, error| {
                        this.child(
                            div()
                                .rounded_sm()
                                .border_1()
                                .border_color(cx.theme().danger)
                                .px_3()
                                .py_2()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(locale::localize_error_message(&error)),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .when(can_attach, |this| {
                                let gateway = attach_gateway.clone();
                                this.child(
                                    Button::new("local-home-attach")
                                        .primary()
                                        .disabled(action_pending)
                                        .label(locale::text(
                                            "Attach without interrupting",
                                            "直接附着使用",
                                            "直接附著使用",
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.attach_to_local_home_owner(
                                                attach_owner_kind,
                                                gateway.clone(),
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .when(can_yield, |this| {
                                this.child(
                                    Button::new("local-home-takeover")
                                        .secondary()
                                        .disabled(action_pending)
                                        .label(locale::text(
                                            "Take over locally",
                                            "接管到本地桌面",
                                            "接管到本機桌面",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.take_over_local_home_from_ui(true, cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("local-home-retry")
                                    .ghost()
                                    .disabled(action_pending)
                                    .label(strings.retry)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.begin_runtime_start(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_runtime_yielded(
        &mut self,
        requester: String,
        awaiting_successor: bool,
        detail: String,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("foundation-runtime-yielded")
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(500.0))
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .p_5()
                    .gap_4()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .when(awaiting_successor, |this| {
                                        this.child(Spinner::new().xsmall())
                                    })
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_base()
                                            .text_color(cx.theme().foreground)
                                            .child(if awaiting_successor {
                                                locale::text(
                                                    "Local home ownership handed over",
                                                    "已让出本地目录控制权",
                                                    "已讓出本機目錄控制權",
                                                )
                                            } else {
                                                locale::text(
                                                    "Waiting for local Vibex host",
                                                    "本地目录控制权已让出",
                                                    "本機目錄控制權已讓出",
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{}: {requester}",
                                        locale::text("Requested by", "接管方", "接管方")
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail),
                    )
                    .when_some(error, |this, err| {
                        this.child(
                            div()
                                .rounded_sm()
                                .border_1()
                                .border_color(cx.theme().danger)
                                .px_3()
                                .py_2()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(locale::localize_error_message(&err)),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .when(!awaiting_successor, |this| {
                                this.child(
                                    Button::new("yielded-reattach")
                                        .primary()
                                        .label(locale::text(
                                            "Attach to host",
                                            "重新附着",
                                            "重新附著",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.attach_to_local_home_owner(None, None, cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("yielded-reclaim-local")
                                    .secondary()
                                    .label(if awaiting_successor {
                                        locale::text(
                                            "Cancel and reclaim locally",
                                            "取消并接回本地",
                                            "取消並接回本機",
                                        )
                                    } else {
                                        locale::text(
                                            "Reclaim local ownership",
                                            "接回本地控制权",
                                            "接回本機控制權",
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.home_yield_task = None;
                                        this.take_over_local_home_from_ui(true, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_sidebar_resize_handle(
        &mut self,
        visibility: WorkbenchVisibility,
        sidebar_width: f32,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((min_width, max_width)) = self.sidebar_resize_limits(visibility, cx) else {
            return Empty.into_any_element();
        };
        let resize_active = self.sidebar_resize_drag.is_some();
        let seam_key = resize_seam::seam_hover_key("sidebar");
        let increment_target = cx.weak_entity();
        let decrement_target = cx.weak_entity();
        let drag_target = cx.weak_entity();

        div()
            .id("sidebar-resize-handle")
            .role(Role::Splitter)
            .aria_label(strings.resize_sidebar)
            .aria_numeric_value(sidebar_width as f64)
            .aria_numeric_value_step(SIDEBAR_RESIZE_KEYBOARD_STEP as f64)
            .aria_min_numeric_value(min_width as f64)
            .aria_max_numeric_value(max_width as f64)
            .aria_orientation(Orientation::Vertical)
            .focusable()
            .tab_index(0)
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(SIDEBAR_RESIZE_HANDLE_WIDTH))
            .cursor_col_resize()
            .occlude()
            .on_hover(hover_listener(cx.entity_id(), seam_key.clone()))
            .focus_visible(|style| style.bg(cx.theme().border.opacity(0.16)))
            .on_key_down(cx.listener(Self::on_sidebar_resize_key_down))
            .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| {
                let _ = increment_target.update(cx, |this, cx| {
                    this.adjust_sidebar_width(SIDEBAR_RESIZE_KEYBOARD_STEP, cx)
                });
            })
            .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| {
                let _ = decrement_target.update(cx, |this, cx| {
                    this.adjust_sidebar_width(-SIDEBAR_RESIZE_KEYBOARD_STEP, cx)
                });
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .on_drag(SidebarResizeDrag, move |_, _, window, cx| {
                let start_window_x = f32::from(window.mouse_position().x);
                let _ = drag_target.update(cx, |this, cx| {
                    this.sidebar_resize_drag = Some(SidebarResizeDragState {
                        start_window_x,
                        start_width: sidebar_width,
                        min_width,
                        max_width,
                    });
                    cx.notify();
                });
                cx.new(|_| SidebarResizeDrag)
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_sidebar_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_sidebar_resize(cx)),
            )
            .child(
                resize_seam::seam_line(&seam_key, cx.theme().border, false, resize_active, false)
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .w(px(1.0)),
            )
            .into_any_element()
    }

    /// Wraps a right-side editor or integrated panel in a rounded inset
    /// color-block card framed by the workbench background. Its 1px border uses
    /// the same surface tone so panels read as borderless on matching content
    /// while preserving a crisp edge when an embedded surface (such as a
    /// terminal or browser) matches the outer page background.
    pub(in crate::app) fn inset_right_panel_frame(
        content: impl IntoElement,
        right_gap: f32,
        floating: bool,
        sheet_frame: Option<(Hsla, f32)>,
        cx: &App,
    ) -> Div {
        let is_dark = cx.theme().is_dark();
        let surface = theme::semantic_color("right-rail-surface", is_dark);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .pt(px(RIGHT_PANEL_INSET_TOP))
            .pb(px(RIGHT_PANEL_INSET_BOTTOM))
            .pl(px(RIGHT_PANEL_INSET_GAP))
            .pr(px(right_gap))
            .when_some(sheet_frame, |this, (_, bottom_pad)| {
                this.pt_0().pb(px(bottom_pad)).pl(px(FLOATING_SHEET_GAP))
            })
            .child(
                div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .rounded(px(RIGHT_PANEL_INSET_RADIUS))
                    .overflow_hidden()
                    .border_1()
                    .border_color(surface)
                    .bg(surface)
                    .when_some(sheet_frame, |this, (sheet_border, _)| {
                        this.rounded(px(FLOATING_SHEET_RADIUS))
                            .border_color(sheet_border)
                            .when(!floating, |card| card.bg(theme::sheet_surface(is_dark)))
                            .when(!is_dark && !floating, |card| card.shadow_xs())
                    })
                    .when(floating, |this| this.shadow_lg().occlude())
                    .child(content),
            )
    }

    pub(in crate::app) fn render_right_panel_resize_handle(
        &mut self,
        panel: RightPanelKind,
        visibility: WorkbenchVisibility,
        width: f32,
        bottom_pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((min_width, max_width)) = self.right_panel_resize_limits(panel, visibility, cx)
        else {
            return Empty.into_any_element();
        };
        let fullscreen_width = matches!(panel, RightPanelKind::Preview)
            .then(|| self.preview_panel_fullscreen_width(visibility));
        let floating_sheets = self.is_floating_sheets_style();
        let top_inset = if floating_sheets {
            0.0
        } else {
            RIGHT_PANEL_INSET_TOP
        };
        let bottom_inset = if floating_sheets {
            bottom_pad
        } else {
            RIGHT_PANEL_INSET_BOTTOM
        };
        let corner_radius = if floating_sheets {
            FLOATING_SHEET_RADIUS
        } else {
            RIGHT_PANEL_INSET_RADIUS
        };
        let left_gap = if floating_sheets {
            FLOATING_SHEET_GAP
        } else {
            RIGHT_PANEL_INSET_GAP
        };
        let (id, label) = match panel {
            RightPanelKind::Preview => ("preview-resize-handle", "Resize Preview"),
            RightPanelKind::RightRail => ("right-rail-resize-handle", "Resize right panel"),
        };
        let resize_active = self
            .right_panel_resize_drag
            .is_some_and(|drag| drag.panel == panel);
        let seam_key = resize_seam::seam_hover_key(match panel {
            RightPanelKind::Preview => "preview",
            RightPanelKind::RightRail => "right-rail",
        });
        let increment_target = cx.weak_entity();
        let decrement_target = cx.weak_entity();

        div()
            .id(id)
            .role(Role::Splitter)
            .aria_label(label)
            .aria_numeric_value(width as f64)
            .aria_numeric_value_step(RIGHT_PANEL_RESIZE_KEYBOARD_STEP as f64)
            .aria_min_numeric_value(min_width as f64)
            .aria_max_numeric_value(max_width as f64)
            .aria_orientation(Orientation::Vertical)
            .focusable()
            .tab_index(0)
            .absolute()
            .top(px(top_inset))
            .left_0()
            .bottom(px(bottom_inset))
            .w(px(RIGHT_PANEL_RESIZE_HANDLE_WIDTH))
            .rounded(px(4.0))
            .cursor_col_resize()
            .occlude()
            .on_hover(hover_listener(cx.entity_id(), seam_key.clone()))
            .focus_visible(|style| style.bg(cx.theme().border.opacity(0.16)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let delta = match event.keystroke.key.as_str() {
                    "left" => RIGHT_PANEL_RESIZE_KEYBOARD_STEP,
                    "right" => -RIGHT_PANEL_RESIZE_KEYBOARD_STEP,
                    _ => return,
                };
                this.adjust_right_panel_width(panel, delta, cx);
                cx.stop_propagation();
            }))
            .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| {
                let _ = increment_target.update(cx, |this, cx| {
                    this.adjust_right_panel_width(panel, RIGHT_PANEL_RESIZE_KEYBOARD_STEP, cx)
                });
            })
            .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| {
                let _ = decrement_target.update(cx, |this, cx| {
                    this.adjust_right_panel_width(panel, -RIGHT_PANEL_RESIZE_KEYBOARD_STEP, cx)
                });
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    let restore_width = match panel {
                        RightPanelKind::Preview => this.ui_state.workbench.preview_width,
                        RightPanelKind::RightRail => this.ui_state.workbench.right_rail_width,
                    };
                    this.right_panel_resize_drag = Some(RightPanelResizeDragState {
                        panel,
                        start_window_x: f32::from(event.position.x),
                        start_width: width,
                        restore_width,
                        min_width,
                        max_width,
                        fullscreen_width,
                        overdrag_width: None,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_drag(RightPanelResizeDrag, |_, _, _, cx| {
                cx.new(|_| RightPanelResizeDrag)
            })
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<RightPanelResizeDrag>, _, cx| {
                    cx.stop_propagation();
                    this.update_right_panel_resize(f32::from(event.event.position.x), cx);
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_right_panel_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_right_panel_resize(cx)),
            )
            .child(
                resize_seam::seam_line(&seam_key, cx.theme().border, false, resize_active, false)
                    .absolute()
                    .top(px(corner_radius))
                    .left(px(left_gap * 0.5))
                    .bottom(px(corner_radius))
                    .w(px(1.0)),
            )
            .into_any_element()
    }

    /// The sidebar's render boundary, created on first use.
    ///
    /// Created during a render rather than in `new` because the host has to
    /// observe `VibexWorkbench`, and the workbench entity is not registered yet
    /// while its own constructor runs.
    pub(in crate::app) fn ensure_title_bar_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<TitleBarView> {
        if let Some(view) = self.title_bar_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| TitleBarView::new(&workbench, cx));
        self.title_bar_view = Some(view.clone());
        view
    }

    pub(in crate::app) fn ensure_sidebar_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<SidebarView> {
        if let Some(view) = self.sidebar_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| SidebarView::new(&workbench, cx));
        self.sidebar_view = Some(view.clone());
        view
    }

    pub(in crate::app) fn ensure_sidebar_header_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<SidebarHeaderView> {
        if let Some(view) = self.sidebar_header_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| SidebarHeaderView::new(&workbench, cx));
        self.sidebar_header_view = Some(view.clone());
        view
    }

    pub(in crate::app) fn ensure_sidebar_list_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<SidebarListView> {
        if let Some(view) = self.sidebar_list_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| SidebarListView::new(&workbench, cx));
        self.sidebar_list_view = Some(view.clone());
        view
    }

    pub(in crate::app) fn ensure_sidebar_hover_backdrop_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<SidebarHoverBackdropView> {
        if let Some(view) = self.sidebar_hover_backdrop_view.as_ref() {
            return view.clone();
        }
        let view = cx.new(SidebarHoverBackdropView::new);
        self.sidebar_hover_backdrop_view = Some(view.clone());
        view
    }

    /// The cached view that renders the child Agent rail.
    ///
    /// Created on first use and kept, so the rail's element tree survives a
    /// frame that did not touch it — and so a pump inside the rail notifies this
    /// view rather than the workbench, which every pane observes.
    pub(in crate::app) fn ensure_child_agent_rail_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<ChildAgentRailView> {
        if let Some(view) = self.child_agent_rail_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| ChildAgentRailView::new(&workbench, cx));
        self.child_agent_rail_view = Some(view.clone());
        view
    }

    /// The focused timeline's render boundary, created on first use.
    pub(in crate::app) fn ensure_session_terminal_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<SessionTerminalView> {
        if let Some(view) = self.session_terminal_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| SessionTerminalView::new(&workbench, cx));
        self.session_terminal_view = Some(view.clone());
        view
    }

    /// The transcript surface's own render boundary, created on first use for
    /// the session it draws.
    ///
    /// Keyed by session — a surface renders the transcript of its own view — and
    /// `__none__` stands for a workbench with no session, which is the only key
    /// the composer's own map uses too.
    pub(in crate::app) fn ensure_timeline_surface_view(
        &mut self,
        session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Entity<TimelineSurfaceView> {
        let key = session_id.map_or_else(|| "__none__".to_string(), |id| id.as_str().to_string());
        if let Some(view) = self.timeline_surface_views.get(&key) {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| TimelineSurfaceView::new(&workbench, session_id.cloned(), cx));
        self.timeline_surface_views.insert(key, view.clone());
        view
    }

    pub(in crate::app) fn ensure_turn_preview_rail_view(
        &mut self,
        session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Entity<TurnPreviewRailView> {
        let key = session_id.map_or_else(|| "__none__".to_string(), |id| id.as_str().to_string());
        if let Some(view) = self.turn_preview_rail_views.get(&key) {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| TurnPreviewRailView::new(&workbench, session_id.cloned(), cx));
        self.turn_preview_rail_views.insert(key, view.clone());
        view
    }

    pub(in crate::app) fn ensure_timeline_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<TimelineView> {
        if let Some(view) = self.timeline_view.as_ref() {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| TimelineView::new(&workbench, cx));
        self.timeline_view = Some(view.clone());
        view
    }

    /// Syncs the floating companion lane mirror for [`ComposerView`] so the
    /// 30fps companion mounts as a sibling outside [`ComposerBodyView`].
    pub(in crate::app) fn sync_composer_shell_snapshot(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ComposerShellSnapshot {
        let passthrough_safe = !self.composer_terminal_mode && !self.composer_expanded;
        if !passthrough_safe {
            return ComposerShellSnapshot {
                passthrough_safe: false,
                floating_companion: None,
            };
        }
        let composer_input = self.ensure_composer_input(window, cx);
        let selected_runtime = self.view_runtime_selection();
        let session_state = self.live_agent_session_state();
        let session_running = agent_turn_is_active(self.live_turn_pending(), session_state);
        let content_max_width = session_content_max_width(self.ui_state.session.content_width);
        let content_insets = self.session_content_insets();
        let companion_focus = composer_input.read(cx).focus_handle(cx);
        let companion_reward = selected_runtime
            .as_ref()
            .and_then(|selection| crate::arena::reward_key(selection.agent_id.as_str()))
            .filter(|key| self.ui_state.arena.is_unlocked(key));
        let companion_best = companion_reward.and_then(|key| self.ui_state.arena.best_time(key));
        let reduced_motion = motion::reduced_motion(cx);
        let floating_companion = if enabled {
            let (companion, companion_lane_mirror) = self.companion_slot_for_current_view(cx);
            let active = session_running && !reduced_motion;
            if !companion_lane_mirror.matches_render_inputs(
                companion_reward,
                active,
                companion_best,
                Some(&companion_focus),
            ) {
                let _ = crate::arena::companion_lane(
                    &companion,
                    &companion_lane_mirror,
                    companion_reward,
                    companion_best,
                    session_running,
                    Some(companion_focus),
                    reduced_motion,
                    cx,
                );
            }
            companion_lane_mirror
                .visible_lane_height(reduced_motion)
                .map(|lane_height| ComposerFloatingCompanion {
                    companion,
                    lane_height,
                    inset: content_insets.horizontal,
                    content_max_width,
                })
        } else {
            None
        };
        ComposerShellSnapshot {
            passthrough_safe: true,
            floating_companion,
        }
    }

    pub(in crate::app) fn composer_view_key(session_id: Option<&VibexSessionId>) -> String {
        session_id.map_or_else(|| "__none__".to_string(), |id| id.as_str().to_string())
    }

    /// The composer's render boundary for `session_id`, created on first use.
    ///
    /// A pane that is not focused keeps its session's draft but cannot be typed
    /// into, so the enabled flag is refreshed on the cached entity.
    pub(in crate::app) fn ensure_composer_view(
        &mut self,
        session_id: Option<&VibexSessionId>,
        enabled: bool,
        pane_focused: bool,
        cx: &mut Context<Self>,
    ) -> Entity<ComposerView> {
        let key = Self::composer_view_key(session_id);
        if let Some(view) = self.composer_views.get(&key) {
            let view = view.clone();
            if view.read(cx).enabled != enabled || view.read(cx).pane_focused != pane_focused {
                view.update(cx, |this, cx| {
                    this.enabled = enabled;
                    this.pane_focused = pane_focused;
                    cx.notify();
                });
            }
            return view;
        }
        let workbench = cx.entity();
        let view = cx.new(|cx| {
            ComposerView::new(&workbench, session_id.cloned(), enabled, pane_focused, cx)
        });
        self.composer_views.insert(key, view.clone());
        view
    }

    /// Repaints one session's composer boundary alone.
    pub(in crate::app) fn notify_composer_view(
        &self,
        session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let key = Self::composer_view_key(session_id);
        if let Some(view) = self.composer_views.get(&key) {
            view.update(cx, |_, cx| cx.notify());
        } else if session_id.is_some()
            && let Some(view) = self.composer_views.get("__none__")
        {
            view.update(cx, |_, cx| cx.notify());
        }
    }

    /// Keys in `timeline_surface_views` (and `turn_preview_rail_views`) that are
    /// currently mounted on screen in either single-session or split-pane mode.
    pub(in crate::app) fn visible_timeline_surface_keys(&self) -> Vec<String> {
        let mut keys = if let Some(layout) = self
            .active_pane_host()
            .and_then(|host| self.pane_layout(&host))
        {
            let painted: Vec<String> = layout.painted_session_ids().into_iter().collect();
            if !painted.is_empty() {
                painted
            } else {
                vec![
                    self.selected_session_id
                        .as_ref()
                        .or(self.timeline.session_id.as_ref())
                        .map_or_else(|| "__none__".to_string(), |id| id.as_str().to_string()),
                ]
            }
        } else {
            vec![
                self.selected_session_id
                    .as_ref()
                    .or(self.timeline.session_id.as_ref())
                    .map_or_else(|| "__none__".to_string(), |id| id.as_str().to_string()),
            ]
        };
        for side_chat_id in self.pinned_side_chat_session_ids() {
            if !keys.contains(&side_chat_id) {
                keys.push(side_chat_id);
            }
        }
        for popout_id in self.session_popouts.popped_out_project_session_ids() {
            if !keys.contains(&popout_id) {
                keys.push(popout_id);
            }
        }
        keys
    }

    /// Repaints only the currently visible cached transcript surfaces, skipping
    /// `TimelineView`, `SessionGroupPaneView`, `ComposerView`, and offline LRU
    /// sessions. Falls back to [`Self::notify_timeline_surfaces`] when no
    /// mounted surface view exists yet (e.g. direct inline workbench tests).
    pub(in crate::app) fn notify_timeline_surface_views_only(&self, cx: &mut Context<Self>) {
        let mut notified_any = false;
        for key in self.visible_timeline_surface_keys() {
            if let Some(view) = self.timeline_surface_views.get(&key) {
                view.update(cx, |_, cx| cx.notify());
                notified_any = true;
            }
        }
        if !notified_any {
            self.notify_timeline_surfaces(cx);
        }
    }

    /// Notifies only the isolated `.cached()` [`ElapsedDurationView`] entities
    /// for active incomplete turns across visible timeline surfaces when every
    /// visible active label keeps its current character width.
    ///
    /// Returns `true` when all visible active turns were updated in place
    /// (allowing `TimelineSurfaceView::splice_cached` to skip rebuilding the
    /// list and turns), or `false` when any label crossed a width boundary
    /// (e.g. `9s` -> `10s`, `59s` -> `1m 0s`) or no isolated duration view is
    /// mounted yet so the caller falls back to a surface refresh.
    pub(in crate::app) fn notify_elapsed_duration_views_only(
        &self,
        cx: &mut Context<Self>,
    ) -> bool {
        let keys = self.visible_timeline_surface_keys();
        if keys.is_empty() {
            return false;
        }
        let mut to_notify: Vec<Entity<ElapsedDurationView>> = Vec::new();
        for key in &keys {
            if !self.timeline_surface_views.contains_key(key) {
                return false;
            }
            let view = if self
                .timeline
                .session_id
                .as_ref()
                .map(VibexSessionId::as_str)
                == Some(key.as_str())
            {
                &self.view
            } else if let Some(view) = self.session_views.get(key) {
                view
            } else {
                continue;
            };
            if !view.conversation_turns_summary.has_incomplete_turn {
                continue;
            }
            if view.timeline_elapsed_duration_views.is_empty() {
                return false;
            }
            for (turn_id, cached) in &view.timeline_elapsed_duration_views {
                let Some(turn) = view
                    .conversation_turns_cache
                    .iter()
                    .rev()
                    .find(|turn| &turn.id == turn_id)
                else {
                    continue;
                };
                if timeline_turn_finished(turn) {
                    continue;
                }
                let payload = cached.payload.borrow();
                let duration = format_compact_duration(payload.started_at_ms, None);
                let new_chars = payload.prefix.chars().count() + 1 + duration.chars().count();
                if new_chars != cached.sized_label_chars {
                    return false;
                }
                to_notify.push(cached.entity.clone());
            }
        }
        if to_notify.is_empty() {
            return false;
        }
        for entity in to_notify {
            entity.update(cx, |_, cx| cx.notify());
        }
        true
    }

    pub(in crate::app) fn render_live_elapsed_duration_label(
        &mut self,
        turn_id: &str,
        prefix: &'static str,
        started_at_ms: i64,
        sized_label: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sized_label_chars = sized_label.chars().count();
        let entity = if let Some(cached) = self.timeline_elapsed_duration_views.get_mut(turn_id) {
            {
                let mut payload = cached.payload.borrow_mut();
                payload.prefix = SharedString::new_static(prefix);
                payload.started_at_ms = started_at_ms;
            }
            cached.sized_label_chars = sized_label_chars;
            cached.entity.clone()
        } else {
            if self.timeline_elapsed_duration_views.len() >= 16 {
                let turns = self.conversation_turns_cache.clone();
                let active_ids: BTreeSet<&str> = turns
                    .iter()
                    .filter(|turn| !timeline_turn_finished(turn))
                    .map(|turn| turn.id.as_str())
                    .collect();
                self.timeline_elapsed_duration_views
                    .retain(|id, _| active_ids.contains(id.as_str()));
            }
            let payload = Rc::new(RefCell::new(ElapsedDurationPayload {
                prefix: SharedString::new_static(prefix),
                started_at_ms,
            }));
            let view_payload = payload.clone();
            let entity = cx.new(|_| ElapsedDurationView {
                payload: view_payload,
                #[cfg(test)]
                render_count: Cell::new(0),
            });
            self.timeline_elapsed_duration_views.insert(
                turn_id.to_string(),
                CachedElapsedDurationView {
                    entity: entity.clone(),
                    payload,
                    sized_label_chars,
                },
            );
            entity
        };

        div()
            .relative()
            .child(
                div()
                    .opacity(0.0)
                    .whitespace_nowrap()
                    .child(sized_label.to_string()),
            )
            .child(entity.cached(StyleRefinement::default().absolute().inset_0()))
            .into_any_element()
    }

    pub(in crate::app) fn timeline_ui_surface_row_is_retainable(
        &self,
        resolved_surfaces: &BTreeMap<vibex_core::UiSurfaceId, vibex_ui::ResolvedUiSurface>,
        row: &TimelineRow,
    ) -> bool {
        let Some(resolved) = self.ui_surface_in_resolved(resolved_surfaces, row) else {
            return false;
        };
        resolved.payload.mode == vibex_core::UiSurfaceMode::Spec
            && !resolved.is_waiting()
            && resolved.effective_status != vibex_core::UiSurfaceStatus::Streaming
    }

    pub(in crate::app) fn settled_timeline_turn_fingerprint(
        &mut self,
        turn: &TimelineConversationTurn,
        turn_index: usize,
        turn_count: usize,
        row_height: Pixels,
        resolved_ui_surfaces: Option<
            &BTreeMap<vibex_core::UiSurfaceId, vibex_ui::ResolvedUiSurface>,
        >,
        cx: &App,
    ) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let is_first = turn_index == 0;
        let is_last = turn_index + 1 == turn_count;
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        let layout_signature = self.timeline_turn_layout_signature(turn, process_expansion);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        turn.id.hash(&mut hasher);
        turn_index.hash(&mut hasher);
        is_first.hash(&mut hasher);
        is_last.hash(&mut hasher);
        f32::from(row_height).to_bits().hash(&mut hasher);
        layout_signature.hash(&mut hasher);
        turn.started_at_ms.hash(&mut hasher);
        turn.ended_at_ms.hash(&mut hasher);
        turn.runtime_attribution.hash(&mut hasher);
        if let Some(user_row) = turn.user_row.as_ref() {
            user_row.id.hash(&mut hasher);
            user_row.last_sequence.hash(&mut hasher);
            user_row.body.len().hash(&mut hasher);
            user_row.failed.hash(&mut hasher);
            self.user_message_thumbnail_cache
                .revision()
                .hash(&mut hasher);
            self.timeline_body
                .reveal
                .get(&user_row.id)
                .copied()
                .hash(&mut hasher);
        }
        turn.process_rows.len().hash(&mut hasher);
        if let Some(first_proc) = turn.process_rows.first() {
            first_proc.last_sequence.hash(&mut hasher);
        }
        if let Some(last_proc) = turn.process_rows.last() {
            last_proc.last_sequence.hash(&mut hasher);
        }
        // A subagent card opens and closes without any process row moving.
        self.hash_timeline_subagent_launches(turn, &mut hasher);
        self.hash_timeline_subagent_shape(turn, &mut hasher);
        if let Some(resolved_surfaces) = resolved_ui_surfaces {
            for row in turn
                .process_rows
                .iter()
                .filter(|row| row.kind == TimelineRowKind::UiSurface)
            {
                row.id.hash(&mut hasher);
                row.last_sequence.hash(&mut hasher);
                if let Some(resolved) = self.ui_surface_in_resolved(resolved_surfaces, row) {
                    let surface_id = resolved.payload.surface_id.as_str();
                    surface_id.hash(&mut hasher);
                    resolved.payload.revision.hash(&mut hasher);
                    resolved.latest_sequence.hash(&mut hasher);
                    std::mem::discriminant(&resolved.effective_status).hash(&mut hasher);
                    resolved.payload.pinned.hash(&mut hasher);
                    resolved.payload.title.hash(&mut hasher);
                    resolved.payload.subtitle.hash(&mut hasher);
                    resolved.payload.origin_label.hash(&mut hasher);
                    resolved.payload.fallback_markdown.len().hash(&mut hasher);
                    if let Some(action) = resolved.action.as_ref() {
                        action.action_id.hash(&mut hasher);
                        action.label.hash(&mut hasher);
                        action.values.len().hash(&mut hasher);
                    }
                    if let Some(form) = self.ui_surface_forms.get(surface_id) {
                        form.expanded_after_settled.hash(&mut hasher);
                        form.show_raw_json.hash(&mut hasher);
                        form.submit_error.hash(&mut hasher);
                        form.submitting.hash(&mut hasher);
                        form.active_tabs.len().hash(&mut hasher);
                        for (node_id, tab_id) in &form.active_tabs {
                            node_id.hash(&mut hasher);
                            tab_id.hash(&mut hasher);
                        }
                        form.selected_table_rows.len().hash(&mut hasher);
                        for (node_id, row_index) in &form.selected_table_rows {
                            node_id.hash(&mut hasher);
                            row_index.hash(&mut hasher);
                        }
                    }
                }
            }
        }
        if let Some(conclusion) = turn.conclusion_row.as_ref() {
            conclusion.id.hash(&mut hasher);
            conclusion.last_sequence.hash(&mut hasher);
            conclusion.body.len().hash(&mut hasher);
            conclusion.failed.hash(&mut hasher);
            self.timeline_body
                .reveal
                .get(&conclusion.id)
                .copied()
                .hash(&mut hasher);
        }
        self.timeline_layout_width.is_some().hash(&mut hasher);
        self.estimated_timeline_content_width()
            .round()
            .to_bits()
            .hash(&mut hasher);
        let content_insets = self.session_content_insets();
        content_insets
            .horizontal
            .round()
            .to_bits()
            .hash(&mut hasher);
        content_insets.rail_pinned.hash(&mut hasher);
        std::mem::discriminant(&self.ui_state.session.content_width).hash(&mut hasher);
        std::mem::discriminant(&self.ui_state.appearance.locale).hash(&mut hasher);
        self.ui_state.appearance.reduced_motion.hash(&mut hasher);
        self.ui_state.session.turn_preview_rail.hash(&mut hasher);
        self.agent_action_pending.hash(&mut hasher);
        self.fork_session_pending.hash(&mut hasher);
        self.timeline.needs_authoritative_refetch.hash(&mut hasher);
        self.timeline_starts_mid_turn.hash(&mut hasher);
        self.timeline.leading_turn_start.is_some().hash(&mut hasher);
        let theme = cx.theme();
        theme.is_dark().hash(&mut hasher);
        f32::from(theme.font_size).to_bits().hash(&mut hasher);
        f32::from(theme.mono_font_size).to_bits().hash(&mut hasher);
        theme.background.h.to_bits().hash(&mut hasher);
        theme.background.s.to_bits().hash(&mut hasher);
        theme.background.l.to_bits().hash(&mut hasher);
        theme.foreground.l.to_bits().hash(&mut hasher);
        theme.primary.h.to_bits().hash(&mut hasher);
        self.workspace_file_index_fingerprint().hash(&mut hasher);
        if is_last && let Some(status) = self.code_git_status_snapshot.borrow().as_ref() {
            (std::sync::Arc::as_ptr(status) as usize).hash(&mut hasher);
            status.workspace_id.as_str().hash(&mut hasher);
            status.changes.len().hash(&mut hasher);
        }
        hasher.finish()
    }

    pub(in crate::app) fn try_render_settled_timeline_turn_cached(
        &mut self,
        turn: &Rc<TimelineConversationTurn>,
        turn_index: usize,
        turn_count: usize,
        row_height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.rendering_child_agent_timeline()
            || !timeline_turn_finished(turn)
            || self.timeline_disclosure_settle_frames > 0
            || self.timeline_disclosure_animating
            || self.conversation_find_open
            || self.pending_permission_reveal_item_id.is_some()
            || self.pending_session_search_reveal_item_id.is_some()
            || self
                .timeline_streaming_shrink_candidates
                .contains_key(&turn.id)
            || turn
                .conclusion_row
                .as_ref()
                .is_some_and(|row| row.streaming)
            || turn.process_rows.iter().any(|row| row.streaming)
        {
            return None;
        }
        let has_ui_surface = turn
            .process_rows
            .iter()
            .any(|row| row.kind == TimelineRowKind::UiSurface);
        let resolved_ui_surfaces = has_ui_surface.then(|| self.resolved_ui_surfaces_cached());
        if let Some(resolved_surfaces) = resolved_ui_surfaces.as_deref()
            && turn.process_rows.iter().any(|row| {
                row.kind == TimelineRowKind::UiSurface
                    && !self.timeline_ui_surface_row_is_retainable(resolved_surfaces, row)
            })
        {
            return None;
        }
        // Keep expanded windowed process runs/groups uncached so viewport-windowed
        // rows always track clip masks directly.
        let process_expanded = timeline_turn_process_expanded(
            turn,
            self.timeline_process_expansion.get(&turn.id).copied(),
        );
        if process_expanded && self.timeline_turn_uses_windowed_process_rows(turn) {
            return None;
        }
        // Keep turns with visible viewport-windowed long bodies uncached so
        // scrolling through a multi-chunk turn mounts newly visible chunks on
        // demand. Collapsed process rows are not mounted and must not poison
        // settled-turn retention.
        if turn.conclusion_row.as_ref().is_some_and(|row| {
            self.timeline_body.windows.contains_key(&row.id)
                || self.timeline_body_windowed(&row.body)
        }) || (process_expanded
            && turn.process_rows.iter().any(|row| {
                self.timeline_body.windows.contains_key(&row.id)
                    || self.timeline_body_windowed(&row.body)
            }))
        {
            return None;
        }
        // Inline user-message editing mounts live text inputs inside the turn.
        if let Some(edit) = self.inline_user_message_edit.as_ref()
            && turn
                .user_row
                .as_ref()
                .is_some_and(|row| row.id == edit.row_id)
        {
            return None;
        }
        // Only lock a settled turn into a fixed-height `.cached()` view once
        // its natural height has already been measured inline for its current
        // geometry (not merely seeded from an earlier running/wider/narrower
        // layout) and converged in `timeline_row_sizes`.
        let height_settled = self
            .timeline_measured_turn_heights
            .get(&turn.id)
            .is_some_and(|&prev| (prev - f32::from(row_height)).abs() < 1.0);
        if !height_settled {
            return None;
        }
        if self.timeline_turn_has_pending_markdown_parse(&turn.id) {
            self.timeline_turn_views.remove(&turn.id);
            return None;
        }
        let geometry_fingerprint =
            self.settled_timeline_turn_geometry_fingerprint(turn, turn_index, turn_count, cx);
        if self
            .timeline_settled_turn_measured_fingerprints
            .get(&turn.id)
            != Some(&geometry_fingerprint)
        {
            self.timeline_turn_views.remove(&turn.id);
            return None;
        }
        let has_pending = self
            .timeline
            .session_id
            .as_ref()
            .and_then(|sid| self.pending_timeline_turn_measurements.get(sid.as_str()))
            .is_some_and(|pending| pending.contains_key(&turn_index));
        if has_pending {
            return None;
        }

        let fingerprint = self.settled_timeline_turn_fingerprint(
            turn,
            turn_index,
            turn_count,
            row_height,
            resolved_ui_surfaces.as_deref(),
            cx,
        );
        let next_params = TimelineTurnRenderParams {
            turn: turn.clone(),
            turn_index,
            is_first: turn_index == 0,
            is_last: turn_index + 1 == turn_count,
            expected_row_height: f32::from(row_height),
            geometry_fingerprint,
        };
        let entity = if let Some(cached) = self.timeline_turn_views.get_mut(&turn.id)
            && cached.fingerprint == fingerprint
        {
            *cached.params.borrow_mut() = next_params;
            cached.entity.clone()
        } else {
            if self.timeline_turn_views.len() > self.conversation_turns_cache.len() + 16 {
                let turns = self.conversation_turns_cache.clone();
                let live_ids: BTreeSet<&str> = turns.iter().map(|turn| turn.id.as_str()).collect();
                self.timeline_turn_views
                    .retain(|id, _| live_ids.contains(id.as_str()));
            }
            let params = Rc::new(RefCell::new(next_params));
            let view_params = params.clone();
            let workbench = cx.weak_entity();
            let session_id = self.timeline.session_id.clone();
            // Replacing the entity when the fingerprint changes guarantees a
            // same-frame rebuild with zero 1-frame stale paint and without
            // calling `cx.notify()` mid-prepaint.
            let entity = cx.new(|_| TimelineTurnView {
                workbench,
                session_id,
                params: view_params,
                #[cfg(test)]
                render_count: Cell::new(0),
            });
            self.timeline_turn_views.insert(
                turn.id.clone(),
                CachedTimelineTurnView {
                    entity: entity.clone(),
                    params,
                    fingerprint,
                },
            );
            entity
        };

        Some(
            entity
                .cached(StyleRefinement::default().w_full().h(row_height))
                .into_any_element(),
        )
    }

    pub(in crate::app) fn timeline_turn_has_pending_markdown_parse(&self, turn_id: &str) -> bool {
        self.markdown_text_states
            .values()
            .any(|entry| entry.parse_pending && entry.owner_turn_id.as_deref() == Some(turn_id))
    }

    pub(in crate::app) fn finalize_inline_timeline_turn_measurement_candidate(
        &mut self,
        turn: &TimelineConversationTurn,
        turn_index: usize,
        turn_count: usize,
        cx: &App,
    ) -> Option<u64> {
        let painted_surfaces = std::mem::take(&mut self.timeline_painted_markdown_surfaces);
        let mut any_markdown_parsing = false;
        for surface_id in painted_surfaces {
            if let Some(entry) = self.markdown_text_states.get_mut(&surface_id) {
                entry.owner_turn_id = Some(turn.id.clone());
                if entry.parse_pending || entry.state.read(cx).is_parsing() {
                    entry.parse_pending = true;
                    any_markdown_parsing = true;
                }
            }
        }
        if any_markdown_parsing
            || self.rendering_child_agent_timeline()
            || !timeline_turn_finished(turn)
            || self.timeline_disclosure_settle_frames > 0
            || self.timeline_disclosure_animating
            || self.conversation_find_open
            || self.pending_permission_reveal_item_id.is_some()
            || self.pending_session_search_reveal_item_id.is_some()
            || self
                .timeline_streaming_shrink_candidates
                .contains_key(&turn.id)
            || turn
                .conclusion_row
                .as_ref()
                .is_some_and(|row| row.streaming)
            || turn.process_rows.iter().any(|row| row.streaming)
        {
            return None;
        }
        let process_expanded = timeline_turn_process_expanded(
            turn,
            self.timeline_process_expansion.get(&turn.id).copied(),
        );
        if process_expanded && self.timeline_turn_uses_windowed_process_rows(turn) {
            return None;
        }
        if let Some(edit) = self.inline_user_message_edit.as_ref()
            && turn
                .user_row
                .as_ref()
                .is_some_and(|row| row.id == edit.row_id)
        {
            return None;
        }
        Some(self.settled_timeline_turn_geometry_fingerprint(turn, turn_index, turn_count, cx))
    }

    pub(in crate::app) fn settled_timeline_turn_geometry_fingerprint(
        &mut self,
        turn: &TimelineConversationTurn,
        turn_index: usize,
        turn_count: usize,
        cx: &App,
    ) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let is_first = turn_index == 0;
        let is_last = turn_index + 1 == turn_count;
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        let process_expanded = timeline_turn_process_expanded(turn, process_expansion);
        let layout_signature = self.timeline_turn_layout_signature(turn, process_expansion);
        let session_id = self
            .timeline
            .session_id
            .as_ref()
            .map(VibexSessionId::as_str);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        turn.id.hash(&mut hasher);
        is_first.hash(&mut hasher);
        is_last.hash(&mut hasher);
        layout_signature.hash(&mut hasher);
        turn.runtime_attribution.hash(&mut hasher);
        if let Some(user_row) = turn.user_row.as_ref() {
            user_row.id.hash(&mut hasher);
            user_row.last_sequence.hash(&mut hasher);
            user_row.body.len().hash(&mut hasher);
            user_row.failed.hash(&mut hasher);
            self.is_user_message_expanded(&user_row.id)
                .hash(&mut hasher);
            self.timeline_body
                .reveal
                .get(&user_row.id)
                .copied()
                .hash(&mut hasher);
            if let Some(sid) = session_id
                && let Some(entry) = self
                    .translation_state
                    .turn_row_translation(sid, &user_row.id)
            {
                std::mem::discriminant(&entry.state).hash(&mut hasher);
                if let crate::translation::TurnRowTranslationState::Ready(md) = &entry.state {
                    md.len().hash(&mut hasher);
                }
            }
        }
        turn.process_rows.len().hash(&mut hasher);
        // A subagent card opens and closes without any process row moving.
        self.hash_timeline_subagent_launches(turn, &mut hasher);
        self.hash_timeline_subagent_shape(turn, &mut hasher);
        if process_expanded {
            for row in &turn.process_rows {
                row.id.hash(&mut hasher);
                row.last_sequence.hash(&mut hasher);
                row.body.len().hash(&mut hasher);
                row.failed.hash(&mut hasher);
            }
        } else {
            if let Some(first_proc) = turn.process_rows.first() {
                first_proc.last_sequence.hash(&mut hasher);
            }
            if let Some(last_proc) = turn.process_rows.last() {
                last_proc.last_sequence.hash(&mut hasher);
            }
            for row in turn
                .process_rows
                .iter()
                .filter(|row| row.kind == TimelineRowKind::UiSurface)
            {
                row.id.hash(&mut hasher);
                row.last_sequence.hash(&mut hasher);
                if let Some(resolved) = self.ui_surface_for_row(row) {
                    resolved.payload.surface_id.as_str().hash(&mut hasher);
                    resolved.payload.revision.hash(&mut hasher);
                    resolved.latest_sequence.hash(&mut hasher);
                    std::mem::discriminant(&resolved.effective_status).hash(&mut hasher);
                    resolved.payload.fallback_markdown.len().hash(&mut hasher);
                }
            }
        }
        if let Some(conclusion) = turn.conclusion_row.as_ref() {
            conclusion.id.hash(&mut hasher);
            conclusion.last_sequence.hash(&mut hasher);
            conclusion.body.len().hash(&mut hasher);
            conclusion.failed.hash(&mut hasher);
            self.timeline_body
                .reveal
                .get(&conclusion.id)
                .copied()
                .hash(&mut hasher);
            if let Some(sid) = session_id
                && let Some(entry) = self
                    .translation_state
                    .turn_row_translation(sid, &conclusion.id)
            {
                std::mem::discriminant(&entry.state).hash(&mut hasher);
                if let crate::translation::TurnRowTranslationState::Ready(md) = &entry.state {
                    md.len().hash(&mut hasher);
                }
            }
            if let Some(md_state) = self
                .markdown_text_states
                .get(&format!("markdown:{}", conclusion.id))
            {
                md_state.parse_generation.hash(&mut hasher);
            }
        }
        if let Some((sequence, summary)) = self.timeline_turn_file_changes.get(&turn.id) {
            sequence.hash(&mut hasher);
            summary.files.len().hash(&mut hasher);
        }
        self.estimated_timeline_content_width()
            .round()
            .to_bits()
            .hash(&mut hasher);
        std::mem::discriminant(&self.ui_state.session.content_width).hash(&mut hasher);
        std::mem::discriminant(&self.ui_state.appearance.locale).hash(&mut hasher);
        self.ui_state.session.turn_preview_rail.hash(&mut hasher);
        self.timeline_starts_mid_turn.hash(&mut hasher);
        self.timeline.leading_turn_start.is_some().hash(&mut hasher);
        let theme = cx.theme();
        f32::from(theme.font_size).to_bits().hash(&mut hasher);
        f32::from(theme.mono_font_size).to_bits().hash(&mut hasher);
        self.workspace_file_index_fingerprint().hash(&mut hasher);
        if is_last && let Some(status) = self.code_git_status_snapshot.borrow().as_ref() {
            status.workspace_id.as_str().hash(&mut hasher);
            status.changes.len().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Repaints only the turn preview rail view belonging to `session_id`
    /// (falling back to all mounted rail views if no session id is known, or
    /// the workbench when no rail view exists yet).
    pub(in crate::app) fn notify_turn_preview_rail_view_for(
        &self,
        session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(session_id) = session_id
            && let Some(view) = self.turn_preview_rail_views.get(session_id.as_str())
        {
            view.update(cx, |_, cx| cx.notify());
            return;
        }
        self.notify_turn_preview_rail_views(cx);
    }

    /// Repaints only the mounted turn preview rail views (falling back to the
    /// workbench when no rail view exists yet, e.g. direct inline unit probes).
    pub(in crate::app) fn notify_turn_preview_rail_views(&self, cx: &mut Context<Self>) {
        let mut notified_any = false;
        for key in self.visible_timeline_surface_keys() {
            if let Some(view) = self.turn_preview_rail_views.get(&key) {
                view.update(cx, |_, cx| cx.notify());
                notified_any = true;
            }
        }
        if !notified_any {
            cx.notify();
        }
    }

    /// Repaints the surfaces that draw a session's timeline when nothing else
    /// in the workbench changed.
    ///
    /// A live batch that only touched a session's transcript would otherwise
    /// notify the workbench, which every shell view observes: the sidebar, the
    /// child Agent rail and the terminal would rebuild with it. Notifying only
    /// the mounted timeline boundaries keeps sibling views and offline LRU
    /// sessions retained.
    pub(in crate::app) fn notify_timeline_surfaces(&self, cx: &mut Context<Self>) {
        let mut notified_any = false;
        if let Some(host) = self.active_pane_host() {
            for ((view_host, _), view) in &self.session_group_pane_views {
                if view_host == &host {
                    view.update(cx, |_, cx| cx.notify());
                    notified_any = true;
                }
            }
        } else if let Some(view) = self.timeline_view.as_ref() {
            view.update(cx, |view, cx| {
                // `WindowInvalidator::invalidate_view` suppresses `Effect::Notify`
                // while `draw_phase != DrawPhase::None`, so `observe_self` does
                // not run when `notify_timeline_surfaces` is called from
                // prepaint (e.g. `defer_timeline_turn_height` or
                // `timeline_disclosure_progress`). Flip `sync_needed` directly
                // so the next frame leaves passthrough and runs
                // `render_agent_workbench_for`.
                view.sync_needed = true;
                cx.notify();
            });
            notified_any = true;
        }
        // A pane view only mounts its session's surface; it does not notify it.
        // The surface is the view that owns the list, so the repaint has to
        // reach it by name — restricted to currently visible sessions so
        // offline LRU views do not inflate per-frame invalidations.
        for key in self.visible_timeline_surface_keys() {
            if let Some(view) = self.timeline_surface_views.get(&key) {
                view.update(cx, |_, cx| cx.notify());
                notified_any = true;
            }
            if let Some(view) = self.turn_preview_rail_views.get(&key) {
                view.update(cx, |_, cx| cx.notify());
                notified_any = true;
            }
            if let Some(view) = self.side_chat_pane_views.get(&key) {
                view.update(cx, |_, cx| cx.notify());
                notified_any = true;
            }
        }
        if self.session_popouts.has_any() {
            self.session_popouts.notify_all_host_views(cx);
            notified_any = true;
        }
        // Direct workbench probes in tests can render the timeline inline
        // without mounting a `TimelineView` or pane view; fall back to the
        // workbench only when no isolated timeline boundary exists yet.
        if !notified_any {
            cx.notify();
        }
    }

    /// Repaints the timeline surfaces and visible composers when only the
    /// conversation pane's content width or insets changed, leaving the
    /// sidebar, title bar, code workbench, and child agent rail retained.
    pub(in crate::app) fn notify_timeline_and_composer_surfaces(&self, cx: &mut Context<Self>) {
        self.notify_timeline_surfaces(cx);
        for key in self.visible_timeline_surface_keys() {
            if let Some(view) = self.composer_views.get(&key) {
                view.update(cx, |_, cx| cx.notify());
            }
        }
    }

    /// Repaints the sidebar surface alone.
    pub(in crate::app) fn notify_sidebar_surface(&self, cx: &mut Context<Self>) {
        if let Some(view) = self.sidebar_view.as_ref() {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = self.sidebar_header_view.as_ref() {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = self.sidebar_list_view.as_ref() {
            view.update(cx, |_, cx| cx.notify());
        }
    }

    /// Repaints the child Agent rail alone.
    pub(in crate::app) fn notify_child_agent_rail(&self, cx: &mut Context<Self>) {
        if let Some(view) = self.child_agent_rail_view.as_ref() {
            view.update(cx, |_, cx| cx.notify());
        }
    }

    /// Applies a batch's repaint answer to the narrowest surfaces it names.
    ///
    /// A shell answer notifies the workbench; everything else notifies the
    /// timeline, sidebar and child-rail boundaries directly, so the views
    /// neither named nor inside them stay retained.
    pub(in crate::app) fn apply_runtime_ui_repaint(
        &self,
        repaint: RuntimeUiRepaint,
        cx: &mut Context<Self>,
    ) {
        if !repaint.dirty {
            return;
        }
        if repaint.shell
            || (self.is_bot_stage_open() && (repaint.timeline || repaint.timeline_surface_only))
        {
            cx.notify();
            return;
        }
        if repaint.timeline {
            self.notify_timeline_surfaces(cx);
        } else if repaint.timeline_surface_only {
            self.notify_timeline_surface_views_only(cx);
        }
        if self.session_popouts.has_bot_popouts()
            && (repaint.timeline || repaint.timeline_surface_only)
        {
            self.session_popouts.notify_bot_host_views(cx);
        }
        if repaint.sidebar {
            self.notify_sidebar_surface(cx);
        }
        if repaint.child_rail {
            self.notify_child_agent_rail(cx);
        }
    }

    pub(in crate::app) fn floating_sidebar_presentation(
        &self,
        visibility: WorkbenchVisibility,
    ) -> Option<SidebarFloatingPresentation> {
        let inline_visible = visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible;
        let drawer_visible = !visibility.sidebar_docked && self.sidebar_overlay_open;
        let hover_preview_visible =
            self.sidebar_hover_preview_open && !inline_visible && !drawer_visible;
        if drawer_visible {
            Some(SidebarFloatingPresentation::Drawer)
        } else if hover_preview_visible {
            Some(SidebarFloatingPresentation::HoverPreview)
        } else {
            None
        }
    }

    pub(in crate::app) fn render_inline_sidebar(
        &mut self,
        visibility: WorkbenchVisibility,
        visible: bool,
        sidebar_width: f32,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // `SidebarView` (and in Bot mode, its embedded NSH `AppView` surface)
        // is a single-instance cached view whose accessibility node IDs are
        // bound to that view/surface. If the floating sidebar takes over while
        // the inline slot is closing, snap the inline slot closed immediately
        // so both hosts never mount the same view in one frame.
        let floating_active = self.floating_sidebar_presentation(visibility).is_some();
        let animate = !self.ui_state.appearance.reduced_motion
            && self.sidebar_resize_drag.is_none()
            && (visible || !floating_active);
        let animation_state =
            window.use_keyed_state("agent-inline-sidebar-animation", cx, |_, _| {
                SidebarAnimationState::new(sidebar_width, 0.0, visible)
            });
        let needs_update = {
            let state = animation_state.read(cx);
            state.needs_update(sidebar_width, 0.0, visible, animate)
                || (!animate && state.is_travelling())
        };
        let hide_request = if needs_update {
            animation_state.update(cx, |state, _| {
                state.update_target(sidebar_width, 0.0, visible, animate)
            })
        } else {
            None
        };
        if let Some(hide_request) = hide_request {
            cx.spawn({
                let animation_state = animation_state.clone();
                async move |_, cx| {
                    cx.background_executor()
                        .timer(SIDEBAR_INLINE_TRANSITION_DURATION)
                        .await;
                    animation_state.update(cx, |state, cx| {
                        if state.finish_hide(hide_request) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        let settle_request = {
            let state = animation_state.read(cx);
            if !state.settle_scheduled && !state.hide_scheduled && state.is_travelling() {
                animation_state.update(cx, |state, _| state.schedule_settle())
            } else {
                None
            }
        };
        if let Some(settle_request) = settle_request {
            cx.spawn({
                let animation_state = animation_state.clone();
                async move |_, cx| {
                    cx.background_executor()
                        .timer(SIDEBAR_INLINE_TRANSITION_DURATION)
                        .await;
                    animation_state.update(cx, |state, cx| {
                        if state.finish_settle(settle_request) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        let animation_state = *animation_state.read(cx);
        self.last_inline_sidebar_animation = animation_state;
        let panel = if animation_state.render_child && !floating_active {
            let is_dark = cx.theme().is_dark();
            let floating_sheets = self.is_floating_sheets_style();
            let activity_rail_docked = self.left_activity_rail_docked(visibility);
            let effective_wp = self.effective_wallpaper(is_dark);
            let has_wallpaper = effective_wp.is_some();
            let sidebar_bg =
                theme::inline_sidebar_surface(&self.ui_state.appearance, has_wallpaper, is_dark);
            let window_radii = gpui_component::window_corner_radii(window, cx);
            let main_blur_percent = effective_wp
                .as_ref()
                .map(|(_, state)| state.blur_percent)
                .unwrap_or(self.ui_state.appearance.background_image.blur_percent)
                .min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
            let sidebar_blur_percent = effective_wp
                .as_ref()
                .map(|(_, state)| {
                    appearance_background::effective_sidebar_blur_percent(
                        state,
                        self.ui_state.appearance.sidebar_frosted_glass,
                    )
                })
                .unwrap_or(0);
            let sidebar_wallpaper_layer = (!floating_sheets)
                .then(|| {
                    effective_wp.as_ref().and_then(|(wp_path, wp_state)| {
                        if !has_wallpaper || sidebar_blur_percent <= main_blur_percent {
                            return None;
                        }
                        let render_path = if wp_state.file.is_some() {
                            self.resolve_blurred_wallpaper_path(sidebar_blur_percent, is_dark, cx)?
                        } else {
                            wp_path.clone()
                        };
                        Some(appearance_background::sidebar_frosted_wallpaper_layer(
                            wp_state,
                            &render_path,
                            window.viewport_size(),
                            is_dark,
                        ))
                    })
                })
                .flatten();
            let mut panel = div()
                .relative()
                .overflow_hidden()
                .flex()
                .flex_col()
                .w(px(sidebar_width))
                .h_full()
                .flex_none()
                .when(!activity_rail_docked, |this| {
                    this.rounded_tl(window_radii.top_left)
                        .rounded_bl(window_radii.bottom_left)
                })
                .when(!floating_sheets, |this| {
                    this.border_r_1()
                        .border_color(cx.theme().border)
                        .when(sidebar_wallpaper_layer.is_none(), |inner| {
                            inner.bg(sidebar_bg)
                        })
                        .when_some(sidebar_wallpaper_layer, |inner, layer| {
                            inner
                                .child(layer)
                                .child(div().absolute().inset_0().bg(sidebar_bg))
                        })
                })
                // The rail owns the left end of the floating chrome: its tone
                // and seam run the full height, and its content starts under
                // the bar.
                .pt(px(TITLE_BAR_HEIGHT))
                .child(
                    div().relative().flex_1().min_h_0().child(
                        self.ensure_sidebar_view(cx)
                            .cached(StyleRefinement::default().size_full()),
                    ),
                )
                .children(crate::plugin_theme_visuals::render_sidebar_footer_decorations(is_dark))
                .when_some(
                    crate::whats_new_dialog::render_whats_new_floating_sidebar_card(self, cx),
                    |this, card| this.child(card),
                );
            if visible {
                panel = panel.child(self.render_sidebar_resize_handle(
                    visibility,
                    sidebar_width,
                    strings,
                    cx,
                ));
            }
            Some(panel)
        } else {
            None
        };
        let travelling = animate && animation_state.is_travelling();
        // Collapse/expand is a pure width clip driven by an isolated spacer
        // view so 120Hz transition frames never notify `VibexWorkbench` or its
        // observers. The inner panel stays left-anchored at `sidebar_width`.
        div()
            .id("agent-inline-sidebar-frame")
            .relative()
            .flex()
            .h_full()
            .flex_none()
            .overflow_hidden()
            .when(!travelling, |this| {
                this.opacity(animation_state.target_opacity)
            })
            .child(render_docked_panel_width_spacer(
                "sidebar-inline-animation",
                animation_state,
                animate,
                window,
                cx,
            ))
            .when_some(panel, |this, panel| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(px(sidebar_width))
                        .child(panel),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_floating_sidebar(
        &mut self,
        visibility: WorkbenchVisibility,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let inline_visible = visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible;
        let width = sidebar_floating_width(visibility.layout.viewport_width);
        let presentation = self.floating_sidebar_presentation(visibility);
        // Mirror inline single-host exclusivity: when the docked sidebar opens,
        // snap the floating slot closed immediately instead of double-mounting
        // `SidebarView` during a floating exit animation.
        let animate =
            !self.ui_state.appearance.reduced_motion && (presentation.is_some() || !inline_visible);
        let animation_state =
            window.use_keyed_state("agent-floating-sidebar-animation", cx, |_, _| {
                SidebarFloatingAnimationState::new(width, presentation)
            });
        let needs_update = {
            let state = animation_state.read(cx);
            state.needs_update(width, presentation, animate)
                || (!animate && state.animation.is_travelling())
        };
        let hide_request = if needs_update {
            animation_state.update(cx, |state, _| {
                state.update_target(width, presentation, animate)
            })
        } else {
            None
        };
        if let Some(hide_request) = hide_request {
            cx.spawn({
                let animation_state = animation_state.clone();
                async move |_, cx| {
                    cx.background_executor()
                        .timer(SIDEBAR_FLOATING_TRANSITION_DURATION)
                        .await;
                    animation_state.update(cx, |state, cx| {
                        if state.finish_hide(hide_request) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        let animation_state = *animation_state.read(cx);
        if !animation_state.animation.render_child || inline_visible {
            return None;
        }

        let is_hover_preview =
            animation_state.presentation == SidebarFloatingPresentation::HoverPreview;
        let floating_sheets = self.is_floating_sheets_style();
        let activity_rail_docked = self.left_activity_rail_docked(visibility);
        let clip_behind_rail = is_hover_preview && activity_rail_docked;
        let peek_left = if !is_hover_preview {
            0.0
        } else if activity_rail_docked {
            4.0
        } else if floating_sheets {
            FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        let peek_bottom = if is_hover_preview && (floating_sheets || activity_rail_docked) {
            FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        let is_dark = cx.theme().is_dark();
        let peek_bg = if self.ui_state.appearance.sidebar_frosted_glass {
            theme::floating_sidebar_surface(&self.ui_state.appearance, is_dark)
        } else {
            cx.theme().sidebar
        };
        let panel_top = if clip_behind_rail {
            8.0
        } else {
            match animation_state.presentation {
                SidebarFloatingPresentation::Drawer => 0.0,
                SidebarFloatingPresentation::HoverPreview => TITLE_BAR_HEIGHT,
            }
        };
        let panel_id = match animation_state.presentation {
            SidebarFloatingPresentation::Drawer => "sidebar-drawer",
            SidebarFloatingPresentation::HoverPreview => "sidebar-hover-preview",
        };
        let panel = div()
            .id(panel_id)
            .absolute()
            .top(px(panel_top))
            .bottom(px(peek_bottom))
            .left(px(peek_left))
            .w(px(width))
            .max_w_full()
            .overflow_hidden()
            .when(
                is_hover_preview && (floating_sheets || activity_rail_docked),
                |this| {
                    this.rounded(px(FLOATING_SHEET_RADIUS))
                        .border_1()
                        .border_color(theme::sheet_border_color(
                            &self.ui_state.appearance,
                            false,
                            is_dark,
                        ))
                },
            )
            .when(
                !(is_hover_preview && (floating_sheets || activity_rail_docked)),
                |this| this.border_r_1().border_color(cx.theme().border),
            )
            .bg(peek_bg)
            .shadow_lg()
            .occlude()
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.handle_sidebar_hover(SidebarHoverSource::FloatingPanel, *hovered, cx)
            }))
            .child(
                self.ensure_sidebar_view(cx)
                    .cached(StyleRefinement::default().size_full()),
            )
            .when_some(
                crate::whats_new_dialog::render_whats_new_floating_sidebar_card(self, cx),
                |this, card| this.child(card),
            );
        let panel = if !animate
            || (animation_state.animation.from_value == animation_state.animation.target_value
                && animation_state.animation.from_opacity
                    == animation_state.animation.target_opacity)
        {
            panel
                .left(px(peek_left + animation_state.animation.target_value))
                .opacity(animation_state.animation.target_opacity)
                .into_any_element()
        } else {
            Transition::new(SIDEBAR_FLOATING_TRANSITION_DURATION)
                .ease(motion::EASE_OUT_EXPO.easing())
                .slide_x(
                    px(peek_left + animation_state.animation.from_value),
                    px(peek_left + animation_state.animation.target_value),
                )
                .fade(
                    animation_state.animation.from_opacity,
                    animation_state.animation.target_opacity,
                )
                .apply(
                    panel,
                    sidebar_animation_id(
                        "sidebar-floating-panel-animation",
                        animation_state.animation,
                    ),
                )
                .into_any_element()
        };
        let panel = if clip_behind_rail {
            // Clip the hover-preview slide at the right seam of the docked left
            // activity rail so the card emerges cleanly from behind the rail
            // without overlapping or occluding rail hover triggers.
            div()
                .id("sidebar-hover-preview-clip")
                .absolute()
                .top(px(TITLE_BAR_HEIGHT - 8.0))
                .bottom_0()
                .left(px(LEFT_ACTIVITY_RAIL_WIDTH))
                .w(px(width + 36.0))
                .max_w_full()
                .overflow_hidden()
                .child(panel)
                .into_any_element()
        } else {
            panel
        };

        let backdrop = if animation_state.presentation == SidebarFloatingPresentation::Drawer {
            let backdrop = div()
                .id("sidebar-drawer-backdrop")
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .left_0()
                .bg(cx.theme().overlay)
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.sidebar_overlay_open {
                            this.sidebar_overlay_open = false;
                            cx.notify();
                        }
                    }),
                );
            Some(
                if !animate
                    || animation_state.animation.from_opacity
                        == animation_state.animation.target_opacity
                {
                    backdrop
                        .opacity(animation_state.animation.target_opacity)
                        .into_any_element()
                } else {
                    Transition::new(SIDEBAR_FLOATING_TRANSITION_DURATION)
                        .ease(motion::EASE_OUT_EXPO.easing())
                        .fade(
                            animation_state.animation.from_opacity,
                            animation_state.animation.target_opacity,
                        )
                        .apply(
                            backdrop,
                            sidebar_animation_id(
                                "sidebar-floating-backdrop-animation",
                                animation_state.animation,
                            ),
                        )
                        .into_any_element()
                },
            )
        } else {
            None
        };

        Some(
            div()
                .id("sidebar-floating-layer")
                .absolute()
                .inset_0()
                .when_some(backdrop, |this, backdrop| this.child(backdrop))
                .child(panel)
                .into_any_element(),
        )
    }

    /// The palette's groups for a query, in the order the `Command` receives
    /// them.
    ///
    /// This is the palette's single source of truth: rendering walks it to
    /// build the rows, and confirming an index path walks it again to find out
    /// what the row meant. The two agree by construction.
    pub(in crate::app) fn command_palette_sections(
        &self,
        raw_query: &str,
        strings: &'static Strings,
    ) -> Vec<CommandPaletteSection> {
        let (inline_host_filter, stripped_query) = parse_global_search_host_filter(raw_query);
        let normalized_query = normalized_session_search_query(&stripped_query);
        let query = normalized_query.as_str();
        let query_empty = query.is_empty();
        let has_host_filter =
            inline_host_filter.is_some() || self.command_palette_host_filter.is_some();
        let mut sections = Vec::new();

        // An Agent name is a catalog identity rather than a full-text hit, so
        // when the query names one the jump into its Config Center leads the
        // list: session matches are the only rows that could bury it, and a
        // broad query can return dozens of them.
        if !query_empty && !has_host_filter {
            let agents = command_palette_agent_candidates(&self.agent_snapshots)
                .into_iter()
                .filter(|candidate| command_palette_agent_matches(candidate, query))
                .take(COMMAND_PALETTE_AGENT_LIMIT)
                .map(CommandPaletteEntry::Agent)
                .collect::<Vec<_>>();
            if !agents.is_empty() {
                sections.push(CommandPaletteSection {
                    heading: strings.command_palette_agents.into(),
                    entries: agents,
                });
            }
        }

        // An empty query is "where was I", so it lists a few recent sessions
        // rather than every session the index holds.
        let session_limit = if query_empty && !has_host_filter {
            COMMAND_PALETTE_RECENT_SESSION_LIMIT
        } else {
            COMMAND_PALETTE_SESSION_LIMIT
        };
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let active_label = self.runtime_display_label(&active_id);
        let chip_filter = self.command_palette_host_filter.as_deref();
        let host_matches = |runtime_id: &str, runtime_name: &str| -> bool {
            if let Some(selected_id) = chip_filter
                && selected_id != runtime_id
            {
                return false;
            }
            if let Some(host_token) = inline_host_filter.as_deref()
                && !matches_global_search_host_filter(
                    host_token,
                    runtime_id,
                    runtime_name,
                    runtime_id == LOCAL_RUNTIME_ID,
                )
            {
                return false;
            }
            true
        };

        let mut seen_sessions: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        let mut merged_sessions: Vec<SessionSearchResult> = Vec::new();

        if host_matches(&active_id, &active_label) {
            let active_badge = (active_id != LOCAL_RUNTIME_ID).then(|| active_label.clone());
            for result in self.session_search_results.iter() {
                let mut enriched = result.clone();
                enriched.runtime_id = Some(active_id.clone());
                enriched.host_badge = active_badge.clone();
                let key = (active_id.clone(), enriched.session_id.as_str().to_string());
                // Preserve multiple excerpt hits for the focal session while still
                // tracking `(runtime_id, session_id)` so L1 mirrors never duplicate it.
                seen_sessions.insert(key);
                merged_sessions.push(enriched);
            }
        }

        if !query_empty && self.remote_session_search_query.as_deref() == Some(query) {
            for hit in &self.remote_session_search_hits {
                let rt_id = hit.runtime_id.as_deref().unwrap_or(active_id.as_str());
                let rt_label = hit
                    .host_badge
                    .as_deref()
                    .map(str::to_string)
                    .unwrap_or_else(|| self.runtime_display_label(rt_id));
                if !host_matches(rt_id, &rt_label) {
                    continue;
                }
                let key = (rt_id.to_string(), hit.session_id.as_str().to_string());
                seen_sessions.insert(key);
                merged_sessions.push(hit.clone());
            }
        }

        if !self.runtime_registry.runtimes.is_empty() {
            let mut other_runtime_ids =
                Vec::with_capacity(self.runtime_registry.runtimes.len() + 1);
            if active_id != LOCAL_RUNTIME_ID {
                other_runtime_ids.push(LOCAL_RUNTIME_ID.to_string());
            }
            for rt in &self.runtime_registry.runtimes {
                if rt.id != active_id {
                    other_runtime_ids.push(rt.id.clone());
                }
            }
            for rt_id in other_runtime_ids {
                let rt_label = self.runtime_display_label(&rt_id);
                if !host_matches(&rt_id, &rt_label) {
                    continue;
                }
                let Some(mirror) = self.sidebar_mirrors.get(&rt_id) else {
                    continue;
                };
                let project_names: HashMap<ProjectId, &str> = mirror
                    .projects
                    .iter()
                    .map(|project| (project.id.clone(), project.name.as_str()))
                    .collect();
                let badge = (rt_id != LOCAL_RUNTIME_ID).then(|| rt_label.clone());
                for session in &mirror.sessions {
                    if !session.is_visible_on_sidebar() {
                        continue;
                    }
                    let key = (rt_id.clone(), session.id.as_str().to_string());
                    if !seen_sessions.insert(key) {
                        continue;
                    }
                    let project_name = project_names
                        .get(&session.project_id)
                        .copied()
                        .unwrap_or_default()
                        .to_string();
                    let matches = query_empty
                        || !session_search_match_ranges(&session.title, query).is_empty()
                        || !session_search_match_ranges(&project_name, query).is_empty();
                    if !matches {
                        continue;
                    }
                    let Ok(agent_id) = AgentId::parse(session.agent_id.clone()) else {
                        continue;
                    };
                    merged_sessions.push(SessionSearchResult {
                        session_id: session.id.clone(),
                        runtime_id: Some(rt_id.clone()),
                        host_badge: badge.clone(),
                        agent_id,
                        session_title: session.title.clone(),
                        project_name,
                        last_message_at_ms: session.updated_at_ms,
                        excerpt: None,
                        target: None,
                    });
                }
            }
        }

        if !self.runtime_registry.runtimes.is_empty() {
            merged_sessions.sort_by(|a, b| {
                b.last_message_at_ms
                    .cmp(&a.last_message_at_ms)
                    .then_with(|| b.excerpt.is_some().cmp(&a.excerpt.is_some()))
            });
        }

        let sessions = merged_sessions
            .into_iter()
            .take(session_limit)
            .map(CommandPaletteEntry::Session)
            .collect::<Vec<_>>();
        if !sessions.is_empty() {
            sections.push(CommandPaletteSection {
                heading: if query_empty && !has_host_filter {
                    strings.command_palette_recent
                } else {
                    strings.command_palette_sessions
                }
                .into(),
                entries: sessions,
            });
        }

        // Settings entries are only meaningful once something has been asked
        // for; there is no "recent settings" to fall back to.
        if !query_empty && !has_host_filter {
            let settings = settings_candidates_without_disabled_betas(
                settings_search_candidates_for_query(query, strings),
                self.ui_state.developer.im_channels_beta,
            )
            .into_iter()
            .map(CommandPaletteEntry::Setting)
            .collect::<Vec<_>>();
            if !settings.is_empty() {
                sections.push(CommandPaletteSection {
                    heading: strings.command_palette_settings.into(),
                    entries: settings,
                });
            }
        }

        if !has_host_filter {
            let actions = COMMAND_PALETTE_ACTIONS
                .iter()
                .copied()
                .filter(|action| command_palette_action_matches(action, query, strings))
                .map(|action| {
                    CommandPaletteEntry::Action(
                        action,
                        command_palette_action_enabled(action, self),
                    )
                })
                .collect::<Vec<_>>();
            if !actions.is_empty() {
                sections.push(CommandPaletteSection {
                    heading: strings.command_palette_actions.into(),
                    entries: actions,
                });
            }

            let needle = query.trim().to_ascii_lowercase();
            let plugin_commands: Vec<CommandPaletteEntry> = self
                .plugin_slots
                .all_enabled_commands()
                .into_iter()
                .filter(|cmd| {
                    needle.is_empty()
                        || cmd.title.to_ascii_lowercase().contains(&needle)
                        || cmd.plugin_name.to_ascii_lowercase().contains(&needle)
                        || cmd.command_id.to_ascii_lowercase().contains(&needle)
                })
                .map(CommandPaletteEntry::PluginCommand)
                .collect();
            if !plugin_commands.is_empty() {
                sections.push(CommandPaletteSection {
                    heading: locale::text("Plugins", "插件命令", "外掛命令").into(),
                    entries: plugin_commands,
                });
            }
        }

        sections
    }

    pub(in crate::app) fn build_global_search_snapshot(
        &self,
        revision: u64,
        cx: &Context<Self>,
    ) -> vibex_topbar_ui::GlobalSearchSnapshot {
        use vibex_topbar_ui::{
            GlobalSearchEntry, GlobalSearchHostFilter, GlobalSearchLabels, GlobalSearchScope,
            GlobalSearchSection, GlobalSearchSnapshot,
        };

        let strings = self.strings();
        let locale = self.resolved_locale();
        let topbar_locale = crate::topbar_nsh::current_topbar_locale();
        let query = self.command_palette_query.clone();
        let (_, stripped_query) = parse_global_search_host_filter(&query);
        let highlight_query = normalized_session_search_query(&stripped_query);
        let raw_sections = self.command_palette_sections(&query, strings);

        let highlight_spans = |text: &str| -> Vec<(usize, usize)> {
            if highlight_query.is_empty() {
                Vec::new()
            } else {
                session_search_match_ranges(text, &highlight_query)
                    .into_iter()
                    .map(|r| (r.start, r.end))
                    .collect()
            }
        };

        let host_filters: Vec<GlobalSearchHostFilter> = if self.runtime_registry.runtimes.is_empty()
        {
            Vec::new()
        } else {
            let mut chips = Vec::with_capacity(self.runtime_registry.runtimes.len() + 2);
            chips.push(GlobalSearchHostFilter {
                id: None,
                label: locale::text("All hosts", "全部主机", "全部主機").to_string(),
                is_local: false,
                is_online: true,
            });
            chips.push(GlobalSearchHostFilter {
                id: Some(LOCAL_RUNTIME_ID.to_string()),
                label: self.local_runtime_label(),
                is_local: true,
                is_online: true,
            });
            for rt in &self.runtime_registry.runtimes {
                chips.push(GlobalSearchHostFilter {
                    id: Some(rt.id.clone()),
                    label: self.runtime_display_label(&rt.id),
                    is_local: false,
                    is_online: self.is_runtime_online(&rt.id),
                });
            }
            chips
        };

        let sections: Vec<GlobalSearchSection> = raw_sections
            .into_iter()
            .enumerate()
            .map(|(section_index, section)| {
                let scope = match section.entries.first() {
                    Some(CommandPaletteEntry::Session(_)) => GlobalSearchScope::Sessions,
                    Some(CommandPaletteEntry::Agent(_)) => GlobalSearchScope::Agents,
                    Some(CommandPaletteEntry::Setting(_)) => GlobalSearchScope::Settings,
                    Some(CommandPaletteEntry::Action(..))
                    | Some(CommandPaletteEntry::PluginCommand(..))
                    | None => GlobalSearchScope::Actions,
                };
                let entries = section
                    .entries
                    .into_iter()
                    .enumerate()
                    .map(|(row_index, entry)| match entry {
                        CommandPaletteEntry::Session(result) => {
                            let agent_id = result.agent_id.as_str().to_string();
                            let agent_label = self
                                .agent_snapshots
                                .iter()
                                .find(|a| a.id.as_str() == agent_id)
                                .map(|a| a.label.clone())
                                .unwrap_or_else(|| agent_id.clone());
                            let title_highlights = highlight_spans(&result.session_title);
                            let excerpt_highlights = result
                                .excerpt
                                .as_deref()
                                .map(&highlight_spans)
                                .unwrap_or_default();
                            let project_name = (!result.project_name.trim().is_empty())
                                .then_some(result.project_name);
                            let relative_time = format_sidebar_session_time(
                                result.last_message_at_ms,
                                locale,
                                strings,
                            );
                            GlobalSearchEntry::Session {
                                section_index,
                                row_index,
                                session_id: result.session_id.as_str().to_string(),
                                runtime_id: result.runtime_id,
                                host_badge: result.host_badge,
                                agent_id,
                                agent_label,
                                title: result.session_title,
                                title_highlights,
                                project_name,
                                excerpt: result.excerpt,
                                excerpt_highlights,
                                relative_time,
                            }
                        }
                        CommandPaletteEntry::Agent(candidate) => {
                            let label_highlights = highlight_spans(&candidate.label);
                            GlobalSearchEntry::Agent {
                                section_index,
                                row_index,
                                agent_id: candidate.agent_id.as_str().to_string(),
                                label: candidate.label,
                                label_highlights,
                                hint: strings.command_palette_agent_config_hint.to_string(),
                            }
                        }
                        CommandPaletteEntry::Setting(candidate) => {
                            let title_highlights = highlight_spans(candidate.title);
                            GlobalSearchEntry::Setting {
                                section_index,
                                row_index,
                                title: candidate.title.to_string(),
                                title_highlights,
                                section_label: settings_section_label(candidate.section)
                                    .to_string(),
                            }
                        }
                        CommandPaletteEntry::Action(action, enabled) => {
                            let shortcut =
                                effective_shortcut(&self.ui_state.keyboard.shortcuts, action)
                                    .map(|raw| format_palette_shortcut(raw, cx));
                            GlobalSearchEntry::Action {
                                section_index,
                                row_index,
                                action_id: action.to_string(),
                                label: command_palette_action_label(action, strings).to_string(),
                                icon_kind: command_palette_action_icon_kind(action).to_string(),
                                icon_data_uri: None,
                                shortcut,
                                enabled,
                            }
                        }
                        CommandPaletteEntry::PluginCommand(cmd) => GlobalSearchEntry::Action {
                            section_index,
                            row_index,
                            action_id: format!(
                                "plugin:{}:{}",
                                cmd.plugin_id.as_str(),
                                cmd.command_id
                            ),
                            label: format!("{} · {}", cmd.plugin_name, cmd.title),
                            icon_kind: "puzzle".to_string(),
                            icon_data_uri: self
                                .plugin_slots
                                .icon_data_uri_for_plugin(&cmd.plugin_id, cx.theme().is_dark())
                                .map(str::to_owned),
                            shortcut: cmd.shortcut,
                            enabled: true,
                        },
                    })
                    .collect();

                GlobalSearchSection {
                    scope,
                    heading: section.heading.to_string(),
                    entries,
                }
            })
            .collect();

        GlobalSearchSnapshot {
            revision,
            locale: topbar_locale,
            dark_mode: cx.theme().is_dark(),
            theme_palette: Some(crate::topbar_nsh::build_topbar_theme_palette(cx)),
            appearance: crate::topbar_nsh::current_topbar_appearance(
                self.ui_state.appearance.reduced_motion,
                cx,
            ),
            query: self.command_palette_query.clone(),
            index_loading: self.session_search_index_loading,
            scanning: self.session_search_scan_task.is_some(),
            host_filters: Arc::from(host_filters),
            active_host_filter: self.command_palette_host_filter.clone(),
            sections: Arc::from(sections),
            labels: GlobalSearchLabels {
                placeholder: strings.command_palette_placeholder.to_string(),
                no_results: strings.command_palette_no_results.to_string(),
                loading: strings.command_palette_loading.to_string(),
                hint: strings.command_palette_hint.to_string(),
                close: strings.command_palette_close.to_string(),
                scope_all: topbar_locale.tr("All", "全部", "全部").to_string(),
                scope_sessions: strings.command_palette_sessions.to_string(),
                scope_agents: strings.command_palette_agents.to_string(),
                scope_settings: strings.command_palette_settings.to_string(),
                scope_actions: strings.command_palette_actions.to_string(),
            },
        }
    }

    pub(in crate::app) fn ensure_global_search_nsh(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reduced_motion = self.ui_state.appearance.reduced_motion;
        if let Some(host) = self.global_search_nsh.as_ref()
            && host.env.needs_font_table_reset(cx)
            && let Some(old) = self.global_search_nsh.take()
        {
            old.view.read(cx).stop();
        }

        if self.global_search_nsh.is_none() {
            let initial = Arc::new(self.build_global_search_snapshot(1, cx));
            let (bridge, mut cmd_rx) =
                vibex_topbar_ui::GlobalSearchBridge::new(Arc::clone(&initial));
            let (view, env) = crate::topbar_nsh::mount_topbar_nsh_view::<
                vibex_topbar_ui::GlobalSearchRoot,
                _,
                _,
            >(
                "vibex-global-search",
                bridge.clone(),
                reduced_motion,
                window,
                cx,
            );
            let command_task = cx.spawn_in(window, async move |entity, cx| {
                use futures_util::StreamExt as _;
                while let Some(cmd) = cmd_rx.next().await {
                    let _ = entity.update_in(cx, |this, window, cx| {
                        this.handle_global_search_command(cmd, window, cx);
                    });
                }
            });
            self.global_search_nsh = Some(crate::topbar_nsh::GlobalSearchNshHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
            return;
        }

        let Some(mut host) = self.global_search_nsh.take() else {
            return;
        };
        let env_changed = host.env.sync(&host.view, reduced_motion, cx);
        let mut next = self.build_global_search_snapshot(host.last_snapshot.revision, cx);
        if env_changed || next != *host.last_snapshot {
            next.revision = host.env.next_revision();
            let shared = Arc::new(next);
            host.bridge.push_snapshot(Arc::clone(&shared));
            host.last_snapshot = shared;
        }
        self.global_search_nsh = Some(host);
    }

    pub(in crate::app) fn handle_global_search_command(
        &mut self,
        cmd: vibex_topbar_ui::GlobalSearchCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use vibex_topbar_ui::GlobalSearchCommand;
        if !self.command_palette_open {
            return;
        }
        match cmd {
            GlobalSearchCommand::QueryChanged(query) => {
                self.on_command_palette_query_changed(query, cx);
            }
            GlobalSearchCommand::SelectHostFilter(host_id) => {
                if self.command_palette_host_filter != host_id {
                    self.command_palette_host_filter = host_id;
                    cx.notify();
                }
            }
            GlobalSearchCommand::Activate { section, row } => {
                self.on_command_palette_confirm(section, row, window, cx);
            }
            GlobalSearchCommand::Close => {
                self.close_command_palette(window, cx);
            }
        }
    }

    pub(in crate::app) fn render_command_palette_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (duration, easing, distance_short) = {
            let motion = cx.theme().motion_tokens();
            (
                motion.duration_normal,
                motion.easing_enter.clone(),
                motion.distance_short,
            )
        };
        let transition = gpui_base::motion::Transition::new(duration).easing(easing);
        let sample = gpui_base::motion::Presence::new(
            "command-palette-overlay-presence",
            self.command_palette_open,
        )
        .transition(transition)
        .sample(window, cx);

        if !sample.should_render() {
            if let Some(host) = self.global_search_nsh.take() {
                host.view.read(cx).stop();
            }
            return None;
        }
        if self.command_palette_open {
            self.ensure_global_search_nsh(window, cx);
        }
        let nsh_view = self.global_search_nsh.as_ref()?.view.clone();

        let viewport = window.viewport_size();
        let viewport_width = f32::from(viewport.width);
        let viewport_height = f32::from(viewport.height);
        let dialog_width = (viewport_width * COMMAND_PALETTE_DIALOG_VIEWPORT_WIDTH_RATIO)
            .clamp(320.0, COMMAND_PALETTE_DIALOG_MAX_WIDTH);
        let dialog_height = (viewport_height * COMMAND_PALETTE_DIALOG_VIEWPORT_HEIGHT_RATIO)
            .clamp(300.0, COMMAND_PALETTE_DIALOG_MAX_HEIGHT);

        let backdrop_opacity = if cx.theme().is_dark() { 0.68 } else { 0.40 };
        let travel = f32::from(distance_short.to_pixels(window.rem_size()));
        let offset_y = -travel * (1.0 - sample.progress);
        let interactive = self.command_palette_open;
        let palette = div()
            .id("command-palette-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(gpui::black().opacity(backdrop_opacity * sample.progress))
            .when(interactive, |overlay| {
                overlay.occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_command_palette(window, cx)),
                )
            })
            .child(
                v_flex()
                    .id("command-palette-dialog")
                    .w(px(dialog_width))
                    .h(px(dialog_height))
                    .max_w_full()
                    .max_h_full()
                    .top(px(offset_y))
                    .opacity(sample.progress)
                    .overflow_hidden()
                    .rounded(px(COMMAND_PALETTE_DIALOG_RADIUS))
                    .bg(gpui::transparent_black())
                    .shadow_lg()
                    .when(interactive, |panel| {
                        panel.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    })
                    .child(
                        div()
                            .size_full()
                            .child(nsh_view.cached(gpui::StyleRefinement::default().size_full())),
                    ),
            );
        Some(palette.into_any_element())
    }

    /// Toggle animation state for a docked right panel: the same width-clip
    /// tween the sidebar uses. Width changes that are not open/close flips —
    /// seam drags, viewport resizes — apply directly instead of tweening, while
    /// `sweep` marks the one that is: the full screen hand-off, where the panel
    /// keeps its slot and travels between its docked and its full width.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn update_docked_panel_animation(
        &mut self,
        scope: &'static str,
        open: bool,
        width: f32,
        sweep: bool,
        snap_close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SidebarAnimationState {
        let animation_state = window.use_keyed_state(
            ElementId::Name(format!("{scope}-dock-animation").into()),
            cx,
            |_, _| SidebarAnimationState::new(width, 0.0, open),
        );
        let toggling = animation_state.read(cx).render_child != open;
        let animate = !self.ui_state.appearance.reduced_motion
            && (toggling || sweep)
            && (open || !snap_close);
        let hide_request = if animation_state
            .read(cx)
            .needs_update(width, 0.0, open, animate)
        {
            animation_state.update(cx, |state, _| {
                state.update_target(width, 0.0, open, animate)
            })
        } else {
            None
        };
        if let Some(hide_request) = hide_request {
            cx.spawn({
                let animation_state = animation_state.clone();
                async move |_, cx| {
                    cx.background_executor()
                        .timer(SIDEBAR_INLINE_TRANSITION_DURATION)
                        .await;
                    animation_state.update(cx, |state, cx| {
                        if state.finish_hide(hide_request) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        // The tween outlives the render that started it, so its landing is its
        // own timer: readers of `is_travelling` have to know when the pane has
        // come to rest, not only when it was last handed a new width. Guard
        // with a read first so resting frames never invoke `Entity::update` or
        // bump `write_generation`.
        let settle_request = {
            let state = animation_state.read(cx);
            if !state.settle_scheduled && !state.hide_scheduled && state.is_travelling() {
                animation_state.update(cx, |state, _| state.schedule_settle())
            } else {
                None
            }
        };
        if let Some(settle_request) = settle_request {
            cx.spawn({
                let animation_state = animation_state.clone();
                async move |_, cx| {
                    cx.background_executor()
                        .timer(SIDEBAR_INLINE_TRANSITION_DURATION)
                        .await;
                    animation_state.update(cx, |state, cx| {
                        if state.finish_settle(settle_request) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        *animation_state.read(cx)
    }

    /// Animated container for a docked right panel: an isolated spacer view
    /// tweens the outer width while the inner content keeps the larger
    /// endpoint's width, right-anchored, so neither the panel nor the workbench
    /// observers rebuild mid-transition.
    pub(in crate::app) fn render_docked_side_panel(
        scope: &'static str,
        animation_state: SidebarAnimationState,
        panel: Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let content_width = animation_state.from_value.max(animation_state.target_value);
        div()
            .id(SharedString::from(format!("{scope}-panel-dock")))
            .relative()
            .h_full()
            .flex_none()
            .overflow_hidden()
            .child(render_docked_panel_width_spacer(
                scope,
                animation_state,
                true,
                window,
                cx,
            ))
            .when_some(panel, |this, panel| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(content_width))
                        .child(panel),
                )
            })
            .into_any_element()
    }

    /// Full screen host for a docked panel.
    ///
    /// The panel keeps its slot, so the slot fills whatever the columns beside
    /// it leave and the panel stays anchored to the window's right edge. What
    /// travels is the panel's own seam: the slot shows the column the panel has
    /// not covered yet, with the page it is passing held at that column's own
    /// width, so nothing but the seam moves. An expand therefore reads
    /// right-to-left and a collapse left-to-right, whichever way the reader
    /// flips.
    pub(in crate::app) fn render_fullscreen_side_panel(
        scope: &'static str,
        animation_state: SidebarAnimationState,
        page: Option<AnyElement>,
        panel: Option<AnyElement>,
    ) -> AnyElement {
        // The seam starts where the panel's docked slot begins: the whole column
        // the panel takes when it is full screen is the slot plus that seam.
        let seam = (animation_state.target_value - animation_state.from_value).max(0.0);
        let travelling = animation_state.from_value != animation_state.target_value;
        let panel_width = animation_state.target_value;
        let seam_element = div()
            .id(SharedString::from(format!("{scope}-fullscreen-seam")))
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .overflow_hidden()
            .when_some(panel, |this, panel| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .w(px(panel_width))
                        .child(panel),
                )
            });
        let seam_element = if travelling {
            Transition::new(SIDEBAR_INLINE_TRANSITION_DURATION)
                .ease(motion::EASE_OUT.easing())
                .slide_x(px(seam), px(0.0))
                .apply(seam_element, sidebar_animation_id(scope, animation_state))
                .into_any_element()
        } else {
            seam_element.left(px(0.0)).into_any_element()
        };
        div()
            .id(SharedString::from(format!("{scope}-panel-fullscreen")))
            .relative()
            .h_full()
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .when_some(page, |this, page| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        // The page keeps the column's own width, and only the
                        // chrome reservation moves it down: the seam meets its
                        // right edge exactly.
                        .w(px(seam))
                        .pt(px(TITLE_BAR_HEIGHT))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(px(seam.max(WORKBENCH_PREVIEW_MIN_CENTER_WIDTH)))
                                .child(page),
                        ),
                )
            })
            .child(seam_element)
            .into_any_element()
    }

    /// The workbench column's own page: the open session group, or the timeline
    /// when no group is in front.
    pub(in crate::app) fn render_column_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // A page change may hide the terminal that was polling. Sync before the
        // arm so every frame — group workspace, conversation, or terminal —
        // leaves exactly the visible grids running. An empty set means nothing
        // to stop, so the common non-terminal frame pays nothing.
        if !self.active_session_terminal_ids.is_empty() {
            self.sync_session_terminal_surface_activity(cx);
        }
        let page = if let Some(host) = self.active_pane_host() {
            self.render_session_group_workspace(&host, cx)
        } else if let Some(selected_id) = self.selected_session_id.clone()
            && self.session_popouts.is_project_session_open(&selected_id)
        {
            self.render_popped_out_session_placeholder(
                super::session_popout::SessionPopoutTarget::ProjectSession(selected_id),
                cx,
            )
        } else if self
            .selected_session()
            .is_some_and(AgentSession::is_terminal)
        {
            // A terminal-mode session has no timeline: the Agent owns its own
            // interface inside the PTY, so the column hands the page over
            // instead of drawing an empty conversation beside it.
            let popout_trigger = self
                .selected_session_id
                .clone()
                .and_then(|sid| self.render_project_popout_corner_trigger(&sid, cx));
            let terminal = div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(
                    self.ensure_session_terminal_view(cx)
                        .cached(StyleRefinement::default().size_full()),
                )
                .when_some(popout_trigger, |this, trigger| this.child(trigger))
                .into_any_element();
            self.render_single_session_drop_surface(terminal, cx)
        } else {
            // Keep `TimelineView` as a regular retained view rather than
            // `.cached()` so `gpui-fast`'s `splice_layout` can splice both its
            // `.cached()` `TimelineSurfaceView` and its dynamic-height
            // (non-cached) `ComposerView` (2 Hz cursor blink, typing,
            // companion) without rebuilding `TimelineView` on every tick.
            let popout_trigger = self
                .selected_session_id
                .clone()
                .and_then(|sid| self.render_project_popout_corner_trigger(&sid, cx));
            let timeline = div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(self.ensure_timeline_view(cx))
                .when_some(popout_trigger, |this, trigger| this.child(trigger))
                .into_any_element();
            self.render_single_session_drop_surface(timeline, cx)
        };
        // A duel opened from the composer's companion covers the session page
        // the way the home page's own duel covers the new-session page. Skip
        // reading the companion entity when no duel is active so its 30fps
        // roaming poses stay out of `VibexWorkbench`'s dependency set.
        if self.session_companion_battle_active.get() {
            crate::arena::session_surface(&self.session_companion, page, cx)
        } else {
            page
        }
    }

    /// The plain session view as a drop target: a session dragged onto it
    /// opens an ad-hoc split exactly where a group pane would put it.
    ///
    /// The view answers as one pane — `SINGLE_SESSION_DROP_PANE_ID`, the pane
    /// the seeded split starts with — and resolves the pointer through
    /// `session_group_pane_drop_region`, so the regions match a group pane's:
    /// the right half splits right, the bottom band splits down, and the rest
    /// adds the session as a tab.
    pub(in crate::app) fn render_single_session_drop_surface(
        &mut self,
        page: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drop_region = cx
            .has_active_drag()
            .then_some(self.session_group_pane_drop_target.as_ref())
            .flatten()
            .filter(|target| target.pane_id == SINGLE_SESSION_DROP_PANE_ID)
            .map(|target| target.region);
        div()
            .id("single-session-drop-surface")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SidebarSessionDrag>, _, cx| {
                    let session_id = event.drag(cx).session_id.as_str().to_string();
                    this.track_single_session_drop(
                        &session_id,
                        event.bounds,
                        event.event.position,
                        cx,
                    );
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SessionGroupTabDrag>, _, cx| {
                    let session_id = event.drag(cx).session_id.clone();
                    this.track_single_session_drop(
                        &session_id,
                        event.bounds,
                        event.event.position,
                        cx,
                    );
                }),
            )
            .on_drop(cx.listener(|this, drag: &SidebarSessionDrag, _, cx| {
                this.drop_on_single_session_view(drag.session_id.as_str(), cx);
                cx.stop_propagation();
            }))
            // The plain view has no host, so `drag.host` is not compared: a tab
            // that lands here opens beside the session on screen exactly as a
            // sidebar row's drop does, which is not a move between hosts. See
            // `refuse_cross_host_tab_drop` for where a tab may land.
            .on_drop(cx.listener(|this, drag: &SessionGroupTabDrag, _, cx| {
                this.session_group_tab_drop_target = None;
                this.session_group_tab_removal_active = false;
                this.drop_on_single_session_view(&drag.session_id, cx);
                cx.stop_propagation();
            }))
            .child(page)
            .when_some(drop_region, |this, region| {
                this.child(session_group_drop_overlay(region, cx))
            })
            .into_any_element()
    }

    /// Records where a drag over the plain session view would land.
    ///
    /// The region comes from `session_group_pane_drop_region`, the function a
    /// group pane resolves the same pointer with. A drag of the session that is
    /// already on screen has nothing to split beside and claims nothing.
    pub(in crate::app) fn track_single_session_drop(
        &mut self,
        dragged_session_id: &str,
        bounds: gpui::Bounds<gpui::Pixels>,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let same_session = self
            .selected_session_id
            .as_ref()
            .is_none_or(|selected| selected.as_str() == dragged_session_id);
        let region = (!same_session)
            .then(|| session_group_pane_drop_region(bounds, position, false))
            .flatten();
        let next = region.map(|region| SessionGroupPaneDropTarget {
            pane_id: SINGLE_SESSION_DROP_PANE_ID.to_string(),
            region,
        });
        let cleared_sidebar = region.is_some() && self.clear_sidebar_drag_targets();
        if self.session_group_pane_drop_target != next || cleared_sidebar {
            self.session_group_pane_drop_target = next;
            cx.notify();
        }
    }

    /// Lands a session dropped on the plain session view where the overlay
    /// said it would, opening the ad-hoc split around the selected session.
    pub(in crate::app) fn drop_on_single_session_view(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.clear_sidebar_drag_targets();
        self.sidebar_session_drag_state = None;
        let region = self
            .session_group_pane_drop_target
            .take()
            .filter(|target| target.pane_id == SINGLE_SESSION_DROP_PANE_ID)
            .map(|target| target.region);
        match region {
            Some(region) => {
                self.open_session_in_ad_hoc_split(session_id, region, cx);
            }
            None => cx.notify(),
        }
    }

    pub(in crate::app) fn render_shell(
        &mut self,
        visibility: WorkbenchVisibility,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bot_enabled = self.ui_state.bot_sidebar.enabled;
        if !bot_enabled && self.bot_shell.bot_mode {
            self.exit_bot_mode(cx);
        }
        let bot_mode = bot_enabled && self.bot_shell.bot_mode;
        if !bot_enabled && self.bot_shell.nsh_host.is_some() {
            self.stop_bot_nsh_host(cx);
        } else if !bot_mode && self.bot_shell.nsh_host.is_some() {
            self.pause_bot_nsh_host();
        }
        if !self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows"
        {
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.sync_agent_streaming_surface_visibility();
        }
        let management_open = self.ui_state.workbench.active_tab == "management";
        let usage_open = self.ui_state.workbench.active_tab == "usage";
        let forge_open = self.ui_state.workbench.active_tab == "forge";
        let workflows_open = self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows";
        let bot_stage_open =
            bot_mode && !management_open && !usage_open && !forge_open && !workflows_open;
        let next_stage_vis = (management_open, usage_open, forge_open);
        if next_stage_vis != self.last_nsh_stage_visibility {
            let (prev_mgmt, prev_usage, prev_forge) = self.last_nsh_stage_visibility;
            self.last_nsh_stage_visibility = next_stage_vis;
            if prev_mgmt && !management_open {
                self.management_view
                    .update(cx, |management, cx| management.set_page_visible(false, cx));
            }
            if prev_usage && !usage_open {
                self.usage_view
                    .update(cx, |usage, cx| usage.set_page_visible(false, cx));
            }
            if prev_forge && !forge_open {
                self.forge_hub_view
                    .update(cx, |hub, cx| hub.set_page_visible(false, cx));
            }
        }
        let agent_open = !bot_mode && self.ui_state.workbench.active_tab == "agent";
        let floating_sheets = self.is_floating_sheets_style();
        let unified_right_style = self.is_unified_right_panel_style();
        let activity_rail_docked = self.left_activity_rail_docked(visibility);
        let sidebar_docked = visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible;
        let new_session_open = !bot_mode && self.new_session_open;
        let effective_preview_open = if unified_right_style {
            self.unified_right_panel_open()
        } else {
            self.preview_visible_flag()
        };
        let effective_preview_overlay = if unified_right_style {
            self.preview_overlay_open || self.right_rail_overlay_open
        } else {
            self.preview_overlay_open
        };
        let placement = preview_panel_placement(
            !unified_right_style && self.preview_window.is_some(),
            agent_open,
            visibility.preview_docked,
            effective_preview_open,
            effective_preview_overlay,
            self.preview_fullscreen_active,
        );
        let preview_fullscreen = placement.fullscreen;
        let preview_docked = placement.docked;
        let right_rail_docked = !unified_right_style
            && visibility.right_rail_docked
            && self.right_rail_panel_open()
            && agent_open;
        let sidebar_width = self.sidebar_panel_width(visibility);
        let left_reserved_width = (if activity_rail_docked {
            LEFT_ACTIVITY_RAIL_WIDTH
        } else {
            0.0
        }) + (if sidebar_docked { sidebar_width } else { 0.0 });
        let preview_width = self.preview_panel_width(visibility);
        let right_rail_width = self.right_rail_panel_width(visibility);
        let right_rail_content_width = docked_right_rail_content_width(right_rail_width);
        let activity_bar_extra = if agent_open && !unified_right_style && floating_sheets {
            FLOATING_SHEET_GAP + FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        // The column the editor panel sweeps over, and the width it takes while
        // it is full screen: its own docked slot plus that whole column.
        let column_width = (workbench_column_width(
            visibility.layout.viewport_width,
            (left_reserved_width > 0.0).then_some(left_reserved_width),
            preview_docked.then_some(preview_width),
            right_rail_docked.then_some(right_rail_content_width),
            agent_open && !unified_right_style,
        ) - activity_bar_extra)
            .max(0.0);
        let group_width_rem = column_width / f32::from(window.rem_size()).max(1.0);
        if (self.session_group_available_width_rem - group_width_rem).abs() > 0.05
            || self
                .active_host_group()
                .is_some_and(|(_, group)| group.needs_layout_adaptation(group_width_rem))
        {
            self.session_group_available_width_rem = group_width_rem;
            let entity = cx.entity();
            cx.defer(move |cx| {
                entity.update(cx, |this, cx| {
                    let width = this.session_group_available_width_rem;
                    let Some(group_id) = this
                        .active_host_group()
                        .map(|(group_id, _)| group_id.to_string())
                    else {
                        return;
                    };
                    let changed = this
                        .ui_state
                        .sidebar
                        .organization
                        .group_mut(&group_id)
                        .is_some_and(|group| group.adapt_layout_to_width(width));
                    if changed {
                        this.session_group_pane_views.clear();
                        this.composer_views.clear();
                        this.timeline_surface_views.clear();
                        this.turn_preview_rail_views.clear();
                        this.queue_ui_state();
                        this.publish_sidebar_invalidation();
                        cx.notify();
                    }
                })
            });
        }
        let preview_overdrag_width = self.preview_panel_overdrag_width(visibility);
        let preview_dock_width = if preview_fullscreen && preview_docked {
            column_width + preview_width
        } else {
            preview_overdrag_width.unwrap_or(preview_width)
        };
        let preview_sweep = std::mem::take(&mut self.preview_fullscreen_sweep);
        let preview_hosted_elsewhere = placement.overlay || (preview_fullscreen && !preview_docked);
        // Full screen never re-hosts the panel: the docked slot widens over the
        // column while the panel's right edge stays where it is, so the seam
        // travels right-to-left on the way out and left-to-right on the way back.
        let preview_animation = self.update_docked_panel_animation(
            "preview",
            preview_docked,
            preview_dock_width,
            preview_sweep,
            preview_hosted_elsewhere,
            window,
            cx,
        );
        // While the panel is between two widths it is drawn over the page it is
        // passing, which is why the page travels with the panel's slot.
        let preview_travelling = preview_animation.is_travelling();
        let left_activity_rail = activity_rail_docked
            .then(|| self.render_left_activity_rail(visibility, sidebar_docked, window, cx));
        let inline_sidebar = self.render_inline_sidebar(
            visibility,
            sidebar_docked,
            sidebar_width,
            strings,
            window,
            cx,
        );
        let sidebar_animation = self.last_inline_sidebar_animation;
        let floating_right_rail_open = !unified_right_style
            && agent_open
            && !visibility.right_rail_docked
            && self.right_rail_panel_open();
        let right_rail_animation = self.update_docked_panel_animation(
            "right-rail",
            right_rail_docked,
            right_rail_content_width,
            false,
            floating_right_rail_open,
            window,
            cx,
        );
        if !right_rail_animation.render_child && !floating_right_rail_open {
            self.plugin_slots.finish_right_rail_close(cx);
        }
        let page_in_panel_slot = preview_fullscreen && preview_docked;
        let multi_pane_split_sheets = floating_sheets
            && agent_open
            && !new_session_open
            && self
                .active_pane_host()
                .and_then(|host| self.pane_layout(&host))
                .is_some_and(|layout| {
                    layout.tree.pane_count() > 1 && layout.maximized_pane_id.is_none()
                });
        let any_right_docked =
            preview_docked || right_rail_docked || (agent_open && !unified_right_style);
        let center_left_pad = if floating_sheets && !sidebar_docked {
            FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        let center_right_pad = if floating_sheets && !any_right_docked {
            FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        // While a docked side panel animates open or closed, lock the centered
        // single-session conversation column to the transition's target inner
        // width (`end_inner`). Prose reflows at most once at `t = 0` instead of
        // rewrapping through 12–24 discrete widths mid-slide — and on close,
        // `TimelineDockLockContainer` translates the target-width surface
        // continuously from its pre-close edge into the final centered spine as
        // the panel retracts, eliminating the left-parked stall and end-of-slide
        // snap while the composer widens cleanly along the moving seam.
        let single_session_timeline_active = agent_open
            && !new_session_open
            && !page_in_panel_slot
            && self.active_pane_host().is_none()
            && !self
                .selected_session()
                .is_some_and(AgentSession::is_terminal);
        let any_dock_travelling = sidebar_animation.is_travelling()
            || preview_travelling
            || right_rail_animation.is_travelling();
        let plugin_wb_pane_width =
            if agent_open && !self.plugin_slots.open_workbench_tabs.is_empty() {
                420.0
            } else {
                0.0
            };
        let sheet_chrome_x = center_left_pad
            + center_right_pad
            + if floating_sheets && !multi_pane_split_sheets {
                2.0
            } else {
                0.0
            };
        let center_inner_at = |sidebar_w: f32, preview_w: f32, rail_w: f32| -> f32 {
            let left_w = (if activity_rail_docked {
                LEFT_ACTIVITY_RAIL_WIDTH
            } else {
                0.0
            }) + sidebar_w;
            let col = (workbench_column_width(
                visibility.layout.viewport_width,
                (left_w > 0.0).then_some(left_w),
                (preview_w > 0.0).then_some(preview_w),
                (rail_w > 0.0).then_some(rail_w),
                agent_open && !unified_right_style,
            ) - activity_bar_extra
                - plugin_wb_pane_width)
                .max(0.0);
            (col - sheet_chrome_x).max(0.0)
        };
        let previous_locked_width = self.timeline_dock_locked_width;
        let next_locked_width = if single_session_timeline_active
            && any_dock_travelling
            && self.sidebar_resize_drag.is_none()
            && self.right_panel_resize_drag.is_none()
        {
            let start_inner = center_inner_at(
                sidebar_animation.from_value,
                preview_animation.from_value,
                right_rail_animation.from_value,
            );
            let end_inner = center_inner_at(
                sidebar_animation.target_value,
                preview_animation.target_value,
                right_rail_animation.target_value,
            );
            (end_inner >= 120.0).then(|| {
                let content_max = session_content_max_width(self.ui_state.session.content_width);
                let rail_enabled = self.ui_state.session.turn_preview_rail;
                let pad_top = self.timeline_list_padding_top_px;
                let start_insets = session_content_insets(Some(start_inner), pad_top, rail_enabled);
                let end_insets = session_content_insets(Some(end_inner), pad_top, rail_enabled);
                let start_prose_w =
                    timeline_content_width(Some(start_inner), content_max, start_insets.horizontal);
                let end_prose_w =
                    timeline_content_width(Some(end_inner), content_max, end_insets.horizontal);
                let prose_width_changes =
                    timeline_layout_width_changed(Some(start_prose_w), Some(end_prose_w));
                let right_travelling = preview_travelling || right_rail_animation.is_travelling();
                let left_travelling = sidebar_animation.is_travelling();
                let anchor = if (!prose_width_changes && start_insets == end_insets)
                    || (right_travelling && left_travelling)
                {
                    TimelineDockLockAnchor::Center
                } else if right_travelling {
                    TimelineDockLockAnchor::Start
                } else {
                    TimelineDockLockAnchor::End
                };
                TimelineDockWidthLock {
                    width: end_inner,
                    anchor,
                    inset: end_insets.horizontal,
                    prose_width: end_prose_w,
                    content_max_width: content_max,
                    lock_composer: end_inner <= start_inner,
                }
            })
        } else {
            None
        };
        self.timeline_dock_locked_width = next_locked_width;
        if single_session_timeline_active {
            if let Some(lock) = next_locked_width {
                self.prepare_timeline_layout_width_for_frame(lock.width);
            } else if previous_locked_width.is_some() {
                let settled_inner = center_inner_at(
                    sidebar_animation.target_value,
                    preview_animation.target_value,
                    right_rail_animation.target_value,
                );
                if settled_inner >= 120.0 {
                    self.prepare_timeline_layout_width_for_frame(settled_inner);
                }
            }
        }
        // The Composer's terminal panel is composed before the page. A session
        // group renders its panes by borrowing their own views, and the panel
        // belongs to the selected session's Composer — the view the root still
        // holds at this point — not to whichever pane happened to be painted
        // last.
        let terminal_conversation_only = self
            .ui_state
            .workbench
            .bottom_terminal_span
            .is_conversation_only();
        let terminal_panel = (agent_open && !new_session_open)
            .then(|| self.render_composer_terminal_panel(window, cx))
            .flatten();

        // The columns the sidebar leaves. The terminal panel is composed as a
        // row under this row and beside the sidebar, so the panel runs the full
        // width the Composer works in and the rail above it is lifted instead
        // of standing beside the panel.
        let mut shell = h_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden();
        // Full screen is drawn by the panel's own slot, which fills what the
        // columns beside it leave. The page the editor sweeps over travels with
        // that slot, so the column keeps neither the page nor any width while
        // the panel is over it.
        let mut swept_page: Option<AnyElement> = None;
        if management_open || usage_open || forge_open || workflows_open || !new_session_open {
            self.new_session_agent_tabs_revealed = None;
        }
        let center_content: AnyElement = if bot_stage_open {
            let main = self.render_bot_nsh_main(window, cx);
            if let Some(plugin_slot) = self.plugin_slots.render_bot_plugin_slot(cx) {
                h_flex()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .child(plugin_slot)
                    .into_any_element()
            } else {
                main
            }
        } else if management_open {
            let picker = self.build_instance_scope_picker_snapshot();
            let target_offline =
                picker.visible && !picker.target_is_local && !picker.target_is_online;
            v_flex()
                .id("management-shell")
                .size_full()
                .min_w_0()
                .min_h_0()
                .when(self.onboarding.suspended_for_config, |this| {
                    this.child(
                        h_flex()
                            .id("onboarding-return-banner")
                            .flex_none()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().primary.opacity(0.28))
                            .bg(cx.theme().primary.opacity(0.08))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(locale::text(
                                        "Configuring an Agent from setup — return when finished to continue.",
                                        "正在从引导向导配置 Agent，完成后可随时返回继续引导。",
                                        "正在從引導精靈設定 Agent，完成後可隨時返回繼續引導。",
                                    )),
                            )
                            .child(
                                Button::new("onboarding-return-button")
                                    .xsmall()
                                    .primary()
                                    .label(locale::text(
                                        "Return to setup",
                                        "返回引导",
                                        "返回引導",
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.resume_onboarding_from_config(window, cx);
                                    })),
                            ),
                    )
                })
                .child(if target_offline {
                    self.render_instance_offline_card(
                        "management-instance-offline",
                        &picker.target_runtime_id,
                        &picker.target_label,
                        cx,
                    )
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .w_full()
                        .child(
                            self.management_view
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .into_any_element()
                })
                .into_any_element()
        } else if usage_open {
            v_flex()
                .id("usage-shell")
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(
                    div().flex_1().min_w_0().min_h_0().w_full().child(
                        self.usage_view
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
                )
                .into_any_element()
        } else if forge_open {
            let picker = self.build_instance_scope_picker_snapshot();
            let target_offline =
                picker.visible && !picker.target_is_local && !picker.target_is_online;
            v_flex()
                .id("forge-hub-shell")
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(if target_offline {
                    self.render_instance_offline_card(
                        "forge-instance-offline",
                        &picker.target_runtime_id,
                        &picker.target_label,
                        cx,
                    )
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .w_full()
                        .child(
                            self.forge_hub_view
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .into_any_element()
                })
                .into_any_element()
        } else if workflows_open {
            let picker = self.build_instance_scope_picker_snapshot();
            let target_offline =
                picker.visible && !picker.target_is_local && !picker.target_is_online;
            v_flex()
                .id("workflows-shell")
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(if target_offline {
                    self.render_instance_offline_card(
                        "workflows-instance-offline",
                        &picker.target_runtime_id,
                        &picker.target_label,
                        cx,
                    )
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .w_full()
                        .child(
                            self.workflow_flowchart_view
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .into_any_element()
                })
                .into_any_element()
        } else if preview_fullscreen && !preview_docked {
            // A shell that docks no panels has no slot to widen — the compact
            // sheet draws its panel over the column — so the column hosts the
            // full screen editor itself.
            let fullscreen_body: AnyElement = if unified_right_style {
                self.render_unified_right_panel(window, cx)
            } else {
                self.code_workbench
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            };
            div()
                .id("preview-fullscreen-column")
                .size_full()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .child(if floating_sheets {
                    fullscreen_body
                } else {
                    Self::inset_right_panel_frame(
                        fullscreen_body,
                        RIGHT_PANEL_ACTIVITY_BAR_GAP,
                        false,
                        None,
                        cx,
                    )
                    .into_any_element()
                })
                .into_any_element()
        } else if page_in_panel_slot && preview_travelling {
            if new_session_open {
                swept_page = Some(self.render_new_session_panel(strings, column_width, window, cx));
            } else {
                swept_page = Some(self.render_column_page(cx));
            }
            empty_center_content()
        } else if page_in_panel_slot {
            empty_center_content()
        } else if new_session_open {
            self.render_new_session_panel(strings, column_width, window, cx)
        } else {
            self.render_column_page(cx)
        };
        let has_terminal = terminal_panel.is_some();
        let (center_terminal_panel, terminal_panel) = match terminal_panel {
            Some(panel) if terminal_conversation_only => (
                Some(self.wrap_bottom_terminal_sheet_frame(
                    panel,
                    center_left_pad,
                    center_right_pad,
                    cx,
                )),
                None,
            ),
            Some(panel) => (
                None,
                Some(self.wrap_bottom_terminal_sheet_frame(
                    panel,
                    center_left_pad,
                    FLOATING_SHEET_OUTER_MARGIN,
                    cx,
                )),
            ),
            None => (None, None),
        };
        let center_bottom_pad = if floating_sheets && !has_terminal {
            FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        let framed_center_content = if multi_pane_split_sheets || page_in_panel_slot {
            center_content
        } else {
            self.wrap_center_sheet_frame(center_content, false, cx)
        };
        let center_overdrag_clipped = preview_overdrag_width.is_some() && !page_in_panel_slot;
        let center_body = if center_overdrag_clipped {
            div()
                .h_full()
                .w(px(
                    (column_width - center_left_pad - center_right_pad).max(0.0)
                ))
                .flex_none()
                .child(framed_center_content)
                .into_any_element()
        } else {
            framed_center_content
        };
        let center_terminal_panel = center_terminal_panel.map(|panel| {
            if center_overdrag_clipped {
                div()
                    .w(px(column_width))
                    .flex_none()
                    .child(panel)
                    .into_any_element()
            } else {
                panel
            }
        });
        shell = shell.child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .self_stretch()
                .overflow_hidden()
                .flex()
                .flex_col()
                // The chrome floats above the workbench: the column keeps the
                // full height so its surface reaches the window edge, and its
                // content starts below the bar.
                .pt(px(TITLE_BAR_HEIGHT))
                // The panel's slot takes the whole column while it is full
                // screen, so the column steps out of the row instead of
                // splitting it with the slot.
                .when(page_in_panel_slot, |this| this.flex_none().w(px(0.0)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .pl(px(center_left_pad))
                        .pr(px(center_right_pad))
                        .pb(px(center_bottom_pad))
                        .overflow_hidden()
                        .child(center_body),
                )
                .when_some(center_terminal_panel, |this, panel| this.child(panel)),
        );
        let right_columns_bottom_pad = if floating_sheets && terminal_panel.is_none() {
            FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        let right_sheet_border = floating_sheets.then(|| {
            theme::sheet_border_color(&self.ui_state.appearance, false, cx.theme().is_dark())
        });
        let docked_right_sheet_frame =
            right_sheet_border.map(|border| (border, right_columns_bottom_pad));
        let overlay_right_sheet_frame =
            right_sheet_border.map(|border| (border, FLOATING_SHEET_OUTER_MARGIN));
        let docked_panel_right_gap = if floating_sheets {
            0.0
        } else {
            RIGHT_PANEL_ACTIVITY_BAR_GAP
        };
        let preview_panel =
            (preview_animation.render_child && !preview_hosted_elsewhere).then(|| {
                let resize_handle = self.render_right_panel_resize_handle(
                    RightPanelKind::Preview,
                    visibility,
                    preview_width,
                    right_columns_bottom_pad,
                    cx,
                );
                // When another docked Sheet or the Sheet-framed right activity
                // bar sits to the right, its own left gap provides the exact
                // inter-sheet separation without double-padding.
                let right_gap = if right_rail_docked {
                    0.0
                } else if unified_right_style && floating_sheets {
                    FLOATING_SHEET_OUTER_MARGIN
                } else {
                    docked_panel_right_gap
                };
                let inner_preview_body: AnyElement = if unified_right_style {
                    self.render_unified_right_panel(window, cx)
                } else {
                    self.code_workbench
                        .clone()
                        .cached(StyleRefinement::default().size_full())
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .h_full()
                    // The chrome floats above the panel; its inset card and resize
                    // gutter start below the bar.
                    .pt(px(TITLE_BAR_HEIGHT))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(Self::inset_right_panel_frame(
                                inner_preview_body,
                                right_gap,
                                false,
                                docked_right_sheet_frame,
                                cx,
                            ))
                            .child(resize_handle),
                    )
                    .into_any_element()
            });
        shell = shell.child(if page_in_panel_slot {
            Self::render_fullscreen_side_panel(
                "preview",
                preview_animation,
                swept_page,
                preview_panel,
            )
        } else {
            Self::render_docked_side_panel("preview", preview_animation, preview_panel, window, cx)
        });
        let right_rail_panel = (right_rail_animation.render_child && !floating_right_rail_open)
            .then(|| {
                let resize_handle = self.render_right_panel_resize_handle(
                    RightPanelKind::RightRail,
                    visibility,
                    right_rail_width,
                    right_columns_bottom_pad,
                    cx,
                );
                let panel = self.render_right_rail_panel(cx);
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .h_full()
                    // The rail starts below the floating chrome: its inset card and
                    // resize gutter sit under the bar rather than behind it.
                    .pt(px(TITLE_BAR_HEIGHT))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(Self::inset_right_panel_frame(
                                panel,
                                docked_panel_right_gap,
                                false,
                                docked_right_sheet_frame,
                                cx,
                            ))
                            .child(resize_handle),
                    )
                    .into_any_element()
            });
        shell = shell.child(Self::render_docked_side_panel(
            "right-rail",
            right_rail_animation,
            right_rail_panel,
            window,
            cx,
        ));
        if agent_open
            && let Some(plugin_wb_pane) = self.plugin_slots.render_workbench_plugin_pane(cx)
        {
            shell = shell.child(
                div()
                    .w(px(420.0))
                    .h_full()
                    .flex_none()
                    .pt(px(TITLE_BAR_HEIGHT))
                    .child(Self::inset_right_panel_frame(
                        plugin_wb_pane,
                        docked_panel_right_gap,
                        false,
                        docked_right_sheet_frame,
                        cx,
                    )),
            );
        }
        if agent_open && !unified_right_style {
            shell = shell.child(self.render_right_rail_activity_bar(right_columns_bottom_pad, cx));
        }
        let overlay_right_offset = self.right_activity_bar_outer_width();
        let overlay_right_gap = if floating_sheets {
            if unified_right_style {
                FLOATING_SHEET_OUTER_MARGIN
            } else {
                0.0
            }
        } else {
            RIGHT_PANEL_ACTIVITY_BAR_GAP
        };
        let floating_right_rail = floating_right_rail_open.then(|| {
            let resize_handle = self.render_right_panel_resize_handle(
                RightPanelKind::RightRail,
                visibility,
                right_rail_width,
                FLOATING_SHEET_OUTER_MARGIN,
                cx,
            );
            let panel = self.render_right_rail_panel(cx);
            div()
                .id("floating-right-rail")
                .absolute()
                // Overlay panels start below the floating chrome too.
                .top(px(TITLE_BAR_HEIGHT))
                .bottom_0()
                .right(px(overlay_right_offset))
                .w(px(right_rail_width))
                .max_w_full()
                .flex()
                .flex_col()
                .child(Self::inset_right_panel_frame(
                    panel,
                    overlay_right_gap,
                    true,
                    overlay_right_sheet_frame,
                    cx,
                ))
                .child(resize_handle)
        });
        let overlay_preview_body: Option<AnyElement> = placement.overlay.then(|| {
            if unified_right_style {
                self.render_unified_right_panel(window, cx)
            } else {
                self.code_workbench
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            }
        });
        let workbench = shell
            .when_some(overlay_preview_body, |this, body| {
                this.child(
                    div()
                        .id("preview-overlay-panel")
                        .absolute()
                        .top(px(TITLE_BAR_HEIGHT))
                        .bottom_0()
                        .right(px(overlay_right_offset))
                        .w(px(visibility.layout.preview_min_width.max(280.0)))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .child(Self::inset_right_panel_frame(
                            body,
                            overlay_right_gap,
                            true,
                            overlay_right_sheet_frame,
                            cx,
                        )),
                )
            })
            .when_some(floating_right_rail, |this, panel| this.child(panel));
        // The panel spans what the sidebar leaves and lifts every column above
        // it, the rail included, instead of stopping at the conversation's own
        // right edge.
        let has_wallpaper = self.has_effective_wallpaper(cx);
        let frosted_window_blur =
            theme::sidebar_window_blur_active(&self.ui_state.appearance, has_wallpaper);
        let window_radii = gpui_component::window_corner_radii(window, cx);
        h_flex()
            .id("foundation-shell")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when_some(left_activity_rail, |this, rail| this.child(rail))
            .child(inline_sidebar)
            .child(
                v_flex()
                    .debug_selector(|| "foundation-workbench-columns".into())
                    .flex_1()
                    .self_stretch()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .when(frosted_window_blur && !floating_sheets, |this| {
                        this.bg(cx.theme().background)
                            .rounded_tr(window_radii.top_right)
                            .rounded_br(window_radii.bottom_right)
                            .when(!sidebar_docked && !activity_rail_docked, |inner| {
                                inner
                                    .rounded_tl(window_radii.top_left)
                                    .rounded_bl(window_radii.bottom_left)
                            })
                    })
                    .child(workbench)
                    .when_some(terminal_panel, |this, panel| this.child(panel)),
            )
            .when_some(
                (!sidebar_docked && self.floating_sidebar_presentation(visibility).is_none())
                    .then(|| {
                        crate::whats_new_dialog::render_whats_new_collapsed_floating_trigger(
                            self, cx,
                        )
                    })
                    .flatten(),
                |this, trigger| this.child(trigger),
            )
            .into_any_element()
    }
}
