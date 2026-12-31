use super::*;

type NewSessionCreationOutput = (
    VibexSessionId,
    bool,
    Option<vibex_core::VibexError>,
    Option<AgentSession>,
);

type NewSessionCreationTask = gpui::Task<
    Result<Result<NewSessionCreationOutput, vibex_backend::BackendError>, tokio::task::JoinError>,
>;

struct NewSessionCreationRunnerParams {
    backend: Option<BackendFacade>,
    remote_disconnect_guard: Option<vibex_remote_client::RemoteDisconnectGuard>,
    plugin_authoring: Option<PluginAuthoringDraft>,
    plugin_authoring_submitted: bool,
    selected_workspace: Option<WorkspaceRecord>,
    origin_workspace: Option<WorkspaceRecord>,
    worktree_mutation: Option<MutationRequest<vibex_core::GitWorktreeCreateRequest>>,
    selection: SessionRuntimeSelection,
    session_tools: SessionToolSettings,
    deferred_creation: bool,
    has_initial_message: bool,
    text: String,
    attachments: Vec<MessageAttachment>,
    mentions: Vec<VibexUseMention>,
    command_invocation: Option<ComposerCommandInvocation>,
    submission_message_idempotency_key: Option<String>,
    optimistic_session_id: VibexSessionId,
    created_tx: mpsc::UnboundedSender<NewSessionCreateSignal>,
    initial_turn_interrupt_rx: watch::Receiver<bool>,
}

impl VibexWorkbench {
    /// Opens the new-session page on the project or Worktree `folder_id`
    /// belongs to, and remembers the folder so the session the page creates is
    /// filed under it.
    ///
    /// A folder no project owns only groups root items, and the organization
    /// tree refuses to file a session into it, so such a folder starts nothing.
    /// A folder that names a Worktree resolves to that Worktree while it is
    /// still known and falls back to its project when it is not, the same way
    /// the row itself still renders.
    pub(in crate::app) fn open_new_session_in_folder(
        &mut self,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.new_session_target_for_folder(&folder_id) else {
            return;
        };
        // Opening the page clears the folder, so the folder that owns this
        // draft is recorded after it, and only once it is known to be startable.
        self.open_new_session(Some(target), window, cx);
        // Through the setter, so the control the page draws and the folder the
        // session is filed under are the same answer.
        self.set_new_session_folder(Some(folder_id.clone()), cx);
        self.reveal_sidebar_folder(&folder_id);
        cx.notify();
    }

    /// Opens the new-session page on the Worktree `group_id` is anchored to,
    /// and remembers the group so the session the page creates joins it.
    ///
    /// A group is always single-Worktree, so its Worktree is the draft's target
    /// while it is still known and its project is the fallback, the same way a
    /// folder row resolves its own target.
    pub(in crate::app) fn open_new_session_in_group(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.ui_state.sidebar.organization.group(&group_id).cloned() else {
            return;
        };
        if !self
            .workspaces
            .iter()
            .any(|(project, _)| project.id.as_str() == group.project_id)
        {
            return;
        }
        let target = vibex_core::WorkspaceId::parse(&group.workspace_id)
            .ok()
            .filter(|workspace_id| {
                self.workspaces
                    .iter()
                    .any(|(_, workspace)| workspace.id == *workspace_id)
            })
            .map(NewSessionOpenTarget::Workspace)
            .or_else(|| {
                ProjectId::parse(&group.project_id)
                    .ok()
                    .map(NewSessionOpenTarget::Project)
            });
        let Some(target) = target else {
            return;
        };
        // Opening the page clears the filing answers, so the group that owns
        // this draft is recorded after it, through the same setter the page's
        // control writes with.
        self.open_new_session(Some(target), window, cx);
        self.set_new_session_group(Some(group_id.clone()), cx);
        self.reveal_sidebar_group(&group_id);
        cx.notify();
    }

    /// The project or Worktree a folder row's new-chat action starts a session
    /// in.
    pub(in crate::app) fn new_session_target_for_folder(
        &self,
        folder_id: &str,
    ) -> Option<NewSessionOpenTarget> {
        let folder = self.ui_state.sidebar.organization.folder(folder_id)?;
        let project_id = folder.project_id.as_deref()?;
        if !self
            .workspaces
            .iter()
            .any(|(project, _)| project.id.as_str() == project_id)
        {
            return None;
        }
        folder
            .workspace_id
            .as_deref()
            .and_then(|workspace_id| vibex_core::WorkspaceId::parse(workspace_id).ok())
            .filter(|workspace_id| {
                self.workspaces
                    .iter()
                    .any(|(_, workspace)| workspace.id == *workspace_id)
            })
            .map(NewSessionOpenTarget::Workspace)
            .or_else(|| {
                ProjectId::parse(project_id)
                    .ok()
                    .map(NewSessionOpenTarget::Project)
            })
    }

    /// Opens the sidebar down to `folder_id`, the way folder creation reveals
    /// the folder it just made. A session started from a folder row has to be
    /// visible in that folder once it exists.
    pub(in crate::app) fn reveal_sidebar_folder(&mut self, folder_id: &str) {
        let Some(folder) = self
            .ui_state
            .sidebar
            .organization
            .folder(folder_id)
            .cloned()
        else {
            return;
        };
        self.ui_state
            .sidebar
            .organization
            .collapsed_folder_ids
            .remove(folder_id);
        self.reveal_sidebar_organization_ancestors(SidebarOrganizationItem::Folder(
            folder_id.to_string(),
        ));
        if let Some(project_id) = folder.project_id.as_ref() {
            self.sidebar_state.collapsed_ids.remove(project_id);
        }
        if let Some(workspace_id) = folder.workspace_id.as_ref() {
            self.ui_state
                .sidebar
                .collapsed_workspace_ids
                .remove(workspace_id);
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
    }

    /// Opens the sidebar down to `group_id`, the way a folder row's new-chat
    /// action reveals its folder. A session started from a group row has to be
    /// visible inside that group once it exists.
    pub(in crate::app) fn reveal_sidebar_group(&mut self, group_id: &str) {
        let Some(group) = self.ui_state.sidebar.organization.group(group_id).cloned() else {
            return;
        };
        self.ui_state
            .sidebar
            .organization
            .collapsed_group_ids
            .remove(group_id);
        self.reveal_sidebar_organization_ancestors(SidebarOrganizationItem::Group(
            group_id.to_string(),
        ));
        self.sidebar_state.collapsed_ids.remove(&group.project_id);
        self.ui_state
            .sidebar
            .collapsed_workspace_ids
            .remove(&group.workspace_id);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
    }

    /// Files a session created from a folder row's new-chat action under that
    /// folder. The placement is written before the sidebar reconciles, so the
    /// session never spends a frame at the project root.
    pub(in crate::app) fn file_new_session_in_folder(&mut self, session_id: &VibexSessionId) {
        let Some(folder_id) = self.new_session_folder_id.clone() else {
            return;
        };
        let Some(session_workspace_id) = self
            .registered_session(session_id.as_str())
            .map(|session| session.workspace_id.as_str().to_string())
        else {
            return;
        };
        // A folder scoped to one Worktree only lists that Worktree's sessions,
        // so a draft that moved to another Worktree is left at the project root
        // instead of being filed where the sidebar would never show it.
        let folder_lists_the_session = self
            .ui_state
            .sidebar
            .organization
            .folder(&folder_id)
            .is_some_and(|folder| {
                folder
                    .workspace_id
                    .as_deref()
                    .is_none_or(|workspace_id| workspace_id == session_workspace_id)
            });
        if !folder_lists_the_session {
            return;
        }
        let session_projects = self.sidebar_session_projects();
        if !self.ui_state.sidebar.organization.place_into_folder(
            &SidebarOrganizationItem::Session(session_id.as_str().to_string()),
            &folder_id,
            &session_projects,
        ) {
            return;
        }
        self.ui_state
            .sidebar
            .organization
            .collapsed_folder_ids
            .remove(&folder_id);
        self.queue_ui_state();
        if let Some(runtime_id) = self.active_remote_runtime_id() {
            let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
            self.sync_focal_optimistic_organization_to_mirror(&runtime_id);
            if self
                .pending_new_session
                .as_ref()
                .is_some_and(|pending| pending.session_id == *session_id)
            {
                // The remote authority has not persisted this session yet; defer
                // `MoveItems` / `SetFolderCollapsed` until `SessionReady` so the
                // remote host does not reject the move and roll back local state.
                self.record_pending_remote_new_session_filing(
                    runtime_id,
                    authority_key,
                    session_id.clone(),
                    Some(folder_id),
                    None,
                );
                return;
            }
            self.sidebar_store.enqueue_mutation(
                &runtime_id,
                PendingRemoteSidebarMutation {
                    mutation: vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                        items: vec![vibex_core::RemoteSidebarItemRef {
                            kind: vibex_core::RemoteSidebarItemKind::Session,
                            id: session_id.as_str().to_string(),
                        }],
                        anchor: Some(vibex_core::RemoteSidebarItemRef {
                            kind: vibex_core::RemoteSidebarItemKind::Folder,
                            id: folder_id.clone(),
                        }),
                        position: vibex_core::RemoteSidebarDropPosition::Into,
                        project_id: None,
                    },
                    authority_key: authority_key.clone(),
                    local_created_folder_id: None,
                    local_created_group_id: None,
                    local_enqueued_message_id: None,
                },
            );
            self.sidebar_store.enqueue_mutation(
                &runtime_id,
                PendingRemoteSidebarMutation {
                    mutation: vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed {
                        folder_id,
                        collapsed: false,
                    },
                    authority_key,
                    local_created_folder_id: None,
                    local_created_group_id: None,
                    local_enqueued_message_id: None,
                },
            );
        }
    }

    /// Files a session created from a group row's new-chat action — or from
    /// the page's filing control aimed at a group — into that group. The join
    /// is written before the sidebar reconciles, so the session never spends a
    /// frame at the project root.
    pub(in crate::app) fn file_new_session_in_group(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(group_id) = self.new_session_group_id.clone() else {
            return;
        };
        // A group that was dissolved while the draft was open has nothing to
        // join; the session stays where the sidebar would naturally place it.
        if self
            .ui_state
            .sidebar
            .organization
            .group(&group_id)
            .is_none()
        {
            return;
        }
        // The join enforces the group's own Worktree, so a draft that moved to
        // another Worktree simply does not join. The shared menu path also
        // syncs the group's workspace and reveals the row.
        self.add_sessions_to_group_from_menu(
            &group_id,
            std::slice::from_ref(&session_id.as_str().to_string()),
            cx,
        );
    }

    /// Opens the new-session page from an empty pane's "New chat here".
    ///
    /// The draft targets the pane's own place: a group pane starts in the
    /// group's Worktree and joins the group, exactly like the group row's
    /// new-chat action. An ad-hoc pane has no Worktree of its own, so it
    /// starts in the Worktree of the session beside it
    /// ([`PaneLayout::draft_anchor_session`]) — the split holds Worktrees and
    /// projects side by side, so that is what "here" means. The session the
    /// draft creates lands in this pane either way.
    pub(in crate::app) fn open_new_session_in_pane(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .pane_layout(host)
            .is_some_and(|layout| layout.tree.contains_pane(pane_id))
        {
            return;
        }
        match host {
            PaneHostKey::Group(group_id) => {
                self.open_new_session_in_group(group_id.clone(), window, cx);
                if self.new_session_group_id.as_deref() != Some(group_id.as_str()) {
                    return;
                }
            }
            PaneHostKey::AdHoc => {
                let target = self
                    .ad_hoc_pane_layout
                    .as_ref()
                    .and_then(|layout| layout.draft_anchor_session(pane_id))
                    .and_then(|anchor| self.registered_session(&anchor))
                    .map(|session| {
                        let workspace_known = self
                            .workspaces
                            .iter()
                            .any(|(_, workspace)| workspace.id == session.workspace_id);
                        if workspace_known {
                            NewSessionOpenTarget::Workspace(session.workspace_id.clone())
                        } else {
                            NewSessionOpenTarget::Project(session.project_id.clone())
                        }
                    });
                self.open_new_session(target, window, cx);
            }
        }
        self.new_session_pane_target = Some((host.clone(), pane_id.to_string()));
        cx.notify();
    }

    /// Puts a session created from a pane's "New chat here" into that pane.
    ///
    /// The pane may have gone while the draft was open — the split was merged
    /// or dissolved, or the group lost it — and then the session simply stays
    /// where the sidebar places it. A group pane only takes a session that
    /// joined the group: a draft moved to another Worktree did not.
    pub(in crate::app) fn place_new_session_in_pane(&mut self, session_id: &VibexSessionId) {
        let Some((host, pane_id)) = self.new_session_pane_target.take() else {
            return;
        };
        let admissible = match &host {
            PaneHostKey::Group(group_id) => self
                .ui_state
                .sidebar
                .organization
                .group(group_id)
                .is_some_and(|group| group.contains(session_id.as_str())),
            PaneHostKey::AdHoc => self.session_can_join_ad_hoc_split(session_id.as_str()),
        };
        if !admissible {
            return;
        }
        let placed = self.pane_layout_mut(&host).is_some_and(|layout| {
            layout.tree.contains_pane(&pane_id)
                && layout.add_session_to_pane(&pane_id, session_id.as_str())
        });
        if placed {
            self.commit_pane_layout_change(&host);
        }
    }

    pub(in crate::app) fn probe_new_session_eligibility(
        &mut self,
        ticket: NewSessionProjectTicket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_eligibility_task = None;
        let Some(backend) = self.backend.clone() else {
            self.new_session_eligibility_error = Some("backend_unavailable".into());
            return;
        };
        if !backend
            .capabilities()
            .git
            .supports(BackendOperation::GitWorktreeRead)
        {
            self.new_session_eligibility_error = Some("worktree_read_unsupported".into());
            return;
        }
        self.new_session_eligibility_error = None;
        let workspace_id = ticket.origin_workspace_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.git().git_worktree_eligibility(workspace_id).await
        });
        self.new_session_eligibility_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx| {
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    if this.new_session_workspace.ticket().as_ref() != Some(&ticket) {
                        return;
                    }
                    this.new_session_eligibility_task = None;
                    match outcome {
                        Ok(Ok(eligibility)) => {
                            if this
                                .new_session_workspace
                                .apply_eligibility(&ticket, eligibility)
                            {
                                this.new_session_eligibility_error = None;
                                this.sync_new_session_worktree_inputs(window, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            this.new_session_eligibility_error = Some(error.code);
                        }
                        Err(error) => {
                            this.new_session_eligibility_error =
                                Some(format!("worktree_probe_failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn sync_new_session_worktree_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.new_session_workspace.worktree_name.clone();
        let path = self.new_session_workspace.worktree_path.clone();
        self.new_session_worktree_input_syncing = true;
        self.new_session_worktree_name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.new_session_worktree_path_input
            .update(cx, |input, cx| input.set_value(path, window, cx));
        self.new_session_worktree_input_syncing = false;
    }

    pub(in crate::app) fn refresh_new_session_worktree_suggestions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = self.new_session_prompt_title(cx);
        self.new_session_workspace
            .refresh_auto_values(prompt_title.as_deref());
        self.sync_new_session_worktree_inputs(window, cx);
    }

    pub(in crate::app) fn select_new_session_worktree(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_session_workspace.select_new_worktree() {
            self.new_session_error = None;
            self.sync_new_session_worktree_inputs(window, cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn set_new_session_base_ref(
        &mut self,
        base_ref: String,
        cx: &mut Context<Self>,
    ) {
        if self.new_session_workspace.set_base_ref(base_ref) {
            self.new_session_error = None;
            cx.notify();
        }
    }

    pub(in crate::app) fn restore_new_session_worktree_auto_values(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = self.new_session_prompt_title(cx);
        self.new_session_workspace
            .restore_auto_values(prompt_title.as_deref());
        self.sync_new_session_worktree_inputs(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn set_new_session_default_worktree(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.new_session_workspace.project_id.clone() else {
            return;
        };
        if enabled {
            self.ui_state.sidebar.project_location_preferences.insert(
                project_id.as_str().to_string(),
                NewSessionLocation::NewWorktree,
            );
            self.new_session_workspace.preference = NewSessionLocation::NewWorktree;
        } else {
            self.ui_state
                .sidebar
                .project_location_preferences
                .remove(project_id.as_str());
            self.new_session_workspace.preference = NewSessionLocation::CurrentCheckout;
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetProjectNewSessionLocation {
                project_id: project_id.as_str().to_string(),
                location: if enabled {
                    vibex_core::RemoteSidebarNewSessionLocation::NewWorktree
                } else {
                    vibex_core::RemoteSidebarNewSessionLocation::CurrentCheckout
                },
            },
            cx,
        );
        cx.notify();
    }

    /// Keeps the transport choice honest when the Agent changes.
    ///
    /// The switch disables the terminal option for an Agent this release cannot
    /// run in a terminal, but a disabled control does not undo a choice already
    /// made: a reader who picked terminal mode for Claude and then switched to an
    /// Agent without one would submit a terminal creation and be told the Agent
    /// is unsupported. Falling back to the interface mode is what the reader
    /// meant — the page no longer offers them a terminal at all.
    pub(in crate::app) fn reconcile_new_session_transport(&mut self, agent_id: Option<&AgentId>) {
        let remembered = self
            .ui_state
            .session
            .remembered_new_session_transport(agent_id);
        let effective = effective_new_session_transport(remembered, agent_id);
        if effective != NewSessionTransport::Terminal {
            if self.ui_state.session.new_session_transport.is_terminal() {
                self.ui_state.session.new_session_transport = NewSessionTransport::Acp;
                self.queue_ui_state();
            }
            return;
        }
        if self.ui_state.session.new_session_transport != effective {
            self.ui_state.session.new_session_transport = effective;
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn choose_new_session_runtime(
        &mut self,
        selection: SessionRuntimeSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A draft that names a collaborator tunes that collaborator. Taking the
        // page's branch instead would repoint the page's Agent at the choice —
        // the very overwrite the chip exists to avoid — and leave the chip
        // showing a configuration nobody asked for.
        if let Some(agent_id) = self
            .delegation_subject_for(ComposerTarget::NewSession, cx)
            .and_then(|mention| mention.agent_id)
        {
            self.clear_runtime_provider_keyboard_selection();
            self.runtime_choice_menu_open = None;
            self.new_session_runtime_menu_auth_source = None;
            self.begin_runtime_menu_close(window, cx);
            self.record_runtime_selection_use(&selection);
            self.apply_delegation_chip_selection_for(
                ComposerTarget::NewSession,
                &agent_id,
                &selection,
                window,
                cx,
            );
            self.new_session_error = None;
            return;
        }
        // The runtime cascade is the page's main way to change Agent, so a
        // choice made here is the one that most needs the sentence's mark to
        // cross rather than blink: the same cut the chips start, from the Agent
        // the page was already wearing.
        let previous = self.new_session_agent_id.clone();
        self.new_session_agent_id = Some(selection.agent_id.clone());
        self.reconcile_new_session_transport(Some(&selection.agent_id));
        self.begin_new_session_logo_swap(previous.as_ref(), &selection.agent_id, cx);
        self.sync_home_arena_agent(cx);
        self.clear_runtime_provider_keyboard_selection();
        self.runtime_choice_menu_open = None;
        self.new_session_runtime_menu_auth_source = None;
        self.begin_runtime_menu_close(window, cx);
        self.set_new_session_runtime_selection(Some(selection.clone()));
        self.record_runtime_selection_use(&selection);
        self.remember_runtime_selection(&selection);
        self.new_session_error = None;
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        cx.notify();
    }

    pub(in crate::app) fn set_runtime_feature_value(
        &mut self,
        target: RuntimeFeatureTarget,
        feature_id: &str,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let target_session_id = matches!(target, RuntimeFeatureTarget::ActiveSession)
            .then(|| {
                self.composer_runtime_menu_session_id
                    .clone()
                    .or_else(|| self.view_session_id.clone())
                    .or_else(|| self.selected_session_id.clone())
            })
            .flatten();
        let apply = |this: &mut Self, cx: &mut Context<Self>| {
            let blocked = match target {
                RuntimeFeatureTarget::NewSession => this.agent_action_pending,
                RuntimeFeatureTarget::ActiveSession => this.active_runtime_controls_pending(),
            };
            if blocked {
                return;
            }
            let selection = match target {
                RuntimeFeatureTarget::NewSession => this.new_session_runtime_selection.clone(),
                RuntimeFeatureTarget::ActiveSession => this.view_runtime_selection(),
            };
            let (Some(catalog), Some(selection)) = (this.runtime_catalog.as_ref(), selection)
            else {
                return;
            };
            let Some(feature) = runtime_feature_for_selection(catalog, &selection, feature_id)
            else {
                return;
            };
            if !feature.accepts_value(&value) {
                return;
            }
            this.runtime_choice_menu_open = None;
            let mut next = selection;
            next.config_values.insert(feature.id.clone(), value);
            match target {
                RuntimeFeatureTarget::NewSession => {
                    // A draft that names a collaborator tunes that collaborator, so
                    // the value belongs on its chip rather than on the page. The
                    // write needs a window this callback does not own, so it is
                    // recorded and applied by the next frame.
                    if let Some(agent_id) = this
                        .delegation_subject_for(ComposerTarget::NewSession, cx)
                        .and_then(|mention| mention.agent_id)
                    {
                        this.pending_new_session_chip_selection = Some((agent_id, next.clone()));
                        this.new_session_error = None;
                        cx.notify();
                        return;
                    }
                    this.set_new_session_runtime_selection(Some(next.clone()));
                    this.remember_runtime_selection(&next);
                    this.new_session_error = None;
                    this.refresh_active_suggestions(ComposerTarget::NewSession, cx);
                    cx.notify();
                }
                RuntimeFeatureTarget::ActiveSession => {
                    this.request_runtime_selection(next, false, cx);
                }
            }
        };
        if matches!(target, RuntimeFeatureTarget::ActiveSession) {
            self.with_session_view_for_render(target_session_id.as_ref(), |this| apply(this, cx));
        } else {
            apply(self, cx);
        }
    }

    pub(in crate::app) fn prompt_runtime_feature_value(
        &mut self,
        target: RuntimeFeatureTarget,
        feature: SessionRuntimeFeature,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_session_id = matches!(target, RuntimeFeatureTarget::ActiveSession)
            .then(|| {
                self.composer_runtime_menu_session_id
                    .clone()
                    .or_else(|| self.view_session_id.clone())
                    .or_else(|| self.selected_session_id.clone())
            })
            .flatten();
        let blocked = match target {
            RuntimeFeatureTarget::NewSession => self.agent_action_pending,
            RuntimeFeatureTarget::ActiveSession => self
                .with_session_view_for_render(target_session_id.as_ref(), |this| {
                    this.active_runtime_controls_pending()
                }),
        };
        if window.has_active_dialog(cx) || blocked {
            return;
        }
        let initial = feature
            .current_value
            .as_ref()
            .map(|value| value.value.clone())
            .unwrap_or_default();
        let title = feature.label.clone();
        let description = feature.description.clone();
        let feature_id = feature.id.clone();
        let cancel_label = locale::text("Cancel", "取消", "取消");
        let apply_label = locale::text("Apply", "应用", "套用");
        let entity = cx.weak_entity();
        // Keep the input outside the dialog builder. A builder is evaluated
        // again on every repaint, so an input created inside one would be
        // replaced — along with its focus handle and its text — while the user
        // types.
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.clone())
                .placeholder(title.clone())
        });
        let input_for_focus = input.clone();
        let selection_end = initial.len();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let feature_input = input.clone();
            let feature_id = feature_id.clone();
            let entity = entity.clone();
            let target_session_id = target_session_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title.clone())
                .when_some(description.clone(), |dialog, description| {
                    dialog.child(
                        v_flex()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(description),
                            )
                            .child(Input::new(&input)),
                    )
                })
                .when(description.is_none(), |dialog| {
                    dialog.child(Input::new(&input))
                })
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-runtime-feature")
                                    .secondary()
                                    .label(cancel_label),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("apply-runtime-feature")
                                    .primary()
                                    .label(apply_label),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let value = feature_input.read(cx).value().trim().to_string();
                    if value.is_empty() || value.len() > 256 {
                        return false;
                    }
                    let _ = entity.update(cx, |this, cx| {
                        if matches!(target, RuntimeFeatureTarget::ActiveSession) {
                            this.with_session_view_for_render(target_session_id.as_ref(), |this| {
                                this.set_runtime_feature_value(
                                    target,
                                    &feature_id,
                                    value.clone(),
                                    cx,
                                );
                            });
                        } else {
                            this.set_runtime_feature_value(target, &feature_id, value.clone(), cx);
                        }
                    });
                    true
                })
        });
        // The dialog's focus trap claims focus while it mounts; request the
        // field on the next frame and select the current value so typing
        // replaces it.
        window.on_next_frame(move |window, cx| {
            input_for_focus.update(cx, |input, cx| {
                input.set_selected_range(0..selection_end, cx);
                input.focus(window, cx);
            });
        });
    }

    pub(in crate::app) fn choose_new_session_agent(
        &mut self,
        agent_id: AgentId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        self.apply_new_session_agent(agent_id, cx);
        self.new_session_runtime_menu_open = false;
        self.new_session_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
        self.new_session_runtime_menu_auth_source = None;
        cx.notify();
    }

    pub(in crate::app) fn sync_home_arena_agent(&mut self, cx: &mut Context<Self>) {
        let agent = self.new_session_agent_id.as_ref().map(AgentId::as_str);
        // The arena shows the pace to beat; the persisted record lives here, so
        // it is read on the way in and never from the arena's render path.
        let best = agent
            .and_then(crate::arena::reward_key)
            .and_then(|key| self.ui_state.arena.best_time(key));
        self.home_arena
            .update(cx, |arena, cx| arena.select_agent(agent, best, cx));
    }

    /// Draft-local Agent switch shared by the new-session home chips and the
    /// provider/model Agent row, so both surfaces derive the same provider and
    /// model preference for the chosen Agent.
    pub(in crate::app) fn apply_new_session_agent(
        &mut self,
        agent_id: AgentId,
        cx: &mut Context<Self>,
    ) {
        let previous = self.new_session_agent_id.clone();
        let preferred = self.preferred_new_session_runtime_for_agent(&agent_id);
        let selection = self.runtime_catalog.as_ref().and_then(|catalog| {
            new_session_runtime_selection_for_agent(catalog, Some(&agent_id), preferred.as_ref())
        });
        self.set_new_session_runtime_selection(selection);
        self.new_session_agent_id = Some(agent_id.clone());
        self.new_session_agent_tabs_revealed = None;
        self.reconcile_new_session_transport(Some(&agent_id));
        self.begin_new_session_logo_swap(previous.as_ref(), &agent_id, cx);
        self.sync_home_arena_agent(cx);
        self.new_session_error = None;
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
    }

    /// Start the sentence's mark crossing to the Agent just chosen.
    ///
    /// The page is only drawn while a new session is being written, so a switch
    /// on a page nobody is looking at begins no animation: the mark the reader
    /// next sees is the right one, at rest, rather than the tail of a cut that
    /// played to an empty room. Choosing the Agent already chosen is not a
    /// change and gets no cut either — pressing the active chip twice must not
    /// make the mark leave and come back.
    pub(in crate::app) fn begin_new_session_logo_swap(
        &mut self,
        previous: Option<&AgentId>,
        chosen: &AgentId,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = previous.filter(|previous| *previous != chosen) else {
            self.new_session_logo_swap = None;
            return;
        };
        if !self.new_session_open || motion::reduced_motion(cx) {
            self.new_session_logo_swap = None;
            return;
        }
        let (Some(previous), Some(chosen)) =
            (self.agent_snapshot(previous), self.agent_snapshot(chosen))
        else {
            self.new_session_logo_swap = None;
            return;
        };
        self.new_session_logo_swap = Some(NewSessionLogoSwap {
            from: agent_brand_identity(&previous),
            to: agent_brand_identity(&chosen),
            started: Instant::now(),
        });
    }

    /// The Agent snapshot this catalogue entry describes, if any.
    pub(in crate::app) fn agent_snapshot(&self, agent_id: &AgentId) -> Option<AgentSnapshotEntry> {
        self.agent_snapshots
            .iter()
            .find(|agent| agent.id == *agent_id)
            .cloned()
    }

    /// Enter on the home Composer.
    ///
    /// The compact prompt sends on Enter, exactly like the create button. The
    /// expanded prompt is an editor — the fullscreen input the session
    /// Composer offers — so Enter belongs to the draft and sending stays with
    /// the button.
    pub(in crate::app) fn handle_new_session_enter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.new_session_expanded {
            self.submit_new_session(window, cx);
            return;
        }

        self.new_session_input
            .update(cx, |input, cx| input.replace("\n", window, cx));
        self.sync_inline_composer_attachments(true, cx);
        self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
        self.refresh_new_session_worktree_suggestions(window, cx);
        self.refresh_suggestions(ComposerTarget::NewSession, window, cx);
    }

    /// Creates the drafted session as a terminal-mode one.
    ///
    /// There is no optimistic row and no queued first message: a terminal
    /// session is usable the moment its PTY starts, and the reader's first
    /// prompt is typed into the Agent's own interface. The draft's text is
    /// therefore not carried into the Agent; the page says so before the button
    /// is pressed.
    pub(in crate::app) fn submit_new_terminal_session(
        &mut self,
        agent_id: &AgentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            self.new_session_error = Some("Local backend is not ready".into());
            cx.notify();
            return;
        };
        let is_remote = self.remote_client.is_some();
        let selected_workspace = self.new_session_workspace.selected_workspace().cloned();
        let origin_workspace = self
            .new_session_workspace
            .origin_workspace_id
            .as_ref()
            .and_then(|workspace_id| {
                self.workspaces
                    .iter()
                    .find(|(_, workspace)| workspace.id == *workspace_id)
                    .map(|(_, workspace)| workspace.clone())
            });
        // A worktree session is not offered in terminal mode yet: creating one
        // is a Git mutation whose progress the ACP page reports through the
        // timeline, and a terminal session has no timeline to report it in.
        if self.new_session_workspace.location == NewSessionLocation::NewWorktree
            && selected_workspace.is_none()
        {
            self.new_session_error = Some(
                "Terminal sessions run in a current checkout; create the worktree first".into(),
            );
            cx.notify();
            return;
        }
        let workspace = selected_workspace.or(origin_workspace);
        let fallback_project_root = self.new_session_workspace.project_root.clone();
        let provider_profile_id = self
            .new_session_runtime_selection
            .as_ref()
            .and_then(|selection| selection.provider_profile_id().cloned());
        // The CLI is the only thing that can act on the model the page chose:
        // Vibex is not in the conversation, so the choice has to ride the command
        // line or it is silently dropped and the Agent starts on its own default.
        let mut args = vibex_core::native_cli_model_arguments(
            agent_id,
            self.new_session_runtime_selection
                .as_ref()
                .and_then(|selection| selection.model.model_id()),
        );
        // The model is not the only choice the page makes: the effort and the
        // conversation mode are just as visible to the reader, and a CLI started
        // without them silently ignores the page. Each is only passed when the
        // Agent has a flag for it, so an unsupported option is skipped rather
        // than turned into an argument the CLI would reject.
        args.extend(vibex_core::native_cli_option_arguments(
            agent_id,
            self.new_session_runtime_selection
                .as_ref()
                .and_then(|selection| selection.reasoning_effort.as_deref()),
            self.new_session_runtime_selection
                .as_ref()
                .and_then(|selection| selection.mode_id.as_deref()),
        ));
        // The reader's own words name the session, the same way they name an
        // ACP session: the row is what they will scan for later, and a fixed
        // "<agent> terminal" makes every terminal session look identical.
        let (draft_text, draft_attachments) = self.new_session_draft_payload(cx);
        // Local attachment paths only exist on this client machine: a CLI
        // running on a remote authority cannot read them, so refuse early
        // instead of passing broken paths or silently dropping the user's files.
        if is_remote && !draft_attachments.is_empty() {
            self.new_session_error = Some(
                locale::text(
                    "Remote native terminal sessions cannot attach local files; remove attachments or switch to Vibex interface.",
                    "远程实例的原生终端会话暂不支持携带本地附件；请移除附件后重试，或切换为 Vibex 界面。",
                    "遠端執行個體的原生終端工作階段暫不支援攜帶本機附件；請移除附件後重試，或切換為 Vibex 介面。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        // The draft is also the Agent's first turn. Both CLIs take a prompt as
        // their positional argument, so passing it here is what saves the reader
        // from typing the same sentence twice — once on the page that creates
        // the session and again in the CLI it opens. It goes last, after the
        // flags, because that is where both parsers expect a positional.
        // A prompt is one argument even when the reader wrote several lines:
        // a newline is a control character and the launch rejects those, so the
        // draft is flattened to one line the same way a session title is. The
        // content survives; only the line breaks do not.
        let mut first_prompt = draft_text.split_whitespace().collect::<Vec<_>>().join(" ");
        // Attachments follow the words as paths. The CLI reads files from the
        // checkout, so a path is the only form a picture can take on a command
        // line — and naming them is what keeps a screenshot the reader pasted
        // from becoming a prompt about a picture the Agent cannot see.
        let attachment_paths = draft_attachments
            .iter()
            .filter_map(|attachment| attachment.uri.as_deref())
            .filter_map(attachment_local_path)
            .collect::<Vec<_>>();
        if !attachment_paths.is_empty() {
            if !first_prompt.is_empty() {
                first_prompt.push(' ');
            }
            first_prompt.push_str(&attachment_paths.join(" "));
        }
        let mut first_prompt_arg: Option<String> = None;
        if !first_prompt.is_empty() {
            // Deliberately not `args`: those are replayed on a restart, and the
            // prompt is this launch's turn only.
            first_prompt_arg = Some(first_prompt);
        }
        let agent_id = agent_id.clone();
        // The switches the reader saw: the terminal launch resolves them
        // the same way an ACP session does, against the Agent's defaults.
        let tools = self.new_session_tools.clone();
        self.agent_action_pending = true;
        self.new_session_error = None;
        let generation = self.session_generation;
        let authority_generation = self.authority_generation;
        let remote_disconnect_guard = self
            .remote_client
            .as_ref()
            .map(|client| client.backend.acquire_disconnect_guard());
        let entity = cx.weak_entity();
        // Starting a terminal session launches a PTY and writes the session
        // row; both are blocking work, so the request runs on the Tokio runtime
        // and only its answer returns here.
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let _remote_disconnect_guard = remote_disconnect_guard;
            let workspace_was_temporary = workspace.is_none();
            let (workspace_root, workspace_mode) = match workspace {
                Some(workspace) => (workspace.root_path, workspace.mode),
                None if !is_remote && !fallback_project_root.trim().is_empty() => {
                    (fallback_project_root, WorkspaceMode::CurrentCheckout)
                }
                // A temporary session has no published workspace, so the
                // authority creates the root on the machine that runs the Agent.
                None => (
                    backend.workspace().ensure_temporary_session_root().await?,
                    WorkspaceMode::CurrentCheckout,
                ),
            };
            let request = vibex_core::CreateTerminalSessionRequest {
                session_id: None,
                agent_id,
                workspace_root,
                workspace_mode,
                title: Some(draft_text),
                safety: None,
                args,
                first_prompt: first_prompt_arg,
                provider_profile_id,
                tools,
                rows: 24,
                cols: 100,
            };
            let session = backend
                .agent()
                .create_terminal_session(MutationRequest::new(request).with_idempotency_key(
                    format!("gpui:new-session:terminal:{}", unix_timestamp_ms()),
                ))
                .await?;
            let workspaces = if workspace_was_temporary {
                list_workspace_records(&backend).await
            } else {
                None
            };
            Ok((session, workspaces))
        });
        self.agent_action_task = Some(cx.spawn_in(window, async move |_, cx| {
            let created = runner.await.unwrap_or_else(|_| {
                Err(vibex_backend::BackendError::failed(
                    "terminal_session_create_cancelled",
                    "the runtime stopped before the terminal session started",
                ))
            });
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                this.agent_action_pending = false;
                this.agent_action_task = None;
                if this.session_generation != generation {
                    return;
                }
                match created {
                    Ok((session, workspaces)) => {
                        if let Some(workspaces) = workspaces {
                            let workspaces_changed = this.workspaces != workspaces;
                            this.workspaces = workspaces;
                            if workspaces_changed {
                                this.notify_forge_hub_workspaces_changed(cx);
                            }
                        }
                        let session_id = session.id.clone();
                        this.home_arena.update(cx, |arena, cx| arena.close(cx));
                        this.new_session_open = false;
                        this.delegated_sessions.remove(session_id.as_str());
                        this.upsert_session_snapshot(session);
                        this.file_new_session_in_folder(&session_id);
                        this.drain_remote_sidebar_mutations(cx);
                        this.file_new_session_in_group(&session_id, cx);
                        this.place_new_session_in_pane(&session_id);
                        this.reconcile_sidebar_state();
                        this.selected_session_id = Some(session_id.clone());
                        this.sync_session_group_focus(&session_id);
                        this.sync_selected_session_workspace_scope(cx);
                        this.clear_submitted_new_session_draft(window, cx);
                        this.publish_sidebar_invalidation();
                        this.queue_ui_state();
                    }
                    Err(error) => {
                        this.new_session_error = Some(format!("{}: {}", error.code, error.message));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn submit_new_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.new_session_open || self.agent_action_pending || self.pending_new_session.is_some()
        {
            return;
        }
        // Nothing typed and nothing attached means there is no first message to
        // create the session with, so a stray Enter on the empty prompt must not
        // open one. The create button reads the same answer and stays disabled.
        if !self.new_session_draft_has_content(cx) {
            return;
        }
        if self.new_session_input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return;
        }
        // An Agent that is still downloading has no runtime to select yet, so
        // the catalogue gate below would answer "no available Agent runtime is
        // configured" — a sentence about configuration for a wait that needs
        // none. The wait is reported for what it is, and the draft, the
        // attachments and the schedule stay in the prompt: the same button
        // works the moment the download lands.
        if self.guard_new_session_agent_download(window, cx) {
            cx.notify();
            return;
        }
        let plugin_authoring = self.new_session_plugin_authoring.clone();
        // Creation is an authority operation: the local runtime is not required
        // because the backend facade also serves a paired remote runtime.
        //
        // A draft that names a collaborator runs on that collaborator's
        // configuration, tuning included. Reading the page's own selection here
        // would start the session on the Agent the page shows while the chip the
        // reader tuned was silently ignored — the same disagreement the chip
        // work exists to remove.
        let (Some(catalog), Some(selection)) = (
            self.runtime_catalog.as_ref(),
            self.composer_runtime_selection_for(ComposerTarget::NewSession, cx),
        ) else {
            if let Some(agent) = self
                .new_session_agent_id
                .as_ref()
                .and_then(|agent_id| self.agent_snapshot(agent_id))
            {
                let effective_transport = effective_new_session_transport(
                    self.ui_state
                        .session
                        .remembered_new_session_transport(Some(&agent.id)),
                    Some(&agent.id),
                );
                if plugin_authoring.is_none()
                    && effective_transport.is_terminal()
                    && is_new_session_agent_available(&agent)
                    && vibex_core::terminal_session_support(&agent.id).is_supported()
                {
                    if self.ui_state.session.new_session_transport != effective_transport {
                        self.ui_state.session.new_session_transport = effective_transport;
                    }
                    self.ui_state.session.remember_new_session_transport(
                        Some(&agent.id),
                        NewSessionTransport::Terminal,
                    );
                    self.queue_ui_state();
                    self.submit_new_terminal_session(&agent.id, window, cx);
                    return;
                }
                if is_new_session_agent_missing_managed_runtime(&agent) {
                    self.new_session_error = Some(new_session_agent_missing_runtime_notice(&agent));
                    cx.notify();
                    return;
                }
            }
            self.new_session_error = Some("No available Agent runtime is configured".into());
            cx.notify();
            return;
        };
        if !self
            .agent_snapshots
            .iter()
            .any(|agent| is_new_session_agent_available(agent) && agent.id == selection.agent_id)
        {
            self.new_session_error = Some("No enabled Agent is available".into());
            cx.notify();
            return;
        }
        if !catalog_has_runtime_selection(catalog, &selection) {
            self.new_session_error =
                Some("The selected Agent runtime is no longer available".into());
            cx.notify();
            return;
        }
        self.remember_runtime_selection(&selection);
        // A terminal-mode session has no runtime binding to select, but it does
        // need the workspace it will run in, so the branch happens before any
        // ACP mutation is composed.
        //
        // The selection is re-checked rather than trusted: the transport is a
        // page-level choice and the Agent is chosen beside it, so a state left
        // over from a previous Agent must not route this submission into a
        // launch the runtime will refuse.
        if plugin_authoring.is_none() {
            let effective_transport = effective_new_session_transport(
                self.ui_state
                    .session
                    .remembered_new_session_transport(Some(&selection.agent_id)),
                Some(&selection.agent_id),
            );
            if self.ui_state.session.new_session_transport != effective_transport {
                self.ui_state.session.new_session_transport = effective_transport;
                self.queue_ui_state();
            }
            if self.ui_state.session.new_session_transport.is_terminal() {
                if vibex_core::terminal_session_support(&selection.agent_id).is_supported() {
                    self.ui_state.session.remember_new_session_transport(
                        Some(&selection.agent_id),
                        NewSessionTransport::Terminal,
                    );
                    self.queue_ui_state();
                    self.submit_new_terminal_session(&selection.agent_id, window, cx);
                    return;
                }
                self.ui_state.session.new_session_transport = NewSessionTransport::Acp;
                self.queue_ui_state();
            } else if vibex_core::terminal_session_support(&selection.agent_id).is_supported() {
                self.ui_state.session.remember_new_session_transport(
                    Some(&selection.agent_id),
                    NewSessionTransport::Acp,
                );
                self.queue_ui_state();
            }
        }
        let selected_workspace = if plugin_authoring.is_some() {
            None
        } else {
            self.new_session_workspace.selected_workspace().cloned()
        };
        let origin_workspace = if plugin_authoring.is_some() {
            None
        } else {
            self.new_session_workspace
                .origin_workspace_id
                .as_ref()
                .and_then(|workspace_id| {
                    self.workspaces
                        .iter()
                        .find(|(_, workspace)| workspace.id == *workspace_id)
                        .map(|(_, workspace)| workspace.clone())
                })
        };
        let create_worktree = plugin_authoring.is_none()
            && self.new_session_workspace.location == NewSessionLocation::NewWorktree
            && selected_workspace.is_none();
        let worktree_mutation = if create_worktree {
            let Some(backend) = self.backend.as_ref() else {
                self.new_session_error = Some("Local backend is not ready".into());
                cx.notify();
                return;
            };
            if !backend
                .capabilities()
                .git
                .supports(BackendOperation::GitWorktreeCreate)
            {
                self.new_session_error = Some("worktree_create_unsupported".into());
                cx.notify();
                return;
            }
            let payload = match self.new_session_workspace.worktree_create_request() {
                Ok(payload) => payload,
                Err(code) => {
                    self.new_session_error = Some(code.into());
                    cx.notify();
                    return;
                }
            };
            let mut request = MutationRequest::new(payload).with_idempotency_key(
                self.new_session_workspace
                    .submission
                    .idempotency_key
                    .clone(),
            );
            if let Some(revision) = self.new_session_workspace.expected_revision() {
                request = request.with_expected_revision(revision.to_string());
            }
            Some(request)
        } else {
            None
        };
        let scheduled_at_ms = match self
            .new_session_schedule
            .map(|schedule| schedule.deadline(unix_timestamp_ms()))
            .transpose()
        {
            Ok(at_ms) => at_ms,
            Err(error) => {
                self.new_session_error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let draft = SubmittedNewSessionDraft {
            content: self.new_session_input.read(cx).content(),
            attachments: self.new_session_attachments.clone(),
            command_entry: self.new_session_command_entry.clone(),
            schedule: self.new_session_schedule,
            plugin_authoring: plugin_authoring.clone(),
        };
        let mentions = composer_mentions(self.new_session_input.read(cx).tokens());
        let (text, attachments) = self.new_session_draft_payload(cx);
        self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
        // Only a command picked from the Composer menu executes on send. A
        // typed `/…` that no selection armed stays the reader's own prose and
        // is sent as an ordinary first message.
        let command_invocation =
            resolve_composer_command_invocation(&text, self.new_session_command_entry.as_ref());
        let title = session_title_from_first_message(&text, &attachments);
        let has_initial_message =
            scheduled_at_ms.is_none() && (!text.trim().is_empty() || !attachments.is_empty());
        // Read once, before any mutation: the page may repaint between now and
        // the authoritative answer, and the request has to describe the
        // switches the reader saw when they pressed send.
        let session_tools = self.new_session_tools.clone();
        let deferred_creation = scheduled_at_ms.is_some() || command_invocation.is_none();
        let optimistic_submitted_at_ms = unix_timestamp_ms();
        let optimistic_session_id = VibexSessionId::new();
        let (initial_turn_interrupt_tx, initial_turn_interrupt_rx) = watch::channel(false);
        let optimistic_workspace = selected_workspace
            .as_ref()
            .or(origin_workspace.as_ref())
            .cloned();
        let optimistic_session = AgentSession {
            id: optimistic_session_id.clone(),
            title: title
                .clone()
                .unwrap_or_else(|| agent_session_fallback_title(&selection.agent_id)),
            project_id: optimistic_workspace
                .as_ref()
                .map(|workspace| workspace.project_id.clone())
                .or_else(|| self.new_session_workspace.project_id.clone())
                .unwrap_or_default(),
            workspace_id: optimistic_workspace
                .as_ref()
                .map(|workspace| workspace.id.clone())
                .or_else(|| self.new_session_workspace.origin_workspace_id.clone())
                .unwrap_or_default(),
            workspace_root: plugin_authoring
                .as_ref()
                .map(|draft| draft.target_dir_display.clone())
                .or_else(|| {
                    optimistic_workspace
                        .as_ref()
                        .map(|workspace| workspace.root_path.clone())
                })
                .unwrap_or_else(|| self.new_session_workspace.project_root.clone()),
            workspace_mode: optimistic_workspace
                .as_ref()
                .map(|workspace| workspace.mode)
                .unwrap_or(if create_worktree {
                    WorkspaceMode::VibexWorktree
                } else {
                    WorkspaceMode::CurrentCheckout
                }),
            agent_id: selection.agent_id.clone(),
            state: AgentSessionState::Initializing,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: optimistic_submitted_at_ms,
            updated_at_ms: optimistic_submitted_at_ms,
            last_message_at_ms: optimistic_submitted_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: session_tools.clone(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        if optimistic_session.title != agent_session_fallback_title(&selection.agent_id) {
            self.pending_new_session_titles.insert(
                optimistic_session_id.as_str().to_string(),
                optimistic_session.title.clone(),
            );
        }
        // The key the first message will be submitted under, minted here so the
        // projection and the durable submission it stands for share one
        // identity: the failure row is recovered by this key, and a later send
        // in the same session cannot adopt it.
        let initial_message_idempotency_key = has_initial_message.then(|| {
            format!(
                "gpui:new-session:{}:{}",
                optimistic_session_id.as_str(),
                optimistic_submitted_at_ms
            )
        });
        let optimistic_message =
            initial_message_idempotency_key
                .clone()
                .map(|message_idempotency_key| OptimisticUserMessage {
                    mentions: mentions.clone(),
                    session_id: optimistic_session_id.clone(),
                    message_idempotency_key: Some(message_idempotency_key),
                    item_id: TimelineItemId::new(),
                    after_sequence: 0,
                    submitted_at_ms: optimistic_submitted_at_ms,
                    text: text.clone(),
                    attachments: attachments.clone(),
                    provenance: vibex_core::MessageProvenance::HumanInput,
                });
        self.new_session_workspace.begin_submission();
        self.new_session_error = None;
        self.clear_new_session_message_draft(window, cx);
        if plugin_authoring.is_some() {
            self.new_session_plugin_authoring = None;
            self.sync_new_session_input_placeholder(window, cx);
        }
        self.clear_suggestions();
        let generation = self.open_pending_new_session(
            optimistic_session,
            selection.clone(),
            optimistic_message,
            has_initial_message,
            initial_turn_interrupt_tx,
            cx,
        );
        // The first message is a durable submission like any other, so its
        // outcome is observed the same way. Without the locator a refused first
        // message produced no composer row at all: the session opened on an
        // empty transcript and the only account of the failure was a
        // notification that could not hand the text back.
        //
        // A command picked from the Composer menu is not a submission: it
        // executes against the session and mints no durable row, so asking the
        // authority for one would poll a key that never exists.
        if command_invocation.is_none()
            && let Some(message_idempotency_key) = initial_message_idempotency_key.clone()
        {
            self.composer_submission_locators
                .push(ComposerSubmissionLocator {
                    session_id: optimistic_session_id.clone(),
                    message_idempotency_key,
                });
            self.start_submission_poll(window, cx);
        }
        if let Some(at_ms) = scheduled_at_ms {
            self.composer_queue_serial = self.composer_queue_serial.saturating_add(1).max(1);
            let queued_message = ComposerQueueMessage {
                id: self.composer_queue_serial,
                session_id: optimistic_session_id.clone(),
                desired_runtime: selection.clone(),
                text: text.clone(),
                attachments: attachments.clone(),
                command_invocation: command_invocation.clone(),
                scheduled_at_ms: Some(at_ms),
                mentions: mentions.clone(),
                dispatch_key: mint_composer_queue_dispatch_key(),
            };
            self.composer_queue.push(queued_message);
            // For remote authorities, wait until `create_session` succeeds
            // (`NewSessionCreateSignal::SessionReady`) before sending
            // `EnqueueScheduledSend`, because the remote host rejects scheduled
            // sends for sessions that do not exist yet.
            self.start_message_schedule_timer(window, cx);
            self.publish_sidebar_invalidation();
            // The session was opened for this message, so the message is what
            // names it until the send actually happens.
            self.composer_queue_changed();
        }
        let pending_session_id = optimistic_session_id.clone();
        let backend = self.backend.clone();
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let authority_generation = self.authority_generation;
        let remote_disconnect_guard = self
            .remote_client
            .as_ref()
            .map(|client| client.backend.acquire_disconnect_guard());
        let initial_optimistic_submit_key = initial_message_idempotency_key.clone();
        let submission_message_idempotency_key = initial_message_idempotency_key;
        let plugin_authoring_submitted = plugin_authoring.is_some();
        let plugin_authoring_is_theme = plugin_authoring.as_ref().is_some_and(|authoring| {
            authoring.template == vibex_core::PluginStarterTemplate::Theme
        });
        if let Some(authoring) = plugin_authoring.as_ref() {
            self.begin_live_theme_authoring(optimistic_session_id.clone(), authoring);
        }
        let (created_tx, mut created_rx) = mpsc::unbounded_channel();
        let runner = Self::spawn_new_session_creation_runner(
            NewSessionCreationRunnerParams {
                backend,
                remote_disconnect_guard,
                plugin_authoring,
                plugin_authoring_submitted,
                selected_workspace,
                origin_workspace,
                worktree_mutation,
                selection,
                session_tools,
                deferred_creation,
                has_initial_message,
                text,
                attachments,
                mentions,
                command_invocation,
                submission_message_idempotency_key,
                optimistic_session_id,
                created_tx,
                initial_turn_interrupt_rx,
            },
            cx,
        );
        let mut initial_turn_generation = self.session_turn_generation(&pending_session_id);
        cx.spawn_in(window, async move |entity: WeakEntity<Self>, cx| {
            let mut created_session_id = None;
            let mut turn_generation = None;
            let mut initial_turn_interrupt_settled = false;
            while let Some(signal) = created_rx.recv().await {
                match signal {
                    NewSessionCreateSignal::PluginAuthoringReady {
                        plugin_id,
                        directory,
                    } => {
                        let _ = entity.update_in(cx, |this, _window, cx| {
                            if this.authority_generation != authority_generation {
                                return;
                            }
                            this.on_live_theme_authoring_scaffold_ready(
                                &pending_session_id,
                                plugin_id,
                                directory,
                                cx,
                            );
                        });
                    }
                    NewSessionCreateSignal::WorkspaceReady(workspace) => {
                        let _ = entity.update_in(cx, |this, _window, cx| {
                            if this.authority_generation != authority_generation {
                                return;
                            }
                            this.new_session_workspace
                                .mark_workspace_ready(workspace.clone());
                            this.update_pending_new_session_workspace(&workspace);
                            if let Some(project) =
                                this.new_session_workspace.project_id.as_ref().and_then(
                                    |project_id| {
                                        this.workspaces
                                            .iter()
                                            .find(|(project, _)| project.id == *project_id)
                                            .map(|(project, _)| project.clone())
                                    },
                                )
                            {
                                this.workspaces
                                    .retain(|(_, current)| current.id != workspace.id);
                                this.workspaces.push((project, workspace.clone()));
                            }
                            this.activate_workspace(workspace, cx);
                            this.reconcile_sidebar_state();
                            this.refresh_workspace_contexts(cx);
                            this.notify_forge_hub_workspaces_changed(cx);
                            cx.notify();
                        });
                    }
                    NewSessionCreateSignal::SessionReady(
                        session,
                        workspaces,
                        has_initial_message,
                    ) => {
                        let update = entity.update_in(cx, |this, window, cx| {
                            if this.authority_generation != authority_generation {
                                return None;
                            }
                            if let Some(workspaces) = workspaces {
                                let workspaces_changed = this.workspaces != workspaces;
                                this.workspaces = workspaces;
                                if workspaces_changed {
                                    this.notify_forge_hub_workspaces_changed(cx);
                                }
                            }
                            if plugin_authoring_submitted {
                                this.management_view.update(cx, |management, cx| {
                                    management
                                        .notify_plugin_authored(!plugin_authoring_is_theme, cx);
                                });
                            }
                            let session_id = session.id.clone();
                            if this
                                .pending_new_session
                                .as_ref()
                                .is_some_and(|pending| pending.session_id == session_id)
                            {
                                this.pending_new_session = None;
                            }
                            this.upsert_session_snapshot(session);
                            this.sync_unsynced_remote_composer_queue_messages(cx);
                            this.flush_pending_remote_new_session_filings(
                                &pending_session_id,
                                &session_id,
                                cx,
                            );
                            let initial_turn_interrupted = this
                                .pending_initial_turn_interrupts
                                .get(session_id.as_str())
                                .is_some_and(|interrupt| *interrupt.borrow());
                            let session_turn_generation =
                                if has_initial_message && !initial_turn_interrupted {
                                    this.set_session_turn_pending(&session_id, true);
                                    this.begin_session_turn_generation(&session_id)
                                } else {
                                    this.session_turn_generation(&session_id)
                                };
                            this.reconcile_sidebar_state();
                            this.publish_sidebar_invalidation();
                            let created_session_id = session_id.clone();
                            // The conversation opened the moment the draft was
                            // submitted, so this acknowledgment only has to
                            // reconcile a page the reader is still on. Someone
                            // who navigated away — the New Session home keeps
                            // this session selected on purpose — has already
                            // chosen where to look, and a creation finishing in
                            // the background must not take that page back.
                            let still_watching = new_session_acknowledgment_may_navigate(
                                this.session_generation == generation,
                                this.selected_session_id.as_ref(),
                                &session_id,
                                this.new_session_open,
                                &this.ui_state.workbench.active_tab,
                            );
                            let turn_generation = if still_watching {
                                this.new_session_workspace
                                    .mark_stage(if has_initial_message {
                                        NewSessionSubmissionStage::SendingPrompt
                                    } else {
                                        NewSessionSubmissionStage::StartingAgent
                                    });
                                this.select_session_with_history(session_id.clone(), false, cx);
                                if has_initial_message {
                                    this.rebuild_timeline_sizes();
                                    Some(this.session_generation)
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            // A user may have already opened and started a fresh draft while
                            // this request was in flight. Do not erase that draft when the
                            // earlier creation becomes authoritative.
                            if !this.new_session_open {
                                this.clear_submitted_new_session_draft(window, cx);
                            }
                            this.refresh_workspace_contexts(cx);
                            cx.notify();
                            Some((created_session_id, turn_generation, session_turn_generation))
                        });
                        if let Ok(Some((session_id, generation, session_turn_generation))) = update
                        {
                            created_session_id = Some(session_id);
                            turn_generation = generation;
                            initial_turn_generation = session_turn_generation;
                        }
                    }
                    NewSessionCreateSignal::InitialTurnInterruptSettled(session_id) => {
                        initial_turn_interrupt_settled = true;
                        let _ = entity.update_in(cx, |this, _window, cx| {
                            this.pending_initial_turn_interrupts
                                .remove(session_id.as_str());
                            if this
                                .pending_initial_turn_interrupt_locks
                                .remove(session_id.as_str())
                            {
                                this.release_initial_turn_interrupt_lock(true);
                            }
                            if this.session_turn_generation(&session_id) == initial_turn_generation
                            {
                                this.set_session_turn_pending(&session_id, false);
                            }
                            cx.notify();
                        });
                    }
                }
            }
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                let cleanup_session_id = created_session_id.as_ref().unwrap_or(&pending_session_id);
                let _ = this
                    .pending_initial_turn_interrupts
                    .remove(cleanup_session_id.as_str());
                let held_initial_turn_interrupt_lock = this
                    .pending_initial_turn_interrupt_locks
                    .remove(cleanup_session_id.as_str());
                this.release_initial_turn_interrupt_lock(held_initial_turn_interrupt_lock);
                let turn_is_current =
                    this.session_turn_generation(cleanup_session_id) == initial_turn_generation;
                if has_initial_message && !initial_turn_interrupt_settled && turn_is_current {
                    let session_id = cleanup_session_id;
                    this.set_session_turn_pending(session_id, false);
                }
                if this.authority_generation != authority_generation {
                    if this.ui_state.sidebar.active_authority() != authority {
                        match outcome {
                            Ok(Ok((
                                session_id,
                                initial_message_sent,
                                initial_message_error,
                                _,
                            ))) => {
                                if (initial_message_sent || initial_message_error.is_some())
                                    && let Some(key) = initial_optimistic_submit_key.as_deref()
                                {
                                    this.settle_parked_optimistic_submission(
                                        &authority,
                                        &session_id,
                                        key,
                                    );
                                }
                            }
                            Ok(Err(_)) | Err(_) => {
                                if created_session_id.is_none() {
                                    this.discard_parked_optimistic_session(
                                        &authority,
                                        cleanup_session_id,
                                    );
                                }
                            }
                        }
                        return;
                    }
                    match outcome {
                        Ok(Ok((
                            session_id,
                            initial_message_sent,
                            initial_message_error,
                            refreshed_session,
                        ))) => {
                            if initial_message_sent
                                && initial_message_error.is_none()
                                && let Some(key) = initial_optimistic_submit_key.as_deref()
                            {
                                this.mark_optimistic_user_message_settled(&session_id, key);
                            }
                            let no_newer_turn_dispatched =
                                this.session_turn_generation(&session_id) == 0;
                            if has_initial_message
                                && !initial_turn_interrupt_settled
                                && no_newer_turn_dispatched
                            {
                                this.set_session_turn_pending(&session_id, false);
                            }
                            if let Some(session) = refreshed_session {
                                this.upsert_session_snapshot(session);
                                this.reconcile_sidebar_state();
                                this.publish_sidebar_invalidation();
                            }
                            if initial_message_sent
                                && this.selected_session_id.as_ref() == Some(&session_id)
                            {
                                this.refresh_selected_agent_timeline(cx);
                            }
                        }
                        Ok(Err(_)) | Err(_) => {
                            if created_session_id.is_none() {
                                this.discard_optimistic_user_messages(cleanup_session_id);
                                this.pending_new_session_titles
                                    .remove(cleanup_session_id.as_str());
                            }
                            if this.session_turn_generation(cleanup_session_id) == 0 {
                                this.set_session_turn_pending(cleanup_session_id, false);
                            }
                        }
                    }
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok((
                        session_id,
                        initial_message_sent,
                        initial_message_error,
                        refreshed_session,
                    ))) => {
                        if initial_message_sent
                            && initial_message_error.is_none()
                            && let Some(key) = initial_optimistic_submit_key.as_deref()
                        {
                            this.mark_optimistic_user_message_settled(&session_id, key);
                        }
                        if !turn_is_current {
                            this.reconcile_sidebar_state();
                            this.publish_sidebar_invalidation();
                            this.refresh_workspace_contexts(cx);
                            cx.notify();
                            return;
                        }
                        let initial_message_completed = initial_message_sent
                            && initial_message_error.is_none()
                            && !session_is_active_after_send(refreshed_session.as_ref());
                        let initial_turn_failed =
                            send_failure_ended_a_turn(None, refreshed_session.as_ref());
                        if let Some(session) = refreshed_session {
                            this.upsert_session_snapshot(session);
                        }
                        this.sync_auto_continue_for_session(&session_id, cx);
                        if initial_message_sent
                            && (turn_generation.is_some_and(|turn_generation| {
                                agent_turn_completion_is_active(
                                    this.session_generation,
                                    turn_generation,
                                    this.selected_session_id.as_ref(),
                                    &session_id,
                                )
                            }) || this.selected_session_id.as_ref() == Some(&session_id))
                        {
                            this.refresh_selected_agent_timeline(cx);
                        }
                        if let Some(error) = initial_message_error
                            && let Some(note) = initial_message_failure_note(&error)
                        {
                            // The reader may have left this session already, so
                            // the card reports it either way. A message that
                            // never became a turn left no other record, which is
                            // why that card waits to be dismissed.
                            this.queue_agent_failure_hint(&session_id, note, initial_turn_failed);
                        }
                        this.reconcile_sidebar_state();
                        this.publish_sidebar_invalidation();
                        this.refresh_workspace_contexts(cx);
                        // The steering intent is not this completion's answer
                        // either: a send-now's explicit bypass is spent by the
                        // settled queue re-evaluation, never by whatever
                        // submission happened to finish next.
                        let interrupted = this
                            .composer_queue_interrupted_session_ids
                            .remove(session_id.as_str());
                        if initial_message_completed {
                            this.on_live_theme_authoring_turn_completed(&session_id, cx);
                        }
                        if initial_message_completed || interrupted {
                            this.maybe_dispatch_next_composer_queue_message(
                                Some(&session_id),
                                if initial_message_completed {
                                    ComposerQueueDispatchBehavior::AfterCompletion
                                } else {
                                    ComposerQueueDispatchBehavior::Automatic
                                },
                                window,
                                cx,
                            );
                        }
                        // A failed or cancelled initial turn only skips this
                        // dispatch: the queue stays armed (never paused) and is
                        // re-evaluated once a later turn completes normally.
                    }
                    Ok(Err(error)) => {
                        if created_session_id.is_some() {
                            this.runtime_note_error = Some(format!(
                                "Session created; runtime initialization failed: {}",
                                error
                            ));
                            this.reconcile_sidebar_state();
                            this.refresh_workspace_contexts(cx);
                        } else {
                            this.on_live_theme_authoring_submit_failed(&pending_session_id);
                            this.fail_pending_new_session(
                                &pending_session_id,
                                generation,
                                draft.clone(),
                                NewSessionFailure {
                                    code: error.code.clone(),
                                    message: format!("{}: {}", error.code, error.message),
                                },
                                window,
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        if created_session_id.is_some() {
                            this.runtime_note_error = Some(format!(
                                "Session created; runtime initialization failed: {}",
                                error
                            ));
                            this.reconcile_sidebar_state();
                            this.refresh_workspace_contexts(cx);
                        } else {
                            this.on_live_theme_authoring_submit_failed(&pending_session_id);
                            this.fail_pending_new_session(
                                &pending_session_id,
                                generation,
                                draft,
                                NewSessionFailure {
                                    code: "new_session_task_failed".to_string(),
                                    message: format!("session creation failed: {error}"),
                                },
                                window,
                                cx,
                            );
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn spawn_new_session_creation_runner(
        params: NewSessionCreationRunnerParams,
        cx: &Context<Self>,
    ) -> NewSessionCreationTask {
        let NewSessionCreationRunnerParams {
            backend,
            remote_disconnect_guard,
            plugin_authoring,
            plugin_authoring_submitted,
            selected_workspace,
            origin_workspace,
            worktree_mutation,
            selection,
            session_tools,
            deferred_creation,
            has_initial_message,
            text,
            attachments,
            mentions,
            command_invocation,
            submission_message_idempotency_key,
            optimistic_session_id,
            created_tx,
            mut initial_turn_interrupt_rx,
        } = params;
        gpui_tokio::Tokio::spawn(cx, async move {
            let _remote_disconnect_guard = remote_disconnect_guard;
            // Every step of new-session creation is an authority operation, so
            // the flow drives the same facade a paired remote runtime fills.
            let backend = backend.ok_or_else(|| {
                vibex_backend::BackendError::offline(
                    "backend_unavailable",
                    "the authoritative runtime is unavailable for session creation",
                )
            })?;
            let (plugin_authoring_id, plugin_authoring_dir) = if let Some(authoring) =
                plugin_authoring
            {
                let (resolved_plugin_id, actual_dir) = if authoring.reuse_existing_dir {
                    let mut found_id = None;
                    if authoring.is_local
                        && let Ok(report) = backend
                            .plugin()
                            .check_local_plugin(vibex_core::PluginLocalCheckRequest {
                                directory: authoring.target_dir_display.clone(),
                            })
                            .await
                        && report.valid
                        && let Some(manifest) = report.manifest.as_ref()
                    {
                        let approved_permissions: Vec<String> =
                            manifest.capabilities.canonical_keys().into_iter().collect();
                        if let Ok(installed) = backend
                            .plugin()
                            .attach_local_plugin(MutationRequest::new(
                                vibex_core::PluginLocalAttachRequest {
                                    directory: authoring.target_dir_display.clone(),
                                    created_by_session_id: None,
                                    approved_permissions,
                                },
                            ))
                            .await
                        {
                            found_id = Some(installed.plugin_id);
                        }
                    }
                    if found_id.is_none()
                        && let Ok(installed_resp) = backend.plugin().list_installed_plugins().await
                    {
                        found_id = installed_resp
                            .plugins
                            .into_iter()
                            .find(|plugin| plugin.slug == authoring.slug)
                            .map(|plugin| plugin.plugin_id);
                    }
                    (found_id, authoring.target_dir_display.clone())
                } else {
                    let scaffolded = backend
                        .plugin()
                        .scaffold_plugin(MutationRequest::new(vibex_core::PluginScaffoldRequest {
                            template: authoring.template,
                            slug: authoring.slug.clone(),
                            name: authoring.name.clone(),
                            publisher: authoring.publisher.clone(),
                            description: derive_plugin_short_description(&text),
                            target_parent_dir: authoring.target_parent_dir.clone(),
                        }))
                        .await?;
                    (Some(scaffolded.plugin_id), scaffolded.directory)
                };
                (resolved_plugin_id, Some(actual_dir))
            } else {
                (None, None)
            };
            if plugin_authoring_submitted {
                let _ = created_tx.send(NewSessionCreateSignal::PluginAuthoringReady {
                    plugin_id: plugin_authoring_id.clone(),
                    directory: plugin_authoring_dir.clone(),
                });
            }
            let workspace = if let Some(workspace) = selected_workspace {
                Some(workspace)
            } else if let Some(request) = worktree_mutation {
                let result = backend.git().git_worktree_create(request).await?;
                let workspace = result.workspace;
                let _ = created_tx.send(NewSessionCreateSignal::WorkspaceReady(workspace.clone()));
                Some(workspace)
            } else if let Some(actual_dir) = plugin_authoring_dir
                && std::path::Path::new(&actual_dir).is_absolute()
            {
                match backend
                    .workspace()
                    .open_workspace(
                        MutationRequest::new(OpenWorkspaceRequest {
                            root_path: actual_dir,
                            mode: Some(WorkspaceMode::CurrentCheckout),
                        })
                        .with_idempotency_key(format!(
                            "plugin-authoring-open-workspace:{}",
                            optimistic_session_id.as_str()
                        )),
                    )
                    .await
                {
                    Ok(summary) => {
                        let _ = created_tx.send(NewSessionCreateSignal::WorkspaceReady(
                            summary.workspace.clone(),
                        ));
                        Some(summary.workspace)
                    }
                    Err(_) => origin_workspace,
                }
            } else {
                origin_workspace
            };
            let (workspace_root, workspace_mode) = match workspace.as_ref() {
                Some(workspace) => (workspace.root_path.clone(), workspace.mode),
                // A temporary session has no published workspace, so the
                // authority creates the root on the machine that runs the Agent.
                None => (
                    backend.workspace().ensure_temporary_session_root().await?,
                    WorkspaceMode::CurrentCheckout,
                ),
            };
            let create_request = CreateAgentSessionRequest {
                session_id: Some(optimistic_session_id.clone()),
                defer_runtime_materialization: deferred_creation,
                runtime: selection.clone(),
                workspace_root,
                workspace_mode,
                // The prompt-derived title is an optimistic presentation value.
                // The manager persists it as an unlocked automatic fallback after
                // the first user message, so a later ACP title can replace it.
                title: None,
                safety: None,
                tools: session_tools.clone(),
                side_chat_parent_session_id: None,
            };
            let recovery_session_id = optimistic_session_id.clone();
            let creation =
                backend
                    .agent()
                    .create_session(MutationRequest::new(create_request).with_idempotency_key(
                        format!("gpui:new-session:create:{}", optimistic_session_id.as_str()),
                    ))
                    .await;
            let session = match creation {
                Ok(session) => session,
                Err(error) => {
                    // The authority persists the Logical Session before runtime
                    // materialization. Surface that durable error session so
                    // the optimistic first message is never discarded when
                    // initialization fails after persistence.
                    if let Ok(session) = backend.agent().open_session(recovery_session_id).await {
                        let _ = created_tx.send(NewSessionCreateSignal::SessionReady(
                            session,
                            list_workspace_records(&backend).await,
                            has_initial_message,
                        ));
                    }
                    return Err(error);
                }
            };
            let workspaces = list_workspace_records(&backend).await;
            let session_id = session.id.clone();
            let message_backend = backend.clone();
            let initial_message_idempotency_key =
                (has_initial_message && command_invocation.is_none()).then(|| {
                    submission_message_idempotency_key
                        .clone()
                        .unwrap_or_else(|| {
                            format!(
                                "gpui:new-session:{}:{}",
                                session_id.as_str(),
                                unix_timestamp_ms()
                            )
                        })
                });
            let initial_message = if has_initial_message {
                let initial_attachments = attachments;
                let message_mentions = mentions.clone();
                let interrupt_signal_tx = created_tx.clone();
                let initial_message_idempotency_key = initial_message_idempotency_key.clone();
                Some(async move {
                    if *initial_turn_interrupt_rx.borrow() {
                        let _ = interrupt_signal_tx.send(
                            NewSessionCreateSignal::InitialTurnInterruptSettled(session_id.clone()),
                        );
                        return Err(initial_message_interrupted_error());
                    }
                    let desired_runtime = message_backend
                        .agent()
                        .runtime_selection(session_id.clone())
                        .await
                        .map(|state| state.effective)
                        .unwrap_or_else(|_| selection.clone());
                    if let Some(invocation) = command_invocation {
                        if *initial_turn_interrupt_rx.borrow() {
                            let _ = interrupt_signal_tx.send(
                                NewSessionCreateSignal::InitialTurnInterruptSettled(
                                    session_id.clone(),
                                ),
                            );
                            return Err(initial_message_interrupted_error());
                        }
                        let command = message_backend.agent().execute_agent_command(
                            MutationRequest::new(AgentCommandExecuteRequest {
                                session_id: session_id.clone(),
                                command_id: invocation.command_id,
                                trigger: invocation.trigger,
                                source_kind: invocation.source_kind,
                                command_text: invocation.command_text,
                                command_name: invocation.command_name,
                                arguments: invocation.arguments,
                                prompt_id: invocation.prompt_id,
                                attachments: initial_attachments.clone(),
                                // The newly committed session runtime is authoritative;
                                // command admission must not compare it with the draft.
                                reasoning_effort: None,
                                correlation_id: None,
                            })
                            .with_idempotency_key(format!(
                                "gpui:new-session:command:{}:{}",
                                session_id.as_str(),
                                unix_timestamp_ms()
                            )),
                        );
                        tokio::pin!(command);
                        let mut interrupt_sent = false;
                        loop {
                            tokio::select! {
                                outcome = &mut command => {
                                    break outcome.map(|_| ()).map_err(backend_error_to_vibex);
                                }
                                changed = initial_turn_interrupt_rx.changed(), if !interrupt_sent => {
                                    if changed.is_err() || !*initial_turn_interrupt_rx.borrow() {
                                        interrupt_sent = true;
                                        continue;
                                    }
                                    let mut last_error = None;
                                    for attempt in 0..5 {
                                        match message_backend
                                            .agent()
                                            .interrupt(MutationRequest::new(session_id.clone()))
                                            .await
                                        {
                                            Ok(_) => {
                                                last_error = None;
                                                break;
                                            }
                                            Err(error)
                                                if attempt < 4
                                                    && matches!(
                                                        error.code.as_str(),
                                                        "session_runtime_not_ready"
                                                            | "session_runtime_selection_missing"
                                                    ) =>
                                            {
                                                last_error = Some(error);
                                                tokio::select! {
                                                    outcome = &mut command => {
                                                        let _ = interrupt_signal_tx.send(
                                                            NewSessionCreateSignal::InitialTurnInterruptSettled(
                                                                session_id.clone(),
                                                            ),
                                                        );
                                                        return outcome
                                                            .map(|_| ())
                                                            .map_err(backend_error_to_vibex);
                                                    }
                                                    _ = tokio::time::sleep(Duration::from_millis(150)) => {}
                                                }
                                            }
                                            Err(error) => {
                                                last_error = Some(error);
                                                break;
                                            }
                                        }
                                    }
                                    let _ = interrupt_signal_tx.send(
                                        NewSessionCreateSignal::InitialTurnInterruptSettled(
                                            session_id.clone(),
                                        ),
                                    );
                                    if let Some(error) = last_error {
                                        return Err(backend_error_to_vibex(error));
                                    }
                                    interrupt_sent = true;
                                }
                            }
                        }
                    } else {
                        if *initial_turn_interrupt_rx.borrow() {
                            let _ = interrupt_signal_tx.send(
                                NewSessionCreateSignal::InitialTurnInterruptSettled(
                                    session_id.clone(),
                                ),
                            );
                            return Err(initial_message_interrupted_error());
                        }
                        let submission = message_backend.agent().send_message_with_mentions(
                            MutationRequest::new(vibex_core::HumanAgentMessageRequest {
                                mentions,
                                side_chat_parent_session_id: None,
                                plugin_authoring_id: plugin_authoring_id.clone(),
                                message: SendAgentMessageRequest {
                                    session_id: session_id.clone(),
                                    // The key the projection that opened this
                                    // session was installed under, so the
                                    // failure row that may follow can be
                                    // recovered by it.
                                    message_idempotency_key: initial_message_idempotency_key
                                        .unwrap_or_else(|| {
                                            format!(
                                                "gpui:new-session:{}:{}",
                                                session_id.as_str(),
                                                unix_timestamp_ms()
                                            )
                                        }),
                                    desired_runtime: desired_runtime.clone(),
                                    text: text.clone(),
                                    attachments: initial_attachments.clone(),
                                    reasoning_effort: desired_runtime.reasoning_effort.clone(),
                                    correlation_id: None,
                                    delivery: UserMessageDelivery::Prompt,
                                    prompt_context: None,
                                    provenance: vibex_core::MessageProvenance::HumanInput,
                                    // The draft's chips belong to the message, so
                                    // the turn's route note names the collaborator
                                    // the reader addressed. Sending an empty list
                                    // dropped that binding for every new session's
                                    // first message.
                                    mentions: message_mentions,
                                },
                            })
                            .with_idempotency_key(format!(
                                "gpui:new-session:message:{}",
                                session_id.as_str()
                            )),
                        );
                        tokio::pin!(submission);
                        let mut interrupt_sent = false;
                        loop {
                            tokio::select! {
                                outcome = &mut submission => {
                                    break outcome.map(|_| ()).map_err(backend_error_to_vibex);
                                }
                                changed = initial_turn_interrupt_rx.changed(), if !interrupt_sent => {
                                    if changed.is_err() || !*initial_turn_interrupt_rx.borrow() {
                                        interrupt_sent = true;
                                        continue;
                                    }
                                    let mut last_error = None;
                                    for attempt in 0..5 {
                                        match message_backend
                                            .agent()
                                            .interrupt(MutationRequest::new(session_id.clone()))
                                            .await
                                        {
                                            Ok(_) => {
                                                last_error = None;
                                                break;
                                            }
                                            Err(error)
                                                if attempt < 4
                                                    && matches!(
                                                        error.code.as_str(),
                                                        "session_runtime_not_ready"
                                                            | "session_runtime_selection_missing"
                                                    ) =>
                                            {
                                                last_error = Some(error);
                                                tokio::select! {
                                                    outcome = &mut submission => {
                                                        let _ = interrupt_signal_tx.send(
                                                            NewSessionCreateSignal::InitialTurnInterruptSettled(
                                                                session_id.clone(),
                                                            ),
                                                        );
                                                        return outcome
                                                            .map(|_| ())
                                                            .map_err(backend_error_to_vibex);
                                                    }
                                                    _ = tokio::time::sleep(Duration::from_millis(150)) => {}
                                                }
                                            }
                                            Err(error) => {
                                                last_error = Some(error);
                                                break;
                                            }
                                        }
                                    }
                                    let _ = interrupt_signal_tx.send(
                                        NewSessionCreateSignal::InitialTurnInterruptSettled(
                                            session_id.clone(),
                                        ),
                                    );
                                    if let Some(error) = last_error {
                                        return Err(backend_error_to_vibex(error));
                                    }
                                    interrupt_sent = true;
                                }
                            }
                        }
                    }
                })
            } else {
                None
            };
            let initial_message_error = announce_created_session_before_initial_message(
                created_tx,
                NewSessionCreateSignal::SessionReady(
                    session.clone(),
                    workspaces,
                    has_initial_message,
                ),
                initial_message,
            )
            .await;
            let refreshed_session = backend.agent().open_session(session.id.clone()).await.ok();
            let initial_message_error = match initial_message_error {
                Some(error) if is_remote_rpc_timeout_code(&error.code) => {
                    let submission = if let Some(key) = initial_message_idempotency_key {
                        backend
                            .agent()
                            .agent_message_submission(GetMessageSubmissionRequest {
                                session_id: session.id.clone(),
                                message_idempotency_key: key,
                            })
                            .await
                            .ok()
                    } else {
                        None
                    };
                    if remote_turn_timeout_is_harmless(
                        &error.code,
                        refreshed_session.as_ref(),
                        submission.as_ref(),
                    ) {
                        None
                    } else {
                        Some(error)
                    }
                }
                other => other,
            };
            Ok::<_, vibex_backend::BackendError>((
                session.id,
                has_initial_message,
                initial_message_error,
                refreshed_session,
            ))
        })
    }

    pub(in crate::app) fn clear_runtime_provider_keyboard_selection(&mut self) {
        self.runtime_provider_keyboard_selection = None;
        self.runtime_provider_reveal_selection = None;
    }

    /// Drop the provider/model query together with the popover that owned it.
    ///
    /// The query only ever filters the list that was on screen, so it must not
    /// outlive the panel: a later visit would otherwise open on a narrowed list
    /// whose term the user can no longer see or edit. The composer and the
    /// new-session home share one popover shape, so both fields are reset.
    pub(in crate::app) fn clear_runtime_provider_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer_runtime_search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_session_runtime_search
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Whether the Agent row is locked to the Agent it already has.
    ///
    /// A runtime switch in flight (or a pending new-session action) owns the
    /// selection until it settles; the other chips dim and go inert rather
    /// than queueing a second switch behind the first.
    pub(in crate::app) fn runtime_agent_row_locked(&self) -> bool {
        self.active_runtime_controls_pending() || self.action_pending_for_runtime_menu()
    }

    /// The pending flag that gates the popover the caller is rendering.
    pub(in crate::app) fn action_pending_for_runtime_menu(&self) -> bool {
        self.agent_action_pending
    }

    /// Scope the provider/model layer to starred models across every Agent, or
    /// back to the selected Agent's providers.
    pub(in crate::app) fn toggle_runtime_provider_favorites_view(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        self.runtime_provider_favorites_view = !self.runtime_provider_favorites_view;
        self.clear_runtime_provider_keyboard_selection();
        self.runtime_provider_scroll_to_selection = true;
        self.runtime_agent_row_reveal_pending = true;
        cx.notify();
    }

    /// Star/unstar one Agent + source + model triple and re-home the keyboard
    /// cursor.
    ///
    /// The star belongs to the exact source that serves the model, so two
    /// Providers advertising the same model id keep independent stars.
    pub(in crate::app) fn toggle_runtime_model_favorite(
        &mut self,
        agent_id: &AgentId,
        auth_source: &RuntimeAuthSource,
        model_key: &str,
        cx: &mut Context<Self>,
    ) {
        self.ui_state
            .composer
            .toggle_runtime_model_favorite(agent_id, auth_source, model_key);
        self.clear_runtime_provider_keyboard_selection();
        self.runtime_provider_scroll_to_selection = true;
        self.queue_ui_state();
        cx.notify();
    }

    /// Record one chosen triple for the picker's frequency ordering.
    pub(in crate::app) fn record_runtime_selection_use(
        &mut self,
        selection: &SessionRuntimeSelection,
    ) {
        self.ui_state
            .composer
            .record_runtime_selection_use(selection);
    }

    /// Hand focus back to the composer once the picker leaves.
    ///
    /// The popover owns focus while it is up, and gpui releases it on unmount
    /// without choosing a successor — without this the next keystroke goes
    /// nowhere.
    pub(in crate::app) fn return_composer_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_session_open {
            if let Some(input) = self.input_for_composer_target(ComposerTarget::NewSession) {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            return;
        }
        let target_session_id = self
            .composer_runtime_menu_session_id
            .clone()
            .or_else(|| self.view_session_id.clone());
        self.with_session_view_for_render(target_session_id.as_ref(), |this| {
            if let Some(input) = this.input_for_composer_target(ComposerTarget::Session) {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
        });
    }

    /// Start the popover's exit animation.
    ///
    /// The panel stays mounted for [`motion::MENU_OUT`] so the fade can play;
    /// the state is cleared by [`Self::finish_runtime_menu_close`]. A second
    /// call while the exit is already running is a no-op, so a stray
    /// `on_open_change(false)` cannot restart the timeline.
    ///
    /// Only a menu that is up has an exit to play. Both cascades hold their
    /// panel in the tree with `open(menu_open || closing.is_some())`, so
    /// starting the timeline for a menu that was never opened mounts the panel
    /// for the first time *inside* its own exit — and `menu_out` starts at full
    /// opacity. Choosing a run option from a sibling dropdown used to take that
    /// path, which flashed the whole Agent/provider panel beside its trigger
    /// before fading it out.
    pub(in crate::app) fn begin_runtime_menu_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.new_session_runtime_menu_open && !self.composer_runtime_menu_open {
            return;
        }
        if self.runtime_menu_closing_since.is_some() {
            return;
        }
        self.runtime_menu_closing_since = Some(Instant::now());
        self.runtime_provider_search_focus_pending = false;
        if motion::reduced_motion(cx) {
            self.finish_runtime_menu_close(window, cx);
            return;
        }
        cx.notify();
        let exit_duration = motion::MENU_OUT.total().mul_f32(motion::speed_scale());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(exit_duration).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_runtime_menu_close(window, cx);
            });
        })
        .detach();
    }

    /// Unmount the popover once the exit timeline has elapsed.
    pub(in crate::app) fn finish_runtime_menu_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_menu_closing_since.take().is_none() {
            return;
        }
        let was_mounted = self.new_session_runtime_menu_open || self.composer_runtime_menu_open;
        self.new_session_runtime_menu_open = false;
        self.composer_runtime_menu_open = false;
        self.runtime_provider_favorites_view = false;
        self.runtime_provider_scroll_to_selection = false;
        self.runtime_agent_row_reveal_pending = false;
        // Unconditional: a teardown path may have dropped the flags above
        // before the timeline reached here, and the query still has to go.
        self.clear_runtime_provider_search(window, cx);
        if was_mounted {
            self.return_composer_focus(window, cx);
        }
        self.composer_runtime_menu_session_id = None;
        cx.notify();
    }

    /// Commits one runtime choice made in a composer's cascade.
    ///
    /// `target` is which composer the choice came from. It used to be implied —
    /// always the session — which meant the new-session page's own controls
    /// wrote to the session the reader happened to have selected: opening the
    /// page and changing a provider silently moved the conversation behind it.
    pub(in crate::app) fn choose_runtime_selection(
        &mut self,
        target: ComposerTarget,
        selection: SessionRuntimeSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_session_id = (target == ComposerTarget::Session)
            .then(|| {
                self.composer_runtime_menu_session_id
                    .clone()
                    .or_else(|| self.view_session_id.clone())
                    .or_else(|| self.selected_session_id.clone())
            })
            .flatten();
        let commit = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if this.active_runtime_controls_pending() {
                return;
            }
            this.clear_runtime_provider_keyboard_selection();
            this.runtime_choice_menu_open = None;
            this.composer_runtime_menu_agent_id = None;
            this.composer_runtime_menu_auth_source = None;
            this.begin_runtime_menu_close(window, cx);
            this.record_runtime_selection_use(&selection);
            // A draft that is tuning a collaborator owns this choice: it rewrites
            // the chip the caret is on, and the composer's own runtime keeps what it
            // had. Switching the session instead would silently move the reader's
            // conversation while they were configuring somebody else's work.
            if let Some(agent_id) = this
                .delegation_subject_for(target, cx)
                .and_then(|mention| mention.agent_id)
            {
                this.apply_delegation_chip_selection_for(target, &agent_id, &selection, window, cx);
                return;
            }
            match target {
                ComposerTarget::Session => {
                    if this.selected_session_runtime_uninitialized() {
                        this.initialize_uninitialized_session_runtime(selection, cx);
                        return;
                    }
                    this.request_runtime_selection(selection, false, cx);
                }
                ComposerTarget::NewSession => {
                    this.set_new_session_runtime_selection(Some(selection.clone()));
                    this.remember_runtime_selection(&selection);
                    this.new_session_error = None;
                    this.refresh_active_suggestions(ComposerTarget::NewSession, cx);
                    cx.notify();
                }
            }
        };
        if target == ComposerTarget::Session {
            self.with_session_view_for_render(target_session_id.as_ref(), |this| {
                commit(this, window, cx);
            });
        } else {
            commit(self, window, cx);
        }
    }

    /// Writes one tuned selection into the chip the reader is editing.
    ///
    /// The chip's encoded id is the whole contract: a draft, a clipboard copy
    /// and a remote client all read the configuration from it, so the tuning
    /// travels with the mention instead of living in a side table keyed by
    /// Agent — which could only ever hold one configuration per Agent, no
    /// matter how many times the draft named it.
    /// Writes one tuned selection into the chip of one composer.
    ///
    /// Both composers carry the same kind of chip, so both write it the same
    /// way. A new-session draft that addresses a collaborator would otherwise
    /// silently discard the tuning: the page's controls accepted the choice and
    /// then reported the page's own Agent again on the next frame.
    pub(in crate::app) fn apply_delegation_chip_selection_for(
        &mut self,
        target: ComposerTarget,
        agent_id: &AgentId,
        selection: &SessionRuntimeSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.input_for_composer_target(target) else {
            return;
        };
        let reference = vibex_core::VibexUseRef::runtime_option(
            &vibex_desktop_runtime::selection_fingerprint(selection),
        );
        // The tuning rides in the chip so the controls can show it back exactly.
        // Without it a tuned chip matches no catalogue entry, and the next
        // frame would report the Agent's first entry as if the reader had
        // chosen it.
        let tuning = vibex_core::MentionTuning {
            reasoning_effort: selection.reasoning_effort.clone(),
            mode_id: selection.mode_id.clone(),
            config_values: selection.config_values.clone(),
        };
        // The chip is rewritten to the Agent the choice names, not the one it
        // used to carry. Changing the provider can move the selection to a
        // different Agent, and reusing the old id left the chip pointing at the
        // previous Agent's reference: the trigger showed the new configuration
        // while the mention still named the old collaborator.
        let next_agent_id = selection.agent_id.clone();
        let agent_labels = self.agent_snapshots.clone();
        let updates = input
            .read(cx)
            .tokens()
            .iter()
            .filter_map(|span| {
                let mention = VibexUseMention::parse(span.token().id().as_ref())?;
                if mention.kind != vibex_core::VibexUseMentionKind::Agent
                    || mention.agent_id.as_ref() != Some(agent_id)
                {
                    return None;
                }
                let next =
                    VibexUseMention::tuned_agent(&next_agent_id, &reference, None, tuning.clone());
                // The visible text names the Agent, so it moves with the id.
                // Keeping the old text would leave a chip labelled `@Claude`
                // that sends a Codex mention.
                let label = format!("@{}", runtime_agent_label(&agent_labels, &next_agent_id));
                Some((
                    span.range(),
                    InlineToken::new(next.encode(), label.clone()).with_label(label),
                ))
            })
            .collect::<Vec<_>>();
        if updates.is_empty() {
            // No chip to tune after all (the caret moved while the menu was
            // open); fall back to the composer's own runtime so the choice is
            // not dropped.
            match target {
                ComposerTarget::Session => {
                    self.request_runtime_selection(selection.clone(), false, cx)
                }
                ComposerTarget::NewSession => {
                    self.set_new_session_runtime_selection(Some(selection.clone()));
                    self.remember_runtime_selection(selection);
                    cx.notify();
                }
            }
            return;
        }
        input.update(cx, |input, cx| {
            for (range, token) in updates {
                let _ = input.replace_range_with_token(range, token, window, cx);
            }
        });
        // Remember the choice for the row that will be built next time. Without
        // this the chip carried the configuration but nothing recorded it, so the
        // next discovery fell back to the Agent's default and the row silently
        // disagreed with the chip the reader had just tuned.
        //
        // The write goes to the same preference store a session switch uses, so
        // "the last pair used" and "what the row carries" are one fact rather
        // than two that can drift.
        self.remember_runtime_selection(selection);
        self.remember_composer_draft(cx);
        cx.notify();
    }

    pub(in crate::app) fn initialize_uninitialized_session_runtime(
        &mut self,
        selection: SessionRuntimeSelection,
        cx: &mut Context<Self>,
    ) {
        // Importing a history is a local-only action, so this stays on the
        // embedded runtime: a parked one must not be asked about a session that
        // only the paired authority owns.
        let Some(session_id) = self
            .view_session_id
            .clone()
            .or_else(|| self.selected_session_id.clone())
        else {
            return;
        };
        let Some(runtime) = self.local_authority() else {
            let Some(backend) = self.backend.clone() else {
                return;
            };
            let session_key = session_id.as_str().to_string();
            if !self
                .runtime_selection_uninitialized_sessions
                .contains(&session_key)
                || self
                    .runtime_selection_initializations_in_flight
                    .contains(&session_key)
            {
                return;
            }
            self.optimistic_runtime_selections
                .insert(session_key.clone(), selection.clone());
            self.runtime_selection_initializations_in_flight
                .insert(session_key.clone());
            let generation = self.session_generation;
            let requested_session_id = session_id.clone();
            let idempotency_key = format!(
                "init_cloned_runtime_{}_{}",
                session_id.as_str(),
                unix_timestamp_ms()
            );
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .agent()
                    .set_desired_runtime(MutationRequest::new(
                        SetDesiredAgentSessionRuntimeRequest {
                            session_id,
                            idempotency_key,
                            expected_revision: 0,
                            expected_selection_revision: 0,
                            desired: selection,
                            interaction: RuntimeSelectionInteraction::Seamless,
                        },
                    ))
                    .await
            });
            cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let outcome = runner.await;
                    let _ = entity.update(cx, |this, cx| {
                        this.runtime_selection_initializations_in_flight
                            .remove(&session_key);
                        let active = this.session_generation == generation
                            && this.selected_session_id.as_ref() == Some(&requested_session_id);
                        match outcome {
                            Ok(Ok(selection_state)) => {
                                this.runtime_selection_uninitialized_sessions
                                    .remove(&session_key);
                                this.cloned_preferred_runtime_selections
                                    .remove(&session_key);
                                if active {
                                    this.apply_runtime_selection_state(
                                        &requested_session_id,
                                        selection_state,
                                        cx,
                                    );
                                }
                            }
                            Ok(Err(error)) => {
                                this.optimistic_runtime_selections.remove(&session_key);
                                if active {
                                    this.agent_error =
                                        Some(format!("{}: {}", error.code, error.message));
                                }
                            }
                            Err(error) => {
                                this.optimistic_runtime_selections.remove(&session_key);
                                if active {
                                    this.agent_error =
                                        Some(format!("runtime initialization failed: {error}"));
                                }
                            }
                        }
                        cx.notify();
                    });
                },
            )
            .detach();
            return;
        };
        let session_key = session_id.as_str().to_string();
        if !self
            .runtime_selection_uninitialized_sessions
            .contains(&session_key)
            || self
                .runtime_selection_initializations_in_flight
                .contains(&session_key)
        {
            return;
        }
        self.optimistic_runtime_selections
            .insert(session_key.clone(), selection.clone());
        self.runtime_selection_initializations_in_flight
            .insert(session_key.clone());
        let generation = self.session_generation;
        let requested_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            runtime
                .agent()
                .manager()
                .initialize_imported_session_runtime(&session_id, selection)
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.runtime_selection_initializations_in_flight
                        .remove(&session_key);
                    let active = this.session_generation == generation
                        && this.selected_session_id.as_ref() == Some(&requested_session_id);
                    match outcome {
                        Ok(Ok(session)) => {
                            this.upsert_session_snapshot(session);
                            this.reconcile_sidebar_state();
                            if active {
                                this.load_agent_session_projection(
                                    this.runtime.clone().expect("runtime should stay installed"),
                                    requested_session_id.clone(),
                                    generation,
                                    cx,
                                );
                            }
                        }
                        Ok(Err(error)) => {
                            this.optimistic_runtime_selections.remove(&session_key);
                            if active {
                                this.agent_error =
                                    Some(format!("{}: {}", error.code, error.message));
                            }
                        }
                        Err(error) => {
                            this.optimistic_runtime_selections.remove(&session_key);
                            if active {
                                this.agent_error =
                                    Some(format!("runtime initialization failed: {error}"));
                            }
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn set_composer_runtime_menu_open_for(
        &mut self,
        session_id: Option<VibexSessionId>,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open {
            let target = session_id.or_else(|| self.selected_session_id.clone());
            self.composer_runtime_menu_session_id = target.clone();
            self.with_session_view_for_render(target.as_ref(), |this| {
                this.set_composer_runtime_menu_open(true, window, cx);
            });
            return;
        }
        if session_id.is_some()
            && self.composer_runtime_menu_session_id.is_some()
            && self.composer_runtime_menu_session_id != session_id
        {
            return;
        }
        let target = self.composer_runtime_menu_session_id.clone().or(session_id);
        self.with_session_view_for_render(target.as_ref(), |this| {
            this.set_composer_runtime_menu_open(false, window, cx);
        });
    }

    pub(in crate::app) fn set_composer_runtime_menu_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !open {
            // A press that lands while the exit is already playing re-opens:
            // the popover's own toggle still reads the panel as open during
            // the timeline, so without this the press would be swallowed.
            if std::mem::take(&mut self.runtime_menu_trigger_press_was_open) {
                self.runtime_menu_closing_since = None;
                cx.notify();
                return;
            }
            // Otherwise this is either the user dismissing the popover or the
            // popover echoing our own unmount; a logically closed menu has
            // nothing left to play.
            if self.composer_runtime_menu_open {
                self.begin_runtime_menu_close(window, cx);
            }
            return;
        }
        let open = !self.active_runtime_controls_pending();
        if !open {
            return;
        }
        self.runtime_menu_closing_since = None;
        self.composer_runtime_menu_open = true;
        self.clear_runtime_provider_keyboard_selection();
        // See `clear_runtime_provider_search`: a sibling chip's menu, Configure
        // Agent and the attachment preview all tear the popover down without
        // running the exit timeline, so the reset is repeated on the way back.
        self.clear_runtime_provider_search(window, cx);
        self.runtime_provider_search_focus_pending = true;
        self.runtime_choice_menu_open = None;
        self.runtime_provider_scroll_to_selection = true;
        self.runtime_agent_row_reveal_pending = true;
        // Open on whatever the cascade is pointed at, which is the chip the
        // caret is on when the reader is tuning a collaborator. Reading the
        // session here listed the session's Agent's providers while the trigger
        // above showed the chip's — two different configurations on one control.
        let selection = self.composer_runtime_selection(cx);
        // Reopen at the selected provider/model group so an active session
        // does not make the user repeat the Agent selection step.
        self.composer_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
        self.composer_runtime_menu_agent_id = selection
            .as_ref()
            .map(|selection| selection.agent_id.clone());
        self.composer_runtime_menu_auth_source = selection
            .as_ref()
            .map(|selection| selection.auth_source.clone());
        cx.notify();
    }

    pub(in crate::app) fn navigate_composer_runtime_menu(
        &mut self,
        view: ComposerRuntimeMenuView,
        agent_id: Option<AgentId>,
        auth_source: Option<RuntimeAuthSource>,
        cx: &mut Context<Self>,
    ) {
        self.composer_runtime_menu_agent_id = agent_id;
        self.composer_runtime_menu_auth_source = auth_source;
        self.composer_runtime_menu_view = view;
        self.clear_runtime_provider_keyboard_selection();
        self.runtime_provider_search_focus_pending =
            matches!(view, ComposerRuntimeMenuView::AuthSource);
        cx.notify();
    }

    /// Activate an Agent logo inside the provider/model layer.
    ///
    /// The current-session menu re-scopes the whole cascade to the chosen Agent
    /// while staying on the provider/model layer, and the new-session menu
    /// applies the draft Agent switch without dismissing the popup, so both
    /// surfaces keep Agent and provider/model in one step.
    pub(in crate::app) fn choose_runtime_menu_agent(
        &mut self,
        agent_id: AgentId,
        new_session: bool,
        cx: &mut Context<Self>,
    ) {
        self.runtime_agent_row_reveal_pending = true;
        // Picking an Agent is also how the user leaves the starred-models
        // scope: the row's Agent chips only mean something per Agent.
        self.runtime_provider_favorites_view = false;
        // The chosen Agent's provider/model list must reveal its own selected
        // model the same way the menu did when it opened.
        self.runtime_provider_scroll_to_selection = true;
        if new_session {
            if self.agent_action_pending {
                return;
            }
            self.apply_new_session_agent(agent_id, cx);
            self.new_session_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
            self.new_session_runtime_menu_auth_source = None;
            // The popover hands focus to its own panel when it opens, and the
            // Agent row lives inside that panel; keep the search field as the
            // keyboard owner so arrow-key model navigation still works after a
            // switch.
            self.runtime_provider_search_focus_pending = true;
            cx.notify();
            return;
        }
        self.navigate_composer_runtime_menu(
            ComposerRuntimeMenuView::AuthSource,
            Some(agent_id),
            None,
            cx,
        );
    }

    pub(in crate::app) fn set_new_session_runtime_menu_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !open {
            // See `set_composer_runtime_menu_open` for both branches.
            if std::mem::take(&mut self.runtime_menu_trigger_press_was_open) {
                self.runtime_menu_closing_since = None;
                cx.notify();
                return;
            }
            if self.new_session_runtime_menu_open {
                self.begin_runtime_menu_close(window, cx);
            }
            return;
        }
        if self.agent_action_pending || self.new_session_agent_id.is_none() {
            return;
        }
        self.runtime_menu_closing_since = None;
        self.new_session_runtime_menu_open = true;
        self.clear_runtime_provider_keyboard_selection();
        // See `clear_runtime_provider_search`.
        self.clear_runtime_provider_search(window, cx);
        self.runtime_provider_search_focus_pending = true;
        self.runtime_choice_menu_open = None;
        self.runtime_provider_scroll_to_selection = true;
        self.runtime_agent_row_reveal_pending = true;
        self.new_session_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
        // Same rule as the session composer: open on whatever the cascade is
        // pointed at, so a chip being tuned lists its own providers rather than
        // the page's Agent's.
        self.new_session_runtime_menu_auth_source = self
            .composer_runtime_selection_for(ComposerTarget::NewSession, cx)
            .map(|selection| selection.auth_source);
        cx.notify();
    }

    pub(in crate::app) fn set_runtime_choice_menu_open(
        &mut self,
        menu_id: String,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let blocked = if menu_id.starts_with("new-session-") {
            self.agent_action_pending
        } else {
            self.active_runtime_controls_pending()
        };
        let open = open && !blocked;
        if open {
            self.clear_runtime_provider_keyboard_selection();
            self.runtime_provider_search_focus_pending = false;
            self.new_session_runtime_menu_open = false;
            self.composer_runtime_menu_open = false;
            self.runtime_choice_menu_open = Some(menu_id);
        } else if self.runtime_choice_menu_open.as_deref() == Some(menu_id.as_str()) {
            self.clear_runtime_provider_keyboard_selection();
            self.runtime_provider_search_focus_pending = false;
            self.runtime_choice_menu_open = None;
        }
        cx.notify();
    }

    pub(in crate::app) fn navigate_new_session_runtime_menu(
        &mut self,
        view: ComposerRuntimeMenuView,
        auth_source: Option<RuntimeAuthSource>,
        cx: &mut Context<Self>,
    ) {
        self.new_session_runtime_menu_view = view;
        self.new_session_runtime_menu_auth_source = auth_source;
        self.clear_runtime_provider_keyboard_selection();
        self.runtime_provider_search_focus_pending =
            matches!(view, ComposerRuntimeMenuView::AuthSource);
        cx.notify();
    }

    pub(in crate::app) fn load_runtime_authentication_menu(
        &mut self,
        agent_id: AgentId,
        auth_source: RuntimeAuthSource,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let RuntimeAuthSource::AgentAccount { auth_context_id } = &auth_source else {
            return;
        };
        self.runtime_authentication_generation =
            self.runtime_authentication_generation.wrapping_add(1);
        let generation = self.runtime_authentication_generation;
        self.runtime_authentication_menu = Some(RuntimeAuthenticationMenuState {
            agent_id: agent_id.clone(),
            auth_source: auth_source.clone(),
            context: None,
            catalog: None,
            loading: true,
            pending: false,
            error: None,
        });
        let expected_context_id = auth_context_id.clone();
        let expected_agent_id = agent_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let context = backend
                .agent()
                .list_agent_auth_contexts()
                .await?
                .into_iter()
                .find(|context| {
                    context.id == expected_context_id && context.agent_id == expected_agent_id
                })
                .ok_or_else(|| {
                    BackendError::failed(
                        "agent_auth_context_not_found",
                        "Agent authentication context was not found",
                    )
                })?;
            let catalog = backend
                .agent()
                .list_agent_auth_methods(expected_agent_id)
                .await?;
            Ok::<_, BackendError>((context, catalog))
        });
        self.runtime_authentication_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.runtime_authentication_generation != generation {
                        return;
                    }
                    let Some(state) = this.runtime_authentication_menu.as_mut() else {
                        return;
                    };
                    state.loading = false;
                    match outcome {
                        Ok(Ok((context, catalog))) => {
                            state.context = Some(context);
                            state.catalog = Some(catalog);
                            state.error = None;
                        }
                        Ok(Err(error)) => {
                            state.error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            state.error = Some(format!("Authentication task failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn authenticate_runtime_auth_method(
        &mut self,
        method_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.runtime_authentication_menu.clone() else {
            return;
        };
        let Some(method) = state
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.methods.iter().find(|method| method.id == method_id))
            .cloned()
        else {
            return;
        };
        // A method only the Agent can execute would answer with an empty result
        // and no side effect, so it must not be run as a sign-in. Terminal
        // logins are opened by the management panel, which owns the terminal
        // surface; anything else the client cannot drive is refused rather than
        // reported as a successful re-authentication.
        let supports_logout = state
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.supports_logout);
        if method.kind == AgentAuthMethodKind::Terminal
            || method.kind == AgentAuthMethodKind::Environment
            || method.effect == AgentAuthMethodEffect::RequiresProviderProfile
        {
            self.open_agent_auth_management(state.agent_id, cx);
            return;
        }
        if !crate::management::agent_auth_method_is_drivable(
            &state.agent_id,
            supports_logout,
            &method,
        ) {
            return;
        }
        let (Some(backend), Some(context)) = (self.backend.clone(), state.context) else {
            return;
        };
        if state.pending {
            return;
        }
        self.runtime_authentication_generation =
            self.runtime_authentication_generation.wrapping_add(1);
        let generation = self.runtime_authentication_generation;
        self.runtime_authentication_handoff_task = None;
        self.runtime_authentication_callback_bridge = None;
        if let Some(current) = self.runtime_authentication_menu.as_mut() {
            current.pending = true;
            current.error = None;
        }
        let is_remote = !self.runtime_registry.is_local_active();
        let operation_id = AgentAuthenticationOperationId::new();
        if is_remote {
            let mut updates = crate::agent_auth_bridge::spawn_remote_auth_browser_handoff_poller(
                cx,
                backend.clone(),
                operation_id.clone(),
            );
            self.runtime_authentication_handoff_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    while let Some(update) = updates.recv().await {
                        let mut should_continue = true;
                        let updated = entity.update(cx, |this, cx| {
                            if this.runtime_authentication_generation != generation {
                                should_continue = false;
                                return;
                            }
                            match update {
                                crate::agent_auth_bridge::RemoteAuthBrowserHandoffUpdate::Handoff {
                                    handoff,
                                    bridge,
                                } => {
                                    if let Some(bridge_result) = bridge {
                                        match bridge_result {
                                            Ok(active_bridge) => {
                                                this.runtime_authentication_callback_bridge =
                                                    Some(active_bridge);
                                            }
                                            Err(error) => {
                                                this.runtime_authentication_callback_bridge = None;
                                                if let Some(state) =
                                                    this.runtime_authentication_menu.as_mut()
                                                {
                                                    state.error = Some(format!(
                                                        "local_callback_bridge_failed: {error}"
                                                    ));
                                                }
                                            }
                                        }
                                    } else if handoff.callback_port.is_none() {
                                        this.runtime_authentication_callback_bridge = None;
                                    }
                                    if let Err(error) = vibex_desktop_runtime::validate_external_open_url(
                                        &handoff.url,
                                    )
                                    .and_then(|validated| {
                                        crate::platform::open_external_url(&validated.url)
                                    }) && let Some(state) =
                                        this.runtime_authentication_menu.as_mut()
                                    {
                                        state.error = Some(format!(
                                            "{}: {}",
                                            error.code, error.message
                                        ));
                                    }
                                    cx.notify();
                                }
                                crate::agent_auth_bridge::RemoteAuthBrowserHandoffUpdate::Finished => {
                                    should_continue = false;
                                }
                            }
                        });
                        if updated.is_err() || !should_continue {
                            break;
                        }
                    }
                },
            ));
        }
        let request = AgentAuthContextAuthenticateRequest {
            operation_id,
            auth_context_id: context.id,
            expected_context_revision: context.revision,
            method_id,
            client_handles_browser: is_remote,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .authenticate_agent_context(MutationRequest::new(request))
                .await
        });
        let agent_id_for_refresh = state.agent_id.clone();
        self.runtime_authentication_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.runtime_authentication_generation != generation {
                        return;
                    }
                    this.runtime_authentication_handoff_task = None;
                    this.runtime_authentication_callback_bridge = None;
                    let mut authenticated = false;
                    let mut should_refresh_context = false;
                    if let Some(state) = this.runtime_authentication_menu.as_mut() {
                        state.pending = false;
                        match outcome {
                            Ok(Ok(result)) if result.terminal.is_none() => {
                                state.context = Some(result.context);
                                state.error = None;
                                authenticated = true;
                            }
                            Ok(Ok(_)) => {
                                state.error = Some(
                                    locale::text(
                                        "Continue terminal sign-in in Config Center",
                                        "请在配置中心继续终端登录",
                                        "請在配置中心繼續終端登入",
                                    )
                                    .to_string(),
                                );
                            }
                            Ok(Err(error)) => {
                                state.error = Some(format!("{}: {}", error.code, error.message));
                                should_refresh_context = true;
                            }
                            Err(error) => {
                                state.error = Some(format!("Authentication task failed: {error}"));
                                should_refresh_context = true;
                            }
                        }
                    }
                    if should_refresh_context {
                        this.refresh_runtime_authentication_menu_context(
                            generation,
                            agent_id_for_refresh,
                            cx,
                        );
                    }
                    if authenticated {
                        if this.new_session_runtime_menu_open {
                            this.new_session_runtime_menu_view =
                                ComposerRuntimeMenuView::AuthSource;
                        }
                        if this.composer_runtime_menu_open {
                            this.composer_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
                        }
                        this.load_agent_runtime_catalog(cx);
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn verify_runtime_authentication_menu(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.runtime_authentication_menu.clone() else {
            return;
        };
        let (Some(backend), Some(context)) = (self.backend.clone(), state.context) else {
            return;
        };
        if state.pending {
            return;
        }
        self.runtime_authentication_generation =
            self.runtime_authentication_generation.wrapping_add(1);
        let generation = self.runtime_authentication_generation;
        if let Some(current) = self.runtime_authentication_menu.as_mut() {
            current.pending = true;
            current.error = None;
        }
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .verify_agent_auth_context(MutationRequest::new(AgentAuthContextVerifyRequest {
                    auth_context_id: context.id,
                    expected_context_revision: context.revision,
                    operation_id: None,
                }))
                .await
        });
        let agent_id_for_refresh = state.agent_id.clone();
        self.runtime_authentication_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.runtime_authentication_generation != generation {
                        return;
                    }
                    let mut verified = false;
                    let mut should_refresh_context = false;
                    if let Some(state) = this.runtime_authentication_menu.as_mut() {
                        state.pending = false;
                        match outcome {
                            Ok(Ok(result)) => {
                                state.context = Some(result.context);
                                state.error = None;
                                verified = true;
                            }
                            Ok(Err(error)) => {
                                state.error = Some(format!("{}: {}", error.code, error.message));
                                should_refresh_context = true;
                            }
                            Err(error) => {
                                state.error = Some(format!("Verification task failed: {error}"));
                                should_refresh_context = true;
                            }
                        }
                    }
                    if should_refresh_context {
                        this.refresh_runtime_authentication_menu_context(
                            generation,
                            agent_id_for_refresh,
                            cx,
                        );
                    }
                    if verified {
                        if this.new_session_runtime_menu_open {
                            this.new_session_runtime_menu_view =
                                ComposerRuntimeMenuView::AuthSource;
                        }
                        if this.composer_runtime_menu_open {
                            this.composer_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
                        }
                        this.load_agent_runtime_catalog(cx);
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn refresh_runtime_authentication_menu_context(
        &mut self,
        generation: u64,
        agent_id: AgentId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let agent_id_for_check = agent_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .ensure_default_agent_auth_context(MutationRequest::new(agent_id))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.runtime_authentication_generation != generation {
                        return;
                    }
                    if let Ok(Ok(context)) = outcome
                        && let Some(state) = this.runtime_authentication_menu.as_mut()
                        && state.agent_id == agent_id_for_check
                    {
                        state.context = Some(context);
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn open_agent_auth_management(
        &mut self,
        agent_id: AgentId,
        cx: &mut Context<Self>,
    ) {
        self.new_session_runtime_menu_open = false;
        self.composer_runtime_menu_open = false;
        self.composer_runtime_menu_session_id = None;
        self.open_management(cx);
        self.management_view.update(cx, |management, cx| {
            management.show_agent_authentication(agent_id, cx)
        });
    }

    pub(in crate::app) fn retry_runtime_selection(&mut self, cx: &mut Context<Self>) {
        let Some(desired) = self
            .runtime_selection
            .as_ref()
            .map(|state| state.desired.clone())
        else {
            return;
        };
        self.request_runtime_selection(desired, true, cx);
    }

    pub(in crate::app) fn reset_runtime_selection(&mut self, cx: &mut Context<Self>) {
        let Some(effective) = self
            .runtime_selection
            .as_ref()
            .map(|state| state.effective.clone())
        else {
            return;
        };
        self.request_runtime_selection(effective, false, cx);
    }

    pub(in crate::app) fn request_runtime_selection(
        &mut self,
        desired: SessionRuntimeSelection,
        retry_same_desired: bool,
        cx: &mut Context<Self>,
    ) {
        let (Some(session_id), Some(state)) = (
            self.view_session_id
                .clone()
                .or_else(|| self.selected_session_id.clone()),
            self.runtime_selection.clone(),
        ) else {
            return;
        };
        let request_in_flight = self
            .runtime_selection_requests_in_flight
            .contains(session_id.as_str());
        if !retry_same_desired && desired == state.desired && !request_in_flight {
            self.remember_runtime_selection(&desired);
            return;
        }
        self.optimistic_runtime_selections
            .insert(session_id.as_str().to_string(), desired);
        self.refresh_active_suggestions(ComposerTarget::Session, cx);
        self.request_pending_runtime_selection(&session_id, &state, retry_same_desired, cx);
        self.notify_composer_view(Some(&session_id), cx);
        cx.notify();
    }

    /// Remote twin of [`Self::fork_session_at`]: a single fork RPC without
    /// the creation announcement channel; the new session is navigated to
    /// from the RPC result and sidebar updates arrive through events.
    pub(in crate::app) fn fork_session_at_remote(
        &mut self,
        backend: BackendFacade,
        source_session_id: VibexSessionId,
        through_sequence: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agent_action_pending = true;
        self.fork_session_pending = true;
        self.agent_error = None;
        hint_layer::push(
            window,
            hint_notification(
                NotificationType::Info,
                locale::text(
                    "Creating forked session...",
                    "正在创建分叉会话...",
                    "正在建立分支會話...",
                ),
            )
            .id::<ForkSessionNotification>()
            .autohide(false),
            cx,
        );
        let generation = self.session_generation;
        let selected_source_session_id = source_session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .fork_session(MutationRequest::new(ForkAgentSessionRequest {
                    source_session_id,
                    through_sequence,
                    expected_source_end_sequence: None,
                }))
                .await
        });
        self.fork_session_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx| {
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    this.fork_session_pending = false;
                    this.agent_action_pending = false;
                    match outcome {
                        Ok(Ok(session)) => {
                            this.upsert_session_snapshot(session.clone());
                            this.reconcile_sidebar_state();
                            hint_layer::push(
                                window,
                                hint_notification(
                                    NotificationType::Info,
                                    locale::text(
                                        "Fork created. Preparing its runtime...",
                                        "分叉会话已创建，正在准备运行时...",
                                        "分支會話已建立，正在準備執行環境...",
                                    ),
                                )
                                .id::<ForkSessionNotification>()
                                .autohide(false),
                                cx,
                            );
                            if this.session_generation == generation {
                                this.select_session_with_history(session.id.clone(), false, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("Agent action failed: {error}"));
                        }
                    }
                    // A batch fork drains one row per settled fork.
                    this.start_queued_fork_session(window, cx);
                    let _ = selected_source_session_id;
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn cancel_runtime_switch(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(session_id), Some(switch_id)) = (
            self.backend.clone(),
            self.view_session_id
                .clone()
                .or_else(|| self.selected_session_id.clone()),
            self.runtime_selection
                .as_ref()
                .and_then(|state| state.pending_switch_id.clone()),
        ) else {
            return;
        };
        let session_key = session_id.as_str().to_string();
        if self
            .runtime_selection_cancellations_in_flight
            .contains(&session_key)
        {
            return;
        }
        self.optimistic_runtime_selections
            .remove(session_id.as_str());
        self.runtime_selection_cancellations_in_flight
            .insert(session_key.clone());
        let generation = self.session_generation;
        let requested_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .cancel_runtime_switch(MutationRequest::new(
                    CancelAgentSessionRuntimeSwitchRequest {
                        session_id,
                        switch_id,
                    },
                ))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.runtime_selection_cancellations_in_flight
                        .remove(&session_key);
                    let active = this.session_generation == generation
                        && this.selected_session_id.as_ref() == Some(&requested_session_id);
                    match outcome {
                        Ok(Ok(state)) => {
                            this.apply_runtime_selection_state(&requested_session_id, state, cx);
                        }
                        Ok(Err(error)) if active => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) if active => {
                            this.agent_error = Some(format!("runtime cancel failed: {error}"));
                        }
                        Ok(Err(_)) | Err(_) => {}
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn begin_sidebar_rename(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = self
            .registered_session(session_id.as_str())
            .map(|session| session.title.clone())
        else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(self.active_sidebar_runtime_id());
        self.sidebar_rename_target = Some(SidebarRenameTarget::Session(session_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(title.clone(), window, cx);
            input.set_selected_range(0..title.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn begin_sidebar_folder_rename(
        &mut self,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .ui_state
            .sidebar
            .organization
            .folder(&folder_id)
            .map(|folder| folder.name.clone())
        else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(self.active_sidebar_runtime_id());
        self.sidebar_rename_target = Some(SidebarRenameTarget::Folder(folder_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn begin_sidebar_project_rename(
        &mut self,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .workspaces
            .iter()
            .find(|(project, _)| project.id == project_id)
            .map(|(project, _)| self.sidebar_project_display_name(project))
        else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(self.active_sidebar_runtime_id());
        self.sidebar_rename_target = Some(SidebarRenameTarget::Project(project_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn begin_title_session_rename(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = self
            .registered_session(session_id.as_str())
            .map(|session| session.title.clone())
        else {
            return;
        };
        self.sidebar_rename_runtime_id = Some(self.active_sidebar_runtime_id());
        self.sidebar_rename_target = Some(SidebarRenameTarget::TitleSession(session_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(title.clone(), window, cx);
            input.set_selected_range(0..title.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn create_sidebar_folder(
        &mut self,
        project_id: Option<String>,
        workspace_id: Option<String>,
        parent_folder_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder_id = RequestId::new().to_string();
        let project_id_to_reveal = project_id.clone();
        let preferred_name = locale::text("New Folder", "新建文件夹", "新建資料夾");
        let Some(default_name) = self
            .ui_state
            .sidebar
            .organization
            .next_available_folder_name_for_workspace(
                preferred_name,
                project_id.as_deref(),
                workspace_id.as_deref(),
                parent_folder_id.as_deref(),
            )
        else {
            return;
        };
        let remote_project_id = project_id.clone();
        let remote_workspace_id = workspace_id.clone();
        let remote_parent_folder_id = parent_folder_id.clone();
        if !self
            .ui_state
            .sidebar
            .organization
            .create_folder_with_workspace(
                folder_id.clone(),
                default_name.clone(),
                project_id,
                workspace_id,
                parent_folder_id.clone(),
            )
        {
            return;
        }
        let expanded_parent_folder_id = parent_folder_id.and_then(|parent_folder_id| {
            self.ui_state
                .sidebar
                .organization
                .collapsed_folder_ids
                .remove(&parent_folder_id)
                .then_some(parent_folder_id)
        });
        let expanded_project_id = project_id_to_reveal.and_then(|project_id| {
            if self.sidebar_state.collapsed_ids.remove(&project_id) {
                self.queue_agent_ui_state();
                Some(project_id)
            } else {
                None
            }
        });
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation_with_created_folder(
            vibex_core::RemoteSidebarOrganizationMutation::CreateFolder {
                name: default_name,
                project_id: remote_project_id,
                workspace_id: remote_workspace_id,
                parent_folder_id: remote_parent_folder_id,
            },
            folder_id.clone(),
            cx,
        );
        if let Some(parent_folder_id) = expanded_parent_folder_id {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed {
                    folder_id: parent_folder_id,
                    collapsed: false,
                },
                cx,
            );
        }
        if let Some(project_id) = expanded_project_id {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed {
                    project_id,
                    collapsed: false,
                },
                cx,
            );
        }
        self.begin_sidebar_folder_rename(folder_id, window, cx);
    }

    pub(in crate::app) fn delete_sidebar_folder(
        &mut self,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.ui_state.sidebar.organization.delete_folder(folder_id) {
            return;
        }
        let rename_target_is_stale =
            self.sidebar_rename_target
                .as_ref()
                .is_some_and(|target| match target {
                    SidebarRenameTarget::Session(_)
                    | SidebarRenameTarget::TitleSession(_)
                    | SidebarRenameTarget::Project(_) => false,
                    SidebarRenameTarget::Folder(target_id) => !self
                        .ui_state
                        .sidebar
                        .organization
                        .folders
                        .contains_key(target_id),
                    SidebarRenameTarget::Group(target_id) => !self
                        .ui_state
                        .sidebar
                        .organization
                        .groups
                        .contains_key(target_id),
                });
        if rename_target_is_stale {
            self.sidebar_rename_target = None;
            self.sidebar_rename_error = None;
        }
        self.clear_sidebar_context_menu_target(cx);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::DeleteFolder {
                folder_id: folder_id.to_string(),
            },
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn set_sidebar_folder_auto_archive_after_days(
        &mut self,
        folder_id: &str,
        days: Option<u8>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .ui_state
            .sidebar
            .organization
            .set_folder_auto_archive_after_days(folder_id, days)
        {
            return;
        }
        self.queue_ui_state();
        self.apply_sidebar_scheduled_archives(unix_timestamp_ms());
        self.invalidate_sidebar_projection_cache();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetFolderAutoArchive {
                folder_id: folder_id.to_string(),
                days,
            },
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn confirm_delete_sidebar_folder(
        &mut self,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .ui_state
            .sidebar
            .organization
            .folder_contains_items(&folder_id)
        {
            self.delete_sidebar_folder(&folder_id, cx);
            return;
        }
        let Some(folder_name) = self
            .ui_state
            .sidebar
            .organization
            .folder(&folder_id)
            .map(|folder| folder.name.clone())
        else {
            return;
        };
        let title = match self.resolved_locale() {
            locale::ResolvedLocale::En => format!("Delete '{folder_name}'?"),
            locale::ResolvedLocale::ZhCn => format!("删除“{folder_name}”？"),
            locale::ResolvedLocale::ZhTw => format!("刪除「{folder_name}」？"),
            _ => format!("Delete '{folder_name}'?"),
        };
        let description = locale::text(
            "Projects and sessions inside will return to their default locations. Nested folders will also be deleted.",
            "其中的项目和会话将回到默认位置，嵌套文件夹也会一并删除。",
            "其中的專案和工作階段將回到預設位置，巢狀資料夾也會一併刪除。",
        );
        let strings = self.strings();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let folder_id = folder_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title.clone())
                .child(description)
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-delete-sidebar-folder")
                                    .secondary()
                                    .label(strings.sidebar_cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-delete-sidebar-folder")
                                    .danger()
                                    .label(strings.sidebar_delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let _ =
                        entity.update(cx, |this, cx| this.delete_sidebar_folder(&folder_id, cx));
                    true
                })
        });
    }

    pub(in crate::app) fn toggle_sidebar_folder(
        &mut self,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(collapsed) = self
            .ui_state
            .sidebar
            .organization
            .toggle_collapsed(folder_id)
        {
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed {
                    folder_id: folder_id.to_string(),
                    collapsed,
                },
                cx,
            );
            cx.notify();
        }
    }

    pub(in crate::app) fn cancel_sidebar_rename(&mut self, cx: &mut Context<Self>) {
        self.sidebar_rename_target = None;
        self.sidebar_rename_runtime_id = None;
        self.sidebar_rename_error = None;
        cx.notify();
    }

    /// The session a sidebar rename is editing, if any. Session rows change
    /// height while they hold the rename input, so the sidebar's windowed row
    /// runs need to know which one to lay out in flow instead.
    pub(in crate::app) fn sidebar_renaming_session_id(&self) -> Option<&str> {
        match self.sidebar_rename_target.as_ref() {
            Some(SidebarRenameTarget::Session(session_id)) => Some(session_id.as_str()),
            Some(
                SidebarRenameTarget::TitleSession(_)
                | SidebarRenameTarget::Project(_)
                | SidebarRenameTarget::Folder(_)
                | SidebarRenameTarget::Group(_),
            )
            | None => None,
        }
    }

    pub(in crate::app) fn sidebar_renaming_session_id_for_runtime(
        &self,
        runtime_id: &str,
    ) -> Option<&str> {
        if !self.sidebar_rename_runtime_matches(runtime_id) {
            return None;
        }
        self.sidebar_renaming_session_id()
    }

    pub(in crate::app) fn finish_sidebar_rename_on_blur(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.sidebar_rename_target.clone() else {
            return;
        };
        let target_runtime_id = self.sidebar_rename_runtime_id();
        let org_view = self.sidebar_organization_view_for_runtime(&target_runtime_id);
        let value = self
            .sidebar_rename_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let valid = !value.is_empty()
            && match &target {
                SidebarRenameTarget::Session(_)
                | SidebarRenameTarget::TitleSession(_)
                | SidebarRenameTarget::Project(_) => true,
                SidebarRenameTarget::Folder(folder_id) => org_view
                    .organization
                    .folder_name_available(folder_id, &value),
                SidebarRenameTarget::Group(group_id) => {
                    org_view.organization.group(group_id).is_some_and(|group| {
                        org_view.organization.group_name_is_available_at(
                            Some(group_id),
                            &value,
                            &group.project_id,
                            &group.workspace_id,
                            org_view
                                .organization
                                .parent_of(&SidebarOrganizationItem::Group(group_id.clone()))
                                .as_deref(),
                        )
                    })
                }
            };
        if valid {
            self.commit_sidebar_rename(cx);
        } else {
            self.cancel_sidebar_rename(cx);
        }
    }

    pub(in crate::app) fn commit_sidebar_rename(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.sidebar_rename_target.clone() else {
            return;
        };
        let target_runtime_id = self.sidebar_rename_runtime_id();
        let is_focal = target_runtime_id == self.active_sidebar_runtime_id();
        let value = self
            .sidebar_rename_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if value.is_empty() {
            self.sidebar_rename_error = Some(match target {
                SidebarRenameTarget::Session(_) | SidebarRenameTarget::TitleSession(_) => {
                    self.strings().sidebar_rename_empty.to_string()
                }
                SidebarRenameTarget::Project(_) => locale::text(
                    "Enter a project name.",
                    "请输入项目名称。",
                    "請輸入專案名稱。",
                )
                .to_string(),
                SidebarRenameTarget::Folder(_) => locale::text(
                    "Enter a folder name.",
                    "请输入文件夹名称。",
                    "請輸入資料夾名稱。",
                )
                .to_string(),
                SidebarRenameTarget::Group(_) => {
                    self.strings().sidebar_group_rename_empty.to_string()
                }
            });
            cx.notify();
            return;
        }
        match target {
            SidebarRenameTarget::Session(session_id)
            | SidebarRenameTarget::TitleSession(session_id) => {
                if !is_focal {
                    let unchanged = self
                        .sidebar_mirrors
                        .get(&target_runtime_id)
                        .and_then(|mirror| {
                            mirror
                                .sessions
                                .iter()
                                .find(|session| session.id == session_id)
                        })
                        .is_some_and(|session| session.title == value);
                    if unchanged {
                        self.cancel_sidebar_rename(cx);
                        return;
                    }
                    self.rename_session_for_runtime(&target_runtime_id, session_id, value, cx);
                    return;
                }
                if self.agent_action_pending {
                    return;
                }
                if self
                    .registered_session(session_id.as_str())
                    .is_some_and(|session| session.title == value)
                {
                    self.cancel_sidebar_rename(cx);
                    return;
                }
                self.rename_session(session_id, value, cx);
            }
            SidebarRenameTarget::Project(project_id) => {
                if !is_focal {
                    let unchanged = self
                        .sidebar_mirrors
                        .get(&target_runtime_id)
                        .and_then(|mirror| {
                            mirror
                                .projects
                                .iter()
                                .find(|project| project.id == project_id)
                        })
                        .is_some_and(|project| project.name == value);
                    if unchanged {
                        self.cancel_sidebar_rename(cx);
                        return;
                    }
                    self.rename_project_for_runtime(&target_runtime_id, project_id, value, cx);
                    return;
                }
                if self.project_rename_pending {
                    return;
                }
                if self
                    .workspaces
                    .iter()
                    .find(|(project, _)| project.id == project_id)
                    .is_some_and(|(project, _)| self.sidebar_project_display_name(project) == value)
                {
                    self.cancel_sidebar_rename(cx);
                    return;
                }
                self.rename_project(project_id, value, cx);
            }
            SidebarRenameTarget::Folder(folder_id) => {
                if !is_focal {
                    let org_view = self.sidebar_organization_view_for_runtime(&target_runtime_id);
                    if !org_view
                        .organization
                        .folder_name_available(&folder_id, &value)
                    {
                        self.sidebar_rename_error = Some(
                            locale::text(
                                "A folder with this name already exists here.",
                                "同级目录下已存在同名文件夹。",
                                "同層目錄下已存在同名資料夾。",
                            )
                            .to_string(),
                        );
                        cx.notify();
                        return;
                    }
                    self.sidebar_rename_target = None;
                    self.sidebar_rename_runtime_id = None;
                    self.sidebar_rename_error = None;
                    let _ = self.enqueue_sidebar_mutation_for_runtime(
                        &target_runtime_id,
                        vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
                            folder_id,
                            name: value,
                        },
                        cx,
                    );
                    cx.notify();
                    return;
                }
                if !self
                    .ui_state
                    .sidebar
                    .organization
                    .folder_name_available(&folder_id, &value)
                {
                    self.sidebar_rename_error = Some(
                        locale::text(
                            "A folder with this name already exists here.",
                            "同级目录下已存在同名文件夹。",
                            "同層目錄下已存在同名資料夾。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                }
                let changed = self
                    .ui_state
                    .sidebar
                    .organization
                    .rename_folder(&folder_id, &value);
                self.sidebar_rename_target = None;
                self.sidebar_rename_runtime_id = None;
                self.sidebar_rename_error = None;
                if changed {
                    self.queue_ui_state();
                    self.publish_sidebar_invalidation();
                    self.enqueue_remote_sidebar_mutation(
                        vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
                            folder_id,
                            name: value,
                        },
                        cx,
                    );
                }
                cx.notify();
            }
            SidebarRenameTarget::Group(group_id) => {
                if !is_focal {
                    let org_view = self.sidebar_organization_view_for_runtime(&target_runtime_id);
                    let available = org_view.organization.group(&group_id).is_some_and(|group| {
                        org_view.organization.group_name_is_available_at(
                            Some(&group_id),
                            &value,
                            &group.project_id,
                            &group.workspace_id,
                            org_view
                                .organization
                                .parent_of(&SidebarOrganizationItem::Group(group_id.clone()))
                                .as_deref(),
                        )
                    });
                    if !available {
                        self.sidebar_rename_error = Some(
                            locale::text(
                                "A session group with this name already exists here.",
                                "同级目录下已存在同名会话组。",
                                "同層目錄下已存在同名會話組。",
                            )
                            .to_string(),
                        );
                        cx.notify();
                        return;
                    }
                    self.sidebar_rename_target = None;
                    self.sidebar_rename_runtime_id = None;
                    self.sidebar_rename_error = None;
                    let _ = self.enqueue_sidebar_mutation_for_runtime(
                        &target_runtime_id,
                        vibex_core::RemoteSidebarOrganizationMutation::RenameGroup {
                            group_id,
                            name: value,
                        },
                        cx,
                    );
                    cx.notify();
                    return;
                }
                let available = self
                    .ui_state
                    .sidebar
                    .organization
                    .group(&group_id)
                    .is_some_and(|group| {
                        self.ui_state
                            .sidebar
                            .organization
                            .group_name_is_available_at(
                                Some(&group_id),
                                &value,
                                &group.project_id,
                                &group.workspace_id,
                                self.ui_state
                                    .sidebar
                                    .organization
                                    .parent_of(&SidebarOrganizationItem::Group(group_id.clone()))
                                    .as_deref(),
                            )
                    });
                if !available {
                    self.sidebar_rename_error = Some(
                        locale::text(
                            "A session group with this name already exists here.",
                            "同级目录下已存在同名会话组。",
                            "同層目錄下已存在同名會話組。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                }
                let changed = self
                    .ui_state
                    .sidebar
                    .organization
                    .rename_group(&group_id, &value);
                self.sidebar_rename_target = None;
                self.sidebar_rename_runtime_id = None;
                self.sidebar_rename_error = None;
                if changed {
                    self.sync_user_session_group(&group_id);
                    self.queue_ui_state();
                    self.publish_sidebar_invalidation();
                    self.enqueue_remote_sidebar_mutation(
                        vibex_core::RemoteSidebarOrganizationMutation::RenameGroup {
                            group_id,
                            name: value,
                        },
                        cx,
                    );
                }
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn on_sidebar_rename_key_down(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            self.cancel_sidebar_rename(cx);
            cx.stop_propagation();
        }
    }

    pub(in crate::app) fn rename_project(
        &mut self,
        project_id: ProjectId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        if self.project_rename_pending {
            return;
        }
        let name = name.trim().to_string();
        let inline_rename =
            self.sidebar_rename_target == Some(SidebarRenameTarget::Project(project_id.clone()));
        if name.is_empty() {
            let empty_message = locale::text(
                "Enter a project name.",
                "请输入项目名称。",
                "請輸入專案名稱。",
            )
            .to_string();
            if inline_rename {
                self.sidebar_rename_error = Some(empty_message);
            } else {
                self.agent_error = Some(empty_message);
            }
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let renamed_project_id = project_id.clone();
        self.project_rename_pending = true;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .workspace()
                .rename_project(MutationRequest::new(RenameProjectRequest {
                    project_id,
                    name,
                }))
                .await
        });
        self.project_rename_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.project_rename_pending = false;
                    match outcome {
                        Ok(Ok(updated)) => {
                            let mut changed = false;
                            for (project, _) in &mut this.workspaces {
                                if project.id == updated.id {
                                    *project = updated.clone();
                                    changed = true;
                                }
                            }
                            if changed {
                                this.invalidate_sidebar_projection_cache();
                                this.publish_sidebar_invalidation();
                            }
                            if this.sidebar_rename_target
                                == Some(SidebarRenameTarget::Project(renamed_project_id.clone()))
                            {
                                this.sidebar_rename_target = None;
                                this.sidebar_rename_error = None;
                            }
                        }
                        Ok(Err(error)) => {
                            let message = format!("{}: {}", error.code, error.message);
                            if inline_rename {
                                this.sidebar_rename_error = Some(message);
                            } else {
                                this.agent_error = Some(message);
                            }
                        }
                        Err(error) => {
                            let message = format!("project rename failed: {error}");
                            if inline_rename {
                                this.sidebar_rename_error = Some(message);
                            } else {
                                this.agent_error = Some(message);
                            }
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn rename_session(
        &mut self,
        session_id: VibexSessionId,
        title: String,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let title = title.trim().to_string();
        let inline_rename = matches!(
            self.sidebar_rename_target.as_ref(),
            Some(
                SidebarRenameTarget::Session(target_id)
                    | SidebarRenameTarget::TitleSession(target_id)
            ) if target_id == &session_id
        );
        if title.is_empty() {
            if inline_rename {
                self.sidebar_rename_error = Some(self.strings().sidebar_rename_empty.to_string());
            } else {
                self.agent_error = Some(self.strings().sidebar_rename_empty.to_string());
            }
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let renamed_session_id = session_id.clone();
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .rename_session(MutationRequest::new(RenameAgentSessionRequest {
                    session_id,
                    title,
                }))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    let active = this.session_generation == generation;
                    match outcome {
                        Ok(Ok(updated)) => {
                            if let Some(session) = this.registered_session_mut(updated.id.as_str())
                            {
                                *session = updated;
                                this.invalidate_sidebar_projection_cache();
                                this.publish_sidebar_invalidation();
                            }
                            if matches!(
                                this.sidebar_rename_target.as_ref(),
                                Some(
                                    SidebarRenameTarget::Session(target_id)
                                        | SidebarRenameTarget::TitleSession(target_id)
                                ) if target_id == &renamed_session_id
                            ) {
                                this.sidebar_rename_target = None;
                                this.sidebar_rename_error = None;
                            }
                        }
                        Ok(Err(error)) if active => {
                            if inline_rename {
                                this.sidebar_rename_error =
                                    Some(format!("{}: {}", error.code, error.message));
                            } else {
                                this.agent_error =
                                    Some(format!("{}: {}", error.code, error.message));
                            }
                        }
                        Err(error) if active => {
                            if inline_rename {
                                this.sidebar_rename_error =
                                    Some(format!("session rename failed: {error}"));
                            } else {
                                this.agent_error = Some(format!("session rename failed: {error}"));
                            }
                        }
                        Ok(Err(_)) | Err(_) => {}
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn confirm_delete_session(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.registered_session(session_id.as_str()).cloned() else {
            return;
        };
        let strings = self.strings();
        let locale = self.resolved_locale();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let session_id = session_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(strings.sidebar_confirm_delete_session)
                .child(sidebar_delete_session_description(locale, &session.title))
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-delete-session")
                                    .secondary()
                                    .label(strings.sidebar_cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-delete-session")
                                    .danger()
                                    .label(strings.sidebar_delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let _ =
                        entity.update(cx, |this, cx| this.delete_session(session_id.clone(), cx));
                    true
                })
        });
    }

    pub(in crate::app) fn delete_session(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self
            .pending_session_deletion_ids
            .contains(session_id.as_str())
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let session_id_set = BTreeSet::from([session_id.as_str().to_string()]);
        self.delete_linked_side_chats_for_parents(&session_id_set, cx);
        self.pending_session_deletion_ids
            .extend(session_id_set.iter().cloned());
        self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Delete);
        self.queue_agent_ui_state();
        cx.notify();
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .delete_session(MutationRequest::new(session_id.clone()))
                .await
                .map_err(remote_error_into_vibex)
        });
        self.finish_optimistic_session_deletion(generation, session_id_set, runner, cx);
    }

    pub(in crate::app) fn confirm_delete_selected_sessions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let batch_rt = self.sidebar_batch_runtime_id();
        let session_ids = self
            .sidebar_state
            .selected_ids
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        self.confirm_delete_sessions_for_runtime(batch_rt, session_ids, window, cx);
    }

    /// Asks before deleting the named sessions.
    ///
    /// The batch bar and a shift/ctrl selection both arrive here, so the
    /// confirmation names the count either path is about to remove.
    pub(in crate::app) fn confirm_delete_sessions(
        &mut self,
        session_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = session_ids.len();
        if count == 0 {
            return;
        }
        let strings = self.strings();
        let locale = self.resolved_locale();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let session_ids = session_ids.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(sidebar_delete_sessions_title(locale, count))
                .child(sidebar_delete_sessions_description(locale, count))
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-batch-delete")
                                    .secondary()
                                    .label(strings.sidebar_cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-batch-delete")
                                    .danger()
                                    .label(strings.sidebar_delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let session_ids = session_ids.clone();
                    let _ = entity.update(cx, |this, cx| this.delete_sessions(session_ids, cx));
                    true
                })
        });
    }

    /// Deletes the named sessions and clears their rows optimistically.
    ///
    /// The batch bar and a shift/ctrl selection both arrive here, so the
    /// selection those rows were part of stops with them.
    pub(in crate::app) fn delete_sessions(
        &mut self,
        session_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_batch_mode = false;
        self.sidebar_batch_runtime_id = None;
        self.sidebar_state.clear_selection();
        let session_ids = session_ids
            .into_iter()
            .filter_map(|id| VibexSessionId::parse(id).ok())
            .filter(|session_id| {
                !self
                    .pending_session_deletion_ids
                    .contains(session_id.as_str())
            })
            .collect::<Vec<_>>();
        if session_ids.is_empty() {
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            cx.notify();
            return;
        };
        let session_id_set = session_ids
            .iter()
            .map(|session_id| session_id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        self.delete_linked_side_chats_for_parents(&session_id_set, cx);
        self.pending_session_deletion_ids
            .extend(session_id_set.iter().cloned());
        self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Delete);
        self.queue_agent_ui_state();
        cx.notify();
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut first_error = None;
            for session_id in session_ids {
                if let Err(error) = backend
                    .agent()
                    .delete_session(MutationRequest::new(session_id))
                    .await
                    && first_error.is_none()
                {
                    first_error = Some(remote_error_into_vibex(error));
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
            Ok::<(), vibex_core::VibexError>(())
        });
        self.finish_optimistic_session_deletion(generation, session_id_set, runner, cx);
    }

    /// Drops rows the mutation just removed, before the runtime answers.
    ///
    /// `removal` decides how long the row is allowed to stay hidden: a deletion
    /// is terminal and keeps the id until a load reconciles it, while an archive
    /// is a reversible removal that stops hiding the row as soon as the runtime
    /// confirms it. Taking the session the reader was reading is the one case
    /// that also navigates: the page it was showing is gone, so the workbench
    /// goes to the New Session home.
    pub(in crate::app) fn optimistically_remove_sessions(
        &mut self,
        session_ids: &BTreeSet<String>,
        removal: SidebarSessionRemoval,
    ) {
        self.agent_overview_generation = self.agent_overview_generation.wrapping_add(1);
        match removal {
            SidebarSessionRemoval::Delete => {
                self.optimistically_removed_session_ids
                    .extend(session_ids.iter().cloned());
                for session_id in session_ids {
                    self.ui_state
                        .sidebar
                        .organization
                        .detach_archived_session(session_id);
                    self.remove_saved_prompt_drafts_for_session(session_id);
                }
            }
            SidebarSessionRemoval::Archive => self
                .optimistically_archived_session_ids
                .extend(session_ids.iter().cloned()),
        }
        for session_id in session_ids {
            self.forget_session_row(session_id);
        }
        self.reconcile_sidebar_state();
        self.publish_sidebar_invalidation();
        self.queue_ui_state();
    }

    /// Takes one session off every list and pane the workbench draws.
    ///
    /// This is the single teardown a row leaving the sidebar runs, whether the
    /// reader asked for the archive or another client's archive arrived as a
    /// snapshot: the row drops out of the root list, the delegated registry and
    /// the ownership tree, the cached panes and queued sends that named it go
    /// with it, and the page the reader was on is navigated to the New Session
    /// home. It deliberately does not touch the mutation bookkeeping — an
    /// archive and a deletion hide their row through different sets — nor the
    /// sidebar reconciliation, which the caller runs once for the whole batch.
    pub(in crate::app) fn has_tracked_session_row(&self, session_id: &str) -> bool {
        self.selected_session_id
            .as_ref()
            .is_some_and(|selected| selected.as_str() == session_id)
            || self
                .sessions
                .iter()
                .any(|session| session.id.as_str() == session_id)
            || self.delegated_sessions.contains_key(session_id)
            || self.delegated_tree.contains_key(session_id)
            || self.delegated_pages.iter().any(|(parent, page)| {
                parent.as_deref() == Some(session_id)
                    || page.session_ids.iter().any(|id| id == session_id)
            })
            || self.session_views.contains_key(session_id)
            || self.composer_drafts.get(session_id).is_some()
            || self
                .composer_queue
                .iter()
                .any(|message| message.session_id.as_str() == session_id)
            || self.pending_new_session_titles.contains_key(session_id)
            || self.pending_agent_turn_session_ids.contains(session_id)
            || self
                .unread_agent_completion_session_ids
                .contains(session_id)
            || self.pending_user_request_ids.contains_key(session_id)
            || self
                .ui_state
                .session
                .dismissed_permission_alerts
                .contains_key(session_id)
            || self.session_search_index.contains_key(session_id)
            || self
                .sidebar_state
                .row_order
                .iter()
                .any(|id| id == session_id)
            || self
                .sidebar_state
                .pinned_ids
                .iter()
                .any(|id| id == session_id)
    }

    pub(in crate::app) fn forget_session_row(&mut self, session_id: &str) {
        let session_ids = BTreeSet::from([session_id.to_string()]);
        let removing_selected_session = self
            .selected_session_id
            .as_ref()
            .is_some_and(|selected| session_ids.contains(selected.as_str()));
        self.sessions
            .retain(|session| !session_ids.contains(session.id.as_str()));
        self.delegated_sessions
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.delegated_tree
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.delegated_pages.retain(|parent, page| {
            page.session_ids.retain(|id| !session_ids.contains(id));
            parent.as_ref().is_none_or(|id| !session_ids.contains(id))
        });
        self.session_views
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.session_view_lru
            .retain(|session_id| !session_ids.contains(session_id));
        self.pending_composer_geometries
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.composer_drafts
            .retain(|session_id| !session_ids.contains(session_id));
        if let Some(runtime) = self.local_authority() {
            runtime.retain_session_composer_drafts(|session_id| !session_ids.contains(session_id));
        }
        // A half-filled elicitation belongs to the session that asked for it, so
        // the teardown takes the form with the row.
        self.forget_elicitation_forms(&session_ids);
        // A message queued for a session that no longer exists has nowhere to
        // go, and persisting it would only bring it back on the next launch.
        if self
            .composer_queue
            .iter()
            .any(|message| session_ids.contains(message.session_id.as_str()))
        {
            for message in &self.composer_queue {
                if session_ids.contains(message.session_id.as_str()) {
                    self.composer_queue_synced_remote_message_ids
                        .remove(&message.id);
                }
            }
            self.composer_queue
                .retain(|message| !session_ids.contains(message.session_id.as_str()));
            self.composer_queue_changed();
        }
        self.pending_new_session_titles
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.pending_agent_turn_session_ids
            .retain(|session_id| !session_ids.contains(session_id));
        self.pending_agent_turn_revisions
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.session_turn_generations
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.unread_agent_completion_session_ids
            .retain(|session_id| !session_ids.contains(session_id));
        self.unread_agent_message_counts
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.unread_completion_watermarks
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.pending_user_request_ids
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.ui_state
            .session
            .dismissed_permission_alerts
            .retain(|session_id, _| !session_ids.contains(session_id));
        self.session_search_index
            .retain(|session_id, _| !session_ids.contains(session_id));
        // The archived page is a list of its own: a row the reader deletes from
        // it is gone from every list at once, not only from the sidebar.
        if let Some(archived) = self.archived_sessions.as_mut() {
            let before = archived.len();
            archived.retain(|session| !session_ids.contains(session.id.as_str()));
            let removed = before.saturating_sub(archived.len());
            self.archived_sessions_total_count =
                self.archived_sessions_total_count.saturating_sub(removed);
        }
        if self
            .pending_session_search_jump
            .as_ref()
            .is_some_and(|target| session_ids.contains(target.session_id.as_str()))
        {
            self.pending_session_search_jump = None;
        }
        if removing_selected_session {
            // The sidebar is updated optimistically, so the active workbench
            // must be invalidated in the same transaction. Otherwise the
            // removed session's timeline remains rendered until the
            // authoritative overview refresh completes.
            self.clear_child_agent_context();
            self.session_generation = self.session_generation.saturating_add(1);
            self.selected_session_id = None;
            self.timeline = TimelineModel::default();
            self.timeline_scroll = gpui::ListState::new(0, gpui::ListAlignment::Top, px(0.0));
            self.timeline_row_sizes = Rc::new(Vec::new());
            self.invalidate_timeline_render_caches();
            self.runtime_selection = None;
            self.token_usage = None;
            self.agent_loading = false;
            self.agent_turn_pending = false;
            self.composer_attachments.clear();
            self.composer_command_entry = None;
            self.clear_suggestions();
            // The reader was looking at the session that just left, so the
            // page this frame renders is gone with it. The New Session home
            // takes that page's place instead of the "create or select a
            // session" placeholder, which would ask for a choice the removal
            // already made. Opening it here keeps the placeholder from being
            // painted at all; the window-aware half of the navigation runs in
            // the render pass, the same way the startup setup does.
            if !self.bot_shell.bot_mode
                && session_removal_opens_new_session_home(&self.ui_state.workbench.active_tab)
            {
                self.new_session_open = true;
                self.new_session_right_rail_open = false;
                self.new_session_preview_open = false;
                self.right_rail_overlay_open = false;
                self.preview_overlay_open = false;
                self.session_removal_new_session_pending = true;
            }
        }
    }

    pub(in crate::app) fn confirm_delete_project(
        &mut self,
        project_id: ProjectId,
        project_label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let strings = self.strings();
        let locale = self.resolved_locale();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let project_id = project_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(strings.sidebar_confirm_delete_project)
                .child(sidebar_delete_project_description(locale, &project_label))
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-delete-project")
                                    .secondary()
                                    .label(strings.sidebar_cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-delete-project")
                                    .danger()
                                    .label(strings.sidebar_delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let _ =
                        entity.update(cx, |this, cx| this.delete_project(project_id.clone(), cx));
                    true
                })
        });
    }

    pub(in crate::app) fn confirm_rename_sidebar_worktree(
        &mut self,
        workspace_id: vibex_core::WorkspaceId,
        current_title: String,
        current_branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx)
            || self
                .pending_worktree_rename_ids
                .contains(workspace_id.as_str())
            || self
                .pending_worktree_deletion_ids
                .contains(workspace_id.as_str())
        {
            return;
        }
        let sync_git_name = Rc::new(Cell::new(false));
        let sync_git_name_for_switch = sync_git_name.clone();
        let entity = cx.weak_entity();
        let title = locale::text("Rename Worktree", "重命名 Worktree", "重新命名 Worktree");
        let input_placeholder = locale::text("Worktree title", "Worktree 标题", "Worktree 標題");
        let sync_label = locale::text(
            "Also rename the Git Worktree branch",
            "同时修改 Git Worktree 分支名称",
            "同時修改 Git Worktree 分支名稱",
        );
        let input_label = locale::text("Title", "标题", "標題");
        let cancel = locale::text("Cancel", "取消", "取消");
        let save = locale::text("Save", "保存", "儲存");
        // Keep the input entity outside the dialog builder. Dialog builders are
        // evaluated again when the overlay repaints, so creating the input in
        // the builder would replace its focus handle while the user types.
        let input = cx.new(|cx| {
            gpui_component::input::InputState::new(window, cx)
                .default_value(current_title.clone())
                .placeholder(input_placeholder)
        });
        let input_for_focus = input.clone();
        let input_selection_end = current_title.len();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let input_for_submit = input.clone();
            let workspace_id = workspace_id.clone();
            let current_branch = current_branch.clone();
            let sync_git_name_for_submit = sync_git_name.clone();
            let sync_git_name_for_switch = sync_git_name_for_switch.clone();
            let entity_for_submit = entity.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title)
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(input_label),
                        )
                        .child(Input::new(&input).w_full())
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(div().min_w_0().text_xs().child(sync_label))
                                .child(
                                    Switch::new("sidebar-worktree-sync-git-name")
                                        .small()
                                        .checked(false)
                                        .on_click(move |enabled, _, _| {
                                            sync_git_name_for_switch.set(*enabled);
                                        }),
                                ),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-sidebar-worktree-rename")
                                    .secondary()
                                    .label(cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("save-sidebar-worktree-rename")
                                    .primary()
                                    .label(save),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let value = input_for_submit.read(cx).value().trim().to_string();
                    if !value.is_empty() {
                        let _ = entity_for_submit.update(cx, |this, cx| {
                            this.rename_sidebar_worktree(
                                workspace_id.clone(),
                                current_branch.clone(),
                                value,
                                sync_git_name_for_submit.get(),
                                cx,
                            )
                        });
                    }
                    true
                })
        });
        // The dialog's focus trap claims focus while it mounts. Request input
        // focus after that first frame so keyboard events reach the text field.
        window.on_next_frame(move |window, cx| {
            input_for_focus.update(cx, |input, cx| {
                input.set_selected_range(0..input_selection_end, cx);
                input.focus(window, cx);
            });
        });
    }

    pub(in crate::app) fn rename_sidebar_worktree(
        &mut self,
        workspace_id: vibex_core::WorkspaceId,
        current_branch: String,
        title: String,
        sync_git_name: bool,
        cx: &mut Context<Self>,
    ) {
        let title = title.trim().to_string();
        if title.is_empty() || title.len() > 160 || title.chars().any(char::is_control) {
            self.agent_error = Some(
                locale::text(
                    "Worktree title must be non-empty and bounded",
                    "Worktree 标题不能为空且长度必须受限",
                    "Worktree 標題不能為空且長度必須受限",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let workspace_key = workspace_id.as_str().to_string();
        let new_branch = sidebar_worktree_branch_for_title(&current_branch, &title);
        if !sync_git_name || new_branch == current_branch {
            self.ui_state
                .sidebar
                .worktree_titles
                .insert(workspace_key.clone(), title.clone());
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetWorktreeTitle {
                    workspace_id: workspace_key,
                    title,
                },
                cx,
            );
            cx.notify();
            return;
        }
        if self
            .pending_worktree_rename_ids
            .contains(workspace_id.as_str())
            || self
                .pending_worktree_deletion_ids
                .contains(workspace_id.as_str())
        {
            return;
        }
        // The authority owns the branch rename, so it rides the backend facade
        // and works against a local runtime or a paired remote one.
        let Some(backend) = self.backend.clone() else {
            self.agent_error = Some(
                locale::text(
                    "Git Worktree rename is unavailable because no runtime is connected",
                    "未连接运行时，无法重命名 Git Worktree",
                    "未連線執行階段，無法重新命名 Git Worktree",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        self.pending_worktree_rename_ids
            .insert(workspace_id.as_str().to_string());
        let workspace_id_for_runner = workspace_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_worktree_rename_branch(workspace_id_for_runner, new_branch)
                .await
                .map_err(remote_error_into_vibex)
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.pending_worktree_rename_ids
                        .remove(workspace_id.as_str());
                    match outcome {
                        Ok(Ok(())) => {
                            let workspace_key = workspace_id.as_str().to_string();
                            this.ui_state
                                .sidebar
                                .worktree_titles
                                .insert(workspace_key.clone(), title.clone());
                            this.queue_ui_state();
                            this.publish_sidebar_invalidation();
                            this.enqueue_remote_sidebar_mutation(
                                vibex_core::RemoteSidebarOrganizationMutation::SetWorktreeTitle {
                                    workspace_id: workspace_key,
                                    title,
                                },
                                cx,
                            );
                            this.refresh_workspace_contexts(cx);
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("worktree rename failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn confirm_delete_sidebar_worktree(
        &mut self,
        workspace: WorkspaceRecord,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx)
            || self
                .pending_worktree_rename_ids
                .contains(workspace.id.as_str())
            || self
                .pending_worktree_deletion_ids
                .contains(workspace.id.as_str())
        {
            return;
        }
        let remove_git = Rc::new(Cell::new(false));
        let remove_git_for_switch = remove_git.clone();
        let entity = cx.weak_entity();
        let dialog_title = locale::text("Delete Worktree", "删除 Worktree", "刪除 Worktree");
        let description = locale::text(
            "All sessions and sidebar folders under this Worktree will be removed.",
            "此 Worktree 下的所有会话和侧栏文件夹都会被移除。",
            "此 Worktree 下的所有會話和側欄資料夾都會被移除。",
        );
        let git_label = locale::text(
            "Also delete the Git branch and Worktree directory",
            "同时删除 Git 分支和 Worktree 文件目录",
            "同時刪除 Git 分支和 Worktree 檔案目錄",
        );
        let cancel = locale::text("Cancel", "取消", "取消");
        let delete = locale::text("Delete", "删除", "刪除");
        window.open_dialog(cx, move |dialog, _, _cx| {
            let workspace_for_submit = workspace.clone();
            let entity = entity.clone();
            let remove_git_for_submit = remove_git.clone();
            let remove_git_for_switch = remove_git_for_switch.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(dialog_title)
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().text_sm().child(description))
                        .child(div().text_sm().font_semibold().child(title.clone()))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(div().min_w_0().text_xs().child(git_label))
                                .child(
                                    Switch::new("sidebar-worktree-delete-git")
                                        .small()
                                        .checked(false)
                                        .on_click(move |enabled, _, _| {
                                            remove_git_for_switch.set(*enabled);
                                        }),
                                ),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-sidebar-worktree-delete")
                                    .secondary()
                                    .label(cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-sidebar-worktree-delete")
                                    .danger()
                                    .label(delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let workspace = workspace_for_submit.clone();
                    let remove_git = remove_git_for_submit.get();
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_sidebar_worktree(workspace, remove_git, cx)
                    });
                    true
                })
        });
    }

    pub(in crate::app) fn delete_sidebar_worktree(
        &mut self,
        workspace: WorkspaceRecord,
        remove_git: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_key = workspace.id.as_str().to_string();
        if self.pending_worktree_rename_ids.contains(&workspace_key) {
            return;
        }
        if !self
            .pending_worktree_deletion_ids
            .insert(workspace_key.clone())
        {
            return;
        }
        let session_ids = self
            .sessions
            .iter()
            .filter(|session| session.workspace_id == workspace.id)
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let session_id_set = session_ids
            .iter()
            .map(|session_id| session_id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        if !session_id_set.is_empty() {
            self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Delete);
        }
        let folder_ids = self
            .ui_state
            .sidebar
            .organization
            .folders
            .iter()
            .filter(|(_, folder)| folder.workspace_id.as_deref() == Some(workspace.id.as_str()))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for folder_id in folder_ids {
            self.ui_state.sidebar.organization.delete_folder(&folder_id);
        }
        self.workspaces
            .retain(|(_, candidate)| candidate.id != workspace.id);
        self.workspace_contexts.remove(workspace.id.as_str());
        self.ui_state
            .sidebar
            .collapsed_workspace_ids
            .remove(workspace.id.as_str());
        if self.ui_state.workbench.selected_workspace_id.as_deref() == Some(workspace.id.as_str()) {
            self.ui_state.workbench.selected_workspace_id = None;
        }
        let removed_workspace_id = workspace.id.as_str();
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.detach_workspace_if(|id| id == removed_workspace_id, cx);
        });
        self.queue_ui_state();
        self.reconcile_sidebar_state();
        self.publish_sidebar_invalidation();
        let Some(backend) = self.backend.clone() else {
            self.pending_worktree_deletion_ids.remove(&workspace_key);
            cx.notify();
            return;
        };
        let workspace_id = workspace.id.clone();
        let workspace_id_for_title = workspace_id.clone();
        let worktree_path = workspace.root_path.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            for session_id in session_ids {
                backend
                    .agent()
                    .delete_session(MutationRequest::new(session_id))
                    .await?;
            }
            if remove_git {
                let draft = GitWorktreeDiscardRequest {
                    workspace_id: workspace_id.clone(),
                    worktree_path,
                    force: true,
                    delete_branch: true,
                    expected_head: None,
                    preflight_revision: None,
                };
                let preflight = backend
                    .git()
                    .git_worktree_discard_preflight(draft.clone())
                    .await?;
                if !preflight.allowed {
                    return Err(BackendError::conflict(
                        "worktree_preflight_blocked",
                        "Git Worktree deletion is blocked by its current lifecycle state",
                    ));
                }
                let mut confirmed = draft;
                confirmed.expected_head = preflight.source_head;
                confirmed.preflight_revision = Some(preflight.revision);
                backend
                    .git()
                    .git_worktree_discard(MutationRequest::new(confirmed))
                    .await?;
            }
            backend
                .workspace()
                .delete_workspace(MutationRequest::new(workspace_id))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.pending_worktree_deletion_ids.remove(&workspace_key);
                    match outcome {
                        Ok(Ok(())) => {
                            this.ui_state
                                .sidebar
                                .worktree_titles
                                .remove(workspace_id_for_title.as_str());
                            this.queue_ui_state();
                            this.optimistic_session_deletion_reconciliation_pending = true;
                            this.load_agent_overview(cx);
                            this.refresh_workspace_contexts(cx);
                            this.notify_forge_hub_workspaces_changed(cx);
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                            this.optimistic_session_deletion_reconciliation_pending = true;
                            this.load_agent_overview(cx);
                            this.refresh_workspace_contexts(cx);
                            this.notify_forge_hub_workspaces_changed(cx);
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("worktree deletion failed: {error}"));
                            this.optimistic_session_deletion_reconciliation_pending = true;
                            this.load_agent_overview(cx);
                            this.refresh_workspace_contexts(cx);
                            this.notify_forge_hub_workspaces_changed(cx);
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn delete_project(&mut self, project_id: ProjectId, cx: &mut Context<Self>) {
        let project_key = project_id.as_str().to_string();
        if !self
            .pending_project_deletion_ids
            .insert(project_key.clone())
        {
            return;
        }
        // The authority owns project deletion, so it rides the backend facade
        // and works identically against a local runtime or a paired remote one.
        let Some(backend) = self.backend.clone() else {
            self.pending_project_deletion_ids.remove(&project_key);
            self.agent_error = Some(
                locale::text(
                    "Project deletion is unavailable because no runtime is connected.",
                    "未连接运行时，无法删除项目。",
                    "未連線執行階段，無法刪除專案。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        // The sidebar drops the project (and its sessions) in the same
        // transaction that schedules the authoritative deletion, so the row
        // disappears immediately instead of waiting for the database commit
        // plus the overview reload.
        let removed_workspace_ids = self.optimistically_remove_project(project_id.as_str());
        if !removed_workspace_ids.is_empty() {
            let removed_ids = removed_workspace_ids
                .iter()
                .map(|id| id.as_str().to_string())
                .collect::<BTreeSet<_>>();
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.detach_workspace_if(|id| removed_ids.contains(id), cx);
            });
        }
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .workspace()
                .delete_project(MutationRequest::new(project_id))
                .await
                .map_err(remote_error_into_vibex)
        });
        self.finish_project_deletion(generation, project_key, runner, cx);
    }

    pub(in crate::app) fn finish_project_deletion(
        &mut self,
        generation: u64,
        project_key: String,
        runner: Task<Result<Result<(), vibex_core::VibexError>, tokio::task::JoinError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.pending_project_deletion_ids.remove(&project_key);
                    let active = this.session_generation == generation;
                    let should_reconcile = this.pending_project_deletion_ids.is_empty();
                    if should_reconcile {
                        // The cascade also removed the project's sessions
                        // server-side, so the authoritative overview is the
                        // reconciliation point for both optimistic sets. A
                        // failed deletion restores every removed row here.
                        this.optimistic_project_deletion_reconciliation_pending = true;
                        this.optimistic_session_deletion_reconciliation_pending = true;
                        this.load_agent_overview(cx);
                        this.refresh_workspace_contexts(cx);
                        this.notify_forge_hub_workspaces_changed(cx);
                    }
                    match outcome {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) if active => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) if active => {
                            this.agent_error = Some(format!("project deletion failed: {error}"));
                        }
                        Ok(Err(_)) | Err(_) => {}
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn optimistically_remove_project(
        &mut self,
        project_id: &str,
    ) -> Vec<vibex_core::WorkspaceId> {
        self.agent_overview_generation = self.agent_overview_generation.wrapping_add(1);
        self.optimistically_removed_project_ids
            .insert(project_id.to_string());
        let workspace_ids = self
            .workspaces
            .iter()
            .filter(|(project, _)| project.id.as_str() == project_id)
            .map(|(_, workspace)| workspace.id.clone())
            .collect::<Vec<_>>();
        let removed_session_ids = self
            .sessions
            .iter()
            .chain(self.delegated_sessions.values())
            .filter(|session| session.project_id.as_str() == project_id)
            .map(|session| session.id.as_str().to_string())
            .chain(
                self.ui_state
                    .sidebar
                    .organization
                    .groups
                    .values()
                    .filter(|group| group.project_id == project_id)
                    .flat_map(|group| group.member_session_ids.iter().cloned()),
            )
            .collect::<BTreeSet<_>>();
        self.workspaces
            .retain(|(project, _)| project.id.as_str() != project_id);
        if matches!(
            self.sidebar_rename_target.as_ref(),
            Some(SidebarRenameTarget::Project(target_id)) if target_id.as_str() == project_id
        ) {
            self.sidebar_rename_target = None;
            self.sidebar_rename_error = None;
        }
        if !removed_session_ids.is_empty() {
            self.optimistically_remove_sessions(
                &removed_session_ids,
                SidebarSessionRemoval::Delete,
            );
        }
        for workspace_id in &workspace_ids {
            self.workspace_contexts.remove(workspace_id.as_str());
            self.ui_state
                .sidebar
                .collapsed_workspace_ids
                .remove(workspace_id.as_str());
            self.ui_state
                .sidebar
                .worktree_titles
                .remove(workspace_id.as_str());
            if self.ui_state.workbench.selected_workspace_id.as_deref()
                == Some(workspace_id.as_str())
            {
                self.ui_state.workbench.selected_workspace_id = None;
            }
        }
        let folder_ids = self
            .ui_state
            .sidebar
            .organization
            .folders
            .iter()
            .filter(|(_, folder)| folder.project_id.as_deref() == Some(project_id))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for folder_id in folder_ids {
            self.ui_state.sidebar.organization.delete_folder(&folder_id);
        }
        self.ui_state.sidebar.project_appearances.remove(project_id);
        self.ui_state
            .sidebar
            .project_location_preferences
            .remove(project_id);
        self.auto_continue_default_project_ids.remove(project_id);
        if self.sidebar_project_appearance_popover.as_deref() == Some(project_id) {
            self.sidebar_project_appearance_popover = None;
        }
        self.reconcile_sidebar_state();
        self.queue_agent_ui_state();
        self.publish_sidebar_invalidation();
        workspace_ids
    }

    pub(in crate::app) fn finish_optimistic_session_deletion(
        &mut self,
        generation: u64,
        session_ids: BTreeSet<String>,
        runner: Task<Result<Result<(), vibex_core::VibexError>, tokio::task::JoinError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let committed = matches!(outcome, Ok(Ok(())));
                    this.settle_optimistic_session_deletion(&session_ids, committed);
                    let active = this.session_generation == generation;
                    let should_reconcile = this.pending_session_deletion_ids.is_empty();
                    if should_reconcile {
                        this.optimistic_session_deletion_reconciliation_pending = true;
                        this.load_agent_overview(cx);
                    }
                    // The archived page is the surface that can still show the
                    // rows: the teardown took them off that list optimistically,
                    // so the runtime's answer decides whether they stay off (a
                    // committed deletion) or come back (a failed one). A batch of
                    // rows settles once, and the page is refreshed once with it.
                    if this.archived_sessions.is_some() {
                        this.archived_sessions = None;
                        this.load_archived_sessions(cx);
                    }
                    match outcome {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) if active => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) if active => {
                            this.agent_error = Some(format!("session mutation failed: {error}"));
                        }
                        Ok(Err(_)) | Err(_) => {}
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Applies the answer to a deletion batch to the optimistic state.
    ///
    /// A committed deletion is permanent, so its ids move into
    /// [`Self::deleted_session_ids`] and stay hidden for the rest of the
    /// process: reads that were already in flight when the runtime committed
    /// the deletion still describe the row, and the sidebar must not rebuild it
    /// from them. A failed deletion is only an optimistic removal, so the ids
    /// stop being hidden and the authoritative reload puts the rows back.
    pub(in crate::app) fn settle_optimistic_session_deletion(
        &mut self,
        session_ids: &BTreeSet<String>,
        committed: bool,
    ) {
        self.pending_session_deletion_ids
            .retain(|session_id| !session_ids.contains(session_id));
        if committed {
            self.deleted_session_ids.extend(session_ids.iter().cloned());
        } else {
            self.optimistically_removed_session_ids
                .retain(|session_id| !session_ids.contains(session_id));
        }
    }

    /// Moves a session out of the sidebar without destroying it.
    ///
    /// Archive is the reversible half of removal: the row leaves the list, the
    /// runtime is released, and the timeline stays where it is, so the archived
    /// page can put it back. The row is dropped optimistically and only
    /// restored when the mutation fails.
    pub(in crate::app) fn archive_session(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        self.archive_undo_notice = Some(ArchiveUndoNotice {
            target: ArchiveUndoTarget::Sessions {
                session_ids: vec![session_id.clone()],
            },
        });
        self.begin_session_archive(vec![session_id], cx);
    }

    /// Archives every session a right click or the batch bar selected.
    ///
    /// The rows leave the sidebar the way a deletion takes them, so the
    /// selection those rows were part of stops with them. Archive is
    /// reversible, so nothing is confirmed here: the archived page is where a
    /// mistaken archive is undone.
    pub(in crate::app) fn archive_sessions(
        &mut self,
        session_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_batch_mode = false;
        self.sidebar_batch_runtime_id = None;
        self.sidebar_state.clear_selection();
        self.clear_sidebar_move_selection();
        let session_ids = session_ids
            .into_iter()
            .filter_map(|session_id| VibexSessionId::parse(&session_id).ok())
            .collect::<Vec<_>>();
        if !session_ids.is_empty() {
            self.archive_undo_notice = Some(ArchiveUndoNotice {
                target: ArchiveUndoTarget::Sessions {
                    session_ids: session_ids.clone(),
                },
            });
        }
        self.begin_session_archive(session_ids, cx);
    }

    /// Archives every session the batch bar holds.
    pub(in crate::app) fn archive_selected_sessions(&mut self, cx: &mut Context<Self>) {
        let batch_rt = self.sidebar_batch_runtime_id();
        let session_ids = self
            .sidebar_state
            .selected_ids
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        self.archive_sessions_for_runtime(&batch_rt, session_ids, cx);
    }

    /// Archives a project-scoped sidebar folder together with every nested
    /// subfolder, session group, and session inside it.
    pub(in crate::app) fn archive_sidebar_folder(
        &mut self,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some((folder_name, has_project_scope)) = self
            .ui_state
            .sidebar
            .organization
            .folder(folder_id)
            .map(|folder| (folder.name.clone(), folder.project_id.is_some()))
        else {
            return;
        };
        if !has_project_scope {
            return;
        }
        let Some(archived) = self
            .ui_state
            .sidebar
            .organization
            .archive_folder(folder_id, unix_timestamp_ms())
        else {
            return;
        };
        for group_id in &archived.archived_group_ids {
            self.remove_user_session_group(group_id);
        }
        self.prune_stale_sidebar_rename_target();
        self.clear_sidebar_context_menu_target(cx);
        self.sidebar_batch_mode = false;
        self.sidebar_batch_runtime_id = None;
        self.sidebar_state.clear_selection();
        self.clear_sidebar_move_selection();
        self.queue_ui_state();
        self.publish_sidebar_invalidation();

        let session_ids = archived
            .session_ids
            .into_iter()
            .filter_map(|id| VibexSessionId::parse(&id).ok())
            .collect::<Vec<_>>();
        self.archive_undo_notice = Some(ArchiveUndoNotice {
            target: ArchiveUndoTarget::Folder {
                folder_id: folder_id.to_string(),
                name: folder_name,
                session_count: session_ids.len(),
            },
        });
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.begin_session_archive(session_ids, cx);
        }
    }

    /// Archives a session group together with all of its member sessions.
    pub(in crate::app) fn archive_session_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let Some(group_name) = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.name.clone())
        else {
            return;
        };
        let Some(archived) = self
            .ui_state
            .sidebar
            .organization
            .archive_group(group_id, unix_timestamp_ms())
        else {
            return;
        };
        self.remove_user_session_group(group_id);
        self.prune_stale_sidebar_rename_target();
        self.clear_sidebar_context_menu_target(cx);
        self.sidebar_batch_mode = false;
        self.sidebar_batch_runtime_id = None;
        self.sidebar_state.clear_selection();
        self.clear_sidebar_move_selection();
        self.queue_ui_state();
        self.publish_sidebar_invalidation();

        let session_ids = archived
            .session_ids
            .into_iter()
            .filter_map(|id| VibexSessionId::parse(&id).ok())
            .collect::<Vec<_>>();
        self.archive_undo_notice = Some(ArchiveUndoNotice {
            target: ArchiveUndoTarget::Group {
                group_id: group_id.to_string(),
                name: group_name,
                session_count: session_ids.len(),
            },
        });
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.begin_session_archive(session_ids, cx);
        }
    }

    pub(in crate::app) fn prune_stale_sidebar_rename_target(&mut self) {
        let rename_target_is_stale =
            self.sidebar_rename_target
                .as_ref()
                .is_some_and(|target| match target {
                    SidebarRenameTarget::Session(_)
                    | SidebarRenameTarget::TitleSession(_)
                    | SidebarRenameTarget::Project(_) => false,
                    SidebarRenameTarget::Folder(target_id) => !self
                        .ui_state
                        .sidebar
                        .organization
                        .folders
                        .contains_key(target_id),
                    SidebarRenameTarget::Group(target_id) => !self
                        .ui_state
                        .sidebar
                        .organization
                        .groups
                        .contains_key(target_id),
                });
        if rename_target_is_stale {
            self.sidebar_rename_target = None;
            self.sidebar_rename_error = None;
        }
    }

    pub(in crate::app) fn undo_archive_target(
        &mut self,
        target: ArchiveUndoTarget,
        cx: &mut Context<Self>,
    ) {
        match target {
            ArchiveUndoTarget::Folder { folder_id, .. } => {
                self.restore_archived_folder(&folder_id, cx);
            }
            ArchiveUndoTarget::Group { group_id, .. } => {
                self.restore_archived_group(&group_id, false, cx);
            }
            ArchiveUndoTarget::Sessions { session_ids, .. } => {
                self.unarchive_sessions(session_ids, None, cx);
            }
        }
    }

    /// Archives the named sessions and drops their rows optimistically.
    ///
    /// The rows leave before the runtime answers; a failure reconciles the list
    /// back, and a success refreshes the page that holds what was archived.
    pub(in crate::app) fn begin_session_archive(
        &mut self,
        session_ids: Vec<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let session_ids = session_ids
            .into_iter()
            .filter(|session_id| {
                !self
                    .pending_session_archive_ids
                    .contains(session_id.as_str())
            })
            .collect::<Vec<_>>();
        if session_ids.is_empty() {
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            cx.notify();
            return;
        };
        let session_id_set = session_ids
            .iter()
            .map(|session_id| session_id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        self.pending_session_archive_ids
            .extend(session_id_set.iter().cloned());
        self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Archive);
        self.queue_agent_ui_state();
        cx.notify();
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut first_error = None;
            for session_id in session_ids {
                if let Err(error) = backend
                    .agent()
                    .archive_session(MutationRequest::new(session_id))
                    .await
                    && first_error.is_none()
                {
                    first_error = Some(remote_error_into_vibex(error));
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
            Ok::<(), vibex_core::VibexError>(())
        });
        self.finish_optimistic_session_archive(generation, session_id_set, runner, cx);
    }

    pub(in crate::app) fn finish_optimistic_session_archive(
        &mut self,
        generation: u64,
        session_ids: BTreeSet<String>,
        runner: Task<Result<Result<(), vibex_core::VibexError>, tokio::task::JoinError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.pending_session_archive_ids
                        .retain(|session_id| !session_ids.contains(session_id));
                    // The archive has settled, so the row stops being hidden
                    // locally: the ordinary session list omits an archived
                    // session on its own, and a restore is free to bring the
                    // row back. This runs even for a superseded generation —
                    // a stale load must not leave the id marked forever.
                    this.settle_optimistic_session_archive(&session_ids);
                    let active = this.session_generation == generation;
                    match outcome {
                        Ok(Ok(())) => {
                            // The archived page is the only surface that reads
                            // the archived list, so it is refreshed rather than
                            // reconciled with the sidebar's own load.
                            this.archived_sessions = None;
                            this.load_archived_sessions(cx);
                        }
                        Ok(Err(error)) if active => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                            this.load_agent_overview(cx);
                        }
                        Err(error) if active => {
                            this.agent_error = Some(format!("session mutation failed: {error}"));
                            this.load_agent_overview(cx);
                        }
                        Ok(Err(_)) | Err(_) => {}
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Stops hiding the rows of an archive the runtime has answered.
    ///
    /// An archive removes the row from the sidebar without destroying it, so
    /// the local removal only lives as long as the mutation it belongs to.
    /// Leaving the ids behind would keep the session out of every later
    /// authoritative list — including the one a restore produces.
    pub(in crate::app) fn settle_optimistic_session_archive(
        &mut self,
        session_ids: &BTreeSet<String>,
    ) {
        self.optimistically_archived_session_ids
            .retain(|session_id| !session_ids.contains(session_id));
    }
}
